//! The effect browser: chips for the kind of effect, vendors down the side, and rows that Up,
//! Down and Enter reach.

use daw_model::{
    DeviceCategory, DeviceTarget, PluginCatalog, PluginFormat, PluginInfo, ProjectState,
};
use iced::widget::{self, Space, button, column, container, row, scrollable, text_input};
use iced::widget::{operation, scrollable::AbsoluteOffset};
use iced::{Alignment, Element, Length, Task};

use crate::app::{App, Message};
use crate::dock::external_card::clipped;
use crate::dock::{Destination, DockMessage};
use crate::theme::{self, Icon};

use super::{GAP, PluginPopup, capped, matches, note, search_id};

pub(super) const WIDTH: f32 = 680.0;
pub(super) const HEIGHT: f32 = 580.0;
const VENDOR_WIDTH: f32 = 170.0;
const ROW_HEIGHT: f32 = 42.0;
const ROW_GAP: f32 = 2.0;

/// What kind of effect a plugin says it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectCategory {
    Eq,
    Dynamics,
    Reverb,
    Delay,
    Distortion,
    Modulation,
}

impl EffectCategory {
    const ALL: [Self; 6] = [
        Self::Eq,
        Self::Dynamics,
        Self::Reverb,
        Self::Delay,
        Self::Distortion,
        Self::Modulation,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::Eq => "EQ",
            Self::Dynamics => "Dynamics",
            Self::Reverb => "Reverb",
            Self::Delay => "Delay",
            Self::Distortion => "Distortion",
            Self::Modulation => "Modulation",
        }
    }

    /// The CLAP features and VST3 sub-categories that stand for this kind.
    fn words(self) -> &'static [&'static str] {
        match self {
            Self::Eq => &["equalizer", "eq"],
            Self::Dynamics => &[
                "compressor",
                "limiter",
                "expander",
                "gate",
                "transient-shaper",
                "de-esser",
                "dynamics",
            ],
            Self::Reverb => &["reverb"],
            Self::Delay => &["delay"],
            Self::Distortion => &["distortion"],
            Self::Modulation => &["chorus", "flanger", "phaser", "tremolo", "modulation"],
        }
    }

    fn matches(self, features: &[String]) -> bool {
        features.iter().any(|feature| {
            self.words()
                .iter()
                .any(|word| feature.eq_ignore_ascii_case(word))
        })
    }
}

/// The effects that pass the search, the category and the vendor.
pub(super) fn found_effects<'a>(
    catalog: &'a PluginCatalog,
    search: &'a str,
    category: Option<EffectCategory>,
    vendor: Option<&'a str>,
) -> impl Iterator<Item = &'a PluginInfo> {
    catalog.plugins.iter().filter(move |plugin| {
        plugin.role.allows(DeviceCategory::Effect)
            && category.is_none_or(|category| category.matches(&plugin.features))
            && vendor.is_none_or(|vendor| plugin.vendor == vendor)
            && matches(&format!("{} {}", plugin.name, plugin.vendor), search)
    })
}

/// Every maker of an effect, by name.
fn vendors(catalog: &PluginCatalog) -> Vec<&str> {
    let mut vendors: Vec<&str> = found_effects(catalog, "", None, None)
        .map(|plugin| plugin.vendor.as_str())
        .filter(|vendor| !vendor.is_empty())
        .collect();
    vendors.sort_by_key(|vendor| vendor.to_lowercase());
    vendors.dedup();
    vendors
}

fn chain_name(state: &ProjectState, target: DeviceTarget) -> Option<&str> {
    match target {
        DeviceTarget::Track(id) => state.tracks.get(&id).map(|track| track.name.as_str()),
        DeviceTarget::Group(id) => state.groups.get(&id).map(|group| group.name.as_str()),
        DeviceTarget::Chain(id) => state.chains.get(&id).map(|chain| chain.name.as_str()),
        DeviceTarget::Master => Some("Master"),
    }
}

impl App {
    /// The effect the highlight is on, of those the browser draws.
    fn highlighted_effect(&self) -> Option<(PluginFormat, String)> {
        let Some(PluginPopup::Browser {
            search,
            category,
            vendor,
            highlighted,
            ..
        }) = &self.view.plugin_popup
        else {
            return None;
        };
        let found = found_effects(&self.plugin_catalog, search, *category, vendor.as_deref());
        let plugin = capped(found).0.into_iter().nth(*highlighted)?;
        Some((plugin.format, plugin.id.clone()))
    }

    pub(crate) fn confirm_plugin(&mut self) {
        if let Some((format, id)) = self.highlighted_effect() {
            self.choose_plugin(format, &id);
        }
    }

