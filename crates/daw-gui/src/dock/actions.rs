//! What the dock does to the project and to the view: choosing what it shows, adding,
//! selecting, moving and reordering devices, and dragging EQ nodes.

use daw_model::{
    DeviceId, DeviceKind, DeviceTarget, EditCommand, EqParam, ParamId, ProjectState, RuntimeAction,
    StockDevice, TrackId,
};

use iced::Task;
use iced::widget::operation::{self, AbsoluteOffset};

use crate::app::{App, Message};
use crate::inspector::{chain_list_height, chain_list_id, chain_row_start, chain_rows_height};
use crate::instruments::{self, InstrumentChoice};
use crate::layout;
use crate::prefs::{self, ViewPrefs};
use crate::widgets::effect_slot::SLOT_HEIGHT;

use super::{
    DockMessage, DockTab, GeneratorPicker, PluginPopup, card_width, device_row_id,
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
        DeviceTarget::Chain(chain) => state
            .chains
            .get(&chain)
            .map(|found| found.devices.as_slice()),
    }
}

/// The selected device and where it sits in the chain the dock shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DeviceSlot {
    pub device: DeviceId,
    pub index: usize,
    pub chain_len: usize,
}

/// `None` when no device is selected or the selected one is not in the dock's chain.
pub(crate) fn selected_device_slot(app: &App) -> Option<DeviceSlot> {
    let state = app.session.as_ref()?.state();
    let device = app.view.selected_device?;
    let chain = chain_of(state, app.view.dock_target?)?;
    let index = chain.iter().position(|id| *id == device)?;
    Some(DeviceSlot {
        device,
        index,
        chain_len: chain.len(),
    })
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
    /// How far the card at `index` is moved from its place to follow the pointer.
    pub(crate) fn lift(&self, widths: &[f32], index: usize) -> f32 {
        let Some(grab_x) = self.grab_x else {
            return 0.0;
        };
        self.pointer_x - grab_x - card_start(widths, index)
    }
}

/// The left of the card at `index` in the row: the lead space, then each earlier card and
/// the gap after it.
pub(crate) fn card_start(widths: &[f32], index: usize) -> f32 {
    let before: f32 = widths[..index]
        .iter()
        .map(|width| width + layout::CARD_GAP)
        .sum();
    layout::DOCK_PADDING + before
}

