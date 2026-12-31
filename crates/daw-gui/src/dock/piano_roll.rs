//! The piano roll: a MIDI clip's notes on a grid of keys against project time, with their
//! velocities underneath. The canvas turns pointer events into messages; the maths is in
//! `piano_roll_math`.

mod actions;
mod draw;

use std::collections::BTreeSet;
use std::ops::Range;

use daw_model::{
    Clip, ClipId, MidiClip, MidiPart, NoteId, PPQN, PartNumber, PlacementId, ProjectState, Tick,
    TickRange, TrackId, loop_passes, loops,
};
use iced::widget::canvas::{self, Action, Canvas, Geometry};
use iced::widget::{Space, container, row, stack};
use iced::{
    Alignment, Element, Length, Padding, Point, Rectangle, Renderer, Theme, keyboard, mouse,
};

use crate::app::{App, Message};
use crate::piano_roll_math::{
    KEYS_WIDTH, LANE_HEIGHT, ROW_HEIGHT, RULER_HEIGHT, RollAxes, Zone, cell_start, note_hit,
    notes_in_box, notes_on_path, velocity_targets,
};
use crate::theme::{self, Icon};
use crate::timeline_hit::{Edge, PLAYHEAD_HANDLE, dragged_tick, grab_offset};
use crate::timeline_math::{Snap, SnapSetting, Viewport, effective_snap};
use crate::toolbar::snap_controls;
use crate::wheel::{self, Wheel};

/// A quarter note is 96 px wide, so a sixteenth is easy to hit.
const DEFAULT_PX_PER_TICK: f64 = 0.1;
const DEFAULT_VELOCITY: u8 = 100;
const MIDDLE_C: u8 = 60;
/// The range of the vertical zoom.
const MIN_ROW_HEIGHT: f32 = 10.0;
const MAX_ROW_HEIGHT: f32 = 30.0;
/// How much one pixel of a Ctrl+middle drag stretches the rows.
const ROW_ZOOM_PER_PX: f32 = 1.01;
/// How far the pointer must travel before a press on a note drags it.
const DRAG_THRESHOLD_PX: f32 = 3.0;

#[derive(Debug, Clone)]
pub enum PianoRollMessage {
    /// A press in another clip of the track: it becomes the edited one, then `then` applies.
    On {
        placement: PlacementId,
        then: Box<PianoRollMessage>,
    },
    /// A press on empty grid: a note in the cell at `tick`. `pointer` is where the press was,
    /// for the drag that may follow. Both are clip ticks.
    Draw {
        tick: u64,
        pointer: u64,
        pitch: u8,
    },
    Grab {
        note: NoteId,
        /// The side that was grabbed, or `None` for the middle.
        edge: Option<Edge>,
        tick: u64,
        duplicate: bool,
    },
    /// The pointer of a press that drew or grabbed has moved.
    DragTo {
        tick: u64,
        pitch: u8,
        snap: Snap,
        /// The project tick of the clip's start in the pass that was pressed.
        origin: i64,
    },
    Erase(Vec<NoteId>),
    Select(BTreeSet<NoteId>),
    SetVelocity {
        notes: Vec<NoteId>,
        velocity: u8,
    },
    PressKey(u8),
    Released,
    SetSnap(Snap),
    /// The magnet: snapping on or off.
    ToggleSnap,
    /// Vertical zoom that keeps the key at canvas height `anchor_y` in place.
    ZoomRows {
        factor: f32,
        anchor_y: f32,
    },
    Scrolled {
        dx_px: f32,
        dy_px: f32,
    },
    /// `anchor_x` is measured from the grid's left edge.
    Zoomed {
        factor: f64,
        anchor_x: f32,
    },
}

/// What the piano roll is looking at and what it will do next. None of it is saved.
#[derive(Debug)]
pub struct PianoRollState {
    /// `scroll_x_ticks` is in project time and `scroll_y_px` counts down from the top key.
    pub viewport: Viewport,
    pub snap: SnapSetting,
    pub row_height: f32,
    pub selected: BTreeSet<NoteId>,
    /// The length and velocity of the next note drawn: those of the note last touched.
    pub next_length: Tick,
    pub next_velocity: u8,
    /// The placement on screen and the project tick of its clip's start.
    pub shown: Option<(PlacementId, i64)>,
    pub(crate) drag: Option<actions::NoteDrag>,
    /// The placement a press is editing, once it has opened an undo step for its release to
    /// close.
    pub(crate) editing: Option<PlacementId>,
    /// The key being auditioned.
    pub audition: Option<u8>,
}

impl Default for PianoRollState {
    fn default() -> Self {
        Self {
            viewport: Viewport {
                scroll_x_ticks: 0.0,
                px_per_tick: DEFAULT_PX_PER_TICK,
                scroll_y_px: 0.0,
            },
            snap: SnapSetting {
                step: Snap::Sixteenth,
                on: true,
            },
            row_height: ROW_HEIGHT,
            selected: BTreeSet::new(),
            next_length: Tick(PPQN),
            next_velocity: DEFAULT_VELOCITY,
            shown: None,
            drag: None,
            editing: None,
            audition: None,
        }
    }
}

/// A MIDI placement of the track being edited, and its clip.
#[derive(Clone)]
pub(crate) struct ShownClip<'a> {
    pub placement: PlacementId,
    pub track: TrackId,
    pub clip_id: ClipId,
    pub clip: &'a MidiClip,
    /// The part shown and edited: the one the track's first instrument plays.
    pub part: PartNumber,
    /// The project tick of the clip's start in its first pass, negative for a placement
    /// trimmed past it.
    pub origin: i64,
    /// The project ticks the placement covers.
    pub range: TickRange,
    /// How far into the clip the placement starts.
    offset: u64,
}

