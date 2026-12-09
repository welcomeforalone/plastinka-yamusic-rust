//! Скачивание треков в окне: «Скачать» в меню трека и плеера, «Скачать всё»
//! на страницах списков, раздел «Настройки → Скачивание».
//!
//! Только по явному действию пользователя и только в его папку. Папки по
//! умолчанию нет: первое «Скачать» открывает выбор папки. Звук берётся тем же
//! путём, что у плеера (`Library::decide`): копия недоступного трека, замена
//! FckCensor. Свой локальный файл FckCensor не копируется. Сама работа — в
//! `crate::download`; здесь очередь («не больше двух сразу»), диалог выбора
//! папки и сообщения.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use iced::task::Handle;
use iced::widget::{Space, row, tooltip};
use iced::{Alignment, Element, Task};

use super::{App, Effect, Lib, Library, Message};
use crate::api::{self, Track};
use crate::download::queue::{Done, Queue};
use crate::download::{self, Context, DownloadError, Job, Outcome, Source, name, tags};
use crate::net;
use crate::player::Sound;
use crate::plugins::fckcensor::Decision;
use crate::texts::sentence;
use crate::ui::icons::Icon;
use crate::ui::queue::ListKey;
use crate::ui::settings::Entry;
use crate::ui::settings::controls::setting_row;
use crate::ui::widgets::{self, Kind};

/// Состояние скачивания в окне.
#[derive(Default)]
pub(super) struct Downloads {
    /// Папка пользователя; `None` — ещё не выбрана.
    dir: Option<PathBuf>,
    queue: Queue<Job>,
    /// Номера треков в текущей очереди: один трек не качается дважды.
    known: HashSet<String>,
    /// Задания, которые ждут выбора папки или её проверки.
    pending: Vec<Job>,
    /// Сколько треков из запроса пропущено сразу (нет звука).
    pending_skipped: usize,
    /// Окно выбора папки открыто.
    picking: bool,
    /// Клиент для звука (без общего таймаута), создаётся при первом скачивании.
    audio_http: Option<reqwest::Client>,
    /// Флаг отмены текущей пачки: его видят блокирующие записи файлов.
    cancel: Arc<AtomicBool>,
    /// Номер пачки: поздний `Done` отменённой пачки не портит счётчики новой.
    generation: u64,
    /// Ручки идущих заданий. `abort_on_drop`: когда библиотека уничтожается
    /// (выход из аккаунта), скачивание прерывается само.
    handles: Vec<Handle>,
}

impl Downloads {
    /// Останавливает пачку: флаг отмены, прерывание заданий, чистый лист
    /// (кроме счётчиков очереди) и новое поколение с новым флагом.
    fn stop_batch(&mut self) {
        self.cancel.store(true, Ordering::SeqCst);
        for handle in self.handles.drain(..) {
            handle.abort();
        }
        self.cancel = Arc::new(AtomicBool::new(false));
        self.generation = self.generation.wrapping_add(1);
        self.pending.clear();
        self.pending_skipped = 0;
        self.known.clear();
    }
}

/// Чем кончилось задание: то, что нужно окну (ошибка без токена и ссылок).
#[derive(Clone)]
pub struct Report {
    done: Done,
    error: Option<String>,
    unauthorized: bool,
}

#[derive(Clone)]
pub enum Msg {
    /// «Скачать» для одного трека.
    Track(Track),
    /// «Скачать всё» для списка.
    List(ListKey),
    /// Папка проверена: `Ok` — можно писать.
    Checked(Result<(), String>),
    /// «Изменить…»: открыть выбор папки.
    Pick,
    /// Выбор папки закончился (`None` — отмена).
    Picked(Option<PathBuf>),
    /// «Открыть папку».
    Open,
    /// «Отменить» в «Настройки → Скачивание».
    Cancel,
    /// Закончилось задание трека `id` пачки с номером `generation`.
    Done(String, u64, Report),
}

/// Кнопка «Скачать всё». Нет подписки или треков для скачивания — кнопки нет
/// или она неактивна.
pub(super) fn download_all_action<'a>(
    key: &ListKey,
    shown: bool,
    enabled: bool,
) -> Element<'a, App> {
    if !shown {
        return Space::new().into();
    }
    widgets::action(
        Kind::Secondary,
        Some(Icon::Download),
        "Скачать всё",
        enabled.then(|| Lib(Message::Download(Msg::List(key.clone())))),
    )
}

