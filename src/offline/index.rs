//! `index.json`: что лежит в папке копий и почему. Пишется атомарно (`.part` и
//! переименование); потерянный или битый восстанавливается по файлам.

use std::collections::BTreeMap;
use std::io::{self, Write as _};
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::{OfflineError, read_head, safe_id, seconds, sniff_codec};
use crate::api::{Codec, StreamInfo};

const FILE: &str = "index.json";
/// Окончание временных файлов: остатки убираются при открытии.
const PART: &str = ".part";
/// Версия формата. Другая — индекс восстанавливается по файлам.
const VERSION: u32 = 1;

/// Причина хранения копии. У трека их может быть несколько.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// «Мне нравится». Число — когда отмечен (или другой порядок лайков):
    /// больше — новее, по нему вытесняются самые старые.
    Liked(u64),
    /// Отдельный трек, скачанный вручную: сам не удаляется.
    Single,
    /// Сыгранный до конца («недавно прослушанное»).
    Played,
}

/// Все причины хранения копии. Без причин копия удаляется.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Reasons {
    pub liked: Option<u64>,
    pub single: bool,
    pub played: bool,
}

impl Reasons {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Снимает причину; `false` — её и не было.
    pub(super) fn remove(&mut self, reason: Reason) -> bool {
        match reason {
            Reason::Liked(_) => self.liked.take().is_some(),
            Reason::Single => std::mem::take(&mut self.single),
            Reason::Played => std::mem::take(&mut self.played),
        }
    }
}

/// Запись об одной копии.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    #[serde(with = "codec_name")]
    pub codec: Codec,
    /// Кбит/с; у FLAC и когда неизвестен — `None`.
    #[serde(default)]
    pub kbps: Option<u32>,
    /// Размер файла в байтах: другой — копия битая.
    pub size: u64,
    /// Когда сохранена, секунды Unix.
    pub saved: u64,
    /// Когда последний раз играла.
    #[serde(default)]
    pub played: Option<u64>,
    pub reasons: Reasons,
}

impl Entry {
    pub fn info(&self) -> StreamInfo {
        StreamInfo {
            codec: self.codec,
            kbps: self.kbps,
        }
    }

    /// Добавляет причину; `now` — время прослушивания для [`Reason::Played`].
    pub(super) fn mark(&mut self, reason: Reason, now: u64) {
        match reason {
            Reason::Liked(at) => self.reasons.liked = Some(at),
            Reason::Single => self.reasons.single = true,
            Reason::Played => {
                self.reasons.played = true;
                self.played = Some(now);
            }
        }
    }
}

mod codec_name {
    use serde::{Deserialize, Deserializer, Serializer};

    use crate::api::Codec;

    pub fn serialize<S: Serializer>(codec: &Codec, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(match codec {
            Codec::Mp3 => "mp3",
            Codec::Aac => "aac",
            Codec::Flac => "flac",
        })
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Codec, D::Error> {
        match String::deserialize(deserializer)?.as_str() {
            "mp3" => Ok(Codec::Mp3),
            "aac" => Ok(Codec::Aac),
            "flac" => Ok(Codec::Flac),
            _ => Err(serde::de::Error::custom("неизвестный кодек")),
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Stored {
    version: u32,
    tracks: BTreeMap<String, Entry>,
}

/// Читает индекс и приводит папку в согласие с ним: остатки `.part`, файлы без
/// записи и файлы другого размера удаляются, записи без файлов выбрасываются.
/// Индекса нет или он битый — записи восстанавливаются по файлам. Папки нет —
/// пусто (и не создаётся). Ошибка чтения — ничего не трогаем.
pub(super) fn open(dir: &Path) -> Result<BTreeMap<String, Entry>, OfflineError> {
    let listing = match std::fs::read_dir(dir) {
        Ok(listing) => listing,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(err) => return Err(err.into()),
    };
    let stored = match std::fs::read(dir.join(FILE)) {
        Ok(bytes) => serde_json::from_slice::<Stored>(&bytes)
            .ok()
            .filter(|stored| stored.version == VERSION)
            .map(|stored| stored.tracks),
        Err(err) if err.kind() == io::ErrorKind::NotFound => None,
        Err(err) => return Err(err.into()),
    };
    let mut entries = BTreeMap::new();
    for item in listing {
        let item = item?;
        if !item.file_type()?.is_file() {
            continue;
        }
        let Ok(name) = item.file_name().into_string() else {
            continue;
        };
        if name.ends_with(PART) {
            let _ = std::fs::remove_file(item.path());
            continue;
        }
        if !safe_id(&name) {
            continue;
        }
        let meta = item.metadata()?;
        let entry = match &stored {
            Some(tracks) => tracks
                .get(&name)
                .filter(|entry| entry.size == meta.len() && !entry.reasons.is_empty())
                .cloned(),
            None => sniff_codec(&read_head(&item.path())?).map(|codec| Entry {
                codec,
                kbps: None,
                size: meta.len(),
                saved: meta.modified().map_or(0, seconds),
                played: None,
                // Причина неизвестна: «сыгранное» уйдёт первым.
                reasons: Reasons {
                    played: true,
                    ..Reasons::default()
                },
            }),
        };
        match entry {
            Some(entry) => {
                entries.insert(name, entry);
            }
            None => {
                let _ = std::fs::remove_file(item.path());
            }
        }
    }
    if stored.as_ref() != Some(&entries) {
        // Не записалось — восстановим ещё раз в следующий запуск.
        let _ = save(dir, &entries);
    }
    Ok(entries)
}

/// Пишет индекс.
pub(super) fn save(dir: &Path, entries: &BTreeMap<String, Entry>) -> Result<(), OfflineError> {
    let stored = Stored {
        version: VERSION,
        tracks: entries.clone(),
    };
    let bytes = serde_json::to_vec(&stored).map_err(|err| OfflineError::Disk(err.to_string()))?;
    write_atomic(dir, FILE, &bytes)
}

/// `name.part`, сброс на диск, переименование поверх `name`. Ошибка — `.part`
/// удалён.
pub(super) fn write_atomic(dir: &Path, name: &str, data: &[u8]) -> Result<(), OfflineError> {
    let part = dir.join(format!("{name}{PART}"));
    let result = std::fs::File::create(&part)
        .and_then(|mut file| {
            file.write_all(data)?;
            file.sync_all()
        })
        .and_then(|()| std::fs::rename(&part, dir.join(name)));
    if result.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    Ok(result?)
}