impl<'a> ShownClip<'a> {
    /// The notes and controllers shown and edited.
    pub fn contents(&self) -> &'a MidiPart {
        self.clip.part(self.part)
    }

    /// Whether the placement reaches the clip's end and starts it again.
    pub fn looped(&self) -> bool {
        loops(self.offset, self.range.length(), self.clip.length)
    }

    /// Each repeat of the clip in the placement: the project tick of the clip's start in it,
    /// and the clip ticks it plays.
    pub fn passes(&self) -> impl Iterator<Item = (i64, Range<u64>)> + '_ {
        loop_passes(self.offset, self.range.length(), self.clip.length).map(|pass| {
            let origin = (self.range.start.0 + pass.at).cast_signed();
            (origin - pass.ticks.start.cast_signed(), pass.ticks)
        })
    }

    pub fn covers(&self, tick: u64) -> bool {
        self.range.start.0 <= tick && tick < self.range.end.0
    }

    /// The clip's origin in the pass at a project tick.
    fn origin_at(&self, tick: u64) -> i64 {
        self.passes()
            .take_while(|(origin, ticks)| origin + ticks.start.cast_signed() <= tick.cast_signed())
            .last()
            .map_or(self.origin, |(origin, _)| origin)
    }
}

/// The part the first instrument of `track` plays, or part 1 when it has none.
pub(crate) fn first_part(state: &ProjectState, track: TrackId) -> PartNumber {
    state
        .parts_played(track)
        .first()
        .copied()
        .unwrap_or_default()
}

fn clip_on(state: &ProjectState, id: PlacementId) -> Option<ShownClip<'_>> {
    let placement = state.placements.get(&id)?;
    let clip = state.clips.get(&placement.clip).and_then(Clip::as_midi)?;
    let offset = placement.source_offset_ticks % clip.length.0.max(1);
    Some(ShownClip {
        placement: id,
        track: placement.track,
        clip_id: placement.clip,
        clip,
        part: first_part(state, placement.track),
        origin: placement.range.start.0.cast_signed() - offset.cast_signed(),
        range: placement.range,
        offset,
    })
}

/// Every MIDI placement on a track, the earliest first.
fn track_clips(state: &ProjectState, track: TrackId) -> Vec<ShownClip<'_>> {
    let mut clips: Vec<ShownClip<'_>> = state
        .placements
        .iter()
        .filter(|(_, placement)| placement.track == track)
        .filter_map(|(id, _)| clip_on(state, *id))
        .collect();
    clips.sort_by_key(|clip| clip.range.start);
    clips
}

/// The clip of the selected placement, which is the one being edited.
pub(crate) fn shown_clip(app: &App) -> Option<ShownClip<'_>> {
    let state = app.session.as_ref()?.state();
    clip_on(state, app.view.selected_placement?)
}

/// The height the rows show through, between the ruler and the velocity lane.
fn grid_height(dock_height: f32) -> f32 {
    dock_height - RULER_HEIGHT - LANE_HEIGHT
}

fn max_scroll_y(row_height: f32, grid_height: f32) -> f32 {
    128.0 * row_height - grid_height
}

impl PianoRollState {
    fn zoom_rows(&mut self, factor: f32, anchor_y: f32, grid_height: f32) {
        let in_grid = (anchor_y - RULER_HEIGHT).clamp(0.0, grid_height);
        let rows_above = (in_grid + self.viewport.scroll_y_px) / self.row_height;
        self.row_height = (self.row_height * factor).clamp(MIN_ROW_HEIGHT, MAX_ROW_HEIGHT);
        let scroll = rows_above * self.row_height - in_grid;
        self.viewport.scroll_y_px = scroll.clamp(0.0, max_scroll_y(self.row_height, grid_height));
    }
}

/// The scroll that puts the middle of the part's notes, or middle C, in the middle.
fn centered_scroll_y(part: &MidiPart, row_height: f32, grid_height: f32) -> f32 {
    let pitches = || part.notes.values().map(|note| note.pitch);
    let middle = match (pitches().min(), pitches().max()) {
        (Some(low), Some(high)) => low.midpoint(high),
        _ => MIDDLE_C,
    };
    let row_center = (f32::from(127 - middle) + 0.5) * row_height;
    (row_center - grid_height / 2.0).clamp(0.0, max_scroll_y(row_height, grid_height))
}

impl App {
    /// Keeps the rows filling the grid after the dock changed height.
    pub(crate) fn clamp_piano_roll_scroll(&mut self) {
        let grid_height = grid_height(self.dock_height());
        let roll = &mut self.view.piano_roll;
        roll.viewport.scroll_y_px = roll
            .viewport
            .scroll_y_px
            .min(max_scroll_y(roll.row_height, grid_height));
    }

