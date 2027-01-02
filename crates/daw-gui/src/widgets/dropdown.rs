//! A dropdown that shows only its value and an icon. Its menu is a raised panel with the rows
//! inset 4 px from every edge, so a highlighted row never touches the panel's border.

use iced::advanced::Renderer as _;
use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad};
use iced::advanced::text::paragraph::Plain;
use iced::advanced::text::{self, LineHeight, Renderer as _, Shaping, Text, Wrapping};
use iced::advanced::widget::tree::{self, Tree};
use iced::advanced::{Clipboard, Shell, Widget, overlay};
use iced::alignment::Vertical;
use iced::keyboard::{self, Key, key::Named};
use iced::{
    Border, Color, Element, Event, Font, Length, Padding, Pixels, Point, Rectangle, Renderer,
    Shadow, Size, Theme, Vector, mouse, touch,
};

use crate::theme::{self, Icon};

/// Space between the panel edge and the rows, on all four sides.
const INSET: f32 = 4.0;
const PANEL_RADIUS: f32 = 6.0;
const ROW_RADIUS: f32 = 4.0;
const ROW_PADDING_X: f32 = 10.0;
const ROW_PADDING_Y: f32 = 4.0;
const ICON_SIZE: f32 = theme::GLYPH_SIZE;
/// Space between the widest label and the icon in a dropdown that is as wide as its content.
const LABEL_ICON_GAP: f32 = 8.0;
const SHADOW_ALPHA: f32 = 0.5;
const SHADOW_OFFSET_Y: f32 = 4.0;
const SHADOW_BLUR: f32 = 12.0;
/// How far each level of indent moves a row's label.
const INDENT: f32 = 16.0;

/// How one row of the menu looks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RowLook {
    pub indent: u8,
    /// Muted, and a press on it does nothing.
    pub heading: bool,
}

/// The look of row `index`: a dropdown without looks has only plain rows.
fn look_of(looks: &[RowLook], index: usize) -> RowLook {
    looks.get(index).copied().unwrap_or_default()
}

fn indent_of(looks: &[RowLook], index: usize) -> f32 {
    f32::from(look_of(looks, index).indent) * INDENT
}

/// The width of the widest label with its indent.
fn widest_row(label_widths: impl Iterator<Item = f32>, looks: &[RowLook]) -> f32 {
    label_widths
        .enumerate()
        .map(|(index, width)| width + indent_of(looks, index))
        .fold(0.0, f32::max)
}

/// The row a press or the pointer is on, unless it is a heading.
fn pickable(looks: &[RowLook], row: Option<usize>) -> Option<usize> {
    row.filter(|&index| !look_of(looks, index).heading)
}

/// A dropdown over `options`, showing `selected`. `on_select` makes the message for a pick.
pub fn dropdown<'a, T, Message>(
    options: impl Into<Vec<T>>,
    selected: Option<T>,
    on_select: impl Fn(T) -> Message + 'a,
) -> Dropdown<'a, T, Message>
where
    T: Clone + PartialEq + ToString,
{
    Dropdown {
        options: options.into(),
        selected,
        on_select: Box::new(on_select),
        placeholder: None,
        icon: Icon::ChevronDown,
        padding: theme::PICKER_PADDING,
        text_size: Pixels(theme::LABEL_SIZE),
        font: theme::BODY_FONT,
        width: Length::Shrink,
        enabled: true,
        looks: Vec::new(),
        selected_text: None,
    }
}

/// Text on one line, vertically centred, as every label of the dropdown is drawn.
fn single_line<Content>(
    content: Content,
    bounds: Size,
    size: Pixels,
    font: Font,
) -> Text<Content, Font> {
    Text {
        content,
        bounds,
        size,
        line_height: LineHeight::default(),
        font,
        align_x: text::Alignment::Default,
        align_y: Vertical::Center,
        shaping: Shaping::Basic,
        wrapping: Wrapping::None,
    }
}

