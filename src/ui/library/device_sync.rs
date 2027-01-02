//! Общая статистика устройств через Yandex DataSync в окне: расписание
//! циклов, строки в «Настройки → Плагины» и блок «Устройства» на экране
//! «Статистика». Сетевая часть и формат записей — в `crate::datasync`; здесь
//! только то, как окно её зовёт и показывает.
//!
//! Работает тем же токеном Музыки, что и всё окно, без отдельного входа.
//! Включена по умолчанию (переключатель в настройках YandexMusicTime), но
//! только при включённом плагине. Объединённые данные только показываются:
//! файл `listen_time.json`, копии и экспорт всегда содержат одни свои данные;
//! исключение — восстановление своих дней из базы (резервная копия), оно
//! сохраняется обычным путём.
//!
//! Все ошибки тихие: только в строке настроек. Ошибки синхронизации не
//! трогают локальную статистику. Расписание не будит окно в простое:
//! единственный таймер (раз в 15 минут) есть, только пока плагин и
//! переключатель включены и доступ не отклонён.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use iced::time::Instant;
use iced::widget::{column, container, row};
use iced::{Alignment, Element, Length, Task};

use super::{App, Effect, Lib, Library, Message};
use crate::datasync::{DataSync, DeviceInfo, SyncError, SyncReport, SyncState};
use crate::plugins::listen_time::{format_long, today_local};
use crate::storage;
use crate::ui::settings::controls::sub_row;
use crate::ui::theme::{self, Style};
use crate::ui::widgets::{self, Kind};

/// Как часто пробуем выгрузить изменившееся.
pub(super) const SYNC_EVERY: Duration = Duration::from_secs(15 * 60);
/// Статистику, открытую позже этого после прошлой синхронизации, обновляем.
const STALE_AFTER: Duration = Duration::from_secs(5 * 60);

#[derive(Clone)]
pub enum Msg {
    /// Синхронизация подготовлена при запуске (или недоступна).
    Opened(Box<Opened>),
    /// Кнопка «Синхронизировать».
    Sync,
    /// Таймер раз в [`SYNC_EVERY`].
    Tick,
    /// Цикл закончился.
    Synced(Box<Cycle>),
    /// Кэш с флагом сброса записан.
    Persisted,
}

/// Итог подготовки. `sync: None` — не удалось подготовить сеть.
#[derive(Clone)]
pub struct Opened {
    sync: Option<Arc<DataSync>>,
    state: SyncState,
}

/// Состояние циклов, вернувшееся из фоновой задачи, и итог.
#[derive(Clone)]
pub struct Cycle {
    state: SyncState,
    report: SyncReport,
}

#[derive(Default)]
pub(super) struct DeviceSync {
    /// Данные этого устройства (идентификатор, имя) уже пришли из настроек.
    device: Option<DeviceInfo>,
    /// Подготовка уже запускалась: второй раз не готовим.
    tried: bool,
    /// Синхронизация; `None` — ещё не готова или не вышло.
    sync: Option<Arc<DataSync>>,
    /// Что известно о других устройствах. `None`, пока идёт подготовка или
    /// цикл: состояние уходит в задачу и возвращается с итогом, копий нет.
    state: Option<SyncState>,
    /// Последняя ошибка цикла; после удачного цикла пропадает.
    error: Option<SyncError>,
    synced_at: Option<u64>,
    /// Когда последний цикл закончился удачно.
    last_ok: Option<Instant>,
    /// Не раньше этого момента автоматически не пробуем (ответ «позже»).
    retry_after: Option<Instant>,
    /// Яндекс не дал доступ: до следующего запуска таймер молчит, кнопка
    /// пробует снова.
    denied: bool,
    /// Какая версия своих данных ушла в базу; `None` — ничего не уходило.
    synced_rev: Option<u64>,
    /// Версия своих данных на старте идущего цикла.
    pending_rev: u64,
    /// Статистику сбросили, а состояние сейчас занято циклом: флаг ляжет в
    /// кэш, когда оно вернётся.
    reset_pending: bool,
}

/// Почему просят цикл.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Reason {
    /// Запуск, включение плагина или переключателя.
    Start,
    /// Таймер.
    Timer,
    /// Открыли «Статистику».
    OpenStats,
    /// Кнопка «Синхронизировать».
    Button,
}

