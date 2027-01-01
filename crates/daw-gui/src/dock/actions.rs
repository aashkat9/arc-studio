//! What the dock does to the project and to the view: choosing what it shows, adding,
//! selecting, moving and reordering devices, and dragging EQ nodes.

use super::InsertAt;
use daw_model::{
    ChainId, DeviceCategory, DeviceId, DeviceKind, DeviceTarget, EditCommand, EqParam, ParamId,
    PartNumber, ProjectState, RuntimeAction, StockDevice, TrackId,
};

use iced::widget::operation::{self, AbsoluteOffset};
use iced::{Point, Task};

use crate::app::{App, Message, window_height};
use crate::context_menu::MenuSubject;
use crate::inspector::{
    chain_list_height, chain_list_id, chain_row_start, chain_rows_height, listed_instruments,
};
use crate::instruments::InstrumentFilter;
use crate::instruments::{self, InstrumentChoice};
use crate::layout;
use crate::prefs::{self, ViewPrefs};
use crate::widgets::effect_slot::SLOT_HEIGHT;

use super::piano_roll::InstrumentPick;
use super::row_layout::Item;
use super::{
    DockMessage, DockTab, GeneratorPicker, PickerPurpose, PluginPopup, device_row_id,
    device_row_scroll, generator_of, rename_device_id, replaceable_generator,
};

/// The device chain of `target`, or `None` when that track no longer exists.
pub(crate) fn chain_of(state: &ProjectState, target: DeviceTarget) -> Option<&[DeviceId]> {
    match target {
        DeviceTarget::Track(track) => state
            .tracks
            .get(&track)
            .map(|found| found.device_chain.as_slice()),
        DeviceTarget::Master => Some(state.master.device_chain.as_slice()),
        DeviceTarget::Group(group) => state
            .groups
            .get(&group)
            .map(|found| found.device_chain.as_slice()),
        DeviceTarget::Chain(chain) => state
            .chains
            .get(&chain)
            .map(|found| found.devices.as_slice()),
    }
}

/// The selected device and where it sits in its own chain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DeviceSlot {
    pub device: DeviceId,
    pub owner: DeviceTarget,
    pub index: usize,
    pub chain_len: usize,
}

/// `None` when no device is selected or the selected one has no card on screen.
pub(crate) fn selected_device_slot(app: &App) -> Option<DeviceSlot> {
    let state = app.session.as_ref()?.state();
    let device = app.view.selected_device?;
    let card = app.device_row()?.card(device)?;
    let Item::Card { owner, index, .. } = card.item else {
        return None;
    };
    Some(DeviceSlot {
        device,
        owner,
        index,
        chain_len: chain_of(state, owner)?.len(),
    })
}

/// The selected devices in chain order: one, or the effects from the selected one to the
/// end of a Shift+click range. The instrument is never part of a range.
pub(crate) fn selected_devices(app: &App) -> Vec<DeviceId> {
    let Some(slot) = selected_device_slot(app) else {
        return Vec::new();
    };
    let range_end = app
        .view
        .device_range
        .filter(|(anchor, _)| *anchor == slot.device)
        .map(|(_, end)| end);
    let shown = app.session.as_ref().and_then(|session| {
        let state = session.state();
        Some((
            generator_of(state, slot.owner),
            chain_of(state, slot.owner)?,
        ))
    });
    let (Some(end), Some((generator, chain))) = (range_end, shown) else {
        return vec![slot.device];
    };
    let end_index = chain.iter().position(|id| *id == end);
    match end_index {
        Some(end_index) if generator != Some(slot.device) && generator != Some(end) => {
            chain[slot.index.min(end_index)..=slot.index.max(end_index)].to_vec()
        }
        _ => vec![slot.device],
    }
}

/// The selected devices that are effects, which alone can be moved, grouped or deleted.
pub(crate) fn selected_effects(app: &App) -> Vec<DeviceId> {
    let Some(state) = app.session.as_ref().map(|session| session.state()) else {
        return Vec::new();
    };
    let mut devices = selected_devices(app);
    devices.retain(|id| {
        state
            .devices
            .get(id)
            .is_some_and(|device| device.category() == DeviceCategory::Effect)
    });
    devices
}

/// A drag of the dock's top edge.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct DockResize {
    /// The pointer's y and the dock's height at the first move.
    pub anchor: Option<(f32, f32)>,
}

/// A device card held by its header.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DeviceDrag {
    pub device: DeviceId,
    /// Where in the card the pointer took hold, known from its first move.
    pub grab_x: Option<f32>,
    /// The pointer's x in the row of cards.
    pub pointer_x: f32,
}

impl DeviceDrag {
    /// How far a card at `left` in the row is moved from there to follow the pointer.
    pub(crate) fn lift(&self, left: f32) -> f32 {
        let Some(grab_x) = self.grab_x else {
            return 0.0;
        };
        self.pointer_x - grab_x - left
    }
}

/// The least scroll from `offset` that shows `start..end` in a `view` that long, or its start
/// when it is longer than the view.
pub(crate) fn scroll_into_view(offset: f32, view: f32, start: f32, end: f32) -> f32 {
    if start < offset || end - start > view {
        return start;
    }
    if end > offset + view {
        return end - view;
    }
    offset
}

/// `offset` held to what a row of `content` width can scroll in a `view` that wide.
pub(crate) fn clamped_scroll(offset: f32, content: f32, view: f32) -> f32 {
    offset.min(content - view).max(0.0)
}

impl App {
    /// Scrolls the card row and the inspector's list so the selected device shows in both.
    pub(crate) fn reveal_selected_device(&mut self) -> Task<Message> {
        let Some(slot) = selected_device_slot(self) else {
            return Task::none();
        };
        let Some(card) = self.device_row().and_then(|row| row.card(slot.device)) else {
            return Task::none();
        };
        let Some(state) = self.session.as_ref().map(|session| session.state()) else {
            return Task::none();
        };
        // The inspector lists the effects of the track's own chain.
        let in_list = Some(slot.owner) == self.view.dock_target;
        let has_generator = generator_of(state, slot.owner).is_some();
        let effects = slot.chain_len - usize::from(has_generator);
        let instruments = match slot.owner {
            DeviceTarget::Track(track) => listed_instruments(state, track).len(),
            DeviceTarget::Master | DeviceTarget::Group(_) | DeviceTarget::Chain(_) => 0,
        };
        // Its place in the scrolling list, under the instruments.
        let row_index = slot
            .index
            .checked_sub(usize::from(has_generator))
            .filter(|_| in_list)
            .map(|index| instruments + index);
        let rows = instruments + effects;

        let mut tasks = Vec::new();
        // Before the window reports its size there is nothing to fit the card into.
        if self.view.window_size.width > 0.0 {
            tasks.push(self.scroll_to_card(card.left, card.right()));
        }
        if let Some(index) = row_index {
            let height = chain_list_height(rows);
            let start = chain_row_start(index);
            let offset = scroll_into_view(
                clamped_scroll(self.view.chain_scroll, chain_rows_height(rows), height),
                height,
                start,
                start + SLOT_HEIGHT,
            );
            self.view.chain_scroll = offset;
            tasks.push(operation::scroll_to(
                chain_list_id(),
                AbsoluteOffset { x: 0.0, y: offset },
            ));
        }
        Task::batch(tasks)
    }

