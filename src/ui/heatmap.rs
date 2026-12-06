//! Карта прослушиваний (экран «Статистика»): сетка года, подписи месяцев и
//! строк. Один виджет на квадах и тексте (без `canvas`): шаг клетки считается
//! из доступной ширины, поэтому сетка всегда во всю карточку и без прокрутки.
//! Клетка — 0,8 шага, зазор — 0,2 шага. Наведение публикует день под курсором
//! (или `None`), состояние хранит экран. Будущие дни года рисуются бледно и
//! наведения не дают.

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad, Renderer as _};
use iced::advanced::text::{self, Renderer as _};
use iced::advanced::widget::Tree;
use iced::advanced::{Clipboard, Shell, Widget};
use iced::alignment::Vertical;
use iced::widget::text::{LineHeight, Shaping, Wrapping};
use iced::{Border, Color, Element, Event, Length, Pixels, Point, Rectangle, Size, Theme, mouse};

use crate::api::Ymd;
use crate::plugins::listen_heatmap::{HeatCell, HeatMonthLabel, ROW_LABELS};
use crate::ui::Message as App;
use crate::ui::theme::{self, Style};

/// Строк в сетке (дней недели).
pub const ROWS: usize = 7;
/// Колонка подписей строк слева и строка подписей месяцев сверху с отступом.
const LABEL_WIDTH: f32 = 28.0;
const MONTH_HEIGHT: f32 = 16.0;
const MONTH_GAP: f32 = 4.0;
/// Границы шага клетки. Нижняя — с запасом под минимальное окно (960 px:
/// при 54 столбцах шаг там около 10,9 px); верхняя — сетка не раздувается, а
/// встаёт по центру.
pub const MIN_STEP: f32 = 8.0;
pub const MAX_STEP: f32 = 32.0;
/// Доли шага: клетка и скругление клетки.
const CELL_SHARE: f32 = 0.8;
const RADIUS_SHARE: f32 = 0.18;

/// Размеры сетки при ширине `width` и `columns` столбцах.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Geometry {
    /// Шаг клетки.
    step: f32,
    /// Левый край колонки подписей строк (при большом шаге сетка по центру).
    left: f32,
    columns: usize,
}

impl Geometry {
    fn new(width: f32, columns: usize) -> Self {
        let count = columns.max(1) as f32;
        let free = (width - LABEL_WIDTH).max(0.0);
        let step = (free / count).clamp(MIN_STEP, MAX_STEP);
        let used = LABEL_WIDTH + step * count;
        Self {
            step,
            left: ((width - used) / 2.0).max(0.0),
            columns,
        }
    }

    fn cell(self) -> f32 {
        self.step * CELL_SHARE
    }

    /// Левый край первого столбца и верхний край первой строки.
    fn origin(self) -> (f32, f32) {
        (self.left + LABEL_WIDTH, MONTH_HEIGHT + MONTH_GAP)
    }

    /// Высота виджета: подписи месяцев и семь строк без последнего зазора.
    fn height(self) -> f32 {
        MONTH_HEIGHT + MONTH_GAP + ROWS as f32 * self.step - (self.step - self.cell())
    }

    /// Столбец и строка по смещению от левого верхнего угла виджета. Зазор
    /// относится к своей клетке: подсветка не мигает на границах.
    fn slot_at(self, dx: f32, dy: f32) -> Option<(usize, usize)> {
        let (ox, oy) = self.origin();
        let (x, y) = (dx - ox, dy - oy);
        if !x.is_finite() || !y.is_finite() || x < 0.0 || y < 0.0 {
            return None;
        }
        let (col, row) = (
            (x / self.step).floor() as usize,
            (y / self.step).floor() as usize,
        );
        (col < self.columns && row < ROWS).then_some((col, row))
    }
}

/// Цвет клетки: уровень 0 — нейтральный, 1..4 — акцент с альфой; будущий день
/// — бледнее нуля.
fn cell_color(cell: &HeatCell) -> Color {
    if cell.future {
        return theme::alpha(theme::surface_3(), 0.4);
    }
    level_color(cell.level)
}

