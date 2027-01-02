//! Раздел «Скачанное», переключатель «Только скачанные» в «Мне нравится» и
//! поиск без сети по тому, что уже есть на устройстве. Что в списках — чистые
//! функции внизу.

use std::collections::HashSet;
use std::sync::Arc;

use iced::widget::{Space, column, container, row, tooltip};
use iced::{Alignment, Border, Element, Length, Task};

use super::{
    App, Lib, Library, Message, NOTHING_FOUND, SEARCH_GAP, SEARCH_HEIGHT, Section, browse,
    list_header, search_box, state_block,
};
use crate::api::{Track, Warning};
use crate::offline::Index;
use crate::ui::covers::Covers;
use crate::ui::filter;
use crate::ui::icons::{Icon, icon};
use crate::ui::queue::ListKey;
use crate::ui::theme::{self, Style};
use crate::ui::widgets::{self, Kind, Size};

const TITLE: &str = "Скачанное";
/// Высота строки под шапкой («N треков · X ГБ», ход загрузки).
const INFO: f32 = 22.0;
/// Уже этой ширины переключатель «Только скачанные» — значком.
const NARROW_TOGGLE: f32 = 640.0;

/// Состояние списков из копий.
#[derive(Default)]
pub(super) struct Down {
    /// Поиск в разделе «Скачанное».
    pub(super) query: String,
    haystacks: Vec<String>,
    /// `None` — показано всё.
    shown: Option<Vec<usize>>,
    /// «Только скачанные» в «Мне нравится».
    pub(super) only: bool,
    /// Найденное поиском без сети.
    pub(super) found: Arc<Vec<Track>>,
}

impl Library {
    /// Пункт меню виден: есть копии, очередь загрузки или раздел открыт.
    pub(super) fn downloaded_in_menu(&self) -> bool {
        self.off.count() > 0 || self.off.pending() > 0 || self.section == Section::Downloaded
    }

    pub(super) fn downloaded_count(&self) -> usize {
        self.down
            .shown
            .as_ref()
            .map_or(self.off.downloaded().len(), Vec::len)
    }

    pub(super) fn downloaded_at(&self, row: usize) -> Option<usize> {
        match &self.down.shown {
            Some(shown) => shown.get(row).copied(),
            None => (row < self.off.downloaded().len()).then_some(row),
        }
    }

    /// Треки списка из копий для очереди.
    pub(super) fn downloaded_list(&self, query: &str) -> Arc<Vec<Track>> {
        let tracks = self.off.downloaded();
        match filter::matching(&self.down.haystacks, query) {
            None => tracks.clone(),
            Some(found) => Arc::new(
                found
                    .into_iter()
                    .filter_map(|index| tracks.get(index).cloned())
                    .collect(),
            ),
        }
    }

    /// Переключатель включён и есть что показывать.
    fn only_active(&self) -> bool {
        self.down.only && self.off.count() > 0
    }

    /// Какие строки «Мне нравится» показаны при запросе `query`.
    pub(super) fn liked_shown(&self, query: &str) -> Option<Vec<usize>> {
        let found = filter::matching(&self.haystacks, query);
        if !self.only_active() {
            return found;
        }
        let tracks = self.tracks();
        Some(only(found, tracks.len(), |index| {
            tracks
                .get(index)
                .is_some_and(|track| self.is_offline(track))
        }))
    }

    /// Изменилось, что скачано: отфильтрованный список «Мне нравится» мог
    /// стать другим. Играющая из него очередь отвязывается.
    pub(super) fn refresh_only_downloaded(&mut self) {
        if !self.down.only {
            return;
        }
        let shown = self.liked_shown(&self.query);
        if shown != self.shown {
            self.shown = shown;
            self.detach(|key| matches!(key, ListKey::LikedFound(_)));
        }
    }

    pub(super) fn toggle_only_downloaded(&mut self) -> Task<Message> {
        self.down.only = !self.down.only;
        self.shown = self.liked_shown(&self.query);
        self.detach(|key| matches!(key, ListKey::LikedFound(_)));
        self.jump(0.0)
    }

    /// Список копий изменился.
    pub(super) fn downloaded_changed(&mut self) {
        let tracks = self.off.downloaded().clone();
        self.down.haystacks = tracks.iter().map(filter::haystack).collect();
        self.down.shown = filter::matching(&self.down.haystacks, &self.down.query);
        self.detach(|key| matches!(key, ListKey::Downloaded | ListKey::DownloadedFound(_)));
        self.refresh_only_downloaded();
        self.refresh_local_search();
    }

    /// Строки списка сместились: очередь из него живёт по своему списку,
    /// выделение снимается.
    fn detach(&mut self, stale: impl Fn(&ListKey) -> bool) {
        if let Some(queue) = &mut self.queue
            && stale(&queue.key)
        {
            queue.key = ListKey::Restored;
        }
        if self.selected.as_ref().is_some_and(|(key, _)| stale(key)) {
            self.selected = None;
        }
    }

