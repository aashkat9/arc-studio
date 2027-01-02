//! Colour tokens, type styles and icons.

use iced::theme::Palette;
use iced::widget::{
    Space, Text, button, center, container, row, slider, text, text_input, tooltip,
};
use iced::{Background, Border, Color, Element, Font, Length, Padding, Theme, border, font};

use crate::layout;

pub const SANS_REGULAR: &[u8] = include_bytes!("../assets/InstrumentSans-Regular.ttf");
pub const SANS_MEDIUM: &[u8] = include_bytes!("../assets/InstrumentSans-Medium.ttf");
pub const SANS_SEMIBOLD: &[u8] = include_bytes!("../assets/InstrumentSans-SemiBold.ttf");
pub const LUCIDE: &[u8] = include_bytes!("../assets/lucide.ttf");

/// The app's logo, for its window and the About dialog.
pub const ICON_RGBA: &[u8] = include_bytes!("../assets/icon-64.rgba");
pub const ICON_SIZE: u32 = 64;
const _: () = assert!(ICON_RGBA.len() == (ICON_SIZE * ICON_SIZE * 4) as usize);

const SANS: font::Family = font::Family::Name("Instrument Sans");

pub const BODY_FONT: Font = Font {
    family: SANS,
    weight: font::Weight::Medium,
    ..Font::DEFAULT
};
pub const SEMIBOLD_FONT: Font = Font {
    family: SANS,
    weight: font::Weight::Semibold,
    ..Font::DEFAULT
};
pub(crate) const ICON_FONT: Font = Font::with_name("lucide");

pub const CANVAS: Color = Color::from_rgb8(0x18, 0x19, 0x1B);
pub const WINDOW: Color = Color::from_rgb8(0x1F, 0x20, 0x22);
pub const PANEL: Color = Color::from_rgb8(0x29, 0x2A, 0x2D);
pub const RAISED: Color = Color::from_rgb8(0x37, 0x39, 0x3D);
/// A group's header, and the strip beside the headers of its tracks.
pub const GROUP: Color = Color::from_rgb8(0x30, 0x31, 0x35);
/// A group's row on the timeline.
pub const GROUP_LANE: Color = Color::from_rgb8(0x1C, 0x1D, 0x1F);
/// A count beside a name.
pub const TEXT_FAINT: Color = Color::from_rgb8(0x6B, 0x6E, 0x74);
pub const LINE: Color = Color::from_rgb8(0x3B, 0x3D, 0x41);
/// The controls on a selected strip.
pub const SELECTED_REST: Color = Color::from_rgb8(0x48, 0x4B, 0x50);
/// The output of a grouped track that goes past its group.
pub const AMBER: Color = Color::from_rgb8(0xE5, 0xA9, 0x4B);
pub const SUBTLE_LINE: Color = Color::from_rgb8(0x26, 0x27, 0x2A);
pub const TEXT: Color = Color::from_rgb8(0xF1, 0xF1, 0xF2);
pub const TEXT_MUTED: Color = Color::from_rgb8(0xA6, 0xA8, 0xAD);
pub const MUTE: Color = Color::from_rgb8(0x63, 0xA4, 0xF4);
pub const CYCLE: Color = Color::from_rgb8(0xE9, 0xC5, 0x48);
pub const PLAY: Color = Color::from_rgb8(0x5C, 0xC9, 0x87);
pub const RECORD: Color = Color::from_rgb8(0xF2, 0x55, 0x55);