fn level_color(level: u8) -> Color {
    match level {
        0 => theme::surface_3(),
        1 => theme::alpha(theme::accent(), 0.25),
        2 => theme::alpha(theme::accent(), 0.5),
        3 => theme::alpha(theme::accent(), 0.75),
        _ => theme::accent(),
    }
}

/// Цвет клетки легенды по уровню 0..=4.
pub fn legend_color(level: u8) -> Color {
    level_color(level)
}

/// Карта. `hovered` — день, выбранный наведением (хранит экран).
pub fn view<'a>(
    cells: Vec<HeatCell>,
    labels: Vec<HeatMonthLabel>,
    columns: usize,
    hovered: Option<Ymd>,
    on_hover: impl Fn(Option<Ymd>) -> App + 'a,
) -> Element<'a, App> {
    Element::new(Map {
        cells,
        labels,
        columns,
        hovered,
        on_hover: Box::new(on_hover),
    })
}

struct Map<'a> {
    cells: Vec<HeatCell>,
    labels: Vec<HeatMonthLabel>,
    columns: usize,
    hovered: Option<Ymd>,
    on_hover: Box<dyn Fn(Option<Ymd>) -> App + 'a>,
}

impl Map<'_> {
    /// Прошедший день под смещением; будущий и пустое место — `None`.
    fn day_at(&self, geometry: Geometry, dx: f32, dy: f32) -> Option<Ymd> {
        let (col, row) = geometry.slot_at(dx, dy)?;
        self.cells
            .iter()
            .find(|cell| cell.col == col && cell.row == row && !cell.future)
            .map(|cell| cell.day)
    }
}

fn caption(content: &str) -> text::Text<String, iced::Font> {
    let (size, line, font) = Style::Caption.metrics();
    text::Text {
        content: content.to_owned(),
        bounds: Size::new(f32::INFINITY, line),
        size: Pixels(size),
        line_height: LineHeight::Absolute(Pixels(line)),
        font,
        align_x: text::Alignment::Left,
        align_y: Vertical::Top,
        shaping: Shaping::Advanced,
        wrapping: Wrapping::None,
    }
}

