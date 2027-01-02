//! The Sidechain row of a plugin's card: what feeds each side input, and where its signal is
//! taken. What may be a source, and every name, comes from `daw-core`.

use std::collections::BTreeSet;

use daw_core::{chains_within, sidechain_source_name, sidechain_sources};
use daw_model::{
    DeviceId, DeviceInstance, DeviceTarget, EditCommand, ExternalDevice, LayoutItem, PluginInfo,
    ProjectState, SidechainEdge, SidechainSource, TrackId,
};
use iced::widget::{Space, button, column, container, row, text};
use iced::{Alignment, Element, Length};

use crate::app::{App, Message};
use crate::widgets::dropdown::{RowLook, dropdown};
use crate::{layout, theme};

use super::external_card::clipped;

const GAP: f32 = 6.0;
const PICKER_INSET: f32 = 8.0;

/// One row of the source menu.
#[derive(Debug, Clone, PartialEq)]
struct SourceChoice {
    source: Option<SidechainSource>,
    label: String,
    look: RowLook,
}

impl std::fmt::Display for SourceChoice {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.label)
    }
}

#[derive(Debug, Clone, PartialEq)]
enum SidechainRow {
    Input {
        port: u32,
        label: String,
        edge: Option<SidechainEdge>,
    },
    /// A sidechain into an input the installed plugin no longer has.
    Gone { port: u32, source: String },
}

/// "None", then each group and track in project order with its chains indented below, then the
/// chains of the master. What is not offered but holds something that is, is a heading.
fn source_choices(state: &ProjectState, device: DeviceId) -> Vec<SourceChoice> {
    let offered: BTreeSet<SidechainSource> = sidechain_sources(state, device).into_iter().collect();
    let mut choices = vec![SourceChoice {
        source: None,
        label: "None".to_owned(),
        look: RowLook::default(),
    }];
    let track_name = |track: TrackId| state.tracks[&track].name.clone();
    for item in &state.layout {
        match item {
            LayoutItem::Track(track) => {
                let source = SidechainSource::Track(*track);
                let target = DeviceTarget::Track(*track);
                push_channel(
                    &mut choices,
                    state,
                    &offered,
                    source,
                    track_name(*track),
                    target,
                );
            }
            LayoutItem::Group(id) => {
                let Some(group) = state.groups.get(id) else {
                    continue;
                };
                let source = SidechainSource::Group(*id);
                let label = format!("{} (group)", group.name);
                let target = DeviceTarget::Group(*id);
                push_channel(&mut choices, state, &offered, source, label, target);
                for &track in &group.tracks {
                    let source = SidechainSource::Track(track);
                    let target = DeviceTarget::Track(track);
                    push_channel(
                        &mut choices,
                        state,
                        &offered,
                        source,
                        track_name(track),
                        target,
                    );
                }
            }
        }
    }
    // The master is never listed, so its chains stand on their own.
    push_chains(&mut choices, state, &offered, DeviceTarget::Master, 0);
    choices
}

/// A track or group, then its chains.
fn push_channel(
    choices: &mut Vec<SourceChoice>,
    state: &ProjectState,
    offered: &BTreeSet<SidechainSource>,
    source: SidechainSource,
    label: String,
    target: DeviceTarget,
) {
    let mut chains = Vec::new();
    push_chains(&mut chains, state, offered, target, 1);
    let heading = !offered.contains(&source);
    if heading && chains.is_empty() {
        return;
    }
    choices.push(SourceChoice {
        source: Some(source),
        label,
        look: RowLook { indent: 0, heading },
    });
    choices.append(&mut chains);
}

/// The chains inside `target`, each indented by its depth and `indent`.
fn push_chains(
    choices: &mut Vec<SourceChoice>,
    state: &ProjectState,
    offered: &BTreeSet<SidechainSource>,
    target: DeviceTarget,
    indent: u8,
) {
    let chains = chains_within(state, target);
    for (index, &(chain, depth)) in chains.iter().enumerate() {
        let source = SidechainSource::Chain(chain);
        let heading = !offered.contains(&source);
        // What is below a chain comes right after it, deeper than it.
        let holds_one = chains[index + 1..]
            .iter()
            .take_while(|(_, below)| *below > depth)
            .any(|(below, _)| offered.contains(&SidechainSource::Chain(*below)));
        if heading && !holds_one {
            continue;
        }
        let Some(found) = state.chains.get(&chain) else {
            continue;
        };
        let indent = indent.saturating_add(u8::try_from(depth).unwrap_or(u8::MAX));
        choices.push(SourceChoice {
            source: Some(source),
            label: found.name.clone(),
            look: RowLook { indent, heading },
        });
    }
}

