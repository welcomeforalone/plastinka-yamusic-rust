//! Анимации окна на `iced::Animation`.
//!
//! - [`hover_fill`] — фон, который плавно проявляется при наведении. Состояние
//!   анимации живёт в дереве виджетов, поэтому у каждой строки и кнопки своё.
//!   Кадры виджет просит сам и только пока идёт переход: в простое окно не
//!   перерисовывается.
//! - [`motion`] — сдвиг, масштаб и «вуаль» (полупрозрачный слой поверх) для
//!   появления экранов, диалогов, сообщений и полноэкранного плеера.
//!   Прозрачность целого поддерева — [`Motion::fade`] (своя правка
//!   `iced_wgpu`, в iced её нет).
//!
//! Длительности — в `docs/ui/stage-6.5.md`.

use std::time::Duration;

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad, Renderer as _};
use iced::advanced::widget::{self, Tree, Widget, tree};
use iced::advanced::{Clipboard, Shell, overlay};
use iced::animation::{Animation, Easing};
use iced::time::Instant;
use iced::{
    Border, Color, Element, Event, Length, Rectangle, Shadow, Size, Theme, Transformation, Vector,
    mouse, window,
};

use super::theme;

/// Смена цвета при наведении.
pub const HOVER: Duration = Duration::from_millis(120);
/// Дорожку перемотки взяли или отпустили.
pub const GRAB: Duration = Duration::from_millis(160);
/// Появление раздела или экрана.
pub const PAGE: Duration = Duration::from_millis(200);
/// Меню, диалоги, сообщения.
pub const PANEL: Duration = Duration::from_millis(220);
/// Вход и выход полноэкранного плеера.
pub const FULLSCREEN: Duration = Duration::from_millis(320);
/// Перекрёстное затухание обложек.
pub const COVER: Duration = Duration::from_millis(260);

/// Переход «выкл → вкл», который уже начался в `now`.
pub fn entering(duration: Duration, now: Instant) -> Animation<bool> {
    Animation::new(false)
        .duration(duration)
        .easing(Easing::EaseOutCubic)
        .go(true, now)
}

/// Переход в покое: включён или выключен без анимации.
pub fn settled(value: bool, duration: Duration) -> Animation<bool> {
    Animation::new(value)
        .duration(duration)
        .easing(Easing::EaseOutCubic)
}

/// Доля перехода: 0 — выключено, 1 — включено.
pub fn progress(animation: &Animation<bool>, now: Instant) -> f32 {
    animation.interpolate(0.0, 1.0, now)
}

// ---------------------------------------------------------------- всплывающие панели

/// Появление и уход всплывающих окошек: меню трека и волны, «Настройки звука»,
/// «Слушать вместе», громкость. Закон у всех один.
pub const POPOVER: Duration = Duration::from_millis(220);

/// Переход всплывающей панели в покое. Время идёт линейно, кривые накладывает
/// [`Popover`]: закрытие — то же движение в обратную сторону, поэтому его можно
/// прервать на любом кадре без скачка.
pub fn popover(value: bool) -> Animation<bool> {
    Animation::new(value)
        .duration(POPOVER)
        .easing(Easing::Linear)
}

/// Кадр всплывающей панели: карточка проявляется вместе со всем, что на ней
/// лежит ([`Motion::fade`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Popover {
    /// Непрозрачность карточки с содержимым.
    pub fade: f32,
    /// Доля сдвига и масштаба: 0 — исходное положение, 1 — на месте.
    pub motion: f32,
}

impl Popover {
    pub fn at(animation: &Animation<bool>, now: Instant) -> Self {
        Self::from_progress(progress(animation, now))
    }

    /// Кадр для линейной доли времени `t` (0 — закрыта, 1 — открыта).
    pub fn from_progress(t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        Self {
            // Мягко с обоих концов: ни вспышки на первом кадре, ни обрыва на
            // последнем.
            fade: t * t * (3.0 - 2.0 * t),
            motion: ease_out_cubic(t),
        }
    }

    /// Панель видна хоть немного.
    pub fn visible(&self) -> bool {
        self.fade > 0.0
    }
}

fn ease_out_cubic(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}

// ---------------------------------------------------------------- наведение

/// Фон `idle`, при наведении плавно переходит в `hovered`.
pub fn hover_fill<'a, Message>(
    content: impl Into<Element<'a, Message>>,
    idle: Color,
    hovered: Color,
    radius: f32,
) -> HoverFill<'a, Message> {
    HoverFill {
        content: content.into(),
        idle,
        hovered,
        pressed: None,
        outline: None,
        radius,
    }
}

