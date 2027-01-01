//! Where everything in the row of device cards is: the cards, the gaps a dragged card can
//! land in, the frames of the open chains and their + slots. Drawing, dragging, scrolling,
//! menus and the picker all read it, so they cannot disagree. It holds no widgets.

use daw_model::{
    ChainId, DeviceCategory, DeviceId, DeviceInstance, DeviceKind, DeviceTarget, ProjectState,
    TrackId,
};

use iced::time::Instant;

use crate::app::App;
use crate::layout;

use super::{chain_of, generator_of, takes_container};

/// The narrow + at the end of an empty instrument chain.
pub(crate) const SLOT_WIDTH: f32 = 28.0;
/// The "+ Layer" tab and the space between it and the instrument's card.
pub(crate) const INSTRUMENT_TAB_WIDTH: f32 = 72.0;
/// Around the cards of an outermost frame. Each frame inside is this much smaller, down to it.
const FRAME_PADDING: f32 = 8.0;
const FRAME_STEP: f32 = 2.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Item {
    Card {
        device: DeviceId,
        /// The chain that lists the device, and its place there.
        owner: DeviceTarget,
        index: usize,
    },
    /// The space before the card at `index` of `owner`, or after its last one.
    Gap { owner: DeviceTarget, index: usize },
    /// The end of an open chain, where its "Add effects" strip is.
    Slot(ChainId),
    /// Room that only a frame takes: before an open container, and after an empty chain.
    Space,
    /// "+ Layer" beside a track's only instrument.
    InstrumentTab(TrackId),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Placed {
    pub item: Item,
    pub left: f32,
    pub width: f32,
}

impl Placed {
    pub(crate) fn right(&self) -> f32 {
        self.left + self.width
    }
}

/// The frame around the devices of an open chain.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Frame {
    pub chain: ChainId,
    pub container: DeviceId,
    /// Where a dragged card starts to drop into the chain.
    pub left: f32,
    pub right: f32,
    /// The left and right of an effect container's card, which its frame also goes around.
    pub head: Option<(f32, f32)>,
    /// How far it reaches around its cards.
    pub padding: f32,
    /// Where an effect container's dark panel ends.
    pub panel_right: f32,
    /// The chain has devices, so it has an "Add effects" strip.
    pub filled: bool,
}

#[derive(Debug, Default, PartialEq)]
pub(crate) struct DeviceRow {
    pub items: Vec<Placed>,
    /// Outer frames come before the ones inside them.
    pub frames: Vec<Frame>,
    /// Effect containers with no open chain, whose card is a pink frame of its own.
    pub panels: Vec<DeviceId>,
    /// Where the Add effect card after the last device starts.
    pub add_left: f32,
    /// The row ends at an open instrument rack, so it has no Add effect card: effects go into
    /// the shown instrument from its frame's strip.
    pub ends_at_rack: bool,
}

impl DeviceRow {
    /// The width of everything in the row, with the padding at both ends.
    pub(crate) fn width(&self) -> f32 {
        let add_card = if self.ends_at_rack {
            0.0
        } else {
            layout::ADD_CARD_WIDTH
        };
        self.add_left + add_card + layout::DOCK_PADDING
    }

    pub(crate) fn card(&self, device: DeviceId) -> Option<Placed> {
        self.items.iter().copied().find(
            |placed| matches!(placed.item, Item::Card { device: found, .. } if found == device),
        )
    }

