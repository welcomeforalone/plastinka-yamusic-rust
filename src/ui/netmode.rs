//! Приложение и сеть: запись о проверке Плюса, запуск без сети, режим «без
//! сети» и выход из него. Решения — в [`super::nonet`], копии и плеер — в
//! библиотеке.

use std::sync::Arc;
use std::time::Duration;

use iced::Task;

use super::nonet::{self, Start, StartData, Step};
use super::{App, Failure, FailureKind, Message, Problem, Retry, Screen, library};
use crate::api::{self, AccountStatus, OfflinePermit, PassRecord};
use crate::offline::Offline;
use crate::storage::token::{StoredToken, TokenStore};

/// Сколько ждать сервер на «Проверяем подписку», если запись о проверке годна.
const SLOW_CHECK: Duration = Duration::from_secs(10);
/// Как часто проверять, вернулась ли сеть.
const NET_RETRY: Duration = Duration::from_secs(30);
const EXPIRED_NOTE: &str = "Скачанное снова заиграет после подключения к интернету.";

/// Запись о проверке и есть ли копии. Блокирует поток.
fn read_start() -> StartData {
    let record = api::test_record(api::unix_now()).or_else(|| {
        let text = TokenStore::open().ok()?.load_pass()?;
        PassRecord::decode(&text)
    });
    let copies = record.as_ref().is_some_and(|record| {
        Offline::for_account(record.uid)
            .and_then(|store| store.entries().ok())
            .is_some_and(|entries| !entries.is_empty())
    });
    StartData { record, copies }
}

async fn load_start() -> StartData {
    // Хранилище паролей недоступно — как будто записи нет.
    tokio::task::spawn_blocking(read_start)
        .await
        .unwrap_or_default()
}

impl App {
    /// Пока идёт «Проверяем»: долгое молчание сервера не держит, если
    /// скачанное можно играть.
    pub(super) fn watch_slow_check(&self, token: Arc<StoredToken>) -> Task<Message> {
        Task::perform(
            async {
                let data = load_start().await;
                if data.record.is_some() && data.copies {
                    tokio::time::sleep(SLOW_CHECK).await;
                }
                data
            },
            move |data| Message::CheckSlow(token.clone(), data),
        )
    }

    /// Проверка упала по сети: смотрим, можно ли без неё.
    pub(super) fn look_for_offline(
        &self,
        token: Arc<StoredToken>,
        failure: Failure,
    ) -> Task<Message> {
        Task::perform(load_start(), move |data| {
            Message::OfflineStart(token.clone(), failure.clone(), data)
        })
    }

    pub(super) fn check_slow(&mut self, token: Arc<StoredToken>, data: StartData) -> Task<Message> {
        if !matches!(self.screen, Screen::Checking) {
            return Task::none();
        }
        match nonet::start(data, api::unix_now()) {
            Start::Open(permit, record) => self.open_offline(token, permit, record),
            Start::Expired | Start::No => Task::none(),
        }
    }

    pub(super) fn offline_start(
        &mut self,
        token: Arc<StoredToken>,
        failure: &Failure,
        data: StartData,
    ) -> Task<Message> {
        if !matches!(self.screen, Screen::Checking) {
            return Task::none();
        }
        let title = "Нет подключения к интернету";
        match nonet::start(data, api::unix_now()) {
            Start::Open(permit, record) => return self.open_offline(token, permit, record),
            Start::Expired => {
                self.problem(failure, title, Retry::Check(token));
                if let Screen::Problem(problem) = &mut self.screen {
                    problem.text.push(' ');
                    problem.text.push_str(EXPIRED_NOTE);
                }
            }
            Start::No => self.problem(failure, title, Retry::Check(token)),
        }
        Task::none()
    }

    /// Главное окно без сети: только копии.
    fn open_offline(
        &mut self,
        token: Arc<StoredToken>,
        permit: OfflinePermit,
        mut record: PassRecord,
    ) -> Task<Message> {
        // Самое позднее виденное время: часы потом не перевести назад.
        record.seen = record.seen.max(api::unix_now());
        let status = AccountStatus::offline(&permit, &record.name);
        let save = self.save_pass(record);
        let open = self.open_main(token, status, permit);
        let timer = self.net_retry();
        Task::batch([open, save, timer])
    }

    /// Плюс подтверждён сейчас: запоминаем для работы без сети.
    pub(super) fn remember_plus(&mut self, status: &AccountStatus) -> Task<Message> {
        let account = status.account();
        let name = account
            .display_name
            .clone()
            .unwrap_or_else(|| account.name());
        self.save_pass(PassRecord::new(account.uid, name, api::unix_now()))
    }

    fn save_pass(&mut self, record: PassRecord) -> Task<Message> {
        let text = record.encode();
        self.pass = Some(record);
        let Some(text) = text else {
            return Task::none();
        };
        let epoch = TokenStore::pass_epoch();
        Task::perform(
            async move {
                // Не записалось — без сети эта проверка не зачтётся.
                let _ =
                    crate::storage::blocking(move || TokenStore::open()?.save_pass(&text, epoch))
                        .await;
            },
            |()| Message::Noop,
        )
    }