pub struct HoverFill<'a, Message> {
    content: Element<'a, Message>,
    idle: Color,
    hovered: Color,
    pressed: Option<Color>,
    outline: Option<Color>,
    radius: f32,
}

impl<Message> HoverFill<'_, Message> {
    /// Фон, пока зажата левая кнопка мыши. Нажатие на кнопку внутри (сердце
    /// в строке) сюда не доходит.
    pub fn pressed(mut self, color: Color) -> Self {
        self.pressed = Some(color);
        self
    }

    /// Обводка 1 px внутри края: выбранная строка.
    pub fn outline(mut self, color: Option<Color>) -> Self {
        self.outline = color;
        self
    }
}

struct HoverState {
    hovered: bool,
    pressed: bool,
    animation: Animation<bool>,
}

impl<Message> Widget<Message, Theme, iced::Renderer> for HoverFill<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<HoverState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(HoverState {
            hovered: false,
            pressed: false,
            animation: Animation::new(false)
                .duration(HOVER)
                .easing(Easing::EaseOut),
        })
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
        let state = tree.state.downcast_mut::<HoverState>();
        if self.pressed.is_some() {
            let pressed = match event {
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                    !shell.is_event_captured() && cursor.is_over(layout.bounds())
                }
                Event::Mouse(
                    mouse::Event::ButtonReleased(mouse::Button::Left) | mouse::Event::CursorLeft,
                ) => false,
                _ => state.pressed,
            };
            if pressed != state.pressed {
                state.pressed = pressed;
                shell.request_redraw();
            }
        }
        match event {
            Event::Window(window::Event::RedrawRequested(now)) => {
                if state.animation.is_animating(*now) {
                    shell.request_redraw();
                }
            }
            Event::Mouse(_) | Event::Window(_) | Event::Touch(_) => {
                let over = cursor.is_over(layout.bounds());
                if over != state.hovered {
                    state.hovered = over;
                    state.animation.go_mut(over, Instant::now());
                    shell.request_redraw();
                }
            }
            _ => {}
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
        let state = tree.state.downcast_ref::<HoverState>();
        let t = progress(&state.animation, Instant::now());
        let color = match self.pressed {
            Some(pressed) if state.pressed && state.hovered => pressed,
            _ => theme::mix(self.idle, self.hovered, t),
        };
        if color.a > 0.0 || self.outline.is_some() {
            let mut border = Border::default().rounded(self.radius);
            if let Some(outline) = self.outline {
                border = border.width(1).color(outline);
            }
            renderer.fill_quad(
                Quad {
                    bounds: layout.bounds(),
                    border,
                    ..Quad::default()
                },
                color,
            );
        }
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
        let child = tree.children.first_mut()?;
        self.content
            .as_widget_mut()
            .overlay(child, layout, renderer, viewport, translation)
    }
}

impl<'a, Message: 'a> From<HoverFill<'a, Message>> for Element<'a, Message> {
    fn from(fill: HoverFill<'a, Message>) -> Self {
        Element::new(fill)
    }
}

// ---------------------------------------------------------------- подсветка меню

/// Сколько длится переезд подсветки меню: к этому времени пружина успокаивается
/// (отклонение меньше 0,1 %).
pub const NAV_GLIDE: Duration = Duration::from_millis(550);

/// Пружина переезда подсветки (как таблетка нижнего меню на телефоне, но
/// мягче: затухание 0,8, жёсткость 260, масса 1): доля пути через `elapsed`.
/// Плавный ход и едва заметный перелёт за 1 (около 1,5 %), после
/// [`NAV_GLIDE`] — ровно 1.
pub fn nav_spring(elapsed: Duration) -> f32 {
    const DAMPING: f32 = 0.8;
    const STIFFNESS: f32 = 260.0;
    if elapsed >= NAV_GLIDE {
        return 1.0;
    }
    let t = elapsed.as_secs_f32();
    let natural = STIFFNESS.sqrt();
    let decay = DAMPING * natural;
    let damped = natural * (1.0 - DAMPING * DAMPING).sqrt();
    1.0 - (-decay * t).exp() * ((damped * t).cos() + decay / damped * (damped * t).sin())
}

/// На ходу подсветка вытягивается по направлению движения максимум на эту долю
/// («капля», как на телефоне).
const NAV_STRETCH: f32 = 0.4;

/// Одна подсветка на всё меню: скругленный прямоугольник `color` под пунктом
/// `target` (номер ребёнка в колонке `content`). Когда `started` меняется,
/// подсветка переезжает от того места, где была на экране, к новому пункту за
/// долю пути `progress` ([`nav_spring`]); посреди пути она вытягивается.
pub fn nav_highlight<'a, Message>(
    content: impl Into<Element<'a, Message>>,
    target: usize,
    started: Option<Instant>,
    progress: f32,
    color: Color,
    radius: f32,
) -> NavHighlight<'a, Message> {
    NavHighlight {
        content: content.into(),
        target,
        started,
        progress,
        color,
        radius,
    }
}