/// The rows a card shows: the plugin's side inputs, then the sidechains left from inputs it no
/// longer has.
fn sidechain_rows(
    state: &ProjectState,
    device: DeviceId,
    info: Option<&PluginInfo>,
) -> Vec<SidechainRow> {
    let mut edges: Vec<&SidechainEdge> = state
        .routing
        .sidechains
        .iter()
        .filter(|edge| edge.to_device == device)
        .collect();
    edges.sort_by_key(|edge| edge.port);
    // Without the plugin, or a list that says, every sidechain is taken to have its input.
    let Some(inputs) = info.and_then(|info| info.side_inputs.as_ref()) else {
        return edges
            .into_iter()
            .map(|edge| SidechainRow::Input {
                port: edge.port,
                label: "Sidechain".to_owned(),
                edge: Some(edge.clone()),
            })
            .collect();
    };
    let mut rows: Vec<SidechainRow> = inputs
        .iter()
        .map(|input| SidechainRow::Input {
            port: input.port,
            label: if inputs.len() > 1 {
                input.name.clone()
            } else {
                "Sidechain".to_owned()
            },
            edge: edges
                .iter()
                .find(|edge| edge.port == input.port)
                .map(|&edge| edge.clone()),
        })
        .collect();
    let gone = edges
        .iter()
        .filter(|edge| inputs.iter().all(|input| input.port != edge.port));
    rows.extend(gone.map(|edge| SidechainRow::Gone {
        port: edge.port,
        source: sidechain_source_name(state, edge.from),
    }));
    rows
}

/// The edit that picking `source` for an input makes. The tap stays as it is, and a first
/// source is taken before its fader.
fn pick(
    device: DeviceId,
    port: u32,
    edge: Option<&SidechainEdge>,
    source: Option<SidechainSource>,
) -> Message {
    match (source, edge) {
        // An edit that changes nothing would still clear what can be redone.
        (Some(from), Some(edge)) if edge.from == from => Message::CloseMenu,
        (Some(from), _) => set(device, port, from, edge.is_none_or(|edge| edge.pre_fader)),
        (None, Some(_)) => remove(device, port),
        // "None" picked again changes nothing.
        (None, None) => Message::CloseMenu,
    }
}

/// The edit a half of the switch makes.
fn tap(device: DeviceId, edge: &SidechainEdge, pre_fader: bool) -> Message {
    if edge.pre_fader == pre_fader {
        return Message::CloseMenu;
    }
    set(device, edge.port, edge.from, pre_fader)
}

fn set(device: DeviceId, port: u32, from: SidechainSource, pre_fader: bool) -> Message {
    Message::Edit(EditCommand::RoutingSetSidechain {
        to_device: device,
        port,
        from,
        pre_fader,
    })
}

fn remove(device: DeviceId, port: u32) -> Message {
    Message::Edit(EditCommand::RoutingRemoveSidechain {
        to_device: device,
        port,
    })
}

/// `None` for a plugin with no side input and no sidechain.
pub(super) fn view<'a>(
    app: &'a App,
    device: &'a DeviceInstance,
    external: &'a ExternalDevice,
) -> Option<Element<'a, Message>> {
    let state = app.session.as_ref()?.state();
    let info = app.plugin_info(external.format, &external.plugin_id);
    let rows = sidechain_rows(state, device.id, info);
    if rows.is_empty() {
        return None;
    }
    let choices = source_choices(state, device.id);
    let fed = rows
        .iter()
        .any(|row| matches!(row, SidechainRow::Input { edge: Some(_), .. }));
    let mut content = column![].spacing(GAP);
    for found in rows {
        content = match found {
            SidechainRow::Input { port, label, edge } => content.push(input_view(
                state,
                device.id,
                port,
                label,
                edge,
                choices.clone(),
            )),
            SidechainRow::Gone { port, source } => content.push(gone_view(device.id, port, source)),
        };
    }
    if fed {
        content = content.push(theme::small(
            "Some plugins also need their external sidechain switched on.",
        ));
    }
    Some(content.into())
}