/// The one color left over from the tracks and states, so it only ever means "effect".
pub const EFFECT: Color = Color::from_rgb8(0xEC, 0x86, 0xBE);
pub const EFFECT_HEADER: Color = Color::from_rgb8(0x4A, 0x36, 0x43);
pub const EFFECT_LINE: Color = Color::from_rgb8(0x8A, 0x56, 0x73);
pub const EFFECT_BUTTON: Color = Color::from_rgb8(0x33, 0x29, 0x2F);
/// The add card's buttons, whose edges stand at least 3:1 against the card.
const ADD_EFFECT_FILL: Color = Color::from_rgb8(0x45, 0x30, 0x3D);
const ADD_EFFECT_EDGE: Color = Color::from_rgb8(0xB0, 0x6D, 0x92);
const ADD_EFFECT_HOVER: Color = Color::from_rgb8(0x57, 0x3A, 0x4B);
const ADD_NEUTRAL_EDGE: Color = Color::from_rgb8(0x7C, 0x7F, 0x86);
const ADD_NEUTRAL_HOVER: Color = Color::from_rgb8(0x45, 0x47, 0x4C);
const ADD_DISABLED_EDGE: Color = Color::from_rgb8(0x55, 0x58, 0x5E);
/// Text and icons of a disabled button of the add card.
pub const ADD_DISABLED: Color = ADD_NEUTRAL_EDGE;
/// Muted text that still reads on a raised button, and a heading that names buttons.
pub const TEXT_SOFT: Color = Color::from_rgb8(0xC4, 0xC6, 0xCA);
pub const SPACING: f32 = 4.0;
pub const TEXT_ON_COLOR: Color = Color::from_rgb8(0x14, 0x15, 0x16);
/// A row of a collapsed rack.
pub const LISTED_ROW: Color = Color::from_rgb8(0x22, 0x23, 0x25);
/// Behind "Collapse" and "Expand" under the pointer. Darker than `PLAY`, so white reads on it.
pub const FOLD_HOVER: Color = Color::from_rgb8(0x2E, 0x7D, 0x4F);
/// The darkest grey, which the wireframes use for the 1 px lines between zones.
pub const ZONE_LINE: Color = CANVAS;

#[must_use]
pub fn theme() -> Theme {
    Theme::custom(
        daw_model::brand::APP_NAME,
        Palette {
            background: CANVAS,
            text: TEXT,
            primary: PLAY,
            success: PLAY,
            warning: CYCLE,
            danger: RECORD,
        },
    )
}

/// Text sizes. A dialog's title is the only text with its own.
pub const DISPLAY_SIZE: f32 = 14.0;
pub const HEADING_SIZE: f32 = 12.5;
pub const BODY_SIZE: f32 = 12.0;
pub const LABEL_SIZE: f32 = 11.5;
pub const SMALL_SIZE: f32 = 10.5;
/// An icon, and one inside a button with a label or a raised background.
pub const GLYPH_SIZE: f32 = 15.0;
pub const SMALL_GLYPH_SIZE: f32 = 13.0;

pub fn title<'a>(content: impl text::IntoFragment<'a>) -> Text<'a> {
    text(content).size(22).font(SEMIBOLD_FONT)
}

pub fn heading<'a>(content: impl text::IntoFragment<'a>) -> Text<'a> {
    text(content).size(HEADING_SIZE).font(SEMIBOLD_FONT)
}

pub fn display<'a>(content: impl text::IntoFragment<'a>) -> Text<'a> {
    text(content).size(DISPLAY_SIZE).font(SEMIBOLD_FONT)
}

/// Right padding of a scrolling list, so its scrollbar does not cover the rows.
pub const SCROLLBAR_ROOM: f32 = 10.0;

pub fn body<'a>(content: impl text::IntoFragment<'a>) -> Text<'a> {
    text(content).size(BODY_SIZE)
}

pub fn label<'a>(content: impl text::IntoFragment<'a>) -> Text<'a> {
    text(content).size(LABEL_SIZE).color(TEXT_MUTED)
}

pub fn small<'a>(content: impl text::IntoFragment<'a>) -> Text<'a> {
    text(content).size(SMALL_SIZE).color(TEXT_MUTED)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    SkipBack,
    Play,
    Pause,
    Repeat,
    Undo,
    Redo,
    TriangleAlert,
    Trash,
    FolderOpen,
    Folder,
    Plus,
    AudioWaveform,
    AudioLines,
    MousePointer,
    Pencil,
    Scissors,
    Import,
    Magnet,
    PanelLeft,
    PanelRight,
    Check,
    ChevronLeft,
    ChevronRight,
    ChevronDown,
    ChevronUp,
    X,
    SlidersVertical,
    Share,
    Mic,
    Piano,
    Boxes,
    ArrowLeftRight,
    FolderPlus,
    FilePlus,
    FolderInput,
    Info,
    Plug,
    ArrowRightFromLine,
    Download,
}