/// Что известно в момент решения.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Facts {
    /// Плагин и переключатель включены, статистика прочитана.
    pub enabled: bool,
    /// Идёт подготовка или цикл.
    pub busy: bool,
    /// Свои данные изменились с прошлой выгрузки или прошлый цикл не удался.
    pub changed: bool,
    /// Сколько прошло после последнего удачного цикла.
    pub since_ok: Option<Duration>,
    /// DataSync просил подождать, и срок не вышел.
    pub waiting: bool,
    /// Яндекс не дал доступ (в этом запуске).
    pub denied: bool,
}

/// Нужен ли цикл. Не больше одного цикла сразу; выключено — никогда; после
/// «позже» и отказа в доступе автоматически ждём (кнопка и запуск — нет).
pub(super) fn should_sync(reason: Reason, facts: &Facts) -> bool {
    if !facts.enabled || facts.busy {
        return false;
    }
    let quiet = facts.waiting || facts.denied;
    match reason {
        Reason::Start | Reason::Button => true,
        Reason::Timer => facts.changed && !quiet,
        Reason::OpenStats => !quiet && facts.since_ok.is_none_or(|ago| ago > STALE_AFTER),
    }
}

/// Нужна ли выгрузка при выходе: есть что выгружать и ничего не мешает.
pub(super) fn exit_needed(facts: &Facts) -> bool {
    facts.enabled && !facts.busy && facts.changed && !facts.waiting && !facts.denied
}

/// Текст строки состояния. `synced` — время последнего удачного цикла
/// «ЧЧ:ММ», `others` — сколько других устройств.
pub(super) fn row_text(
    busy: bool,
    synced: Option<&str>,
    others: usize,
    error: Option<&SyncError>,
) -> String {
    if let Some(error) = error {
        return error.to_string();
    }
    if busy {
        return "Синхронизируем…".to_owned();
    }
    let mut parts = Vec::new();
    match synced {
        Some(time) => parts.push(format!("Обновлено {time}")),
        None => parts.push("Ещё не синхронизировали".to_owned()),
    }
    if others == 0 {
        parts.push("других устройств пока нет".to_owned());
    } else {
        // Вместе с этим устройством: как в блоке «Устройства» на экране статистики.
        parts.push(format!("устройств: {}", others + 1));
    }
    parts.join(" · ")
}

/// Местное время по Unix-времени.
fn local_text(unix: u64, pattern: &str) -> Option<String> {
    let secs = i64::try_from(unix).ok()?;
    let at = chrono::DateTime::from_timestamp(secs, 0)?;
    Some(at.with_timezone(&chrono::Local).format(pattern).to_string())
}

/// Название системы для списка устройств.
fn platform_title(platform: &str) -> String {
    match platform {
        "windows" => "Windows".to_owned(),
        "linux" => "Linux".to_owned(),
        "macos" => "macOS".to_owned(),
        "android" => "Android".to_owned(),
        other => other.to_owned(),
    }
}

/// Готовит синхронизацию: сеть и кэш других устройств (блокирующее чтение
/// файла — в отдельном потоке).
async fn open(device: DeviceInfo) -> Opened {
    let sync = DataSync::open(device).ok().map(Arc::new);
    let state = storage::blocking(|| Ok(SyncState::load()))
        .await
        .unwrap_or_default();
    Opened { sync, state }
}

impl Library {
    /// Данные этого устройства пришли из настроек: можно готовить синхронизацию.
    pub fn sync_set_device(&mut self, device: DeviceInfo) -> Task<Message> {
        if self.dsync.device.is_none() {
            self.dsync.device = Some(device);
        }
        self.sync_open_if_needed()
    }

    /// Синхронизация готовится один раз и только при включённых плагине и
    /// переключателе.
    pub(super) fn sync_open_if_needed(&mut self) -> Task<Message> {
        if !self.listen.enabled || !self.plugins.listen_sync || self.dsync.tried {
            return Task::none();
        }
        let Some(device) = self.dsync.device.clone() else {
            return Task::none();
        };
        self.dsync.tried = true;
        Task::perform(open(device), |opened| {
            Message::DeviceSync(Msg::Opened(Box::new(opened)))
        })
    }

    /// Переключатель «Синхронизировать между устройствами» изменился.
    pub(super) fn sync_switched(&mut self) -> Task<Message> {
        if self.plugins.listen_sync {
            if let Some(state) = &self.dsync.state {
                let devices = state.devices();
                let own = self.sync_own_id();
                self.listen.set_others(&own, devices);
            }
            return Task::batch([self.sync_open_if_needed(), self.sync_start(Reason::Button)]);
        }
        // Выключили: на экране снова только это устройство.
        self.listen.set_others("", Vec::new());
        Task::none()
    }

