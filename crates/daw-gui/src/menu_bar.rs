//! The menu bar and the dropdown layer that opens under it.

use daw_model::TrackKind;
use iced::widget::{Space, button, column, container, mouse_area, opaque, row, stack};
use iced::{Alignment, Color, Element, Length, Padding, Point};

use crate::app::{App, MenuMessage, Message};
use crate::layout;
use crate::menus::{self, Command, Entry, Item, Menu};
use crate::theme::{self, Icon};
use crate::track_style::kind_color;

const TITLE_HEIGHT: f32 = 20.0;

/// The title boxes of the wireframe, which touch each other. Dropdowns are placed under them
/// from these widths, so they are fixed instead of measured.
fn title_width(title: &str) -> f32 {
    match title {
        "Track" => 51.0,
        "Device" => 58.0,
        "Transport" => 77.0,
        _ => 45.0,
    }
}

pub fn view(app: &App) -> Element<'_, Message> {
    let open = app.view.menu.as_ref().map(|menu| menu.open);
    let titles = menus::build(app)
        .into_iter()
        .enumerate()
        .map(|(index, menu)| {
            let enabled = menu
                .entries
                .iter()
                .any(|entry| !matches!(entry, Entry::Separator));
            let title = button(theme::body(menu.title).center())
                .width(title_width(menu.title))
                .height(TITLE_HEIGHT)
                .padding(0)
                .style(theme::menu_title(open == Some(index)))
                .on_press_maybe(enabled.then_some(Message::Menu(MenuMessage::Open(index))));
            mouse_area(title)
                .on_enter(Message::Menu(MenuMessage::Hover(index)))
                .into()
        });
    container(row(titles).align_y(Alignment::Center))
        .padding([0.0, layout::MENU_BAR_INSET])
        .width(Length::Fill)
        .height(layout::MENU_BAR_HEIGHT)
        .align_y(Alignment::Center)
        .style(theme::zone(theme::CANVAS))
        .into()
}

/// The open dropdown over a click-catcher, or `None` when no menu is open. The menu
/// bar's height is left clear, so the bar underneath still gets hover and clicks.
pub fn dropdown_layer(app: &App) -> Option<Element<'_, Message>> {
    let state = app.view.menu.as_ref()?;
    let menus = menus::build(app);
    let menu = menus.get(state.open)?;
    let left: f32 = menus[..state.open]
        .iter()
        .map(|m| title_width(m.title))
        .sum::<f32>()
        + layout::MENU_BAR_INSET;

    let mut panels = row![panel(menu)].align_y(Alignment::Start);
    if let Some((entry_index, items)) = state.submenu.and_then(|i| submenu_items(menu, i)) {
        let top = entries_height(&menu.entries[..entry_index]);
        panels = panels.push(column![
            Space::new().height(top),
            submenu_panel(items.clone())
        ]);
    }
    let placed = container(panels).padding(Padding {
        left,
        ..Padding::ZERO
    });

    let catcher = mouse_area(Space::new().width(Length::Fill).height(Length::Fill))
        .on_press(Message::CloseMenu);
    let layer = stack![catcher, placed];
    Some(column![Space::new().height(layout::MENU_BAR_HEIGHT), layer].into())
}

impl App {
    /// Where `pointer`, measured from the top left of the header column, is in the window.
    pub(crate) fn header_point_in_window(&self, pointer: Point) -> Point {
        let header_top =
            layout::MENU_BAR_HEIGHT + layout::CONTROL_BAR_HEIGHT + layout::TOOLBAR_HEIGHT;
        Point::new(self.browser_width() + pointer.x, header_top + pointer.y)
    }
}

/// The add-track menu opened by a right-click in the header column, over a click-catcher.
pub fn quick_menu_layer(app: &App) -> Option<Element<'_, Message>> {
    let pointer = app.view.quick_menu?;
    let rows = column![
        quick_row(
            Some(kind_color(TrackKind::Audio)),
            "Add audio track",
            Some(Command::AddAudioTrack),
            Message::AddTrack(TrackKind::Audio),
        ),
        quick_row(
            Some(kind_color(TrackKind::Instrument)),
            "Add instrument track",
            Some(Command::AddInstrumentTrack),
            Message::AddTrack(TrackKind::Instrument),
        ),
        separator(),
        quick_row(None, "Import audio…", None, Message::ImportAudio),
    ];
    let panel = opaque(
        container(rows)
            .padding([layout::MENU_PADDING, 0.0])
            .width(layout::QUICK_MENU_WIDTH)
            .style(theme::card(theme::RAISED, 8.0)),
    );
    let at = app.header_point_in_window(pointer);
    let placed = container(panel).padding(Padding {
        left: at.x,
        top: at.y,
        ..Padding::ZERO
    });
    let catcher = mouse_area(Space::new().width(Length::Fill).height(Length::Fill))
        .on_press(Message::CloseMenu);
    Some(stack![catcher, placed].into())
}