pub struct Dropdown<'a, T, Message> {
    options: Vec<T>,
    selected: Option<T>,
    on_select: Box<dyn Fn(T) -> Message + 'a>,
    placeholder: Option<String>,
    icon: Icon,
    /// Around the closed dropdown's value.
    padding: Padding,
    text_size: Pixels,
    font: Font,
    width: Length,
    enabled: bool,
    /// One per option, or empty when every row is plain.
    looks: Vec<RowLook>,
    selected_text: Option<String>,
}

impl<'a, T, Message> Dropdown<'a, T, Message> {
    /// Indents rows and makes headings of some. The chosen row then gets a check mark.
    pub fn rows(mut self, look: impl Fn(&T) -> RowLook + 'a) -> Self {
        self.looks = self.options.iter().map(look).collect();
        self
    }

    /// What the closed button shows, when that is not the text of the chosen row.
    pub fn selected_text(mut self, text: impl Into<String>) -> Self {
        self.selected_text = Some(text.into());
        self
    }

    /// Shown, muted, while nothing is selected.
    pub fn placeholder(mut self, placeholder: impl Into<String>) -> Self {
        self.placeholder = Some(placeholder.into());
        self
    }

    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = icon;
        self
    }

    /// Replaces [`theme::PICKER_PADDING`], for a dropdown inside a box of its own.
    pub fn padding_of(mut self, padding: Padding) -> Self {
        self.padding = padding;
        self
    }

    pub fn text_size(mut self, size: impl Into<Pixels>) -> Self {
        self.text_size = size.into();
        self
    }

    pub fn font(mut self, font: Font) -> Self {
        self.font = font;
        self
    }

    pub fn width(mut self, width: impl Into<Length>) -> Self {
        self.width = width.into();
        self
    }

    /// A disabled dropdown is muted and does not open.
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    fn padding(&self) -> Padding {
        self.padding
    }

    fn line_height(&self) -> f32 {
        LineHeight::default().to_absolute(self.text_size).0
    }
}

type RendererParagraph = <Renderer as text::Renderer>::Paragraph;

struct State {
    is_open: bool,
    hovered: Option<usize>,
    /// How far the rows are scrolled up, in pixels.
    scroll: f32,
    /// Set when the menu opens so its first layout scrolls the selected row into view.
    reveal_selected: bool,
    option_text: Vec<Plain<RendererParagraph>>,
    placeholder_text: Plain<RendererParagraph>,
}

impl State {
    fn new() -> Self {
        Self {
            is_open: false,
            hovered: None,
            scroll: 0.0,
            reveal_selected: false,
            option_text: Vec::new(),
            placeholder_text: Plain::default(),
        }
    }

    fn widest_label(&self, looks: &[RowLook]) -> f32 {
        let widths = self.option_text.iter().map(|label| label.min_width());
        widest_row(widths, looks)
    }

    fn close(&mut self) {
        self.is_open = false;
        self.hovered = None;
    }
}

/// Where the menu's rows are, independent of any widget so it can be tested.
#[derive(Debug, Clone, Copy)]
struct MenuGeometry {
    row_height: f32,
    row_count: usize,
}

impl MenuGeometry {
    fn rows_height(&self) -> f32 {
        self.row_height * self.row_count as f32
    }

    fn panel_height(&self) -> f32 {
        self.rows_height() + 2.0 * INSET
    }

    /// The part of the panel the rows are drawn in and clipped to.
    fn rows_area(panel: Rectangle) -> Rectangle {
        Rectangle {
            x: panel.x + INSET,
            y: panel.y + INSET,
            width: (panel.width - 2.0 * INSET).max(0.0),
            height: (panel.height - 2.0 * INSET).max(0.0),
        }
    }

    fn row_bounds(&self, panel: Rectangle, scroll: f32, index: usize) -> Rectangle {
        let area = Self::rows_area(panel);
        Rectangle {
            x: area.x,
            y: area.y + self.row_height * index as f32 - scroll,
            width: area.width,
            height: self.row_height,
        }
    }

