//! Панель «Очередь» справа (360 px, на месте панели текста): что играет и
//! что дальше. Строки те же, что в списках (с заменами FckCensor), в
//! компактном виде. Щелчок по строке играет с этого трека, очередь не
//! пересоздаётся. Как в официальном клиенте: «Недавно играли» (история
//! сеанса, до 20), «Сейчас играет» и один следующий трек.

use std::sync::Arc;

use iced::widget::{button, column, container, row, scrollable, stack};
use iced::{Alignment, Border, Element, Length, Padding, Task};

use super::super::anim;
use super::super::covers::Covers;
use super::super::icons::Icon;
use super::super::queue::{ListKey, Queue};
use super::super::rail;
use super::super::scroll;
use super::super::theme::{self, Style};
use super::super::widgets;
use super::lyrics::note;
use super::{App, Lib, Library, Message, cover_art, plugins};
use crate::api::Track;

/// Сколько следующих треков показываем в «Далее»: один, как в официальном
/// клиенте.
pub const UPCOMING: usize = 1;
/// Прокручиваемый список панели.
const QUEUE_ID: &str = "queue-panel";
/// Высота строки и заголовка раздела: по ним считается прокрутка к «Сейчас
/// играет».
const ROW: f32 = 56.0;
const SECTION: f32 = 36.0;
/// Поля списка и строки внутри него, промежуток между частями строки.
const PAD: f32 = 12.0;
const ROW_PAD: f32 = 8.0;
const GAP: f32 = 12.0;
/// Сторона обложки в строке.
const COVER: f32 = 44.0;
/// Насколько видны обложки уже сыгранного.
const PAST_COVER: f32 = 0.6;

/// Какая это строка: уже сыграна, звучит, следующая.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Past,
    Now,
    Next,
}

impl Library {
    /// Номера треков, которые идут дальше (до [`UPCOMING`]): с учётом
    /// перемешивания и недоступных треков. В «Моей волне» — показанные
    /// вперёд треки волны.
    pub fn queue_upcoming(&self) -> Vec<usize> {
        let Some(queue) = &self.queue else {
            return Vec::new();
        };
        let censor = self.plugins.fckcensor.then_some(&self.censor);
        let relinks = &self.relinks;
        let shuffle = !self.in_wave() && self.player.shuffle;
        queue.upcoming(
            shuffle,
            &|track| plugins::playable(censor, relinks, track),
            UPCOMING,
        )
    }

    /// Обложки строк панели (для загрузки), пока она открыта.
    pub fn queue_covers(&self) -> Vec<&str> {
        if !self.queue_open() {
            return Vec::new();
        }
        let next = self.queue.as_ref().into_iter().flat_map(|queue| {
            self.queue_upcoming()
                .into_iter()
                .filter_map(|index| queue.get(index))
        });
        self.recent_tracks()
            .into_iter()
            .chain(next)
            .filter_map(|track| self.art_track(track).cover_uri.as_deref())
            .collect()
    }

    /// «Недавно играли»: история сеанса, уже сыгранные треки этой очереди и
    /// серверная история, без повторов, до 20, свежие рядом с текущим.
    /// Ошибка загрузки серверной истории не мешает: тогда её просто нет.
    pub fn recent_tracks(&self) -> Vec<&Track> {
        let session: Vec<&Track> = self.history.tracks().collect();
        let censor = self.plugins.fckcensor.then_some(&self.censor);
        let relinks = &self.relinks;
        let shuffle = !self.in_wave() && self.player.shuffle;
        let before: Vec<&Track> = self
            .queue
            .as_ref()
            .map(|queue| {
                queue
                    .before(
                        shuffle,
                        &|track| plugins::playable(censor, relinks, track),
                        crate::ui::history::LIMIT,
                    )
                    .into_iter()
                    .filter_map(|index| queue.get(index))
                    .collect()
            })
            .unwrap_or_default();
        let server = self.server_recent();
        crate::ui::history::merge_recent(
            self.current().map(|track| track.id.as_str()),
            &session,
            &before,
            &server,
            crate::ui::history::LIMIT,
        )
    }

