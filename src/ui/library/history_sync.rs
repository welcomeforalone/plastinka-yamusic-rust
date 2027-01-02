//! Общая история прослушиваний между устройствами в окне (спека
//! `docs/api/history-sync.md`, §4–§6). Сетевая часть и формат записей — в
//! `crate::datasync`; здесь только то, как окно её зовёт: расписание, слияние
//! с локальным журналом и подпись устройства в строке трека.
//!
//! Работает тем же токеном Музыки, что и всё окно. Переключатель «История с
//! других устройств» (по умолчанию включён) от плагина статистики не зависит.
//! Только метаданные (правило 1). Все ошибки тихие: одна строка под
//! заголовком «Истории». С тестовыми хуками в сеть не ходим вовсе.
//!
//! Расписание не будит окно в простое: постоянной подписки нет, только
//! одноразовый таймер на минуту после нового прослушивания.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use iced::Task;
use iced::time::Instant;

use super::{Library, Message};
use crate::api::{self, Track, Ymd};
use crate::datasync::{
    DeviceInfo, HistoryState, RealHistorySync, RemoteDevice, SharedPlay, SyncError, history_trace,
};
use crate::plugins::restored::own_track;
use crate::storage;
use crate::ui::history::LocalPlay;

/// Через сколько после прослушивания выгружаем журнал: все прослушивания за
/// это время уходят одной дельтой.
pub(super) const UPLOAD_DELAY: Duration = Duration::from_secs(60);
/// Сколько своих прослушиваний уходит в базу.
const OWN_LIMIT: usize = 200;
/// Сколько свежих чужих прослушиваний показываем (список «Истории» короче).
const FOREIGN_LIMIT: usize = 300;
/// Сутки в секундах: день прослушивания считается по UTC.
const DAY_SECS: u64 = 86_400;

#[derive(Clone)]
pub enum Msg {
    /// Синхронизация подготовлена (или недоступна).
    Opened(Box<Opened>),
    /// «Повторить» в тихой подписи.
    Retry,
    /// Таймер выгрузки (поколение, при котором он запущен).
    Timer(u64),
    /// Цикл или выгрузка закончились.
    Synced(Box<Cycle>),
    /// Модели треков с других устройств: запрошенные номера и ответ.
    Models(Vec<String>, Result<Vec<Track>, ()>),
    /// Кэш очищен (выключили переключатель); состояние возвращается.
    Cleared(Box<Option<HistoryState>>),
}

/// Итог подготовки. `sync: None` — сеть не готова (или тестовые хуки).
#[derive(Clone)]
pub struct Opened {
    sync: Option<Arc<RealHistorySync>>,
    state: HistoryState,
}

/// Состояние, вернувшееся из фоновой задачи, и итог. `devices: None` — это
/// была только выгрузка, чужие данные прежние.
#[derive(Clone)]
pub struct Cycle {
    state: HistoryState,
    devices: Option<Vec<RemoteDevice>>,
    error: Option<SyncError>,
    /// Версия своего журнала на старте задачи.
    rev: u64,
}

#[derive(Default)]
pub(super) struct HistorySyncState {
    /// Переключатель в настройках.
    enabled: bool,
    /// Данные этого устройства (идентификатор, имя) пришли из настроек.
    device: Option<DeviceInfo>,
    /// Подготовка уже запускалась: второй раз не готовим.
    tried: bool,
    sync: Option<Arc<RealHistorySync>>,
    /// Кэш чужих записей. `None`, пока идёт подготовка или цикл: состояние
    /// уходит в задачу и возвращается с итогом, копий нет.
    state: Option<HistoryState>,
    /// Чужие устройства с последними прослушиваниями.
    devices: Vec<RemoteDevice>,
    /// Модели треков с других устройств (держатся, пока работает окно).
    models: HashMap<String, Track>,
    /// Номера, модели которых уже запрошены.
    requested: HashSet<String>,
    /// Подпись устройства: (день, номер трека) → имя.
    labels: HashMap<(Ymd, String), String>,
    /// Последняя ошибка; после удачного цикла пропадает.
    error: Option<SyncError>,
    /// Не раньше этого момента автоматически не пробуем (ответ «позже»).
    retry_after: Option<Instant>,
    /// Яндекс не дал доступ: автоматически не пробуем до следующего запуска.
    denied: bool,
    /// Версия своего журнала: растёт с каждым новым прослушиванием.
    own_rev: u64,
    /// Какая версия ушла в базу.
    synced_rev: Option<u64>,
    /// Таймер выгрузки запущен: второй не нужен.
    timer_armed: bool,
    /// Поколение таймера: выключение делает прежние таймеры пустыми.
    generation: u64,
}

