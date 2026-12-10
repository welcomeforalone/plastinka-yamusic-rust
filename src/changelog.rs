//! «Что нового»: список изменений по версиям из `assets/changelog/changelog.json`.
//! Тот же файл читают Android-клиент и сборка заметок релиза, поэтому текст
//! один на все платформы: общие пункты (`all`) плюс пункты своей платформы.

use std::sync::LazyLock;

use serde::Deserialize;

/// Файл вшит в программу: список доступен без сети и без диска.
const SOURCE: &str = include_str!("../assets/changelog/changelog.json");

/// Одна версия: номер, дата выхода и пункты для ПК.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    /// Дата выхода строкой «10 декабря 2026».
    pub date: String,
    pub items: Vec<String>,
}

#[derive(Deserialize)]
struct File {
    releases: Vec<RawRelease>,
}

#[derive(Deserialize)]
struct RawRelease {
    version: String,
    date: String,
    #[serde(default)]
    all: Vec<String>,
    #[serde(default)]
    pc: Vec<String>,
}

/// Версии от новой к старой. Битый файл (его проверяет тест) — пустой список.
pub fn releases() -> &'static [Release] {
    static RELEASES: LazyLock<Vec<Release>> = LazyLock::new(|| parse(SOURCE).unwrap_or_default());
    &RELEASES
}

/// Пункты установленной версии; `None`, если для неё записи нет.
pub fn current() -> Option<&'static Release> {
    releases()
        .iter()
        .find(|release| release.version == env!("CARGO_PKG_VERSION"))
}

fn parse(text: &str) -> Option<Vec<Release>> {
    let file: File = serde_json::from_str(text).ok()?;
    Some(
        file.releases
            .into_iter()
            .map(|raw| Release {
                date: human_date(&raw.date).unwrap_or_else(|| raw.date.clone()),
                version: raw.version,
                items: raw.all.into_iter().chain(raw.pc).collect(),
            })
            .filter(|release| !release.items.is_empty())
            .collect(),
    )
}

/// «2026-12-10» → «10 декабря 2026».
fn human_date(iso: &str) -> Option<String> {
    const MONTHS: [&str; 12] = [
        "января",
        "февраля",
        "марта",
        "апреля",
        "мая",
        "июня",
        "июля",
        "августа",
        "сентября",
        "октября",
        "ноября",
        "декабря",
    ];
    let mut parts = iso.split('-');
    let year: u32 = parts.next()?.parse().ok()?;
    let month: usize = parts.next()?.parse().ok()?;
    let day: u32 = parts.next()?.parse().ok()?;
    let name = MONTHS.get(month.checked_sub(1)?)?;
    (parts.next().is_none() && (1..=31).contains(&day)).then(|| format!("{day} {name} {year}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_parses_and_lists_this_version_first() {
        let file: File = serde_json::from_str(SOURCE).unwrap();
        let first = file.releases.first().unwrap();
        assert_eq!(
            first.version,
            env!("CARGO_PKG_VERSION"),
            "нет записи для новой версии"
        );
        for raw in &file.releases {
            assert!(human_date(&raw.date).is_some(), "дата {}", raw.date);
            for item in raw.all.iter().chain(&raw.pc) {
                assert!(!item.trim().is_empty(), "пустой пункт в {}", raw.version);
            }
        }
        assert!(current().is_some_and(|release| !release.items.is_empty()));
    }

    #[test]
    fn versions_go_from_new_to_old() {
        let numbers: Vec<Vec<u32>> = releases()
            .iter()
            .map(|release| {
                release
                    .version
                    .split('.')
                    .map(|n| n.parse().unwrap())
                    .collect()
            })
            .collect();
        assert!(numbers.windows(2).all(|pair| pair[0] > pair[1]));
    }

    #[test]
    fn date_is_human() {
        assert_eq!(human_date("2026-12-10").as_deref(), Some("10 декабря 2026"));
        assert_eq!(human_date("2026-13-01"), None);
        assert_eq!(human_date("2026-12"), None);
    }
}