    /// Moves the highlight, stopping at both ends, and scrolls it into view.
    pub(crate) fn step_plugin(&mut self, by: isize) -> Task<Message> {
        let Some(PluginPopup::Browser {
            search,
            category,
            vendor,
            highlighted,
            ..
        }) = &mut self.view.plugin_popup
        else {
            return Task::none();
        };
        let found = found_effects(&self.plugin_catalog, search, *category, vendor.as_deref());
        let last = capped(found).0.len().saturating_sub(1);
        *highlighted = highlighted.saturating_add_signed(by).min(last);
        let y = highlighted.saturating_sub(1) as f32 * (ROW_HEIGHT + ROW_GAP);
        operation::scroll_to(list_id(), AbsoluteOffset { x: 0.0, y })
    }
}

fn list_id() -> widget::Id {
    widget::Id::new("effect-list")
}

pub(super) fn view<'a>(
    app: &'a App,
    destination: Destination,
    search: &'a str,
    category: Option<EffectCategory>,
    vendor: Option<&'a str>,
    highlighted: usize,
) -> Element<'a, Message> {
    let catalog = &app.plugin_catalog;
    let close = theme::icon_button(
        Icon::X,
        theme::flat_button(false),
        Some(Message::Dock(DockMessage::ClosePluginPopup)),
    );
    let chain = app.session.as_ref().and_then(|session| {
        let state = session.state();
        match destination {
            Destination::At(at) => chain_name(state, at.target).map(str::to_owned),
            Destination::NewChain(container) => state
                .devices
                .get(&container)
                .map(|device| format!("a new chain of {}", device.name)),
        }
    });
    let title = row![theme::heading("Effect plugins")]
        .push(chain.map(|chain| theme::label(format!("to {chain}"))))
        .push(Space::new().width(Length::Fill))
        .push(close)
        .spacing(10)
        .align_y(Alignment::Center);
    let field = text_input("Search by name or vendor", search)
        .id(search_id())
        .on_input(|text| Message::Dock(DockMessage::SearchPlugins(text)))
        .on_submit(Message::Dock(DockMessage::ConfirmPlugin))
        .size(theme::BODY_SIZE)
        .padding([6, 10]);
    let chips = std::iter::once(None)
        .chain(EffectCategory::ALL.map(Some))
        .map(|kind| {
            let active = category == kind;
            let color = if active {
                theme::TEXT_ON_COLOR
            } else {
                theme::TEXT
            };
            let name = kind.map_or("All", EffectCategory::name);
            button(theme::label(name).color(color))
                .padding([3, 12])
                .style(theme::chip(active))
                .on_press(Message::Dock(DockMessage::PluginCategoryPicked(kind)))
                .into()
        });
    let body = row![
        vendor_list(catalog, vendor),
        effect_list(app, search, category, vendor, highlighted),
    ]
    .spacing(GAP)
    .height(Length::Fill);

    column![title, field, row(chips).spacing(6), body, footer(app)]
        .spacing(GAP)
        .into()
}

fn vendor_list<'a>(catalog: &'a PluginCatalog, picked: Option<&str>) -> Element<'a, Message> {
    let line = |name: &'a str, vendor: Option<&str>| {
        button(clipped(theme::body(name)))
            .width(Length::Fill)
            .padding([4, 8])
            .style(theme::flat_button(picked == vendor))
            .on_press(Message::Dock(DockMessage::PluginVendorPicked(
                vendor.map(str::to_owned),
            )))
    };
    let mut lines = column![theme::small("VENDOR"), line("All vendors", None)]
        .spacing(ROW_GAP)
        .padding(iced::padding::right(theme::SCROLLBAR_ROOM));
    for vendor in vendors(catalog) {
        lines = lines.push(line(vendor, Some(vendor)));
    }
    container(scrollable(lines).height(Length::Fill))
        .padding(6)
        .width(VENDOR_WIDTH)
        .height(Length::Fill)
        .style(theme::rounded(theme::WINDOW, 8.0))
        .into()
}