/// Почему просят полный цикл.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Reason {
    /// Подготовка закончилась, журнал прочитан, переключатель включили.
    Start,
    /// Открыли «Историю».
    Open,
    /// «Повторить».
    Button,
}

/// Что известно в момент решения.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Facts {
    /// Переключатель включён и свой журнал уже прочитан с диска (иначе
    /// выгрузка затёрла бы запись неполным журналом).
    pub enabled: bool,
    /// Идёт подготовка или цикл.
    pub busy: bool,
    /// Свой журнал изменился с прошлой выгрузки.
    pub changed: bool,
    /// DataSync просил подождать, и срок не вышел.
    pub waiting: bool,
    /// Яндекс не дал доступ (в этом запуске).
    pub denied: bool,
}

/// Нужен ли полный цикл. Не больше одного цикла сразу; выключено — никогда;
/// при открытии «Истории» после «позже» и отказа в доступе ждём, а запуск и
/// «Повторить» пробуют снова.
pub(super) fn should_sync(reason: Reason, facts: &Facts) -> bool {
    if !facts.enabled || facts.busy {
        return false;
    }
    match reason {
        Reason::Start | Reason::Button => true,
        Reason::Open => !facts.waiting && !facts.denied,
    }
}

/// Нужна ли выгрузка (таймер после прослушивания, выход): есть что
/// выгружать и ничего не мешает.
pub(super) fn should_upload(facts: &Facts) -> bool {
    facts.enabled && !facts.busy && facts.changed && !facts.waiting && !facts.denied
}

/// День по UTC из секунд Unix: как у своих прослушиваний.
fn day_of(at: u64) -> Option<Ymd> {
    let days = i64::try_from(at / DAY_SECS).ok()?;
    Some(api::civil_from_days(days))
}

/// Свежие чужие позиции всех устройств (свежие первыми) с именем устройства.
fn newest_foreign(devices: &[RemoteDevice], limit: usize) -> Vec<(&SharedPlay, &str)> {
    let mut all: Vec<(&SharedPlay, &str)> = devices
        .iter()
        .flat_map(|device| device.plays.iter().map(|play| (play, device.name.as_str())))
        .collect();
    all.sort_by_key(|(play, _)| std::cmp::Reverse(play.at));
    all.truncate(limit);
    all
}

/// Чужие прослушивания в виде записей журнала: модель трека, день по UTC из
/// `at`, имя устройства. Позиция без пришедшей модели пропускается.
fn foreign_plays(
    devices: &[RemoteDevice],
    models: &HashMap<String, Track>,
    limit: usize,
) -> Vec<LocalPlay> {
    newest_foreign(devices, limit)
        .into_iter()
        .filter_map(|(play, name)| {
            let track = models.get(&play.track_id)?;
            track.title.as_ref()?;
            Some(LocalPlay {
                track: track.clone(),
                context: play.context.clone(),
                date: day_of(play.at)?,
                at: play.at,
                device: Some(name.to_owned()),
            })
        })
        .collect()
}

/// Номера треков из списка FckCensor отдельно от номеров Яндекса.
fn split_own(ids: Vec<String>) -> (Vec<String>, Vec<String>) {
    ids.into_iter().partition(|id| own_track(id))
}

/// Свои и чужие прослушивания одним журналом по времени (от старых к новым).
/// За день трек остаётся один раз: самый свежий (при равенстве — свой), с
/// именем того устройства, где он играл последним.
fn combine<'a>(
    own: impl Iterator<Item = &'a LocalPlay>,
    foreign: Vec<LocalPlay>,
) -> Vec<LocalPlay> {
    let mut all: Vec<LocalPlay> = own.cloned().chain(foreign).collect();
    // Сортировка устойчивая: при равных секундах свои остаются раньше.
    all.sort_by_key(|play| play.at);
    let mut last: HashMap<(Ymd, String), usize> = HashMap::new();
    for (index, play) in all.iter().enumerate() {
        last.insert((play.date, play.track.id.clone()), index);
    }
    all.into_iter()
        .enumerate()
        .filter(|(index, play)| last.get(&(play.date, play.track.id.clone())) == Some(index))
        .map(|(_, play)| play)
        .collect()
}

/// Подписи устройств: (день, номер трека) → имя, только у чужих позиций.
fn labels(plays: &[LocalPlay]) -> HashMap<(Ymd, String), String> {
    plays
        .iter()
        .filter_map(|play| {
            let name = play.device.clone()?;
            Some(((play.date, play.track.id.clone()), name))
        })
        .collect()
}

