//! Громкость запоминается между запусками: что помечается несохранённым и как
//! прошлая громкость доходит до плеера. Окно не открывается.

use std::sync::Arc;

use super::trim_tests::playing_app;
use super::*;
use crate::api;
use crate::storage::config::Config;
use crate::storage::token::StoredToken;
use crate::ui::{App, Message as AppMessage, Screen, WhatsNewStart};

fn library(app: &App) -> &Library {
    let Screen::Main(library) = &app.screen else {
        panic!("не главный экран");
    };
    library
}

fn send(app: &mut App, message: Message) {
    let _ = app.update(AppMessage::Library(message));
}

/// Настройки прочитаны, в них такая громкость.
fn load(app: &mut App, volume: VolumePrefs) {
    let mut prefs = app.prefs;
    prefs.history_sync = false;
    let _ = app.update(AppMessage::ConfigLoaded(
        Box::new(prefs),
        app.plugins.clone(),
        None,
        None,
        app.wave_settings.clone(),
        app.mini_prefs,
        app.eq.clone(),
        app.sync_cfg.clone(),
        None,
        WhatsNewStart::Seen,
        volume,
    ));
}

/// Открывает главный экран, как после проверки подписки.
fn open(app: &mut App) {
    let status = api::sample_plus_status();
    let permit = status.playback_permit().unwrap();
    let token = Arc::new(StoredToken {
        access_token: "test".to_owned(),
        refresh_token: None,
        expires_at: None,
    });
    // Без сетевого клиента: настоящий плеер в тесте не создаётся.
    app.http = Err("нет сети".to_owned());
    let _ = app.open_main(token, status, permit);
}

fn prefs(percent: u32, muted: bool) -> VolumePrefs {
    VolumePrefs { percent, muted }
}

#[test]
fn every_volume_control_is_remembered() {
    let mut app = playing_app();
    assert_eq!(app.volume, VolumePrefs::default());
    for (message, expected) in [
        (Message::VolumeSet(0.4), prefs(40, false)),
        (Message::VolumeScroll(0.05), prefs(45, false)),
        (Message::Volume(0.3), prefs(30, false)),
        (Message::ToggleMute, prefs(30, true)),
        (Message::ToggleMute, prefs(30, false)),
        (Message::VolumeSet(0.0), prefs(0, true)),
    ] {
        send(&mut app, message);
        assert_eq!(app.volume, expected);
        assert!(app.volume_unsaved);
        let _ = app.update(AppMessage::SaveVolume);
        assert!(!app.volume_unsaved);
    }
}

#[test]
fn same_volume_is_not_marked() {
    let mut app = playing_app();
    send(&mut app, Message::VolumeSet(0.7));
    assert!(!app.volume_unsaved);
    send(&mut app, Message::VolumeSet(0.5));
    let _ = app.update(AppMessage::SaveVolume);
    send(&mut app, Message::VolumeSet(0.5));
    assert!(!app.volume_unsaved);
}

#[test]
fn loaded_volume_reaches_the_player_without_saving() {
    // Настройки прочитаны при открытом главном экране.
    let mut app = playing_app();
    load(&mut app, prefs(25, false));
    assert_eq!(library(&app).volume_prefs(), prefs(25, false));
    assert!(!app.volume_unsaved);

    // Настройки прочитаны раньше, чем открылся главный экран.
    let mut app = playing_app();
    app.screen = Screen::Checking;
    load(&mut app, prefs(35, false));
    open(&mut app);
    assert_eq!(library(&app).volume_prefs(), prefs(35, false));
    assert_eq!(library(&app).player.gain(), 0.35);
    assert!(!app.volume_unsaved);
}

#[test]
fn mute_survives_restart() {
    let mut app = playing_app();
    send(&mut app, Message::VolumeSet(0.3));
    send(&mut app, Message::ToggleMute);
    let mut config = Config::default();
    app.volume.write(&mut config);

    let mut app = playing_app();
    app.screen = Screen::Checking;
    load(&mut app, VolumePrefs::from_config(&config));
    open(&mut app);
    assert_eq!(library(&app).player.gain(), 0.0);
    send(&mut app, Message::ToggleMute);
    assert_eq!(library(&app).player.gain(), 0.3);
    assert_eq!(app.volume, prefs(30, false));
}

#[test]
fn config_values_are_clamped() {
    let config = |volume, muted| Config {
        volume,
        muted,
        ..Config::default()
    };
    let read = |volume, muted| VolumePrefs::from_config(&config(volume, muted));
    assert_eq!(read(None, None), prefs(70, false));
    assert_eq!(read(Some(500), None), prefs(100, false));
    assert_eq!(read(Some(-3), Some(false)), prefs(0, true));
    assert_eq!(read(Some(30), Some(true)), prefs(30, true));
}