/// «Скачать всё» круглой кнопкой со значком и подсказкой (узкая шапка).
pub(super) fn download_all_icon<'a>(key: &ListKey, shown: bool, enabled: bool) -> Element<'a, App> {
    if !shown {
        return Space::new().into();
    }
    widgets::with_tooltip(
        widgets::icon_button(
            Icon::Download,
            widgets::Size::M,
            false,
            enabled.then(|| Lib(Message::Download(Msg::List(key.clone())))),
        ),
        "Скачать всё",
        tooltip::Position::Top,
    )
}

/// Расширение списка кнопок страницы: «Слушать», «Перемешать» и «Скачать всё».
pub(super) fn with_download<'a>(
    buttons: Element<'a, App>,
    all: Element<'a, App>,
) -> Element<'a, App> {
    row![buttons, all]
        .spacing(10)
        .align_y(Alignment::Center)
        .into()
}

impl Library {
    /// Папка скачивания (`config.toml`); приходит от приложения.
    pub fn set_download_dir(&mut self, dir: Option<PathBuf>) {
        self.dl.dir = dir;
    }

    /// Можно ли скачивать: Плюс подтверждён (правило 2) и есть сеть.
    pub(super) fn can_download(&self) -> bool {
        matches!(self.status.subscription(), api::Subscription::Active(_)) && self.http.is_some()
    }

    /// Задание на трек или `None`, если звука нет: недоступен без замены или
    /// заменён своим файлом (его не копируем).
    fn download_job(&self, track: &Track) -> Option<Job> {
        let source = match self.decide(track) {
            Decision::Play(Sound::Track(id)) => Source::Track(id),
            Decision::Play(Sound::Url(url)) => Source::Url(url),
            Decision::Search => Source::Search(Box::new(track.clone())),
            Decision::Play(Sound::File(_)) | Decision::Silent => return None,
        };
        // Теги и имя — как трек показан: с названием без цензуры от FckCensor.
        let shown = self.shown(track);
        let artists = shown.artists_text();
        let title = shown.display_title();
        Some(Job {
            id: track.id.clone(),
            source,
            label: format!("{artists} — {title}"),
            stem: name::file_stem(&artists, &title),
            tags: tags::Tags {
                title,
                artist: artists,
                album: shown
                    .album_title
                    .clone()
                    .or_else(|| track.album_title.clone()),
                ..tags::Tags::default()
            },
            cover: shown.cover_uri.clone().or_else(|| track.cover_uri.clone()),
        })
    }

    /// Запрос «скачать эти треки».
    fn download_request(&mut self, tracks: &[Track]) -> (Task<Message>, Option<Effect>) {
        if !self.can_download() {
            return (Task::none(), None);
        }
        let mut jobs = Vec::new();
        let mut skipped = 0;
        for track in tracks {
            match self.download_job(track) {
                Some(job) => jobs.push(job),
                None => skipped += 1,
            }
        }
        if jobs.is_empty() {
            let text = match tracks {
                [track] => format!(
                    "«{}» нельзя скачать: у трека нет звука для скачивания",
                    self.shown(track).display_title()
                ),
                _ => "Нечего скачивать: у этих треков нет звука для скачивания".to_owned(),
            };
            return (Task::none(), Some(Effect::Toast(text)));
        }
        self.dl.pending.extend(jobs);
        self.dl.pending_skipped += skipped;
        if self.dl.picking {
            // Выбор папки уже открыт: задания дождутся его.
            return (Task::none(), None);
        }
        match self.dl.dir.clone() {
            None => (self.pick_dir(), None),
            Some(dir) => (check_dir(dir), None),
        }
    }

    /// Системное окно выбора папки.
    fn pick_dir(&mut self) -> Task<Message> {
        if self.dl.picking {
            return Task::none();
        }
        self.dl.picking = true;
        let start = self.dl.dir.clone();
        Task::perform(
            async move {
                let mut dialog =
                    rfd::AsyncFileDialog::new().set_title("Папка для скачанных треков");
                if let Some(start) = start.filter(|dir| dir.is_dir()) {
                    dialog = dialog.set_directory(start);
                }
                dialog
                    .pick_folder()
                    .await
                    .map(|folder| folder.path().to_path_buf())
            },
            |path| Message::Download(Msg::Picked(path)),
        )
    }

