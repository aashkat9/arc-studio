//! The two searchable lists for plugins: the browser that adds one, and the list that pins a
//! parameter to a card. One pop-up is open at a time, over the middle of the window.

use daw_model::{
    DeviceCategory, DeviceId, DeviceKind, EditCommand, ExternalDevice, MAX_PINNED_PARAMS, ParamId,
    PluginInfo, PluginParamInfo,
};
use iced::widget::{
    self, Space, button, center, column, container, mouse_area, opaque, row, scrollable, stack,
    text_input,
};
use iced::{Alignment, Element, Length};

use crate::app::{App, Message};
use crate::theme::{self, Icon};

use super::external_card::clipped;
use super::{DockMessage, InsertAt};

mod browser;

pub use browser::EffectCategory;

const WIDTH: f32 = 360.0;
const HEIGHT: f32 = 420.0;
const PADDING: f32 = 16.0;
const GAP: f32 = 8.0;
/// Rows drawn at once. A plugin may have thousands of parameters.
const MAX_ROWS: usize = 50;

/// Where the effect picked in the browser goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Destination {
    /// Into a chain, at a place in it.
    At(InsertAt),
    /// Into a new chain of an effect container.
    NewChain(DeviceId),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginPopup {
    /// Adds an effect to a chain.
    Browser {
        destination: Destination,
        search: String,
        category: Option<EffectCategory>,
        /// `None` for every vendor.
        vendor: Option<String>,
        /// The row Enter adds, counted from 0.
        highlighted: usize,
    },
    Pins {
        device: DeviceId,
        search: String,
    },
}

impl PluginPopup {
    /// The browser as it opens.
    pub(crate) fn browser(destination: Destination) -> Self {
        Self::Browser {
            destination,
            search: String::new(),
            category: None,
            vendor: None,
            highlighted: 0,
        }
    }

    pub(crate) fn set_search(&mut self, text: String) {
        match self {
            Self::Browser {
                search,
                highlighted,
                ..
            } => {
                *search = text;
                *highlighted = 0;
            }
            Self::Pins { search, .. } => *search = text,
        }
    }

    pub(crate) fn set_category(&mut self, picked: Option<EffectCategory>) {
        if let Self::Browser {
            category,
            highlighted,
            ..
        } = self
        {
            *category = picked;
            *highlighted = 0;
        }
    }

    pub(crate) fn set_vendor(&mut self, picked: Option<String>) {
        if let Self::Browser {
            vendor,
            highlighted,
            ..
        } = self
        {
            *vendor = picked;
            *highlighted = 0;
        }
    }
}

pub fn search_id() -> widget::Id {
    widget::Id::new("plugin-search")
}

/// Whether every word of `search` is in `haystack`, ignoring case.
pub(crate) fn matches(haystack: &str, search: &str) -> bool {
    let haystack = haystack.to_lowercase();
    search
        .to_lowercase()
        .split_whitespace()
        .all(|word| haystack.contains(word))
}

/// The edit that puts `plugin` at the end of `target`'s chain.
pub(crate) fn insert_effect(at: InsertAt, plugin: &PluginInfo) -> EditCommand {
    let device = ExternalDevice::new(plugin, DeviceCategory::Effect);
    EditCommand::DeviceInsert {
        target: at.target,
        index: at.index,
        name: None,
        device: DeviceKind::External(device),
    }
}

/// The parameters that can be pinned and match `search`: the pinned ones the plugin no longer
/// lists, so that they can be unpinned, then the plugin's own in its order.
fn found_params<'a>(
    known: &'a [PluginParamInfo],
    device: &'a ExternalDevice,
    search: &'a str,
) -> impl Iterator<Item = &'a PluginParamInfo> {
    let lost = device
        .pinned_params
        .iter()
        .filter(move |id| known.iter().all(|param| param.id != **id))
        .filter_map(|id| device.params.get(id))
        .map(|param| &param.info);
    let offered = known
        .iter()
        .filter(|param| !param.hidden && !param.read_only);
    lost.chain(offered)
        .filter(move |param| matches(&format!("{} {}", param.name, param.module), search))
}

/// The first rows of `items`, and how many more there are.
pub(crate) fn capped<T>(items: impl Iterator<Item = T>) -> (Vec<T>, usize) {
    let mut items = items;
    let shown: Vec<T> = items.by_ref().take(MAX_ROWS).collect();
    (shown, items.count())
}

/// Always present over the page, empty while no pop-up is open, so opening one never
/// rebuilds the widgets below.
pub fn layer(app: &App) -> Element<'_, Message> {
    open_layer(app).unwrap_or_else(|| Space::new().into())
}

fn open_layer(app: &App) -> Option<Element<'_, Message>> {
    let (content, width, height) = match app.view.plugin_popup.as_ref()? {
        PluginPopup::Browser {
            destination,
            search,
            category,
            vendor,
            highlighted,
        } => (
            browser::view(
                app,
                *destination,
                search,
                *category,
                vendor.as_deref(),
                *highlighted,
            ),
            browser::WIDTH,
            browser::HEIGHT,
        ),
        PluginPopup::Pins { device, search } => (pins(app, *device, search)?, WIDTH, HEIGHT),
    };
    let panel = opaque(
        container(content)
            .padding(PADDING)
            .width(width)
            .height(height)
            .style(theme::card(theme::PANEL, 12.0)),
    );
    let catcher = mouse_area(Space::new().width(Length::Fill).height(Length::Fill))
        .on_press(Message::Dock(DockMessage::ClosePluginPopup));
    Some(stack![catcher, center(panel)].into())
}