    /// Keeps the piano roll on the selected clip after anything that may have changed which
    /// one it is, where it sits or what is in it.
    pub(crate) fn sync_piano_roll(&mut self) {
        let shown = shown_clip(self).map(|shown| {
            let kept: BTreeSet<NoteId> = self
                .view
                .piano_roll
                .selected
                .iter()
                .copied()
                .filter(|id| shown.contents().notes.contains_key(id))
                .collect();
            let scroll_y = centered_scroll_y(
                shown.contents(),
                self.view.piano_roll.row_height,
                grid_height(self.dock_height()),
            );
            (
                shown.placement,
                shown.origin,
                shown.range.start,
                scroll_y,
                kept,
            )
        });
        // A press cannot carry over to another clip.
        let new_placement = shown.as_ref().map(|shown| shown.0);
        if new_placement != self.view.piano_roll.shown.map(|shown| shown.0) {
            self.release_piano_roll();
        }
        let roll = &mut self.view.piano_roll;
        let Some((placement, origin, start, scroll_y, kept)) = shown else {
            roll.shown = None;
            roll.selected.clear();
            return;
        };
        match roll.shown {
            Some((old, old_origin)) if old == placement => {
                let moved = (origin - old_origin) as f64;
                let scrolled = roll.viewport.scroll_x_ticks + moved;
                roll.viewport.scroll_x_ticks = scrolled.max(0.0);
                roll.selected = kept;
            }
            _ => {
                roll.viewport.scroll_x_ticks = start.0 as f64;
                roll.viewport.scroll_y_px = scroll_y;
                roll.selected.clear();
            }
        }
        roll.shown = Some((placement, origin));
    }
}

/// The clip's track and note count on the left of the dock bar, and the snap after them.
pub(crate) fn bar_items<'a>(app: &'a App, shown: &ShownClip<'a>) -> Element<'a, Message> {
    let name = app
        .session
        .as_ref()
        .and_then(|session| session.state().tracks.get(&shown.track))
        .map_or_else(String::new, |track| track.name.clone());
    let count = match shown.contents().notes.len() {
        1 => "1 note".to_owned(),
        count => format!("{count} notes"),
    };
    let [magnet, snap] = snap_controls(
        app.view.piano_roll.snap,
        Snap::PIANO_ROLL,
        Message::PianoRoll(PianoRollMessage::ToggleSnap),
        |snap| Message::PianoRoll(PianoRollMessage::SetSnap(snap)),
    );
    row![
        theme::icon(Icon::Piano),
        theme::body(name).font(theme::SEMIBOLD_FONT),
        Space::new().width(8),
        theme::label(count).color(theme::TEXT_MUTED),
        Space::new().width(Length::Fill),
        magnet,
        snap,
    ]
    .spacing(8)
    .align_y(Alignment::Center)
    .width(Length::Fill)
    .into()
}

/// What to say about notes the roll does not show, because it shows part `shown` only.
fn other_parts_notice(clip: &MidiClip, shown: PartNumber) -> Option<String> {
    let others = clip
        .parts
        .iter()
        .filter(|(number, part)| **number != shown && !part.notes.is_empty())
        .count();
    match others {
        0 => None,
        1 => Some("This clip has notes for 1 other part.".to_owned()),
        count => Some(format!("This clip has notes for {count} other parts.")),
    }
}

/// The notice at the top right of the grid, under the ruler. Presses go through it to the
/// canvas, and it is empty without a notice, so the canvas keeps its state either way.
fn notice_layer<'a>(shown: &ShownClip) -> Element<'a, Message> {
    let Some(notice) = other_parts_notice(shown.clip, shown.part) else {
        return Space::new().into();
    };
    let info = theme::icon(Icon::Info)
        .size(theme::SMALL_GLYPH_SIZE)
        .color(theme::CYCLE);
    let card = container(
        row![info, theme::label(notice)]
            .spacing(10)
            .align_y(Alignment::Center),
    )
    .padding([7, 12])
    .style(theme::card(theme::PANEL, 6.0));
    container(card)
        .align_right(Length::Fill)
        .padding(Padding {
            top: RULER_HEIGHT + 8.0,
            right: 14.0,
            bottom: 0.0,
            left: 14.0,
        })
        .into()
}

pub(crate) fn view<'a>(app: &'a App, shown: ShownClip<'a>) -> Element<'a, Message> {
    let notice = notice_layer(&shown);
    let canvas = Canvas::new(PianoRoll { app, shown })
        .width(Length::Fill)
        .height(Length::Fill);
    stack![canvas, notice].into()
}

struct PianoRoll<'a> {
    app: &'a App,
    shown: ShownClip<'a>,
}

#[derive(Default)]
pub(crate) struct RollCanvasState {
    modifiers: keyboard::Modifiers,
    drag: Option<Drag>,
    /// The placement the drag works on, and its clip's origin in the pass that was pressed.
    target: Option<(PlacementId, i64)>,
}

/// What the button now held down is doing. Points are from the canvas's top left.
#[derive(Debug, Clone, Copy)]
enum Drag {
    /// The playhead follows the pointer. `grab_offset` is how many ticks the pointer was after
    /// it when it took hold.
    Playhead { grab_offset: i64, last: Tick },
    /// Drawing, moving or resizing. Nothing moves until the pointer has left `from`.
    Notes {
        from: Point,
        moved: bool,
        edge: Option<Edge>,
    },
    /// A box selection with corners `from` and `to`.
    Box { from: Point, to: Point },
    /// The right button: erases what the pointer crosses. `last` is its previous position.
    Erase { last: Point },
    /// Playing the keyboard. `pitch` is the key held.
    Keys { pitch: u8 },
    /// Sweeping the velocity lane, last at column `last_x`.
    Velocity { last_x: f32 },
    /// The middle button: the view follows the pointer.
    Pan { last: Point },
    /// Ctrl and the middle button: dragging up or down zooms the rows around `anchor_y`.
    RowZoom { anchor_y: f32, last_y: f32 },
}

impl Drag {
    fn button(self) -> mouse::Button {
        match self {
            Drag::Erase { .. } => mouse::Button::Right,
            Drag::Pan { .. } | Drag::RowZoom { .. } => mouse::Button::Middle,
            Drag::Playhead { .. }
            | Drag::Notes { .. }
            | Drag::Box { .. }
            | Drag::Keys { .. }
            | Drag::Velocity { .. } => mouse::Button::Left,
        }
    }
}