/// Свой журнал для выгрузки: последние [`OWN_LIMIT`], от старых к новым.
fn shared<'a>(plays: impl DoubleEndedIterator<Item = &'a LocalPlay>) -> Vec<SharedPlay> {
    let mut own: Vec<SharedPlay> = plays
        .rev()
        .take(OWN_LIMIT)
        .map(|play| SharedPlay {
            track_id: play.track.id.clone(),
            album_id: play.track.album_id.clone(),
            at: play.at,
            context: play.context.clone(),
        })
        .collect();
    own.reverse();
    own
}

/// Готовит синхронизацию: сеть и кэш чужих записей (блокирующее чтение
/// файла — в отдельном потоке). С тестовыми хуками сети нет вовсе.
async fn open(device: DeviceInfo) -> Opened {
    let sync = if storage::test_hooks_active() {
        None
    } else {
        RealHistorySync::open(device).ok().map(Arc::new)
    };
    let state = storage::blocking(|| Ok(HistoryState::load()))
        .await
        .unwrap_or_default();
    history_trace(|| {
        format!(
            "подготовка: сеть {}, кэш: устройств {}",
            if sync.is_some() { "есть" } else { "нет" },
            state.devices().len()
        )
    });
    Opened { sync, state }
}

/// Забывает кэш чужих записей и удаляет его файл (блокирующее — в отдельном
/// потоке). Состояние возвращается пустым.
async fn clear_state(mut state: HistoryState) -> Option<HistoryState> {
    storage::blocking(move || {
        state.clear();
        Ok(state)
    })
    .await
    .ok()
}

/// Выход из аккаунта: кэш чужих прослушиваний принадлежит аккаунту.
pub async fn forget_history_cache() {
    let _ = storage::blocking(|| {
        HistoryState::load().clear();
        Ok(())
    })
    .await;
}

impl Library {
    /// Переключатель из настроек (только значение; запуск и остановка — в
    /// [`Library::history_sync_switched`]).
    pub fn set_history_sync(&mut self, on: bool) {
        self.hsync.enabled = on;
    }

    /// Данные этого устройства пришли из настроек: можно готовить синхронизацию.
    pub fn history_sync_set_device(&mut self, device: DeviceInfo) -> Task<Message> {
        if self.hsync.device.is_none() {
            self.hsync.device = Some(device);
        }
        self.hsync_open_if_needed()
    }

    /// Синхронизация готовится один раз и только при включённом переключателе.
    fn hsync_open_if_needed(&mut self) -> Task<Message> {
        if !self.hsync.enabled || self.hsync.tried {
            return Task::none();
        }
        let Some(device) = self.hsync.device.clone() else {
            return Task::none();
        };
        self.hsync.tried = true;
        Task::perform(open(device), |opened| {
            Message::HistorySync(Msg::Opened(Box::new(opened)))
        })
    }

    /// Переключатель изменился. Выключили: таймер молчит, чужие
    /// прослушивания пропадают из «Истории», кэш удаляется в фоне. Включили:
    /// полный цикл.
    pub fn history_sync_switched(&mut self) -> Task<Message> {
        if self.hsync.enabled {
            return Task::batch([
                self.hsync_open_if_needed(),
                self.hsync_start(Reason::Button),
            ]);
        }
        let sync = &mut self.hsync;
        sync.generation = sync.generation.wrapping_add(1);
        sync.timer_armed = false;
        sync.devices.clear();
        sync.error = None;
        sync.retry_after = None;
        sync.denied = false;
        self.refresh_history_shown();
        self.hsync_clear()
    }

    /// Очищает кэш, если состояние сейчас у нас; занятое циклом очистится,
    /// когда вернётся.
    fn hsync_clear(&mut self) -> Task<Message> {
        let Some(state) = self.hsync.state.take() else {
            return Task::none();
        };
        Task::perform(clear_state(state), |state| {
            Message::HistorySync(Msg::Cleared(Box::new(state)))
        })
    }

    fn hsync_facts(&self, now: Instant) -> Facts {
        let sync = &self.hsync;
        Facts {
            enabled: sync.enabled && self.plays_restored,
            busy: sync.state.is_none() || sync.sync.is_none(),
            changed: sync.synced_rev.unwrap_or(0) != sync.own_rev,
            waiting: sync.retry_after.is_some_and(|until| now < until),
            denied: sync.denied,
        }
    }