    /// Scrolls the row of cards as little as it takes to show the card at `left..right`.
    fn scroll_to_card(&mut self, left: f32, right: f32) -> Task<Message> {
        // The "+ Layer" tab is part of the instrument it stands beside.
        let tab = self.device_row().and_then(|row| {
            row.items
                .into_iter()
                .find(|placed| matches!(placed.item, Item::LayerTab(_)) && placed.right() == left)
        });
        let left = tab.map_or(left, |tab| tab.left);
        let offset = scroll_into_view(
            device_row_scroll(self),
            self.dock_width(),
            left - layout::DOCK_PADDING,
            right + layout::DOCK_PADDING,
        );
        self.view.row_scroll = offset;
        operation::scroll_to(device_row_id(), AbsoluteOffset { x: offset, y: 0.0 })
    }

    pub(crate) fn dock_message(&mut self, message: DockMessage) -> Task<Message> {
        match message {
            DockMessage::Tab(tab) => {
                self.view.dock_tab = tab;
                self.view.dock_collapsed = false;
                // Bypass, Delete and Move act on the selected device, so it must not stay
                // selected while the Devices tab is hidden.
                if tab != DockTab::Devices {
                    self.view.selected_device = None;
                    self.view.device_range = None;
                }
            }
            DockMessage::Target(DeviceTarget::Group(group)) => self.select_group(group),
            DockMessage::Target(target) => self.view.dock_target = Some(target),
            DockMessage::SelectDevice(device) => self.select_device(device),
            DockMessage::ShowDevice { target, device } => {
                self.view.dock_tab = DockTab::Devices;
                self.view.dock_collapsed = false;
                self.show_target(target);
                if let DeviceTarget::Group(group) = target {
                    self.select_group(group);
                }
                self.select_device(device);
            }
            DockMessage::AddDevice { at, device } => self.add_device(at, device),
            DockMessage::ToggleBypassSelected => self.toggle_selected_bypass(),
            DockMessage::OpenPluginBrowser(at) => {
                return self.open_plugin_popup(PluginPopup::browser(at));
            }
            DockMessage::OpenPinList(device) => {
                return self.open_plugin_popup(PluginPopup::Pins {
                    device,
                    search: String::new(),
                });
            }
            DockMessage::SearchPlugins(text) => {
                if let Some(popup) = self.view.plugin_popup.as_mut() {
                    popup.set_search(text);
                }
            }
            DockMessage::PluginCategoryPicked(category) => {
                if let Some(popup) = self.view.plugin_popup.as_mut() {
                    popup.set_category(category);
                }
            }
            DockMessage::PluginVendorPicked(vendor) => {
                if let Some(popup) = self.view.plugin_popup.as_mut() {
                    popup.set_vendor(vendor);
                }
            }
            DockMessage::PluginStep(by) => return self.step_plugin(by),
            DockMessage::ConfirmPlugin => self.confirm_plugin(),
            DockMessage::ChoosePlugin(format, id) => self.choose_plugin(format, &id),
            DockMessage::ClosePluginPopup => self.view.plugin_popup = None,
            DockMessage::RescanPlugins => return self.rescan_plugins(),
            DockMessage::RetryPlugin(device) => {
                self.run_plugin_action(&RuntimeAction::PluginRetry { device });
            }
            DockMessage::OpenPluginEditor(device) => {
                self.run_plugin_action(&RuntimeAction::PluginOpenGui { device });
            }
            DockMessage::ClosePluginEditor(device) => {
                self.run_plugin_action(&RuntimeAction::PluginCloseGui { device });
            }
            DockMessage::LoadPluginState(device) => return self.choose_state_file(device),
            DockMessage::SavePluginState(device) => return self.choose_state_target(device),
            DockMessage::OpenGeneratorPicker(target) => {
                return self.open_generator_picker(target);
            }
            DockMessage::OpenChain(chain) => {
                self.view.dock_tab = DockTab::Devices;
                self.view.dock_collapsed = false;
                self.show_chain(chain);
            }
            DockMessage::OpenStrip(chain) => self.open_strip(chain),
            DockMessage::ToggleStrip(target) => {
                if !self.view.unfolded_strips.remove(&target) {
                    self.view.unfolded_strips.insert(target);
                }
            }
            DockMessage::ToggleFold(container) => self.toggle_fold(container),
            DockMessage::SetSplitView(container, split) => self.set_split_view(container, split),
            DockMessage::OpenChip(chain, device) => self.open_chip(chain, device),
            DockMessage::ChainRowEnter(chain) => self.view.hovered_chain_row = Some(chain),
            DockMessage::GapEnter(owner, index) => self.view.hovered_gap = Some((owner, index)),
            DockMessage::GapExit(owner, index) => {
                // The next gap may report the pointer before this one reports losing it.
                if self.view.hovered_gap == Some((owner, index)) {
                    self.view.hovered_gap = None;
                }
            }
            // Only forgets the row itself: the next one may have been entered first.
            DockMessage::ChainRowExit(chain) => {
                if self.view.hovered_chain_row == Some(chain) {
                    self.view.hovered_chain_row = None;
                }
            }
            DockMessage::AddChain(container) => self.add_chain_to(container, None),
            DockMessage::AddLayer(container) => {
                let track = self
                    .session
                    .as_ref()
                    .and_then(|session| session.state().track_of_device(container));
                if let Some(track) = track {
                    return self.open_picker(track, PickerPurpose::LayerIn(container));
                }
            }
            DockMessage::SlotMenu(at) => self.open_slot_menu(at),
            DockMessage::MoveChain { chain, by } => self.move_chain(chain, by),
            DockMessage::RemoveChain(chain) => {
                self.release_piano_roll();
                self.apply_edit(EditCommand::ChainRemove { chain });
            }
            DockMessage::LayerChain(chain) => {
                let found = self.session.as_ref().and_then(|session| {
                    let state = session.state();
                    let part = state.chains.get(&chain)?.part?;
                    let track = state.track_of_device(state.container_of(chain)?)?;
                    Some((track, part))
                });
                if let Some((track, part)) = found {
                    return self.open_picker(track, PickerPurpose::Layer(part));
                }
            }
            DockMessage::StopLayering(chain) => {
                self.release_piano_roll();
                self.apply_edit(EditCommand::ChainSetPart { chain, part: None });
                self.show_chain(chain);
            }
            DockMessage::SearchGenerators(search) => return self.search_generators(search),
            DockMessage::ChooseGenerator(choice) => self.choose_generator(&choice),
            DockMessage::ConfirmGenerator => self.confirm_generator(),
            DockMessage::CloseGeneratorPicker => self.view.generator_picker = None,
            DockMessage::RowScrolled(offset) => self.view.row_scroll = offset,
            DockMessage::ChainScrolled(offset) => self.view.chain_scroll = offset,
            DockMessage::PanBy(by) => {
                self.view.panning_devices = true;
                return self.scroll_device_row(by);
            }
            DockMessage::ScrollRow(by) => return self.scroll_device_row(by),
            DockMessage::PanEnded => self.view.panning_devices = false,
            DockMessage::ResizeHover(hovered) => self.view.resize_hover = hovered,
            // A new press replaces a drag whose release was lost.
            DockMessage::ResizeStart => self.view.dock_resize = Some(DockResize::default()),
            DockMessage::ResizeTo(y) => self.resize_dock_to(y),
            DockMessage::ResizeEnd => {
                if self.view.dock_resize.take().is_some() {
                    self.save_view_prefs();
                }
            }
            DockMessage::ResizeReset => {
                self.view.dock_resize = None;
                self.view.dock_height = layout::DEFAULT_DOCK_HEIGHT;
                self.save_view_prefs();
            }
            DockMessage::MoveSelected(step) => self.move_selected_device(step),
            DockMessage::PadPress { device, note } => self.press_pad(device, note),
            DockMessage::PadRelease => self.release_pad(),
            DockMessage::PadStep { device, note, by } => self.step_pad(device, note, by),
            DockMessage::PadTab { device, layers } => self.show_pad_tab(device, layers),
            DockMessage::LayerPress {
                device,
                note,
                layer,
            } => self.press_layer(device, note, layer),
            DockMessage::PadClear { device, note } => {
                self.clear_pad(device, note);
            }
            DockMessage::DrumBank { device, bank } => self.show_drum_bank(device, bank),
            DockMessage::LoadKit { device, folder } => self.load_kit(device, &folder),
            DockMessage::SelectBand { device, band } => {
                self.view.eq_bands.insert(device, band);
                self.select_device(device);
            }
            DockMessage::MoveBand {
                device,
                band,
                freq_hz,
                gain_db,
            } => self.move_eq_band(device, band, freq_hz, gain_db),
            DockMessage::ExtendRange(device) => self.extend_device_range(device),
            DockMessage::CardMenu { device, at } => self.open_card_menu(device, at),
            DockMessage::DeleteSelected => self.delete_selected_devices(),
            DockMessage::GroupSelected => self.group_selected_devices(),
            DockMessage::InsertContainer => self.insert_container(),
            DockMessage::AddContainer(at) => self.add_container(at),
            DockMessage::UnwrapSelected => self.unwrap_selected_container(),
            DockMessage::AddFirstLayer(track) => {
                return self.open_picker(track, PickerPurpose::Layer(PartNumber::FIRST));
            }
            DockMessage::SetMixerView(container, mixer) => {
                if mixer {
                    self.view.folded_containers.remove(&container);
                    self.view.mixer_containers.insert(container);
                } else {
                    self.view.mixer_containers.remove(&container);
                }
            }
            DockMessage::AddInstrument(track) => {
                return self.open_picker(track, PickerPurpose::Add);
            }
            DockMessage::ReorderStart(device) => {
                self.select_device(device);
                self.view.hovered_chain_row = None;
                self.view.device_drag = Some(DeviceDrag {
                    device,
                    grab_x: None,
                    pointer_x: 0.0,
                });
            }
            DockMessage::ReorderMove(x) => self.reorder_device_to(x),
            DockMessage::ReorderEnd => self.end_device_reorder(),
            DockMessage::ToggleCollapsed => self.view.dock_collapsed = !self.view.dock_collapsed,
            DockMessage::RenameStart(device) => return self.start_device_rename(device),
            DockMessage::RenameChanged(text) => {
                if let Some((_, current)) = self.view.renaming_device.as_mut() {
                    *current = text;
                }
            }
            DockMessage::RenameCommit => self.commit_device_rename(),
        }
        Task::none()
    }