/// The row's label, in a column of its own so the controls line up.
fn name<'a>(label: String) -> Element<'a, Message> {
    container(clipped(theme::label(label)))
        .width(layout::SIDECHAIN_LABEL_WIDTH)
        .into()
}

fn input_view<'a>(
    state: &ProjectState,
    device: DeviceId,
    port: u32,
    label: String,
    edge: Option<SidechainEdge>,
    choices: Vec<SourceChoice>,
) -> Element<'a, Message> {
    let source = edge.as_ref().map(|edge| edge.from);
    let selected = choices
        .iter()
        .find(|choice| !choice.look.heading && choice.source == source)
        .cloned();
    let closed = source.map(|source| sidechain_source_name(state, source));
    let tapped = edge.clone();
    let mut picker = dropdown(choices, selected, move |choice| {
        pick(device, port, edge.as_ref(), choice.source)
    })
    .rows(|choice| choice.look)
    .width(Length::Fill);
    if let Some(closed) = closed {
        picker = picker.selected_text(closed);
    }
    let picker = container(picker)
        .padding([0.0, PICKER_INSET])
        .width(Length::Fill)
        .height(layout::CARD_BUTTON_HEIGHT)
        .align_y(Alignment::Center)
        .clip(true)
        .style(theme::card(theme::RAISED, 4.0));
    let mut content = column![row![name(label), picker].align_y(Alignment::Center)].spacing(GAP);
    if let Some(edge) = tapped {
        let half = |label, pre_fader: bool| {
            button(container(theme::body(label)).center(Length::Fill))
                .width(Length::Fill)
                .height(Length::Fill)
                .padding(0)
                .style(theme::flat_button(edge.pre_fader == pre_fader))
                .on_press(tap(device, &edge, pre_fader))
        };
        let switch = container(row![half("Pre-fader", true), half("Post-fader", false)])
            .width(Length::Fill)
            .height(layout::CARD_BUTTON_HEIGHT)
            .style(theme::card(theme::WINDOW, 4.0));
        content = content.push(row![
            Space::new().width(layout::SIDECHAIN_LABEL_WIDTH),
            switch
        ]);
    }
    content.into()
}

fn gone_view<'a>(device: DeviceId, port: u32, source: String) -> Element<'a, Message> {
    let named = row![
        name("Sidechain".to_owned()),
        clipped(theme::body(source).color(theme::TEXT_FAINT)),
    ];
    let notice = text("This plugin no longer has a side input")
        .size(theme::SMALL_SIZE)
        .color(theme::CYCLE)
        .width(Length::Fill);
    let button = button(theme::body("Remove"))
        .padding([3, 8])
        .style(theme::flat_button(true))
        .on_press(remove(device, port));
    let mend = row![notice, button].spacing(GAP).align_y(Alignment::Center);
    column![named, mend].spacing(GAP).into()
}

#[cfg(test)]
mod tests {
    use daw_model::{DeviceCategory, DeviceKind, SideInput, TrackKind};
    use tempfile::TempDir;

    use super::*;
    use crate::app::tests::app_with_project;

    fn send(app: &mut App, message: Message) {
        drop(app.update(message));
    }

    fn state(app: &App) -> &ProjectState {
        app.session.as_ref().unwrap().state()
    }

    fn edit(app: &mut App, command: EditCommand) -> u64 {
        let applied = app.session.as_mut().unwrap().apply(command).unwrap();
        applied.created.unwrap_or_default()
    }

    fn add_track(app: &mut App, name: &str) -> TrackId {
        TrackId::new(edit(
            app,
            EditCommand::TrackAdd {
                name: name.to_owned(),
                output: Default::default(),
                kind: TrackKind::Audio,
            },
        ))
    }

