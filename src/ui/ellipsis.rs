//! Однострочный текст с многоточием. В iced 0.14 многоточия нет: длинная
//! строка без переноса просто обрезается краем, часто посреди буквы. Эти
//! виджеты меряют строку и, если она не помещается, заменяют конец на «…».
//! Результат кэшируется в состоянии виджета: строка меряется заново только
//! при смене текста, ширины, размера или шрифта.

use std::borrow::Cow;

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::text::{self, Paragraph as _, paragraph::Plain};
use iced::advanced::widget::{Operation, Tree, Widget, tree};
use iced::advanced::{Clipboard, Shell};
use iced::alignment::Vertical;
use iced::widget::text::{LineHeight, Rich, Shaping, Span, Style, Wrapping};
use iced::widget::{rich_text, span};
use iced::{Color, Element, Event, Font, Length, Pixels, Point, Rectangle, Size, Theme, mouse};

type Paragraph = <iced::Renderer as text::Renderer>::Paragraph;

/// Чем заменяется отрезанный конец.
const ELLIPSIS: &str = "…";
/// Допуск при сравнении ширин: дробные пиксели от округления раскладки.
const EPSILON: f32 = 0.5;

/// Размер, высота строки и шрифт текста.
#[derive(Clone, Copy, PartialEq)]
struct Metrics {
    size: f32,
    line_height: f32,
    font: Font,
}

impl Metrics {
    fn text(
        self,
        content: &str,
        bounds: Size,
        align_x: text::Alignment,
        align_y: Vertical,
    ) -> text::Text<&str, Font> {
        text::Text {
            content,
            bounds,
            size: Pixels(self.size),
            line_height: LineHeight::Absolute(Pixels(self.line_height)),
            font: self.font,
            align_x,
            align_y,
            shaping: Shaping::default(),
            wrapping: Wrapping::None,
        }
    }

    fn paragraph(self, content: &str) -> Paragraph {
        let bounds = Size::new(f32::INFINITY, self.line_height);
        Paragraph::with_text(self.text(content, bounds, text::Alignment::Left, Vertical::Top))
    }

    /// Ширина строки без ограничений.
    fn measure(self, content: &str) -> f32 {
        self.paragraph(content).min_width()
    }

    /// Сколько байт `content` оставить перед «…», чтобы всё уместилось в
    /// `max`. `None` — строка помещается целиком.
    fn cut(self, content: &str, max: f32) -> Option<usize> {
        let full = self.paragraph(content);
        if full.min_width() <= max + EPSILON {
            return None;
        }
        // Место под текст без многоточия. Символ под этой точкой — первый,
        // который уже не помещается.
        let room = (max - self.measure(ELLIPSIS)).max(0.0);
        let hit = full
            .hit_test(Point::new(room, self.line_height / 2.0))
            .map_or(0, text::Hit::cursor);
        let mut end = floor_boundary(content, hit);
        loop {
            let candidate = format!("{}{ELLIPSIS}", head(content, end));
            if end == 0 || self.measure(&candidate) <= max + EPSILON {
                return Some(end);
            }
            end = floor_boundary(content, end.saturating_sub(1));
        }
    }
}

/// Начало строки до байта `end` без пробелов на конце.
fn head(content: &str, end: usize) -> &str {
    content
        .get(..end.min(content.len()))
        .unwrap_or_default()
        .trim_end()
}

/// Ближайшая слева граница символа, не дальше конца строки.
fn floor_boundary(content: &str, index: usize) -> usize {
    let mut index = index.min(content.len());
    while index > 0 && !content.is_char_boundary(index) {
        index -= 1;
    }
    index
}

/// По чему кэшируется обрезка: текст, ширина и метрики.
struct Key {
    content: String,
    max: f32,
    metrics: Metrics,
}

impl Key {
    fn matches<'s>(
        &self,
        mut parts: impl Iterator<Item = &'s str>,
        max: f32,
        metrics: Metrics,
    ) -> bool {
        (self.max - max).abs() <= f32::EPSILON && self.metrics == metrics && {
            // Сравниваем по кускам, не склеивая строку заново.
            let mut rest = self.content.as_str();
            parts.all(|part| match rest.strip_prefix(part) {
                Some(tail) => {
                    rest = tail;
                    true
                }
                None => false,
            }) && rest.is_empty()
        }
    }
}

/// Кэш обрезки: для какого текста и ширины считали и где режем.
#[derive(Default)]
struct Fit {
    key: Option<Key>,
    cut: Option<usize>,
}

impl Fit {
    /// Где резать склейку `parts` при ширине `max` и пересчитана ли обрезка.
    /// Считает заново (`compute` по склейке), только если что-то поменялось.
    fn get<'s>(
        &mut self,
        parts: impl Iterator<Item = &'s str> + Clone,
        max: f32,
        metrics: Metrics,
        compute: impl FnOnce(&str) -> Option<usize>,
    ) -> (Option<usize>, bool) {
        let fresh = self
            .key
            .as_ref()
            .is_none_or(|key| !key.matches(parts.clone(), max, metrics));
        if fresh {
            let content: String = parts.collect();
            self.cut = compute(&content);
            self.key = Some(Key {
                content,
                max,
                metrics,
            });
        }
        (self.cut, fresh)
    }
}

