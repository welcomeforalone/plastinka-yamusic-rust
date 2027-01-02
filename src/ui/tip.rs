//! Подсказка при наведении: появляется чуть погодя и плавно, так же тает.
//!
//! У `iced::widget::tooltip` есть только «показана» и «спрятана», поэтому виджет
//! свой. Пока курсор просто едет мимо, подсказки не мелькают; после нажатия
//! подсказка уходит и не мешает тому, что открылось.

use std::time::Duration;

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad, Renderer as _};
use iced::advanced::text::{self, Paragraph as _, Renderer as _};
use iced::advanced::widget::{self, Tree, Widget, tree};
use iced::advanced::{Clipboard, Shell, overlay};
use iced::animation::{Animation, Easing};
use iced::time::Instant;
use iced::widget::text::{LineHeight, Shaping, Wrapping};
use iced::widget::tooltip::Position;
use iced::{
    Border, Element, Event, Length, Pixels, Point, Rectangle, Size, Theme, Vector, mouse, window,
};

use super::anim;
use super::theme::{self, Style};

/// Сколько курсор стоит на месте, прежде чем подсказка начнёт проявляться.
const DELAY: Duration = Duration::from_millis(450);
/// Появление и уход.
const FADE: Duration = Duration::from_millis(160);
/// На сколько подсказка подъезжает, пока проявляется.
const RISE: f32 = 4.0;
/// Зазор до элемента и отступ от края окна.
const GAP: f32 = 11.0;
const EDGE: f32 = 5.0;
/// Поля вокруг подписи.
const PAD_X: f32 = 9.0;
const PAD_Y: f32 = 5.0;

type Paragraph = <iced::Renderer as text::Renderer>::Paragraph;

/// `content` с подсказкой `label` со стороны `position`.
pub fn tip<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    label: String,
    position: Position,
) -> Element<'a, Message> {
    Element::new(Tip {
        content: content.into(),
        label,
        position,
    })
}

struct Tip<'a, Message> {
    content: Element<'a, Message>,
    label: String,
    position: Position,
}

struct State {
    /// С какого момента курсор над элементом.
    over: Option<Instant>,
    /// Нажали: до следующего наведения подсказки нет.
    dismissed: bool,
    shown: Animation<bool>,
}

impl State {
    fn new() -> Self {
        Self {
            over: None,
            dismissed: false,
            shown: Animation::new(false)
                .duration(FADE)
                .easing(Easing::EaseOutCubic),
        }
    }

    /// Курсор над элементом (`over`) или ушёл.
    fn hover(&mut self, over: bool, now: Instant) {
        if !over {
            self.over = None;
            self.dismissed = false;
        } else if self.over.is_none() {
            self.over = Some(now);
        }
    }

    /// Должна ли подсказка быть видна; пока рано — когда проверить снова.
    fn wanted(&self, now: Instant) -> (bool, Option<Instant>) {
        let Some(since) = self.over.filter(|_| !self.dismissed) else {
            return (false, None);
        };
        match since.checked_add(DELAY) {
            Some(at) if now < at => (false, Some(at)),
            _ => (true, None),
        }
    }
}

