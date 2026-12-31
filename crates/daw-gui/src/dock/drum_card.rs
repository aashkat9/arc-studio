//! The controls of the Drum Kit: sixteen pads of one bank, and the settings of the pad that is
//! selected.

use std::fmt;
use std::path::{Path, PathBuf};

use daw_core::drum_kit_commands;
use daw_core::{SoundGroup, sound_groups};
use daw_model::{
    DRUM_CHOKE_GROUPS, DRUM_FIRST_NOTE, DeviceId, DeviceKind, DrumKit, DrumParam, EditCommand, Pad,
    ParamId, StockDevice,
};
use iced::widget::canvas::Canvas;
use iced::widget::scrollable::{Direction, Scrollbar};
use iced::widget::{Space, button, column, container, mouse_area, row, scrollable, slider, text};
use iced::{Alignment, Color, Element, Length, Padding};

use crate::app::{App, Message};
use crate::library_drag::{DragMessage, DropTarget};
use crate::piano_roll_math::key_name;
use crate::theme::{self, Icon};
use crate::widgets::dropdown::dropdown;
use crate::widgets::waveform::{self, Waveform};

use super::external_card::clipped;
use super::param_dial::param_dial;
use super::piano_roll::first_part;
use super::{DockMessage, DockTab};

/// The pads in one bank, four to a row.
const PADS: i16 = 16;
const COLUMNS: i16 = 4;
/// The banks that hold a note of 0 to 127. Bank 0 starts at [`DRUM_FIRST_NOTE`].
const FIRST_BANK: i8 = -3;
const LAST_BANK: i8 = 5;
/// The velocity a clicked pad plays at.
const CLICK_VELOCITY: u8 = 100;

const PAD_WIDTH: f32 = 64.0;
const PAD_HEIGHT: f32 = 42.0;
const PAD_GAP: f32 = 6.0;
const BAR_HEIGHT: f32 = 20.0;
const DETAIL_GAP: f32 = 3.0;
/// Between the card's padding and its controls, where the outline of a dragged kit goes.
const FRAME_PADDING: f32 = 3.0;
/// The bar and the pads, with the frame and the card's padding.
#[cfg(test)]
pub const BODY_HEIGHT: f32 = BAR_HEIGHT
    + COLUMNS as f32 * (PAD_HEIGHT + PAD_GAP)
    + 2.0 * (FRAME_PADDING + crate::layout::CARD_PADDING);
const WAVEFORM_HEIGHT: f32 = 32.0;
/// What is left of the card for the layers. More of them scroll.
const LAYER_LIST_HEIGHT: f32 = 148.0;

/// What a Drum Kit's card shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PadView {
    /// The note of the selected pad.
    pub selected: u8,
    pub bank: i8,
    /// Whether the selected pad shows its layers, not its sound settings.
    pub layers_tab: bool,
    /// The selected layer of the selected pad, or `None` for the hardest.
    pub layer: Option<usize>,
}

impl Default for PadView {
    fn default() -> Self {
        Self {
            selected: DRUM_FIRST_NOTE,
            bank: 0,
            layers_tab: false,
            layer: None,
        }
    }
}

/// The note of the pad at `index` of `bank`, counting from the bottom left, or `None` for a pad
/// past either end of MIDI's notes.
fn pad_note(bank: i8, index: i16) -> Option<u8> {
    let note = i16::from(DRUM_FIRST_NOTE) + i16::from(bank) * PADS + index;
    u8::try_from(note).ok().filter(|note| *note <= 127)
}

/// "C2–D#3", the notes of a bank.
fn bank_range(bank: i8) -> String {
    let mut notes = (0..PADS).filter_map(|index| pad_note(bank, index));
    let first = notes.next().unwrap_or(0);
    let last = notes.next_back().unwrap_or(first);
    format!("{}–{}", key_name(first), key_name(last))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Choke(u8);

impl fmt::Display for Choke {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            0 => f.write_str("None"),
            group => write!(f, "{group}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct KitChoice {
    name: String,
    folder: PathBuf,
}

impl fmt::Display for KitChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.name)
    }
}