    /// Ждавшие задания идут в очередь.
    fn download_begin(&mut self) -> (Task<Message>, Option<Effect>) {
        if self.drop_if_plus_lost() {
            return (Task::none(), None);
        }
        let jobs = std::mem::take(&mut self.dl.pending);
        for _ in 0..std::mem::take(&mut self.dl.pending_skipped) {
            self.dl.queue.skip();
        }
        for job in jobs {
            if self.dl.known.insert(job.id.clone()) {
                self.dl.queue.push(job);
            }
        }
        let task = self.download_pump();
        let text = self.dl.queue.progress_text();
        (task, Some(Effect::Toast(text)))
    }

    /// Плюс или сеть пропали посреди пачки: тихая отмена, без итога.
    /// `true` — очередь сброшена.
    fn drop_if_plus_lost(&mut self) -> bool {
        if self.can_download() {
            return false;
        }
        let busy = !self.dl.queue.is_idle() || !self.dl.pending.is_empty();
        if busy {
            self.dl.stop_batch();
            self.dl.queue = Queue::default();
        }
        busy
    }

    /// «Отменить»: ждущие выброшены, идущие прерваны, итог одним сообщением.
    /// Если ничего не идёт и не ждёт — ничего не делает.
    fn download_cancel(&mut self) -> (Task<Message>, Option<Effect>) {
        let started = !self.dl.queue.is_idle();
        if !started && self.dl.pending.is_empty() {
            return (Task::none(), None);
        }
        self.dl.stop_batch();
        let text = if started {
            self.dl.queue.cancel();
            let text = sentence(&self.dl.queue.summary());
            self.dl.queue.reset_if_idle();
            text
        } else {
            // Пачка ещё не начиналась: ждала выбора или проверки папки.
            "Скачивание отменено.".to_owned()
        };
        (Task::none(), Some(Effect::Toast(text)))
    }

    /// Запускает задания, пока идёт меньше двух.
    fn download_pump(&mut self) -> Task<Message> {
        if self.drop_if_plus_lost() {
            return Task::none();
        }
        let ready = self.dl.queue.start_ready();
        if ready.is_empty() {
            return Task::none();
        }
        let (Some(http), Some(dir)) = (self.http.clone(), self.dl.dir.clone()) else {
            return Task::none();
        };
        let audio_http = match &self.dl.audio_http {
            Some(client) => client.clone(),
            None => match net::audio_client() {
                Ok(client) => {
                    self.dl.audio_http = Some(client.clone());
                    client
                }
                Err(_) => return Task::none(),
            },
        };
        let ctx = Arc::new(Context {
            http,
            audio_http,
            token: self.token.access_token.clone(),
            quality: self.quality,
            dir,
            cancel: self.dl.cancel.clone(),
        });
        let generation = self.dl.generation;
        let mut tasks = Vec::new();
        for job in ready {
            let ctx = ctx.clone();
            let (task, handle) = Task::perform(
                async move {
                    let outcome = download::run(&ctx, &job).await;
                    (job.id, report(outcome))
                },
                move |(id, report)| Message::Download(Msg::Done(id, generation, report)),
            )
            .abortable();
            self.dl.handles.push(handle.abort_on_drop());
            tasks.push(task);
        }
        Task::batch(tasks)
    }