    pub(crate) fn cards(&self) -> impl Iterator<Item = (DeviceId, Placed)> + '_ {
        self.items.iter().filter_map(|placed| match placed.item {
            Item::Card { device, .. } => Some((device, *placed)),
            Item::Gap { .. } | Item::Slot(_) | Item::Space | Item::InstrumentTab(_) => None,
        })
    }

    /// How far below a card's usual top, and above its usual bottom, `placed` sits. Each open
    /// effect container around it takes a header, and its panel a little more. A card that is
    /// its own pink frame reaches out by the frame instead.
    pub(crate) fn insets(&self, placed: Placed) -> (f32, f32) {
        let (mut top, mut bottom) = (0.0, 0.0);
        for frame in &self.frames {
            let Some((card_left, card_right)) = frame.head else {
                continue;
            };
            if placed.left == card_left {
                top += layout::PANEL_HEADER;
            } else if placed.left >= card_right && placed.right() <= frame.right {
                top += layout::PANEL_HEADER;
                bottom += layout::PANEL_BOTTOM;
            }
        }
        if let Item::Card { device, .. } = placed.item
            && self.panels.contains(&device)
        {
            top -= layout::EFFECT_PADDING;
            bottom -= layout::EFFECT_PADDING;
        }
        (top, bottom)
    }

    /// The chain whose "Add effects" strip opens with the pointer at `x`: that of the
    /// innermost frame under it, if it has devices.
    pub(crate) fn strip_at(&self, x: f32) -> Option<ChainId> {
        self.frames
            .iter()
            .rfind(|frame| {
                let left = frame
                    .head
                    .map_or(frame.left, |(card_left, _)| card_left - frame.padding);
                x >= left && x < frame.right
            })
            .filter(|frame| frame.filled)
            .map(|frame| frame.chain)
    }

    /// The right edge of a card, or of the frame that follows it when it is an open container.
    fn block_right(&self, device: DeviceId, card: Placed) -> f32 {
        self.frames
            .iter()
            .find(|frame| frame.container == device)
            .map_or(card.right(), |frame| frame.right)
    }

    /// Where a dragged card would go with the pointer at `x`: the chain of the innermost frame
    /// under it, else `top`, and the place there counted without the dragged card. A container
    /// is never offered a place inside itself, and nothing lands before an instrument.
    pub(crate) fn landing(
        &self,
        state: &ProjectState,
        top: DeviceTarget,
        dragged: DeviceId,
        x: f32,
    ) -> (DeviceTarget, usize) {
        let own = self.card(dragged).map(|card| {
            let right = self.block_right(dragged, card);
            (card.left, right)
        });
        let inside_dragged = |frame: &Frame| {
            own.is_some_and(|(left, right)| frame.left >= left && frame.right <= right)
        };
        let is_effect_container = state.devices.get(&dragged).is_some_and(|device| {
            matches!(device.kind, DeviceKind::Container(_))
                && device.category() == DeviceCategory::Effect
        });
        let refused = |frame: &Frame| {
            is_effect_container && !takes_container(state, DeviceTarget::Chain(frame.chain))
        };
        let owner = self
            .frames
            .iter()
            .rfind(|frame| {
                x >= frame.left && x < frame.right && !inside_dragged(frame) && !refused(frame)
            })
            .map_or(top, |frame| DeviceTarget::Chain(frame.chain));
        let passed = self
            .items
            .iter()
            .filter(|placed| match placed.item {
                Item::Card {
                    device,
                    owner: found,
                    ..
                } => {
                    found == owner
                        && device != dragged
                        && (placed.left + self.block_right(device, **placed)) / 2.0 < x
                }
                Item::Gap { .. } | Item::Slot(_) | Item::Space | Item::InstrumentTab(_) => false,
            })
            .count();
        let first =
            usize::from(generator_of(state, owner).is_some_and(|generator| generator != dragged));
        (owner, passed.max(first))
    }
}

/// The row for `target`. `open` gives the chain shown beside a container, or `None` for a
/// folded one.
pub(crate) fn layout(
    state: &ProjectState,
    target: DeviceTarget,
    open: &dyn Fn(DeviceId) -> Option<ChainId>,
    width: &dyn Fn(&DeviceInstance) -> f32,
    strips: &[(ChainId, f32)],
) -> DeviceRow {
    let mut builder = Builder {
        state,
        open,
        width,
        strips,
        row: DeviceRow::default(),
        x: 0.0,
    };
    builder.gap(target, 0, layout::DOCK_PADDING);
    builder.chain(target, 0);
    builder.row.add_left = builder.x;
    builder.row
}

struct Builder<'a> {
    state: &'a ProjectState,
    open: &'a dyn Fn(DeviceId) -> Option<ChainId>,
    width: &'a dyn Fn(&DeviceInstance) -> f32,
    /// The chains whose "Add effects" strips are open, and how far, from 0 to 1.
    strips: &'a [(ChainId, f32)],
    row: DeviceRow,
    x: f32,
}