pub struct NavHighlight<'a, Message> {
    content: Element<'a, Message>,
    target: usize,
    started: Option<Instant>,
    progress: f32,
    color: Color,
    radius: f32,
}

#[derive(Default)]
struct NavHighlightState {
    /// Переезд, который уже учтён: при смене начинается новый.
    started: Option<Instant>,
    /// Откуда едет подсветка (её место на экране в момент начала).
    from: Option<Rectangle>,
    /// Последнее нарисованное место без вытягивания.
    last: std::cell::Cell<Option<Rectangle>>,
}

/// Место подсветки на доле пути `t` от `from` к `to` (без вытягивания).
fn lerp_rect(from: Rectangle, to: Rectangle, t: f32) -> Rectangle {
    let lerp = |a: f32, b: f32| a + (b - a) * t;
    Rectangle {
        x: lerp(from.x, to.x),
        y: lerp(from.y, to.y),
        width: lerp(from.width, to.width),
        height: lerp(from.height, to.height),
    }
}

/// Вытягивание по вертикали: чем дальше от обоих концов пути (в высотах
/// пункта), тем выше, до [`NAV_STRETCH`]; у концов — как есть.
fn stretch_rect(rect: Rectangle, from: Rectangle, to: Rectangle) -> Rectangle {
    if to.height <= 0.0 {
        return rect;
    }
    let away = (rect.y - from.y).abs().min((rect.y - to.y).abs()) / to.height;
    let grow = rect.height * NAV_STRETCH * (away * 2.0).min(1.0);
    Rectangle {
        y: rect.y - grow / 2.0,
        height: rect.height + grow,
        ..rect
    }
}

impl<Message> Widget<Message, Theme, iced::Renderer> for NavHighlight<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<NavHighlightState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(NavHighlightState {
            started: self.started,
            ..NavHighlightState::default()
        })
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        let state = tree.state.downcast_mut::<NavHighlightState>();
        if state.started != self.started {
            // Новый переезд: от того места, где подсветка сейчас на экране
            // (в том числе посреди прошлого переезда).
            state.started = self.started;
            state.from = state.last.get();
        }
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
        let state = tree.state.downcast_ref::<NavHighlightState>();
        if let Some(to) = layout.children().nth(self.target).map(|item| item.bounds()) {
            let (place, drawn) = match state.from {
                Some(from) if self.progress < 1.0 => {
                    let place = lerp_rect(from, to, self.progress);
                    (place, stretch_rect(place, from, to))
                }
                _ => (to, to),
            };
            state.last.set(Some(place));
            renderer.fill_quad(
                Quad {
                    bounds: drawn,
                    border: Border::default().rounded(self.radius),
                    ..Quad::default()
                },
                self.color,
            );
        }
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
        let child = tree.children.first_mut()?;
        self.content
            .as_widget_mut()
            .overlay(child, layout, renderer, viewport, translation)
    }
}

impl<'a, Message: 'a> From<NavHighlight<'a, Message>> for Element<'a, Message> {
    fn from(highlight: NavHighlight<'a, Message>) -> Self {
        Element::new(highlight)
    }
}

// ---------------------------------------------------------------- переключатели

/// Подсветка под ребёнком `target` ряда или колонки `content`: при смене
/// номера переезжает той же пружиной, что и в меню. Ход держит сам виджет, и
/// кадры он просит только на время переезда.
pub fn glide<'a, Message>(
    content: impl Into<Element<'a, Message>>,
    target: usize,
    color: Color,
    shadow: Shadow,
    radius: f32,
) -> Glide<'a, Message> {
    Glide {
        content: content.into(),
        target,
        color,
        shadow,
        radius,
    }
}

pub struct Glide<'a, Message> {
    content: Element<'a, Message>,
    target: usize,
    color: Color,
    shadow: Shadow,
    radius: f32,
}

struct GlideState {
    target: usize,
    /// Откуда и с какого времени едет подсветка.
    from: Option<(Rectangle, Instant)>,
    /// Последнее нарисованное место относительно виджета: при прокрутке
    /// страницы подсветка стоит на месте.
    last: std::cell::Cell<Option<Rectangle>>,
}

