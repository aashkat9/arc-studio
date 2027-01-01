//! Where everything in the row of device cards is: the cards, the gaps a dragged card can
//! land in, the frames of the open chains and their + slots. Drawing, dragging, scrolling,
//! menus and the picker all read it, so they cannot disagree. It holds no widgets.

use daw_model::{
    ChainId, DeviceCategory, DeviceId, DeviceInstance, DeviceKind, DeviceTarget, ProjectState,
    TrackId,
};

use crate::app::App;
use crate::layout;

use super::{chain_of, generator_of};

/// The narrow + at the end of an open chain.
pub(crate) const SLOT_WIDTH: f32 = 28.0;
/// The "+ Layer" tab and the space between it and the instrument's card.
pub(crate) const LAYER_TAB_WIDTH: f32 = 46.0;
/// Around the cards of an outermost frame. Each frame inside is this much smaller, down to it.
const FRAME_PADDING: f32 = 6.0;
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
    Gap {
        owner: DeviceTarget,
        index: usize,
        /// Whether an effect may be added there.
        insert: bool,
    },
    /// The + that adds an effect to an open chain.
    Slot(ChainId),
    /// "+ Layer" beside a track's only instrument.
    LayerTab(TrackId),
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
}

#[derive(Debug, Default, PartialEq)]
pub(crate) struct DeviceRow {
    pub items: Vec<Placed>,
    /// Outer frames come before the ones inside them.
    pub frames: Vec<Frame>,
    /// Where the Add effect card after the last device starts.
    pub add_left: f32,
}

impl DeviceRow {
    /// The width of everything in the row, with the padding at both ends.
    pub(crate) fn width(&self) -> f32 {
        self.add_left + layout::ADD_CARD_WIDTH + layout::DOCK_PADDING
    }

    pub(crate) fn card(&self, device: DeviceId) -> Option<Placed> {
        self.items.iter().copied().find(
            |placed| matches!(placed.item, Item::Card { device: found, .. } if found == device),
        )
    }

    pub(crate) fn cards(&self) -> impl Iterator<Item = (DeviceId, Placed)> + '_ {
        self.items.iter().filter_map(|placed| match placed.item {
            Item::Card { device, .. } => Some((device, *placed)),
            Item::Gap { .. } | Item::Slot(_) | Item::LayerTab(_) => None,
        })
    }

    /// How far below a card's usual top, and above its usual bottom, `placed` sits. Each open
    /// effect container around it takes a header, and its well a little more.
    pub(crate) fn insets(&self, placed: Placed) -> (f32, f32) {
        let (mut top, mut bottom) = (0.0, 0.0);
        for frame in &self.frames {
            let Some((card_left, card_right)) = frame.head else {
                continue;
            };
            if placed.left == card_left {
                top += layout::FRAME_HEADER_HEIGHT;
            } else if placed.left >= card_right && placed.right() <= frame.right {
                top += layout::FRAME_HEADER_HEIGHT + layout::WELL_PADDING;
                bottom += layout::WELL_PADDING;
            }
        }
        (top, bottom)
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
        let owner = self
            .frames
            .iter()
            .rfind(|frame| x >= frame.left && x < frame.right && !inside_dragged(frame))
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
                Item::Gap { .. } | Item::Slot(_) | Item::LayerTab(_) => false,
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
    hovered: Option<(DeviceTarget, usize)>,
) -> DeviceRow {
    let mut builder = Builder {
        state,
        open,
        width,
        hovered,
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
    hovered: Option<(DeviceTarget, usize)>,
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

    /// A gap `width` wide, or wider under the pointer. Nothing goes ahead of an instrument,
    /// and the strip after an open chain stands for the gap at its end.
    fn gap(&mut self, owner: DeviceTarget, index: usize, width: f32) {
        let first = usize::from(generator_of(self.state, owner).is_some());
        let len = chain_of(self.state, owner).map_or(0, |chain| chain.len());
        let ends_a_frame = matches!(owner, DeviceTarget::Chain(_)) && index == len;
        let insert = index >= first && !ends_a_frame;
        let width = if insert && self.hovered == Some((owner, index)) {
            layout::OPEN_GAP
        } else {
            width
        };
        self.push(
            Item::Gap {
                owner,
                index,
                insert,
            },
            width,
        );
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
                self.push(Item::LayerTab(track), LAYER_TAB_WIDTH);
            }
            let card = Item::Card {
                device: device.id,
                owner,
                index,
            };
            self.push(card, (self.width)(device));
            if matches!(device.kind, DeviceKind::Container(_))
                && let Some(chain) = (self.open)(device.id)
            {
                self.frame(device.id, chain, depth);
            }
        }
        if !devices.is_empty() {
            self.gap(owner, devices.len(), layout::CARD_GAP);
        }
    }

    fn frame(&mut self, container: DeviceId, chain: ChainId, depth: u8) {
        let owner = DeviceTarget::Chain(chain);
        let padding = (FRAME_PADDING - FRAME_STEP * f32::from(depth)).max(FRAME_STEP);
        let is_empty = chain_of(self.state, owner).is_none_or(<[DeviceId]>::is_empty);
        let head = self
            .row
            .card(container)
            .filter(|_| {
                let found = self.state.devices.get(&container);
                found.is_some_and(|found| found.category() == DeviceCategory::Effect)
            })
            .map(|card| (card.left, card.right()));
        // The first gap of a chain with devices is the one before its first card. An empty
        // chain has only the gap before its slot.
        self.gap(owner, 0, layout::CARD_GAP);
        let at = self.row.frames.len();
        self.row.frames.push(Frame {
            chain,
            container,
            left: self.x - padding,
            right: self.x,
            head,
            padding,
        });
        if !is_empty {
            self.chain(owner, depth + 1);
        }
        self.push(Item::Slot(chain), SLOT_WIDTH);
        self.row.frames[at].right = self.x + padding;
    }
}