    /// Прокручивает панель так, чтобы «Сейчас играет» было сверху.
    pub(super) fn queue_scroll_to_current(&self) -> Task<Message> {
        iced::widget::operation::scroll_to(
            QUEUE_ID,
            scrollable::AbsoluteOffset {
                x: None,
                y: Some(current_offset(self.recent_tracks().len())),
            },
        )
    }

    /// Содержимое панели: «Недавно играли», «Сейчас играет», «Далее» (один
    /// следующий трек).
    pub(super) fn queue_content<'a>(&'a self, covers: &'a Covers) -> Element<'a, App> {
        let (Some(queue), Some(current)) = (&self.queue, self.current()) else {
            return note(
                Icon::Queue,
                "Очередь пуста",
                "Включите трек из списка",
                None,
            );
        };
        let mut list = column![];
        let recent = self.recent_tracks();
        if !recent.is_empty() {
            list = list.push(section("Недавно играли"));
            for (index, track) in recent.into_iter().enumerate() {
                list = list.push(self.queue_row(
                    covers,
                    track,
                    Place::Past,
                    Some(Lib(Message::PlayHistory(index))),
                ));
            }
        }
        list = list
            .push(section("Сейчас играет"))
            .push(self.queue_row(covers, current, Place::Now, None))
            .push(section("Далее"));
        match self
            .queue_upcoming()
            .first()
            .and_then(|index| queue.get(*index).map(|track| (*index, track)))
        {
            Some((index, track)) => {
                list = list.push(self.queue_row(
                    covers,
                    track,
                    Place::Next,
                    Some(Lib(Message::PlayQueueAt(index))),
                ));
            }
            None => {
                list = list.push(
                    container(theme::line(
                        "Дальше ничего нет",
                        Style::Secondary,
                        theme::text_tertiary(),
                    ))
                    .padding([8.0, ROW_PAD]),
                );
            }
        }
        scroll::smooth(
            scrollable(list.padding(Padding::default().left(PAD).right(PAD).bottom(16)))
                .id(QUEUE_ID)
                .direction(scroll::bar(scroll::EDGE))
                .style(scroll::thin)
                .width(Length::Fill)
                .height(Length::Fill),
        )
    }

