//! Плагин Steam Deck: программа без окна, команда `deck`. Состояние библиотеки
//! уходит панели строками JSON, команды панели приходят так же. Договор о
//! сообщениях — `packaging/decky/PROTOCOL.md`.
//!
//! Здесь — то, что связано с внешним миром: рантайм, stdin, сигналы и
//! выполнение работ ядра ([`core`]).

mod core;
pub mod proto;

use std::io::{self, BufRead, Write};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};

use iced::Task;
use iced::futures::{Stream, StreamExt};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::task::JoinHandle;

use self::core::{Core, Event, Job, Settings, Stored};
use super::library::{self, Message};
use super::{
    Failure, FailureKind, Prefs, in_storage, load_config, plugin_settings, queue_store, revoke,
};
use crate::api;
use crate::auth::{self, DeviceCode, OAuthApp};
use crate::net;
use crate::storage::config::Config;
use crate::storage::token::{StoredToken, TokenStore};
use crate::storage::{self, AppDirs, StorageError};

/// Сколько ждать хранилище паролей: в игровом режиме оно может зависнуть.
const STORE_WAIT: Duration = Duration::from_secs(5);
/// Сколько при выходе ждать отзыва токенов и очистки.
const EXIT_WAIT: Duration = Duration::from_secs(2);
/// Сколько ждать зависшие фоновые потоки.
const SHUTDOWN_WAIT: Duration = Duration::from_secs(1);

/// Запускает программу плагина. Возвращается, когда панель закрыла stdin.
pub fn run() -> ExitCode {
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(err) => {
            warn(&format!("не удалось запустить асинхронную среду: {err}"));
            return ExitCode::FAILURE;
        }
    };
    runtime.block_on(serve());
    runtime.shutdown_timeout(SHUTDOWN_WAIT);
    ExitCode::SUCCESS
}

fn warn(text: &str) {
    // Не написалось даже в stderr — сообщить некуда.
    let _ = writeln!(io::stderr(), "deck: {text}");
}

async fn settings() -> Settings {
    let config = load_config().await.unwrap_or_else(|err| {
        warn(&format!("настройки не прочитаны, берём обычные: {err}"));
        Config::default()
    });
    let prefs = Prefs::from_config(&config);
    let mut plugins = plugin_settings(&config);
    // Статистика, её синхронизация и цвет волны — про окно.
    plugins.listen_time = false;
    plugins.listen_sync = false;
    plugins.vibe = false;
    Settings {
        plugins,
        quality: prefs.quality,
        normalize: prefs.normalize,
        eq: config.equalizer(),
        wave: api::WaveSettings::from_config(&config.wave_settings),
    }
}

async fn serve() {
    let (events, mut inbox) = unbounded_channel();
    read_stdin(events.clone());
    watch_signals(events.clone());
    let http = net::http_client()
        .map_err(|err| warn(&format!("нет сетевого соединения: {err}")))
        .ok();
    let mut core = Core::new(io::stdout(), http.clone(), settings().await);
    let mut runner = Runner {
        events,
        http,
        login: None,
        farewells: Vec::new(),
    };
    // Ошибка записи — панель закрылась: выходим.
    if core.start(Instant::now()).is_ok() {
        drive(&mut core, &mut runner, &mut inbox).await;
    }
    // Библиотека может закрывать свои потоки и рантаймы: не из async.
    let unsaved = tokio::task::block_in_place(|| core.shutdown());
    if let Some(token) = unsaved {
        runner.run(Job::Revoke(token));
    }
    let farewells = std::mem::take(&mut runner.farewells);
    let _ = tokio::time::timeout(EXIT_WAIT, async {
        for task in farewells {
            let _ = task.await;
        }
    })
    .await;
}

/// Цикл: событие или срок, всё накопившееся, изменения панели, новые работы.
async fn drive<W: Write>(
    core: &mut Core<W>,
    runner: &mut Runner,
    inbox: &mut UnboundedReceiver<Event>,
) {
    while !core.closed() {
        tokio::task::block_in_place(|| {
            for job in core.take_jobs() {
                runner.run(job);
            }
        });
        let event = match core.deadline() {
            Some(at) => match tokio::time::timeout_at(at.into(), inbox.recv()).await {
                Ok(event) => Some(event.unwrap_or(Event::Closed)),
                Err(_) => None,
            },
            None => Some(inbox.recv().await.unwrap_or(Event::Closed)),
        };
        // Библиотека и плеер считают себя вне async: см. `serve`.
        let published = tokio::task::block_in_place(|| {
            let mut next = event;
            while let Some(event) = next {
                core.handle(event, Instant::now());
                next = inbox.try_recv().ok();
            }
            let now = Instant::now();
            core.tick(now);
            if core.closed() {
                Ok(())
            } else {
                core.publish(now)
            }
        });
        if published.is_err() {
            break;
        }
    }
}