    /// Новый запрос в «Скачанном».
    pub(super) fn search_downloaded(&mut self, query: String) -> Task<Message> {
        self.down.query = query;
        self.down.shown = filter::matching(&self.down.haystacks, &self.down.query);
        self.selected = None;
        self.jump(0.0)
    }

    /// Поиск без сети: по «Мне нравится» и скачанному.
    pub(super) fn refresh_local_search(&mut self) {
        if !self.net_off {
            return;
        }
        let found = local_search(self.tracks(), self.off.downloaded(), &self.search.input);
        if *self.down.found != found {
            self.down.found = Arc::new(found);
            self.detach(|key| matches!(key, ListKey::LocalFound(_)));
        }
    }

    // ------------------------------------------------------------ вид

    /// Высота блока над строками «Скачанного».
    pub(super) fn downloaded_top(&self) -> f32 {
        let info = if self.off.pending() > 0 { 2.0 } else { 1.0 };
        let below = if self.downloaded_count() == 0 {
            NOTHING_FOUND
        } else {
            browse::LIST_HEADER
        };
        browse::TOP_PAD
            + self.head(false).height
            + browse::HEADER_GAP
            + INFO * info
            + SEARCH_GAP
            + SEARCH_HEIGHT
            + SEARCH_GAP
            + below
    }

    fn downloaded_head<'a>(&'a self) -> Element<'a, App> {
        let tracks = self.off.downloaded();
        let head = self.head(false);
        let tile = container(iced::widget::center(icon(
            Icon::Download,
            head.cover * 0.4,
            theme::accent_text(),
        )))
        .width(head.cover)
        .height(head.cover)
        .style(|_| container::Style {
            background: Some(theme::surface_2().into()),
            border: Border::default().rounded(12),
            ..container::Style::default()
        });
        let actions = if tracks.is_empty() {
            Space::new().into()
        } else {
            self.list_actions(&ListKey::Downloaded, true, false)
        };
        let header = browse::detail_header(
            head,
            tile.into(),
            "Офлайн".to_owned(),
            TITLE.to_owned(),
            None,
            browse::list_stats(tracks),
            actions,
        );
        let line = |text: String| {
            container(theme::line(text, Style::Secondary, theme::text_secondary()))
                .height(INFO)
                .width(Length::Fill)
                .clip(true)
        };
        let count = self.off.downloaded().len();
        let mut info = column![line(format!(
            "{count} {} · {}",
            crate::texts::tracks_word(count),
            super::offline::size_text(self.off.used())
        ))];
        if self.off.pending() > 0 {
            info = info.push(line(self.offline_status()));
        }
        let below: Element<'a, App> = if tracks.is_empty() {
            container(state_block(
                widgets::badge(Icon::Download, theme::text_secondary(), theme::surface_2()),
                "Пока ничего не скачано",
                "Нажмите «Скачать» в меню трека или включите скачивание в «Настройки → Офлайн»"
                    .to_owned(),
                Space::new().into(),
            ))
            .height(NOTHING_FOUND)
            .into()
        } else if self.downloaded_count() == 0 {
            container(state_block(
                widgets::badge(Icon::Search, theme::text_secondary(), theme::surface_2()),
                "Ничего не нашлось",
                format!(
                    "Среди скачанного нет треков по запросу «{}».",
                    self.down.query.trim()
                ),
                widgets::action(
                    Kind::Secondary,
                    Some(Icon::Close),
                    "Сбросить поиск",
                    Some(Lib(Message::ClearSearch)),
                ),
            ))
            .height(NOTHING_FOUND)
            .into()
        } else {
            browse::inset(list_header(self.panel_width)).into()
        };
        column![
            Space::new().height(browse::TOP_PAD),
            browse::inset(header),
            Space::new().height(browse::HEADER_GAP),
            browse::inset(info),
            Space::new().height(SEARCH_GAP),
            browse::inset(search_box(&self.down.query)),
            Space::new().height(SEARCH_GAP),
            below,
        ]
        .into()
    }

    pub(super) fn downloaded_view<'a>(&'a self, covers: &'a Covers) -> Element<'a, App> {
        let key = if self.down.query.trim().is_empty() {
            ListKey::Downloaded
        } else {
            ListKey::DownloadedFound(self.down.query.clone())
        };
        let head = self.downloaded_head();
        let tracks = self.off.downloaded();
        let filtered = !matches!(key, ListKey::Downloaded);
        self.scroller(self.body(), Some(head), move |row| {
            let index = self.downloaded_at(row)?;
            let track = tracks.get(index)?;
            let at = if filtered { row } else { index };
            Some(browse::inset(self.track_row(&key, at, index + 1, track, covers)).into())
        })
    }

    /// Поле «Поиск трека» в «Мне нравится» и переключатель рядом. Дерево
    /// виджетов одно и то же, виден переключатель или нет: иначе поле теряло бы
    /// фокус.
    pub(super) fn liked_search_row<'a>(&'a self) -> Element<'a, App> {
        let on = self.only_active();
        let press = Some(Lib(Message::ToggleOnlyDownloaded));
        let toggle: Element<'a, App> = if self.off.count() == 0 {
            Space::new().into()
        } else if self.panel_width < NARROW_TOGGLE {
            widgets::with_tooltip(
                widgets::icon_button(Icon::Download, Size::M, on, press),
                "Только скачанные",
                tooltip::Position::Top,
            )
        } else {
            let kind = if on { Kind::Primary } else { Kind::Secondary };
            widgets::action(kind, Some(Icon::Download), "Только скачанные", press)
        };
        row![search_box(&self.query), toggle]
            .spacing(12)
            .align_y(Alignment::Center)
            .height(SEARCH_HEIGHT)
            .into()
    }
}