    fn info(inputs: Option<&[(u32, &str)]>) -> PluginInfo {
        let mut info: PluginInfo = serde_json::from_value(serde_json::json!({
            "id": "test.absent", "name": "Absent", "vendor": "", "version": "1",
            "description": "", "role": "effect", "features": [],
            "format": "clap", "bundle_path": "/x.clap", "audio_inputs": [], "audio_outputs": [],
            "receives_midi": false, "has_gui": false, "params": [],
        }))
        .unwrap();
        info.side_inputs = inputs.map(|inputs| {
            let input = |&(port, name): &(u32, &str)| SideInput {
                port,
                name: name.to_owned(),
                channels: 2,
            };
            inputs.iter().map(input).collect()
        });
        info
    }

    fn insert_plugin(app: &mut App, target: DeviceTarget) -> DeviceId {
        let device = ExternalDevice::new(&info(None), DeviceCategory::Effect);
        DeviceId::new(edit(
            app,
            EditCommand::DeviceInsert {
                target,
                index: None,
                name: None,
                device: DeviceKind::External(device),
            },
        ))
    }

    /// The menu as its labels, indented by two spaces a level, headings in brackets.
    fn menu(app: &App, device: DeviceId) -> Vec<String> {
        source_choices(state(app), device)
            .into_iter()
            .map(|choice| {
                let indent = "  ".repeat(usize::from(choice.look.indent));
                if choice.look.heading {
                    format!("{indent}[{}]", choice.label)
                } else {
                    format!("{indent}{}", choice.label)
                }
            })
            .collect()
    }

    /// The tracks of frame C: a group, Kick, Bass, Drums with two chains, Guitar.
    #[test]
    fn the_menu_lists_groups_tracks_and_indented_chains() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let pad = add_track(&mut app, "Pad");
        edit(
            &mut app,
            EditCommand::GroupAdd {
                name: Some("Synths".to_owned()),
                tracks: vec![pad],
            },
        );
        add_track(&mut app, "Kick");
        let bass = add_track(&mut app, "Bass");
        let drums = add_track(&mut app, "Drums");
        add_track(&mut app, "Guitar");
        let container = DeviceId::new(edit(
            &mut app,
            EditCommand::ContainerAdd {
                target: DeviceTarget::Track(drums),
                index: None,
                name: None,
            },
        ));
        edit(
            &mut app,
            EditCommand::ChainAdd {
                container,
                name: Some("Snare".to_owned()),
                part: None,
                device: None,
            },
        );
        let DeviceKind::Container(found) = &state(&app).devices[&container].kind else {
            panic!("a container");
        };
        let (first, snare) = (found.chains[0], found.chains[1]);
        edit(
            &mut app,
            EditCommand::ChainRename {
                chain: first,
                name: "Kick".to_owned(),
            },
        );
        let on_bass = insert_plugin(&mut app, DeviceTarget::Track(bass));
        let on_snare = insert_plugin(&mut app, DeviceTarget::Chain(snare));