pub fn body<'a>(
    app: &'a App,
    device: DeviceId,
    kit: &'a DrumKit,
    accent: Color,
) -> Element<'a, Message> {
    let view = app.pad_view(device);
    let drag = &app.browser.drag;
    let over = drag.pad_under(device);
    let pads = column![
        bar(app, device, view),
        grid(device, kit, view, accent, over)
    ]
    .spacing(PAD_GAP);
    let detail = match kit.pads.get(&view.selected) {
        Some(pad) => pad_detail(app, device, view, pad, accent),
        None => column![
            theme::body(key_name(view.selected)),
            theme::small("This pad is empty"),
        ]
        .spacing(DETAIL_GAP)
        .into(),
    };
    let body = row![pads, container(detail).width(Length::Fill)].spacing(10);
    // A dragged kit lands anywhere on the card.
    let outline = drag.kit_over_card(device).then_some(theme::TEXT);
    let target = DropTarget::Card(device);
    let framed = container(body)
        .padding(FRAME_PADDING)
        .style(theme::outlined(outline, 6.0));
    mouse_area(framed)
        .on_enter(Message::Drag(DragMessage::Enter(target)))
        .on_exit(Message::Drag(DragMessage::Leave(target)))
        .into()
}

/// "Load kit" and the bank arrows, as wide as the pads.
fn bar<'a>(app: &'a App, device: DeviceId, view: PadView) -> Element<'a, Message> {
    let kits: Vec<KitChoice> = app
        .browser
        .kits()
        .iter()
        .map(|kit| KitChoice {
            name: kit.name.clone(),
            folder: kit.path.clone(),
        })
        .collect();
    let load: Element<'a, Message> = if kits.is_empty() {
        Space::new().into()
    } else {
        dropdown(kits, None::<KitChoice>, move |choice| {
            Message::Dock(DockMessage::LoadKit {
                device,
                folder: choice.folder,
            })
        })
        .placeholder("Load kit")
        .into()
    };
    let arrow = |icon, by: i8| {
        let to = view.bank.saturating_add(by);
        let message = (FIRST_BANK..=LAST_BANK)
            .contains(&to)
            .then_some(Message::Dock(DockMessage::DrumBank { device, bank: to }));
        theme::card_icon_button(icon, theme::flat_button(false), message)
    };
    row![
        load,
        Space::new().width(Length::Fill),
        arrow(Icon::ChevronLeft, -1),
        theme::small(bank_range(view.bank)),
        arrow(Icon::ChevronRight, 1),
    ]
    .spacing(PAD_GAP)
    .align_y(Alignment::Center)
    .width(f32::from(COLUMNS) * (PAD_WIDTH + PAD_GAP) - PAD_GAP)
    .height(BAR_HEIGHT)
    .into()
}

/// The pads of a bank, the lowest note bottom left.
fn grid<'a>(
    device: DeviceId,
    kit: &'a DrumKit,
    view: PadView,
    accent: Color,
    over: Option<u8>,
) -> Element<'a, Message> {
    let mut rows = column![].spacing(PAD_GAP);
    for from_bottom in (0..PADS / COLUMNS).rev() {
        let mut pads = row![].spacing(PAD_GAP);
        for column in 0..COLUMNS {
            let note = pad_note(view.bank, from_bottom * COLUMNS + column);
            pads = pads.push(match note {
                Some(note) => {
                    let pad = kit.pads.get(&note);
                    pad_button(device, note, pad, view, accent, over == Some(note))
                }
                None => Space::new().width(PAD_WIDTH).height(PAD_HEIGHT).into(),
            });
        }
        rows = rows.push(pads);
    }
    rows.into()
}