    fn sync_own_id(&self) -> String {
        self.dsync
            .device
            .as_ref()
            .map(|device| device.id.clone())
            .unwrap_or_default()
    }

    fn sync_facts(&self, now: Instant) -> Facts {
        let sync = &self.dsync;
        Facts {
            enabled: self.listen.enabled && self.listen.loaded && self.plugins.listen_sync,
            busy: sync.state.is_none() || sync.sync.is_none(),
            changed: sync.synced_rev != Some(self.listen.rev()) || sync.error.is_some(),
            since_ok: sync.last_ok.map(|at| now.saturating_duration_since(at)),
            waiting: sync.retry_after.is_some_and(|until| now < until),
            denied: sync.denied,
        }
    }

    /// Запускает цикл, если расписание разрешает. Состояние других устройств
    /// уходит в задачу и возвращается с итогом: второго цикла параллельно нет.
    pub(super) fn sync_start(&mut self, reason: Reason) -> Task<Message> {
        if self.net_off || !should_sync(reason, &self.sync_facts(Instant::now())) {
            return Task::none();
        }
        let Some(sync) = self.dsync.sync.clone() else {
            return Task::none();
        };
        let Some(mut state) = self.dsync.state.take() else {
            return Task::none();
        };
        let token = self.token.access_token.clone();
        let local = self.listen.local().clone();
        self.dsync.pending_rev = self.listen.rev();
        Task::perform(
            async move {
                let report = sync.sync(&token, &mut state, &local).await;
                Cycle { state, report }
            },
            |cycle| Message::DeviceSync(Msg::Synced(Box::new(cycle))),
        )
    }

    /// Таймер раз в 15 минут: пока плагин и переключатель включены и доступ
    /// не отклонён.
    pub(super) fn sync_subscription(&self) -> iced::Subscription<App> {
        if self.listen.enabled && self.plugins.listen_sync && !self.dsync.denied {
            iced::time::every(SYNC_EVERY).map(|_| Lib(Message::DeviceSync(Msg::Tick)))
        } else {
            iced::Subscription::none()
        }
    }

    /// Выгрузка при выходе (окно ограничивает её по времени): только если свои
    /// данные изменились и цикл сейчас не идёт.
    pub fn sync_exit(&mut self) -> Option<Pin<Box<dyn Future<Output = ()> + Send>>> {
        if !exit_needed(&self.sync_facts(Instant::now())) {
            return None;
        }
        let sync = self.dsync.sync.clone()?;
        let mut state = self.dsync.state.take()?;
        let token = self.token.access_token.clone();
        let local = self.listen.local().clone();
        Some(Box::pin(async move {
            let _ = sync.sync(&token, &mut state, &local).await;
        }))
    }

    /// Статистику сбросили явно: свои дни в базе нужно удалить, а не
    /// восстановить. Флаг ляжет в кэш сразу или когда вернётся состояние.
    pub(super) fn sync_note_reset(&mut self) -> Task<Message> {
        // Синхронизация ещё не готовилась (переключатель выключен): флаг
        // кладём в кэш на диске сами, иначе при включении свои дни вернулись бы.
        if !self.dsync.tried && self.dsync.state.is_none() {
            return Task::perform(
                async {
                    let mut state = storage::blocking(|| Ok(SyncState::load()))
                        .await
                        .unwrap_or_default();
                    state.mark_reset();
                    state.persist().await;
                },
                |()| Message::DeviceSync(Msg::Persisted),
            );
        }
        self.dsync.reset_pending = true;
        self.sync_apply_reset()
    }

    fn sync_apply_reset(&mut self) -> Task<Message> {
        if !self.dsync.reset_pending {
            return Task::none();
        }
        let Some(state) = self.dsync.state.as_mut() else {
            return Task::none();
        };
        self.dsync.reset_pending = false;
        state.mark_reset();
        let copy = state.clone();
        Task::perform(async move { copy.persist().await }, |()| {
            Message::DeviceSync(Msg::Persisted)
        })
    }