impl<Message> Widget<Message, Theme, iced::Renderer> for Tip<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::new())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        match tree.children.first_mut() {
            Some(child) => self.content.as_widget_mut().layout(child, renderer, limits),
            None => layout::Node::new(Size::ZERO),
        }
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        if let Some(child) = tree.children.first_mut() {
            self.content.as_widget_mut().update(
                child, event, layout, cursor, renderer, clipboard, shell, viewport,
            );
        }
        let now = match event {
            Event::Window(window::Event::RedrawRequested(now)) => *now,
            Event::Mouse(_) | Event::Window(_) | Event::Touch(_) => Instant::now(),
            _ => return,
        };
        let state = tree.state.downcast_mut::<State>();
        state.hover(cursor.is_over(layout.bounds()), now);
        if matches!(event, Event::Mouse(mouse::Event::ButtonPressed(_))) {
            state.dismissed = state.over.is_some();
        }
        let (wanted, check_at) = state.wanted(now);
        if wanted != state.shown.value() {
            state.shown.go_mut(wanted, now);
            shell.invalidate_layout();
        }
        if let Some(at) = check_at {
            shell.request_redraw_at(window::RedrawRequest::At(at));
        }
        if state.shown.is_animating(now) {
            shell.request_redraw();
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        if let Some(child) = tree.children.first() {
            self.content
                .as_widget()
                .draw(child, renderer, theme, style, layout, cursor, viewport);
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        tree.children
            .first()
            .map_or(mouse::Interaction::None, |child| {
                self.content
                    .as_widget()
                    .mouse_interaction(child, layout, cursor, viewport, renderer)
            })
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn widget::Operation,
    ) {
        if let Some(child) = tree.children.first_mut() {
            self.content
                .as_widget_mut()
                .operate(child, layout, renderer, operation);
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, iced::Renderer>> {
        let shown = anim::progress(&tree.state.downcast_ref::<State>().shown, Instant::now());
        let inner = tree.children.first_mut().and_then(|child| {
            self.content
                .as_widget_mut()
                .overlay(child, layout, renderer, viewport, translation)
        });
        let bubble = (shown > 0.0).then(|| {
            overlay::Element::new(Box::new(Bubble {
                label: &self.label,
                position: self.position,
                target: layout.bounds() + translation,
                shown,
            }))
        });
        let layers: Vec<_> = inner.into_iter().chain(bubble).collect();
        (!layers.is_empty()).then(|| overlay::Group::with_children(layers).overlay())
    }
}

struct Bubble<'a> {
    label: &'a str,
    position: Position,
    target: Rectangle,
    shown: f32,
}

/// Где встать подсказке размером `size` у элемента `target`, не вылезая за
/// окно `window`.
fn place(position: Position, target: Rectangle, size: Size, window: Size) -> Point {
    let middle = Point::new(
        target.center_x() - size.width / 2.0,
        target.center_y() - size.height / 2.0,
    );
    let point = match position {
        Position::Top | Position::FollowCursor => {
            Point::new(middle.x, target.y - GAP - size.height)
        }
        Position::Bottom => Point::new(middle.x, target.y + target.height + GAP),
        Position::Left => Point::new(target.x - GAP - size.width, middle.y),
        Position::Right => Point::new(target.x + target.width + GAP, middle.y),
    };
    let keep = |at: f32, size: f32, room: f32| at.min(room - size - EDGE).max(EDGE);
    Point::new(
        keep(point.x, size.width, window.width),
        keep(point.y, size.height, window.height),
    )
}

fn caption(content: &str, bounds: Size) -> text::Text<&str, iced::Font> {
    let (size, line, font) = Style::Caption.metrics();
    text::Text {
        content,
        bounds,
        size: Pixels(size),
        line_height: LineHeight::Absolute(Pixels(line)),
        font,
        align_x: text::Alignment::Center,
        align_y: iced::alignment::Vertical::Center,
        shaping: Shaping::Advanced,
        wrapping: Wrapping::None,
    }
}

impl<Message> overlay::Overlay<Message, Theme, iced::Renderer> for Bubble<'_> {
    fn layout(&mut self, _renderer: &iced::Renderer, window: Size) -> layout::Node {
        let text = Paragraph::with_text(caption(self.label, Size::INFINITE)).min_bounds();
        let size = Size::new(
            text.width.ceil() + 2.0 * PAD_X,
            text.height.ceil() + 2.0 * PAD_Y,
        );
        layout::Node::new(size).move_to(place(self.position, self.target, size, window))
    }

    fn draw(
        &self,
        renderer: &mut iced::Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
    ) {
        // Подъезжает от элемента наружу.
        let back = RISE * (1.0 - self.shown);
        let shift = match self.position {
            Position::Top | Position::FollowCursor => Vector::new(0.0, back),
            Position::Bottom => Vector::new(0.0, -back),
            Position::Left => Vector::new(back, 0.0),
            Position::Right => Vector::new(-back, 0.0),
        };
        let bounds = layout.bounds() + shift;
        renderer.with_layer(bounds, |renderer| {
            // Цвета наоборот: подсказку не спутать с меню и карточками.
            renderer.fill_quad(
                Quad {
                    bounds,
                    border: Border::default().rounded(7),
                    ..Quad::default()
                },
                theme::alpha(theme::text_primary(), self.shown),
            );
            renderer.fill_text(
                caption(self.label, bounds.size()).with_content(self.label.to_owned()),
                bounds.center(),
                theme::alpha(theme::bg(), self.shown),
                bounds,
            );
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_after_a_pause_and_hides_on_press() {
        let start = Instant::now();
        let mut state = State::new();
        assert_eq!(state.wanted(start), (false, None));
        state.hover(true, start);
        assert_eq!(state.wanted(start), (false, Some(start + DELAY)));
        // Курсор двигается над тем же элементом: отсчёт не начинается заново.
        state.hover(true, start + DELAY / 2);
        assert_eq!(state.wanted(start + DELAY), (true, None));
        state.dismissed = true;
        assert_eq!(state.wanted(start + DELAY * 2), (false, None));
        // Ушёл и вернулся: подсказка снова работает.
        state.hover(false, start + DELAY * 2);
        state.hover(true, start + DELAY * 2);
        assert_eq!(state.wanted(start + DELAY * 3), (true, None));
    }

    /// Уронит: в окне без фокуса подсказка не успевает показаться — после
    /// ввода перерисовки идут только [`GRACE`](super::super::pause::GRACE).
    #[test]
    fn fits_into_the_unfocused_grace() {
        const {
            assert!(DELAY.as_millis() + FADE.as_millis() <= super::super::pause::GRACE.as_millis());
        }
    }

    #[test]
    fn stays_inside_the_window() {
        let window = Size::new(400.0, 300.0);
        let size = Size::new(120.0, 26.0);
        let target = |x, y| Rectangle::new(Point::new(x, y), Size::new(32.0, 32.0));
        let top = place(Position::Top, target(184.0, 200.0), size, window);
        assert_eq!(top, Point::new(140.0, 200.0 - GAP - 26.0));
        let corner = place(Position::Top, target(368.0, 0.0), size, window);
        assert_eq!(corner, Point::new(400.0 - 120.0 - EDGE, EDGE));
        let left = place(Position::Left, target(0.0, 100.0), size, window);
        assert_eq!(left.x, EDGE);
    }
}