    fn start_device_rename(&mut self, device: DeviceId) -> Task<Message> {
        let Some(session) = self.session.as_ref() else {
            return Task::none();
        };
        let Some(found) = session.state().devices.get(&device) else {
            return Task::none();
        };
        self.view.renaming_device = Some((device, found.name.clone()));
        operation::focus(rename_device_id())
    }

    /// An empty name keeps the field open with a message; an unchanged one is not an edit.
    fn commit_device_rename(&mut self) {
        let Some((device, text)) = self.view.renaming_device.clone() else {
            return;
        };
        let name = text.trim().to_owned();
        if name.is_empty() {
            self.show_error("A device needs a name.");
            return;
        }
        self.view.renaming_device = None;
        let unchanged = self
            .session
            .as_ref()
            .and_then(|session| session.state().devices.get(&device))
            .is_none_or(|found| found.name == name);
        if !unchanged {
            self.apply_edit(EditCommand::DeviceRename { device, name });
        }
    }

    /// Selects `track` and makes the dock show its chain. Whatever device was selected is not
    /// in that chain, so it is let go. The Editor gives way to the Devices tab; the Mixer
    /// shows every track, so it stays open.
    pub(crate) fn select_track(&mut self, track: TrackId) {
        if self.view.dock_tab == DockTab::Editor {
            self.view.dock_tab = DockTab::Devices;
        }
        self.view.selected_track = Some(track);
        self.view.selected_tracks.clear();
        self.view.select_anchor = Some(track);
        self.view.selected_group = None;
        self.view.selected_sub_track = None;
        self.view.selected_placements.clear();
        self.view.dock_target = Some(DeviceTarget::Track(track));
        self.view.selected_device = None;
    }

    /// Opens the picker over the card of `target`'s generator, bringing that card into view.
    fn open_generator_picker(&mut self, target: DeviceTarget) -> Task<Message> {
        let found = self.session.as_ref().and_then(|session| {
            let state = session.state();
            let generator = replaceable_generator(state, target)?;
            Some((generator, state.track_of_device(generator)?))
        });
        let Some((generator, track)) = found else {
            return Task::none();
        };
        self.view.dock_tab = DockTab::Devices;
        self.view.dock_collapsed = false;
        match target {
            DeviceTarget::Chain(chain) => self.show_chain(chain),
            DeviceTarget::Track(_) | DeviceTarget::Master | DeviceTarget::Group(_) => {
                self.view.dock_target = Some(target);
            }
        }
        let scroll = match self.device_row().and_then(|row| row.card(generator)) {
            Some(card) => self.scroll_to_card(card.left, card.right()),
            None => Task::none(),
        };
        Task::batch([
            scroll,
            self.open_picker(track, PickerPurpose::Change(target)),
        ])
    }

    /// Opens the picker over whichever tab is showing.
    pub(crate) fn open_picker(&mut self, track: TrackId, purpose: PickerPurpose) -> Task<Message> {
        let choice = match purpose {
            PickerPurpose::Change(target) => self.generator_in_use(target),
            PickerPurpose::Add
            | PickerPurpose::Layer(_)
            | PickerPurpose::LayerIn(_)
            | PickerPurpose::ForPart(_) => None,
        }
        .unwrap_or_default();
        let (rows, _) = instruments::rows(&self.plugin_catalog, "", InstrumentFilter::All);
        let follow = instruments::follow(&rows, &choice);
        self.view.generator_picker = Some(GeneratorPicker {
            track,
            purpose,
            choice,
            search: String::new(),
        });
        Task::batch([operation::focus(instruments::search_id()), follow])
    }

    fn generator_in_use(&self, target: DeviceTarget) -> Option<InstrumentChoice> {
        let state = self.session.as_ref()?.state();
        let id = generator_of(state, target)?;
        instruments::choice_of(&state.devices.get(&id)?.kind)
    }

    fn search_generators(&mut self, search: String) -> Task<Message> {
        let Some(picker) = self.view.generator_picker.as_mut() else {
            return Task::none();
        };
        picker.search = search;
        let (rows, _) =
            instruments::rows(&self.plugin_catalog, &picker.search, InstrumentFilter::All);
        picker.choice = instruments::keep(&rows, picker.choice.clone());
        instruments::follow(&rows, &picker.choice)
    }

    /// Moves the picker's pick up or down its list.
    pub(crate) fn step_generator(&mut self, by: isize) -> Task<Message> {
        let Some(picker) = self.view.generator_picker.as_mut() else {
            return Task::none();
        };
        let (rows, _) =
            instruments::rows(&self.plugin_catalog, &picker.search, InstrumentFilter::All);
        picker.choice = instruments::step(&rows, picker.choice.clone(), by);
        instruments::follow(&rows, &picker.choice)
    }