    pub(super) fn download_update(&mut self, msg: Msg) -> (Task<Message>, Option<Effect>) {
        match msg {
            Msg::Track(track) => {
                self.menu = None;
                self.download_request(std::slice::from_ref(&track))
            }
            Msg::List(key) => {
                let Some(tracks) = self.list_tracks(&key) else {
                    return (Task::none(), None);
                };
                self.download_request(&tracks)
            }
            Msg::Checked(result) => {
                if self.dl.pending.is_empty() {
                    return (Task::none(), None);
                }
                match result {
                    Ok(()) => self.download_begin(),
                    Err(text) => {
                        let toast =
                            format!("Папка для скачивания недоступна: {text}. Выберите другую");
                        (self.pick_dir(), Some(Effect::Toast(toast)))
                    }
                }
            }
            Msg::Pick => (self.pick_dir(), None),
            Msg::Picked(path) => {
                self.dl.picking = false;
                let Some(path) = path else {
                    // Отмена: ничего не скачивается.
                    self.dl.pending.clear();
                    self.dl.pending_skipped = 0;
                    return (Task::none(), None);
                };
                self.dl.dir = Some(path.clone());
                let task = if self.dl.pending.is_empty() {
                    Task::none()
                } else {
                    check_dir(path.clone())
                };
                (task, Some(Effect::DownloadDir(path)))
            }
            Msg::Open => {
                let Some(dir) = self.dl.dir.clone() else {
                    return (Task::none(), None);
                };
                let effect = open::that_detached(&dir).err().map(|_| {
                    Effect::Toast("Не удалось открыть папку. Откройте её в проводнике".to_owned())
                });
                (Task::none(), effect)
            }
            Msg::Cancel => self.download_cancel(),
            Msg::Done(_id, generation, report) => {
                if generation != self.dl.generation {
                    // Хвост отменённой пачки: счётчики уже другие.
                    return (Task::none(), None);
                }
                self.dl.queue.finish(report.done, report.error);
                let mut effect = None;
                if report.unauthorized {
                    self.dl.queue.clear_waiting();
                    effect = Some(Effect::Relogin);
                }
                if self.drop_if_plus_lost() {
                    return (Task::none(), None);
                }
                let task = self.download_pump();
                if self.dl.queue.is_idle() {
                    self.dl.handles.clear();
                    if effect.is_none() {
                        effect = Some(Effect::Toast(sentence(&self.dl.queue.summary())));
                    }
                    self.dl.queue.reset_if_idle();
                    self.dl.known.clear();
                } else if effect.is_none() {
                    effect = Some(Effect::Toast(self.dl.queue.progress_text()));
                }
                (task, effect)
            }
        }
    }

    /// Раздел «Настройки → Скачивание».
    pub(in crate::ui) fn download_entries(&self) -> Vec<Entry<'_>> {
        let dir_hint = match &self.dl.dir {
            Some(dir) => dir.display().to_string(),
            None => "Не выбрана. Выбрать папку предложат при первом «Скачать»".to_owned(),
        };
        let dir_control: Element<'_, App> = row![
            widgets::action(
                Kind::Secondary,
                None,
                "Изменить…",
                Some(Lib(Message::Download(Msg::Pick))),
            ),
            widgets::action(
                Kind::Secondary,
                None,
                "Открыть папку",
                self.dl
                    .dir
                    .is_some()
                    .then(|| Lib(Message::Download(Msg::Open))),
            ),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .into();
        let status = if self.dl.queue.is_idle() {
            "Скачать можно из меню трека (правый щелчок или «⋯» в плеере) и кнопкой \
             «Скачать всё» на странице альбома, плейлиста и в «Мне нравится». Файл получает \
             теги и обложку; уже скачанные треки пропускаются"
                .to_owned()
        } else {
            self.dl.queue.progress_text()
        };
        // «Отменить» — пока пачка идёт или ждёт выбора и проверки папки.
        let cancel_control: Element<'_, App> =
            if !self.dl.queue.is_idle() || !self.dl.pending.is_empty() {
                widgets::action(
                    Kind::Secondary,
                    None,
                    "Отменить",
                    Some(Lib(Message::Download(Msg::Cancel))),
                )
            } else {
                Space::new().into()
            };
        vec![
            Entry::new(
                "Папка для скачивания",
                dir_hint.clone(),
                "скачать загрузка папка каталог сохранить",
                setting_row("Папка для скачивания", dir_hint, dir_control),
            ),
            Entry::new(
                "Скачивание треков",
                status.clone(),
                "скачать загрузка трек альбом плейлист теги обложка flac mp3",
                setting_row("Скачивание треков", status, cancel_control),
            ),
        ]
    }
}

/// Проверка папки (запись пробного файла) вне основного потока.
fn check_dir(dir: PathBuf) -> Task<Message> {
    Task::perform(
        async move {
            tokio::task::spawn_blocking(move || download::check_dir(&dir))
                .await
                .unwrap_or_else(|_| Err("проверка прервалась".to_owned()))
        },
        |result| Message::Download(Msg::Checked(result)),
    )
}