impl Icon {
    pub(crate) fn glyph(self) -> char {
        match self {
            Icon::SkipBack => '\u{e15f}',
            Icon::Play => '\u{e13c}',
            Icon::Pause => '\u{e12e}',
            Icon::Repeat => '\u{e146}',
            Icon::Undo => '\u{e2a1}',
            Icon::Redo => '\u{e2a0}',
            Icon::TriangleAlert => '\u{e193}',
            Icon::Trash => '\u{e18e}',
            Icon::FolderOpen => '\u{e247}',
            Icon::Folder => '\u{e0d7}',
            Icon::Plus => '\u{e13d}',
            Icon::AudioWaveform => '\u{e55b}',
            Icon::AudioLines => '\u{e55a}',
            Icon::MousePointer => '\u{e1c3}',
            Icon::Pencil => '\u{e1f9}',
            Icon::Scissors => '\u{e14e}',
            Icon::Import => '\u{e22f}',
            Icon::Magnet => '\u{e2b5}',
            Icon::PanelLeft => '\u{e12a}',
            Icon::PanelRight => '\u{e431}',
            Icon::Check => '\u{e06c}',
            Icon::Info => '\u{e0f9}',
            Icon::Plug => '\u{e37f}',
            Icon::ArrowRightFromLine => '\u{e458}',
            Icon::Download => '\u{e0b2}',
            Icon::ChevronLeft => '\u{e06e}',
            Icon::ChevronRight => '\u{e06f}',
            Icon::ChevronDown => '\u{e06d}',
            Icon::ChevronUp => '\u{e070}',
            Icon::X => '\u{e1b2}',
            Icon::SlidersVertical => '\u{e162}',
            Icon::Share => '\u{e155}',
            Icon::Mic => '\u{e118}',
            Icon::Piano => '\u{e561}',
            Icon::Boxes => '\u{e2d0}',
            Icon::FolderPlus => '\u{e0d9}',
            Icon::FilePlus => '\u{e0c9}',
            Icon::FolderInput => '\u{e334}',
            Icon::ArrowLeftRight => '\u{e24a}',
        }
    }
}

#[must_use]
pub fn icon<'a>(icon: Icon) -> Text<'a> {
    text(icon.glyph().to_string())
        .font(ICON_FONT)
        .size(GLYPH_SIZE)
}

pub fn zone(color: Color) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(color)),
        text_color: Some(TEXT),
        ..container::Style::default()
    }
}

/// `content` with `words` in a small card while the pointer is on it.
pub fn hint<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    words: impl text::IntoFragment<'a>,
    position: tooltip::Position,
) -> Element<'a, Message> {
    let words = container(small(words)).padding(6).style(card(RAISED, 6.0));
    tooltip(content, words, position).into()
}

/// The height of a [`segmented`] switch, and the room around its parts.
pub const SEGMENTED_HEIGHT: f32 = 24.0;
const SEGMENTED_INSET: f32 = 2.0;

/// One part of a [`segmented`] switch.
pub struct Segment<Message> {
    pub label: &'static str,
    pub on: bool,
    /// `None` while the whole switch cannot be used.
    pub on_press: Option<Message>,
    pub hint: Option<&'static str>,
}

