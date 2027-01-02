//! Лимитное ли подключение. Спрашиваем перед каждой загрузкой; узнать не
//! удалось — считаем обычным. В macOS способа без новой зависимости нет.

/// Можно ли это узнать на этой системе (в macOS переключателя нет).
pub const SUPPORTED: bool = cfg!(any(windows, all(unix, not(target_os = "macos"))));

/// Разбор `NL_NETWORK_CONNECTIVITY_HINT`: стоимость 2 (Fixed) или 3
/// (Variable), превышен лимит или роуминг.
#[cfg_attr(not(windows), allow(dead_code))]
fn windows_metered(cost: i32, over_limit: bool, roaming: bool) -> bool {
    matches!(cost, 2 | 3) || over_limit || roaming
}

/// Свойство `Metered` NetworkManager: 1 — лимитное, 3 — похоже на лимитное.
#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
fn network_manager_metered(value: u32) -> bool {
    matches!(value, 1 | 3)
}

/// Блокирует поток.
#[cfg(windows)]
#[allow(unsafe_code)]
pub fn is_metered() -> bool {
    use windows_sys::Win32::System::LibraryLoader::{
        GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
    };

    #[repr(C)]
    #[derive(Default)]
    struct Hint {
        level: i32,
        cost: i32,
        approaching_limit: u8,
        over_limit: u8,
        roaming: u8,
    }
    type GetHint = unsafe extern "system" fn(*mut Hint) -> u32;

    let library: Vec<u16> = "iphlpapi.dll\0".encode_utf16().collect();
    // Функции нет в Windows 10 старше 2004: статический импорт не дал бы
    // программе там запуститься.
    // Только из системной папки: чужая iphlpapi.dll рядом с программой не
    // подхватится.
    // SAFETY: имя библиотеки заканчивается нулём и живёт до конца вызова,
    // второй аргумент по документации нулевой.
    let module = unsafe {
        LoadLibraryExW(
            library.as_ptr(),
            std::ptr::null_mut(),
            LOAD_LIBRARY_SEARCH_SYSTEM32,
        )
    };
    if module.is_null() {
        return false;
    }
    // SAFETY: модуль загружен, имя функции заканчивается нулём.
    let address = unsafe { GetProcAddress(module, c"GetNetworkConnectivityHint".as_ptr().cast()) };
    let Some(address) = address else {
        return false;
    };
    // SAFETY: подпись функции из netioapi.h: один указатель на структуру того
    // же вида, что `Hint`, ответ — код ошибки.
    let get: GetHint = unsafe { std::mem::transmute(address) };
    let mut hint = Hint::default();
    // SAFETY: указатель на свою структуру.
    let status = unsafe { get(&mut hint) };
    status == 0 && windows_metered(hint.cost, hint.over_limit != 0, hint.roaming != 0)
}

/// Блокирует поток.
#[cfg(all(unix, not(target_os = "macos")))]
pub fn is_metered() -> bool {
    let read = || -> zbus::Result<u32> {
        let connection = zbus::blocking::Connection::system()?;
        let proxy = zbus::blocking::Proxy::new(
            &connection,
            "org.freedesktop.NetworkManager",
            "/org/freedesktop/NetworkManager",
            "org.freedesktop.NetworkManager",
        )?;
        proxy.get_property("Metered")
    };
    read().is_ok_and(network_manager_metered)
}

#[cfg(target_os = "macos")]
pub fn is_metered() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metered_signs() {
        for (cost, over, roaming, expected) in [
            (0, false, false, false),
            (1, false, false, false),
            (2, false, false, true),
            (3, false, false, true),
            (1, true, false, true),
            (1, false, true, true),
        ] {
            assert_eq!(windows_metered(cost, over, roaming), expected, "{cost}");
        }
        for value in [1, 3] {
            assert!(network_manager_metered(value));
        }
        for value in [0, 2, 4, 99] {
            assert!(!network_manager_metered(value));
        }
    }

    /// Живой вызов не падает, чем бы ни было подключение.
    #[cfg(windows)]
    #[test]
    fn live_query_does_not_fail() {
        let _ = is_metered();
    }
}
