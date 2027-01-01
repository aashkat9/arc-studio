//! The searchable list of instruments, built in and installed, that "Add a track" and the
//! generator picker share.

use daw_model::{
    DeviceCategory, DeviceKind, ExternalDevice, PluginCatalog, PluginFormat, PluginInfo,
    StockDevice,
};
use iced::widget::{self, button, column, container, row, scrollable, text_input};
use iced::widget::{operation, scrollable::AbsoluteOffset};
use iced::{Alignment, Color, Element, Length, Task};

use crate::app::Message;
use crate::dock::external_card::clipped;
use crate::dock::plugin_popup::{capped, matches};
use crate::theme::{self, Icon};

const ROW_HEIGHT: f32 = 38.0;
const ROW_GAP: f32 = 2.0;
const GAP: f32 = 8.0;
pub const LIST_HEIGHT: f32 = 236.0;
/// The least the list shrinks to: two rows.
pub const MIN_LIST_HEIGHT: f32 = 2.0 * ROW_HEIGHT + ROW_GAP;

/// An instrument a track can play.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstrumentChoice {
    /// An index into [`StockDevice::generators`].
    Stock(usize),
    /// An installed plugin.
    Plugin(PluginFormat, String),
}

impl Default for InstrumentChoice {
    fn default() -> Self {
        Self::Stock(0)
    }
}

/// Which part of the list is shown.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum InstrumentFilter {
    #[default]
    All,
    BuiltIn,
    Plugins,
}

impl InstrumentFilter {
    fn allows(self, choice: &InstrumentChoice) -> bool {
        match self {
            Self::All => true,
            Self::BuiltIn => matches!(choice, InstrumentChoice::Stock(_)),
            Self::Plugins => matches!(choice, InstrumentChoice::Plugin(..)),
        }
    }
}

pub struct Row<'a> {
    pub choice: InstrumentChoice,
    pub name: &'a str,
    maker: &'a str,
    /// `None` for a built-in instrument.
    format: Option<PluginFormat>,
    /// A Windows plugin that runs through a bridge.
    bridged: bool,
}

/// The rows that match `search` and `filter`, built in first and then the plugins by name, and how many
/// more there are than are drawn.
pub fn rows<'a>(
    catalog: &'a PluginCatalog,
    search: &str,
    filter: InstrumentFilter,
) -> (Vec<Row<'a>>, usize) {
    let stock = StockDevice::generators()
        .into_iter()
        .enumerate()
        .map(|(index, device)| Row {
            choice: InstrumentChoice::Stock(index),
            name: device.default_name(),
            maker: "Built in",
            format: None,
            bridged: false,
        });
    let mut plugins: Vec<&PluginInfo> = catalog
        .plugins
        .iter()
        .filter(|plugin| plugin.role.allows(DeviceCategory::Generator))
        .collect();
    plugins.sort_by_key(|plugin| plugin.name.to_lowercase());
    let plugins = plugins.into_iter().map(|plugin| Row {
        choice: InstrumentChoice::Plugin(plugin.format, plugin.id.clone()),
        name: &plugin.name,
        maker: &plugin.vendor,
        format: Some(plugin.format),
        bridged: plugin.bridged,
    });
    capped(
        stock
            .chain(plugins)
            .filter(|row| filter.allows(&row.choice))
            .filter(|row| matches(&format!("{} {}", row.name, row.maker), search)),
    )
}

pub fn is_listed(rows: &[Row], choice: &InstrumentChoice) -> bool {
    rows.iter().any(|row| row.choice == *choice)
}

/// `choice` while it is listed, otherwise the first row.
pub fn keep(rows: &[Row], choice: InstrumentChoice) -> InstrumentChoice {
    match rows.first() {
        Some(first) if !is_listed(rows, &choice) => first.choice.clone(),
        _ => choice,
    }
}

/// The row `by` places from `choice`, stopping at both ends.
pub fn step(rows: &[Row], choice: InstrumentChoice, by: isize) -> InstrumentChoice {
    let Some(at) = rows.iter().position(|row| row.choice == choice) else {
        return keep(rows, choice);
    };
    let next = at.saturating_add_signed(by).min(rows.len() - 1);
    rows[next].choice.clone()
}

/// The choice that stands for a generator already on a track.
pub fn choice_of(kind: &DeviceKind) -> Option<InstrumentChoice> {
    match kind {
        DeviceKind::Container(_) => None,
        DeviceKind::External(external) => {
            let id = external.plugin_id.clone();
            Some(InstrumentChoice::Plugin(external.format, id))
        }
        DeviceKind::Stock(stock) => StockDevice::generators()
            .iter()
            .position(|other| std::mem::discriminant(other) == std::mem::discriminant(stock))
            .map(InstrumentChoice::Stock),
    }
}