/// A switch of two or more parts on a dark well, the chosen one raised.
pub fn segmented<'a, Message: Clone + 'a>(
    width: f32,
    segments: impl IntoIterator<Item = Segment<Message>>,
) -> Element<'a, Message> {
    let mut enabled = false;
    let mut parts = row![];
    for segment in segments {
        enabled |= segment.on_press.is_some();
        let on = segment.on;
        let label = text(segment.label).size(SMALL_SIZE);
        let part = button(center(label))
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(0)
            .style(move |_, status| {
                let background = match (on, status) {
                    (true, button::Status::Disabled) => Some(SELECTED_REST.scale_alpha(0.4)),
                    (true, _) => Some(SELECTED_REST),
                    (false, button::Status::Hovered | button::Status::Pressed) => Some(RAISED),
                    (false, _) => None,
                };
                let ink = match status {
                    button::Status::Disabled => TEXT_MUTED.scale_alpha(0.4),
                    _ if on => TEXT,
                    _ => TEXT_MUTED,
                };
                button_style(background, ink, 4.0)
            })
            .on_press_maybe(segment.on_press);
        parts = parts.push(match segment.hint {
            Some(words) => hint(part, words, tooltip::Position::Top),
            None => part.into(),
        });
    }
    let well = if enabled {
        CANVAS
    } else {
        CANVAS.scale_alpha(0.4)
    };
    container(parts)
        .width(width)
        .height(SEGMENTED_HEIGHT)
        .padding(SEGMENTED_INSET)
        .style(rounded(well, 6.0))
        .into()
}

/// A rounded panel with a 1 px outline: dropdown menus, dialogs and tooltips.
pub fn card(color: Color, radius: f32) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(color)),
        text_color: Some(TEXT),
        border: Border {
            color: LINE,
            width: 1.0,
            radius: radius.into(),
        },
        ..container::Style::default()
    }
}

/// A box with a fixed corner radius and no outline.
pub fn rounded(
    color: Color,
    radius: impl Into<border::Radius>,
) -> impl Fn(&Theme) -> container::Style {
    let radius = radius.into();
    move |_| container::Style {
        background: Some(Background::Color(color)),
        text_color: Some(TEXT),
        border: Border {
            radius,
            ..Border::default()
        },
        ..container::Style::default()
    }
}

/// [`rounded`], with a line around it while `outline` names its color.
pub fn filled_outline(
    fill: Color,
    outline: Option<Color>,
    radius: f32,
) -> impl Fn(&Theme) -> container::Style {
    move |theme| {
        let mut style = rounded(fill, radius)(theme);
        if let Some(color) = outline {
            style.border.color = color;
            style.border.width = 2.0;
        }
        style
    }
}

/// Only the line of [`filled_outline`], around whatever is inside.
pub fn outlined(outline: Option<Color>, radius: f32) -> impl Fn(&Theme) -> container::Style {
    move |theme| {
        let mut style = filled_outline(Color::TRANSPARENT, outline, radius)(theme);
        style.background = None;
        style.text_color = None;
        style
    }
}

/// A row that looks like a [`flat_button`], for one that has to report its own presses.
pub fn flat_row(active: bool, hovered: bool) -> impl Fn(&Theme) -> container::Style {
    move |theme| {
        let status = if hovered {
            button::Status::Hovered
        } else {
            button::Status::Active
        };
        let style = flat_button(active)(theme, status);
        container::Style {
            background: style.background,
            text_color: Some(style.text_color),
            border: style.border,
            ..container::Style::default()
        }
    }
}

/// A box rounded on its top corners only: the header of a card, whose bottom edge meets the
/// card body.
pub fn rounded_top(color: Color, radius: f32) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(color)),
        text_color: Some(TEXT),
        border: Border {
            radius: border::Radius {
                top_left: radius,
                top_right: radius,
                bottom_right: 0.0,
                bottom_left: 0.0,
            },
            ..Border::default()
        },
        ..container::Style::default()
    }
}

/// A 1 px outline with no fill, laid over a selected card.
pub fn outline(radius: f32) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        border: Border {
            color: LINE,
            width: 1.0,
            radius: radius.into(),
        },
        ..container::Style::default()
    }
}

/// The 1 px line between two zones.
#[must_use]
pub fn rule_horizontal<'a, Message: 'a>() -> Element<'a, Message> {
    container(Space::new())
        .width(Length::Fill)
        .height(1)
        .style(zone(ZONE_LINE))
        .into()
}

#[must_use]
pub fn rule_vertical<'a, Message: 'a>() -> Element<'a, Message> {
    container(Space::new())
        .width(1)
        .height(Length::Fill)
        .style(zone(ZONE_LINE))
        .into()
}