impl<Message> Widget<Message, Theme, iced::Renderer> for Glide<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<GlideState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(GlideState {
            target: self.target,
            from: None,
            last: std::cell::Cell::new(None),
        })
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        let state = tree.state.downcast_mut::<GlideState>();
        if state.target != self.target {
            state.target = self.target;
            state.from = state.last.get().map(|place| (place, Instant::now()));
        }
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
        if let Event::Window(window::Event::RedrawRequested(now)) = event {
            let state = tree.state.downcast_mut::<GlideState>();
            match state.from {
                Some((_, started)) if now.saturating_duration_since(started) < NAV_GLIDE => {
                    shell.request_redraw();
                }
                _ => state.from = None,
            }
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
        let state = tree.state.downcast_ref::<GlideState>();
        let origin = layout.bounds().position() - iced::Point::ORIGIN;
        if let Some(item) = layout.children().nth(self.target) {
            let to = item.bounds() - origin;
            let place = match state.from {
                Some((from, started)) => lerp_rect(
                    from,
                    to,
                    nav_spring(Instant::now().saturating_duration_since(started)),
                ),
                None => to,
            };
            state.last.set(Some(place));
            renderer.fill_quad(
                Quad {
                    bounds: place + origin,
                    border: Border::default().rounded(self.radius),
                    shadow: self.shadow,
                    ..Quad::default()
                },
                self.color,
            );
        }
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
        let child = tree.children.first_mut()?;
        self.content
            .as_widget_mut()
            .overlay(child, layout, renderer, viewport, translation)
    }
}

impl<'a, Message: 'a> From<Glide<'a, Message>> for Element<'a, Message> {
    fn from(glide: Glide<'a, Message>) -> Self {
        Element::new(glide)
    }
}

// ---------------------------------------------------------------- появление

/// На сколько диалог поднимается, пока проявляется.
pub const DIALOG_RISE: f32 = 8.0;

/// Содержимое проявляется, когда впервые попадает в окно, и тает, когда его
/// закрыли ([`Appear::open`]): для диалогов, которые своей анимации не хранят.
/// Ведёт себя как [`Popover`].
pub fn appear<'a, Message>(content: impl Into<Element<'a, Message>>) -> Appear<'a, Message> {
    Appear {
        content: content.into(),
        rise: 0.0,
        open: true,
    }
}

pub struct Appear<'a, Message> {
    content: Element<'a, Message>,
    rise: f32,
    open: bool,
}

impl<Message> Appear<'_, Message> {
    /// Поднимается на место с `rise` пикселей ниже.
    pub fn rise(mut self, rise: f32) -> Self {
        self.rise = rise;
        self
    }

    /// `false` — содержимое закрыли: оно тает и ничего не нажимает. Держать
    /// его в окне надо ещё [`POPOVER`].
    pub fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }
}

struct AppearState(Animation<bool>);

impl<Message> Widget<Message, Theme, iced::Renderer> for Appear<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<AppearState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(AppearState(popover(false).go(true, Instant::now())))
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        let AppearState(animation) = tree.state.downcast_mut();
        if animation.value() != self.open {
            animation.go_mut(self.open, Instant::now());
        }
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
            if self.open {
                self.content.as_widget_mut().update(
                    child, event, layout, cursor, renderer, clipboard, shell, viewport,
                );
            } else if matches!(event, Event::Window(window::Event::RedrawRequested(_))) {
                // Закрытое получает только перерисовку, и тихо: без неё кнопки
                // iced рисуются недоступными и на время угасания сереют.
                let mut dropped = Vec::new();
                let mut muted = Shell::new(&mut dropped);
                self.content.as_widget_mut().update(
                    child,
                    event,
                    layout,
                    mouse::Cursor::Unavailable,
                    renderer,
                    clipboard,
                    &mut muted,
                    viewport,
                );
            }
        }
        let AppearState(animation) = tree.state.downcast_ref();
        if let Event::Window(window::Event::RedrawRequested(now)) = event
            && animation.is_animating(*now)
        {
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
        let Some(child) = tree.children.first() else {
            return;
        };
        let content = self.content.as_widget();
        let AppearState(animation) = tree.state.downcast_ref();
        let frame = Popover::at(animation, Instant::now());
        if !frame.visible() {
            return;
        }
        if frame.fade >= 1.0 {
            content.draw(child, renderer, theme, style, layout, cursor, viewport);
            return;
        }
        let rise = Transformation::translate(0.0, self.rise * (1.0 - frame.motion));
        let wide = viewport.expand(self.rise);
        renderer.with_opacity(frame.fade, |renderer| {
            renderer.with_transformation(rise, |renderer| {
                content.draw(child, renderer, theme, style, layout, cursor, &wide);
            });
        });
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
        self.content.as_widget_mut().overlay(
            tree.children.first_mut()?,
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, Message: 'a> From<Appear<'a, Message>> for Element<'a, Message> {
    fn from(appear: Appear<'a, Message>) -> Self {
        Element::new(appear)
    }
}

// ---------------------------------------------------------------- движение

/// Содержимое со сдвигом `offset` и масштабом `scale` относительно центра.
/// События идут как обычно: переходы короткие, и в покое сдвига нет.
pub fn motion<'a, Message>(content: impl Into<Element<'a, Message>>) -> Motion<'a, Message> {
    Motion {
        content: content.into(),
        offset: Vector::ZERO,
        scale: 1.0,
        veil: None,
        opacity: 1.0,
    }
}