/// Однострочный текст: если не помещается по ширине, конец заменяется на «…».
pub struct Line<'a> {
    content: Cow<'a, str>,
    metrics: Metrics,
    width: Length,
    height: Length,
    align_x: text::Alignment,
    align_y: Vertical,
    style: Box<dyn Fn(&Theme) -> Style + 'a>,
}

impl<'a> Line<'a> {
    pub fn new(
        content: impl text::IntoFragment<'a>,
        size: f32,
        line_height: f32,
        font: Font,
        color: Color,
    ) -> Self {
        Self {
            content: content.into_fragment(),
            metrics: Metrics {
                size,
                line_height,
                font,
            },
            width: Length::Shrink,
            height: Length::Shrink,
            align_x: text::Alignment::Default,
            align_y: Vertical::Top,
            style: Box::new(move |_| Style { color: Some(color) }),
        }
    }

    pub fn width(mut self, width: impl Into<Length>) -> Self {
        self.width = width.into();
        self
    }

    pub fn height(mut self, height: impl Into<Length>) -> Self {
        self.height = height.into();
        self
    }

    pub fn size(mut self, size: impl Into<Pixels>) -> Self {
        self.metrics.size = size.into().0;
        self
    }

    pub fn line_height(mut self, line_height: impl Into<LineHeight>) -> Self {
        self.metrics.line_height = line_height.into().to_absolute(Pixels(self.metrics.size)).0;
        self
    }

    pub fn font(mut self, font: impl Into<Font>) -> Self {
        self.metrics.font = font.into();
        self
    }

    pub fn align_x(mut self, alignment: impl Into<text::Alignment>) -> Self {
        self.align_x = alignment.into();
        self
    }

    pub fn align_y(mut self, alignment: impl Into<Vertical>) -> Self {
        self.align_y = alignment.into();
        self
    }

    /// По центру по обеим осям.
    pub fn center(self) -> Self {
        self.align_x(text::Alignment::Center)
            .align_y(Vertical::Center)
    }

    pub fn color(self, color: impl Into<Color>) -> Self {
        let color = color.into();
        self.style(move |_| Style { color: Some(color) })
    }

    pub fn style(mut self, style: impl Fn(&Theme) -> Style + 'a) -> Self {
        self.style = Box::new(style);
        self
    }
}

#[derive(Default)]
struct LineState {
    paragraph: Plain<Paragraph>,
    fit: Fit,
    /// Обрезанная строка с «…»; `None` — показываем исходную целиком.
    shown: Option<String>,
}

impl<Message> Widget<Message, Theme, iced::Renderer> for Line<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<LineState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(LineState::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(self.width, self.height)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        _renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let state = tree.state.downcast_mut::<LineState>();
        layout::sized(limits, self.width, self.height, |limits| {
            let bounds = limits.max();
            // Строку, выровненную влево, меряем тем же абзацем, которым
            // рисуем: если она помещается (почти всегда), второй раскладки нет.
            let left = matches!(
                self.align_x,
                text::Alignment::Default | text::Alignment::Left
            );
            let paragraph = &mut state.paragraph;
            let (cut, fresh) = state.fit.get(
                std::iter::once(self.content.as_ref()),
                bounds.width,
                self.metrics,
                |content| {
                    if left {
                        let _ = paragraph.update(self.metrics.text(
                            content,
                            bounds,
                            self.align_x,
                            self.align_y,
                        ));
                        if paragraph.min_width() <= bounds.width + EPSILON {
                            return None;
                        }
                    }
                    self.metrics.cut(content, bounds.width)
                },
            );
            if fresh {
                state.shown = cut.map(|end| format!("{}{ELLIPSIS}", head(&self.content, end)));
            }
            let shown = state.shown.as_deref().unwrap_or(&self.content);
            let _ = state.paragraph.update(self.metrics.text(
                shown,
                bounds,
                self.align_x,
                self.align_y,
            ));
            state.paragraph.min_bounds()
        })
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &Theme,
        defaults: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_ref::<LineState>();
        iced::advanced::widget::text::draw(
            renderer,
            defaults,
            layout.bounds(),
            state.paragraph.raw(),
            (self.style)(theme),
            viewport,
        );
    }

    fn operate(
        &mut self,
        _tree: &mut Tree,
        layout: Layout<'_>,
        _renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        operation.text(None, layout.bounds(), &self.content);
    }
}

impl<'a, Message: 'a> From<Line<'a>> for Element<'a, Message> {
    fn from(line: Line<'a>) -> Self {
        Element::new(line)
    }
}