/// The content of a fixed-height button, centred vertically.
pub fn centered<'a, Message: 'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    container(content).center_y(Length::Fill).into()
}

/// A square button with a centred icon.
pub fn icon_button<'a, Message: Clone + 'a>(
    icon_name: Icon,
    style: impl Fn(&Theme, button::Status) -> button::Style + 'a,
    on_press: Option<Message>,
) -> Element<'a, Message> {
    sized_icon_button(layout::ICON_BUTTON_SIZE, icon_name, style, on_press)
}

/// The smaller one in a device's card.
pub fn card_icon_button<'a, Message: Clone + 'a>(
    icon_name: Icon,
    style: impl Fn(&Theme, button::Status) -> button::Style + 'a,
    on_press: Option<Message>,
) -> Element<'a, Message> {
    sized_icon_button(layout::CARD_ICON_BUTTON_SIZE, icon_name, style, on_press)
}

fn sized_icon_button<'a, Message: Clone + 'a>(
    size: f32,
    icon_name: Icon,
    style: impl Fn(&Theme, button::Status) -> button::Style + 'a,
    on_press: Option<Message>,
) -> Element<'a, Message> {
    button(center(icon(icon_name)))
        .width(size)
        .height(size)
        .padding(0)
        .style(style)
        .on_press_maybe(on_press)
        .into()
}

/// A button with no outline: every style below but the outlined chain slot.
fn button_style(background: Option<Color>, text_color: Color, radius: f32) -> button::Style {
    button::Style {
        background: background.map(Background::Color),
        text_color,
        border: Border {
            radius: radius.into(),
            ..Border::default()
        },
        ..button::Style::default()
    }
}

/// A flat button; `active` paints it raised, for toggles and the selected row.
pub fn flat_button(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let background = match (active, status) {
            (true, _) => Some(RAISED),
            (false, button::Status::Hovered | button::Status::Pressed) => Some(RAISED),
            (false, _) => None,
        };
        let text_color = match status {
            button::Status::Disabled => TEXT_MUTED,
            _ => TEXT,
        };
        button_style(background, text_color, 6.0)
    }
}

/// A tab of the dock bar: raised while it is the open one, muted otherwise.
pub fn dock_tab(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let (background, text_color) = match (active, status) {
            (true, _) => (Some(RAISED), TEXT),
            (false, button::Status::Hovered | button::Status::Pressed) => (None, TEXT),
            (false, _) => (None, TEXT_MUTED),
        };
        button_style(background, text_color, 4.0)
    }
}

/// A row of the inspector's device chain: raised, with a light outline while its device is
/// the selected one.
pub fn chain_slot(selected: bool, rest: Color) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let border_color = match (selected, status) {
            (true, _) => TEXT,
            (false, button::Status::Hovered | button::Status::Pressed) => LINE,
            (false, _) => rest,
        };
        button::Style {
            background: Some(Background::Color(rest)),
            text_color: TEXT,
            border: Border {
                color: border_color,
                width: 1.0,
                radius: 4.0.into(),
            },
            ..button::Style::default()
        }
    }
}

/// A transport button: filled with `fill` while it is on, raised on hover otherwise.
pub fn transport_button(
    active: bool,
    fill: Color,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let background = match (active, status) {
            (true, _) => Some(fill),
            (false, button::Status::Hovered | button::Status::Pressed) => Some(RAISED),
            (false, _) => None,
        };
        let text_color = match status {
            button::Status::Disabled => Color { a: 0.4, ..TEXT },
            _ => TEXT,
        };
        button_style(background, text_color, 6.0)
    }
}

/// The play button: always filled light green, stronger while playing or under the pointer.
pub fn play_button(playing: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let lit = playing || matches!(status, button::Status::Hovered | button::Status::Pressed);
        let alpha = if lit { 0.4 } else { 0.22 };
        button_style(Some(Color { a: alpha, ..PLAY }), TEXT, 6.0)
    }
}