    fn row_at(&self, panel: Rectangle, scroll: f32, point: Point) -> Option<usize> {
        let area = Self::rows_area(panel);
        if !area.contains(point) {
            return None;
        }
        let index = ((point.y - area.y + scroll) / self.row_height) as usize;
        (index < self.row_count).then_some(index)
    }

    fn max_scroll(&self, panel: Rectangle) -> f32 {
        (self.rows_height() - Self::rows_area(panel).height).max(0.0)
    }

    fn clamp_scroll(&self, panel: Rectangle, scroll: f32) -> f32 {
        scroll.clamp(0.0, self.max_scroll(panel))
    }

    /// The scroll that brings row `index` fully into view, changing `scroll` as little as it can.
    fn scroll_to_show(&self, panel: Rectangle, scroll: f32, index: usize) -> f32 {
        let view_height = Self::rows_area(panel).height;
        let top = self.row_height * index as f32;
        let bottom = top + self.row_height;
        let scrolled = if top < scroll {
            top
        } else if bottom > scroll + view_height {
            bottom - view_height
        } else {
            scroll
        };
        self.clamp_scroll(panel, scrolled)
    }
}

/// Where a menu of `size` goes for a button at `button`: below it, above it when it does not fit
/// below, and on the roomier side with a shorter height when it fits on neither.
fn place_menu(button: Rectangle, size: Size, window: Size) -> Rectangle {
    let space_below = (window.height - button.y - button.height).max(0.0);
    let space_above = button.y.max(0.0);
    let (y, height) = if size.height <= space_below {
        (button.y + button.height, size.height)
    } else if size.height <= space_above {
        (button.y - size.height, size.height)
    } else if space_below >= space_above {
        (button.y + button.height, space_below)
    } else {
        (button.y - space_above, space_above)
    };
    let x = button.x.min(window.width - size.width).max(0.0);
    Rectangle::new(Point::new(x, y), Size::new(size.width, height))
}

