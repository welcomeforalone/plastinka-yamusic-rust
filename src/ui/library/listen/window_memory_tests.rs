//! Поведение окна при сворачивании, уходе в трей и возврате: что меняется, а
//! что (очередь, воспроизведение) остаётся как было.
//!
//! Окно не открывается: задачи iced не выполняются, проверяется состояние.
//! Значок в трее не создаётся (это настоящий значок в системе), поэтому путь
//! «крестик прячет в трей при наличии трея» здесь не проверен.

use std::sync::Arc;

use iced::window;

use super::super::*;
use crate::storage::token::StoredToken;
use crate::tray;
use crate::ui::{App, Message as AppMessage, Screen};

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

/// Приложение без сети, Discord и системного плеера.
fn app() -> App {
    let mut app = App::boot().0;
    app.prefs.discord.enabled = false;
    app.media_failed = true;
    app
}

/// Приложение на главном экране с очередью из трёх треков, играет второй.
fn playing_app() -> App {
    let status = api::sample_plus_status();
    let permit = status.playback_permit().unwrap();
    let token = Arc::new(StoredToken {
        access_token: "test".to_owned(),
        refresh_token: None,
        expires_at: None,
    });
    let mut library = Library::new(
        token,
        status,
        permit,
        800.0,
        None,
        &PluginSettings::default(),
    )
    .0;
    let list = vec![track("1"), track("2"), track("3")];
    library.queue = Some(Queue::new(ListKey::Liked, Arc::new(list), 1));
    library.player.playing = true;
    library.player.loaded = true;
    library.player.position = 42.0;
    library.player.volume = 0.3;
    library.player.shuffle = true;
    let mut app = app();
    app.screen = Screen::Main(Box::new(library));
    app
}

fn library(app: &App) -> &Library {
    match &app.screen {
        Screen::Main(library) => library,
        _ => panic!("не главный экран"),
    }
}

/// Всё, что пользователь слышит и видит в плеере.
fn playback(app: &App) -> (Vec<String>, usize, bool, bool, f32, f32, bool, Section) {
    let library = library(app);
    let queue = library.queue.as_ref().expect("очередь пропала");
    let ids = (0..3)
        .filter_map(|index| queue.tracks.get(index))
        .map(|track| track.id.clone())
        .collect();
    (
        ids,
        queue.current,
        library.player.playing,
        library.player.loaded,
        library.player.position,
        library.player.volume,
        library.player.shuffle,
        library.section,
    )
}

fn focus_main(app: &mut App) -> window::Id {
    let id = app.window.expect("окна нет");
    let _ = app.update(AppMessage::Focus(id, true));
    id
}

// Уронит: свёрнутое окно продолжает просить кадры или идёт в счёт серии дней;
// восстановление не снимает паузу.
#[test]
fn minimize_pauses_frames_and_restore_resumes() {
    let mut app = playing_app();
    focus_main(&mut app);
    let before = playback(&app);
    let window = app.window;
    // Играет трек и окно в фокусе: кадры нужны, иначе проверка паузы пустая.
    let wanted = app.wants_frames();
    assert!(wanted);

    let _ = app.update(AppMessage::Minimized(Some(true)));
    assert!(app.minimized && app.paused() && !app.hidden);
    assert!(!app.wants_frames());
    assert!(library(&app).listen.minimized);
    assert_eq!(app.window, window);
    assert_eq!(playback(&app), before);

    // Платформа не ответила — считаем, что окно на виду.
    let _ = app.update(AppMessage::Minimized(None));
    assert!(!app.minimized && !app.paused());
    assert!(!library(&app).listen.minimized);
    assert_eq!(app.wants_frames(), wanted);
    assert_eq!(playback(&app), before);
}