/// The filled call-to-action button of a dialog: light fill, dark text.
#[must_use]
pub fn primary_button(_: &Theme, status: button::Status) -> button::Style {
    let (fill, text_color) = match status {
        button::Status::Hovered | button::Status::Pressed => {
            (Color { a: 0.85, ..TEXT }, TEXT_ON_COLOR)
        }
        button::Status::Disabled => (
            Color { a: 0.3, ..TEXT },
            Color {
                a: 0.5,
                ..TEXT_ON_COLOR
            },
        ),
        button::Status::Active => (TEXT, TEXT_ON_COLOR),
    };
    button_style(Some(fill), text_color, 6.0)
}

/// A call to action filled with a track color.
pub fn accent_button(color: Color) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let alpha = match status {
            button::Status::Active => 1.0,
            button::Status::Hovered | button::Status::Pressed => 0.85,
            button::Status::Disabled => 0.3,
        };
        button_style(Some(Color { a: alpha, ..color }), TEXT_ON_COLOR, 6.0)
    }
}

/// A small on/off button such as mute or solo; `color` fills it while it is on and `rest`
/// is its colour while it is off.
pub fn toggle_button(
    active: bool,
    color: Color,
    rest: Color,
) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let (background, text_color) = match (active, status) {
            (true, _) => (color, TEXT_ON_COLOR),
            (false, button::Status::Hovered | button::Status::Pressed) => (LINE, TEXT),
            (false, _) => (rest, TEXT_MUTED),
        };
        button_style(Some(background), text_color, 4.0)
    }
}

/// A button with its own resting color, lightened under the pointer.
pub fn filled_button(color: Color) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let background = match status {
            button::Status::Hovered | button::Status::Pressed => LINE,
            _ => color,
        };
        button_style(Some(background), TEXT, 4.0)
    }
}

/// A button drawn as an outlined box, such as the one that adds a container.
pub fn outlined_button(fill: Color) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let background = match status {
            button::Status::Hovered | button::Status::Pressed => RAISED,
            _ => fill,
        };
        let mut style = button_style(Some(background), TEXT, 6.0);
        style.border.color = LINE;
        style.border.width = 1.0;
        style
    }
}

/// A button of the add card: pink if it adds an effect, grey if it adds structure.
pub fn add_button(effect: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let (fill, edge, hover_fill, hover_edge) = if effect {
            (ADD_EFFECT_FILL, ADD_EFFECT_EDGE, ADD_EFFECT_HOVER, EFFECT)
        } else {
            (RAISED, ADD_NEUTRAL_EDGE, ADD_NEUTRAL_HOVER, TEXT_MUTED)
        };
        let (background, border_color, text_color) = match status {
            button::Status::Active => (Some(fill), edge, TEXT),
            button::Status::Hovered | button::Status::Pressed => {
                (Some(hover_fill), hover_edge, TEXT)
            }
            button::Status::Disabled => (None, ADD_DISABLED_EDGE, ADD_DISABLED),
        };
        let mut style = button_style(background, text_color, 6.0);
        style.border.color = border_color;
        style.border.width = 1.0;
        style
    }
}

/// A filter pill: light while it is the chosen one.
pub fn chip(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let (background, text_color) = match (active, status) {
            (true, _) => (TEXT, TEXT_ON_COLOR),
            (false, button::Status::Hovered | button::Status::Pressed) => (LINE, TEXT),
            (false, _) => (RAISED, TEXT),
        };
        button_style(Some(background), text_color, 12.0)
    }
}

/// A title in the menu bar: muted until its menu is open.
pub fn menu_title(open: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let active = open || matches!(status, button::Status::Hovered | button::Status::Pressed);
        let background = open.then_some(RAISED);
        let text_color = match (active, status) {
            (_, button::Status::Disabled) => Color {
                a: 0.4,
                ..TEXT_MUTED
            },
            (true, _) => TEXT,
            (false, _) => TEXT_MUTED,
        };
        button_style(background, text_color, 5.0)
    }
}