fn frame<'a>(
    title: &'a str,
    placeholder: &str,
    search: &str,
    list: Element<'a, Message>,
    footer: Element<'a, Message>,
) -> Element<'a, Message> {
    let close = theme::icon_button(
        Icon::X,
        theme::flat_button(false),
        Some(Message::Dock(DockMessage::ClosePluginPopup)),
    );
    let title = row![
        theme::heading(title),
        Space::new().width(Length::Fill),
        close
    ]
    .align_y(Alignment::Center);
    let field = text_input(placeholder, search)
        .id(search_id())
        .on_input(|text| Message::Dock(DockMessage::SearchPlugins(text)))
        .size(theme::BODY_SIZE)
        .padding([5, 8]);
    column![title, field, container(list).height(Length::Fill), footer]
        .spacing(GAP)
        .into()
}

fn list_row<'a>(
    title: &'a str,
    detail: String,
    tag: Option<Element<'a, Message>>,
    right: widget::Text<'a>,
    on_press: Option<Message>,
) -> Element<'a, Message> {
    let mut names = column![clipped(theme::body(title))].width(Length::Fill);
    if !detail.is_empty() {
        names = names.push(clipped(theme::small(detail).color(theme::TEXT_MUTED)));
    }
    let content = row![names]
        .push(tag)
        .push(right)
        .spacing(GAP)
        .align_y(Alignment::Center);
    button(content)
        .width(Length::Fill)
        .padding([4, 8])
        .style(theme::flat_button(false))
        .on_press_maybe(on_press)
        .into()
}

fn note<'a>(line: impl Into<String>) -> Element<'a, Message> {
    theme::label(line.into())
        .width(Length::Fill)
        .center()
        .into()
}

fn listed<'a>(rows: Vec<Element<'a, Message>>, more: usize) -> Element<'a, Message> {
    let mut list = column(rows)
        .spacing(2)
        .padding(iced::padding::right(theme::SCROLLBAR_ROOM));
    if more > 0 {
        list = list.push(note(format!("{more} more. Type to narrow the list.")));
    }
    scrollable(list).height(Length::Fill).into()
}

/// `None` when the device has gone, say by an undo.
fn pins<'a>(app: &'a App, device: DeviceId, search: &'a str) -> Option<Element<'a, Message>> {
    let state = app.session.as_ref()?.state();
    let DeviceKind::External(external) = &state.devices.get(&device)?.kind else {
        return None;
    };
    let known = app
        .plugin_info(external.format, &external.plugin_id)
        .map_or(&[][..], |info| info.params.as_slice());
    let full = external.pinned_params.len() >= MAX_PINNED_PARAMS;
    let (found, more) = capped(found_params(known, external, search));
    let rows = found
        .into_iter()
        .map(|info| {
            let pinned = external.pinned_params.contains(&info.id);
            let param = ParamId::Plugin(info.id);
            let command = if pinned {
                Some(EditCommand::DeviceUnpinParam { device, param })
            } else if full {
                None
            } else {
                Some(EditCommand::DevicePinParam { device, param })
            };
            list_row(
                &info.name,
                info.module.clone(),
                None,
                theme::small(if pinned { "\u{2713} Pinned" } else { "" }).color(theme::EFFECT),
                command.map(Message::Edit),
            )
        })
        .collect();
    let footer = theme::label(format!(
        "{} of {MAX_PINNED_PARAMS} pinned",
        external.pinned_params.len()
    ));
    Some(frame(
        "Pin parameter",
        "Search parameters",
        search,
        listed(rows, more),
        footer.into(),
    ))
}

#[cfg(test)]
mod tests {
    use daw_model::DeviceTarget;

    use super::browser::found_effects;

    use super::*;
    use crate::instruments::tests::{catalog, plugin};

    #[test]
    fn vst3_plugins_are_offered_as_instruments_and_effects() {
        let mut scanned = catalog();
        for (name, role) in [("Later Synth", "generator"), ("Later Echo", "effect")] {
            let mut vst3 = plugin(name, "Acme", role);
            vst3.format = daw_model::PluginFormat::Vst3;
            scanned.plugins.push(vst3);
        }

        let (instruments, _) = crate::instruments::rows(&scanned, "later", Default::default());

        assert_eq!(instruments.len(), 1);
        assert_eq!(found_effects(&scanned, "later", None, None).count(), 1);
    }

    fn param(id: u32, hidden: bool, read_only: bool) -> PluginParamInfo {
        serde_json::from_value(serde_json::json!({
            "id": id, "name": format!("P{id}"), "module": "", "min": 0.0, "max": 1.0,
            "default": 0.0, "step": null, "read_only": read_only, "hidden": hidden,
            "automatable": true, "modulatable": false,
        }))
        .unwrap()
    }

    #[test]
    fn a_plugin_that_is_both_goes_in_as_an_effect() {
        let both = plugin("Hybrid", "Acme", "both");
        let EditCommand::DeviceInsert { device, .. } =
            insert_effect(DeviceTarget::Master.into(), &both)
        else {
            panic!("not an edit that adds a device");
        };
        assert_eq!(device.category(), DeviceCategory::Effect);
    }

    #[test]
    fn the_pin_list_skips_hidden_and_read_only_parameters() {
        let known = [
            param(0, false, false),
            param(1, true, false),
            param(2, false, true),
        ];
        let device = ExternalDevice::new(&plugin("Echo", "Acme", "effect"), DeviceCategory::Effect);

        let found: Vec<u32> = found_params(&known, &device, "").map(|p| p.id).collect();

        assert_eq!(found, [0]);
    }

    #[test]
    fn the_pin_list_caps_its_rows() {
        let (shown, more) = capped(0..MAX_ROWS + 7);

        assert_eq!((shown.len(), more), (MAX_ROWS, 7));
    }
}