        let bass_menu = [
            "None",
            "Synths (group)",
            "Pad",
            "Kick",
            "Drums",
            "  Kick",
            "  Snare",
            "Guitar",
        ];
        assert_eq!(menu(&app, on_bass), bass_menu);
        let snare_menu = [
            "None",
            "Synths (group)",
            "Pad",
            "Kick",
            "Bass",
            "[Drums]",
            "  Kick",
            "Guitar",
        ];
        assert_eq!(menu(&app, on_snare), snare_menu);
    }

    fn edge_of(app: &App) -> Option<SidechainEdge> {
        state(app).routing.sidechains.first().cloned()
    }

    #[test]
    fn picking_a_source_keeps_the_switch() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let [kick, snare, bass] = ["Kick", "Snare", "Bass"].map(|name| add_track(&mut app, name));
        let device = insert_plugin(&mut app, DeviceTarget::Track(bass));
        let [kick, snare] = [kick, snare].map(SidechainSource::Track);

        let message = pick(device, 1, edge_of(&app).as_ref(), Some(kick));
        send(&mut app, message);
        assert!(edge_of(&app).unwrap().pre_fader, "a first source");
        send(&mut app, set(device, 1, kick, false));
        let message = pick(device, 1, edge_of(&app).as_ref(), Some(snare));
        send(&mut app, message);
        let edge = edge_of(&app).unwrap();
        assert_eq!((edge.from, edge.pre_fader), (snare, false));

        // What is chosen already, picked again, is no undo step.
        let again = pick(device, 1, Some(&edge), Some(snare));
        assert!(matches!(again, Message::CloseMenu));
        let half = tap(device, &edge, false);
        assert!(matches!(half, Message::CloseMenu));

        let before = state(&app).clone();
        let message = pick(device, 1, Some(&edge), None);
        send(&mut app, message);
        assert_eq!(edge_of(&app), None);
        send(&mut app, Message::Undo);
        assert_eq!(state(&app), &before, "one undo step");
    }

    #[test]
    fn the_row_follows_the_plugin_list() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let kick = add_track(&mut app, "Kick");
        let bass = add_track(&mut app, "Bass");
        let device = insert_plugin(&mut app, DeviceTarget::Track(bass));
        let rows = |app: &App, info: Option<&PluginInfo>| sidechain_rows(state(app), device, info);
        let input = |port, label: &str, edge| SidechainRow::Input {
            port,
            label: label.to_owned(),
            edge,
        };
        let none = info(Some(&[]));
        let one = info(Some(&[(1, "Key")]));
        let two = info(Some(&[(1, "Open key"), (2, "Close key")]));
        let unscanned = info(None);

        assert_eq!(rows(&app, Some(&none)), []);
        assert_eq!(rows(&app, Some(&unscanned)), []);
        assert_eq!(rows(&app, None), []);
        assert_eq!(rows(&app, Some(&one)), [input(1, "Sidechain", None)]);
        assert_eq!(
            rows(&app, Some(&two)),
            [input(1, "Open key", None), input(2, "Close key", None)]
        );

        send(&mut app, set(device, 1, SidechainSource::Track(kick), true));
        let edge = edge_of(&app);
        let ordinary = [input(1, "Sidechain", edge)];
        assert_eq!(rows(&app, None), ordinary, "not installed");
        assert_eq!(rows(&app, Some(&unscanned)), ordinary, "not scanned yet");
        let gone = SidechainRow::Gone {
            port: 1,
            source: "Kick".to_owned(),
        };
        assert_eq!(rows(&app, Some(&none)), [gone]);
    }

    #[test]
    fn a_renamed_source_shows_its_new_name() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let kick = add_track(&mut app, "Kick");
        let bass = add_track(&mut app, "Bass");
        let device = insert_plugin(&mut app, DeviceTarget::Track(bass));
        let source = SidechainSource::Track(kick);
        send(&mut app, set(device, 1, source, true));

        edit(
            &mut app,
            EditCommand::TrackRename {
                track: kick,
                name: "Thump".to_owned(),
            },
        );

        assert_eq!(sidechain_source_name(state(&app), source), "Thump");
        assert!(menu(&app, device).contains(&"Thump".to_owned()));
    }

    #[test]
    fn one_row_of_knobs_fits_with_a_source_at_the_default_dock_height() {
        // The source, the switch and the two lines of the hint.
        let hint = 2.0 * theme::SMALL_SIZE * 1.3;
        let source = 2.0 * layout::CARD_BUTTON_HEIGHT + hint + 2.0 * GAP;
        // The line with the vendor and "Open UI", then the source, one row of knobs and
        // "+ Pin parameter".
        let editor_line = theme::BODY_SIZE * 1.3 + 6.0;
        let controls = editor_line
            + source
            + layout::KNOB_GROUP_HEIGHT
            + layout::CARD_BUTTON_HEIGHT
            + 3.0 * GAP;
        let footer = layout::CARD_BUTTON_HEIGHT + layout::CARD_PADDING;
        let room = layout::card_height(layout::DEFAULT_DOCK_HEIGHT) - layout::CARD_HEADER_HEIGHT;
        assert!(
            controls + footer + 2.0 * layout::CARD_PADDING <= room,
            "{controls} + {footer} in {room}"
        );
    }
}
