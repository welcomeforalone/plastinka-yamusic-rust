//! Лимиты офлайна и порядок вытеснения: чистая функция, диска не трогает.
//!
//! Сначала лимиты числа (лайки, недавно прослушанное), затем место: уходят
//! «сыгранные» (давно не игравшие), потом самые старые лайки. Скачанное
//! вручную само не удаляется никогда, играющий трек — тоже.

use std::collections::BTreeMap;

use super::{Entry, OfflineError};

/// Лимиты офлайна (настраиваются в «Настройки → Офлайн»).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Сколько последних треков из «Мне нравится»; `None` — все.
    pub liked: Option<usize>,
    /// Сколько недавно прослушанных (без лайка и не скачанных вручную).
    pub played: usize,
    /// Место на все копии, байт.
    pub bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            liked: Some(500),
            played: 100,
            bytes: 5 << 30,
        }
    }
}

/// За что копия удаляется.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    Count,
    Space,
}

/// Что убрать.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// Копии без причин хранения или не помещающиеся по месту.
    pub remove: Vec<(String, Why)>,
    /// Лайки сверх лимита: причина снимается, копия остаётся по другой.
    pub unlike: Vec<String>,
    /// Всё, что можно, убрано, а места всё равно не хватает.
    pub full: bool,
}

impl Plan {
    pub fn is_empty(&self) -> bool {
        self.remove.is_empty() && self.unlike.is_empty()
    }

    /// Почему новую копию `id`, учтённую в записях, сохранять нельзя.
    pub fn rejects(&self, id: &str) -> Option<OfflineError> {
        match self.remove.iter().find(|(removed, _)| removed == id) {
            Some((_, Why::Count)) => Some(OfflineError::OverCount),
            Some((_, Why::Space)) => Some(OfflineError::Limit),
            None => self.full.then_some(OfflineError::Limit),
        }
    }
}

/// Порядок вытеснения для `entries` (новая копия — уже среди них). `playing`
/// не вытесняется.
pub fn plan(entries: &BTreeMap<String, Entry>, limits: &Limits, playing: Option<&str>) -> Plan {
    let mut plan = Plan::default();
    let mut left: BTreeMap<&str, Entry> = entries
        .iter()
        .map(|(id, entry)| (id.as_str(), entry.clone()))
        .collect();
    let free = |id: &str| playing != Some(id);

    // Лайки сверх числа: самые старые.
    if let Some(max) = limits.liked {
        let mut liked: Vec<(u64, &str)> = left
            .iter()
            .filter_map(|(id, entry)| entry.reasons.liked.map(|at| (at, *id)))
            .collect();
        liked.sort_unstable();
        let excess = liked.len().saturating_sub(max);
        for (_, id) in liked.into_iter().filter(|(_, id)| free(id)).take(excess) {
            let Some(entry) = left.get_mut(id) else {
                continue;
            };
            entry.reasons.liked = None;
            if entry.reasons.is_empty() {
                left.remove(id);
                plan.remove.push((id.to_owned(), Why::Count));
            } else {
                plan.unlike.push(id.to_owned());
            }
        }
    }

    // Недавно прослушанное сверх числа: давно не игравшие.
    let played = played_only(&left);
    let excess = played.len().saturating_sub(limits.played);
    for id in played.into_iter().filter(|id| free(id)).take(excess) {
        left.remove(id);
        plan.remove.push((id.to_owned(), Why::Count));
    }

    // Место.
    let mut total = left
        .values()
        .fold(0_u64, |sum, entry| sum.saturating_add(entry.size));
    let mut liked: Vec<(u64, &str)> = left
        .iter()
        .filter(|(_, entry)| !entry.reasons.single)
        .filter_map(|(id, entry)| entry.reasons.liked.map(|at| (at, *id)))
        .collect();
    liked.sort_unstable();
    let order = played_only(&left)
        .into_iter()
        .chain(liked.into_iter().map(|(_, id)| id));
    for id in order.filter(|id| free(id)) {
        if total <= limits.bytes {
            break;
        }
        if let Some(entry) = left.get(id) {
            total = total.saturating_sub(entry.size);
            plan.remove.push((id.to_owned(), Why::Space));
        }
    }
    plan.full = total > limits.bytes;
    plan
}

/// Копии только из «недавно прослушанного», давно не игравшие впереди.
fn played_only<'a>(entries: &BTreeMap<&'a str, Entry>) -> Vec<&'a str> {
    let mut played: Vec<(u64, &str)> = entries
        .iter()
        .filter(|(_, entry)| {
            entry.reasons.played && !entry.reasons.single && entry.reasons.liked.is_none()
        })
        .map(|(id, entry)| (entry.played.unwrap_or(entry.saved), *id))
        .collect();
    played.sort_unstable();
    played.into_iter().map(|(_, id)| id).collect()
}
