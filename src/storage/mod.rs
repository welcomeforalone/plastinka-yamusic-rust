//! Локальные данные: каталоги настроек, кэша и данных, токен в системном
//! хранилище секретов. В кэш попадают только метаданные и обложки; звук —
//! только офлайн-копии в каталоге данных ([`crate::offline`]).

pub mod config;
pub mod token;

use std::io;
use std::path::{Path, PathBuf};

use directories::ProjectDirs;

use crate::APP_NAME;

/// Ошибки работы с локальными данными.
#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error("не удалось определить домашний каталог пользователя")]
    NoHomeDir,
    #[error("не удалось прочитать или записать настройки {}: {source}", .path.display())]
    ConfigIo {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    // Текст строки с ошибкой не выводим: там может быть свой client_secret.
    #[error("файл настроек {} повреждён{}: {message}", .path.display(), at_line(.line))]
    ConfigParse {
        path: PathBuf,
        line: Option<usize>,
        message: String,
    },
    #[error("не удалось подготовить настройки к сохранению: {0}")]
    ConfigSerialize(#[from] toml::ser::Error),
    #[error("системное хранилище паролей недоступно ({0}). {hint}", hint = token::UNAVAILABLE_HINT)]
    SecretStoreUnavailable(String),
    #[error("нет доступа к системному хранилищу паролей. Разблокируйте его и повторите")]
    SecretStoreLocked,
    #[error("сохранённый токен повреждён. Войдите заново: Plastinka login")]
    BadStoredToken,
    #[error(
        "в хранилище паролей несколько записей Plastinka. Удалите их командой Plastinka logout"
    )]
    SecretStoreDuplicates,
    #[error("ошибка системного хранилища паролей: {0}")]
    SecretStore(String),
    #[error("фоновая операция с локальными данными прервалась")]
    Interrupted,
}

/// Отладочный запуск с фальшивым токеном (`PLASTINKA_TEST_TOKEN`). Окно тогда
/// не пишет в `config.toml`, и проверки не меняют настройки пользователя.
pub fn test_hooks_active() -> bool {
    cfg!(debug_assertions)
        && std::env::var("PLASTINKA_TEST_TOKEN").is_ok_and(|value| !value.trim().is_empty())
}

/// Профиль проверок: отладочная сборка и `PLASTINKA_KEYRING_SERVICE` с именем,
/// отличным от обычного. Возвращает короткое имя профиля (`plastinka-test` →
/// `test`). У профиля свои каталоги настроек, кэша и данных ([`AppDirs`]) и
/// свои блокировка и канал «показать» ([`crate::instance`]): запуск для
/// проверки не читает и не пишет `config.toml`, очередь и историю
/// пользователя и не будит его настоящее окно.
pub fn test_profile() -> Option<String> {
    #[cfg(debug_assertions)]
    {
        token::env_hook("PLASTINKA_KEYRING_SERVICE").and_then(|service| profile_name(&service))
    }
    #[cfg(not(debug_assertions))]
    {
        None
    }
}

/// Проверочный запуск (тестовые хуки или профиль проверок): в систему
/// (автозапуск) ничего не пишем.
pub fn test_run() -> bool {
    test_hooks_active() || test_profile().is_some()
}

/// Короткое имя профиля из имени сервиса: латиница в нижнем регистре, цифры,
/// `-` и `_` (остальное — `_`), без начального `plastinka-`. Обычное имя
/// сервиса (`plastinka`) профилем не считается.
#[cfg_attr(not(debug_assertions), allow(dead_code))]
fn profile_name(service: &str) -> Option<String> {
    let service = service.trim();
    if service.is_empty() || service.eq_ignore_ascii_case(token::DEFAULT_SERVICE) {
        return None;
    }
    let clean: String = service
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_') {
                ch.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    let short = clean
        .strip_prefix(token::DEFAULT_SERVICE)
        .map(|rest| rest.trim_start_matches(['-', '_']))
        .filter(|rest| !rest.is_empty())
        .unwrap_or(&clean);
    Some(short.to_owned())
}

fn at_line(line: &Option<usize>) -> String {
    line.map(|line| format!(" в строке {line}"))
        .unwrap_or_default()
}