fn pad_button<'a>(
    device: DeviceId,
    note: u8,
    pad: Option<&'a Pad>,
    view: PadView,
    accent: Color,
    drop_here: bool,
) -> Element<'a, Message> {
    let selected = view.selected == note;
    let (fill, ink) = match (selected, pad) {
        (true, _) => (accent, theme::TEXT_ON_COLOR),
        (false, Some(_)) => (theme::RAISED, theme::TEXT),
        (false, None) => (theme::WINDOW, theme::TEXT_MUTED),
    };
    let name = pad.map_or("", |pad| pad.name.as_str());
    let content = column![
        clipped(text(name).size(theme::LABEL_SIZE).color(ink)),
        Space::new().height(Length::Fill),
        text(key_name(note)).size(theme::SMALL_SIZE).color(ink),
    ];
    let face = container(content)
        .padding([3, 5])
        .width(PAD_WIDTH)
        .height(PAD_HEIGHT)
        .style(theme::filled_outline(
            fill,
            drop_here.then_some(theme::TEXT),
            6.0,
        ));
    let target = DropTarget::Pad { device, note };
    mouse_area(face)
        .on_press(Message::Dock(DockMessage::PadPress { device, note }))
        .on_release(Message::Dock(DockMessage::PadRelease))
        .on_enter(Message::Drag(DragMessage::Enter(target)))
        // Also lets go of a pad that is being heard.
        .on_exit(Message::Drag(DragMessage::Leave(target)))
        .on_right_press(Message::Dock(DockMessage::PadClear { device, note }))
        .into()
}

fn pad_detail<'a>(
    app: &'a App,
    device: DeviceId,
    view: PadView,
    pad: &'a Pad,
    accent: Color,
) -> Element<'a, Message> {
    let tab = |name, layers: bool| {
        button(text(name).size(theme::LABEL_SIZE))
            .padding([2, 8])
            .style(theme::chip(view.layers_tab == layers))
            .on_press(Message::Dock(DockMessage::PadTab { device, layers }))
    };
    let shown = view
        .layer
        .filter(|layer| *layer < pad.layers.len())
        .unwrap_or(pad.layers.len().saturating_sub(1));
    let layer = pad.layers.get(shown);
    let bars = layer
        .and_then(|layer| app.view.peaks.get(&layer.asset))
        .map(|peaks| waveform::bars(peaks));
    let wave = Canvas::new(Waveform {
        peaks: bars.unwrap_or_default().into(),
        played: (pad.start, pad.start + pad.length),
    })
    .width(Length::Fill)
    .height(WAVEFORM_HEIGHT);
    let [before, after] = app.neighbours(pad);
    let step = |icon, by, to: Option<SoundGroup>| {
        let note = view.selected;
        let message = to.map(|_| Message::Dock(DockMessage::PadStep { device, note, by }));
        theme::card_icon_button(icon, theme::flat_button(false), message)
    };
    let top = column![
        row![
            tab("Sound", false),
            tab("Layers", true),
            Space::new().width(Length::Fill),
            step(Icon::ChevronLeft, -1, before),
            step(Icon::ChevronRight, 1, after),
        ]
        .spacing(PAD_GAP)
        .align_y(Alignment::Center),
        wave,
    ]
    .spacing(DETAIL_GAP);
    let rest = if view.layers_tab {
        layer_list(app, device, view.selected, pad, shown)
    } else {
        sound_settings(device, view.selected, pad, accent)
    };
    column![top, rest].spacing(DETAIL_GAP).into()
}

fn sound_settings<'a>(
    device: DeviceId,
    note: u8,
    pad: &'a Pad,
    accent: Color,
) -> Element<'a, Message> {
    let dials = |of: [(&'static str, DrumParam, f32); 3]| {
        of.into_iter().fold(row![], |dials, (name, param, value)| {
            let param = ParamId::Drum { note, param };
            dials.push(param_dial(
                name,
                device,
                param,
                f64::from(value),
                true,
                accent,
            ))
        })
    };
    let level = dials([
        ("Gain", DrumParam::GainDb, pad.gain_db),
        ("Pan", DrumParam::Pan, pad.pan),
        ("Tune", DrumParam::TuneSemitones, pad.tune_semitones),
    ]);
    let shape = dials([
        ("Start", DrumParam::Start, pad.start),
        ("Length", DrumParam::Length, pad.length),
        ("Decay", DrumParam::DecaySeconds, pad.decay_s),
    ]);
    let mode = |name, gate: bool| {
        button(text(name).size(theme::LABEL_SIZE))
            .padding([2, 8])
            .style(theme::chip(pad.gate == gate))
            .on_press(Message::Edit(EditCommand::SetDeviceParam {
                device,
                param: ParamId::Drum {
                    note,
                    param: DrumParam::Gate,
                },
                value: f64::from(u8::from(gate)),
            }))
    };

    let groups: Vec<Choke> = (0..=DRUM_CHOKE_GROUPS).map(Choke).collect();
    let choke = dropdown(groups, Some(Choke(pad.choke)), move |choice| {
        Message::Edit(EditCommand::SetDeviceParam {
            device,
            param: ParamId::Drum {
                note,
                param: DrumParam::Choke,
            },
            value: f64::from(choice.0),
        })
    });

    column![
        column![level, shape].spacing(2),
        row![
            mode("Trigger", false),
            mode("Gate", true),
            Space::new().width(Length::Fill),
            theme::small("Choke"),
            choke
        ]
        .spacing(4)
        .align_y(Alignment::Center),
    ]
    .spacing(DETAIL_GAP)
    .into()
}