impl<T, Message> Widget<Message, Theme, Renderer> for Dropdown<'_, T, Message>
where
    T: Clone + PartialEq + ToString,
    Message: Clone,
{
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::new())
    }

    fn size(&self) -> Size<Length> {
        Size::new(self.width, Length::Shrink)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        _renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let state = tree.state.downcast_mut::<State>();
        let line_height = self.line_height();
        let measure = single_line(
            "",
            Size::new(f32::INFINITY, line_height),
            self.text_size,
            self.font,
        );

        state
            .option_text
            .resize_with(self.options.len(), Plain::default);
        for (option, label) in self.options.iter().zip(state.option_text.iter_mut()) {
            let _ = label.update(Text {
                content: &option.to_string(),
                ..measure
            });
        }
        let mut widest = state.widest_label(&self.looks);
        if let Some(placeholder) = &self.placeholder {
            let _ = state.placeholder_text.update(Text {
                content: placeholder,
                ..measure
            });
            widest = widest.max(state.placeholder_text.min_width());
        }

        let content_width = match self.width {
            Length::Shrink => widest + LABEL_ICON_GAP + ICON_SIZE,
            _ => 0.0,
        };
        let padding = self.padding();
        let size = limits
            .width(self.width)
            .shrink(padding)
            .resolve(
                self.width,
                Length::Shrink,
                Size::new(content_width, line_height),
            )
            .expand(padding);
        layout::Node::new(size)
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        let is_press = matches!(
            event,
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
                | Event::Touch(touch::Event::FingerPressed { .. })
        );
        if !is_press || !self.enabled {
            return;
        }
        let state = tree.state.downcast_mut::<State>();
        if state.is_open {
            // The menu did not take this press, so it landed outside the menu or on the button.
            state.close();
            shell.request_redraw();
            shell.capture_event();
            return;
        }
        if !cursor.is_over(layout.bounds()) {
            return;
        }
        state.is_open = true;
        state.reveal_selected = true;
        state.hovered = self.selected_index();
        shell.request_redraw();
        shell.capture_event();
    }

    fn mouse_interaction(
        &self,
        _tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &Renderer,
    ) -> mouse::Interaction {
        if self.enabled && cursor.is_over(layout.bounds()) {
            return mouse::Interaction::Pointer;
        }
        mouse::Interaction::default()
    }

    fn draw(
        &self,
        _tree: &Tree,
        renderer: &mut Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let padding = self.padding();
        let line_height = self.line_height();

        renderer.fill_text(
            Text {
                content: self.icon.glyph().to_string(),
                bounds: Size::new(bounds.width, ICON_SIZE),
                size: Pixels(ICON_SIZE),
                line_height: LineHeight::default(),
                font: theme::ICON_FONT,
                align_x: text::Alignment::Right,
                align_y: Vertical::Center,
                shaping: Shaping::Basic,
                wrapping: Wrapping::None,
            },
            Point::new(bounds.x + bounds.width - padding.right, bounds.center_y()),
            if self.enabled {
                theme::TEXT
            } else {
                theme::TEXT_MUTED
            },
            *viewport,
        );

        let chosen = self.selected.as_ref().map(|selected| {
            let text = self.selected_text.clone();
            text.unwrap_or_else(|| selected.to_string())
        });
        let (label, color) = match (chosen, &self.placeholder) {
            (Some(chosen), _) if self.enabled => (chosen, theme::TEXT),
            (Some(chosen), _) => (chosen, theme::TEXT_MUTED),
            (None, Some(placeholder)) => (placeholder.clone(), theme::TEXT_MUTED),
            (None, None) => return,
        };
        renderer.fill_text(
            single_line(
                label,
                Size::new(bounds.width - padding.x(), line_height),
                self.text_size,
                self.font,
            ),
            Point::new(bounds.x + padding.left, bounds.center_y()),
            color,
            *viewport,
        );
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'_>,
        _renderer: &Renderer,
        _viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        let state = tree.state.downcast_mut::<State>();
        if !self.enabled {
            state.close();
        }
        if !state.is_open {
            return None;
        }
        let button = Rectangle::new(layout.position() + translation, layout.bounds().size());
        let menu = Menu {
            state,
            options: &self.options,
            looks: &self.looks,
            selected: self.selected_index(),
            on_select: &*self.on_select,
            button,
            text_size: self.text_size,
            font: self.font,
        };
        Some(overlay::Element::new(Box::new(menu)))
    }
}

impl<T: PartialEq, Message> Dropdown<'_, T, Message> {
    fn selected_index(&self) -> Option<usize> {
        let selected = self.selected.as_ref()?;
        self.options.iter().position(|option| option == selected)
    }
}

impl<'a, T, Message> From<Dropdown<'a, T, Message>> for Element<'a, Message>
where
    T: Clone + PartialEq + ToString + 'a,
    Message: Clone + 'a,
{
    fn from(dropdown: Dropdown<'a, T, Message>) -> Self {
        Element::new(dropdown)
    }
}

struct Menu<'a, T, Message> {
    state: &'a mut State,
    options: &'a [T],
    looks: &'a [RowLook],
    selected: Option<usize>,
    on_select: &'a dyn Fn(T) -> Message,
    button: Rectangle,
    text_size: Pixels,
    font: Font,
}

impl<T, Message> Menu<'_, T, Message> {
    fn geometry(&self) -> MenuGeometry {
        let line_height = LineHeight::default().to_absolute(self.text_size).0;
        MenuGeometry {
            row_height: line_height + 2.0 * ROW_PADDING_Y,
            row_count: self.options.len(),
        }
    }
}