impl App {
    /// The chain shown beside `container`, whether or not it is folded. In a track's own
    /// instrument container it plays the part the piano roll writes for, and the stored
    /// choice only decides between layered chains.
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
        let hovered = self
            .view
            .hovered_gap
            .filter(|_| self.view.device_drag.is_none());
        let width = |device: &DeviceInstance| self.card_width(state, device);
        Some(layout(state, target, &open, &width, hovered))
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

        assert_eq!(spans(&row), [(10.0, 180.0), (188.0, 358.0)]);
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
        assert!(around.right > slot.unwrap().right());
        // The inner frame, around its own card, stays inside the outer well.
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
                .filter(|placed| matches!(placed.item, Item::LayerTab(_)))
                .count()
        };
        app.view.dock_target = Some(DeviceTarget::Track(track));
        assert_eq!(tabs(&app), 1);
        app.view.dock_target = Some(DeviceTarget::Master);
        gain(&mut app, DeviceTarget::Master);
        assert_eq!(tabs(&app), 0);

        app.view.dock_target = Some(DeviceTarget::Track(track));
        let before = app.session.as_ref().unwrap().state().clone();
        let _ = app.update(Message::Dock(DockMessage::AddFirstLayer(track)));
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
        assert_eq!(frame.left, card.left - 6.0);
        // An instrument rack's card is not inside its frame.
        assert_eq!(frame.head, None);
        assert!(row.card(after).unwrap().left > frame.right);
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
    fn a_hovered_gap_opens_to_the_right_of_where_it_was() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let master = DeviceTarget::Master;
        app.view.dock_target = Some(master);
        gain(&mut app, master);
        gain(&mut app, master);
        let gap = |app: &App| {
            let row = app.device_row().unwrap();
            row.items
                .iter()
                .copied()
                .find(|placed| {
                    matches!(placed.item, Item::Gap { owner, index: 1, .. } if owner == master)
                })
                .unwrap()
        };
        let closed = gap(&app);

        app.view.hovered_gap = Some((master, 1));

        let open = gap(&app);
        assert_eq!((closed.width, open.width), (8.0, layout::OPEN_GAP));
        assert_eq!(open.left, closed.left);
    }

    #[test]
    fn no_gap_opens_while_a_card_is_dragged() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let master = DeviceTarget::Master;
        app.view.dock_target = Some(master);
        let first = gain(&mut app, master);
        gain(&mut app, master);
        app.view.hovered_gap = Some((master, 1));
        let _ = app.update(Message::Dock(DockMessage::ReorderStart(first)));

        let row = app.device_row().unwrap();

        let opened = row.items.iter().any(|placed| {
            matches!(placed.item, Item::Gap { .. }) && placed.width == layout::OPEN_GAP
        });
        assert!(!opened);
    }

    #[test]
    fn no_gap_opens_ahead_of_an_instrument() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        // An instrument track, whose instrument is in a container.
        wrap(&mut app);
        let target = app.view.dock_target.unwrap();
        gain(&mut app, target);
        app.view.hovered_gap = Some((target, 0));

        let row = app.device_row().unwrap();

        let lead = row.items[0];
        assert!(matches!(
            lead.item,
            Item::Gap {
                index: 0,
                insert: false,
                ..
            }
        ));
        assert_eq!(lead.width, layout::DOCK_PADDING);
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
        assert_eq!(padding, [6.0, 4.0]);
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
        // A chain layered on the same part is opened by the stored choice.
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
}