impl PianoRoll<'_> {
    fn axes(&self, size: iced::Size, origin: i64) -> RollAxes {
        RollAxes {
            viewport: self.app.view.piano_roll.viewport,
            size,
            origin,
            row_height: self.app.view.piano_roll.row_height,
        }
    }

    /// The project tick under a canvas column.
    fn tick_at(&self, size: iced::Size, x: f32) -> u64 {
        self.axes(size, 0).x_to_tick(x)
    }

    /// The other MIDI placements of the edited clip's track.
    fn neighbours(&self) -> Vec<ShownClip<'_>> {
        let Some(session) = self.app.session.as_ref() else {
            return Vec::new();
        };
        let mut clips = track_clips(session.state(), self.shown.track);
        clips.retain(|clip| clip.placement != self.shown.placement);
        clips
    }

    /// The placement a press at a project tick is for: the edited one where it covers the
    /// tick, else another on the track, else the edited one again.
    fn clip_under(&self, tick: u64) -> ShownClip<'_> {
        if self.shown.covers(tick) {
            return self.shown.clone();
        }
        let neighbour = self
            .neighbours()
            .into_iter()
            .rfind(|clip| clip.covers(tick));
        neighbour.unwrap_or_else(|| self.shown.clone())
    }

    /// The placement a drag started on.
    fn dragged_clip(&self, placement: PlacementId) -> Option<ShownClip<'_>> {
        if placement == self.shown.placement {
            return Some(self.shown.clone());
        }
        clip_on(self.app.session.as_ref()?.state(), placement)
    }

    /// The notes selected in a clip. Only the edited one has a selection.
    fn selected_in(&self, clip: &ShownClip) -> BTreeSet<NoteId> {
        if clip.placement == self.shown.placement {
            self.app.view.piano_roll.selected.clone()
        } else {
            BTreeSet::new()
        }
    }
}

fn publish(message: PianoRollMessage) -> Option<Action<Message>> {
    Some(Action::publish(Message::PianoRoll(message)).and_capture())
}

/// Whether a looped clip has nothing to press at a tick: unlike a single pass, it cannot be
/// drawn on outside its placement.
fn outside_loop(clip: &ShownClip, tick: u64) -> bool {
    clip.looped() && !clip.covers(tick)
}