/// A new device for `choice`, or `None` for a plugin that is no longer installed.
pub fn device(choice: &InstrumentChoice, catalog: &PluginCatalog) -> Option<DeviceKind> {
    match choice {
        InstrumentChoice::Stock(index) => StockDevice::generators()
            .into_iter()
            .nth(*index)
            .map(DeviceKind::Stock),
        InstrumentChoice::Plugin(format, id) => {
            let plugin = catalog.find(*format, id)?;
            let device = ExternalDevice::new(plugin, DeviceCategory::Generator);
            Some(DeviceKind::External(device))
        }
    }
}

/// The place of a layer, counted from 1.
pub(crate) fn number_badge<'a>(number: usize, color: Color) -> Element<'a, Message> {
    let number = theme::small(number.to_string()).color(theme::TEXT_ON_COLOR);
    container(number)
        .center(20)
        .style(theme::rounded(color, 10.0))
        .into()
}

/// Marks a Windows plugin that runs through a bridge.
pub(crate) fn bridge_tag<'a>() -> Element<'a, Message> {
    container(theme::small("Windows \u{b7} bridged"))
        .padding([2, 8])
        .style(theme::rounded(theme::PANEL, 8.0))
        .into()
}

pub fn search_id() -> widget::Id {
    widget::Id::new("instrument-search")
}

fn list_id() -> widget::Id {
    widget::Id::new("instrument-list")
}

/// Scrolls the list so the row of `choice` is in view, with the row above it.
pub fn follow(rows: &[Row], choice: &InstrumentChoice) -> Task<Message> {
    let at = rows.iter().position(|row| row.choice == *choice);
    let above = at.unwrap_or(0).saturating_sub(1);
    let y = above as f32 * (ROW_HEIGHT + ROW_GAP);
    operation::scroll_to(list_id(), AbsoluteOffset { x: 0.0, y })
}

/// What one of the two users of the list puts in it.
pub struct List<'a> {
    pub catalog: &'a PluginCatalog,
    pub search: &'a str,
    pub filter: InstrumentFilter,
    pub picked: &'a InstrumentChoice,
    /// The layers of a layered track in pick order. Each row then shows its place or a plus.
    pub picks: Option<&'a [InstrumentChoice]>,
    /// The tile of a picked row.
    pub color: Color,
    /// The instrument the track plays now. Without one, the picked row is ticked instead.
    pub in_use: Option<InstrumentChoice>,
    pub scanning: bool,
    pub height: f32,
    pub on_search: fn(String) -> Message,
    pub on_pick: fn(InstrumentChoice) -> Message,
    pub on_submit: Message,
}

/// The search field over the rows, with `filters` between them.
pub fn view<'a>(list: List<'a>, filters: Option<Element<'a, Message>>) -> Element<'a, Message> {
    let field = text_input("Search instruments\u{2026}", list.search)
        .id(search_id())
        .on_input(list.on_search)
        .on_submit(list.on_submit.clone())
        .size(theme::BODY_SIZE)
        .padding([5, 8]);

    let (found, more) = rows(list.catalog, list.search, list.filter);
    let has_plugin = found
        .iter()
        .any(|row| matches!(row.choice, InstrumentChoice::Plugin(..)));
    let mut lines = column![]
        .spacing(ROW_GAP)
        .padding(iced::padding::right(theme::SCROLLBAR_ROOM));
    for row in &found {
        lines = lines.push(line(&list, row));
    }
    let hint = if list.scanning {
        Some("Scanning plugins\u{2026} You can keep working.".to_owned())
    } else if more > 0 {
        Some(format!("{more} more. Type to narrow the list."))
    } else if found.is_empty() {
        Some(format!(
            "No instrument matches \u{201c}{}\u{201d}.",
            list.search
        ))
    } else if !has_plugin && list.search.is_empty() && list.filter != InstrumentFilter::BuiltIn {
        Some("No instrument plugins found. Installed one? Rescan.".to_owned())
    } else {
        None
    };
    if let Some(hint) = hint {
        let hint = theme::label(hint).width(Length::Fill).center();
        lines = lines.push(container(hint).padding(GAP));
    }
    let rows = scrollable(lines).id(list_id()).height(Length::Fill);

    column![field]
        .push(filters)
        .push(
            container(rows)
                .height(list.height)
                .padding(4)
                .style(theme::rounded(theme::WINDOW, 8.0)),
        )
        .spacing(GAP)
        .into()
}