    fn confirm_generator(&mut self) {
        let Some(picker) = &self.view.generator_picker else {
            return;
        };
        let (rows, _) =
            instruments::rows(&self.plugin_catalog, &picker.search, InstrumentFilter::All);
        if instruments::is_listed(&rows, &picker.choice) {
            self.choose_generator(&picker.choice.clone());
        }
    }

    /// Closes the picker, and does what it was opened for. Changing to the instrument in use
    /// does nothing.
    fn choose_generator(&mut self, choice: &InstrumentChoice) {
        let Some(picker) = self.view.generator_picker.take() else {
            return;
        };
        if let PickerPurpose::Change(target) = picker.purpose
            && self.generator_in_use(target).as_ref() == Some(choice)
        {
            return;
        }
        let Some(device) = instruments::device(choice, &self.plugin_catalog) else {
            return;
        };
        match picker.purpose {
            PickerPurpose::Change(DeviceTarget::Chain(chain)) => {
                self.replace_chain_generator(chain, device);
            }
            PickerPurpose::Change(_) => self.replace_generator(picker.track, device),
            PickerPurpose::Add => self.add_instrument(picker.track, None, device),
            PickerPurpose::Layer(part) | PickerPurpose::ForPart(part) => {
                self.add_instrument(picker.track, Some(part), device);
            }
            PickerPurpose::LayerIn(container) => self.add_chain_to(container, Some(device)),
        }
    }

    /// Swaps a chain's instrument. A chain still named after the old one takes the new name,
    /// in the same undo step.
    fn replace_chain_generator(&mut self, chain: ChainId, device: DeviceKind) {
        let Some(state) = self.session.as_ref().map(|session| session.state()) else {
            return;
        };
        let target = DeviceTarget::Chain(chain);
        let Some(old) = generator_of(state, target) else {
            return;
        };
        let named_after_it = state
            .chains
            .get(&chain)
            .zip(state.devices.get(&old))
            .is_some_and(|(chain, device)| chain.name == device.name);
        self.begin_gesture("Change instrument".to_owned());
        if self.gesture.is_none() {
            return;
        }
        self.apply_edit(EditCommand::GeneratorReplace { target, device });
        let new_name = self.session.as_ref().and_then(|session| {
            let id = generator_of(session.state(), target)?;
            Some(session.state().devices.get(&id)?.name.clone())
        });
        if named_after_it && let Some(name) = new_name {
            self.apply_edit(EditCommand::ChainRename { chain, name });
        }
        self.end_gesture();
    }

    pub(crate) fn replace_generator(&mut self, track: TrackId, device: DeviceKind) {
        let applied = self.apply_edit(EditCommand::GeneratorReplace {
            target: DeviceTarget::Track(track),
            device,
        });
        // From the Editor tab the new card is off screen, and Delete must not reach it.
        if self.view.dock_tab != DockTab::Editor
            && let Some(created) = applied.and_then(|applied| applied.created)
        {
            self.view.selected_device = Some(DeviceId::new(created));
        }
    }

    /// Adds `device` to a chain and shows and selects it.
    fn add_device(&mut self, InsertAt { target, index }: InsertAt, device: StockDevice) {
        let applied = self.apply_edit(EditCommand::DeviceInsert {
            target,
            index,
            name: None,
            device: DeviceKind::Stock(device),
        });
        let Some(created) = applied.and_then(|applied| applied.created) else {
            return;
        };
        self.view.dock_tab = DockTab::Devices;
        self.show_target(target);
        self.view.selected_device = Some(DeviceId::new(created));
    }

    /// Selects `device` alone.
    fn select_device(&mut self, device: DeviceId) {
        self.view.selected_device = Some(device);
        self.view.device_range = None;
    }

    /// Makes the dock show the devices of `target`.
    fn show_target(&mut self, target: DeviceTarget) {
        match target {
            DeviceTarget::Chain(chain) => self.show_chain(chain),
            DeviceTarget::Track(_) | DeviceTarget::Master | DeviceTarget::Group(_) => {
                self.view.dock_target = Some(target);
            }
        }
    }

    /// Opens `chain` and every container around it, on the track or master it is on. The
    /// piano roll then writes for its instrument, and All stays as it was.
    pub(crate) fn show_chain(&mut self, mut chain: ChainId) {
        loop {
            let Some(state) = self.session.as_ref().map(|session| session.state()) else {
                return;
            };
            let Some(container) = state.container_of(chain) else {
                return;
            };
            let Some(owner) = state.chain_owner(container) else {
                return;
            };
            let part = state.chains.get(&chain).and_then(|found| found.part);
            let own_track = match owner {
                DeviceTarget::Track(track) if generator_of(state, owner) == Some(container) => {
                    Some(track)
                }
                _ => None,
            };
            self.view.open_chains.insert(container, chain);
            self.view.folded_containers.remove(&container);
            if let (Some(track), Some(part)) = (own_track, part) {
                let all = self.instrument_pick(track).all;
                self.choose_instrument(track, InstrumentPick { part, all });
            }
            match owner {
                DeviceTarget::Chain(around) => chain = around,
                DeviceTarget::Track(_) | DeviceTarget::Master | DeviceTarget::Group(_) => {
                    self.view.dock_target = Some(owner);
                    return;
                }
            }
        }
    }

    /// Selects the chain's track and shows the chain in the Devices tab.
    fn open_strip(&mut self, chain: ChainId) {
        let track = self.session.as_ref().and_then(|session| {
            let state = session.state();
            state.track_of_device(state.container_of(chain)?)
        });
        if let Some(track) = track {
            self.select_track(track);
        }
        self.view.dock_tab = DockTab::Devices;
        self.view.dock_collapsed = false;
        self.view.selected_device = None;
        self.show_chain(chain);
    }

    /// Adds a chain to `container`, with `device` in it, and opens it.
    fn add_chain_to(&mut self, container: DeviceId, device: Option<DeviceKind>) {
        let applied = self.apply_edit(EditCommand::ChainAdd {
            container,
            name: None,
            part: None,
            device,
        });
        if let Some(created) = applied.and_then(|applied| applied.created) {
            self.show_chain(ChainId::new(created));
        }
    }

    fn move_chain(&mut self, chain: ChainId, by: isize) {
        let index = self.session.as_ref().and_then(|session| {
            let state = session.state();
            let device = state.devices.get(&state.container_of(chain)?)?;
            let DeviceKind::Container(found) = &device.kind else {
                return None;
            };
            let at = found.chains.iter().position(|id| *id == chain)?;
            at.checked_add_signed(by)
                .filter(|index| *index < found.chains.len())
        });
        if let Some(index) = index {
            self.release_piano_roll();
            self.apply_edit(EditCommand::ChainMove { chain, index });
        }
    }

    /// Folding never leaves a device selected inside, where Delete would reach it unseen.
    fn toggle_fold(&mut self, container: DeviceId) {
        if self.view.folded_containers.remove(&container) {
            return;
        }
        self.view.folded_containers.insert(container);
        self.select_container_if_hidden(container);
    }

    fn set_split_view(&mut self, container: DeviceId, split: bool) {
        if split {
            self.view.folded_containers.remove(&container);
            self.view.split_containers.insert(container);
            self.select_container_if_hidden(container);
        } else {
            self.view.split_containers.remove(&container);
        }
    }

    /// Selects `container` when the selected device has no card inside it any more.
    fn select_container_if_hidden(&mut self, container: DeviceId) {
        let hidden = self.view.selected_device.is_some_and(|device| {
            let row = self.device_row();
            device != container && row.is_some_and(|row| row.card(device).is_none())
        });
        if hidden {
            self.select_device(container);
        }
    }

