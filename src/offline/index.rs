//! `index.json`: что лежит в папке копий и почему. Пишется атомарно (`.part` и
//! переименование); потерянный или битый восстанавливается по файлам.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Write as _};
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::{OfflineError, read_head, safe_id, seconds, sniff_codec};
use crate::api::{Codec, StreamInfo, Track};
use crate::ui::queue_store::StoredTrack;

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

/// Начало ключа копии, взятой по прямой ссылке: звук Яндекса того же номера
/// лежит под самим номером, и путать их нельзя.
const URL_PREFIX: &str = "url-";

/// Ключ копии по прямой ссылке для трека `origin` из списка.
pub fn url_key(origin: &str) -> String {
    format!("{URL_PREFIX}{origin}")
}

/// Это ключ копии по прямой ссылке: Яндексу такой номер не шлют.
pub fn is_url_key(key: &str) -> bool {
    key.starts_with(URL_PREFIX)
}

/// Номер трека за ключом копии.
pub fn key_track(key: &str) -> &str {
    key.strip_prefix(URL_PREFIX).unwrap_or(key)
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
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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
    /// Прямая ссылка, по которой взят звук (копия с ключом [`url_key`]).
    /// `None` — звук Яндекса или индекс восстановлен по файлам.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Данные трека, чтобы показать и включить его без сети. У копии под
    /// чужим номером (замена, другой релиз) это трек из списка, а не замена.
    /// `None` — индекс восстановлен по файлам, дозагрузим при сети.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    meta: Option<Box<StoredTrack>>,
}

impl Entry {
    /// Сохранённый трек.
    pub fn track(&self) -> Option<Track> {
        self.meta
            .as_deref()
            .and_then(|meta| meta.clone().into_track())
    }

    /// Номер трека из списка, вместо которого лежит копия `key`.
    pub fn origin<'a>(&'a self, key: &'a str) -> &'a str {
        self.meta
            .as_deref()
            .map_or_else(|| key_track(key), |meta| meta.id.as_str())
    }

    pub fn has_meta(&self) -> bool {
        self.meta.is_some()
    }

    pub(super) fn describe(&mut self, track: &Track) {
        self.meta = Some(Box::new(StoredTrack::from(track)));
    }

    /// Новая копия, ещё без причин.
    pub(super) fn new(info: StreamInfo, size: u64, saved: u64) -> Self {
        Self {
            codec: info.codec,
            kbps: info.kbps,
            size,
            saved,
            played: None,
            reasons: Reasons::default(),
            source: None,
            meta: None,
        }
    }

    /// Запись для тестов окна: сохранена в `saved`, с данными `track`.
    #[cfg(test)]
    pub(crate) fn sample(saved: u64, track: Option<&Track>) -> Self {
        let info = StreamInfo {
            codec: Codec::Mp3,
            kbps: None,
        };
        let mut entry = Self::new(info, 1, saved);
        if let Some(track) = track {
            entry.describe(track);
        }
        entry
    }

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

/// Лайк, который не поместился: пока лимит и занятое место те же, лайки не
/// новее него не качаются.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stop {
    pub bytes: u64,
    pub used: u64,
    pub rank: u64,
}

/// Всё содержимое `index.json`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Index {
    pub tracks: BTreeMap<String, Entry>,
    /// Треки из списка, которые пользователь убрал из скачанного: сами не
    /// качаются, пока он не скачает их снова.
    pub refused: BTreeSet<String>,
    /// Недоступные и не декодирующиеся: по кругу не качаются.
    pub bad: BTreeSet<String>,
    pub stop: Option<Stop>,
    /// Просьбы «Скачать», ещё не выполненные, по номеру трека из списка:
    /// очередь переживает перезапуск.
    pub wanted: BTreeMap<String, Wanted>,
}

/// Одна просьба «Скачать».
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Wanted {
    meta: StoredTrack,
    /// Когда попросили, секунды Unix.
    pub at: u64,
}

impl Wanted {
    pub(super) fn new(track: &Track, at: u64) -> Self {
        Self {
            meta: StoredTrack::from(track),
            at,
        }
    }

    pub fn track(&self) -> Option<Track> {
        self.meta.clone().into_track()
    }
}

impl Index {
    /// Треки невыполненных просьб, раньше попрошенные впереди.
    pub fn wanted_tracks(&self) -> Vec<Track> {
        let mut wanted: Vec<&Wanted> = self.wanted.values().collect();
        wanted.sort_by_key(|wanted| wanted.at);
        wanted.into_iter().filter_map(Wanted::track).collect()
    }

    /// Сколько байт занимают копии.
    pub fn used(&self) -> u64 {
        self.tracks
            .values()
            .fold(0, |sum, entry| sum.saturating_add(entry.size))
    }
}

#[derive(Serialize, Deserialize)]
struct Stored {
    version: u32,
    tracks: BTreeMap<String, Entry>,
    #[serde(default)]
    refused: BTreeSet<String>,
    #[serde(default)]
    bad: BTreeSet<String>,
    #[serde(default)]
    stop: Option<Stop>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    wanted: BTreeMap<String, Wanted>,
}

/// Читает индекс и приводит папку в согласие с ним: остатки `.part`, файлы без
/// записи и файлы другого размера удаляются, записи без файлов выбрасываются.
/// Индекса нет или он битый — записи восстанавливаются по файлам. Папки нет —
/// пусто (и не создаётся). Ошибка чтения — ничего не трогаем.
pub(super) fn open(dir: &Path) -> Result<Index, OfflineError> {
    let listing = match std::fs::read_dir(dir) {
        Ok(listing) => listing,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Index::default()),
        Err(err) => return Err(err.into()),
    };
    let stored = match std::fs::read(dir.join(FILE)) {
        Ok(bytes) => serde_json::from_slice::<Stored>(&bytes)
            .ok()
            .filter(|stored| stored.version == VERSION)
            .map(|stored| Index {
                tracks: stored.tracks,
                refused: stored.refused,
                bad: stored.bad,
                stop: stored.stop,
                wanted: stored.wanted,
            }),
        Err(err) if err.kind() == io::ErrorKind::NotFound => None,
        Err(err) => return Err(err.into()),
    };
    let mut index = stored.clone().unwrap_or_default();
    index.tracks = BTreeMap::new();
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
            Some(stored) => stored
                .tracks
                .get(&name)
                .filter(|entry| entry.size == meta.len() && !entry.reasons.is_empty())
                .cloned(),
            None => sniff_codec(&read_head(&item.path())?).map(|codec| {
                let info = StreamInfo { codec, kbps: None };
                let saved = meta.modified().map_or(0, seconds);
                let mut entry = Entry::new(info, meta.len(), saved);
                // Причина неизвестна: считаем скачанным вручную, чтобы не
                // потерять молча; лишнее пользователь уберёт сам.
                entry.reasons.single = true;
                entry
            }),
        };
        match entry {
            Some(entry) => {
                index.tracks.insert(name, entry);
            }
            None => {
                let _ = std::fs::remove_file(item.path());
            }
        }
    }
    if stored.as_ref() != Some(&index) {
        // Не записалось — восстановим ещё раз в следующий запуск.
        let _ = save(dir, &index);
    }
    Ok(index)
}

/// Пишет индекс.
pub(super) fn save(dir: &Path, index: &Index) -> Result<(), OfflineError> {
    let stored = Stored {
        version: VERSION,
        tracks: index.tracks.clone(),
        refused: index.refused.clone(),
        bad: index.bad.clone(),
        stop: index.stop,
        wanted: index.wanted.clone(),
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