    /// Запускает полный цикл, если расписание разрешает.
    pub(super) fn hsync_start(&mut self, reason: Reason) -> Task<Message> {
        if self.net_off {
            return Task::none();
        }
        let facts = self.hsync_facts(Instant::now());
        if !should_sync(reason, &facts) {
            self.hsync_trace_skip("цикл", &format!("{reason:?}"), &facts);
            return Task::none();
        }
        let (Some(sync), Some(mut state)) = (self.hsync.sync.clone(), self.hsync.state.take())
        else {
            return Task::none();
        };
        history_trace(|| format!("цикл запущен ({reason:?}): {facts:?}"));
        let token = self.token.access_token.clone();
        let own = shared(self.local_plays.plays());
        let rev = self.hsync.own_rev;
        Task::perform(
            async move {
                let report = sync.sync(&token, &mut state, &own).await;
                Cycle {
                    state,
                    devices: Some(report.devices),
                    error: report.error,
                    rev,
                }
            },
            |cycle| Message::HistorySync(Msg::Synced(Box::new(cycle))),
        )
    }

    /// Выгрузка своего журнала без снимка (таймер).
    fn hsync_upload(&mut self) -> Task<Message> {
        let facts = self.hsync_facts(Instant::now());
        if !should_upload(&facts) {
            self.hsync_trace_skip("выгрузка", "таймер", &facts);
            return Task::none();
        }
        let (Some(sync), Some(mut state)) = (self.hsync.sync.clone(), self.hsync.state.take())
        else {
            return Task::none();
        };
        history_trace(|| format!("выгрузка запущена (таймер): {facts:?}"));
        let token = self.token.access_token.clone();
        let own = shared(self.local_plays.plays());
        let rev = self.hsync.own_rev;
        Task::perform(
            async move {
                let result = sync.upload(&token, &mut state, &own).await;
                Cycle {
                    state,
                    devices: None,
                    error: result.err(),
                    rev,
                }
            },
            |cycle| Message::HistorySync(Msg::Synced(Box::new(cycle))),
        )
    }

    /// Выгрузка при выходе (окно ограничивает её по времени): только если
    /// журнал изменился и цикл сейчас не идёт.
    pub fn history_sync_exit(&mut self) -> Option<Pin<Box<dyn Future<Output = ()> + Send>>> {
        let facts = self.hsync_facts(Instant::now());
        if !should_upload(&facts) {
            self.hsync_trace_skip("выгрузка", "выход", &facts);
            return None;
        }
        history_trace(|| format!("выгрузка запущена (выход): {facts:?}"));
        let sync = self.hsync.sync.clone()?;
        let mut state = self.hsync.state.take()?;
        let token = self.token.access_token.clone();
        let own = shared(self.local_plays.plays());
        Some(Box::pin(async move {
            let _ = sync.upload(&token, &mut state, &own).await;
        }))
    }

    /// Новое прослушивание: через минуту его выгрузит одноразовый таймер.
    /// Пока таймер ждёт, новые прослушивания его не продлевают.
    pub(super) fn hsync_note_play(&mut self) -> Task<Message> {
        self.hsync.own_rev = self.hsync.own_rev.wrapping_add(1);
        history_trace(|| {
            format!(
                "прослушивание записано: версия {}, переключатель {}, сеть {}",
                self.hsync.own_rev,
                self.hsync.enabled,
                self.hsync.sync.is_some()
            )
        });
        if !self.hsync.enabled || self.hsync.sync.is_none() {
            return Task::none();
        }
        self.hsync_arm()
    }

    fn hsync_arm(&mut self) -> Task<Message> {
        if self.hsync.timer_armed {
            return Task::none();
        }
        self.hsync.timer_armed = true;
        let generation = self.hsync.generation;
        history_trace(|| {
            format!(
                "таймер взведён: {} с, поколение {generation}",
                UPLOAD_DELAY.as_secs()
            )
        });
        Task::perform(tokio::time::sleep(UPLOAD_DELAY), move |()| {
            Message::HistorySync(Msg::Timer(generation))
        })
    }