fn line<'a>(list: &List<'a>, instrument: &Row<'a>) -> Element<'a, Message> {
    let highlighted = instrument.choice == *list.picked;
    let place = list
        .picks
        .and_then(|picks| picks.iter().position(|pick| *pick == instrument.choice));
    // In the generator picker the instrument in use keeps the quiet tile.
    let marked = match list.picks {
        Some(_) => place.is_some(),
        None => highlighted && list.in_use.is_none(),
    };
    let tile_color = if marked { list.color } else { theme::PANEL };
    let tile = container(theme::icon(Icon::Piano))
        .center(28)
        .style(theme::rounded(tile_color, 6.0));
    let names = column![
        clipped(theme::body(instrument.name)),
        clipped(theme::small(instrument.maker)),
    ]
    .width(Length::Fill);
    let mark: Option<Element<'a, Message>> = match (&list.in_use, list.picks) {
        (_, Some(_)) => Some(match place {
            Some(place) => number_badge(place + 1, list.color),
            None => theme::small("+").into(),
        }),
        (Some(in_use), None) if *in_use == instrument.choice => Some(theme::small("In use").into()),
        (None, None) if highlighted => Some(theme::icon(Icon::Check).into()),
        _ => None,
    };
    let format = instrument
        .format
        .map(|format| theme::small(format.to_string()));
    let content = row![tile, names]
        .push(instrument.bridged.then(bridge_tag))
        .push(format)
        .push(mark)
        .spacing(10)
        .align_y(Alignment::Center);
    button(content)
        .width(Length::Fill)
        .height(ROW_HEIGHT)
        .padding([4, 8])
        .style(theme::flat_button(highlighted || place.is_some()))
        .on_press((list.on_pick)(instrument.choice.clone()))
        .into()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn plugin(name: &str, vendor: &str, role: &str) -> PluginInfo {
        serde_json::from_value(serde_json::json!({
            "id": name, "name": name, "vendor": vendor, "version": "1",
            "description": "", "role": role, "features": [],
            "format": "clap", "bundle_path": "/x.clap", "audio_inputs": [], "audio_outputs": [],
            "receives_midi": false, "has_gui": false, "params": [],
        }))
        .unwrap()
    }

    pub(crate) fn catalog() -> PluginCatalog {
        PluginCatalog {
            plugins: vec![
                plugin("Wobble", "Acme", "generator"),
                plugin("Echo", "Acme", "effect"),
                plugin("organ", "Other", "both"),
            ],
            ..PluginCatalog::default()
        }
    }

    fn names(search: &str) -> Vec<String> {
        let catalog = catalog();
        let (found, _) = rows(&catalog, search, InstrumentFilter::All);
        found.iter().map(|row| row.name.to_owned()).collect()
    }

    #[test]
    fn built_in_instruments_come_first_then_plugins_by_name() {
        assert_eq!(names(""), ["Basic Synth", "Drum Kit", "organ", "Wobble"]);
    }

    #[test]
    fn built_in_filter_lists_no_plugin() {
        let catalog = catalog();
        let list = |filter| {
            let (found, _) = rows(&catalog, "", filter);
            found.iter().map(|row| row.name).collect::<Vec<_>>()
        };

        assert_eq!(list(InstrumentFilter::BuiltIn), ["Basic Synth", "Drum Kit"]);
        assert_eq!(list(InstrumentFilter::Plugins), ["organ", "Wobble"]);
    }

    #[test]
    fn search_matches_name_and_maker() {
        assert_eq!(names("acme"), ["Wobble"]);
        assert_eq!(names("built"), ["Basic Synth", "Drum Kit"]);
        assert!(names("nothing").is_empty());
    }

    #[test]
    fn stepping_stops_at_both_ends_and_starts_at_the_top() {
        let catalog = catalog();
        let (found, _) = rows(&catalog, "", InstrumentFilter::All);
        let synth = InstrumentChoice::Stock(0);
        let wobble = InstrumentChoice::Plugin(PluginFormat::Clap, "Wobble".to_owned());

        assert_eq!(step(&found, synth.clone(), -1), synth);
        assert_eq!(step(&found, synth.clone(), 9), wobble);
        assert_eq!(step(&found, wobble.clone(), 1), wobble);
        let gone = InstrumentChoice::Plugin(PluginFormat::Clap, "Gone".to_owned());
        assert_eq!(step(&found, gone, 1), synth);
    }
}