/// Каталоги приложения в стандартных для ОС местах.
#[derive(Debug, Clone)]
pub struct AppDirs {
    config: PathBuf,
    cache: PathBuf,
    /// Локальные данные, которые не должны пропадать вместе с настройками.
    data: PathBuf,
}

impl AppDirs {
    /// Находит каталоги, но не создаёт их. У профиля проверок
    /// ([`test_profile`]) они свои: `Plastinka-<профиль>` вместо `Plastinka`.
    pub fn discover() -> Result<Self, StorageError> {
        let name = match test_profile() {
            Some(profile) => format!("{APP_NAME}-{profile}"),
            None => APP_NAME.to_owned(),
        };
        let dirs = ProjectDirs::from("", "", &name).ok_or(StorageError::NoHomeDir)?;
        Ok(Self {
            config: dirs.config_dir().to_path_buf(),
            cache: dirs.cache_dir().to_path_buf(),
            data: dirs.data_local_dir().to_path_buf(),
        })
    }

    /// Каталог настроек.
    pub fn config_dir(&self) -> &Path {
        &self.config
    }

    /// Файл настроек `config.toml`.
    pub fn config_file(&self) -> PathBuf {
        self.config.join("config.toml")
    }

    /// Каталог резервных копий статистики. Лежит в каталоге данных, а не
    /// настроек: Windows — `%LOCALAPPDATA%\Plastinka\data\backup`, Linux —
    /// `~/.local/share/plastinka/backup`. Сброс или чистка настроек его не
    /// трогает.
    pub fn backup_dir(&self) -> PathBuf {
        self.data.join("backup")
    }

    /// Каталог офлайн-копий треков: в каталоге данных, а не кэша, чтобы
    /// система его не чистила. Windows — `%LOCALAPPDATA%\Plastinka\data\offline`.
    pub fn offline_dir(&self) -> PathBuf {
        self.data.join("offline")
    }

    /// Каталог кэша метаданных и обложек.
    pub fn cache_dir(&self) -> &Path {
        &self.cache
    }
}

/// Выполняет блокирующую работу с диском или хранилищем паролей вне рабочих
/// потоков tokio.
pub async fn blocking<T, F>(work: F) -> Result<T, StorageError>
where
    F: FnOnce() -> Result<T, StorageError> + Send + 'static,
    T: Send + 'static,
{
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| StorageError::Interrupted)?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dirs_are_named_after_app() {
        let dirs = AppDirs::discover().expect("каталоги должны находиться");
        let name = APP_NAME.to_lowercase();
        for path in [dirs.config_dir(), dirs.cache_dir()] {
            let path = path.to_string_lossy().to_lowercase();
            assert!(path.contains(&name), "в пути нет имени приложения: {path}");
        }
        assert!(dirs.config_file().starts_with(dirs.config_dir()));
        let backup = dirs.backup_dir();
        assert!(backup.to_string_lossy().to_lowercase().contains(&name));
        assert!(backup.ends_with("backup"));
        // В macOS настройки и данные лежат в одном каталоге Application Support.
        #[cfg(not(target_os = "macos"))]
        assert!(!backup.starts_with(dirs.config_dir()));
        assert!(!dirs.config_dir().starts_with(&backup));
    }

    #[test]
    fn profile_name_comes_from_keyring_service() {
        // Обычное имя сервиса — не профиль.
        assert_eq!(profile_name("plastinka"), None);
        assert_eq!(profile_name(" Plastinka "), None);
        assert_eq!(profile_name(""), None);
        // Имя для агентов и свои имена.
        assert_eq!(profile_name("plastinka-test").as_deref(), Some("test"));
        assert_eq!(profile_name("plastinka_test_b").as_deref(), Some("test_b"));
        assert_eq!(profile_name("Demo").as_deref(), Some("demo"));
        // Профиль есть всегда, когда сервис не обычный, даже без «хвоста».
        assert_eq!(profile_name("plastinka-").as_deref(), Some("plastinka-"));
        // Разделители пути и прочее не проходят в имя каталога и канала.
        assert_eq!(profile_name(r"a/b\c d").as_deref(), Some("a_b_c_d"));
        assert_eq!(profile_name("тест").as_deref(), Some("____"));
    }
}