// Уронит: скрытие в трей трогает очередь или позицию, не ставит паузу кадров,
// оставляет фокус; повторное скрытие делает что-то ещё раз.
#[test]
fn hide_to_tray_keeps_playback_and_second_hide_does_nothing() {
    let mut app = playing_app();
    let id = focus_main(&mut app);
    let before = playback(&app);

    let first = app.hide_window();
    assert!(first.units() > 0);
    assert!(app.hidden && app.paused() && !app.minimized);
    assert_eq!(app.focus, None);
    assert!(!app.wants_frames());
    assert!(library(&app).listen.minimized);
    assert_eq!(app.window.is_none(), tray::hide_by_closing());
    assert_eq!(playback(&app), before);
    assert!(!app.closing);

    app.focus = Some(id);
    let second = app.hide_window();
    assert_eq!(second.units(), 0);
    assert!(app.hidden);
    assert_eq!(app.focus, Some(id));
    assert_eq!(playback(&app), before);
}

// Уронит: показ из трея не возвращает флаги, меняет размер или окно, теряет
// очередь, позицию или раздел.
#[test]
fn show_after_hide_restores_state() {
    let mut app = playing_app();
    focus_main(&mut app);
    let before = playback(&app);
    let (window, size) = (app.window, app.size);
    for _ in 0..3 {
        let _ = app.update(AppMessage::Tray(tray::Action::Toggle));
        assert!(app.hidden);
        let _ = app.update(AppMessage::Tray(tray::Action::Toggle));
        assert!(!app.hidden && !app.paused());
        assert!(app.window.is_some());
        if !tray::hide_by_closing() {
            assert_eq!(app.window, window);
        }
        assert_eq!(app.size, size);
        assert!(!library(&app).listen.minimized);
        assert_eq!(playback(&app), before);
    }
    focus_main(&mut app);
    assert!(app.focused());
}

// Уронит: запуск с `--tray` (окна ещё нет) не открывает окно по значку или
// второму запуску.
#[test]
fn show_without_window_opens_one() {
    for message in [
        AppMessage::Tray(tray::Action::Show),
        AppMessage::Tray(tray::Action::Toggle),
        AppMessage::ShowRequested,
    ] {
        let mut app = app();
        app.hidden = true;
        app.window = None;
        let task = app.update(message);
        assert!(task.units() > 0);
        assert!(app.window.is_some());
        assert!(!app.hidden && !app.paused());
    }
}

// Уронит: скрытие главного окна сбрасывает фокус мини-плеера.
#[test]
fn hide_keeps_focus_of_other_window() {
    let mut app = playing_app();
    let mini = window::Id::unique();
    app.mini = Some(mini);
    let _ = app.update(AppMessage::Focus(mini, true));
    let _ = app.hide_window();
    assert_eq!(app.focus, Some(mini));
    assert_eq!(app.mini, Some(mini));
}

// Уронит: «не свёрнуто» от системы снимает паузу с окна, спрятанного в трей.
#[test]
fn hidden_window_stays_paused_without_minimize() {
    let mut app = playing_app();
    let _ = app.hide_window();
    let _ = app.update(AppMessage::Minimized(Some(false)));
    assert!(app.hidden && app.paused());
    assert!(library(&app).listen.minimized);
    assert!(!app.wants_frames());
}

// Уронит: пробел не ставит на паузу, зажатый щёлкает ею или срабатывает
// вместе с модификатором.
#[test]
fn space_toggles_playback_once() {
    use iced::keyboard::{self, key};
    let press = |modifiers, repeat| {
        let space = keyboard::Key::Named(key::Named::Space);
        AppMessage::Key(keyboard::Event::KeyPressed {
            key: space.clone(),
            modified_key: space,
            physical_key: key::Physical::Code(key::Code::Space),
            location: keyboard::Location::Standard,
            modifiers,
            text: Some(" ".into()),
            repeat,
        })
    };
    let none = keyboard::Modifiers::empty();
    let mut app = playing_app();
    let _ = app.update(press(none, false));
    assert!(!library(&app).player.playing);
    let _ = app.update(press(none, true));
    let _ = app.update(press(keyboard::Modifiers::SHIFT, false));
    assert!(!library(&app).player.playing);
    let _ = app.update(press(none, false));
    assert!(library(&app).player.playing);
}