    /// Строка: обложка, название, исполнитель, длительность. Показывается то,
    /// что слышно (с заменой FckCensor). Без `on_press` строка не нажимается.
    fn queue_row<'a>(
        &'a self,
        covers: &'a Covers,
        original: &'a Track,
        place: Place,
        on_press: Option<App>,
    ) -> Element<'a, App> {
        let track = self.shown(original);
        // Без сети нескачанное приглушено и не нажимается.
        let no_net = self.net_off && place != Place::Now && !self.track_playable(original);
        let title_color = match place {
            _ if no_net => theme::text_disabled(),
            Place::Past => theme::text_secondary(),
            Place::Now => theme::accent_text(),
            Place::Next => theme::text_primary(),
        };
        // «Копия» перед названием, если вместо недоступного трека играет копия.
        let mut name = row![].spacing(6).align_y(Alignment::Center);
        if let Some(tag) = super::copies::tag(self.link(original)) {
            name = name.push(tag);
        }
        let name = name.push(
            container(theme::line(
                track.display_title(),
                Style::BodyMedium,
                title_color,
            ))
            .clip(true),
        );
        // «E» и исполнители-ссылки; исполнители без id — просто текст.
        let mut artists = row![].spacing(6).align_y(Alignment::Center);
        if self.is_offline(original) {
            artists = artists.push(super::browse::saved_mark());
        }
        if plugins::is_explicit(track) {
            artists = artists.push(plugins::explicit_badge());
        }
        let artists = artists.push(super::browse::artist_links(
            &track.artists,
            Style::Secondary,
            theme::text_secondary(),
        ));
        let cover = {
            let _ink = theme::Ink::enter(if no_net {
                super::browse::DIM_COVER
            } else if place == Place::Past {
                PAST_COVER
            } else {
                1.0
            });
            widgets::cover(
                cover_art(covers, self.art_track(original)),
                COVER,
                widgets::RADIUS_S,
            )
        };
        let content = row![
            cover,
            column![name, container(artists).clip(true)].width(Length::Fill),
            theme::line(
                track.duration_text(),
                Style::Secondary,
                theme::text_tertiary()
            ),
        ]
        .spacing(GAP)
        .height(ROW)
        .padding([0.0, ROW_PAD])
        .align_y(Alignment::Center);
        let Some(message) = on_press else {
            // Дорожка: сколько этой песни уже сыграно.
            let line = container(rail::thin(self.played()))
                .height(ROW)
                .align_y(Alignment::End)
                .padding(Padding {
                    top: 0.0,
                    right: ROW_PAD,
                    bottom: 2.0,
                    left: ROW_PAD + COVER + GAP,
                });
            return container(stack![content, line])
                .width(Length::Fill)
                .style(|_| container::Style {
                    background: Some(theme::surface_2().into()),
                    border: Border::default().rounded(widgets::RADIUS_M),
                    ..container::Style::default()
                })
                .into();
        };
        if no_net {
            return container(content).width(Length::Fill).into();
        }
        let button = button(content)
            .width(Length::Fill)
            .padding(0)
            .style(|_, status| button::Style {
                background: match status {
                    button::Status::Pressed => Some(theme::surface_3().into()),
                    _ => None,
                },
                border: Border::default().rounded(widgets::RADIUS_M),
                ..button::Style::default()
            })
            .on_press(message);
        anim::hover_fill(
            button,
            theme::clear(theme::surface_2()),
            theme::surface_2(),
            widgets::RADIUS_M,
        )
        .into()
    }

    /// Играть трек из истории: он есть в текущей очереди — как `PlayQueueAt`;
    /// иначе очередь становится из одного этого трека (проще и надёжнее, чем
    /// вставлять в чужой порядок и перемешивание).
    pub(super) fn play_history(&mut self, index: usize) -> Option<super::Effect> {
        let track = (*self.recent_tracks().get(index)?).clone();
        let found = self
            .queue
            .as_ref()
            .and_then(|queue| queue_position(&queue.tracks, &track.id));
        if let Some(at) = found {
            return self.play_queue_at(at);
        }
        self.chosen = Some(track.id.clone());
        self.player.skipped = 0;
        let queue = Queue::new(ListKey::History, Arc::new(vec![track]), 0);
        self.queue = Some(queue);
        self.play_context = crate::api::HistoryContext::History;
        self.remember_source(&ListKey::History);
        self.start(0, 0.0)
    }

    /// Играть с трека `index` текущей очереди: очередь та же, перемешивание
    /// и список не трогаются. Включённый вручную трек Slopless не пропускает.
    pub(super) fn play_queue_at(&mut self, index: usize) -> Option<super::Effect> {
        let id = self.queue.as_ref()?.get(index)?.id.clone();
        self.chosen = Some(id);
        self.player.skipped = 0;
        self.start(index, 0.0)
    }
}

fn section<'a>(title: &'a str) -> Element<'a, App> {
    container(theme::line(title, Style::Caption, theme::text_tertiary()))
        .height(SECTION)
        .padding(Padding {
            top: 14.0,
            right: ROW_PAD,
            bottom: 6.0,
            left: ROW_PAD,
        })
        .into()
}

/// На сколько прокрутить список, чтобы «Сейчас играет» оказалось сверху:
/// над ним заголовок «Недавно играли» и строки истории. Без истории — 0.
pub fn current_offset(history: usize) -> f32 {
    if history == 0 {
        return 0.0;
    }
    SECTION + history as f32 * ROW
}

/// Номер трека `id` в списке очереди.
fn queue_position(tracks: &[Track], id: &str) -> Option<usize> {
    tracks.iter().position(|track| track.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_track_follows() {
        assert_eq!(UPCOMING, 1);
    }

    #[test]
    fn offset_skips_the_history_block() {
        assert_eq!(current_offset(0), 0.0);
        assert_eq!(current_offset(1), SECTION + ROW);
        assert!(current_offset(5) > current_offset(4));
    }
}