/// A row in a dropdown menu.
#[must_use]
pub fn menu_item(_: &Theme, status: button::Status) -> button::Style {
    let background = match status {
        button::Status::Hovered | button::Status::Pressed => Some(WINDOW),
        _ => None,
    };
    let text_color = match status {
        button::Status::Disabled => Color { a: 0.4, ..TEXT },
        _ => TEXT,
    };
    button_style(background, text_color, 5.0)
}

/// Room at each end of a dropdown's value inside a [`picker_box`].
pub const BOXED_PICKER_INSET: f32 = 8.0;
/// A dropdown's padding inside a [`picker_box`].
pub const BOXED_PICKER_PADDING: Padding = Padding {
    left: BOXED_PICKER_INSET,
    right: 0.0,
    ..PICKER_PADDING
};

/// The raised box around a dropdown that reads as a field.
pub fn picker_box<'a, Message: 'a>(
    picker: impl Into<Element<'a, Message>>,
    width: impl Into<Length>,
) -> Element<'a, Message> {
    container(picker)
        .padding(Padding {
            right: BOXED_PICKER_INSET,
            ..Padding::ZERO
        })
        .width(width)
        .height(layout::CARD_BUTTON_HEIGHT)
        .align_y(iced::Alignment::Center)
        .clip(true)
        .style(rounded(RAISED, 6.0))
        .into()
}

/// [`thin_slider`] a little finer, for the inspector's narrow column.
pub fn inspector_slider(theme: &Theme, status: slider::Status) -> slider::Style {
    let mut style = thin_slider(RAISED)(theme, status);
    style.rail.width = 3.0;
    style.handle.shape = slider::HandleShape::Circle { radius: 5.0 };
    style
}

/// A 4 px rail with a muted filled part, `rest` after the handle, and a 12 px white handle.
pub fn thin_slider(rest: Color) -> impl Fn(&Theme, slider::Status) -> slider::Style {
    move |_, _| slider::Style {
        rail: slider::Rail {
            backgrounds: (Background::Color(TEXT_MUTED), Background::Color(rest)),
            width: 4.0,
            border: Border {
                radius: 2.0.into(),
                ..Border::default()
            },
        },
        handle: slider::Handle {
            shape: slider::HandleShape::Circle { radius: 6.0 },
            background: Background::Color(TEXT),
            border_width: 0.0,
            border_color: Color::TRANSPARENT,
        },
    }
}

/// [`thin_slider`] with its rail and handle scaled, for a row lower than a track's.
pub fn scaled_slider(rest: Color, scale: f32) -> impl Fn(&Theme, slider::Status) -> slider::Style {
    move |theme, status| {
        let mut style = thin_slider(rest)(theme, status);
        style.rail.width *= scale;
        if let slider::HandleShape::Circle { radius } = &mut style.handle.shape {
            *radius *= scale;
        }
        style
    }
}

/// A slider over a rail drawn under it: a faint fill, so the level shows through, and the
/// handle.
pub fn clear_slider(theme: &Theme, status: slider::Status) -> slider::Style {
    let mut style = thin_slider(Color::TRANSPARENT)(theme, status);
    style.rail.backgrounds.0 = Background::Color(TEXT_MUTED.scale_alpha(0.5));
    style
}

/// Padding of a closed dropdown: room above and below the value, and on the left of it. The
/// icon sits flush right.
pub const PICKER_PADDING: Padding = Padding {
    top: 4.0,
    right: 0.0,
    bottom: 4.0,
    left: 10.0,
};

/// A value shown in the display box, which is not outlined until it is being edited.
#[must_use]
pub fn display_input(_: &Theme, status: text_input::Status) -> text_input::Style {
    let border = match status {
        text_input::Status::Focused { .. } => Border {
            color: LINE,
            width: 1.0,
            radius: 4.0.into(),
        },
        _ => Border {
            radius: 4.0.into(),
            ..Border::default()
        },
    };
    text_input::Style {
        background: Background::Color(Color::TRANSPARENT),
        border,
        icon: TEXT_MUTED,
        placeholder: TEXT_MUTED,
        value: TEXT,
        selection: Color { a: 0.35, ..PLAY },
    }
}