    fn open_slot_menu(&mut self, at: InsertAt) {
        let placed = self.device_row().and_then(|row| {
            row.items.iter().copied().find(|placed| match placed.item {
                Item::Gap { owner, index, .. } => owner == at.target && Some(index) == at.index,
                Item::Slot(chain) => at.index.is_none() && at.target == DeviceTarget::Chain(chain),
                Item::Card { .. } | Item::LayerTab(_) => false,
            })
        });
        // A split view has no row items for its chains: the menu opens under the container.
        let left = placed.map(|placed| placed.left).or_else(|| {
            let DeviceTarget::Chain(chain) = at.target else {
                return None;
            };
            let container = self.session.as_ref()?.state().container_of(chain)?;
            Some(self.device_row()?.card(container)?.left)
        });
        if let Some(left) = left {
            let point = self.under_header_at(left);
            self.open_context_menu(MenuSubject::AddTo(at), point);
        }
    }

    /// A range stays within one chain; in another the card is selected alone.
    fn extend_device_range(&mut self, device: DeviceId) {
        let owner = |id| {
            let session = self.session.as_ref()?;
            session.state().chain_owner(id)
        };
        let same_chain = self
            .view
            .selected_device
            .is_some_and(|anchor| owner(anchor) == owner(device));
        match selected_effects(self).first().filter(|_| same_chain) {
            Some(_) => {
                if let Some(anchor) = self.view.selected_device {
                    self.view.device_range = Some((anchor, device));
                }
                // An instrument is no end for a range, so clicking one selects it.
                if !selected_devices(self).contains(&device) {
                    self.select_device(device);
                }
            }
            None => self.select_device(device),
        }
    }

    /// A card outside the selection is selected alone first, so the menu is about what is lit.
    fn open_card_menu(&mut self, device: DeviceId, at: Option<Point>) {
        // A right-click on a chain's row is about that chain.
        let row_of_card = self.view.hovered_chain_row.filter(|&chain| {
            let state = self.session.as_ref().map(|session| session.state());
            state.and_then(|state| state.container_of(chain)) == Some(device)
        });
        if let (Some(chain), Some(at)) = (row_of_card, at) {
            self.open_context_menu(MenuSubject::Chain(chain), at);
            return;
        }
        if !selected_devices(self).contains(&device) {
            self.select_device(device);
        }
        let Some(at) = at.or_else(|| self.under_card_header(device)) else {
            return;
        };
        self.open_context_menu(MenuSubject::Device(device), at);
    }

    /// The point under the right end of `device`'s header, for a menu its button opens.
    fn under_card_header(&self, device: DeviceId) -> Option<Point> {
        let row = self.device_row()?;
        // An open effect container's menu button is on the strip at the end of its frame.
        let strip = row.frames.iter().find_map(|frame| {
            (frame.container == device && frame.head.is_some()).then_some(frame.right)
        });
        let right = strip.or_else(|| row.card(device).map(|card| card.right()))?;
        Some(self.under_header_at(right - layout::MENU_WIDTH))
    }

    /// The point in the window just under the cards' headers, at `x` in the row.
    fn under_header_at(&self, x: f32) -> Point {
        let x = self.browser_width() + x - device_row_scroll(self);
        let dock_top = window_height(self) - self.dock_height();
        let y = dock_top + layout::DOCK_PADDING + layout::CARD_HEADER_HEIGHT;
        Point::new(x.max(0.0), y)
    }

    fn toggle_selected_bypass(&mut self) {
        let devices = selected_devices(self);
        let Some(state) = self.session.as_ref().map(|session| session.state()) else {
            return;
        };
        let all_off = devices
            .iter()
            .filter_map(|id| state.devices.get(id))
            .all(|device| device.bypassed);
        let commands = devices
            .into_iter()
            .map(|device| EditCommand::DeviceSetBypass {
                device,
                bypassed: !all_off,
            })
            .collect();
        self.apply_as_one_step("Bypass devices", commands);
    }

    pub(crate) fn delete_selected_devices(&mut self) {
        let commands = selected_effects(self)
            .into_iter()
            .map(|device| EditCommand::DeviceRemove { device })
            .collect();
        self.apply_as_one_step("Delete devices", commands);
    }

    fn group_selected_devices(&mut self) {
        let devices = selected_effects(self);
        if devices.is_empty() {
            return;
        }
        let applied = self.apply_edit(EditCommand::DeviceWrap {
            devices,
            name: None,
        });
        if let Some(created) = applied.and_then(|applied| applied.created) {
            self.select_device(DeviceId::new(created));
        }
    }

    fn insert_container(&mut self) {
        let Some(slot) = selected_device_slot(self) else {
            return;
        };
        let target = slot.owner;
        let Some(state) = self.session.as_ref().map(|session| session.state()) else {
            return;
        };
        let last = selected_effects(self).last().copied();
        let index = chain_of(state, target)
            .zip(last)
            .and_then(|(chain, last)| chain.iter().position(|id| *id == last));
        if let Some(index) = index {
            let index = Some(index + 1);
            self.add_container(InsertAt { target, index });
        }
    }

    fn add_container(&mut self, InsertAt { target, index }: InsertAt) {
        let applied = self.apply_edit(EditCommand::ContainerAdd {
            target,
            index,
            name: None,
        });
        if let Some(created) = applied.and_then(|applied| applied.created) {
            self.show_target(target);
            self.select_device(DeviceId::new(created));
        }
    }

    fn unwrap_selected_container(&mut self) {
        let Some(container) = self.view.selected_device else {
            return;
        };
        let Some(state) = self.session.as_ref().map(|session| session.state()) else {
            return;
        };
        let Some(DeviceKind::Container(found)) =
            state.devices.get(&container).map(|device| &device.kind)
        else {
            return;
        };
        let mixer_lost = found
            .chains
            .iter()
            .filter_map(|id| state.chains.get(id))
            .any(|chain| !chain.has_default_mixer());
        let applied = self.apply_edit(EditCommand::ContainerUnwrap { container });
        if applied.is_some() && mixer_lost {
            self.add_status("The chain's fader, pan and mute were dropped.");
        }
    }

    fn move_selected_device(&mut self, step: isize) {
        let Some(slot) = selected_device_slot(self) else {
            return;
        };
        let Some(index) = slot
            .index
            .checked_add_signed(step)
            .filter(|index| *index < slot.chain_len)
        else {
            return;
        };
        self.apply_edit(EditCommand::DeviceMove {
            device: slot.device,
            index,
            target: None,
        });
    }

    fn move_eq_band(&mut self, device: DeviceId, band: u8, freq_hz: f32, gain_db: Option<f32>) {
        let set = |param: EqParam, value: f32| EditCommand::SetDeviceParam {
            device,
            param: ParamId::Eq { band, param },
            value: f64::from(value),
        };
        self.drag_edit("Move EQ band".to_owned(), set(EqParam::FreqHz, freq_hz));
        if let Some(gain_db) = gain_db {
            self.apply_live_edit(set(EqParam::GainDb, gain_db));
        }
    }

    /// The first move sets the anchor, so the edge does not jump to the pointer.
    fn resize_dock_to(&mut self, pointer_y: f32) {
        let height = self.dock_height();
        let Some(resize) = self.view.dock_resize.as_mut() else {
            return;
        };
        let Some(anchor) = resize.anchor else {
            resize.anchor = Some((pointer_y, height));
            return;
        };
        let (anchor_y, anchor_height) = anchor;
        self.view.dock_height = anchor_height + anchor_y - pointer_y;
        self.view.dock_height = self.dock_height();
    }

