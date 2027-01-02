//! Скрытие программы в macOS: окна уходят, музыка играет, щелчок по значку в
//! доке возвращает всё на место.
//!
//! Одного скрытого окна (`Mode::Hidden`) мало: док его не вернул бы. О щелчке
//! по значку macOS сообщает делегату приложения, а winit это событие не отдаёт.
//! Скрытую программу (как Cmd+H) система показывает сама, но гаснет она рывком.
//! Поэтому сначала прячем окно, с обычной анимацией закрытия, потом программу,
//! и ждём, пока систему не попросят её вернуть: тогда показываем и окно.

/// Где программа на пути в док.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// Окно на виду или спрятано без дока.
    Out,
    /// Окно гаснет, программа ещё не скрыта.
    Closing,
    /// Программа скрыта.
    Hidden,
}

/// Сколько macOS гасит закрытое окно, с запасом.
pub const CLOSES_IN: std::time::Duration = std::time::Duration::from_millis(300);

/// За сколько программа успевает скрыться, с запасом.
const HIDES_IN: std::time::Duration = std::time::Duration::from_millis(300);

/// Как часто спрятанная программа проверяет, не вернули ли её.
const CHECK_EVERY: std::time::Duration = std::time::Duration::from_millis(50);

/// За сколько возвращённая программа успевает показать окна.
pub const SHOWS_IN: std::time::Duration = std::time::Duration::from_millis(100);

/// Есть ли откуда вернуть спрятанное окно без значка в трее.
pub const RETURNS_WINDOW: bool = cfg!(target_os = "macos");

/// Прячет программу и ждёт, пока её не вернут (док, Cmd+Tab). Проверка — чтение
/// одного свойства, окно она не перерисовывает.
pub async fn stay_hidden() {
    hide();
    tokio::time::sleep(HIDES_IN).await;
    while is_hidden() {
        tokio::time::sleep(CHECK_EVERY).await;
    }
}

#[cfg(target_os = "macos")]
fn hide() {
    objc2_app_kit::NSRunningApplication::currentApplication().hide();
}

#[cfg(target_os = "macos")]
pub fn unhide() {
    objc2_app_kit::NSRunningApplication::currentApplication().unhide();
}

/// Программа всё ещё скрыта?
#[cfg(target_os = "macos")]
fn is_hidden() -> bool {
    objc2_app_kit::NSRunningApplication::currentApplication().isHidden()
}

#[cfg(not(target_os = "macos"))]
fn hide() {}

#[cfg(not(target_os = "macos"))]
pub fn unhide() {}

#[cfg(not(target_os = "macos"))]
fn is_hidden() -> bool {
    false
}