fn effect_list<'a>(
    app: &'a App,
    search: &'a str,
    category: Option<EffectCategory>,
    vendor: Option<&'a str>,
    highlighted: usize,
) -> Element<'a, Message> {
    let found = found_effects(&app.plugin_catalog, search, category, vendor);
    let (found, more) = capped(found);
    if app.scanning {
        return note("Scanning plugins\u{2026} You can keep working.");
    }
    if found.is_empty() {
        return note("No effect plugin found. Installed a new one? Rescan.");
    }
    let mut lines = column![]
        .spacing(ROW_GAP)
        .padding(iced::padding::right(theme::SCROLLBAR_ROOM));
    for (place, plugin) in found.into_iter().enumerate() {
        lines = lines.push(effect_row(plugin, place == highlighted));
    }
    if more > 0 {
        lines = lines.push(note(format!("{more} more. Type to narrow the list.")));
    }
    scrollable(lines)
        .id(list_id())
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn effect_row(plugin: &PluginInfo, highlighted: bool) -> Element<'_, Message> {
    let tile = container(theme::icon(Icon::AudioWaveform).color(theme::EFFECT))
        .center(28)
        .style(theme::rounded(theme::CANVAS, 6.0));
    let names = column![
        clipped(theme::body(plugin.name.as_str())),
        clipped(theme::small(format!(
            "{} \u{b7} {}",
            plugin.vendor, plugin.version
        ))),
    ]
    .width(Length::Fill);
    let add = highlighted.then(|| {
        container(theme::small("+ Add \u{21b5}").color(theme::TEXT_ON_COLOR))
            .padding([3, 10])
            .style(theme::rounded(theme::EFFECT, 6.0))
    });
    let content = row![tile, names]
        .push(plugin.bridged.then(|| theme::small("bridged")))
        .push(theme::small(plugin.format.to_string()))
        .push(add)
        .spacing(10)
        .align_y(Alignment::Center);
    button(content)
        .width(Length::Fill)
        .height(ROW_HEIGHT)
        .padding([4, 8])
        .style(theme::flat_button(highlighted))
        .on_press(Message::Dock(DockMessage::ChoosePlugin(
            plugin.format,
            plugin.id.clone(),
        )))
        .into()
}

fn footer(app: &App) -> Element<'_, Message> {
    let catalog = &app.plugin_catalog;
    let count = found_effects(catalog, "", None, None).count();
    let blocked = match catalog.blocked.len() {
        0 => String::new(),
        blocked => format!(" \u{b7} {blocked} blocked"),
    };
    let rescan_label = if app.scanning {
        "Scanning\u{2026}"
    } else {
        "Rescan"
    };
    let rescan = button(theme::body(rescan_label))
        .padding([5, 14])
        .style(theme::flat_button(true))
        .on_press_maybe((!app.scanning).then_some(Message::Dock(DockMessage::RescanPlugins)));
    row![
        theme::small(format!("{count} effects{blocked}")),
        Space::new().width(Length::Fill),
        rescan,
    ]
    .align_y(Alignment::Center)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::instruments::tests::{catalog, plugin};

    fn effect(name: &str, vendor: &str, features: &[&str]) -> PluginInfo {
        let mut info = plugin(name, vendor, "effect");
        info.features = features.iter().map(|word| (*word).to_owned()).collect();
        info
    }

    fn sorted_effects() -> PluginCatalog {
        PluginCatalog {
            plugins: vec![
                effect("Hall", "Acme", &["audio-effect", "Reverb"]),
                effect("Squash", "Acme", &["compressor"]),
                effect("Glue", "Other", &["Fx", "Dynamics"]),
                effect("Mystery", "Other", &[]),
            ],
            ..PluginCatalog::default()
        }
    }

    fn names(
        catalog: &PluginCatalog,
        search: &str,
        category: Option<EffectCategory>,
        vendor: Option<&str>,
    ) -> Vec<String> {
        found_effects(catalog, search, category, vendor)
            .map(|plugin| plugin.name.clone())
            .collect()
    }

    #[test]
    fn categories_read_clap_and_vst3_words() {
        let catalog = sorted_effects();
        let of = |category| names(&catalog, "", Some(category), None);

        assert_eq!(of(EffectCategory::Reverb), ["Hall"]);
        assert_eq!(of(EffectCategory::Dynamics), ["Squash", "Glue"]);
        assert!(of(EffectCategory::Eq).is_empty());
    }

    #[test]
    fn a_plugin_with_no_category_shows_only_under_all() {
        let catalog = sorted_effects();

        assert!(names(&catalog, "", None, None).contains(&"Mystery".to_owned()));
        for category in EffectCategory::ALL {
            let listed = names(&catalog, "", Some(category), None);
            assert!(!listed.contains(&"Mystery".to_owned()), "{category:?}");
        }
    }

    #[test]
    fn search_vendor_and_category_combine() {
        let catalog = sorted_effects();
        let dynamics = Some(EffectCategory::Dynamics);

        assert_eq!(names(&catalog, "", dynamics, Some("Acme")), ["Squash"]);
        assert!(names(&catalog, "glue", dynamics, Some("Acme")).is_empty());
        assert_eq!(names(&catalog, "GLU", dynamics, None), ["Glue"]);
        assert_eq!(vendors(&catalog), ["Acme", "Other"]);
    }

    #[test]
    fn the_browser_lists_effects_and_what_is_both() {
        assert_eq!(names(&catalog(), "", None, None), ["Echo", "organ"]);
        assert_eq!(names(&catalog(), "ACME ech", None, None), ["Echo"]);
        assert_eq!(names(&catalog(), "other", None, None), ["organ"]);
    }
}