    /// «Плюса нет», 401: без сети больше ничего не играет.
    pub(super) fn forget_plus(&mut self) -> Task<Message> {
        self.pass = None;
        self.net_timer = None;
        Task::perform(
            async {
                let _ = crate::storage::blocking(|| {
                    TokenStore::open()?.forget_pass();
                    Ok(())
                })
                .await;
            },
            |()| Message::Noop,
        )
    }

    /// Следующая проверка через полминуты (вместо прежней).
    fn net_retry(&mut self) -> Task<Message> {
        let (task, handle) =
            Task::perform(tokio::time::sleep(NET_RETRY), |()| Message::NetTick).abortable();
        self.net_timer = Some(handle.abort_on_drop());
        task
    }

    /// Библиотека увидела сетевую ошибку: спрашиваем сервис один раз.
    pub(super) fn probe(&mut self) -> Task<Message> {
        let Screen::Main(library) = &self.screen else {
            return Task::none();
        };
        if self.probing {
            return Task::none();
        }
        let token = library.token();
        let Ok(http) = self.http() else {
            return Task::none();
        };
        let asked = token.clone();
        self.probing = true;
        Task::perform(
            async move {
                api::fetch_status(&http, &token.access_token)
                    .await
                    .map_err(Failure::from)
            },
            move |result| Message::Probed(asked.clone(), result),
        )
    }

    pub(super) fn net_tick(&mut self) -> Task<Message> {
        self.net_timer = None;
        let Screen::Main(library) = &self.screen else {
            return Task::none();
        };
        if !library.is_net_off() {
            return Task::none();
        }
        let (now, uid) = (api::unix_now(), library.account_uid());
        let Some(pass) = self
            .pass
            .as_mut()
            .filter(|pass| pass.allows(now, Some(uid)))
        else {
            return self.pass_expired();
        };
        let save = if pass.touch(now) {
            let record = pass.clone();
            self.save_pass(record)
        } else {
            Task::none()
        };
        Task::batch([save, self.probe()])
    }

    /// 30 дней прошли: плеер останавливается (окно библиотеки убирается).
    fn pass_expired(&mut self) -> Task<Message> {
        let Screen::Main(library) = &self.screen else {
            return Task::none();
        };
        let token = library.token();
        self.net_timer = None;
        self.close_dialog();
        self.screen = Screen::Problem(Problem {
            kind: FailureKind::Offline,
            title: "Нет подключения к интернету".to_owned(),
            text: format!("Прошло больше 30 дней с последней проверки подписки. {EXPIRED_NOTE}"),
            retry: Retry::Check(token),
            retry_at: Some(iced::time::Instant::now() + super::OFFLINE_RETRY),
            show_help: false,
        });
        Task::none()
    }

    pub(super) fn probed(
        &mut self,
        token: &Arc<StoredToken>,
        result: Result<AccountStatus, Failure>,
    ) -> Task<Message> {
        self.probing = false;
        let Screen::Main(library) = &self.screen else {
            return Task::none();
        };
        // Ответ о прежнем входе новому окну не указ.
        if !Arc::ptr_eq(token, &library.token()) {
            return Task::none();
        }
        let (mode, copies) = (library.is_net_off(), library.copies_count() > 0);
        let uid = library.account_uid();
        let now = api::unix_now();
        let pass = self
            .pass
            .as_ref()
            .is_some_and(|pass| pass.allows(now, Some(uid)));
        match nonet::step(mode, nonet::answer(&result), copies, pass) {
            Step::Nothing => {
                if let Screen::Main(library) = &mut self.screen {
                    library.net_confirmed();
                }
                match result {
                    Ok(status) if status.playback_permit().is_some() => self.remember_plus(&status),
                    _ => Task::none(),
                }
            }
            Step::Enter => {
                let Screen::Main(library) = &mut self.screen else {
                    return Task::none();
                };
                if let Some(library::Effect::Toast(text)) = library.go_offline() {
                    self.show_toast(text);
                }
                let flush = self.flush_library();
                Task::batch([flush, self.net_retry()])
            }
            Step::Stay => self.net_retry(),
            Step::Leave => {
                let Ok(status) = result else {
                    return Task::none();
                };
                let Some(permit) = status.playback_permit() else {
                    return Task::none();
                };
                self.net_timer = None;
                let remember = self.remember_plus(&status);
                let Screen::Main(library) = &mut self.screen else {
                    return remember;
                };
                library.go_online(&permit, status);
                self.covers.retry_failed();
                let flush = self.flush_library();
                let sync = self.bind_sync();
                let history = self.bind_history_sync();
                Task::batch([remember, flush, sync, history])
            }
            Step::Paywall => {
                // Плеер уходит вместе с окном библиотеки.
                let token = library.token();
                let Ok(status) = result else {
                    return Task::none();
                };
                self.net_timer = None;
                self.close_dialog();
                self.route(token, status)
            }
            Step::Login => self.relogin(),
            Step::Expired => self.pass_expired(),
        }
    }

    /// Задачи библиотеки после смены режима и всё, что за этим следует.
    fn flush_library(&mut self) -> Task<Message> {
        self.update_library(library::Message::Noop)
    }

    /// Токен больше не принят: запись о проверке стирается, экран входа.
    pub(super) fn relogin(&mut self) -> Task<Message> {
        let forget = self.forget_plus();
        let login = self.start_login(Some("Вход больше не действует. Войдите заново.".to_owned()));
        Task::batch([forget, login])
    }
}