pub struct Motion<'a, Message> {
    content: Element<'a, Message>,
    offset: Vector,
    scale: f32,
    veil: Option<(Color, f32)>,
    /// Непрозрачность содержимого (место в раскладке остаётся).
    opacity: f32,
}

impl<Message> Motion<'_, Message> {
    pub fn offset(mut self, x: f32, y: f32) -> Self {
        self.offset = Vector::new(x, y);
        self
    }

    pub fn scale(mut self, scale: f32) -> Self {
        self.scale = scale;
        self
    }

    /// Слой цвета `color` поверх содержимого (со скруглением `radius`).
    /// Прозрачный — не рисуется.
    pub fn veil(mut self, color: Color, radius: f32) -> Self {
        self.veil = (color.a > 0.0).then_some((color, radius));
        self
    }

    /// Содержимое бледнеет целиком: 0 — не рисуется, 1 — как есть.
    pub fn fade(mut self, opacity: f32) -> Self {
        self.opacity = opacity;
        self
    }

    fn transformation(&self, bounds: Rectangle) -> Option<Transformation> {
        let still = self.offset == Vector::ZERO && (self.scale - 1.0).abs() < f32::EPSILON;
        if still || !self.scale.is_finite() || self.scale <= 0.0 {
            return None;
        }
        let center = bounds.center();
        Some(
            Transformation::translate(center.x + self.offset.x, center.y + self.offset.y)
                * Transformation::scale(self.scale)
                * Transformation::translate(-center.x, -center.y),
        )
    }
}