    pub(crate) fn save_view_prefs(&mut self) {
        let Some(file) = &self.view_prefs_file else {
            return;
        };
        let prefs = ViewPrefs {
            dock_height: self.view.dock_height,
            browser_open: self.browser.open,
            preview_on: self.browser.preview_on,
            preview_volume_db: self.browser.volume_db,
            browser_width: self.browser.width,
            instrument_list_narrow: self.view.instrument_list.narrow,
        };
        if let Err(error) = prefs::save_to(file, &prefs) {
            self.show_error(error);
        }
    }

    fn scroll_device_row(&mut self, by: f32) -> Task<Message> {
        self.view.row_scroll = (device_row_scroll(self) + by).max(0.0);
        operation::scroll_by(device_row_id(), AbsoluteOffset { x: by, y: 0.0 })
    }

    /// Follows the pointer with the dragged card; nothing moves in the chain until release.
    fn reorder_device_to(&mut self, window_x: f32) {
        let pointer_x = window_x - self.browser_width() + device_row_scroll(self);
        let Some(row) = self.device_row() else {
            return;
        };
        let Some(drag) = self.view.device_drag.as_mut() else {
            return;
        };
        let Some(card) = row.card(drag.device) else {
            return;
        };
        drag.pointer_x = pointer_x;
        drag.grab_x.get_or_insert(pointer_x - card.left);
    }

    /// Where the dragged card would go: the end of the chain whose row is under the pointer,
    /// or the place in the row of cards. `None` until the pointer has moved.
    pub(crate) fn drag_landing(&self) -> Option<(DeviceTarget, usize)> {
        let drag = self.view.device_drag.filter(|drag| drag.grab_x.is_some())?;
        let state = self.session.as_ref()?.state();
        let target = self.view.dock_target?;
        let row = self.device_row()?;
        if let Some(chain) = self.view.hovered_chain_row
            && let Some(devices) = chain_of(state, DeviceTarget::Chain(chain))
            && !is_within(state, chain, drag.device)
        {
            let others = devices.iter().filter(|id| **id != drag.device).count();
            return Some((DeviceTarget::Chain(chain), others));
        }
        Some(row.landing(state, target, drag.device, drag.pointer_x))
    }

    pub(crate) fn end_device_reorder(&mut self) {
        let landing = self.drag_landing();
        let from = self.view.device_drag.and_then(|drag| {
            let state = self.session.as_ref()?.state();
            let owner = state.chain_owner(drag.device)?;
            let index = chain_of(state, owner)?
                .iter()
                .position(|id| *id == drag.device)?;
            Some((drag.device, owner, index))
        });
        self.view.device_drag = None;
        let (Some((owner, index)), Some((device, from_owner, from_index))) = (landing, from) else {
            return;
        };
        if owner != from_owner || index != from_index {
            self.apply_edit(EditCommand::DeviceMove {
                device,
                index,
                target: (owner != from_owner).then_some(owner),
            });
        }
    }
}