/// The pad's layers, hardest on top, each with where it starts. A sound dropped here is added.
fn layer_list<'a>(
    app: &'a App,
    device: DeviceId,
    note: u8,
    pad: &'a Pad,
    shown: usize,
) -> Element<'a, Message> {
    let mut list = column![].spacing(DETAIL_GAP);
    for (index, layer) in pad.layers.iter().enumerate().rev() {
        let range = format!("{}–{}", layer.from, pad.layer_top(index));
        let ink = if index == shown {
            theme::TEXT
        } else {
            theme::TEXT_MUTED
        };
        let label = column![
            clipped(text(layer.file.as_str()).size(theme::LABEL_SIZE).color(ink)),
            text(range).size(theme::SMALL_SIZE).color(ink),
        ];
        let heard = mouse_area(container(label).width(Length::Fill))
            .on_press(Message::Dock(DockMessage::LayerPress {
                device,
                note,
                layer: index,
            }))
            .on_release(Message::Dock(DockMessage::PadRelease))
            .on_exit(Message::Dock(DockMessage::PadRelease));
        let swap = |to: usize| {
            Message::Edit(EditCommand::DrumLayerMove {
                device,
                note,
                layer: index,
                to,
            })
        };
        let louder = (index + 1 < pad.layers.len()).then(|| swap(index + 1));
        let softer = (index > 0).then(|| swap(index - 1));
        let remove =
            (pad.layers.len() > 1).then_some(Message::Edit(EditCommand::DrumLayerRemove {
                device,
                note,
                layer: index,
            }));
        list = list.push(
            row![
                heard,
                theme::card_icon_button(Icon::ChevronUp, theme::flat_button(false), louder),
                theme::card_icon_button(Icon::ChevronDown, theme::flat_button(false), softer),
                theme::card_icon_button(Icon::X, theme::flat_button(false), remove),
            ]
            .align_y(Alignment::Center),
        );
        if index > 0 {
            let split = slider(1..=127, layer.from, move |from| {
                Message::DragEdit(
                    "Velocity split".to_owned(),
                    EditCommand::DrumLayerSplit {
                        device,
                        note,
                        layer: index,
                        from,
                    },
                )
            })
            .on_release(Message::EndGesture)
            .style(theme::thin_slider(theme::RAISED));
            list = list.push(split);
        }
    }
    let target = DropTarget::Layers { device, note };
    let outline = app
        .browser
        .drag
        .over_layers(device, note)
        .then_some(theme::TEXT);
    let list = list
        .push(theme::small("Drop a sound here to add a layer"))
        // Clear of the scrollbar.
        .padding(Padding::ZERO.right(8));
    let thin = Scrollbar::new().width(4).scroller_width(4);
    let list = scrollable(list)
        .direction(Direction::Vertical(thin))
        .height(LAYER_LIST_HEIGHT);
    let framed = container(list)
        .padding(2)
        .style(theme::outlined(outline, 6.0));
    mouse_area(framed)
        .on_enter(Message::Drag(DragMessage::Enter(target)))
        .on_exit(Message::Drag(DragMessage::Leave(target)))
        .into()
}

impl App {
    pub(crate) fn pad_view(&self, device: DeviceId) -> PadView {
        self.view
            .drum_pads
            .get(&device)
            .copied()
            .unwrap_or_default()
    }