impl PianoRoll<'_> {
    /// Publishes what a press asks of `target`, switching to it first if need be.
    fn publish_on(&self, target: &ShownClip, message: PianoRollMessage) -> Option<Action<Message>> {
        if target.placement == self.shown.placement {
            return publish(message);
        }
        publish(PianoRollMessage::On {
            placement: target.placement,
            then: Box::new(message),
        })
    }

    fn pressed(
        &self,
        state: &mut RollCanvasState,
        size: iced::Size,
        button: mouse::Button,
        position: Point,
    ) -> Option<Action<Message>> {
        let zone = self.axes(size, self.shown.origin).zone_at(position);
        let tick = self.tick_at(size, position.x);
        let target = self.clip_under(tick);
        let axes = self.axes(size, target.origin_at(tick));
        state.target = Some((target.placement, axes.origin));
        match (button, zone) {
            (mouse::Button::Middle, _) if state.modifiers.control() => {
                state.drag = Some(Drag::RowZoom {
                    anchor_y: position.y,
                    last_y: position.y,
                });
                Some(Action::capture())
            }
            (mouse::Button::Middle, _) => {
                state.drag = Some(Drag::Pan { last: position });
                Some(Action::capture())
            }
            (mouse::Button::Right, Zone::Grid) => {
                state.drag = Some(Drag::Erase { last: position });
                let notes = notes_on_path(target.contents(), &axes, position, position);
                if notes.is_empty() || outside_loop(&target, tick) {
                    return Some(Action::capture());
                }
                self.publish_on(&target, PianoRollMessage::Erase(notes))
            }
            (mouse::Button::Left, Zone::Ruler) if position.x >= KEYS_WIDTH => {
                self.ruler_pressed(state, position.x)
            }
            (mouse::Button::Left, Zone::Keys) => {
                let pitch = axes.y_to_pitch(position.y);
                state.drag = Some(Drag::Keys { pitch });
                publish(PianoRollMessage::PressKey(pitch))
            }
            (mouse::Button::Left, Zone::Velocity) if position.x >= KEYS_WIDTH => {
                state.drag = Some(Drag::Velocity { last_x: position.x });
                self.sweep_velocity(&target, &axes, position.x, position)
            }
            (mouse::Button::Left, Zone::Grid) => self.grid_pressed(state, &target, &axes, position),
            _ => None,
        }
    }

    /// A press on the line takes hold of it where it is; one elsewhere on the ruler brings
    /// it there.
    fn ruler_pressed(&self, state: &mut RollCanvasState, x: f32) -> Option<Action<Message>> {
        let viewport = &self.app.view.piano_roll.viewport;
        let playhead = self.app.playhead();
        let on_line = (x - KEYS_WIDTH - viewport.tick_to_x(playhead)).abs() <= PLAYHEAD_HANDLE;
        let grab_offset = if on_line {
            grab_offset(viewport, x - KEYS_WIDTH, playhead)
        } else {
            0
        };
        let tick = self.playhead_at(state, x, grab_offset)?;
        state.drag = Some(Drag::Playhead {
            grab_offset,
            last: tick,
        });
        Some(Action::publish(Message::Seek(tick)).and_capture())
    }

    /// Where a dragged playhead goes with the pointer at canvas column `x`.
    fn playhead_at(&self, state: &RollCanvasState, x: f32, grab_offset: i64) -> Option<Tick> {
        let signatures = &self.app.session.as_ref()?.state().time_signatures;
        let viewport = &self.app.view.piano_roll.viewport;
        let snap = self.snap(state);
        Some(dragged_tick(
            signatures,
            viewport,
            x - KEYS_WIDTH,
            grab_offset,
            snap,
        ))
    }

    fn grid_pressed(
        &self,
        state: &mut RollCanvasState,
        target: &ShownClip,
        axes: &RollAxes,
        position: Point,
    ) -> Option<Action<Message>> {
        if state.modifiers.control() {
            state.drag = Some(Drag::Box {
                from: position,
                to: position,
            });
            let notes = notes_in_box(target.contents(), axes, position, position);
            return self.publish_on(target, PianoRollMessage::Select(notes));
        }
        let project_tick = self.tick_at(axes.size, position.x);
        if outside_loop(target, project_tick) {
            return Some(Action::capture());
        }
        // Left of the clip's start there is nowhere to draw: the note would land further on.
        let before_clip = position.x < axes.tick_to_x(0);
        let tick = axes.x_to_tick(position.x);
        let drag = |edge| Drag::Notes {
            from: position,
            moved: false,
            edge,
        };
        if let Some(hit) = note_hit(target.contents(), axes, position) {
            state.drag = Some(drag(hit.edge));
            return self.publish_on(
                target,
                PianoRollMessage::Grab {
                    note: hit.note,
                    edge: hit.edge,
                    tick,
                    duplicate: state.modifiers.shift(),
                },
            );
        }
        if before_clip {
            return Some(Action::capture());
        }
        let session = self.app.session.as_ref()?;
        state.drag = Some(drag(None));
        self.publish_on(
            target,
            PianoRollMessage::Draw {
                tick: cell_start(
                    &session.state().time_signatures,
                    axes.origin,
                    tick,
                    self.snap(state),
                ),
                pointer: tick,
                pitch: axes.y_to_pitch(position.y),
            },
        )
    }

    /// The snap to use now: the chosen one, or none while Alt is held.
    fn snap(&self, state: &RollCanvasState) -> Snap {
        effective_snap(
            self.app.view.piano_roll.snap.effective(),
            state.modifiers.alt(),
        )
    }

    fn sweep_velocity(
        &self,
        target: &ShownClip,
        axes: &RollAxes,
        from_x: f32,
        position: Point,
    ) -> Option<Action<Message>> {
        let selected = self.selected_in(target);
        let notes = velocity_targets(target.contents(), axes, from_x, position.x, &selected);
        if notes.is_empty() || outside_loop(target, self.tick_at(axes.size, position.x)) {
            return Some(Action::capture());
        }
        self.publish_on(
            target,
            PianoRollMessage::SetVelocity {
                notes,
                velocity: axes.y_to_velocity(position.y),
            },
        )
    }

    fn dragged(
        &self,
        state: &mut RollCanvasState,
        size: iced::Size,
        position: Point,
    ) -> Option<Action<Message>> {
        let (placement, origin) = state.target?;
        let target = self.dragged_clip(placement)?;
        // A move, a resize and a box stay in the pass they started in. Erasing and sweeping
        // follow the pointer from pass to pass.
        let tick = self.tick_at(size, position.x);
        let pressed = self.axes(size, origin);
        let under = self.axes(size, target.origin_at(tick));
        match state.drag? {
            Drag::Playhead { grab_offset, last } => {
                let tick = self.playhead_at(state, position.x, grab_offset)?;
                if tick == last {
                    return Some(Action::capture());
                }
                state.drag = Some(Drag::Playhead {
                    grab_offset,
                    last: tick,
                });
                Some(Action::publish(Message::Seek(tick)).and_capture())
            }
            Drag::Notes { from, moved, edge } => {
                if !moved && from.distance(position) < DRAG_THRESHOLD_PX {
                    return Some(Action::capture());
                }
                state.drag = Some(Drag::Notes {
                    from,
                    moved: true,
                    edge,
                });
                publish(PianoRollMessage::DragTo {
                    tick: pressed.x_to_tick(position.x),
                    pitch: pressed.y_to_pitch(position.y),
                    snap: self.snap(state),
                    origin,
                })
            }
            Drag::Box { from, .. } => {
                let position = pressed.clamp_to_grid(position);
                state.drag = Some(Drag::Box { from, to: position });
                let notes = notes_in_box(target.contents(), &pressed, from, position);
                self.publish_on(&target, PianoRollMessage::Select(notes))
            }
            Drag::Erase { last } => {
                let position = under.clamp_to_grid(position);
                state.drag = Some(Drag::Erase { last: position });
                let notes = notes_on_path(target.contents(), &under, last, position);
                if notes.is_empty() || outside_loop(&target, tick) {
                    return Some(Action::capture());
                }
                self.publish_on(&target, PianoRollMessage::Erase(notes))
            }
            Drag::Keys { pitch } => {
                let next = under.y_to_pitch(position.y);
                if next == pitch {
                    return Some(Action::capture());
                }
                state.drag = Some(Drag::Keys { pitch: next });
                publish(PianoRollMessage::PressKey(next))
            }
            Drag::Velocity { last_x } => {
                state.drag = Some(Drag::Velocity { last_x: position.x });
                self.sweep_velocity(&target, &under, last_x, position)
            }
            Drag::Pan { last } => {
                state.drag = Some(Drag::Pan { last: position });
                publish(PianoRollMessage::Scrolled {
                    dx_px: last.x - position.x,
                    dy_px: last.y - position.y,
                })
            }
            Drag::RowZoom { anchor_y, last_y } => {
                state.drag = Some(Drag::RowZoom {
                    anchor_y,
                    last_y: position.y,
                });
                publish(PianoRollMessage::ZoomRows {
                    factor: ROW_ZOOM_PER_PX.powf(last_y - position.y),
                    anchor_y,
                })
            }
        }
    }
}