    /// Запрашивает модели треков, которых у нас ещё нет (одной пачкой).
    /// Номера из списка FckCensor Яндексу не шлём: их данные берутся из списка,
    /// а пока его нет — когда он придёт.
    pub(super) fn hsync_want_models(&mut self, http: Option<&reqwest::Client>) -> Task<Message> {
        let mut ids: Vec<String> = Vec::new();
        for (play, _) in newest_foreign(&self.hsync.devices, FOREIGN_LIMIT) {
            let id = &play.track_id;
            if !self.hsync.models.contains_key(id)
                && !self.hsync.requested.contains(id)
                && !ids.contains(id)
            {
                ids.push(id.clone());
            }
        }
        let (listed, ids) = split_own(ids);
        if let Some(list) = self.censor_list() {
            let mut added = false;
            for id in &listed {
                if let Some(track) = list.listed_track(id) {
                    self.hsync.models.insert(id.clone(), track);
                    added = true;
                }
            }
            if added {
                self.refresh_history_shown();
            }
        }
        if ids.is_empty() {
            return Task::none();
        }
        let Some(http) = http.cloned() else {
            history_trace(|| "модели: нет http-клиента".to_owned());
            return Task::none();
        };
        self.hsync.requested.extend(ids.iter().cloned());
        history_trace(|| format!("модели: запрошено {}", ids.len()));
        let token = self.token.access_token.clone();
        Task::perform(
            async move {
                let loaded = api::fetch_tracks(&http, &token, &ids, |_| {})
                    .await
                    .map_err(|_| ());
                (ids, loaded)
            },
            |(ids, loaded)| Message::HistorySync(Msg::Models(ids, loaded)),
        )
    }

    /// Складывает журнал вкладки «История»: свои и чужие прослушивания по
    /// времени. `None` — чужих нет, журнал прежний. Запоминает подписи
    /// устройств.
    pub(super) fn hsync_merged(&mut self) -> Option<Vec<LocalPlay>> {
        let mut foreign = if self.hsync.enabled {
            foreign_plays(&self.hsync.devices, &self.hsync.models, FOREIGN_LIMIT)
        } else {
            Vec::new()
        };
        // Без плагина треков из списка нет и строк о них тоже.
        if !self.plugins.fckcensor {
            foreign.retain(|play| !own_track(&play.track.id));
        }
        if foreign.is_empty() {
            self.hsync.labels.clear();
            return None;
        }
        let merged = combine(self.local_plays.plays(), foreign);
        self.hsync.labels = labels(&merged);
        Some(merged)
    }

    /// Имя устройства, где трек играл в этот день (только чужие).
    pub(super) fn history_device(&self, date: Option<Ymd>, track_id: &str) -> Option<&str> {
        self.hsync
            .labels
            .get(&(date?, track_id.to_owned()))
            .map(String::as_str)
    }

    /// Последняя ошибка синхронизации для тихой подписи (если включена).
    pub(super) fn history_sync_error(&self) -> Option<&SyncError> {
        self.hsync.error.as_ref().filter(|_| self.hsync.enabled)
    }

    /// Отладка: почему цикл или выгрузка не запущены.
    fn hsync_trace_skip(&self, what: &str, reason: &str, facts: &Facts) {
        history_trace(|| {
            format!(
                "{what} не запущена ({reason}): {facts:?}, сеть {}, состояние {}",
                if self.hsync.sync.is_some() {
                    "есть"
                } else {
                    "нет"
                },
                if self.hsync.state.is_some() {
                    "есть"
                } else {
                    "занято"
                },
            )
        });
    }

    /// Отладка: сколько чужих позиций попало в показ «Истории».
    pub(super) fn hsync_trace_shown(&self) {
        if !self.hsync.enabled {
            return;
        }
        history_trace(|| {
            let shown: usize = self
                .history_shown
                .iter()
                .flat_map(|day| day.items.iter().map(move |item| (day.date, item)))
                .flat_map(|(date, item)| item.tracks.iter().map(move |track| (date, track)))
                .filter(|(date, track)| self.history_device(*date, &track.id).is_some())
                .count();
            format!(
                "показ обновлён: чужих позиций в показе {shown}, устройств {}, моделей {}",
                self.hsync.devices.len(),
                self.hsync.models.len()
            )
        });
    }

    /// Журнал прочитан с диска: пора синхронизироваться.
    pub(super) fn hsync_journal_ready(&mut self) {
        let task = self.hsync_start(Reason::Start);
        self.tasks.push(task);
    }