    fn drum_kit(&self, device: DeviceId) -> Option<&DrumKit> {
        match &self.session.as_ref()?.state().devices.get(&device)?.kind {
            DeviceKind::Stock(StockDevice::DrumKit(kit)) => Some(kit),
            _ => None,
        }
    }

    /// Plays a pad with the part its own kit plays, whichever the piano roll writes for.
    fn audition_pad(&mut self, device: DeviceId, note: u8, velocity: u8) {
        let Some(state) = self.session.as_ref().map(|session| session.state()) else {
            return;
        };
        let Some(track) = state.track_of_device(device) else {
            return;
        };
        let part = state
            .part_of_device(device)
            .unwrap_or_else(|| first_part(state, track));
        self.audition(track, part, note, velocity);
    }

    fn select_pad(&mut self, device: DeviceId, note: u8) {
        let mut view = self.pad_view(device);
        view.selected = note;
        view.layer = None;
        self.view.drum_pads.insert(device, view);
        self.view.selected_device = Some(device);
    }

    pub(crate) fn show_pad_tab(&mut self, device: DeviceId, layers: bool) {
        let mut view = self.pad_view(device);
        view.layers_tab = layers;
        self.view.drum_pads.insert(device, view);
    }

    /// Selects a layer of the selected pad and plays it, until [`App::release_pad`].
    pub(crate) fn press_layer(&mut self, device: DeviceId, note: u8, layer: usize) {
        let mut view = self.pad_view(device);
        view.layer = Some(layer);
        self.view.drum_pads.insert(device, view);
        let velocity = self
            .drum_kit(device)
            .and_then(|kit| kit.pads.get(&note))
            .map(|pad| pad.layer_top(layer));
        if let Some(velocity) = velocity {
            self.audition_pad(device, note, velocity);
        }
    }

    /// Adds the sound at `path` to the pad as its hardest layer.
    pub(crate) fn add_layer(&mut self, device: DeviceId, note: u8, path: PathBuf) {
        let added = self.apply_edit(EditCommand::DrumLayerAdd {
            device,
            note,
            path,
            from: None,
        });
        if added.is_some() {
            self.select_pad(device, note);
        }
    }

    pub(crate) fn pad_name(&self, device: DeviceId, note: u8) -> Option<String> {
        Some(self.drum_kit(device)?.pads.get(&note)?.name.clone())
    }

    pub(crate) fn swap_pads(&mut self, device: DeviceId, from: u8, to: u8) {
        let swapped = self.apply_edit(EditCommand::DrumPadSwap { device, from, to });
        if swapped.is_some() {
            self.select_pad(device, to);
        }
    }

    /// The drums before and after the pad's sound in its library folder. A sound that is not
    /// in the library, going by its file name, has neither.
    fn neighbours(&self, pad: &Pad) -> [Option<SoundGroup>; 2] {
        let Some(file) = pad.layers.last().map(|layer| layer.file.as_str()) else {
            return [None, None];
        };
        let named = |path: &Path| path.file_name().is_some_and(|name| name == file);
        let folders = self.browser.kits().iter().flat_map(|kit| &kit.categories);
        for folder in folders {
            if !folder.sounds.iter().any(|sound| named(&sound.path)) {
                continue;
            }
            let files: Vec<PathBuf> = folder.sounds.iter().map(|s| s.path.clone()).collect();
            let drums = sound_groups(&files);
            let Some(at) = drums
                .iter()
                .position(|drum| drum.layers.iter().any(|(path, _)| named(path)))
            else {
                break;
            };
            let before = at.checked_sub(1).and_then(|at| drums.get(at).cloned());
            return [before, drums.get(at + 1).cloned()];
        }
        [None, None]
    }