/// Where the dragged card lands when the pointer is at `x`: after the other cards whose
/// middle it has passed, and never before `first`, which is 1 where a generator leads.
pub(crate) fn drop_index(widths: &[f32], first: usize, dragged: usize, x: f32) -> usize {
    let passed = (0..widths.len())
        .filter(|&index| index != dragged)
        .filter(|&index| card_start(widths, index) + widths[index] / 2.0 < x)
        .count();
    passed.max(first)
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
        let Some(session) = self.session.as_ref() else {
            return Task::none();
        };
        let state = session.state();
        let Some(chain) = self
            .view
            .dock_target
            .and_then(|target| chain_of(state, target))
        else {
            return Task::none();
        };
        let widths: Vec<f32> = chain
            .iter()
            .filter_map(|id| state.devices.get(id))
            .map(card_width)
            .collect();
        let has_generator = self
            .view
            .dock_target
            .is_some_and(|target| generator_of(state, target).is_some());
        let effects = chain.len() - usize::from(has_generator);
        let effect_index = slot.index.checked_sub(usize::from(has_generator));

        let mut tasks = Vec::new();
        // Before the window reports its size there is nothing to fit the card into.
        if self.view.window_size.width > 0.0 {
            let start = card_start(&widths, slot.index);
            let offset = scroll_into_view(
                device_row_scroll(self),
                self.dock_width(),
                start - layout::DOCK_PADDING,
                start + widths[slot.index] + layout::DOCK_PADDING,
            );
            self.view.row_scroll = offset;
            tasks.push(operation::scroll_to(
                device_row_id(),
                AbsoluteOffset { x: offset, y: 0.0 },
            ));
        }
        if let Some(index) = effect_index {
            let height = chain_list_height(effects);
            let start = chain_row_start(index);
            let offset = scroll_into_view(
                clamped_scroll(self.view.chain_scroll, chain_rows_height(effects), height),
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

    pub(crate) fn dock_message(&mut self, message: DockMessage) -> Task<Message> {
        match message {
            DockMessage::Tab(tab) => {
                self.view.dock_tab = tab;
                self.view.dock_collapsed = false;
                // Bypass, Delete and Move act on the selected device, so it must not stay
                // selected while the Devices tab is hidden.
                if tab != DockTab::Devices {
                    self.view.selected_device = None;
                }
            }
            DockMessage::Target(target) => self.view.dock_target = Some(target),
            DockMessage::SelectDevice(device) => self.view.selected_device = Some(device),
            DockMessage::ShowDevice { target, device } => {
                self.view.dock_tab = DockTab::Devices;
                self.view.dock_collapsed = false;
                self.view.dock_target = Some(target);
                self.view.selected_device = Some(device);
            }
            DockMessage::AddDevice { target, device } => self.add_device(target, device),
            DockMessage::ToggleBypassSelected => self.toggle_selected_bypass(),
            DockMessage::OpenPluginBrowser(target) => {
                return self.open_plugin_popup(PluginPopup::Browser {
                    target,
                    search: String::new(),
                });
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
            DockMessage::OpenGeneratorPicker => return self.open_generator_picker(),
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
                self.view.selected_device = Some(device);
            }
            DockMessage::MoveBand {
                device,
                band,
                freq_hz,
                gain_db,
            } => self.move_eq_band(device, band, freq_hz, gain_db),
            DockMessage::ReorderStart(device) => {
                self.view.selected_device = Some(device);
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
        self.view.selected_placements.clear();
        self.view.dock_target = Some(DeviceTarget::Track(track));
        self.view.selected_device = None;
    }

    /// Opens the picker over the generator's card, bringing that card into view.
    fn open_generator_picker(&mut self) -> Task<Message> {
        let Some(DeviceTarget::Track(track)) = self.view.dock_target else {
            return Task::none();
        };
        let can_change = self.session.as_ref().is_some_and(|session| {
            replaceable_generator(session.state(), DeviceTarget::Track(track)).is_some()
        });
        if !can_change {
            return Task::none();
        }
        self.view.dock_tab = DockTab::Devices;
        self.view.dock_collapsed = false;
        let choice = self.generator_in_use(track).unwrap_or_default();
        let (rows, _) = instruments::rows(&self.plugin_catalog, "");
        let follow = instruments::follow(&rows, &choice);
        self.view.generator_picker = Some(GeneratorPicker {
            track,
            choice,
            search: String::new(),
        });
        // The generator is the first card, so the start of the row shows its button.
        self.view.row_scroll = 0.0;
        Task::batch([
            operation::scroll_to(device_row_id(), AbsoluteOffset { x: 0.0, y: 0.0 }),
            operation::focus(instruments::search_id()),
            follow,
        ])
    }

    pub(crate) fn generator_in_use(&self, track: TrackId) -> Option<InstrumentChoice> {
        let state = self.session.as_ref()?.state();
        let id = generator_of(state, DeviceTarget::Track(track))?;
        instruments::choice_of(&state.devices.get(&id)?.kind)
    }

    fn search_generators(&mut self, search: String) -> Task<Message> {
        let Some(picker) = self.view.generator_picker.as_mut() else {
            return Task::none();
        };
        picker.search = search;
        let (rows, _) = instruments::rows(&self.plugin_catalog, &picker.search);
        picker.choice = instruments::keep(&rows, picker.choice.clone());
        instruments::follow(&rows, &picker.choice)
    }

    /// Moves the picker's pick up or down its list.
    pub(crate) fn step_generator(&mut self, by: isize) -> Task<Message> {
        let Some(picker) = self.view.generator_picker.as_mut() else {
            return Task::none();
        };
        let (rows, _) = instruments::rows(&self.plugin_catalog, &picker.search);
        picker.choice = instruments::step(&rows, picker.choice.clone(), by);
        instruments::follow(&rows, &picker.choice)
    }

    fn confirm_generator(&mut self) {
        let Some(picker) = &self.view.generator_picker else {
            return;
        };
        let (rows, _) = instruments::rows(&self.plugin_catalog, &picker.search);
        if instruments::is_listed(&rows, &picker.choice) {
            self.choose_generator(&picker.choice.clone());
        }
    }

    /// Closes the picker, and swaps the generator unless the choice is the one in use.
    fn choose_generator(&mut self, choice: &InstrumentChoice) {
        let Some(picker) = self.view.generator_picker.take() else {
            return;
        };
        if self.generator_in_use(picker.track).as_ref() == Some(choice) {
            return;
        }
        if let Some(device) = instruments::device(choice, &self.plugin_catalog) {
            self.replace_generator(picker.track, device);
        }
    }

    pub(crate) fn replace_generator(&mut self, track: TrackId, device: DeviceKind) {
        let applied = self.apply_edit(EditCommand::GeneratorReplace {
            target: DeviceTarget::Track(track),
            device,
        });
        if let Some(created) = applied.and_then(|applied| applied.created) {
            self.view.selected_device = Some(DeviceId::new(created));
        }
    }

    /// Adds `device` at the end of `target`'s chain and shows and selects it.
    fn add_device(&mut self, target: DeviceTarget, device: StockDevice) {
        let applied = self.apply_edit(EditCommand::DeviceInsert {
            target,
            index: None,
            name: None,
            device: DeviceKind::Stock(device),
        });
        let Some(created) = applied.and_then(|applied| applied.created) else {
            return;
        };
        self.view.dock_tab = DockTab::Devices;
        self.view.dock_target = Some(target);
        self.view.selected_device = Some(DeviceId::new(created));
    }

    fn toggle_selected_bypass(&mut self) {
        let Some(device) = self.view.selected_device else {
            return;
        };
        let Some(session) = self.session.as_ref() else {
            return;
        };
        let Some(found) = session.state().devices.get(&device) else {
            return;
        };
        let bypassed = !found.bypassed;
        self.apply_edit(EditCommand::DeviceSetBypass { device, bypassed });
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
        let Some((widths, index, _)) = self.dragged_card() else {
            return;
        };
        let start = card_start(&widths, index);
        let Some(drag) = self.view.device_drag.as_mut() else {
            return;
        };
        drag.pointer_x = pointer_x;
        drag.grab_x.get_or_insert(pointer_x - start);
    }

    /// The dock chain's card widths, the dragged card's place in it, and where it would land.
    fn dragged_card(&self) -> Option<(Vec<f32>, usize, usize)> {
        let drag = self.view.device_drag?;
        let state = self.session.as_ref()?.state();
        let target = self.view.dock_target?;
        let chain = chain_of(state, target)?;
        let dragged = chain.iter().position(|id| *id == drag.device)?;
        let widths: Vec<f32> = chain
            .iter()
            .filter_map(|id| state.devices.get(id))
            .map(card_width)
            .collect();
        let first = usize::from(generator_of(state, target).is_some());
        let landing = drop_index(&widths, first, dragged, drag.pointer_x);
        Some((widths, dragged, landing))
    }

    pub(crate) fn end_device_reorder(&mut self) {
        let landing = self.dragged_card();
        let Some(drag) = self.view.device_drag.take() else {
            return;
        };
        let Some((_, from, index)) = landing else {
            return;
        };
        if drag.grab_x.is_some() && index != from {
            self.apply_edit(EditCommand::DeviceMove {
                device: drag.device,
                index,
                target: None,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Cards of an instrument track span 10..550, 566..806 and 822..1062.
    const WIDTHS: [f32; 3] = [540.0, 240.0, 240.0];

    #[test]
    fn an_effect_lands_after_the_cards_whose_middle_the_pointer_has_passed() {
        assert_eq!(drop_index(&WIDTHS, 1, 2, 687.0), 2);
        assert_eq!(drop_index(&WIDTHS, 1, 2, 685.0), 1);
        assert_eq!(drop_index(&[240.0, 240.0], 0, 0, 401.0), 1);
    }

    #[test]
    fn a_card_over_its_own_place_stays() {
        assert_eq!(drop_index(&WIDTHS, 1, 1, 700.0), 1);
        assert_eq!(drop_index(&WIDTHS, 1, 2, 960.0), 2);
    }

    #[test]
    fn nothing_lands_before_the_generator_or_past_the_end() {
        assert_eq!(drop_index(&WIDTHS, 1, 2, -50.0), 1);
        assert_eq!(drop_index(&WIDTHS, 1, 1, 5_000.0), 2);
        assert_eq!(drop_index(&[240.0, 240.0], 0, 1, -50.0), 0);
        assert_eq!(drop_index(&[240.0], 0, 0, 500.0), 0);
    }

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