impl Builder<'_> {
    fn push(&mut self, item: Item, width: f32) {
        self.row.items.push(Placed {
            item,
            left: self.x,
            width,
        });
        self.x += width;
    }

    fn gap(&mut self, owner: DeviceTarget, index: usize, width: f32) {
        self.push(Item::Gap { owner, index }, width);
    }

    /// The cards of `owner`, each followed by its open chain, then the gap after the last.
    fn chain(&mut self, owner: DeviceTarget, depth: u8) {
        let Some(devices) = chain_of(self.state, owner) else {
            return;
        };
        let devices: Vec<_> = devices
            .iter()
            .filter_map(|id| self.state.devices.get(id))
            .collect();
        for (index, device) in devices.iter().enumerate() {
            if index > 0 {
                self.gap(owner, index, layout::CARD_GAP);
            }
            if let DeviceTarget::Track(track) = owner
                && device.category() == DeviceCategory::Generator
                && !matches!(device.kind, DeviceKind::Container(_))
            {
                self.push(Item::InstrumentTab(track), INSTRUMENT_TAB_WIDTH);
            }
            let card = Item::Card {
                device: device.id,
                owner,
                index,
            };
            if matches!(device.kind, DeviceKind::Container(_))
                && device.category() == DeviceCategory::Effect
            {
                if (self.open)(device.id).is_some() {
                    // Room for its frame, which reaches left of the card.
                    self.push(Item::Space, layout::EFFECT_PADDING);
                } else {
                    self.row.panels.push(device.id);
                }
            }
            self.push(card, (self.width)(device));
            if matches!(device.kind, DeviceKind::Container(_))
                && let Some(chain) = (self.open)(device.id)
            {
                self.frame(device.id, chain, depth);
                // An open instrument shows its own chain, not what comes after its rack.
                if device.category() == DeviceCategory::Generator {
                    self.row.ends_at_rack = true;
                    return;
                }
            }
        }
        if !devices.is_empty() {
            // Nothing follows the last card inside an instrument's frame but its strip.
            let width = if self.is_instrument_chain(owner) {
                0.0
            } else {
                layout::CARD_GAP
            };
            self.gap(owner, devices.len(), width);
        }
    }

    fn is_instrument_chain(&self, owner: DeviceTarget) -> bool {
        let DeviceTarget::Chain(chain) = owner else {
            return false;
        };
        self.state
            .container_of(chain)
            .and_then(|id| self.state.devices.get(&id))
            .is_some_and(|container| container.category() == DeviceCategory::Generator)
    }

    fn frame(&mut self, container: DeviceId, chain: ChainId, depth: u8) {
        let owner = DeviceTarget::Chain(chain);
        let is_empty = chain_of(self.state, owner).is_none_or(<[DeviceId]>::is_empty);
        let head = self
            .row
            .card(container)
            .filter(|_| {
                let found = self.state.devices.get(&container);
                found.is_some_and(|found| found.category() == DeviceCategory::Effect)
            })
            .map(|card| (card.left, card.right()));
        let padding = if head.is_some() {
            layout::EFFECT_PADDING
        } else {
            (FRAME_PADDING - FRAME_STEP * f32::from(depth)).max(FRAME_STEP)
        };
        // The first gap of a chain with devices is the one before its first card. An empty
        // chain has only the gap before its slot. An effect container's frame starts at its
        // card, and an instrument's after a gap of its own.
        let lead = if head.is_none() {
            layout::CARD_GAP + padding
        } else {
            layout::CARD_GAP
        };
        self.gap(owner, 0, lead);
        let at = self.row.frames.len();
        self.row.frames.push(Frame {
            chain,
            container,
            left: self.x - padding,
            right: self.x,
            head,
            padding,
            panel_right: self.x,
            filled: !is_empty,
        });
        if !is_empty {
            self.chain(owner, depth + 1);
            // The frame is even on all sides until its strip opens.
            let open = self.strips.iter().find(|(found, _)| *found == chain);
            let open = open.map_or(0.0, |(_, open)| *open);
            let width = padding + (layout::ADD_STRIP_WIDTH - padding) * open;
            self.row.frames[at].panel_right = self.x;
            self.push(Item::Slot(chain), width);
        } else if head.is_some() {
            self.push(Item::Slot(chain), layout::EMPTY_CHAIN_WIDTH);
            self.push(Item::Space, layout::CARD_GAP);
            self.row.frames[at].panel_right = self.x;
            self.push(Item::Space, padding);
        } else {
            self.push(Item::Slot(chain), SLOT_WIDTH);
            self.push(Item::Space, padding);
        }
        self.row.frames[at].right = self.x;
    }
}