    /// Replaces the pad's sound with the drum before (`by` below 0) or after it, as one undo
    /// step, and plays it through the library's preview. The pad's settings stay.
    pub(crate) fn step_pad(&mut self, device: DeviceId, note: u8, by: i8) {
        let Some(pad) = self.drum_kit(device).and_then(|kit| kit.pads.get(&note)) else {
            return;
        };
        let [before, after] = self.neighbours(pad);
        let Some(drum) = (if by < 0 { before } else { after }) else {
            return;
        };
        let mut layers = drum.layers.into_iter();
        let Some((softest, _)) = layers.next() else {
            return;
        };
        let mut hardest = softest.clone();
        self.begin_gesture("Change pad sound".to_owned());
        if self.gesture.is_none() {
            return;
        }
        self.apply_edit(EditCommand::DrumPadSet {
            device,
            note,
            path: softest,
            name: Some(drum.name),
        });
        for (path, from) in layers {
            hardest.clone_from(&path);
            self.apply_edit(EditCommand::DrumLayerAdd {
                device,
                note,
                path,
                from: Some(from),
            });
        }
        self.end_gesture();
        self.select_pad(device, note);
        self.hear_sound(&hardest);
    }

    /// Selects the pad and plays it, if it holds a sound, until [`App::release_pad`].
    pub(crate) fn press_pad(&mut self, device: DeviceId, note: u8) {
        self.select_pad(device, note);
        let filled = self
            .drum_kit(device)
            .is_some_and(|kit| kit.pads.contains_key(&note));
        if filled {
            self.browser.drag.press_pad(device, note);
        }
        if filled {
            self.audition_pad(device, note, CLICK_VELOCITY);
        }
    }

    pub(crate) fn release_pad(&mut self) {
        self.end_audition();
    }

    pub(crate) fn show_drum_bank(&mut self, device: DeviceId, bank: i8) {
        let mut view = self.pad_view(device);
        view.bank = bank.clamp(FIRST_BANK, LAST_BANK);
        self.view.drum_pads.insert(device, view);
    }

    /// Empties the pad, if it holds a sound. Returns whether it did.
    pub(crate) fn clear_pad(&mut self, device: DeviceId, note: u8) -> bool {
        let filled = self
            .drum_kit(device)
            .is_some_and(|kit| kit.pads.contains_key(&note));
        if filled {
            self.apply_edit(EditCommand::DrumPadClear { device, note });
        }
        filled
    }

    /// Replaces the pads with the kit in `folder`, as one undo step.
    pub(crate) fn load_kit(&mut self, device: DeviceId, folder: &Path) {
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let commands = match drum_kit_commands(session.state(), device, folder) {
            Ok(commands) => commands,
            Err(error) => {
                self.show_error(error.to_string());
                return;
            }
        };
        // Part of a bigger step, such as adding a track with the kit, when one is open.
        let owns_gesture = self.gesture.is_none();
        if owns_gesture {
            self.begin_gesture("Load kit".to_owned());
        }
        if self.gesture.is_none() {
            return;
        }
        for command in commands {
            self.apply_edit(command);
        }
        if owns_gesture {
            self.end_gesture();
        }
    }

    /// The selected pad of the Drum Kit on screen, or `None` when the dock shows none.
    pub(crate) fn shown_pad(&self) -> Option<(DeviceId, u8)> {
        if self.view.dock_tab != DockTab::Devices || self.view.dock_collapsed {
            return None;
        }
        let row = self.device_row()?;
        let device = row
            .cards()
            .map(|(device, _)| device)
            .find(|&device| self.drum_kit(device).is_some())?;
        Some((device, self.pad_view(device).selected))
    }

