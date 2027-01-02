//! Офлайн-копия в плеере: трек сначала ищется в хранилище и только без копии
//! берётся потоком. Здесь же запись копии из буфера.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::PlayError;
use super::buffer::Failure;
use super::download::{self, Relink};
use super::output::Shared;
use crate::api::{StreamInfo, StreamSource};
use crate::offline::{self, Offline, OfflineError, Reason};

/// Итог просьбы сохранить играющий трек.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kept {
    Saved,
    /// Целиком в памяти его нет.
    NotReady,
}

/// Загрузка трека Яндекса в буфер сеанса: копия, а без неё поток. Любая беда
/// с копией — поток. Без `relink` играют только копии: ни одного запроса.
pub(super) async fn track(
    offline: Option<Offline>,
    id: String,
    shared: Arc<Shared>,
    from_copy: Arc<AtomicBool>,
    audio_http: reqwest::Client,
    relink: Option<Relink>,
) {
    let buffer = shared.buffer.clone();
    if let Some(offline) = offline {
        let read = tokio::task::spawn_blocking(move || offline.load(&id)).await;
        if let Ok(Ok(Some(copy))) = read {
            return fill(&shared, &from_copy, copy);
        }
    }
    let Some(relink) = relink else {
        buffer.fail(Failure::NoCopy);
        return;
    };
    let on_link = move |source: &StreamSource| shared.set_stream(source.info());
    download::run(buffer, audio_http, relink, on_link).await;
}

/// То же для звука по прямой ссылке `url`: копия, взятая по этой ссылке, а
/// без неё — сама ссылка.
pub(super) async fn linked(
    offline: Option<Offline>,
    url: String,
    shared: Arc<Shared>,
    from_copy: Arc<AtomicBool>,
    audio_http: reqwest::Client,
    relink: Relink,
) {
    if let Some(offline) = offline {
        let read = tokio::task::spawn_blocking(move || offline.load_url(&url)).await;
        if let Ok(Ok(Some(copy))) = read {
            return fill(&shared, &from_copy, copy);
        }
    }
    let buffer = shared.buffer.clone();
    let on_link = move |source: &StreamSource| shared.set_stream(source.info());
    download::run(buffer, audio_http, relink, on_link).await;
}

/// Копия целиком в буфер сеанса.
fn fill(shared: &Shared, from_copy: &AtomicBool, copy: offline::Copy) {
    // Признак и значок — до байт: декодер не должен их обогнать.
    from_copy.store(true, Ordering::SeqCst);
    shared.set_stream(copy.info);
    if let Err(failure) = shared.buffer.fill(copy.data) {
        shared.buffer.fail(failure);
    }
}

/// Записывает копию звука по ссылке `url` из `data`; без них — добавляет
/// причину готовой копии. Блокирует поток.
pub(super) fn keep_url(
    offline: &Offline,
    url: &str,
    data: Option<Vec<u8>>,
    reason: Reason,
) -> Result<Kept, OfflineError> {
    let saved = match data {
        Some(data) => offline.put_url(url, &data, reason)?,
        None => match offline.find_url(url)? {
            Some(key) => offline.add_reason(&key, reason)?,
            None => false,
        },
    };
    Ok(if saved { Kept::Saved } else { Kept::NotReady })
}

/// Виновата ли копия в ошибке: тогда её удаляют и играют поток.
pub(super) fn broken(error: &PlayError, from_copy: bool) -> bool {
    from_copy && matches!(error, PlayError::Format(_))
}

/// Записывает копию из `data`; без них — только добавляет причину готовой
/// копии. Блокирует поток.
pub(super) fn keep(
    offline: &Offline,
    id: &str,
    data: Option<Vec<u8>>,
    info: Option<StreamInfo>,
    reason: Reason,
) -> Result<Kept, OfflineError> {
    match (data, info) {
        (Some(data), Some(info)) => offline.put(id, &data, info, reason).map(|()| Kept::Saved),
        _ => Ok(if offline.add_reason(id, reason)? {
            Kept::Saved
        } else {
            Kept::NotReady
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::Codec;
    use crate::player::buffer::StreamBuffer;

    #[test]
    fn only_undecodable_copy_is_blamed() {
        let format = PlayError::Format("x".to_owned());
        assert!(broken(&format, true));
        assert!(!broken(&format, false));
        assert!(!broken(&PlayError::Unavailable, true));
    }

    /// Копия из буфера плеера: только когда он скачан целиком.
    #[test]
    fn buffer_is_saved_only_when_complete() {
        let root = std::env::temp_dir().join(format!("plastinka-keep-{}", uuid::Uuid::new_v4()));
        let offline = Offline::new(&root, 1);
        offline.ignore_disk();
        let audio = [0xFF, 0xFB, 0x90, 0x00, 0, 0, 0, 0];
        let info = Some(StreamInfo {
            codec: Codec::Mp3,
            kbps: None,
        });
        let buffer = StreamBuffer::new();
        buffer.set_total(audio.len() as u64).unwrap();
        buffer.write(0, audio.get(..4).unwrap());
        assert_eq!(buffer.complete(), None);
        let kept = keep(&offline, "1", buffer.complete(), info, Reason::Played).unwrap();
        assert_eq!(kept, Kept::NotReady);
        buffer.write(4, audio.get(4..).unwrap());
        assert_eq!(buffer.take_complete(), None, "трек ещё не остановлен");
        buffer.cancel();
        let data = buffer.take_complete();
        assert_eq!(data.as_deref(), Some(audio.as_slice()));
        let kept = keep(&offline, "1", data, info, Reason::Played).unwrap();
        // На машине с почти полным диском копия не сохраняется.
        assert_eq!(kept, Kept::Saved);
        assert_eq!(offline.load("1").unwrap().unwrap().data, audio);
        let _ = std::fs::remove_dir_all(&root);
    }
}