/// Команды панели читает отдельный поток: чтение stdin блокирующее.
fn read_stdin(events: UnboundedSender<Event>) {
    let closed = events.clone();
    let reader = move || {
        let mut input = io::stdin().lock();
        let mut line = Vec::new();
        loop {
            line.clear();
            if !matches!(input.read_until(b'\n', &mut line), Ok(read) if read > 0) {
                break;
            }
            if line.trim_ascii().is_empty() {
                continue;
            }
            match serde_json::from_slice(&line) {
                Ok(command) => {
                    if events.send(Event::Command(command)).is_err() {
                        break;
                    }
                }
                // Саму строку не пишем: в ней может быть что угодно.
                Err(_) => warn("непонятная команда пропущена"),
            }
        }
        let _ = events.send(Event::Closed);
    };
    if std::thread::Builder::new()
        .name("plastinka-deck-stdin".to_owned())
        .spawn(reader)
        .is_err()
    {
        warn("не удалось читать команды");
        let _ = closed.send(Event::Closed);
    }
}

/// Сигналы завершения — то же, что конец stdin.
fn watch_signals(events: UnboundedSender<Event>) {
    let interrupted = events.clone();
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            let _ = interrupted.send(Event::Closed);
        }
    });
    #[cfg(unix)]
    tokio::spawn(async move {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut terminate) = signal(SignalKind::terminate()) {
            terminate.recv().await;
            let _ = events.send(Event::Closed);
        }
    });
    #[cfg(not(unix))]
    drop(events);
}

/// Выполняет работы ядра в фоне и возвращает итоги событиями.
struct Runner {
    events: UnboundedSender<Event>,
    http: Option<reqwest::Client>,
    /// Запрос кода или ожидание входа: новый отменяет прежний.
    login: Option<JoinHandle<()>>,
    /// Отзыв и очистка: при выходе их немного ждём.
    farewells: Vec<JoinHandle<()>>,
}

impl Runner {
    fn spawn(&self, work: impl Future<Output = Event> + Send + 'static) -> JoinHandle<()> {
        let events = self.events.clone();
        tokio::spawn(async move {
            // Некому принять — программа уже выходит.
            let _ = events.send(work.await);
        })
    }

    fn forward(&self, stream: impl Stream<Item = Event> + Send + 'static) {
        let events = self.events.clone();
        tokio::spawn(async move {
            let mut stream = std::pin::pin!(stream);
            while let Some(event) = stream.next().await {
                if events.send(event).is_err() {
                    break;
                }
            }
        });
    }

    fn login_job(&mut self, work: impl Future<Output = Event> + Send + 'static) {
        if let Some(previous) = self.login.take() {
            previous.abort();
        }
        self.login = Some(self.spawn(work));
    }

    fn farewell(&mut self, work: impl Future<Output = ()> + Send + 'static) {
        self.farewells.retain(|task| !task.is_finished());
        self.farewells.push(tokio::spawn(work));
    }

    /// Задачи библиотеки: панели нужны только сообщения, прокрутку, фокус и
    /// прочее оконное выбрасываем.
    fn library(&self, epoch: u64, task: Task<Message>) {
        if let Some(stream) = iced_runtime::task::into_stream(task) {
            self.forward(stream.filter_map(move |action| {
                std::future::ready(match action {
                    iced_runtime::Action::Output(message) => Some(Event::Library(epoch, message)),
                    _ => None,
                })
            }));
        }
    }