impl Widget<App, Theme, iced::Renderer> for Map<'_> {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Shrink)
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let width = limits.max().width;
        let width = if width.is_finite() { width } else { 0.0 };
        let height = Geometry::new(width, self.columns).height();
        layout::Node::new(limits.resolve(Length::Fill, Length::Fixed(height), Size::ZERO))
    }

    fn update(
        &mut self,
        _tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &iced::Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, App>,
        _viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let geometry = Geometry::new(bounds.width, self.columns);
        // Позиция берётся из курсора: внутри прокрутки он уже пересчитан.
        let day = match event {
            Event::Mouse(mouse::Event::CursorMoved { .. }) => cursor
                .position_over(bounds)
                .and_then(|point| self.day_at(geometry, point.x - bounds.x, point.y - bounds.y)),
            Event::Mouse(mouse::Event::CursorLeft) => None,
            _ => return,
        };
        if day != self.hovered {
            shell.publish((self.on_hover)(day));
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
        let geometry = Geometry::new(bounds.width, self.columns);
        let (ox, oy) = geometry.origin();
        let (x0, y0) = (bounds.x + ox, bounds.y + oy);
        let (step, side) = (geometry.step, geometry.cell());
        let muted = theme::text_tertiary();

        // Подписи месяцев над своими столбцами и строк слева — тем же шагом.
        for label in &self.labels {
            renderer.fill_text(
                caption(label.text),
                Point::new(x0 + label.col as f32 * step, bounds.y),
                muted,
                bounds,
            );
        }
        let line = Style::Caption.metrics().1;
        for (row, name) in ROW_LABELS {
            renderer.fill_text(
                caption(name),
                Point::new(
                    bounds.x + geometry.left,
                    y0 + row as f32 * step + (side - line) / 2.0,
                ),
                muted,
                bounds,
            );
        }

        for cell in &self.cells {
            let hot = !cell.future && self.hovered == Some(cell.day);
            renderer.fill_quad(
                Quad {
                    bounds: Rectangle {
                        x: x0 + cell.col as f32 * step,
                        y: y0 + cell.row as f32 * step,
                        width: side,
                        height: side,
                    },
                    border: Border {
                        color: theme::text_primary(),
                        width: if hot { 1.5 } else { 0.0 },
                        radius: (side * RADIUS_SHARE).into(),
                    },
                    ..Quad::default()
                },
                cell_color(cell),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn step_follows_width_and_is_clamped() {
        // 54 столбца при минимальном окне (~615 px карточки): шаг ~10,9, не нижний предел.
        let narrow = Geometry::new(615.0, 54);
        assert!((narrow.step - (615.0 - LABEL_WIDTH) / 54.0).abs() < 1e-4);
        assert!(narrow.step > MIN_STEP);
        assert_eq!(narrow.left, 0.0);
        // Очень узко — нижняя граница.
        assert_eq!(Geometry::new(100.0, 53).step, MIN_STEP);
        // Очень широко — верхняя граница, сетка по центру.
        let wide = Geometry::new(2000.0, 53);
        assert_eq!(wide.step, MAX_STEP);
        let used = LABEL_WIDTH + 53.0 * MAX_STEP;
        assert!((wide.left - (2000.0 - used) / 2.0).abs() < 1e-3);
        // Клетка 0,8 шага.
        assert!((wide.cell() - 25.6).abs() < 1e-4);
    }

    #[test]
    fn height_grows_with_step() {
        let small = Geometry::new(615.0, 53).height();
        let big = Geometry::new(1200.0, 53).height();
        assert!(big > small);
        let g = Geometry::new(2000.0, 53);
        // Подписи месяцев + 7 строк без последнего зазора.
        assert!((g.height() - (20.0 + 7.0 * 32.0 - 6.4)).abs() < 1e-3);
    }

    #[test]
    fn hit_test_uses_the_new_step() {
        let g = Geometry::new(2000.0, 53);
        let (ox, oy) = g.origin();
        let at = |col: f32, row: f32| g.slot_at(ox + col * 32.0 + 1.0, oy + row * 32.0 + 1.0);
        assert_eq!(at(0.0, 0.0), Some((0, 0)));
        assert_eq!(at(5.0, 3.0), Some((5, 3)));
        // Зазор принадлежит своей клетке.
        assert_eq!(g.slot_at(ox + 30.0, oy + 30.0), Some((0, 0)));
        // Подписи и поля — не клетки.
        assert_eq!(g.slot_at(ox - 1.0, oy), None);
        assert_eq!(g.slot_at(ox, oy - 1.0), None);
        assert_eq!(g.slot_at(ox + 53.0 * 32.0, oy), None);
        assert_eq!(g.slot_at(ox, oy + 7.0 * 32.0), None);
        assert_eq!(g.slot_at(f32::NAN, oy), None);
    }

    #[test]
    fn future_days_give_no_hover() {
        let cell = |day: Ymd, col: usize, future: bool| HeatCell {
            day,
            col,
            row: 0,
            secs: 0,
            level: 0,
            future,
        };
        let map = Map {
            cells: vec![
                cell((2026, 11, 12), 0, false),
                cell((2026, 11, 19), 1, true),
            ],
            labels: Vec::new(),
            columns: 2,
            hovered: None,
            on_hover: Box::new(|_| App::Minimize),
        };
        let g = Geometry::new(600.0, 2);
        let (ox, oy) = g.origin();
        assert_eq!(map.day_at(g, ox + 1.0, oy + 1.0), Some((2026, 11, 12)));
        assert_eq!(map.day_at(g, ox + g.step + 1.0, oy + 1.0), None);
    }
}