impl App {
    /// The chain shown beside `container`, whether or not it is folded. In a track's own
    /// instrument container it plays the part the piano roll writes for, and the stored
    /// choice only decides between chains that share one.
    pub(crate) fn open_chain(&self, container: DeviceId) -> Option<ChainId> {
        let state = self.session.as_ref()?.state();
        let DeviceKind::Container(found) = &state.devices.get(&container)?.kind else {
            return None;
        };
        let stored = self
            .view
            .open_chains
            .get(&container)
            .copied()
            .filter(|chain| found.chains.contains(chain));
        let own_track = match state.chain_owner(container) {
            Some(DeviceTarget::Track(track))
                if generator_of(state, DeviceTarget::Track(track)) == Some(container) =>
            {
                Some(track)
            }
            _ => None,
        };
        if let Some(track) = own_track {
            let part = self.instrument_pick(track).part;
            let plays = |chain: &ChainId| {
                state
                    .chains
                    .get(chain)
                    .is_some_and(|chain| chain.part == Some(part))
            };
            if let Some(chain) = stored
                .filter(plays)
                .or_else(|| found.chains.iter().copied().find(plays))
            {
                return Some(chain);
            }
        }
        stored.or_else(|| found.chains.first().copied())
    }

    /// The row the Devices tab shows, or `None` without a project or a target.
    pub(crate) fn device_row(&self) -> Option<DeviceRow> {
        let state = self.session.as_ref()?.state();
        let target = self.view.dock_target?;
        chain_of(state, target)?;
        let open = |container: DeviceId| {
            let split = state
                .devices
                .get(&container)
                .is_some_and(|device| self.is_split(device));
            if split || self.view.folded_containers.contains(&container) {
                return None;
            }
            self.open_chain(container)
        };
        // A dragged card has its own marker, and the row must not move under it.
        let width = |device: &DeviceInstance| self.card_width(state, device);
        let now = Instant::now();
        let strips: Vec<(ChainId, f32)> = self
            .view
            .effect_strips
            .iter()
            .filter(|_| self.view.device_drag.is_none())
            .map(|(chain, open)| (*chain, open.interpolate(0.0, 1.0, now)))
            .collect();
        Some(layout(state, target, &open, &width, &strips))
    }
}

#[cfg(test)]
mod tests {
    use daw_model::{EditCommand, GainParams, StockDevice, TrackKind};
    use tempfile::TempDir;

    use super::*;
    use crate::app::Message;
    use crate::app::tests::{add_chain, app_with_project, edit, wrap};
    use crate::dock::DockMessage;

    fn gain(app: &mut App, target: DeviceTarget) -> DeviceId {
        let command = EditCommand::DeviceInsert {
            target,
            index: None,
            name: None,
            device: DeviceKind::Stock(StockDevice::Gain(GainParams::default())),
        };
        DeviceId::new(edit(app, command).unwrap())
    }

    fn spans(row: &DeviceRow) -> Vec<(f32, f32)> {
        row.cards()
            .map(|(_, card)| (card.left, card.right()))
            .collect()
    }

    #[test]
    fn a_row_without_containers_has_its_cards_a_gap_apart() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let master = DeviceTarget::Master;
        app.view.dock_target = Some(master);
        let [first, second] = [gain(&mut app, master), gain(&mut app, master)];

        let row = app.device_row().unwrap();

