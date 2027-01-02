//! Свободное место на диске.

use std::path::Path;

/// Сколько байт свободно пользователю на диске с `dir` (папки может ещё не
/// быть). `None` — узнать не удалось.
#[cfg(windows)]
#[allow(unsafe_code)]
pub(super) fn free(dir: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt as _;

    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

    let existing = dir.ancestors().find(|path| path.is_dir())?;
    let wide: Vec<u16> = existing.as_os_str().encode_wide().chain([0]).collect();
    let mut available = 0_u64;
    // SAFETY: путь заканчивается нулём и живёт до конца вызова; функция пишет
    // только в `available`, остальные выходные указатели разрешено не давать.
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut available,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    (ok != 0).then_some(available)
}

/// То же в Linux и macOS: место, доступное обычному пользователю (не `f_bfree`).
#[cfg(unix)]
#[allow(unsafe_code)]
// Типы полей зависят от системы: где они уже `u64`, преобразование лишнее.
#[allow(clippy::useless_conversion)]
pub(super) fn free(dir: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt as _;

    let existing = dir.ancestors().find(|path| path.is_dir())?;
    let path = std::ffi::CString::new(existing.as_os_str().as_bytes()).ok()?;
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: путь заканчивается нулём и живёт весь вызов; функция пишет
    // только в переданную структуру своего типа.
    let status = unsafe { libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) };
    if status != 0 {
        return None;
    }
    // SAFETY: при нуле `statvfs` заполнила структуру целиком.
    let stat = unsafe { stat.assume_init() };
    Some(u64::from(stat.f_bavail).saturating_mul(u64::from(stat.f_frsize)))
}

/// На прочих системах узнать не удаётся: место держит только лимит.
#[cfg(not(any(windows, unix)))]
pub(super) fn free(_dir: &Path) -> Option<u64> {
    None
}

#[cfg(all(test, any(windows, unix)))]
mod tests {
    use super::*;

    #[test]
    fn free_space_of_a_missing_folder_comes_from_its_parent() {
        let dir = std::env::temp_dir().join("plastinka-no-such-folder");
        assert!(free(&dir).is_some_and(|bytes| bytes > 0));
    }
}