impl<T, Message> overlay::Overlay<Message, Theme, Renderer> for Menu<'_, T, Message>
where
    T: Clone + ToString,
{
    fn layout(&mut self, _renderer: &Renderer, window: Size) -> layout::Node {
        let geometry = self.geometry();
        let mark_width = if self.looks.is_empty() {
            0.0
        } else {
            LABEL_ICON_GAP + ICON_SIZE
        };
        let label_width = self.state.widest_label(self.looks) + mark_width;
        let wanted_width = label_width + 2.0 * ROW_PADDING_X + 2.0 * INSET;
        let wanted = Size::new(wanted_width.max(self.button.width), geometry.panel_height());
        let panel = place_menu(self.button, wanted, window);

        self.state.scroll = geometry.clamp_scroll(panel, self.state.scroll);
        if self.state.reveal_selected {
            self.state.reveal_selected = false;
            if let Some(selected) = self.selected {
                self.state.scroll = geometry.scroll_to_show(panel, self.state.scroll, selected);
            }
        }
        layout::Node::new(panel.size()).move_to(panel.position())
    }

    fn update(
        &mut self,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
    ) {
        let panel = layout.bounds();
        let geometry = self.geometry();
        let over_panel = cursor.is_over(panel);
        let row_under_cursor = cursor
            .position()
            .and_then(|point| geometry.row_at(panel, self.state.scroll, point));
        let row_under_cursor = pickable(self.looks, row_under_cursor);

        match event {
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: Key::Named(Named::Escape),
                ..
            }) => {
                self.state.close();
                shell.request_redraw();
                shell.capture_event();
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                if self.state.hovered != row_under_cursor {
                    self.state.hovered = row_under_cursor;
                    shell.request_redraw();
                }
            }
            Event::Mouse(mouse::Event::WheelScrolled { delta }) if over_panel => {
                let pixels = match delta {
                    mouse::ScrollDelta::Lines { y, .. } => y * geometry.row_height,
                    mouse::ScrollDelta::Pixels { y, .. } => *y,
                };
                let scrolled = self.state.scroll - pixels;
                self.state.scroll = geometry.clamp_scroll(panel, scrolled);
                shell.request_redraw();
                shell.capture_event();
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
            | Event::Touch(touch::Event::FingerPressed { .. })
                if over_panel =>
            {
                if let Some(option) = row_under_cursor.and_then(|row| self.options.get(row)) {
                    shell.publish((self.on_select)(option.clone()));
                    self.state.close();
                    shell.request_redraw();
                }
                shell.capture_event();
            }
            _ => {}
        }
    }

    fn mouse_interaction(
        &self,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &Renderer,
    ) -> mouse::Interaction {
        let row = cursor.position().and_then(|point| {
            self.geometry()
                .row_at(layout.bounds(), self.state.scroll, point)
        });
        if pickable(self.looks, row).is_some() {
            return mouse::Interaction::Pointer;
        }
        mouse::Interaction::default()
    }

    fn draw(
        &self,
        renderer: &mut Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
    ) {
        let panel = layout.bounds();

        renderer.fill_quad(
            Quad {
                bounds: panel,
                border: Border {
                    radius: PANEL_RADIUS.into(),
                    ..Border::default()
                },
                shadow: Shadow {
                    color: Color::from_rgba(0.0, 0.0, 0.0, SHADOW_ALPHA),
                    offset: Vector::new(0.0, SHADOW_OFFSET_Y),
                    blur_radius: SHADOW_BLUR,
                },
                ..Quad::default()
            },
            theme::RAISED,
        );

        let rows_area = MenuGeometry::rows_area(panel);
        renderer.with_layer(rows_area, |renderer| {
            for index in 0..self.options.len() {
                self.draw_row(renderer, panel, rows_area, index);
            }
        });
    }
}