        assert_eq!(spans(&row), [(10.0, 180.0), (192.0, 362.0)]);
        let cards = 2.0 * (170.0 + layout::CARD_GAP);
        assert_eq!(row.width(), 10.0 + cards + layout::ADD_CARD_WIDTH + 10.0);
        assert!(row.frames.is_empty());
        let state = app.session.as_ref().unwrap().state();
        assert_eq!(row.landing(state, master, second, 90.0), (master, 0));
        assert_eq!(row.landing(state, master, first, 500.0), (master, 1));
    }

    #[test]
    fn an_effect_frame_goes_around_its_card_and_the_frames_inside_it() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let master = DeviceTarget::Master;
        app.view.dock_target = Some(master);
        let add = |app: &mut App, target| {
            let command = EditCommand::ContainerAdd {
                target,
                index: None,
                name: None,
            };
            DeviceId::new(edit(app, command).unwrap())
        };
        let outer = add(&mut app, master);
        let chain = app.open_chain(outer).unwrap();
        let inner = add(&mut app, DeviceTarget::Chain(chain));

        let row = app.device_row().unwrap();

        let [around, within] = row.frames[..] else {
            panic!("two open chains");
        };
        let head = row.card(outer).unwrap();
        assert_eq!(around.head, Some((head.left, head.right())));
        let slot = row.items.iter().find(|p| p.item == Item::Slot(chain));
        // The frame's right edge is where its strip opens.
        assert_eq!(around.right, slot.unwrap().right());
        // The inner frame, around its own card, stays inside the outer panel.
        let (inner_left, _) = within.head.unwrap();
        assert_eq!(inner_left, row.card(inner).unwrap().left);
        assert!(inner_left - within.padding >= head.right());
        assert!(within.right <= around.right - around.padding);
    }

    #[test]
    fn only_a_tracks_lone_instrument_has_a_layer_tab() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let add = EditCommand::TrackAdd {
            name: "Keys".to_owned(),
            output: Default::default(),
            kind: TrackKind::Instrument,
        };
        let track = TrackId::new(edit(&mut app, add).unwrap());
        let tabs = |app: &App| {
            let row = app.device_row().unwrap();
            let found = row.items.iter();
            found
                .filter(|placed| matches!(placed.item, Item::InstrumentTab(_)))
                .count()
        };
        app.view.dock_target = Some(DeviceTarget::Track(track));
        assert_eq!(tabs(&app), 1);
        app.view.dock_target = Some(DeviceTarget::Master);
        gain(&mut app, DeviceTarget::Master);
        assert_eq!(tabs(&app), 0);

        app.view.dock_target = Some(DeviceTarget::Track(track));
        let before = app.session.as_ref().unwrap().state().clone();
        let _ = app.update(Message::Dock(DockMessage::AddInstrument(track)));
        let _ = app.update(Message::Dock(DockMessage::ConfirmGenerator));

        // A rack, whose open instrument is in a chain: neither has a tab.
        assert_eq!(tabs(&app), 0);
        let state = app.session.as_ref().unwrap().state();
        let rack = state.tracks[&track].device_chain[0];
        let DeviceKind::Container(found) = &state.devices[&rack].kind else {
            panic!("a rack");
        };
        assert_eq!(found.chains.len(), 2);
        let _ = app.update(Message::Undo);
        let state = app.session.as_ref().unwrap().state();
        assert_eq!(state.devices, before.devices);
    }

    #[test]
    fn an_open_container_is_followed_by_the_frame_of_its_chain() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let (container, chain) = wrap(&mut app);
        let target = app.view.dock_target.unwrap();
        let inside = gain(&mut app, DeviceTarget::Chain(chain));
        let after = gain(&mut app, target);

        let row = app.device_row().unwrap();

        let [frame] = row.frames[..] else {
            panic!("one open chain");
        };
        let state = app.session.as_ref().unwrap().state();
        let card = row.card(state.chains[&chain].devices[0]).unwrap();
        assert_eq!(frame.left, card.left - frame.padding);
        // An instrument rack's card is not inside its frame.
        assert_eq!(frame.head, None);
        assert!(row.card(after).is_none());
        let state = app.session.as_ref().unwrap().state();
        // Over the frame it goes into the chain, never ahead of its instrument.
        assert_eq!(
            row.landing(state, target, after, frame.left + 1.0),
            (DeviceTarget::Chain(chain), 1)
        );
        // Past the frame it is back on the track, after the container.
        assert_eq!(
            row.landing(state, target, after, frame.right + 1.0),
            (target, 1)
        );
        // A container is not offered its own chains.
        assert_eq!(row.landing(state, target, container, card.left).0, target);

        app.view.folded_containers.insert(container);
        let folded = app.device_row().unwrap();
        assert!(folded.frames.is_empty() && folded.card(inside).is_none());
    }

    #[test]
    fn neighbouring_cards_and_frames_are_twelve_apart() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let master = DeviceTarget::Master;
        app.view.dock_target = Some(master);
        let first = gain(&mut app, master);
        let command = EditCommand::ContainerAdd {
            target: master,
            index: None,
            name: None,
        };
        let container = DeviceId::new(edit(&mut app, command).unwrap());
        let chain = app.open_chain(container).unwrap();
        let inside = gain(&mut app, DeviceTarget::Chain(chain));
        let after = gain(&mut app, master);

        let row = app.device_row().unwrap();

        let card = |id| row.card(id).unwrap();
        // The frame, not the card in it, is a gap away from its neighbor.
        assert_eq!(
            card(container).left - row.frames[0].padding - card(first).right(),
            layout::CARD_GAP
        );
        assert_eq!(
            card(inside).left - card(container).right(),
            layout::CARD_GAP
        );
        assert_eq!(card(after).left - row.frames[0].right, layout::CARD_GAP);

        let (rack, _) = wrap(&mut app);
        let row = app.device_row().unwrap();
        let before_frame = row.frames[0].left - row.card(rack).unwrap().right();
        assert_eq!(before_frame, layout::CARD_GAP);
        assert!(row.ends_at_rack);
        assert_eq!(row.width(), row.add_left + layout::DOCK_PADDING);
    }

    #[test]
    fn nested_frames_are_smaller_and_an_empty_chain_keeps_its_slot() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let master = DeviceTarget::Master;
        app.view.dock_target = Some(master);
        let mut target = master;
        let mut containers = Vec::new();
        for _ in 0..2 {
            let command = EditCommand::ContainerAdd {
                target,
                index: None,
                name: None,
            };
            let container = DeviceId::new(edit(&mut app, command).unwrap());
            containers.push(container);
            target = DeviceTarget::Chain(app.open_chain(container).unwrap());
        }

        let row = app.device_row().unwrap();

        let padding: Vec<f32> = row.frames.iter().map(|frame| frame.padding).collect();
        assert_eq!(padding, [layout::EFFECT_PADDING; 2]);
        let slots = row
            .items
            .iter()
            .filter(|placed| matches!(placed.item, Item::Slot(_)))
            .count();
        assert_eq!(slots, 2);
        let other = add_chain(&mut app, containers[0], "Dry", None, None);
        app.view.open_chains.insert(containers[0], other);
        assert_eq!(app.device_row().unwrap().frames.len(), 1);
    }

    #[test]
    fn the_open_chain_follows_the_instrument_and_shows_its_pads() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let (container, first) = wrap(&mut app);
        let track = app.view.selected_track.unwrap();
        let kit = DeviceKind::Stock(StockDevice::DrumKit(Default::default()));
        let drums = add_chain(&mut app, container, "Drums", None, Some(kit));
        let state = app.session.as_ref().unwrap().state();
        let (kit, part) = (state.chains[&drums].devices[0], state.chains[&drums].part);
        let part = part.unwrap();
        app.view.dock_tab = crate::dock::DockTab::Devices;
        assert_eq!(app.open_chain(container), Some(first));
        assert_eq!(app.shown_pad(), None);

        let chosen = crate::dock::piano_roll::InstrumentPick { part, all: true };
        app.choose_instrument(track, chosen);

        assert_eq!(app.open_chain(container), Some(drums));
        assert_eq!(app.shown_pad().map(|(device, _)| device), Some(kit));
        // A chain on the same part is opened by the stored choice.
        let layer = add_chain(&mut app, container, "Layer", Some(part), None);
        assert_eq!(app.open_chain(container), Some(drums));
        app.view.open_chains.insert(container, layer);
        assert_eq!(app.open_chain(container), Some(layer));
        // A removed chain, and one brought back, need no clean-up.
        edit(&mut app, EditCommand::ChainRemove { chain: layer });
        assert_eq!(app.open_chain(container), Some(drums));
        app.undo();
        assert_eq!(app.open_chain(container), Some(layer));
    }

    #[test]
    fn an_open_rack_shows_only_its_instrument_until_folded() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let (rack, chain) = wrap(&mut app);
        let target = app.view.dock_target.unwrap();
        let after = gain(&mut app, target);

        let row = app.device_row().unwrap();

        assert!(row.card(after).is_none());
        assert!(row.ends_at_rack);
        // The frame is even around the card until the pointer opens its strip.
        let [frame] = row.frames[..] else {
            panic!("one open chain");
        };
        let last = row.cards().last().unwrap().1;
        assert_eq!(frame.right - last.right(), frame.padding);

        let open = iced::Animation::new(true);
        app.view.effect_strips = vec![(chain, open)];
        let row = app.device_row().unwrap();
        let width = row.frames[0].right - last.right();
        assert_eq!(width, layout::ADD_STRIP_WIDTH);

        // Selecting an effect that follows the rack folds it, which shows the effect.
        let shown = DockMessage::ShowDevice {
            target,
            device: after,
        };
        let _ = app.update(Message::Dock(shown));
        assert!(app.view.folded_containers.contains(&rack));
        let row = app.device_row().unwrap();
        assert!(row.card(after).is_some());
        assert!(!row.ends_at_rack);

        // Unfolding it hides the effect again, so the rack is selected in its place.
        let _ = app.update(Message::Dock(DockMessage::ToggleFold(rack)));
        assert_eq!(app.view.selected_device, Some(rack));
    }

    fn effect_container(app: &mut App, target: DeviceTarget) -> DeviceId {
        let command = EditCommand::ContainerAdd {
            target,
            index: None,
            name: None,
        };
        DeviceId::new(edit(app, command).unwrap())
    }

    /// An effect container on the master with a gain in its chain.
    fn filled(app: &mut App) -> (DeviceId, ChainId) {
        app.view.dock_target = Some(DeviceTarget::Master);
        let container = effect_container(app, DeviceTarget::Master);
        let chain = app.open_chain(container).unwrap();
        gain(app, DeviceTarget::Chain(chain));
        (container, chain)
    }

    fn point(app: &mut App, x: Option<f32>) {
        let pointer = x.map(|x| iced::Point::new(x, 100.0));
        let _ = app.update(Message::Dock(DockMessage::RowHover(pointer)));
    }

    /// Each strip with whether it is open or opening.
    fn strips(app: &App) -> Vec<(ChainId, bool)> {
        let strips = app.view.effect_strips.iter();
        strips.map(|(chain, open)| (*chain, open.value())).collect()
    }

    #[test]
    fn an_effect_frame_rests_five_around_its_panel() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let (container, chain) = filled(&mut app);

        let row = app.device_row().unwrap();

        let [frame] = row.frames[..] else {
            panic!("one open chain");
        };
        let card = row.card(container).unwrap();
        assert_eq!(card.width, layout::CONTAINER_CARD_WIDTH);
        assert_eq!(card.left - frame.padding, layout::DOCK_PADDING);
        // A filled chain has no add button, only the frame's own edge.
        let slot = row.items.iter().find(|p| p.item == Item::Slot(chain));
        let slot = slot.unwrap();
        assert_eq!(slot.width, layout::EFFECT_PADDING);
        assert_eq!((slot.left, slot.right()), (frame.panel_right, frame.right));
    }

    #[test]
    fn an_empty_chain_has_a_box_inside_the_panel() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        app.view.dock_target = Some(DeviceTarget::Master);
        let container = effect_container(&mut app, DeviceTarget::Master);
        let chain = app.open_chain(container).unwrap();

        let row = app.device_row().unwrap();

        let [frame] = row.frames[..] else {
            panic!("one open chain");
        };
        let slot = row.items.iter().find(|p| p.item == Item::Slot(chain));
        let slot = slot.unwrap();
        assert_eq!(slot.width, layout::EMPTY_CHAIN_WIDTH);
        assert_eq!(frame.panel_right, slot.right() + layout::CARD_GAP);
        assert_eq!(frame.right, frame.panel_right + layout::EFFECT_PADDING);
        assert_eq!(row.strip_at(slot.left + 1.0), None);
        // The widgets follow one another, so the row's x must too.
        for pair in row.items.windows(2) {
            assert_eq!(pair[0].right(), pair[1].left);
        }
        drop(app.view());
    }

    #[test]
    fn pointing_anywhere_in_a_frame_opens_its_strip() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let (container, chain) = filled(&mut app);
        let row = app.device_row().unwrap();
        let (card, frame) = (row.card(container).unwrap(), row.frames[0]);

        // Over the list of chains, the panel's cards and its right edge alike.
        for x in [card.left + 1.0, card.right() + 40.0, frame.right - 1.0] {
            point(&mut app, Some(x));
            assert_eq!(strips(&app), [(chain, true)], "at {x}");
        }
        point(&mut app, Some(frame.right + 40.0));
        assert_eq!(strips(&app), [(chain, false)]);
    }

    #[test]
    fn the_innermost_frame_takes_the_pointer() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let (_, outer) = filled(&mut app);
        // Only `arc`, or an old project, puts a container inside one.
        let inner = effect_container(&mut app, DeviceTarget::Chain(outer));
        let chain = app.open_chain(inner).unwrap();
        gain(&mut app, DeviceTarget::Chain(chain));

        let row = app.device_row().unwrap();

        let card = row.card(inner).unwrap();
        assert_eq!(row.strip_at(card.left + 1.0), Some(chain));
        assert_eq!(row.strip_at(card.left - 10.0), Some(outer));
    }

    #[test]
    fn the_strip_left_behind_closes_while_the_next_opens() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let (first, first_chain) = filled(&mut app);
        let second = effect_container(&mut app, DeviceTarget::Master);
        let second_chain = app.open_chain(second).unwrap();
        gain(&mut app, DeviceTarget::Chain(second_chain));
        let row = app.device_row().unwrap();
        let inside = |id| row.card(id).unwrap().left + 1.0;
        let (a, b) = (inside(first), inside(second));

        point(&mut app, Some(a));
        // Long enough for the strip to be on its way when it is left.
        std::thread::sleep(std::time::Duration::from_millis(50));
        point(&mut app, Some(b + 60.0));

        let found = strips(&app);
        assert!(found.contains(&(second_chain, true)), "{found:?}");
        assert!(!found.contains(&(first_chain, true)), "{found:?}");
    }

    #[test]
    fn no_strip_opens_during_a_drag() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let (container, _) = filled(&mut app);
        let loose = gain(&mut app, DeviceTarget::Master);
        let at_rest = app.device_row().unwrap();
        let x = at_rest.card(container).unwrap().left + 1.0;

        let _ = app.update(Message::Dock(DockMessage::ReorderStart(loose)));
        app.view.effect_strips = vec![(at_rest.frames[0].chain, iced::Animation::new(true))];

        assert_eq!(app.device_row().unwrap().frames, at_rest.frames);
        point(&mut app, Some(x));
        assert_eq!(app.device_row().unwrap().frames, at_rest.frames);
    }

    #[test]
    fn a_dragged_container_lands_outside_another() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let master = DeviceTarget::Master;
        let (_, chain) = filled(&mut app);
        let other = effect_container(&mut app, master);

        let row = app.device_row().unwrap();

        let state = app.session.as_ref().unwrap().state();
        let over = row.frames[0].panel_right - 20.0;
        assert_eq!(row.landing(state, master, other, over).0, master);
        let plain = state.chains[&chain].devices[0];
        assert_eq!(
            row.landing(state, master, plain, over).0,
            DeviceTarget::Chain(chain)
        );
    }

    #[test]
    fn a_folded_or_split_container_is_its_own_frame() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let (container, _) = filled(&mut app);
        app.view.folded_containers.insert(container);

        let row = app.device_row().unwrap();

        let card = row.card(container).unwrap();
        let framed = layout::CONTAINER_CARD_WIDTH + 2.0 * layout::EFFECT_PADDING;
        assert_eq!((card.left, card.width), (layout::DOCK_PADDING, framed));
        assert_eq!(
            row.insets(card),
            (-layout::EFFECT_PADDING, -layout::EFFECT_PADDING)
        );
        drop(app.view());
    }
}