    /// Puts the sound at `path` on the pad and selects it.
    pub(crate) fn fill_pad(&mut self, device: DeviceId, note: u8, path: PathBuf) {
        let filled = self.apply_edit(EditCommand::DrumPadSet {
            device,
            note,
            path,
            name: None,
        });
        if filled.is_some() {
            self.select_pad(device, note);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_banks_reach_every_note_and_the_first_starts_at_c2() {
        assert_eq!(pad_note(0, 0), Some(36));
        assert_eq!(bank_range(0), "C2–D#3");

        let notes: Vec<u8> = (FIRST_BANK..=LAST_BANK)
            .flat_map(|bank| (0..PADS).filter_map(move |index| pad_note(bank, index)))
            .collect();

        assert_eq!(notes, (0..=127).collect::<Vec<u8>>());
    }
}

#[cfg(test)]
mod app_tests {
    use std::fs;

    use daw_model::{DeviceTarget, OutputTarget, TrackKind};
    use tempfile::TempDir;

    use super::*;
    use crate::app::tests::app_with_project;

    fn state(app: &App) -> &daw_model::ProjectState {
        app.session.as_ref().unwrap().state()
    }

    /// An app with a Drum Kit, and a kit folder of one kick and one snare.
    fn app_with_kit(dir: &TempDir) -> (App, DeviceId, PathBuf) {
        let mut app = app_with_project(dir);
        let folder = dir.path().join("Rusty");
        for (file, seed) in [("Kicks/Kick.wav", 1_i16), ("Snares/Snare.wav", 2)] {
            let path = folder.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let spec = hound::WavSpec {
                channels: 1,
                sample_rate: 48_000,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            };
            let mut writer = hound::WavWriter::create(path, spec).unwrap();
            writer.write_sample(seed * 1_000).unwrap();
            writer.finalize().unwrap();
        }
        let track = app
            .add_track_of(TrackKind::Instrument, "Drums".to_owned())
            .unwrap();
        app.apply_edit(EditCommand::GeneratorReplace {
            target: DeviceTarget::Track(track),
            device: DeviceKind::Stock(StockDevice::DrumKit(DrumKit::default())),
        });
        let device = state(&app).tracks[&track].device_chain[0];
        assert_eq!(state(&app).tracks[&track].output, OutputTarget::Master);
        (app, device, folder)
    }

    fn pads(app: &App, device: DeviceId) -> usize {
        app.drum_kit(device).unwrap().pads.len()
    }

    #[test]
    fn loading_a_kit_is_one_undo_step() {
        let dir = TempDir::new().unwrap();
        let (mut app, device, folder) = app_with_kit(&dir);

        app.load_kit(device, &folder);

        assert_eq!(pads(&app, device), 2);
        assert_eq!(state(&app).devices[&device].name, "Drum Kit · Rusty");
        assert_eq!(app.request_missing_peaks().units(), 2);

        app.undo();

        assert_eq!(pads(&app, device), 0);
        assert_eq!(state(&app).devices[&device].name, "Drum Kit");
    }

    #[test]
    fn a_pressed_pad_is_heard_until_it_is_released_and_an_empty_one_is_silent() {
        let dir = TempDir::new().unwrap();
        let (mut app, device, folder) = app_with_kit(&dir);
        app.load_kit(device, &folder);

        app.press_pad(device, 37);
        assert_eq!(app.view.piano_roll.audition, Some(37));
        assert_eq!(app.pad_view(device).selected, 37);
        app.release_pad();
        assert_eq!(app.view.piano_roll.audition, None);

        app.press_pad(device, 40);
        assert_eq!(app.view.piano_roll.audition, None);
        assert_eq!(app.pad_view(device).selected, 40);
    }

    #[test]
    fn delete_empties_the_selected_pad_and_leaves_the_kit() {
        let dir = TempDir::new().unwrap();
        let (mut app, device, folder) = app_with_kit(&dir);
        app.load_kit(device, &folder);
        app.press_pad(device, 36);
        app.release_pad();

        app.delete_selection();
        assert_eq!(pads(&app, device), 1);
        // The pad is empty now: the key does nothing more, and never removes the generator.
        app.delete_selection();
        assert!(state(&app).devices.contains_key(&device));
        assert_eq!(state(&app).tracks.len(), 1);

        app.undo();
        assert_eq!(pads(&app, device), 2);
    }

    #[test]
    fn a_layer_is_added_on_top_heard_at_its_top_velocity_and_removed_again() {
        let dir = TempDir::new().unwrap();
        let (mut app, device, folder) = app_with_kit(&dir);
        app.load_kit(device, &folder);

        app.add_layer(device, 36, folder.join("Snares/Snare.wav"));
        let layers = |app: &App| app.drum_kit(device).unwrap().pads[&36].layers.len();
        assert_eq!(layers(&app), 2);
        assert_eq!(app.request_missing_peaks().units(), 2);

        app.press_layer(device, 36, 0);
        assert_eq!(app.view.piano_roll.audition, Some(36));
        app.release_pad();

        app.undo();
        assert_eq!(layers(&app), 1);
    }
}