/// Одна строка из кусков, часть из них — ссылки (исполнители через
/// запятую). Не помещается — конец заменяется на «…», ссылки в видимой
/// части работают как обычно.
pub struct Links<'a, Message: Clone + 'static> {
    parts: Vec<(Cow<'a, str>, Option<Message>)>,
    metrics: Metrics,
    color: Color,
    inner: Rich<'a, Message, Message>,
}

impl<'a, Message: Clone + 'static> Links<'a, Message> {
    pub fn new(
        parts: Vec<(Cow<'a, str>, Option<Message>)>,
        size: f32,
        line_height: f32,
        font: Font,
        color: Color,
    ) -> Self {
        let metrics = Metrics {
            size,
            line_height,
            font,
        };
        let inner = build(&parts, None, metrics, color);
        Self {
            parts,
            metrics,
            color,
            inner,
        }
    }
}

/// Текст со ссылками из кусков `parts`, обрезанный до байта `cut` склейки.
fn build<'a, Message: Clone + 'static>(
    parts: &[(Cow<'a, str>, Option<Message>)],
    cut: Option<usize>,
    metrics: Metrics,
    color: Color,
) -> Rich<'a, Message, Message> {
    let mut spans: Vec<Span<'a, Message, Font>> = Vec::with_capacity(parts.len() + 1);
    let mut offset = 0;
    for (content, link) in parts {
        let end = offset + content.len();
        let piece: Cow<'a, str> = match cut {
            Some(cut) if cut <= offset => break,
            Some(cut) if cut < end => {
                Cow::Owned(head(content, cut.saturating_sub(offset)).to_owned())
            }
            _ => content.clone(),
        };
        let item = span(piece).color(color);
        spans.push(match link {
            Some(message) => item.link(message.clone()),
            None => item,
        });
        offset = end;
    }
    if cut.is_some() {
        spans.push(span(ELLIPSIS).color(color));
    }
    rich_text(spans)
        .size(metrics.size)
        .line_height(LineHeight::Absolute(Pixels(metrics.line_height)))
        .font(metrics.font)
        .wrapping(Wrapping::None)
        .on_link_click(|message| message)
}

impl<Message: Clone + 'static> Links<'_, Message> {
    fn inner(&self) -> &dyn Widget<Message, Theme, iced::Renderer> {
        &self.inner
    }
}

impl<Message: Clone + 'static> Widget<Message, Theme, iced::Renderer> for Links<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Fit>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(Fit::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(self.inner())]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&[self.inner()]);
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Shrink, Length::Shrink)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let max = limits.max().width;
        let fit = tree.state.downcast_mut::<Fit>();
        let metrics = self.metrics;
        let (cut, _) = fit.get(
            self.parts.iter().map(|(content, _)| content.as_ref()),
            max,
            metrics,
            |content| metrics.cut(content, max),
        );
        if cut.is_some() {
            self.inner = build(&self.parts, cut, self.metrics, self.color);
        }
        let Some(child) = tree.children.first_mut() else {
            return layout::Node::new(Size::ZERO);
        };
        let node = self.inner.layout(child, renderer, limits);
        layout::Node::with_children(node.size(), vec![node])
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
        if let (Some(child), Some(inner)) = (tree.children.first_mut(), layout.children().next()) {
            self.inner.update(
                child, event, inner, cursor, renderer, clipboard, shell, viewport,
            );
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &Theme,
        defaults: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        if let (Some(child), Some(inner)) = (tree.children.first(), layout.children().next()) {
            self.inner
                .draw(child, renderer, theme, defaults, inner, cursor, viewport);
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
        match (tree.children.first(), layout.children().next()) {
            (Some(child), Some(inner)) => self
                .inner
                .mouse_interaction(child, inner, cursor, viewport, renderer),
            _ => mouse::Interaction::None,
        }
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        if let (Some(child), Some(inner)) = (tree.children.first_mut(), layout.children().next()) {
            self.inner.operate(child, inner, renderer, operation);
        }
    }
}

impl<'a, Message: Clone + 'static> From<Links<'a, Message>> for Element<'a, Message> {
    fn from(links: Links<'a, Message>) -> Self {
        Element::new(links)
    }
}

#[cfg(test)]
mod tests {
    use super::{floor_boundary, head};

    #[test]
    fn boundary_never_splits_a_character() {
        let text = "Ёлка";
        // «Ё» занимает два байта: середина символа сдвигается влево.
        assert_eq!(floor_boundary(text, 1), 0);
        assert_eq!(floor_boundary(text, 2), 2);
        assert_eq!(floor_boundary(text, 100), text.len());
        assert_eq!(floor_boundary("", 3), 0);
    }

    #[test]
    fn head_drops_trailing_spaces() {
        assert_eq!(head("one two", 4), "one");
        assert_eq!(head("abc", 0), "");
        assert_eq!(head("abc", 10), "abc");
    }
}