// Уронит: спрятанное в трей приложение перестаёт слушаться кнопок плеера
// (паузу, «следующий») или само показывает окно.
#[test]
fn tray_player_buttons_work_while_hidden() {
    let mut app = playing_app();
    let _ = app.hide_window();

    let _ = app.update(AppMessage::Tray(tray::Action::PlayPause));
    assert!(!library(&app).player.playing);
    let _ = app.update(AppMessage::Tray(tray::Action::PlayPause));
    assert!(library(&app).player.playing);
    assert!(app.hidden);

    library_mut(&mut app).player.shuffle = false;
    let current = |app: &App| library(app).queue.as_ref().map(|queue| queue.current);
    let _ = app.update(AppMessage::Tray(tray::Action::Next));
    assert_eq!(current(&app), Some(2));
    library_mut(&mut app).player.position = 0.0;
    let _ = app.update(AppMessage::Tray(tray::Action::Previous));
    assert_eq!(current(&app), Some(1));
    assert!(app.hidden);
}

fn library_mut(app: &mut App) -> &mut Library {
    match &mut app.screen {
        Screen::Main(library) => library,
        _ => panic!("не главный экран"),
    }
}

// Уронит: в macOS крестик без значка закрывает программу, щелчок по доку
// оставляет окно на паузе или выключенная настройка не даёт выйти.
#[cfg(target_os = "macos")]
#[test]
fn close_without_tray_stays_in_the_dock() {
    let mut app = playing_app();
    let id = focus_main(&mut app);
    let before = playback(&app);
    assert!(app.tray.is_none() && app.prefs.close_to_tray);
    let task = app.update(AppMessage::CloseRequested(id));
    assert!(task.units() > 0);
    assert!(app.hidden && app.paused() && !app.closing);
    assert_eq!(app.window, Some(id));
    assert_eq!(playback(&app), before);
    // Окно гаснет, потом скрывается программа.
    assert_eq!(app.docked, crate::ui::dock::Stage::Closing);
    assert!(app.update(AppMessage::DockHide(true)).units() > 0);
    assert_eq!(app.docked, crate::ui::dock::Stage::Hidden);
    // Программу вернули: окно снова на виду и получает фокус.
    assert!(app.update(AppMessage::DockBack(true)).units() > 0);
    let _ = app.update(AppMessage::Focus(id, true));
    assert!(!app.hidden && !app.paused() && app.focused());
    assert!(!library(&app).listen.minimized);

    // Окно вернули, пока оно гасло: прятать программу уже нельзя.
    let _ = app.update(AppMessage::CloseRequested(id));
    let _ = app.show_window();
    let _ = app.update(AppMessage::DockHide(true));
    assert!(!app.hidden && app.docked == crate::ui::dock::Stage::Out);

    app.prefs.close_to_tray = false;
    let _ = app.update(AppMessage::CloseRequested(id));
    assert!(app.closing && !app.hidden);
}

// Уронит: крестик без значка в трее прячет окно вместо выхода (программа
// осталась бы невидимой и недоступной).
#[cfg(not(target_os = "macos"))]
#[test]
fn close_without_tray_quits_instead_of_hiding() {
    for close_to_tray in [true, false] {
        let mut app = app();
        assert!(app.tray.is_none());
        app.prefs.close_to_tray = close_to_tray;
        let id = app.window.expect("окна нет");
        let task = app.update(AppMessage::CloseRequested(id));
        assert!(app.closing && !app.hidden);
        assert!(task.units() > 0);
    }
}

// Уронит: с `--tray` и выключенным значком окно остаётся спрятанным навсегда.
#[test]
fn hidden_start_without_icon_shows_the_window() {
    let mut app = app();
    app.hidden = true;
    app.prefs.tray_icon = false;
    let _ = app.update(AppMessage::TrayInit(0));
    assert!(!app.hidden && app.tray.is_none());
}

// Уронит: закрытие мини-плеера системой закрывает всё приложение.
#[test]
fn close_of_mini_window_keeps_app_running() {
    let mut app = playing_app();
    let mini = window::Id::unique();
    app.mini = Some(mini);
    let before = playback(&app);
    let window = app.window;
    let _ = app.update(AppMessage::CloseRequested(mini));
    assert_eq!(app.mini, None);
    assert_eq!(app.window, window);
    assert!(!app.closing && !app.hidden);
    assert_eq!(playback(&app), before);
}