/// A quick menu row: the kind's color swatch, the label and the key that does the same.
fn quick_row<'a>(
    swatch: Option<Color>,
    label: &'static str,
    command: Option<Command>,
    message: Message,
) -> Element<'a, Message> {
    let swatch = container(Space::new())
        .width(10)
        .height(12)
        .style(theme::rounded(swatch.unwrap_or(Color::TRANSPARENT), 2.0));
    let key = command.map(|command| Element::from(theme::label(command.chord().label())));
    let content = row![swatch, theme::body(label).width(Length::Fill)]
        .extend(key)
        .spacing(10)
        .align_y(Alignment::Center);
    row_button(content, Some(message))
}

fn submenu_items(menu: &Menu, entry_index: usize) -> Option<(usize, Vec<Item>)> {
    match menu.entries.get(entry_index)? {
        Entry::Submenu { items, .. } => Some((entry_index, items.clone())),
        _ => None,
    }
}

pub(crate) fn entries_height(entries: &[Entry]) -> f32 {
    entries
        .iter()
        .map(|entry| match entry {
            Entry::Separator => layout::SEPARATOR_HEIGHT,
            _ => layout::MENU_ITEM_HEIGHT,
        })
        .sum()
}

fn panel<'a>(menu: &Menu) -> Element<'a, Message> {
    panel_of_items(menu.entries.clone())
}

pub(crate) fn panel_of_items<'a>(entries: Vec<Entry>) -> Element<'a, Message> {
    let rows = entries
        .into_iter()
        .enumerate()
        .map(|(index, entry)| match entry {
            Entry::Item(item) => item_row(item),
            Entry::Submenu { label, items } => submenu_row(index, label, &items),
            Entry::Separator => separator(),
        });
    menu_card(column(rows).into())
}

/// A submenu's panel. Entering its items must not report "no submenu", or it would close
/// under the pointer.
pub(crate) fn submenu_panel<'a>(items: Vec<Item>) -> Element<'a, Message> {
    menu_card(column(items.into_iter().map(item_button)).into())
}

fn menu_card<'a>(rows: Element<'a, Message>) -> Element<'a, Message> {
    opaque(
        container(rows)
            .padding([layout::MENU_PADDING, 0.0])
            .width(layout::MENU_WIDTH)
            .style(theme::card(theme::RAISED, 8.0)),
    )
}

/// A 1 px line inset 10 px, with 4 px of space above and below.
fn separator<'a>() -> Element<'a, Message> {
    container(
        container(Space::new())
            .width(Length::Fill)
            .height(1)
            .style(theme::zone(theme::LINE)),
    )
    .padding([4.0, 10.0])
    .width(Length::Fill)
    .height(layout::SEPARATOR_HEIGHT)
    .into()
}

/// The row button is inset 4 px so its hover shape is a rounded bar inside the panel.
fn row_button<'a>(
    content: impl Into<Element<'a, Message>>,
    on_press: Option<Message>,
) -> Element<'a, Message> {
    let button = button(container(content).center_y(Length::Fill))
        .width(Length::Fill)
        .height(layout::MENU_ITEM_HEIGHT)
        .padding([0, 10])
        .style(theme::menu_item)
        .on_press_maybe(on_press);
    container(button).padding([0, 4]).into()
}

fn item_row<'a>(item: Item) -> Element<'a, Message> {
    mouse_area(item_button(item))
        .on_enter(Message::Menu(MenuMessage::Submenu(None)))
        .into()
}

fn item_button<'a>(item: Item) -> Element<'a, Message> {
    let trailing: Option<Element<'_, Message>> = if item.checked {
        Some(theme::icon(Icon::Check).into())
    } else {
        item.shortcut.map(|text| Element::from(theme::label(text)))
    };
    let mut label = theme::body(item.label).width(Length::Fill);
    if item.destructive {
        label = label.color(theme::RECORD);
    }
    let content = row![label].extend(trailing).align_y(Alignment::Center);
    row_button(content, item.message)
}

fn submenu_row<'a>(index: usize, label: &'static str, items: &[Item]) -> Element<'a, Message> {
    let enabled = items.iter().any(|item| item.message.is_some());
    let content = row![
        theme::body(label).width(Length::Fill),
        theme::icon(Icon::ChevronRight),
    ]
    .align_y(Alignment::Center);
    let open = Message::Menu(MenuMessage::Submenu(Some(index)));
    let hover = if enabled {
        open.clone()
    } else {
        Message::Menu(MenuMessage::Submenu(None))
    };
    mouse_area(row_button(content, enabled.then_some(open)))
        .on_enter(hover)
        .into()
}