impl<Message> Widget<Message, Theme, iced::Renderer> for Motion<'_, Message> {
    fn tag(&self) -> tree::Tag {
        self.content.as_widget().tag()
    }

    fn state(&self) -> tree::State {
        self.content.as_widget().state()
    }

    fn children(&self) -> Vec<Tree> {
        self.content.as_widget().children()
    }

    fn diff(&self, tree: &mut Tree) {
        self.content.as_widget().diff(tree);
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
        self.content.as_widget_mut().layout(tree, renderer, limits)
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
        self.content.as_widget_mut().update(
            tree, event, layout, cursor, renderer, clipboard, shell, viewport,
        );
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
        let bounds = layout.bounds();
        let draw = |renderer: &mut iced::Renderer, viewport: &Rectangle| {
            if self.opacity >= 1.0 {
                self.content
                    .as_widget()
                    .draw(tree, renderer, theme, style, layout, cursor, viewport);
            } else if self.opacity > 0.0 {
                renderer.with_opacity(self.opacity, |renderer| {
                    self.content
                        .as_widget()
                        .draw(tree, renderer, theme, style, layout, cursor, viewport);
                });
            }
            if let Some((color, radius)) = self.veil {
                renderer.fill_quad(
                    Quad {
                        bounds,
                        border: Border::default().rounded(radius),
                        ..Quad::default()
                    },
                    color,
                );
            }
        };
        match self.transformation(bounds) {
            Some(transformation) => {
                // Сдвинутое содержимое не должно отсекаться по старому месту.
                let wide = viewport.expand(bounds.width.max(bounds.height));
                renderer.with_transformation(transformation, |renderer| draw(renderer, &wide));
            }
            None => draw(renderer, viewport),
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
        self.content
            .as_widget()
            .mouse_interaction(tree, layout, cursor, viewport, renderer)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn widget::Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(tree, layout, renderer, operation);
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, iced::Renderer>> {
        self.content
            .as_widget_mut()
            .overlay(tree, layout, renderer, viewport, translation)
    }
}

impl<'a, Message: 'a> From<Motion<'a, Message>> for Element<'a, Message> {
    fn from(motion: Motion<'a, Message>) -> Self {
        Element::new(motion)
    }
}

// ---------------------------------------------------------------- значки под курсором

/// `top` поверх `base` проявляется под курсором и тает, когда он ушёл. Место
/// занимает `base`. У `iced::widget::hover` верх появляется за один кадр.
pub fn hover_reveal<'a, Message: 'a>(
    base: impl Into<Element<'a, Message>>,
    top: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    Element::new(HoverReveal {
        layers: [base.into(), top.into()],
    })
}

struct HoverReveal<'a, Message> {
    /// Низ и верх.
    layers: [Element<'a, Message>; 2],
}

struct HoverRevealState(Animation<bool>);

impl<Message> Widget<Message, Theme, iced::Renderer> for HoverReveal<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<HoverRevealState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(HoverRevealState(settled(false, GRAB)))
    }

    fn children(&self) -> Vec<Tree> {
        self.layers.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.layers);
    }

    fn size(&self) -> Size<Length> {
        let [base, _] = &self.layers;
        base.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        let [base, _] = &self.layers;
        base.as_widget().size_hint()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let [base, top] = &mut self.layers;
        let mut trees = tree.children.iter_mut();
        let (Some(base_tree), Some(top_tree)) = (trees.next(), trees.next()) else {
            return layout::Node::new(Size::ZERO);
        };
        let base = base.as_widget_mut().layout(base_tree, renderer, limits);
        let size = base.size();
        let room = layout::Limits::new(Size::ZERO, size);
        let top = top.as_widget_mut().layout(top_tree, renderer, &room);
        layout::Node::with_children(size, vec![base, top])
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
        let over = cursor.is_over(layout.bounds());
        let now = match event {
            Event::Window(window::Event::RedrawRequested(now)) => *now,
            _ => Instant::now(),
        };
        let HoverRevealState(shown) = tree.state.downcast_mut();
        if over != shown.value() {
            shown.go_mut(over, now);
            shell.request_redraw();
        }
        let moving = shown.is_animating(now);
        if moving && matches!(event, Event::Window(window::Event::RedrawRequested(_))) {
            shell.request_redraw();
        }
        // Верх видит события первым. Ушедший курсор и отпущенную кнопку он
        // должен заметить, даже когда его уже не видно.
        let leaving = matches!(
            event,
            Event::Mouse(mouse::Event::CursorMoved { .. } | mouse::Event::ButtonReleased(_))
        );
        let children = self.layers.iter_mut().zip(&mut tree.children);
        for (index, ((layer, child), child_layout)) in
            children.zip(layout.children()).enumerate().rev()
        {
            if index == 1 && !(over || moving || leaving) {
                continue;
            }
            layer.as_widget_mut().update(
                child,
                event,
                child_layout,
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            );
            if shell.is_event_captured() {
                return;
            }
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
        let Some(bounds) = layout.bounds().intersection(viewport) else {
            return;
        };
        let HoverRevealState(shown) = tree.state.downcast_ref();
        let shown = progress(shown, Instant::now());
        let children = self.layers.iter().zip(&tree.children);
        for (index, ((layer, child), child_layout)) in children.zip(layout.children()).enumerate() {
            let layer = layer.as_widget();
            if index == 0 {
                layer.draw(
                    child,
                    renderer,
                    theme,
                    style,
                    child_layout,
                    cursor,
                    viewport,
                );
            } else if shown > 0.0 {
                renderer.with_layer(bounds, |renderer| {
                    renderer.with_opacity(shown, |renderer| {
                        layer.draw(
                            child,
                            renderer,
                            theme,
                            style,
                            child_layout,
                            cursor,
                            viewport,
                        );
                    });
                });
            }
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
        let children = self.layers.iter().zip(&tree.children);
        children
            .zip(layout.children())
            .map(|((layer, child), child_layout)| {
                layer
                    .as_widget()
                    .mouse_interaction(child, child_layout, cursor, viewport, renderer)
            })
            .filter(|interaction| *interaction != mouse::Interaction::None)
            .last()
            .unwrap_or_default()
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn widget::Operation,
    ) {
        let children = self.layers.iter_mut().zip(&mut tree.children);
        for ((layer, child), child_layout) in children.zip(layout.children()) {
            layer
                .as_widget_mut()
                .operate(child, child_layout, renderer, operation);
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
        let children = self.layers.iter_mut().zip(&mut tree.children);
        let layers: Vec<_> = children
            .zip(layout.children())
            .filter_map(|((layer, child), child_layout)| {
                layer
                    .as_widget_mut()
                    .overlay(child, child_layout, renderer, viewport, translation)
            })
            .collect();
        (!layers.is_empty()).then(|| overlay::Group::with_children(layers).overlay())
    }
}

// ---------------------------------------------------------------- подмена

/// Под курсором — `hovered`, иначе `idle`. В отличие от `hover` из iced,
/// рисуется только один вариант: `hover` кладёт верхний слой поверх
/// нижнего, и номер трека просвечивал из-под кнопки Play.
pub fn swap<'a, Message: 'a>(
    idle: impl Into<Element<'a, Message>>,
    hovered: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    Element::new(Swap {
        idle: idle.into(),
        hovered: hovered.into(),
    })
}

struct Swap<'a, Message> {
    idle: Element<'a, Message>,
    hovered: Element<'a, Message>,
}

#[derive(Default)]
struct SwapState {
    hovered: bool,
}

impl<'a, Message> Swap<'a, Message> {
    /// Вариант для состояния `hovered` и его номер среди детей.
    fn pick(&self, hovered: bool) -> (&Element<'a, Message>, usize) {
        if hovered {
            (&self.hovered, 1)
        } else {
            (&self.idle, 0)
        }
    }
}

impl<Message> Widget<Message, Theme, iced::Renderer> for Swap<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<SwapState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(SwapState::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.idle), Tree::new(&self.hovered)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&[&self.idle, &self.hovered]);
    }

    fn size(&self) -> Size<Length> {
        self.idle.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.idle.as_widget().size_hint()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let mut trees = tree.children.iter_mut();
        let (Some(idle_tree), Some(hovered_tree)) = (trees.next(), trees.next()) else {
            return layout::Node::new(Size::ZERO);
        };
        let idle = self
            .idle
            .as_widget_mut()
            .layout(idle_tree, renderer, limits);
        let hovered = self
            .hovered
            .as_widget_mut()
            .layout(hovered_tree, renderer, limits);
        layout::Node::with_children(idle.size(), vec![idle, hovered])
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
        let over = cursor.is_over(layout.bounds());
        let state = tree.state.downcast_mut::<SwapState>();
        if over != state.hovered {
            state.hovered = over;
            shell.request_redraw();
        }
        // События получает только видимый вариант.
        let index = usize::from(over);
        let content = if over {
            &mut self.hovered
        } else {
            &mut self.idle
        };
        if let (Some(child), Some(child_layout)) =
            (tree.children.get_mut(index), layout.children().nth(index))
        {
            content.as_widget_mut().update(
                child,
                event,
                child_layout,
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            );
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
        let (content, index) = self.pick(cursor.is_over(layout.bounds()));
        if let (Some(child), Some(child_layout)) =
            (tree.children.get(index), layout.children().nth(index))
        {
            content.as_widget().draw(
                child,
                renderer,
                theme,
                style,
                child_layout,
                cursor,
                viewport,
            );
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
        let (content, index) = self.pick(cursor.is_over(layout.bounds()));
        match (tree.children.get(index), layout.children().nth(index)) {
            (Some(child), Some(child_layout)) => content.as_widget().mouse_interaction(
                child,
                child_layout,
                cursor,
                viewport,
                renderer,
            ),
            _ => mouse::Interaction::None,
        }
    }
}

// ---------------------------------------------------------------- столбики

/// Сколько раз в секунду перерисовываются столбики играющего трека.
const EQUALIZER_FPS: f32 = 30.0;

/// Три прыгающих столбика у играющего трека. Пока виден, сам просит кадры
/// 30 раз в секунду; `moving` — `false` на паузе или пока звук ждёт сеть:
/// тогда столбики стоят.
pub fn equalizer<'a, Message: 'a>(color: Color, moving: bool) -> Element<'a, Message> {
    Element::new(Equalizer { color, moving })
}

