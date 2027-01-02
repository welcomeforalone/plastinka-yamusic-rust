//! Настройки офлайна (таблица `[offline]` в `config.toml`).

use super::Limits;
use crate::api::AudioQuality;
use crate::storage::config::OfflineConfig;

/// Настройки «Настройки → Офлайн».
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Prefs {
    /// Скачивать «Мне нравится».
    pub liked: bool,
    /// Сохранять прослушанное до конца.
    pub played: bool,
    /// Сколько последних лайков; `None` — все.
    pub liked_count: Option<usize>,
    pub played_count: usize,
    /// Место на все копии, ГБ.
    pub space_gb: u64,
    /// Качество копий; `None` — как в плеере.
    pub quality: Option<AudioQuality>,
    /// Не скачивать через лимитное подключение.
    pub metered_block: bool,
    /// «Приостановить».
    pub paused: bool,
}

impl Prefs {
    pub const LIKED_COUNTS: [Option<usize>; 5] =
        [Some(100), Some(300), Some(500), Some(1000), None];
    pub const PLAYED_COUNTS: [usize; 3] = [50, 100, 300];
    pub const SPACES_GB: [u64; 5] = [1, 5, 10, 20, 50];

    pub fn limits(&self) -> Limits {
        Limits {
            liked: self.liked_count,
            played: self.played_count,
            bytes: self.space_gb << 30,
        }
    }

    /// Незнакомые и неверные значения — как будто не заданы.
    pub fn from_config(config: &OfflineConfig) -> Self {
        let default = Self::default();
        Self {
            liked: config.liked.unwrap_or(default.liked),
            played: config.played.unwrap_or(default.played),
            liked_count: match config.liked_count {
                // 0 — «все».
                Some(0) => None,
                count => count
                    .and_then(|count| usize::try_from(count).ok())
                    .map(Some)
                    .filter(|count| Self::LIKED_COUNTS.contains(count))
                    .unwrap_or(default.liked_count),
            },
            played_count: config
                .played_count
                .and_then(|count| usize::try_from(count).ok())
                .filter(|count| Self::PLAYED_COUNTS.contains(count))
                .unwrap_or(default.played_count),
            space_gb: config
                .space_gb
                .and_then(|space| u64::try_from(space).ok())
                .filter(|space| Self::SPACES_GB.contains(space))
                .unwrap_or(default.space_gb),
            quality: config.quality.as_deref().and_then(AudioQuality::from_key),
            metered_block: config.metered_block.unwrap_or(default.metered_block),
            paused: config.paused.unwrap_or(default.paused),
        }
    }

    pub fn write(&self, config: &mut OfflineConfig) {
        config.liked = Some(self.liked);
        config.played = Some(self.played);
        config.liked_count = Some(
            self.liked_count
                .map_or(0, |count| i64::try_from(count).unwrap_or(0)),
        );
        config.played_count = i64::try_from(self.played_count).ok();
        config.space_gb = i64::try_from(self.space_gb).ok();
        config.quality = self.quality.map(|quality| quality.key().to_owned());
        config.metered_block = Some(self.metered_block);
        config.paused = Some(self.paused);
    }
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            liked: false,
            played: false,
            liked_count: Some(500),
            played_count: 100,
            space_gb: 5,
            quality: None,
            metered_block: true,
            paused: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::config::Config;

    #[test]
    fn old_config_gives_defaults() {
        let config: Config = toml::from_str("sidebar_collapsed = true").unwrap();
        assert_eq!(Prefs::from_config(&config.offline), Prefs::default());
        let prefs = Prefs::default();
        assert!(!prefs.liked && !prefs.played && prefs.metered_block);
        assert_eq!(prefs.limits(), Limits::default());
    }

    #[test]
    fn written_prefs_are_read_back() {
        let prefs = Prefs {
            liked: true,
            played: true,
            liked_count: None,
            played_count: 300,
            space_gb: 50,
            quality: Some(AudioQuality::Low),
            metered_block: false,
            paused: true,
        };
        let mut config = Config::default();
        prefs.write(&mut config.offline);
        let text = toml::to_string(&config).unwrap();
        assert!(text.contains("[offline]"));
        let read: Config = toml::from_str(&text).unwrap();
        assert_eq!(Prefs::from_config(&read.offline), prefs);
    }

    #[test]
    fn wrong_values_give_defaults() {
        let config: Config =
            toml::from_str("[offline]\nliked = 5\nliked_count = 7\nspace_gb = -1\nquality = \"x\"")
                .unwrap();
        assert_eq!(Prefs::from_config(&config.offline), Prefs::default());
    }
}