impl canvas::Program<Message> for PianoRoll<'_> {
    type State = RollCanvasState;

    fn update(
        &self,
        state: &mut Self::State,
        event: &canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<Action<Message>> {
        match event {
            canvas::Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
                state.modifiers = *modifiers;
                None
            }
            canvas::Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                let position = cursor.position_in(bounds)?;
                match wheel::read(*delta, state.modifiers) {
                    Wheel::Zoom { factor } => publish(PianoRollMessage::Zoomed {
                        factor,
                        anchor_x: (position.x - KEYS_WIDTH).max(0.0),
                    }),
                    Wheel::Scroll { dx_px, dy_px } => {
                        publish(PianoRollMessage::Scrolled { dx_px, dy_px })
                    }
                }
            }
            canvas::Event::Mouse(mouse::Event::ButtonPressed(button)) => {
                if state.drag.is_some() {
                    return None;
                }
                let position = cursor.position_in(bounds)?;
                self.pressed(state, bounds.size(), *button, position)
            }
            canvas::Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                if state.drag.is_none() {
                    // The hovered key is drawn on the overlay.
                    return cursor.position_in(bounds).map(|_| Action::request_redraw());
                }
                // A drag carries on outside the canvas.
                let position = cursor.position()?;
                let position = Point::new(position.x - bounds.x, position.y - bounds.y);
                self.dragged(state, bounds.size(), position)
            }
            canvas::Event::Mouse(mouse::Event::ButtonReleased(button)) => {
                let drag = state.drag.filter(|drag| drag.button() == *button)?;
                state.drag = None;
                match drag {
                    // Only the box is left to clear.
                    Drag::Box { .. } => Some(Action::request_redraw().and_capture()),
                    Drag::Playhead { .. } | Drag::Pan { .. } | Drag::RowZoom { .. } => {
                        Some(Action::capture())
                    }
                    Drag::Notes { .. }
                    | Drag::Erase { .. }
                    | Drag::Keys { .. }
                    | Drag::Velocity { .. } => publish(PianoRollMessage::Released),
                }
            }
            _ => None,
        }
    }

    fn mouse_interaction(
        &self,
        state: &Self::State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        match state.drag {
            Some(Drag::Notes { edge: Some(_), .. }) => {
                return mouse::Interaction::ResizingHorizontally;
            }
            Some(Drag::Notes { .. } | Drag::Pan { .. }) => return mouse::Interaction::Grabbing,
            Some(Drag::RowZoom { .. }) => return mouse::Interaction::ResizingVertically,
            Some(_) => return mouse::Interaction::default(),
            None => {}
        }
        let size = bounds.size();
        let axes = self.axes(size, self.shown.origin);
        let Some(position) = cursor
            .position_in(bounds)
            .filter(|position| axes.zone_at(*position) == Zone::Grid)
        else {
            return mouse::Interaction::default();
        };
        let tick = self.tick_at(size, position.x);
        let target = self.clip_under(tick);
        if outside_loop(&target, tick) {
            return mouse::Interaction::default();
        }
        let axes = self.axes(size, target.origin_at(tick));
        match note_hit(target.contents(), &axes, position) {
            Some(hit) if hit.edge.is_some() => mouse::Interaction::ResizingHorizontally,
            Some(_) => mouse::Interaction::Grab,
            None => mouse::Interaction::Crosshair,
        }
    }

    fn draw(
        &self,
        state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let size = bounds.size();
        let axes = self.axes(size, self.shown.origin);
        let caches = &self.app.caches;
        let grid = caches
            .roll_grid
            .draw(renderer, size, |frame| self.draw_grid(frame, &axes));
        let notes = caches
            .roll_notes
            .draw(renderer, size, |frame| self.draw_notes(frame, &axes));
        let mut overlay = canvas::Frame::new(renderer, size);
        let hovered_key = cursor
            .position_in(bounds)
            .filter(|point| axes.zone_at(*point) == Zone::Keys)
            .map(|point| axes.y_to_pitch(point.y));
        let selection_box = match state.drag {
            Some(Drag::Box { from, to }) => Some((from, to)),
            _ => None,
        };
        self.draw_overlay(&mut overlay, &axes, hovered_key, selection_box);
        vec![grid, notes, overlay.into_geometry()]
    }
}

/// The canvas's input, driven as iced drives it.
#[cfg(test)]
mod tests {
    use crate::layout;
    use daw_model::{EditCommand, PPQN, PartNumber, TrackKind};
    use iced::Size;
    use iced::widget::canvas::Program;
    use tempfile::TempDir;

    use super::*;
    use crate::app::tests::app_with_project;

    const BOUNDS: Rectangle = Rectangle {
        x: 0.0,
        y: 0.0,
        width: 1200.0,
        height: layout::DEFAULT_DOCK_HEIGHT,
    };

