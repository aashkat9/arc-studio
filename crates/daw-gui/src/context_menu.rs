//! The menu opened at the pointer on an instrument row, a "No instrument" row, the piano
//! roll's notes or a device's card. It sits over a catcher that closes it.

use crate::dock::InsertAt;
use daw_model::{ChainId, DeviceId, GroupId, PartNumber, SubTrackId, TrackId};
use iced::widget::{Space, container, mouse_area, stack};
use iced::{Element, Length, Padding, Point};

use crate::app::{App, Message, window_height};
use crate::layout;
use crate::menu_bar;
use crate::menus::{self, Entry};

/// What the menu is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuSubject {
    /// A row of the instrument list, by the part it plays.
    Instrument(PartNumber),
    /// A "No instrument" row: notes in a part that nothing plays.
    Unplayed(PartNumber),
    /// The selected notes.
    Notes,
    /// A device's card in the dock.
    Device(DeviceId),
    /// A chain's row on a container's card.
    Chain(ChainId),
    /// A + in the row of cards.
    AddTo(InsertAt),
    /// "+ Add chain" on an effect container.
    NewChain(DeviceId),
    /// A track's header.
    Track(TrackId),
    /// A sub-track's header.
    SubTrack(SubTrackId),
    /// A group's header.
    Group(GroupId),
}

/// The open menu.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ContextMenu {
    pub subject: MenuSubject,
    /// Where it was asked for, in the window.
    pub at: Point,
    pub submenu: Option<usize>,
}

impl App {
    pub(crate) fn open_context_menu(&mut self, subject: MenuSubject, at: Point) {
        self.view.context_menu = Some(ContextMenu {
            subject,
            at,
            submenu: None,
        });
    }
}

/// The menu, kept inside the window. Always present over the page, empty while the menu is
/// closed, so opening it never rebuilds the widgets below.
pub(crate) fn layer(app: &App) -> Element<'_, Message> {
    open_menu(app).unwrap_or_else(|| Space::new().into())
}

fn open_menu(app: &App) -> Option<Element<'_, Message>> {
    let menu = app.view.context_menu?;
    let entries = menus::context_entries(app, menu.subject);
    if entries.is_empty() {
        return None;
    }
    let window_width = if app.view.window_size.width > 0.0 {
        app.view.window_size.width
    } else {
        layout::WINDOW_SIZE.width
    };
    let window_height = window_height(app);
    let height = |entries: &[Entry]| menu_bar::entries_height(entries) + 2.0 * layout::MENU_PADDING;
    let inside = |at: f32, size: f32, limit: f32| at.min(limit - size).max(0.0);
    let placed = |panel: Element<'static, Message>, x: f32, y: f32| {
        container(panel).padding(Padding {
            left: x,
            top: y,
            ..Padding::ZERO
        })
    };

    let x = inside(menu.at.x, layout::MENU_WIDTH, window_width);
    let y = inside(menu.at.y, height(&entries), window_height);
    let catcher = mouse_area(Space::new().width(Length::Fill).height(Length::Fill))
        .on_press(Message::CloseMenu)
        .on_right_press(Message::CloseMenu);
    let mut layer = stack![
        catcher,
        placed(menu_bar::panel_of_items(entries.clone()), x, y)
    ];
    if let Some(index) = menu.submenu
        && let Some(Entry::Submenu { items, .. }) = entries.get(index)
    {
        let top = y + menu_bar::entries_height(&entries[..index]);
        let entries: Vec<Entry> = items.iter().cloned().map(Entry::Item).collect();
        // To the right, or to the left where the window ends.
        let right = x + layout::MENU_WIDTH;
        let sub_x = if right + layout::MENU_WIDTH <= window_width {
            right
        } else {
            (x - layout::MENU_WIDTH).max(0.0)
        };
        let sub_y = inside(top, height(&entries), window_height);
        layer = layer.push(placed(menu_bar::submenu_panel(items.clone()), sub_x, sub_y));
    }
    Some(layer.into())
}