fn report(outcome: Outcome) -> Report {
    match outcome {
        Outcome::Saved { .. } => Report {
            done: Done::Saved,
            error: None,
            unauthorized: false,
        },
        Outcome::Exists => Report {
            done: Done::Existed,
            error: None,
            unauthorized: false,
        },
        Outcome::Failed(DownloadError::Unauthorized) => Report {
            done: Done::Failed,
            error: None,
            unauthorized: true,
        },
        // Отмену пачки окно уже учло; сюда доходит только при гонке.
        Outcome::Failed(DownloadError::Cancelled) => Report {
            done: Done::Skipped,
            error: None,
            unauthorized: false,
        },
        // Трек без звука пропускаем, а не считаем ошибкой.
        Outcome::Failed(DownloadError::Unavailable) => Report {
            done: Done::Skipped,
            error: None,
            unauthorized: false,
        },
        Outcome::Failed(err) => Report {
            done: Done::Failed,
            error: Some(err.to_string()),
            unauthorized: false,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::library::tests::test_library;

    fn job(id: &str) -> Job {
        Job {
            id: id.to_owned(),
            source: Source::Track(id.to_owned()),
            label: id.to_owned(),
            stem: id.to_owned(),
            tags: tags::Tags::default(),
            cover: None,
        }
    }

    fn ok_report() -> Report {
        Report {
            done: Done::Saved,
            error: None,
            unauthorized: false,
        }
    }

    /// Библиотека с Плюсом, сетью и папкой, где идёт пачка из `count` треков.
    fn busy_library(count: usize) -> Library {
        let mut library = test_library();
        library.http = Some(reqwest::Client::new());
        library.dl.dir = Some(std::env::temp_dir());
        library.dl.pending = (0..count).map(|number| job(&number.to_string())).collect();
        let _ = library.download_begin();
        library
    }

    fn toast(effect: Option<Effect>) -> Option<String> {
        match effect {
            Some(Effect::Toast(text)) => Some(text),
            _ => None,
        }
    }

    #[test]
    fn cancel_clears_queue_and_pending_and_reports() {
        let mut library = busy_library(5);
        assert!(!library.dl.queue.is_idle());
        assert_eq!(library.dl.handles.len(), 2);
        let old_flag = library.dl.cancel.clone();
        library.dl.pending.push(job("ждёт папку"));
        let (_, effect) = library.download_update(Msg::Cancel);
        assert_eq!(
            toast(effect).as_deref(),
            Some("Скачивание отменено. Скачано 0, пропущено 0.")
        );
        assert!(old_flag.load(Ordering::SeqCst));
        assert!(!library.dl.cancel.load(Ordering::SeqCst));
        assert!(library.dl.queue.is_idle());
        assert!(library.dl.pending.is_empty());
        assert!(library.dl.known.is_empty());
        assert!(library.dl.handles.is_empty());
    }

    #[test]
    fn cancel_does_nothing_when_idle() {
        let mut library = test_library();
        let generation = library.dl.generation;
        let (_, effect) = library.download_update(Msg::Cancel);
        assert!(effect.is_none());
        assert_eq!(library.dl.generation, generation);
    }

    #[test]
    fn late_done_of_old_batch_is_ignored_and_new_batch_counts_from_zero() {
        let mut library = busy_library(3);
        let old = library.dl.generation;
        let _ = library.download_update(Msg::Cancel);
        assert_ne!(library.dl.generation, old);
        // Новая пачка из двух треков.
        library.dl.pending = vec![job("a"), job("b")];
        let _ = library.download_begin();
        assert_eq!(library.dl.queue.counts(), (0, 2));
        // Хвост старой пачки ничего не меняет.
        let (_, effect) = library.download_update(Msg::Done("0".to_owned(), old, ok_report()));
        assert!(effect.is_none());
        assert_eq!(library.dl.queue.counts(), (0, 2));
        // Задания новой пачки считаются как обычно.
        let generation = library.dl.generation;
        let _ = library.download_update(Msg::Done("a".to_owned(), generation, ok_report()));
        assert_eq!(library.dl.queue.counts(), (1, 2));
    }

    #[test]
    fn cancel_while_waiting_for_folder_only_drops_pending() {
        let mut library = test_library();
        library.dl.pending = vec![job("a")];
        library.dl.pending_skipped = 1;
        let (_, effect) = library.download_update(Msg::Cancel);
        assert_eq!(toast(effect).as_deref(), Some("Скачивание отменено."));
        assert!(library.dl.pending.is_empty());
        assert_eq!(library.dl.pending_skipped, 0);
    }

    #[test]
    fn lost_plus_cancels_silently() {
        let mut library = busy_library(4);
        library.http = None;
        let generation = library.dl.generation;
        let (_, effect) =
            library.download_update(Msg::Done("0".to_owned(), generation, ok_report()));
        assert!(effect.is_none());
        assert!(library.dl.queue.is_idle());
        assert!(library.dl.handles.is_empty());
        assert!(!library.dl.cancel.load(Ordering::SeqCst));
    }
}