    fn sync_apply(&mut self, cycle: Cycle) -> (Task<Message>, Option<Effect>) {
        let Cycle { state, report } = cycle;
        let now = Instant::now();
        self.dsync.state = Some(state);
        let own = self.sync_own_id();
        self.listen.set_others(&own, report.devices);
        self.dsync.synced_at = report.synced_at;
        // Свои дни из базы поднимают локальную статистику, но не после явного
        // сброса: его удаление ещё впереди.
        let mut effect = None;
        if let Some(restored) = report.restored
            && !self.dsync.reset_pending
            && self.listen.apply_restored(restored)
        {
            effect = Some(Effect::Toast(
                "Статистика дополнена данными из синхронизации".to_owned(),
            ));
        }
        match report.error {
            None => {
                self.dsync.error = None;
                self.dsync.last_ok = Some(now);
                self.dsync.synced_rev = Some(self.dsync.pending_rev);
                self.dsync.retry_after = None;
                self.dsync.denied = false;
            }
            Some(error) => {
                self.dsync.retry_after = error.retry_after().map(|wait| now + wait);
                self.dsync.denied = error.is_denied();
                self.dsync.error = Some(error);
            }
        }
        (self.sync_apply_reset(), effect)
    }

    pub(super) fn sync_msg(&mut self, msg: Msg) -> (Task<Message>, Option<Effect>) {
        match msg {
            Msg::Opened(opened) => {
                let Opened { sync, state } = *opened;
                self.dsync.sync = sync;
                let own = self.sync_own_id();
                self.listen.set_others(&own, state.devices());
                self.dsync.synced_at = state.synced_at();
                self.dsync.state = Some(state);
                let reset = self.sync_apply_reset();
                (Task::batch([reset, self.sync_start(Reason::Start)]), None)
            }
            Msg::Tick => (self.sync_start(Reason::Timer), None),
            Msg::Sync => (self.sync_start(Reason::Button), None),
            Msg::Synced(cycle) => self.sync_apply(*cycle),
            Msg::Persisted => (Task::none(), None),
        }
    }

    /// Строка состояния и кнопка в настройках плагина. `None`, если
    /// переключатель выключен.
    pub(super) fn sync_settings_row(&self) -> Option<Element<'_, App>> {
        if !self.plugins.listen_sync {
            return None;
        }
        let sync = &self.dsync;
        let (hint, button) = if sync.tried && sync.sync.is_none() && sync.state.is_some() {
            (
                "Не удалось подготовить сетевое соединение".to_owned(),
                false,
            )
        } else {
            let busy = sync.state.is_none() || sync.sync.is_none();
            let synced = sync.synced_at.and_then(|unix| local_text(unix, "%H:%M"));
            let text = row_text(
                busy,
                synced.as_deref(),
                self.listen.others().len(),
                sync.error.as_ref(),
            );
            (text, !busy)
        };
        let control = widgets::action(
            Kind::OnCard,
            None,
            "Синхронизировать",
            button.then_some(Lib(Message::DeviceSync(Msg::Sync))),
        );
        Some(sub_row("Состояние синхронизации", hint, control))
    }

    /// Блок «Устройства» на экране «Статистика»: это устройство и остальные
    /// из базы. `None`, если других устройств нет.
    pub(super) fn sync_devices_block(&self) -> Option<Element<'_, App>> {
        let others = self.listen.others();
        if others.is_empty() {
            return None;
        }
        let today = today_local();
        let mut rows = column![].spacing(12);
        if let Some(device) = &self.dsync.device {
            let total = self.listen.local().totals(today).total;
            rows = rows.push(device_row(
                &device.name,
                format!("{} · это устройство", platform_title(&device.platform)),
                total,
                None,
            ));
        }
        for device in others {
            rows = rows.push(device_row(
                &device.info.name,
                platform_title(&device.info.platform),
                device.stats.totals(today).total,
                local_text(device.updated, "%d.%m %H:%M"),
            ));
        }
        Some(
            column![
                theme::line("Устройства", Style::Title, theme::text_primary()),
                container(rows)
                    .padding([14, 16])
                    .width(Length::Fill)
                    .style(widgets::card_style),
            ]
            .spacing(12)
            .into(),
        )
    }
}