// ------------------------------------------------------------ чистые функции

/// Треки копий для раздела «Скачанное»: новые сверху, по одному на трек из
/// списка. Копия под чужим номером (замена, другой релиз, ссылка) показана
/// треком из списка; восстановленная без данных — «Трек <номер>».
pub(super) fn tracks(index: &Index) -> Vec<Track> {
    let mut copies: Vec<_> = index.tracks.iter().collect();
    copies.sort_by(|a, b| b.1.saved.cmp(&a.1.saved).then_with(|| a.0.cmp(b.0)));
    let mut seen = HashSet::new();
    copies
        .into_iter()
        .filter_map(|(key, entry)| {
            let origin = entry.origin(key);
            seen.insert(origin.to_owned())
                .then(|| entry.track().unwrap_or_else(|| unknown(origin)))
        })
        .collect()
}

/// Трек, о котором известен только номер.
fn unknown(id: &str) -> Track {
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
        warning: Warning::None,
        loudness: None,
        lyrics: None,
    }
}

/// Из найденного (`None` — все `len`) только те, что проходят `keep`.
fn only(found: Option<Vec<usize>>, len: usize, keep: impl Fn(usize) -> bool) -> Vec<usize> {
    match found {
        Some(found) => found.into_iter().filter(|index| keep(*index)).collect(),
        None => (0..len).filter(|index| keep(*index)).collect(),
    }
}

/// Поиск без сети: сначала «Мне нравится», потом остальное скачанное, каждый
/// трек один раз. Пустой запрос — ничего.
pub(super) fn local_search(liked: &[Track], downloaded: &[Track], query: &str) -> Vec<Track> {
    if query.trim().is_empty() {
        return Vec::new();
    }
    let mut seen = HashSet::new();
    let all: Vec<&Track> = liked
        .iter()
        .chain(downloaded)
        .filter(|track| seen.insert(track.id.as_str()))
        .collect();
    let haystacks: Vec<String> = all.iter().map(|track| filter::haystack(track)).collect();
    filter::matching(&haystacks, query)
        .into_iter()
        .flatten()
        .filter_map(|index| all.get(index).map(|track| (*track).clone()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::offline::Entry;

    fn track(id: &str, title: &str) -> Track {
        Track {
            title: Some(title.to_owned()),
            ..unknown(id)
        }
    }

    fn ids(tracks: &[Track]) -> Vec<&str> {
        tracks.iter().map(|track| track.id.as_str()).collect()
    }

    #[test]
    fn newest_first_one_per_track() {
        let origin = track("1", "Первый");
        let index = Index {
            tracks: [
                ("1".to_owned(), Entry::sample(10, Some(&origin))),
                // Замена того же трека под другим номером.
                ("9".to_owned(), Entry::sample(30, Some(&origin))),
                // Восстановлена без данных, в том числе по ссылке.
                ("url-2".to_owned(), Entry::sample(20, None)),
            ]
            .into(),
            ..Index::default()
        };
        let shown = tracks(&index);
        assert_eq!(ids(&shown), ["1", "2"]);
        assert_eq!(
            shown.get(1).and_then(|track| track.title.as_deref()),
            Some("Трек 2")
        );
    }

    #[test]
    fn only_downloaded_combines_with_search() {
        let even = |index: usize| index.is_multiple_of(2);
        assert_eq!(only(None, 4, even), [0, 2]);
        assert_eq!(only(Some(vec![1, 2, 3]), 4, even), [2]);
    }

    #[test]
    fn local_search_looks_through_likes_and_copies_once() {
        let liked = [track("1", "Ёлка"), track("2", "Дуб")];
        let copies = [track("1", "Ёлка"), track("3", "Ель и ёлка")];
        assert_eq!(ids(&local_search(&liked, &copies, "елка")), ["1", "3"]);
        assert!(local_search(&liked, &copies, "  ").is_empty());
    }
}