    pub(super) fn hsync_msg(&mut self, msg: Msg, http: Option<&reqwest::Client>) -> Task<Message> {
        match msg {
            Msg::Opened(opened) => {
                let Opened { sync, state } = *opened;
                self.hsync.sync = sync;
                self.hsync.state = Some(state);
                if !self.hsync.enabled {
                    // Выключили, пока готовились.
                    return self.hsync_clear();
                }
                if let Some(state) = &self.hsync.state {
                    self.hsync.devices = state.devices();
                }
                self.refresh_history_shown();
                let models = self.hsync_want_models(http);
                Task::batch([models, self.hsync_start(Reason::Start)])
            }
            Msg::Retry => self.hsync_start(Reason::Button),
            Msg::Timer(generation) => {
                if generation != self.hsync.generation {
                    history_trace(|| format!("таймер устарел: поколение {generation}"));
                    return Task::none();
                }
                history_trace(|| "таймер сработал".to_owned());
                self.hsync.timer_armed = false;
                self.hsync_upload()
            }
            Msg::Synced(cycle) => self.hsync_apply(*cycle, http),
            Msg::Models(ids, result) => {
                history_trace(|| match &result {
                    Ok(tracks) => format!(
                        "модели: запрошено {}, пришло {} (с названием {})",
                        ids.len(),
                        tracks.len(),
                        tracks.iter().filter(|t| t.title.is_some()).count()
                    ),
                    Err(()) => format!("модели: запрошено {}, ошибка запроса", ids.len()),
                });
                match result {
                    Ok(tracks) => {
                        for track in tracks.into_iter().filter(|track| track.title.is_some()) {
                            self.hsync.models.insert(track.id.clone(), track);
                        }
                        self.refresh_history_shown();
                    }
                    // Сбой тихий: в следующий раз запросим снова.
                    Err(()) => {
                        for id in &ids {
                            self.hsync.requested.remove(id);
                        }
                    }
                }
                Task::none()
            }
            Msg::Cleared(state) => {
                if let Some(state) = *state {
                    self.hsync.state = Some(state);
                }
                if self.hsync.enabled {
                    self.hsync_start(Reason::Start)
                } else {
                    Task::none()
                }
            }
        }
    }

