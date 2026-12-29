use iced::widget::{Space, button, center, column, container, row};
use iced::{Alignment, Element, Length};

use crate::app::{App, Message};
use crate::browser::BrowserMessage;
use crate::layout;
use crate::theme::{self, Icon};
use crate::timeline_math::{Snap, SnapSetting};
use crate::widgets::dropdown::dropdown;

/// What a press on the timeline does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tool {
    /// Select, move and trim placements.
    #[default]
    Select,
    /// Click empty space to stamp a copy of the selected clip, or an empty one.
    Pencil,
    /// Drag a line across tracks to cut every placement it crosses.
    Cut,
}

pub fn view(app: &App) -> Element<'_, Message> {
    let tool = app.view.tool;
    let select = tool_button(Icon::MousePointer, tool == Tool::Select, Tool::Select);
    let edit = tool_button(Icon::Pencil, tool == Tool::Pencil, Tool::Pencil);
    let cut = tool_button(Icon::Scissors, tool == Tool::Cut, Tool::Cut);
    let import = button(theme::centered(
        row![
            theme::icon(Icon::Import).size(theme::SMALL_GLYPH_SIZE),
            theme::label("Import audio").color(theme::TEXT)
        ]
        .spacing(6)
        .align_y(Alignment::Center),
    ))
    .height(layout::ICON_BUTTON_SIZE)
    .padding([0, 8])
    .style(theme::flat_button(false))
    .on_press_maybe(app.session.is_some().then_some(Message::ImportAudio));
    let [magnet, snap] = snap_controls(
        app.view.snap,
        Snap::ARRANGE,
        Message::ToggleSnap,
        Message::SetSnap,
    );

    let library = theme::icon_button(
        Icon::PanelLeft,
        theme::flat_button(app.browser.open),
        Some(Message::Browser(BrowserMessage::Toggle)),
    );

    let bar = row![
        library,
        Space::new().width(8),
        select,
        edit,
        cut,
        Space::new().width(8),
        magnet,
        snap,
        Space::new().width(8),
        import,
        Space::new().width(Length::Fill),
        theme::icon_button(
            Icon::PanelRight,
            theme::flat_button(app.view.inspector_open),
            Some(Message::ToggleInspector),
        ),
    ]
    .spacing(4)
    .align_y(Alignment::Center);

    let content = container(bar)
        .padding([0, 12])
        .width(Length::Fill)
        .height(layout::TOOLBAR_HEIGHT - 1.0)
        .align_y(Alignment::Center);
    container(column![content, theme::rule_horizontal()])
        .height(layout::TOOLBAR_HEIGHT)
        .style(theme::zone(theme::WINDOW))
        .into()
}

/// The magnet, red while snapping, and the division, which is greyed out while it is off.
pub(crate) fn snap_controls<'a, const N: usize>(
    setting: SnapSetting,
    choices: [Snap; N],
    on_toggle: Message,
    on_select: fn(Snap) -> Message,
) -> [Element<'a, Message>; 2] {
    let color = if setting.on {
        theme::RECORD
    } else {
        theme::TEXT_MUTED
    };
    let magnet = button(center(
        theme::icon(Icon::Magnet)
            .size(theme::SMALL_GLYPH_SIZE)
            .color(color),
    ))
    .width(layout::ICON_BUTTON_SIZE)
    .height(layout::ICON_BUTTON_SIZE)
    .padding(0)
    .style(theme::flat_button(false))
    .on_press(on_toggle);
    let division = dropdown(choices, Some(setting.step), on_select)
        .enabled(setting.on)
        .text_size(theme::LABEL_SIZE)
        .font(theme::BODY_FONT);
    [magnet.into(), division.into()]
}

/// A smaller icon than `theme::icon_button`'s, so the raised background has room around it.
fn tool_button<'a>(icon: Icon, active: bool, tool: Tool) -> Element<'a, Message> {
    button(center(theme::icon(icon).size(theme::SMALL_GLYPH_SIZE)))
        .width(layout::ICON_BUTTON_SIZE)
        .height(layout::ICON_BUTTON_SIZE)
        .padding(0)
        .style(theme::flat_button(active))
        .on_press(Message::SetTool(tool))
        .into()
}