/// Whether `chain` is inside `device`, so `device` cannot be moved into it.
fn is_within(state: &ProjectState, chain: ChainId, device: DeviceId) -> bool {
    let mut container = state.container_of(chain);
    while let Some(found) = container {
        if found == device {
            return true;
        }
        container = match state.chain_owner(found) {
            Some(DeviceTarget::Chain(around)) => state.container_of(around),
            Some(DeviceTarget::Track(_) | DeviceTarget::Master | DeviceTarget::Group(_)) | None => {
                None
            }
        };
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrolling_moves_only_as_far_as_the_item_needs() {
        assert_eq!(scroll_into_view(100.0, 200.0, 40.0, 80.0), 40.0);
        assert_eq!(scroll_into_view(100.0, 200.0, 150.0, 190.0), 100.0);
        assert_eq!(scroll_into_view(100.0, 200.0, 400.0, 440.0), 240.0);
        assert_eq!(scroll_into_view(0.0, 200.0, 50.0, 450.0), 50.0);
    }

    #[test]
    fn a_stale_scroll_offset_is_clamped_to_the_row() {
        assert_eq!(clamped_scroll(400.0, 900.0, 1_440.0), 0.0);
        assert_eq!(clamped_scroll(400.0, 1_700.0, 1_440.0), 260.0);
        assert_eq!(clamped_scroll(100.0, 1_700.0, 1_440.0), 100.0);
    }
}

#[cfg(test)]
mod card_tests {
    use daw_model::{Chain, GainParams, PPQN, TrackKind};
    use tempfile::TempDir;

    use super::*;
    use crate::app::tests::{add_chain, app_with_project, edit, wrap};
    use crate::context_menu::MenuSubject;
    use crate::dock::piano_roll::instruments::{InstrumentMessage, RenameTarget};
    use crate::menus::{self, Entry};

    fn send(app: &mut App, message: DockMessage) {
        drop(app.update(Message::Dock(message)));
    }

    fn state(app: &App) -> &ProjectState {
        app.session.as_ref().unwrap().state()
    }

    /// An instrument track with the instrument and three gains, shown in the dock.
    fn setup(dir: &TempDir) -> (App, DeviceTarget, Vec<DeviceId>) {
        let mut app = app_with_project(dir);
        drop(app.update(Message::AddTrack(TrackKind::Instrument)));
        let target = DeviceTarget::Track(app.view.selected_track.unwrap());
        for _ in 0..3 {
            send(
                &mut app,
                DockMessage::AddDevice {
                    at: target.into(),
                    device: StockDevice::Gain(GainParams::default()),
                },
            );
        }
        let chain = chain_of(state(&app), target).unwrap().to_vec();
        assert_eq!(chain.len(), 4, "{PPQN}");
        (app, target, chain)
    }

    fn chain(app: &App, target: DeviceTarget) -> Vec<DeviceId> {
        chain_of(state(app), target).unwrap().to_vec()
    }

    /// The items of a card's menu that can be chosen.
    fn choosable(app: &App, device: DeviceId) -> Vec<String> {
        menus::context_entries(app, MenuSubject::Device(device))
            .into_iter()
            .filter_map(|entry| match entry {
                Entry::Item(item) if item.message.is_some() => Some(item.label),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_range_runs_either_way_and_leaves_the_instrument_out() {
        let dir = TempDir::new().unwrap();
        let (mut app, _, devices) = setup(&dir);
        for (first, last) in [(1, 3), (3, 1)] {
            send(&mut app, DockMessage::SelectDevice(devices[first]));
            send(&mut app, DockMessage::ExtendRange(devices[last]));
            assert_eq!(selected_devices(&app), devices[1..]);
        }
        send(&mut app, DockMessage::SelectDevice(devices[3]));
        assert_eq!(selected_devices(&app), [devices[3]]);
        send(&mut app, DockMessage::ExtendRange(devices[0]));
        assert_eq!(selected_devices(&app), [devices[0]]);
    }

    #[test]
    fn bypass_group_and_delete_act_on_the_range_as_one_step() {
        let dir = TempDir::new().unwrap();
        let (mut app, target, devices) = setup(&dir);
        send(&mut app, DockMessage::SelectDevice(devices[1]));
        send(&mut app, DockMessage::ExtendRange(devices[2]));
        let off = |app: &App| -> Vec<bool> {
            devices[1..3]
                .iter()
                .map(|id| state(app).devices[id].bypassed)
                .collect()
        };

        edit(
            &mut app,
            EditCommand::DeviceSetBypass {
                device: devices[1],
                bypassed: true,
            },
        );
        send(&mut app, DockMessage::ToggleBypassSelected);
        assert_eq!(off(&app), [true, true]);
        send(&mut app, DockMessage::ToggleBypassSelected);
        assert_eq!(off(&app), [false, false]);

        send(&mut app, DockMessage::DeleteSelected);
        assert_eq!(chain(&app, target), [devices[0], devices[3]]);
        drop(app.update(Message::Undo));
        assert_eq!(chain(&app, target), devices);

        send(&mut app, DockMessage::SelectDevice(devices[1]));
        send(&mut app, DockMessage::ExtendRange(devices[2]));
        send(&mut app, DockMessage::GroupSelected);
        let grouped = chain(&app, target);
        assert_eq!(grouped.len(), 3);
        assert_eq!(selected_devices(&app), [grouped[1]]);
    }

    #[test]
    fn a_card_menu_offers_what_its_card_can_do() {
        let dir = TempDir::new().unwrap();
        let (mut app, target, devices) = setup(&dir);
        let open = |app: &mut App, device| {
            send(app, DockMessage::CardMenu { device, at: None });
        };

        open(&mut app, devices[0]);
        assert!(app.view.context_menu.is_some());
        assert_eq!(
            choosable(&app, devices[0]),
            [
                "Add Instrument\u{2026}",
                "Change Instrument\u{2026}",
                "Bypass",
                "Rename\u{2026}"
            ]
        );

        open(&mut app, devices[1]);
        assert_eq!(
            choosable(&app, devices[1]),
            [
                "Bypass",
                "Group into Container",
                "Insert Effect Container",
                "Add Effect After\u{2026}",
                "Rename\u{2026}",
                "Move Later",
                "Delete Device"
            ]
        );
        // A right-click inside a range keeps it, and nothing moves as a group.
        send(&mut app, DockMessage::ExtendRange(devices[2]));
        open(&mut app, devices[2]);
        assert_eq!(selected_devices(&app), devices[1..3]);
        assert!(!choosable(&app, devices[2]).contains(&"Move Later".to_owned()));
        open(&mut app, devices[3]);
        assert_eq!(selected_devices(&app), [devices[3]]);

        send(&mut app, DockMessage::InsertContainer);
        let container = chain(&app, target)[4];
        assert!(choosable(&app, container).contains(&"Unwrap".to_owned()));
    }

    #[test]
    fn unwrapping_says_when_the_chain_mixer_is_lost() {
        let dir = TempDir::new().unwrap();
        let (mut app, target, devices) = setup(&dir);
        send(&mut app, DockMessage::SelectDevice(devices[1]));
        send(&mut app, DockMessage::GroupSelected);
        let container = chain(&app, target)[1];
        let DeviceKind::Container(found) = &state(&app).devices[&container].kind else {
            panic!("not a container");
        };
        let chain_id = found.chains[0];
        assert!(Chain::has_default_mixer(&state(&app).chains[&chain_id]));
        edit(
            &mut app,
            EditCommand::ChainSetMixer {
                chain: chain_id,
                gain_db: Some(-6.0),
                pan: None,
                mute: None,
                solo: None,
            },
        );

        send(&mut app, DockMessage::UnwrapSelected);

        assert_eq!(chain(&app, target), devices);
        assert_eq!(
            app.status.as_deref(),
            Some("The chain's fader, pan and mute were dropped.")
        );
    }

    /// A track with a container as its instrument and two effects after it.
    struct Rig {
        app: App,
        _dir: TempDir,
        track: DeviceTarget,
        container: DeviceId,
        chain: ChainId,
        instrument: DeviceId,
        first: DeviceId,
        second: DeviceId,
    }

    #[test]
    fn an_effect_goes_in_at_the_gap_it_was_added_from() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let master = DeviceTarget::Master;
        app.view.dock_target = Some(master);
        let gain = StockDevice::Gain(GainParams::default());
        let add = |app: &mut App, index| {
            let at = InsertAt {
                target: master,
                index,
            };
            send(
                app,
                DockMessage::AddDevice {
                    at,
                    device: gain.clone(),
                },
            );
        };
        add(&mut app, None);
        add(&mut app, None);
        let [first, last] = devices(&app, master)[..] else {
            panic!("two effects");
        };
        let middle = InsertAt {
            target: master,
            index: Some(1),
        };

        add(&mut app, middle.index);
        let stock = devices(&app, master);
        assert_eq!((stock[0], stock[2]), (first, last));

        send(&mut app, DockMessage::AddContainer(middle));
        let with_container = devices(&app, master);
        let container = &state(&app).devices[&with_container[1]];
        assert!(matches!(container.kind, DeviceKind::Container(_)));
        assert_eq!(with_container.len(), 4);
    }

    fn rig() -> Rig {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let (container, chain) = wrap(&mut app);
        let track = app.view.dock_target.unwrap();
        let mut gain = || {
            let command = EditCommand::DeviceInsert {
                target: track,
                index: None,
                name: None,
                device: DeviceKind::Stock(StockDevice::Gain(GainParams::default())),
            };
            DeviceId::new(edit(&mut app, command).unwrap())
        };
        let (first, second) = (gain(), gain());
        let instrument = state(&app).chains[&chain].devices[0];
        Rig {
            app,
            _dir: dir,
            track,
            container,
            chain,
            instrument,
            first,
            second,
        }
    }

    fn devices(app: &App, target: DeviceTarget) -> Vec<DeviceId> {
        chain_of(state(app), target).unwrap().to_vec()
    }

    /// Picks `device` up by its left edge and moves it to `x` in the row.
    fn drag_to(app: &mut App, device: DeviceId, x: f32) {
        let left = app.device_row().unwrap().card(device).unwrap().left;
        let offset = app.browser_width();
        send(app, DockMessage::ReorderStart(device));
        send(app, DockMessage::ReorderMove(left + offset));
        send(app, DockMessage::ReorderMove(x + offset));
    }

    #[test]
    fn a_card_is_dragged_along_into_and_out_of_a_chain_as_one_step_each() {
        let Rig {
            mut app,
            _dir,
            track,
            container,
            chain,
            instrument,
            first,
            second,
        } = rig();
        let inside = DeviceTarget::Chain(chain);
        let start = [container, first, second];
        let undo = |app: &mut App| drop(app.update(Message::Undo));

        let x = app.device_row().unwrap().card(first).unwrap().left + 1.0;
        drag_to(&mut app, second, x);
        send(&mut app, DockMessage::ReorderEnd);
        assert_eq!(devices(&app, track), [container, second, first]);
        undo(&mut app);
        assert_eq!(devices(&app, track), start);

        let frame = app.device_row().unwrap().frames[0];
        drag_to(&mut app, first, frame.right - 1.0);
        send(&mut app, DockMessage::ReorderEnd);
        assert_eq!(devices(&app, inside), [instrument, first]);

        // Nothing lands ahead of the chain's instrument.
        let left = app.device_row().unwrap().frames[0].left + 1.0;
        drag_to(&mut app, second, left);
        send(&mut app, DockMessage::ReorderEnd);
        assert_eq!(devices(&app, inside), [instrument, second, first]);
        undo(&mut app);

        // And back out, past the frame.
        let out = app.device_row().unwrap().frames[0].right + 1.0;
        drag_to(&mut app, first, out);
        send(&mut app, DockMessage::ReorderEnd);
        assert_eq!(devices(&app, track), [container, first, second]);
        assert_eq!(devices(&app, inside), [instrument]);
        undo(&mut app);
        undo(&mut app);
        assert_eq!(devices(&app, track), start);

        drag_to(&mut app, second, 0.0);
        send(&mut app, DockMessage::ChainRowEnter(chain));
        send(&mut app, DockMessage::ReorderEnd);
        assert_eq!(devices(&app, inside), [instrument, second]);
        undo(&mut app);
        assert_eq!(devices(&app, track), start);

        // A container dropped on its own row stays where it is.
        drag_to(&mut app, container, 15.0);
        send(&mut app, DockMessage::ChainRowEnter(chain));
        send(&mut app, DockMessage::ReorderEnd);
        assert_eq!(devices(&app, track), start);
        assert_eq!(devices(&app, inside), [instrument]);
    }

    #[test]
    fn the_menu_commands_and_the_selection_reach_into_an_open_chain() {
        let Rig {
            mut app,
            _dir,
            track,
            container,
            chain,
            first,
            ..
        } = rig();
        let inside = DeviceTarget::Chain(chain);
        send(
            &mut app,
            DockMessage::AddDevice {
                at: inside.into(),
                device: StockDevice::Gain(GainParams::default()),
            },
        );
        send(
            &mut app,
            DockMessage::AddDevice {
                at: inside.into(),
                device: StockDevice::Gain(GainParams::default()),
            },
        );
        let [_, early, late] = devices(&app, inside)[..] else {
            panic!("an instrument and two effects");
        };

        // The inspector's row, or the Mixer's, and the card select the same device.
        send(&mut app, DockMessage::SelectDevice(late));
        assert_eq!(selected_devices(&app), [late]);
        send(
            &mut app,
            DockMessage::ShowDevice {
                target: inside,
                device: early,
            },
        );
        assert_eq!(app.view.dock_target, Some(track));
        assert_eq!(selected_devices(&app), [early]);
        // A range stays within its chain.
        send(&mut app, DockMessage::ExtendRange(first));
        assert_eq!(selected_devices(&app), [first]);

        send(&mut app, DockMessage::SelectDevice(late));
        send(&mut app, DockMessage::MoveSelected(-1));
        assert_eq!(devices(&app, inside)[1..], [late, early]);
        send(&mut app, DockMessage::ToggleBypassSelected);
        assert!(state(&app).devices[&late].bypassed);
        send(&mut app, DockMessage::GroupSelected);
        let grouped = devices(&app, inside)[1];
        assert!(matches!(
            state(&app).devices[&grouped].kind,
            DeviceKind::Container(_)
        ));
        send(&mut app, DockMessage::SelectDevice(early));
        send(&mut app, DockMessage::InsertContainer);
        assert_eq!(devices(&app, inside).len(), 4);
        send(&mut app, DockMessage::SelectDevice(early));
        send(&mut app, DockMessage::DeleteSelected);
        assert!(!state(&app).devices.contains_key(&early));

        // Folding over the selected device selects the container instead.
        send(&mut app, DockMessage::SelectDevice(grouped));
        send(&mut app, DockMessage::ToggleFold(container));
        assert_eq!(selected_devices(&app), [container]);
    }

    fn enabled(entries: &[Entry], label: &str) -> bool {
        entries.iter().any(|entry| match entry {
            Entry::Item(item) => item.label == label && item.message.is_some(),
            Entry::Submenu { .. } | Entry::Separator => false,
        })
    }

    #[test]
    fn chains_are_added_moved_and_removed_and_the_last_one_stays() {
        let Rig {
            mut app,
            _dir,
            container,
            chain,
            ..
        } = rig();
        let chains = |app: &App| match &state(app).devices[&container].kind {
            DeviceKind::Container(found) => found.chains.to_vec(),
            _ => panic!("still a container"),
        };
        let menu = |app: &App, chain| menus::context_entries(app, MenuSubject::Chain(chain));
        assert!(!enabled(&menu(&app, chain), "Remove"));

        let added = add_chain(&mut app, container, "Bass", None, None);
        assert!(enabled(&menu(&app, added), "Remove"));
        assert!(enabled(&menu(&app, added), "Move Up"));
        assert!(!enabled(&menu(&app, added), "Move Down"));
        send(
            &mut app,
            DockMessage::MoveChain {
                chain: added,
                by: -1,
            },
        );
        assert_eq!(chains(&app), [added, chain]);
        drop(app.update(Message::Instrument(InstrumentMessage::Rename(
            RenameTarget::Chain(added),
        ))));
        drop(
            app.update(Message::Instrument(InstrumentMessage::RenameChanged(
                "Pad".to_owned(),
            ))),
        );
        drop(app.update(Message::Instrument(InstrumentMessage::RenameCommit)));
        assert_eq!(state(&app).chains[&added].name, "Pad");
        send(&mut app, DockMessage::RemoveChain(added));
        assert_eq!(chains(&app), [chain]);
    }

    #[test]
    fn a_nested_instrument_adds_a_layer_and_the_tracks_own_adds_an_instrument() {
        let Rig {
            mut app,
            _dir,
            track,
            container,
            chain,
            instrument,
            ..
        } = rig();
        let DeviceTarget::Track(track) = track else {
            panic!("the rig is on a track");
        };
        let other = add_chain(&mut app, container, "Sub", None, None);
        let beside = state(&app).chains[&other].devices[0];
        let wrap = EditCommand::DeviceWrap {
            devices: vec![instrument],
            name: None,
        };
        let nested = DeviceId::new(edit(&mut app, wrap).unwrap());
        assert_eq!(devices(&app, DeviceTarget::Chain(chain)), [nested]);

        let added = |app: &App, card: DeviceId| {
            let entries = menus::context_entries(app, MenuSubject::Device(card));
            entries.into_iter().find_map(|entry| match entry {
                Entry::Item(item) if item.label.starts_with("Add ") => {
                    let Some(Message::Dock(message)) = item.message else {
                        return None;
                    };
                    Some((item.label, format!("{message:?}")))
                }
                Entry::Item(_) | Entry::Submenu { .. } | Entry::Separator => None,
            })
        };
        let expected =
            |label: &str, message: DockMessage| Some((label.to_owned(), format!("{message:?}")));
        let instrument_to_track =
            || expected("Add Instrument\u{2026}", DockMessage::AddInstrument(track));
        let layer = || expected("Add Layer\u{2026}", DockMessage::AddLayer(nested));
        assert_eq!(added(&app, container), instrument_to_track());
        assert_eq!(added(&app, beside), instrument_to_track());
        assert_eq!(added(&app, nested), layer());
        assert_eq!(added(&app, instrument), layer());
    }

    #[test]
    fn an_empty_name_is_refused_in_the_words_of_what_is_renamed() {
        let Rig {
            mut app,
            _dir,
            track,
            chain,
            ..
        } = rig();
        let command = EditCommand::ContainerAdd {
            target: track,
            index: None,
            name: None,
        };
        let effects = DeviceId::new(edit(&mut app, command).unwrap());
        let DeviceKind::Container(found) = &state(&app).devices[&effects].kind else {
            panic!("a container was added");
        };
        let effect_chain = found.chains[0];

        for (chain, error) in [
            (effect_chain, "A chain needs a name."),
            (chain, "An instrument needs a name."),
        ] {
            let name = state(&app).chains[&chain].name.clone();
            for message in [
                InstrumentMessage::Rename(RenameTarget::Chain(chain)),
                InstrumentMessage::RenameChanged(" ".to_owned()),
                InstrumentMessage::RenameCommit,
            ] {
                drop(app.update(Message::Instrument(message)));
            }
            assert_eq!(app.status.as_deref(), Some(error));
            assert_eq!(state(&app).chains[&chain].name, name);
        }
    }
}