    fn hsync_apply(&mut self, cycle: Cycle, http: Option<&reqwest::Client>) -> Task<Message> {
        let Cycle {
            state,
            devices,
            error,
            rev,
        } = cycle;
        self.hsync.state = Some(state);
        history_trace(|| {
            let foreign: usize = devices
                .as_ref()
                .map_or(0, |list| list.iter().map(|d| d.plays.len()).sum());
            format!(
                "итог ({}): устройств {}, чужих позиций всего {foreign}, ошибка: {}",
                if devices.is_some() { "full" } else { "upload" },
                devices.as_ref().map_or(0, Vec::len),
                error
                    .as_ref()
                    .map_or_else(|| "нет".to_owned(), ToString::to_string)
            )
        });
        // Выключили, пока шёл цикл: чужое не показываем, кэш удаляем.
        if !self.hsync.enabled {
            return self.hsync_clear();
        }
        let now = Instant::now();
        if let Some(devices) = devices {
            self.hsync.devices = devices;
        }
        let mut rearm = Task::none();
        match error {
            None => {
                self.hsync.error = None;
                self.hsync.retry_after = None;
                self.hsync.denied = false;
                self.hsync.synced_rev = Some(rev);
                // Пока шёл цикл, зазвучало новое: выгрузим его через минуту.
                if self.hsync.own_rev != rev {
                    rearm = self.hsync_arm();
                }
            }
            Some(error) => {
                self.hsync.retry_after = error.retry_after().map(|wait| now + wait);
                self.hsync.denied = error.is_denied();
                self.hsync.error = Some(error);
            }
        }
        self.refresh_history_shown();
        Task::batch([self.hsync_want_models(http), rearm])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::HistoryContext;

    fn facts() -> Facts {
        Facts {
            enabled: true,
            busy: false,
            changed: false,
            waiting: false,
            denied: false,
        }
    }

    fn track(id: &str) -> Track {
        Track {
            id: id.to_owned(),
            title: Some(format!("Трек {id}")),
            version: None,
            artists: Vec::new(),
            album_id: None,
            album_title: None,
            duration: None,
            available: true,
            cover_uri: None,
            warning: api::Warning::None,
            loudness: None,
            lyrics: None,
        }
    }

    /// 2026-12-04 12:00:00 UTC.
    const NOON: u64 = 1_796_385_600;
    const DAY: Ymd = (2026, 12, 4);

    fn own(id: &str, at: u64) -> LocalPlay {
        LocalPlay {
            track: track(id),
            context: HistoryContext::Liked,
            date: day_of(at).unwrap(),
            at,
            device: None,
        }
    }

    fn remote(name: &str, plays: &[(&str, u64)]) -> RemoteDevice {
        RemoteDevice {
            id: format!("{:0>32}", name.len()),
            name: name.to_owned(),
            platform: "android".to_owned(),
            plays: plays
                .iter()
                .map(|(id, at)| SharedPlay {
                    track_id: (*id).to_owned(),
                    album_id: None,
                    at: *at,
                    context: HistoryContext::Wave,
                })
                .collect(),
        }
    }

    fn models(ids: &[&str]) -> HashMap<String, Track> {
        ids.iter().map(|id| ((*id).to_owned(), track(id))).collect()
    }

    // ---- расписание

    #[test]
    fn nothing_runs_when_disabled_or_busy() {
        for reason in [Reason::Start, Reason::Open, Reason::Button] {
            let f = Facts {
                enabled: false,
                ..facts()
            };
            assert!(!should_sync(reason, &f), "выключено: {reason:?}");
            let f = Facts {
                busy: true,
                ..facts()
            };
            assert!(!should_sync(reason, &f), "цикл уже идёт: {reason:?}");
        }
        let changed = Facts {
            changed: true,
            ..facts()
        };
        assert!(should_upload(&changed));
        assert!(!should_upload(&Facts {
            enabled: false,
            ..changed
        }));
        assert!(!should_upload(&Facts {
            busy: true,
            ..changed
        }));
    }

    #[test]
    fn open_waits_after_later_or_denied_but_button_does_not() {
        for quiet in [
            Facts {
                waiting: true,
                ..facts()
            },
            Facts {
                denied: true,
                ..facts()
            },
        ] {
            assert!(!should_sync(Reason::Open, &quiet));
            assert!(should_sync(Reason::Button, &quiet));
            assert!(should_sync(Reason::Start, &quiet));
        }
        assert!(should_sync(Reason::Open, &facts()));
    }

    #[test]
    fn upload_and_exit_need_changes_and_no_obstacles() {
        let mut f = facts();
        assert!(!should_upload(&f), "ничего не менялось");
        f.changed = true;
        assert!(should_upload(&f));
        assert!(!should_upload(&Facts { waiting: true, ..f }));
        assert!(!should_upload(&Facts { denied: true, ..f }));
    }

    // ---- слияние

    #[test]
    fn day_comes_from_utc_seconds() {
        assert_eq!(day_of(NOON), Some(DAY));
        assert_eq!(day_of(NOON + 12 * 3600), Some((2026, 12, 5)));
        assert_eq!(day_of(NOON - 12 * 3600 - 1), Some((2026, 12, 3)));
    }

    #[test]
    fn foreign_plays_need_models_and_carry_the_device_name() {
        let devices = [remote("Pixel 7", &[("1", NOON), ("2", NOON + 10)])];
        let plays = foreign_plays(&devices, &models(&["1"]), 10);
        assert_eq!(plays.len(), 1, "трек без модели не показываем");
        let play = plays.first().unwrap();
        assert_eq!(play.track.id, "1");
        assert_eq!(play.device.as_deref(), Some("Pixel 7"));
        assert_eq!(play.date, DAY);
        assert_eq!(play.context, HistoryContext::Wave);
        // Модель без названия — тоже нет.
        let mut stub = models(&["1"]);
        if let Some(track) = stub.get_mut("1") {
            track.title = None;
        }
        assert!(foreign_plays(&devices, &stub, 10).is_empty());
    }

    #[test]
    fn listed_tracks_are_kept_away_from_yandex() {
        let ids = ["5", "600000001000001", "12", "600000000000000"].map(str::to_owned);
        let (own, yandex) = split_own(ids.into());
        assert_eq!(own, ["600000001000001", "600000000000000"]);
        assert_eq!(yandex, ["5", "12"]);
    }

    #[test]
    fn only_the_newest_foreign_plays_are_taken() {
        let devices = [
            remote("A", &[("1", NOON), ("2", NOON + 30)]),
            remote("Bb", &[("3", NOON + 20)]),
        ];
        let ids: Vec<&str> = newest_foreign(&devices, 2)
            .iter()
            .map(|(play, _)| play.track_id.as_str())
            .collect();
        assert_eq!(ids, ["2", "3"]);
    }

    #[test]
    fn newest_play_of_a_track_in_a_day_wins_and_keeps_its_device() {
        let mine = [own("1", NOON), own("2", NOON + 100)];
        let devices = [remote("Pixel 7", &[("1", NOON + 50), ("3", NOON + 200)])];
        let foreign = foreign_plays(&devices, &models(&["1", "3"]), 10);
        let merged = combine(mine.iter(), foreign);
        let ids: Vec<(&str, Option<&str>)> = merged
            .iter()
            .map(|play| (play.track.id.as_str(), play.device.as_deref()))
            .collect();
        // Трек «1» один раз: чужой (позже), порядок по времени.
        assert_eq!(
            ids,
            [("1", Some("Pixel 7")), ("2", None), ("3", Some("Pixel 7"))]
        );
        let names = labels(&merged);
        assert_eq!(names.len(), 2);
        assert_eq!(
            names.get(&(DAY, "1".to_owned())).map(String::as_str),
            Some("Pixel 7")
        );
        assert!(!names.contains_key(&(DAY, "2".to_owned())));
    }

    #[test]
    fn own_newer_play_removes_the_foreign_one_and_the_label() {
        let mine = [own("1", NOON + 500)];
        let devices = [remote("Pixel 7", &[("1", NOON)])];
        let merged = combine(mine.iter(), foreign_plays(&devices, &models(&["1"]), 10));
        assert_eq!(merged.len(), 1);
        assert_eq!(merged.first().unwrap().device, None);
        assert!(labels(&merged).is_empty());
    }

    #[test]
    fn same_track_on_different_days_stays_twice() {
        let mine = [own("1", NOON)];
        let devices = [remote("Pixel 7", &[("1", NOON + DAY_SECS)])];
        let merged = combine(mine.iter(), foreign_plays(&devices, &models(&["1"]), 10));
        assert_eq!(merged.len(), 2);
    }

    #[test]
    fn own_journal_for_upload_is_the_last_200_oldest_first() {
        let plays: Vec<LocalPlay> = (0..250).map(|n| own(&n.to_string(), NOON + n)).collect();
        let out = shared(plays.iter());
        assert_eq!(out.len(), OWN_LIMIT);
        assert_eq!(out.first().map(|p| p.track_id.as_str()), Some("50"));
        assert_eq!(out.last().map(|p| p.track_id.as_str()), Some("249"));
    }

    // ---- окно

    fn library() -> Library {
        super::super::tests::test_library()
    }

    /// Сегодняшний полдень по UTC: «сегодня» окна — то же число.
    fn today_noon() -> u64 {
        let days = u64::try_from(api::days_from_civil(api::today_utc())).unwrap_or(0);
        days * DAY_SECS + 12 * 3600
    }

    fn ready_library() -> Library {
        let mut library = library();
        library.hsync.enabled = true;
        library.hsync.devices = vec![remote("Pixel 7", &[("9", today_noon())])];
        library.hsync.models = models(&["9"]);
        library
    }

    #[test]
    fn history_shows_foreign_track_with_the_device_label() {
        let mut library = ready_library();
        library.refresh_history_shown();
        let day = library.history_shown.first().unwrap();
        let shown = day
            .items
            .first()
            .and_then(|item| item.tracks.first())
            .unwrap();
        assert_eq!(shown.id, "9");
        assert_eq!(
            library.history_device(day.date, "9"),
            Some("Pixel 7"),
            "подпись устройства у чужого трека"
        );
        assert_eq!(library.history_device(day.date, "other"), None);
    }

    #[test]
    fn switching_off_hides_foreign_plays_and_drops_the_state() {
        let mut library = ready_library();
        library.hsync.state = Some(HistoryState::default());
        library.hsync.error = Some(SyncError::Unavailable);
        library.refresh_history_shown();
        assert!(!library.history_shown.is_empty());
        library.set_history_sync(false);
        let _clear = library.history_sync_switched();
        assert!(library.history_shown.is_empty());
        assert!(library.hsync.devices.is_empty());
        assert!(library.hsync.labels.is_empty());
        assert!(library.history_sync_error().is_none());
        assert!(
            library.hsync.state.is_none(),
            "состояние ушло в задачу очистки"
        );
        assert!(!should_sync(
            Reason::Button,
            &library.hsync_facts(Instant::now())
        ));
    }

    #[test]
    fn stale_timer_does_nothing_after_switching_off() {
        let mut library = ready_library();
        library.hsync.timer_armed = true;
        let generation = library.hsync.generation;
        library.set_history_sync(false);
        let _ = library.history_sync_switched();
        assert!(!library.hsync.timer_armed);
        assert_ne!(library.hsync.generation, generation);
        // Прежний таймер приходит и ничего не запускает.
        let _ = library.hsync_msg(Msg::Timer(generation), None);
        assert!(!library.hsync.timer_armed);
    }

    #[test]
    fn without_network_a_play_only_bumps_the_version() {
        let mut library = library();
        library.hsync.enabled = true;
        // Сеть не готова (например, тестовые хуки): таймер не запускается.
        let _ = library.hsync_note_play();
        assert!(!library.hsync.timer_armed);
        assert_eq!(library.hsync.own_rev, 1);
    }

    #[tokio::test]
    async fn clearing_removes_the_cache_file() {
        let dir = std::env::temp_dir().join(format!("plastinka-hsync-test-{}", std::process::id()));
        let path = dir.join("history_devices.json");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, b"{}").unwrap();
        let state = HistoryState::with_path(Some(path.clone()));
        let cleared = clear_state(state).await.unwrap();
        assert!(!path.exists());
        assert!(cleared.devices().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