struct Equalizer {
    color: Color,
    moving: bool,
}

/// Время, с которого считаются колебания: общее у всех столбиков, чтобы
/// после перестройки строки они не прыгали.
fn equalizer_clock(now: Instant) -> f32 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    let start = *START.get_or_init(|| now);
    now.saturating_duration_since(start).as_secs_f32()
}

/// Высоты трёх столбиков (доли 0..1) в момент `t` секунд.
fn equalizer_heights(t: f32) -> [f32; 3] {
    // Разные частоты и сдвиги: столбики не ходят в ногу.
    // Модуль синуса: полный подъём и спад за π / speed секунд, 1–1,4 с.
    let bar = |speed: f32, phase: f32| 0.3 + 0.7 * (t * speed + phase).sin().abs();
    [bar(2.9, 0.0), bar(3.9, 1.1), bar(2.4, 2.3)]
}

impl<Message> Widget<Message, Theme, iced::Renderer> for Equalizer {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(13.0), Length::Fixed(16.0))
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &iced::Renderer,
        _limits: &layout::Limits,
    ) -> layout::Node {
        layout::Node::new(Size::new(13.0, 16.0))
    }

    fn update(
        &mut self,
        _tree: &mut Tree,
        event: &Event,
        _layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _renderer: &iced::Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        if self.moving
            && let Event::Window(window::Event::RedrawRequested(now)) = event
        {
            shell.request_redraw_at(*now + Duration::from_secs_f32(1.0 / EQUALIZER_FPS));
        }
    }

    fn draw(
        &self,
        _tree: &Tree,
        renderer: &mut iced::Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let heights = if self.moving {
            equalizer_heights(equalizer_clock(Instant::now()))
        } else {
            [0.6, 1.0, 0.45]
        };
        for (index, share) in heights.into_iter().enumerate() {
            let height = (bounds.height * share).max(2.0);
            renderer.fill_quad(
                Quad {
                    bounds: Rectangle {
                        x: bounds.x + index as f32 * 5.0,
                        y: bounds.y + bounds.height - height,
                        width: 3.0,
                        height,
                    },
                    border: Border::default().rounded(1.5),
                    ..Quad::default()
                },
                self.color,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entering_runs_from_zero_to_one() {
        let start = Instant::now();
        let animation = entering(PAGE, start);
        assert!(progress(&animation, start) < 0.01);
        assert!(animation.is_animating(start));
        let end = start + PAGE + Duration::from_millis(5);
        assert!((progress(&animation, end) - 1.0).abs() < 1e-6);
        assert!(!animation.is_animating(end));
    }

    #[test]
    fn settled_does_not_animate() {
        let now = Instant::now();
        let animation = settled(true, PANEL);
        assert!(!animation.is_animating(now));
        assert!((progress(&animation, now) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn popover_frames_start_and_end_softly() {
        let closed = Popover::from_progress(0.0);
        assert!(!closed.visible() && closed.motion.abs() < 1e-6);
        let open = Popover::from_progress(1.0);
        assert!((open.fade - 1.0).abs() < 1e-6 && (open.motion - 1.0).abs() < 1e-6);
        // Кадры монотонны, и при 60 Гц ни один не меняет непрозрачность больше,
        // чем на восьмую: окошко не вспыхивает и не обрывается.
        let frames = POPOVER.as_secs_f32() * 60.0;
        let mut last = closed;
        for step in 1..=frames.ceil() as u8 {
            let frame = Popover::from_progress(f32::from(step) / frames);
            assert!(frame.fade >= last.fade && frame.motion >= last.motion);
            assert!(frame.fade - last.fade < 0.125, "{last:?} {frame:?}");
            last = frame;
        }
    }

    #[test]
    fn popover_closes_along_the_same_path() {
        let start = Instant::now();
        let mut animation = popover(false);
        assert!(!animation.is_animating(start));
        animation.go_mut(true, start);
        let half = start + POPOVER / 2;
        assert!((progress(&animation, half) - 0.5).abs() < 0.02);
        let opened = start + POPOVER;
        assert!((progress(&animation, opened) - 1.0).abs() < 1e-6);
        animation.go_mut(false, opened);
        assert!((progress(&animation, opened + POPOVER / 2) - 0.5).abs() < 0.02);
        assert!(progress(&animation, opened + POPOVER).abs() < 1e-6);
    }

    #[test]
    fn nav_spring_starts_at_zero_overshoots_slightly_and_settles() {
        assert!(nav_spring(Duration::ZERO).abs() < 1e-6);
        let samples: Vec<f32> = (0..=55)
            .map(|ms| nav_spring(Duration::from_millis(ms * 10)))
            .collect();
        let peak = samples.iter().copied().fold(0.0_f32, f32::max);
        // Едва заметный перелёт (около 1,5 %).
        assert!(peak > 1.005 && peak < 1.03, "перелёт {peak}");
        // Половину пути проходит быстро, к концу почти на месте.
        assert!(nav_spring(Duration::from_millis(120)) > 0.5);
        assert!((nav_spring(Duration::from_millis(500)) - 1.0).abs() < 0.005);
        assert_eq!(nav_spring(NAV_GLIDE), 1.0);
        assert_eq!(nav_spring(Duration::from_secs(5)), 1.0);
    }

    #[test]
    fn nav_highlight_stretches_only_on_the_way() {
        let from = Rectangle::new(iced::Point::new(0.0, 0.0), Size::new(200.0, 40.0));
        let to = Rectangle::new(iced::Point::new(0.0, 420.0), Size::new(200.0, 40.0));
        assert_eq!(stretch_rect(from, from, to), from);
        assert_eq!(stretch_rect(to, from, to), to);
        let middle = lerp_rect(from, to, 0.5);
        let stretched = stretch_rect(middle, from, to);
        assert!((stretched.height - 40.0 * (1.0 + NAV_STRETCH)).abs() < 1e-3);
        // Вытягивается симметрично относительно центра.
        assert!((stretched.center_y() - middle.center_y()).abs() < 1e-3);
    }
}