impl<T: ToString, Message> Menu<'_, T, Message> {
    /// One option, skipped when it is scrolled out of `rows_area`.
    fn draw_row(
        &self,
        renderer: &mut Renderer,
        panel: Rectangle,
        rows_area: Rectangle,
        index: usize,
    ) {
        let row = self.geometry().row_bounds(panel, self.state.scroll, index);
        if row.y + row.height < rows_area.y || row.y > rows_area.y + rows_area.height {
            return;
        }
        if self.state.hovered == Some(index) {
            let highlight = Quad {
                bounds: row,
                border: Border {
                    radius: ROW_RADIUS.into(),
                    ..Border::default()
                },
                ..Quad::default()
            };
            renderer.fill_quad(highlight, theme::WINDOW);
        }
        let indent = indent_of(self.looks, index);
        let label = single_line(
            self.options[index].to_string(),
            Size::new(row.width - 2.0 * ROW_PADDING_X - indent, row.height),
            self.text_size,
            self.font,
        );
        let at = Point::new(row.x + ROW_PADDING_X + indent, row.center_y());
        let color = if look_of(self.looks, index).heading {
            theme::TEXT_MUTED
        } else {
            theme::TEXT
        };
        renderer.fill_text(label, at, color, rows_area);
        if self.selected == Some(index) && !self.looks.is_empty() {
            let mark = Text {
                font: theme::ICON_FONT,
                align_x: text::Alignment::Right,
                ..single_line(
                    Icon::Check.glyph().to_string(),
                    Size::new(ICON_SIZE, row.height),
                    Pixels(ICON_SIZE),
                    self.font,
                )
            };
            let at = Point::new(row.x + row.width - ROW_PADDING_X, row.center_y());
            renderer.fill_text(mark, at, theme::TEXT, rows_area);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: Size = Size::new(800.0, 600.0);

    fn button_at(x: f32, y: f32) -> Rectangle {
        Rectangle::new(Point::new(x, y), Size::new(100.0, 30.0))
    }

    fn geometry(rows: usize) -> MenuGeometry {
        MenuGeometry {
            row_height: 30.0,
            row_count: rows,
        }
    }

    fn panel_of(geometry: MenuGeometry) -> Rectangle {
        Rectangle::new(
            Point::new(50.0, 100.0),
            Size::new(120.0, geometry.panel_height()),
        )
    }

    const HEADING: RowLook = RowLook {
        indent: 0,
        heading: true,
    };
    const INDENTED: RowLook = RowLook {
        indent: 2,
        heading: false,
    };

    #[test]
    fn a_heading_cannot_be_picked() {
        let looks = [RowLook::default(), HEADING, INDENTED];
        assert_eq!(pickable(&looks, Some(0)), Some(0));
        assert_eq!(pickable(&looks, Some(1)), None);
        assert_eq!(pickable(&looks, Some(2)), Some(2));
        assert_eq!(pickable(&[], Some(1)), Some(1), "without looks, every row");
    }

    #[test]
    fn the_menu_is_wide_enough_for_an_indented_row() {
        let looks = [RowLook::default(), INDENTED];
        assert_eq!(widest_row([60.0, 40.0].into_iter(), &looks), 72.0);
        assert_eq!(widest_row([60.0, 40.0].into_iter(), &[]), 60.0);
    }

    #[test]
    fn a_menu_opens_below_its_button() {
        let panel = place_menu(button_at(20.0, 100.0), Size::new(120.0, 98.0), WINDOW);
        assert_eq!(panel.position(), Point::new(20.0, 130.0));
        assert_eq!(panel.height, 98.0);
    }

    #[test]
    fn a_menu_flips_above_when_it_does_not_fit_below() {
        let panel = place_menu(button_at(20.0, 520.0), Size::new(120.0, 98.0), WINDOW);
        assert_eq!(panel.y, 520.0 - 98.0);
        assert_eq!(panel.height, 98.0);
    }

    #[test]
    fn a_menu_that_fits_on_neither_side_takes_the_roomier_one_and_shrinks() {
        let below = place_menu(button_at(20.0, 100.0), Size::new(120.0, 900.0), WINDOW);
        assert_eq!(below.y, 130.0);
        assert_eq!(below.height, 600.0 - 130.0);

        let above = place_menu(button_at(20.0, 400.0), Size::new(120.0, 900.0), WINDOW);
        assert_eq!(above.y, 0.0);
        assert_eq!(above.height, 400.0);
    }

    #[test]
    fn a_menu_near_the_right_edge_is_pulled_back_inside_the_window() {
        let panel = place_menu(button_at(760.0, 100.0), Size::new(120.0, 98.0), WINDOW);
        assert_eq!(panel.x, 680.0);
    }

    #[test]
    fn the_first_row_starts_one_inset_below_the_panel_top() {
        let geometry = geometry(3);
        let panel = panel_of(geometry);
        let first = geometry.row_bounds(panel, 0.0, 0);
        assert_eq!(first.y, panel.y + INSET);
        assert_eq!(first.x, panel.x + INSET);
        assert_eq!(first.width, panel.width - 2.0 * INSET);
    }

    #[test]
    fn the_last_row_ends_one_inset_above_the_panel_bottom() {
        let geometry = geometry(3);
        let panel = panel_of(geometry);
        let last = geometry.row_bounds(panel, 0.0, 2);
        assert_eq!(last.y + last.height, panel.y + panel.height - INSET);
    }

    #[test]
    fn a_point_in_the_inset_hits_no_row() {
        let geometry = geometry(3);
        let panel = panel_of(geometry);
        let in_top_inset = Point::new(panel.x + 20.0, panel.y + 2.0);
        let in_left_inset = Point::new(panel.x + 2.0, panel.y + 40.0);
        let in_bottom_inset = Point::new(panel.x + 20.0, panel.y + panel.height - 2.0);
        assert_eq!(geometry.row_at(panel, 0.0, in_top_inset), None);
        assert_eq!(geometry.row_at(panel, 0.0, in_left_inset), None);
        assert_eq!(geometry.row_at(panel, 0.0, in_bottom_inset), None);
    }

    #[test]
    fn a_point_on_a_row_hits_that_row() {
        let geometry = geometry(3);
        let panel = panel_of(geometry);
        let on_second = Point::new(panel.x + 20.0, panel.y + INSET + 45.0);
        assert_eq!(geometry.row_at(panel, 0.0, on_second), Some(1));
    }

    #[test]
    fn scrolling_moves_which_row_is_under_a_point() {
        let geometry = geometry(10);
        let panel = Rectangle::new(Point::new(0.0, 0.0), Size::new(120.0, 128.0));
        let point = Point::new(20.0, INSET + 10.0);
        assert_eq!(geometry.row_at(panel, 0.0, point), Some(0));
        assert_eq!(geometry.row_at(panel, 60.0, point), Some(2));
    }

    #[test]
    fn scrolling_stops_at_the_last_row() {
        let geometry = geometry(10);
        let panel = Rectangle::new(Point::new(0.0, 0.0), Size::new(120.0, 128.0));
        let view_height = 128.0 - 2.0 * INSET;
        assert_eq!(geometry.clamp_scroll(panel, -5.0), 0.0);
        assert_eq!(geometry.clamp_scroll(panel, 9_999.0), 300.0 - view_height);
    }

    #[test]
    fn a_menu_that_fits_does_not_scroll() {
        let geometry = geometry(3);
        assert_eq!(geometry.clamp_scroll(panel_of(geometry), 50.0), 0.0);
    }

    #[test]
    fn opening_scrolls_a_selected_row_below_the_view_into_it() {
        let geometry = geometry(10);
        let panel = Rectangle::new(Point::new(0.0, 0.0), Size::new(120.0, 128.0));
        let view_height = 128.0 - 2.0 * INSET;
        let scroll = geometry.scroll_to_show(panel, 0.0, 9);
        assert_eq!(scroll, 300.0 - view_height);
        assert_eq!(geometry.scroll_to_show(panel, 0.0, 1), 0.0);
        assert_eq!(geometry.scroll_to_show(panel, 200.0, 2), 60.0);
    }
}