    fn run(&mut self, job: Job) {
        let http = self.http.clone();
        match job {
            Job::LoadToken(epoch) => {
                self.spawn(async move { Event::Stored(epoch, load_token().await) });
            }
            Job::RequestCode(epoch) => {
                self.login_job(async move { Event::Code(epoch, request_code(http).await) });
            }
            Job::Wait(epoch, app, code) => {
                self.login_job(async move { Event::Token(epoch, wait(http, app, code).await) });
            }
            Job::LoginCheck(epoch, token) => {
                self.spawn(async move {
                    let result = status(http, &token).await;
                    Event::LoginChecked(epoch, token, result)
                });
            }
            Job::Check(epoch, token) => {
                self.spawn(async move {
                    let result = status(http, &token).await;
                    Event::Checked(epoch, token, result)
                });
            }
            Job::Save(epoch, token, account) => {
                self.spawn(async move {
                    let stored = token.clone();
                    let saved = with_store(move || TokenStore::open()?.save(&stored)).await;
                    Event::Saved(epoch, token, account, saved.is_ok())
                });
            }
            Job::Delete(epoch, token) => {
                self.spawn(async move {
                    let result = with_store(|| TokenStore::open()?.delete().map(|_| ())).await;
                    Event::Deleted(epoch, token, result)
                });
            }
            Job::Revoke(token) => {
                if let Some(http) = http {
                    self.farewell(revoke(http, token));
                }
            }
            Job::ForgetHistory => {
                self.farewell(library::forget_history_cache());
                // Офлайн-копии уходят вместе с аккаунтом.
                self.farewell(async {
                    let _ = tokio::task::spawn_blocking(crate::offline::forget_all).await;
                });
            }
            // Нет Плюса: ни сохранённой очереди, ни игры без сети.
            Job::RemoveQueue => self.farewell(async {
                let _ = with_store(|| {
                    TokenStore::open()?.forget_pass();
                    Ok(())
                })
                .await;
                queue_store::remove_in_background(queue_store::system_path()).await;
            }),
            Job::Library(epoch, task) => self.library(epoch, task),
            Job::Audio(epoch, events) => self.forward(
                events
                    .stream()
                    .map(move |event| Event::Library(epoch, Message::Audio(event))),
            ),
        }
    }
}

fn failed(text: &str) -> Failure {
    Failure::new(FailureKind::Other, text)
}

/// Действие с хранилищем паролей, не дольше [`STORE_WAIT`].
async fn with_store<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, StorageError> + Send + 'static,
) -> Result<T, Failure> {
    tokio::time::timeout(STORE_WAIT, in_storage(work))
        .await
        .unwrap_or_else(|_| Err(failed("хранилище паролей не отвечает")))
}

async fn load_token() -> Stored {
    match tokio::time::timeout(STORE_WAIT, super::load_token()).await {
        Ok(Ok(Some(token))) => Stored::Token(token),
        Ok(Ok(None)) => Stored::Empty,
        Ok(Err(_)) => Stored::Failed,
        Err(_) => Stored::Hung,
    }
}

async fn status(
    http: Option<reqwest::Client>,
    token: &StoredToken,
) -> Result<api::AccountStatus, Failure> {
    let http = http.ok_or_else(|| failed("не удалось подготовить сетевое соединение"))?;
    api::fetch_status(&http, &token.access_token)
        .await
        .map_err(Failure::from)
}

/// Код устройства. Хранилище здесь не нужно: без него вход живёт в памяти.
async fn request_code(
    http: Option<reqwest::Client>,
) -> Result<(Arc<OAuthApp>, Arc<DeviceCode>), Failure> {
    let http = http.ok_or_else(|| failed("не удалось подготовить сетевое соединение"))?;
    let path = AppDirs::discover()?.config_file();
    let (config, device_id) = storage::blocking(move || {
        Config::update(&path, |config| {
            let (device_id, _) = config.ensure_device_id();
            (config.clone(), device_id)
        })
    })
    .await?;
    let app = OAuthApp::from_config(&config);
    let code = auth::request_device_code(&http, &app, &device_id).await?;
    Ok((Arc::new(app), Arc::new(code)))
}

async fn wait(
    http: Option<reqwest::Client>,
    app: Arc<OAuthApp>,
    code: Arc<DeviceCode>,
) -> Result<Arc<StoredToken>, Failure> {
    let http = http.ok_or_else(|| failed("не удалось подготовить сетевое соединение"))?;
    auth::wait_for_token(&http, &app, &code)
        .await
        .map(|token| Arc::new(token.into_stored()))
        .map_err(Failure::from)
}