    #[test]
    fn the_lowest_key_is_reachable_at_both_limits_of_the_dock() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_clip(&dir, 0);
        drop(app.update(Message::WindowResized(Size::new(1_440.0, 900.0))));
        for dock_height in [300.0, 616.0] {
            app.view.dock_height = dock_height;
            drop(app.update(Message::PianoRoll(PianoRollMessage::Scrolled {
                dx_px: 0.0,
                dy_px: 100_000.0,
            })));
            let roll = &app.view.piano_roll;
            let grid = dock_height - RULER_HEIGHT - LANE_HEIGHT;
            assert_eq!(roll.viewport.scroll_y_px + grid, 128.0 * roll.row_height);
        }
    }

    fn app_with_clip(dir: &TempDir, start: u64) -> App {
        let mut app = app_with_project(dir);
        drop(app.update(Message::Edit(EditCommand::TrackAdd {
            name: "Keys".to_owned(),
            output: Default::default(),
            kind: TrackKind::Instrument,
        })));
        let state = app.session.as_ref().unwrap().state();
        let track = *state.track_order.last().unwrap();
        drop(app.update(Message::PencilClick {
            track,
            tick: Tick(start),
        }));
        app
    }

    fn axes(app: &App) -> RollAxes {
        RollAxes {
            viewport: app.view.piano_roll.viewport,
            size: Size::new(BOUNDS.width, BOUNDS.height),
            origin: shown_clip(app).unwrap().origin,
            row_height: app.view.piano_roll.row_height,
        }
    }

    fn note_count(app: &App) -> usize {
        shown_clip(app).unwrap().contents().notes.len()
    }

    /// Sends one mouse event to the canvas and applies what it published.
    fn feed(app: &mut App, state: &mut RollCanvasState, event: mouse::Event, at: Point) {
        let roll = PianoRoll {
            app,
            shown: shown_clip(app).unwrap(),
        };
        let action = roll.update(
            state,
            &canvas::Event::Mouse(event),
            BOUNDS,
            mouse::Cursor::Available(at),
        );
        if let Some(message) = action.and_then(|action| action.into_inner().0) {
            drop(app.update(message));
        }
    }

    fn press(app: &mut App, state: &mut RollCanvasState, button: mouse::Button, at: Point) {
        feed(app, state, mouse::Event::ButtonPressed(button), at);
    }

    #[test]
    fn a_right_drag_into_the_velocity_lane_erases_no_hidden_note() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_clip(&dir, 0);
        let clip = shown_clip(&app).unwrap().clip_id;
        // A key whose row is under the velocity lane.
        let hidden = axes(&app).y_to_pitch(BOUNDS.height - LANE_HEIGHT / 2.0);
        drop(app.update(Message::Edit(EditCommand::MidiNoteAdd {
            part: PartNumber::FIRST,
            clip,
            start: Tick(0),
            length: Tick(PPQN),
            pitch: hidden,
            velocity: 100,
            channel: 0,
        })));
        let x = KEYS_WIDTH + 20.0;
        let mut state = RollCanvasState::default();

        press(
            &mut app,
            &mut state,
            mouse::Button::Right,
            Point::new(x, RULER_HEIGHT + 20.0),
        );
        let in_the_lane = Point::new(x, BOUNDS.height - 2.0);
        feed(
            &mut app,
            &mut state,
            mouse::Event::CursorMoved {
                position: in_the_lane,
            },
            in_the_lane,
        );

        assert_eq!(note_count(&app), 1);
    }

    #[test]
    fn a_press_before_the_clip_draws_nothing() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_clip(&dir, 4 * PPQN);
        // Show the bar before the clip.
        drop(app.update(Message::PianoRoll(PianoRollMessage::Scrolled {
            dx_px: -10_000.0,
            dy_px: 0.0,
        })));
        let mut state = RollCanvasState::default();

        press(
            &mut app,
            &mut state,
            mouse::Button::Left,
            Point::new(KEYS_WIDTH + 20.0, RULER_HEIGHT + 20.0),
        );

        assert_eq!(note_count(&app), 0);
    }

    /// A middle-button drag from a row in the grid, straight up or down by `dy`.
    fn middle_drag(app: &mut App, modifiers: keyboard::Modifiers, dy: f32) {
        let mut state = RollCanvasState {
            modifiers,
            ..RollCanvasState::default()
        };
        let from = Point::new(KEYS_WIDTH + 20.0, RULER_HEIGHT + 100.0);
        let to = Point::new(from.x, from.y + dy);
        press(app, &mut state, mouse::Button::Middle, from);
        feed(
            app,
            &mut state,
            mouse::Event::CursorMoved { position: to },
            to,
        );
        let released = mouse::Event::ButtonReleased(mouse::Button::Middle);
        feed(app, &mut state, released, to);
    }

    #[test]
    fn ctrl_middle_drag_zooms_the_rows_within_limits() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_clip(&dir, 0);
        let pressed_row = RULER_HEIGHT + 100.0;
        let pitch = axes(&app).y_to_pitch(pressed_row);

        middle_drag(&mut app, keyboard::Modifiers::CTRL, -30.0);

        assert!(app.view.piano_roll.row_height > ROW_HEIGHT);
        assert_eq!(axes(&app).y_to_pitch(pressed_row), pitch);

        middle_drag(&mut app, keyboard::Modifiers::CTRL, -1_000.0);
        assert_eq!(app.view.piano_roll.row_height, MAX_ROW_HEIGHT);

        middle_drag(&mut app, keyboard::Modifiers::CTRL, 1_000.0);
        assert_eq!(app.view.piano_roll.row_height, MIN_ROW_HEIGHT);
    }

    #[test]
    fn a_plain_middle_drag_still_pans() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_clip(&dir, 0);
        let scroll = app.view.piano_roll.viewport.scroll_y_px;

        middle_drag(&mut app, keyboard::Modifiers::default(), -30.0);

        assert_eq!(app.view.piano_roll.row_height, ROW_HEIGHT);
        assert_eq!(app.view.piano_roll.viewport.scroll_y_px, scroll + 30.0);
    }

    const BAR: u64 = 4 * PPQN;

    /// Presses the grid at a project tick, on middle C's row or the row of `pitch`.
    fn click_grid(app: &mut App, button: mouse::Button, tick: u64, pitch: u8) {
        let axes = RollAxes {
            origin: 0,
            ..axes(app)
        };
        let at = Point::new(axes.tick_to_x(tick) + 2.0, axes.pitch_to_y(pitch) + 2.0);
        let mut state = RollCanvasState::default();
        press(app, &mut state, button, at);
        feed(app, &mut state, mouse::Event::ButtonReleased(button), at);
    }

    fn note_starts(app: &App) -> Vec<u64> {
        let clip = shown_clip(app).unwrap().clip;
        clip.part(PartNumber::FIRST)
            .notes
            .values()
            .map(|note| note.start.0)
            .collect()
    }

    /// A one-bar clip on screen, resized to four bars.
    fn app_with_looped_clip(dir: &TempDir) -> App {
        let mut app = app_with_clip(dir, 0);
        let placement = shown_clip(&app).unwrap().placement;
        drop(app.update(Message::Edit(EditCommand::PlacementResize {
            placement,
            start: Tick(0),
            end: Tick(4 * BAR),
        })));
        app
    }

    #[test]
    fn a_press_in_another_clip_of_the_track_edits_that_one() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_clip(&dir, 0);
        let first = shown_clip(&app).unwrap().placement;
        let track = shown_clip(&app).unwrap().track;
        // With nothing selected the pencil makes a new clip rather than a copy.
        drop(app.update(Message::SelectPlacement(None)));
        drop(app.update(Message::PencilClick {
            track,
            tick: Tick(2 * BAR),
        }));
        let second = shown_clip(&app).unwrap().placement;
        drop(app.update(Message::SelectPlacement(Some(first))));
        let scroll = app.view.piano_roll.viewport.scroll_x_ticks;

        click_grid(&mut app, mouse::Button::Left, 2 * BAR + PPQN, 60);

        assert_eq!(app.view.selected_placement, Some(second));
        assert_eq!(app.view.piano_roll.viewport.scroll_x_ticks, scroll);
        assert_eq!(note_starts(&app), [PPQN]);

        click_grid(&mut app, mouse::Button::Left, PPQN, 64);
        assert_eq!(app.view.selected_placement, Some(first));
        assert_eq!(note_starts(&app), [PPQN]);
    }

    #[test]
    fn a_press_in_a_repeat_edits_the_looped_clip() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_looped_clip(&dir);

        click_grid(&mut app, mouse::Button::Left, 2 * BAR + PPQN, 60);

        assert_eq!(note_starts(&app), [PPQN]);
        // The same note, erased from another repeat.
        click_grid(&mut app, mouse::Button::Right, BAR + PPQN, 60);
        assert!(note_starts(&app).is_empty());
    }

    #[test]
    fn a_looped_clip_does_not_grow() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_looped_clip(&dir);
        let axes = axes(&app);
        let y = axes.pitch_to_y(60) + 2.0;
        let mut state = RollCanvasState::default();

        // Drawn in the last sixteenth of the bar, then dragged far past the loop's end.
        let from = Point::new(axes.tick_to_x(BAR - PPQN / 4) + 2.0, y);
        press(&mut app, &mut state, mouse::Button::Left, from);
        let to = Point::new(axes.tick_to_x(BAR + 2 * PPQN), y);
        feed(
            &mut app,
            &mut state,
            mouse::Event::CursorMoved { position: to },
            to,
        );
        feed(
            &mut app,
            &mut state,
            mouse::Event::ButtonReleased(mouse::Button::Left),
            to,
        );

        assert_eq!(shown_clip(&app).unwrap().clip.length, Tick(BAR));
        assert_eq!(note_starts(&app), [BAR - 1]);
    }

    #[test]
    fn the_notice_counts_the_other_parts_that_hold_notes() {
        let mut clip = MidiClip {
            grown_from: None,
            length: Tick(PPQN),
            parts: Default::default(),
        };
        let note = daw_model::MidiNote {
            start: Tick(0),
            length: Tick(PPQN),
            pitch: 60,
            velocity: 100,
            channel: 0,
        };
        let part = |number: &str| number.parse::<PartNumber>().unwrap();
        let add_note = |clip: &mut MidiClip, number: &str| {
            clip.edit_part(part(number), |p| {
                p.notes.insert(NoteId::new(1), note);
            });
        };
        add_note(&mut clip, "1");
        clip.edit_part(part("4"), |p| {
            p.controllers.push(daw_model::MidiController {
                tick: Tick(0),
                channel: 0,
                controller: 64,
                value: 127,
            });
        });
        assert_eq!(other_parts_notice(&clip, PartNumber::FIRST), None);

        add_note(&mut clip, "2");
        assert_eq!(
            other_parts_notice(&clip, PartNumber::FIRST).as_deref(),
            Some("This clip has notes for 1 other part.")
        );

        add_note(&mut clip, "3");
        assert_eq!(
            other_parts_notice(&clip, PartNumber::FIRST).as_deref(),
            Some("This clip has notes for 2 other parts.")
        );
        // Seen from a part with no notes of its own, all three are others.
        assert_eq!(
            other_parts_notice(&clip, part("4")).as_deref(),
            Some("This clip has notes for 3 other parts.")
        );
    }
}