/// Строка устройства: имя и система слева, «всего» и время обновления справа.
fn device_row<'a>(
    name: &str,
    caption: String,
    total: u64,
    updated: Option<String>,
) -> Element<'a, App> {
    let mut right = column![theme::line(
        format!("всего {}", format_long(total)),
        Style::Body,
        theme::text_primary()
    )]
    .spacing(2)
    .align_x(Alignment::End);
    if let Some(updated) = updated {
        right = right.push(theme::line(
            format!("обновлено {updated}"),
            Style::Secondary,
            theme::text_tertiary(),
        ));
    }
    row![
        column![
            theme::line(name.to_owned(), Style::BodyStrong, theme::text_primary()),
            theme::line(caption, Style::Secondary, theme::text_tertiary()),
        ]
        .spacing(2)
        .width(Length::Fill),
        right,
    ]
    .spacing(16)
    .align_y(Alignment::Center)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> Facts {
        Facts {
            enabled: true,
            busy: false,
            changed: false,
            since_ok: None,
            waiting: false,
            denied: false,
        }
    }

    #[test]
    fn nothing_runs_when_disabled_or_busy() {
        for reason in [
            Reason::Start,
            Reason::Timer,
            Reason::OpenStats,
            Reason::Button,
        ] {
            let mut f = facts();
            f.changed = true;
            f.enabled = false;
            assert!(!should_sync(reason, &f), "выключено: {reason:?}");
            let mut f = facts();
            f.busy = true;
            assert!(!should_sync(reason, &f), "цикл уже идёт: {reason:?}");
        }
    }

    #[test]
    fn start_and_button_always_run_when_allowed() {
        let mut f = facts();
        f.waiting = true;
        f.denied = true;
        f.since_ok = Some(Duration::from_secs(1));
        assert!(should_sync(Reason::Start, &f));
        assert!(
            should_sync(Reason::Button, &f),
            "кнопка не ждёт retry_after и повторяет после отказа"
        );
    }

    #[test]
    fn timer_needs_changes_and_respects_waiting_and_denial() {
        let mut f = facts();
        assert!(!should_sync(Reason::Timer, &f), "ничего не менялось");
        f.changed = true;
        assert!(should_sync(Reason::Timer, &f));
        f.waiting = true;
        assert!(!should_sync(Reason::Timer, &f), "DataSync просил подождать");
        f.waiting = false;
        f.denied = true;
        assert!(!should_sync(Reason::Timer, &f), "доступ отклонён");
    }

    #[test]
    fn opening_stats_refreshes_only_when_stale() {
        let mut f = facts();
        assert!(
            should_sync(Reason::OpenStats, &f),
            "ещё не синхронизировали"
        );
        f.since_ok = Some(Duration::from_secs(4 * 60));
        assert!(!should_sync(Reason::OpenStats, &f));
        f.since_ok = Some(Duration::from_secs(5 * 60 + 1));
        assert!(should_sync(Reason::OpenStats, &f));
        f.waiting = true;
        assert!(!should_sync(Reason::OpenStats, &f));
        f.waiting = false;
        f.denied = true;
        assert!(!should_sync(Reason::OpenStats, &f));
    }

    #[test]
    fn exit_uploads_only_changes_when_free() {
        let mut f = facts();
        assert!(!exit_needed(&f));
        f.changed = true;
        assert!(exit_needed(&f));
        for broken in [
            Facts {
                enabled: false,
                ..f
            },
            Facts { busy: true, ..f },
            Facts { waiting: true, ..f },
            Facts { denied: true, ..f },
        ] {
            assert!(!exit_needed(&broken));
        }
    }

    #[test]
    fn row_text_for_each_state() {
        assert_eq!(
            row_text(false, None, 0, None),
            "Ещё не синхронизировали · других устройств пока нет"
        );
        assert_eq!(
            row_text(false, Some("14:32"), 0, None),
            "Обновлено 14:32 · других устройств пока нет"
        );
        assert_eq!(
            row_text(false, Some("14:32"), 2, None),
            "Обновлено 14:32 · устройств: 3"
        );
        assert_eq!(row_text(true, Some("14:32"), 2, None), "Синхронизируем…");
        // Ошибки — только текстом в этой строке.
        assert_eq!(
            row_text(false, Some("14:32"), 2, Some(&SyncError::Denied)),
            "Яндекс не дал доступ к синхронизации"
        );
        assert_eq!(
            row_text(false, None, 0, Some(&SyncError::Unavailable)),
            "Не удалось связаться с Яндексом, повторим позже"
        );
        assert_eq!(
            row_text(false, None, 0, Some(&SyncError::TooLarge)),
            "Данных слишком много для синхронизации"
        );
        assert_eq!(
            row_text(false, None, 0, Some(&SyncError::RateLimited)),
            "DataSync временно недоступен, повторим позже"
        );
    }

    #[test]
    fn platform_names() {
        assert_eq!(platform_title("windows"), "Windows");
        assert_eq!(platform_title("macos"), "macOS");
        assert_eq!(platform_title("haiku"), "haiku");
    }

    #[test]
    fn local_time_formats_and_rejects_garbage() {
        let text = local_text(1_764_870_316, "%H:%M").unwrap();
        assert_eq!(text.len(), 5);
        assert!(text.contains(':'));
        assert!(local_text(u64::MAX, "%H:%M").is_none());
    }
}
