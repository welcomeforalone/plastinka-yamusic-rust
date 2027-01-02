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

/// В Linux и macOS пока не узнаём: нужна прямая зависимость (libc или rustix).
/// О нехватке места скажет сама запись.
#[cfg(not(windows))]
pub(super) fn free(_dir: &Path) -> Option<u64> {
    None
}
