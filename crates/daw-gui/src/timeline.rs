//! The arrangement canvas: bar lines, placements with waveforms, the ruler and the playhead.

mod draw;

use std::collections::HashMap;
use std::time::Instant;

use daw_model::{
    Placement, PlacementId, ProjectState, SubTrackId, Tick, TickRange, TrackId, bar_beat_sixteenth,
    loop_passes,
};
use iced::advanced::mouse::{Click, click::Kind};
use iced::border::Radius;
use iced::widget::canvas::{self, Action, Canvas, Geometry, LineDash, Path, Stroke, Text};
use iced::widget::mouse_area;
use iced::{Color, Element, Length, Point, Rectangle, Renderer, Size, Theme, keyboard, mouse};

use crate::app::{App, ClipFadeKind, Message};
use crate::arrange_rows::{ArrangeRows, Lane, RowKind};
use crate::groups::GroupMessage;
use crate::layout::{LOOP_STRIP_HEIGHT, RULER_HEIGHT, TRACK_ROW_HEIGHT};
use crate::library_drag::{DragMessage, TimelineDrop};
use crate::theme;
use crate::timeline_hit::{
    AUDIO_ON_INSTRUMENT, Edge, Hit, PLAYHEAD_HANDLE, dragged_tick, drop_refusal,
    edge_or_placement_hit, grab_offset, group_moves, loop_range, on_playhead_handle, placement_hit,
    placements_crossed_by_cut, placements_in_box, resized_range,
};
use crate::timeline_math::{
    LineKind, Snap, Viewport, bucket_extent, effective_snap, exit_scale, full_extent, grid_lines,
    note_rects, peak_level_for, snap_tick, tick_to_source_frame,
};
use crate::toolbar::Tool;
use crate::track_style::{bus_source_names, clip_label, track_color, track_colors};
use crate::tracks::bus_hint;
use crate::wheel::{self, Wheel};

/// How far the pointer must travel on the ruler before a double-click becomes a loop drag.
const LOOP_DRAG_THRESHOLD_PX: f32 = 4.0;
/// A clip is 3 px below the top of its row and 7 px shorter than it, and 1 px inside its bar
/// lines, so rows keep a gap.
const CLIP_TOP: f32 = 3.0;
const CLIP_ROW_GAP: f32 = 7.0;
const CLIP_INSET_X: f32 = 1.0;
/// A clip shorter than this is on a sub-track: smaller name, radius and edge.
const SHORT_CLIP: f32 = 30.0;
const CLIP_RADIUS: f32 = 6.0;
const SHORT_CLIP_RADIUS: f32 = 4.0;
const STRIP_RADIUS: f32 = 2.0;
/// A folded row's strips are drawn lighter than the track's color.
const STRIP_ALPHA: f32 = 0.6;
/// Clips on a row that does not play.
const SILENT_ALPHA: f32 = 0.4;
/// The row a dragged clip is over, and the copy it leaves behind.
const TARGET_TINT_ALPHA: f32 = 0.14;
const LEFT_BEHIND_ALPHA: f32 = 0.35;
const LOOP_LINE_WIDTH: f32 = 1.0;
const GRIP_WIDTH: f32 = 2.0;
/// The edge line stops short of the clip's rounded corners.
const GRIP_INSET_Y: f32 = 4.0;
const TAG_WIDTH: f32 = 56.0;
const TAG_HEIGHT: f32 = 16.0;
const TAG_GAP: f32 = 4.0;
const DASH: [f32; 2] = [4.0, 3.0];
const WAVE_BAR_WIDTH: f32 = 2.0;
const WAVE_BAR_STEP: f32 = 3.5;

/// The waveform or the notes fill a clip below its name, down to a small margin.
const CLIP_NAME_HEIGHT: f32 = 18.0;
const SHORT_CLIP_NAME_HEIGHT: f32 = 12.0;
const SHORT_CLIP_NAME_SIZE: f32 = 10.0;
const CLIP_BOTTOM_MARGIN: f32 = 4.0;
const UNSELECTED_ALPHA: f32 = 0.24;
/// Around a selected clip whose body stays dark.
const SELECTED_OUTLINE: f32 = 1.5;
const MIDI_EDGE_HEIGHT: f32 = 3.0;
const SHORT_MIDI_EDGE_HEIGHT: f32 = 2.0;
/// The dragged clip over a row that cannot take it.
const GHOST_ALPHA: f32 = 0.4;
/// The box saying why a row cannot take the dragged clip.
const REFUSAL_SIZE: Size = Size::new(272.0, 30.0);
const BUS_HINT_HEIGHT: f32 = 14.0;
const LOOP_BAND_INSET: f32 = 2.0;
const PLAYHEAD_WIDTH: f32 = 1.5;
const CUT_LINE_WIDTH: f32 = 1.5;
/// Draws what `draw` paints scaled by `scale` about the centre of `area`, and cut to the area
/// that leaves. Nothing is drawn once it is too small to see.
pub(crate) fn shrunk(
    frame: &mut canvas::Frame,
    area: Rectangle,
    scale: f32,
    draw: impl FnOnce(&mut canvas::Frame),
) {
    if scale < 0.02 {
        return;
    }
    let center = area.center();
    let size = Size::new(area.width * scale, area.height * scale);
    let left = Rectangle {
        x: center.x - size.width / 2.0,
        y: center.y - size.height / 2.0,
        width: size.width,
        height: size.height,
    };
    frame.with_clip(left, |frame| {
        frame.with_save(|frame| {
            frame.translate(iced::Vector::new(center.x, center.y));
            frame.scale(scale);
            frame.translate(iced::Vector::new(-center.x, -center.y));
            draw(frame);
        });
    });
}

const TEXT_ON_COLOR: Color = theme::TEXT_ON_COLOR;

pub fn view(app: &App) -> Element<'_, Message> {
    // Built here, so that a pointer move does not rebuild it.
    let rows = app.arrange_rows();
    let canvas = Canvas::new(Timeline { app, rows })
        .width(Length::Fill)
        .height(Length::Fill);
    // Always wrapped, so that a drag does not change the shape of the view. It only listens
    // during a drag out of the library.
    let mut area = mouse_area(canvas);
    if app.browser.drag.is_dragging() {
        area = area
            .on_move(|at| Message::Drag(DragMessage::OverTimeline(at)))
            .on_exit(Message::Drag(DragMessage::LeaveTimeline));
    }
    area.into()
}

struct Timeline<'a> {
    app: &'a App,
    rows: ArrangeRows,
}

#[derive(Debug, Clone, Copy)]
enum Drag {
    /// A double-click and drag on the ruler: spawns the loop range.
    Loop { start_x: f32, moved: bool },
    /// A press on the ruler or on the playhead's handle: the playhead follows the pointer.
    /// `grab_offset` is how many ticks the pointer was after the playhead when it took hold.
    Playhead { grab_offset: i64, last: Tick },
    /// `grab_offset` is how many ticks after the placement's start the pointer took hold.
    /// `origin` and `origin_start` are where it was then.
    Placement {
        id: PlacementId,
        grab_offset: i64,
        origin: Lane,
        origin_start: Tick,
    },
    /// A press on one of the boxed placements: they all follow the pointer.
    Group {
        id: PlacementId,
        grab_offset: i64,
        moved: bool,
    },
    /// A selection box with corners `from` and `to`.
    Box { from: Point, to: Point },
    /// A press on a placement's left or right side: that edge follows the pointer.
    Edge { id: PlacementId, edge: Edge },
    /// The Cut tool: a vertical line at `tick` from the row where the press began to the row
    /// the pointer is in now.
    Cut {
        tick: Tick,
        first_y: f32,
        last_y: f32,
    },
    /// Middle-button drag: the view follows the pointer on both axes. `last` is where the
    /// pointer was at the previous event.
    Pan { last: Point },
}

#[derive(Default)]
pub struct TimelineState {
    drag: Option<Drag>,
    modifiers: keyboard::Modifiers,
    last_click: Option<Click>,
    /// The placement whose edge lines show because the pointer is on it.
    hovered: Option<PlacementId>,
}

impl Timeline<'_> {
    fn state(&self) -> Option<&ProjectState> {
        Some(self.app.session.as_ref()?.state())
    }

    fn viewport(&self) -> &Viewport {
        &self.app.view.viewport
    }

    /// The row under the canvas's `y`, or `None` below the last one.
    fn row_under(&self, y: f32) -> Option<usize> {
        self.rows.row_at(ArrangeRows::content_y(self.viewport(), y))
    }

    /// Like [`Timeline::row_under`], but a pointer outside the rows gets the nearest end.
    fn nearest_row(&self, y: f32) -> Option<usize> {
        self.rows
            .nearest_row(ArrangeRows::content_y(self.viewport(), y))
    }

    /// Where the clip dragged from `origin` goes with the pointer at `y`.
    fn drop_lane(&self, y: f32, origin: Lane) -> Option<Lane> {
        let y = ArrangeRows::content_y(self.viewport(), y);
        self.rows.drop_lane(y, Some(origin))
    }

    fn placement_hit(&self, position: Point) -> Option<Hit> {
        placement_hit(self.state()?, &self.rows, self.viewport(), position)
    }

    /// What the pointer would take hold of. The Pencil draws right up against a clip, so it
    /// gets no reach outside one.
    fn grab_hit(&self, position: Point) -> Option<Hit> {
        if self.app.view.tool == Tool::Pencil {
            return self.placement_hit(position);
        }
        edge_or_placement_hit(self.state()?, &self.rows, self.viewport(), position)
    }

    /// The placement that shows its edge lines: the one being resized, or else the one under
    /// an idle pointer. The Cut tool has no edges to grab.
    fn edges_shown_on(&self, drag: Option<Drag>, pointer: Option<Point>) -> Option<PlacementId> {
        match drag {
            Some(Drag::Edge { id, .. }) => Some(id),
            None if self.app.view.tool != Tool::Cut => {
                let position = pointer.filter(|position| position.y >= RULER_HEIGHT)?;
                self.grab_hit(position).map(|hit| hit.id)
            }
            _ => None,
        }
    }

    fn placements_crossed_by_cut(&self, tick: Tick, y_a: f32, y_b: f32) -> Vec<PlacementId> {
        self.state().map_or_else(Vec::new, |state| {
            placements_crossed_by_cut(state, &self.rows, self.viewport(), tick, y_a, y_b)
        })
    }

    /// The snap to use now: the chosen one, or none while Alt is held.
    fn snap_for(&self, alt_held: bool) -> Snap {
        effective_snap(self.app.view.snap.effective(), alt_held)
    }

    fn snapped(&self, x: f32, snap: Snap) -> Tick {
        let Some(state) = self.state() else {
            return Tick(0);
        };
        snap_tick(&state.time_signatures, self.viewport().x_to_tick(x), snap)
    }

    /// Where the thing being dragged goes, or tick 0 with no project.
    fn dragged_tick(&self, x: f32, grab_offset: i64, snap: Snap) -> Tick {
        self.state().map_or(Tick(0), |state| {
            dragged_tick(
                &state.time_signatures,
                self.viewport(),
                x,
                grab_offset,
                snap,
            )
        })
    }

    fn drag_started_message(
        &self,
        position: Point,
        state: &mut TimelineState,
    ) -> Option<Action<Message>> {
        let snap = self.snap_for(state.modifiers.alt());
        if position.y < RULER_HEIGHT {
            let click = Click::new(position, mouse::Button::Left, state.last_click);
            state.last_click = Some(click);
            if click.kind() == Kind::Double {
                // A double-click clears the loop; dragging on from it draws a new one.
                state.drag = Some(Drag::Loop {
                    start_x: position.x,
                    moved: false,
                });
                return Some(Action::publish(Message::ClearLoop).and_capture());
            }
            let playhead = self.app.playhead();
            let grab_offset = if on_playhead_handle(self.viewport(), playhead, position) {
                grab_offset(self.viewport(), position.x, playhead)
            } else {
                0
            };
            let tick = self.dragged_tick(position.x, grab_offset, snap);
            state.drag = Some(Drag::Playhead {
                grab_offset,
                last: tick,
            });
            return Some(Action::publish(Message::Seek(tick)).and_capture());
        }
        let control = state.modifiers.control();
        if control && self.app.view.tool != Tool::Cut {
            state.drag = Some(Drag::Box {
                from: position,
                to: position,
            });
            return Some(Action::request_redraw().and_capture());
        }
        if self.app.view.tool == Tool::Cut {
            let tick = self.snapped(position.x, snap);
            state.drag = Some(Drag::Cut {
                tick,
                first_y: position.y,
                last_y: position.y,
            });
            return Some(Action::request_redraw().and_capture());
        }
        let Some(hit) = self.grab_hit(position) else {
            if self.app.view.tool == Tool::Select {
                state.drag = Some(Drag::Box {
                    from: position,
                    to: position,
                });
            }
            return self.empty_space_pressed(position, snap);
        };
        if let Some(edge) = hit.edge {
            state.drag = Some(Drag::Edge { id: hit.id, edge });
            return Some(Action::publish(Message::SelectPlacement(Some(hit.id))).and_capture());
        }
        let grab_offset = grab_offset(self.viewport(), position.x, hit.start);
        if self.app.view.selected_placements.contains(&hit.id) {
            state.drag = Some(Drag::Group {
                id: hit.id,
                grab_offset,
                moved: false,
            });
            return Some(Action::capture());
        }
        let origin = Lane::of(self.state()?.placements.get(&hit.id)?);
        state.drag = Some(Drag::Placement {
            id: hit.id,
            grab_offset,
            origin,
            origin_start: hit.start,
        });
        Some(Action::publish(Message::SelectPlacement(Some(hit.id))).and_capture())
    }

    fn empty_space_pressed(&self, position: Point, snap: Snap) -> Option<Action<Message>> {
        let row = self.row_under(position.y).map(|row| self.rows.rows()[row]);
        if let Some(RowKind::Group(group)) = row.map(|row| row.kind) {
            let select = Message::Groups(GroupMessage::Select(group));
            return Some(Action::publish(select).and_capture());
        }
        // A folded track's empty space is its main row's.
        let lane = row.and_then(|row| row.lane);
        let Some(lane) = lane else {
            return Some(Action::publish(Message::SelectPlacement(None)).and_capture());
        };
        if self.app.view.tool == Tool::Pencil {
            let tick = self.snapped(position.x, snap);
            return Some(Action::publish(Message::PencilClick { lane, tick }).and_capture());
        }
        Some(Action::publish(Message::SelectEmptyTrackSpace(lane)).and_capture())
    }

    fn drag_moved_message(
        &self,
        position: Point,
        state: &mut TimelineState,
    ) -> Option<Action<Message>> {
        let snap = self.snap_for(state.modifiers.alt());
        match state.drag? {
            Drag::Playhead { grab_offset, last } => {
                let tick = self.dragged_tick(position.x, grab_offset, snap);
                if tick == last {
                    return Some(Action::capture());
                }
                state.drag = Some(Drag::Playhead {
                    grab_offset,
                    last: tick,
                });
                Some(Action::publish(Message::Seek(tick)).and_capture())
            }
            Drag::Loop { start_x, moved } => {
                if !moved && (position.x - start_x).abs() < LOOP_DRAG_THRESHOLD_PX {
                    return None;
                }
                state.drag = Some(Drag::Loop {
                    start_x,
                    moved: true,
                });
                let (a, b) = (self.snapped(start_x, snap), self.snapped(position.x, snap));
                let Some(range) = loop_range(a, b) else {
                    return Some(Action::capture());
                };
                Some(Action::publish(Message::SetLoopRange(range)).and_capture())
            }
            Drag::Edge { id, edge } => {
                let range = self.state()?.placements.get(&id)?.range;
                let tick = self.snapped(position.x, snap);
                let TickRange { start, end } = resized_range(range, edge, tick);
                Some(
                    Action::publish(Message::ResizePlacement {
                        placement: id,
                        start,
                        end,
                    })
                    .and_capture(),
                )
            }
            Drag::Pan { last } => {
                state.drag = Some(Drag::Pan { last: position });
                Some(
                    Action::publish(Message::Scrolled {
                        dx_px: last.x - position.x,
                        dy_px: last.y - position.y,
                    })
                    .and_capture(),
                )
            }
            Drag::Cut { tick, first_y, .. } => {
                state.drag = Some(Drag::Cut {
                    tick,
                    first_y,
                    last_y: position.y,
                });
                Some(Action::request_redraw().and_capture())
            }
            Drag::Group {
                id,
                grab_offset,
                moved,
            } => {
                let start = self.dragged_tick(position.x, grab_offset, snap);
                let row = self.nearest_row(position.y)?;
                let project = self.state()?;
                let selected = &self.app.view.selected_placements;
                let origins = &self.app.drag_origins;
                let moves = group_moves(project, &self.rows, selected, origins, id, start, row);
                let changes = moves.iter().any(|(id, start, lane)| {
                    let held = project.placements.get(id);
                    held.is_some_and(|p| p.range.start != *start || Lane::of(p) != *lane)
                });
                if !changes {
                    return Some(Action::capture());
                }
                if !moved {
                    state.drag = Some(Drag::Group {
                        id,
                        grab_offset,
                        moved: true,
                    });
                }
                Some(Action::publish(Message::MovePlacements(moves)).and_capture())
            }
            Drag::Box { from, .. } => {
                state.drag = Some(Drag::Box { from, to: position });
                let boxed =
                    placements_in_box(self.state()?, &self.rows, self.viewport(), from, position);
                Some(Action::publish(Message::SelectPlacements(boxed)).and_capture())
            }
            Drag::Placement {
                id,
                grab_offset,
                origin,
                ..
            } => {
                let start = self.dragged_tick(position.x, grab_offset, snap);
                let lane = self.drop_lane(position.y, origin)?;
                if drop_refusal(self.state()?, id, lane.track).is_some() {
                    return Some(Action::request_redraw().and_capture());
                }
                Some(
                    Action::publish(Message::MovePlacement {
                        placement: id,
                        start,
                        lane,
                    })
                    .and_capture(),
                )
            }
        }
    }

    fn drag_ended_message(&self, state: &mut TimelineState) -> Option<Action<Message>> {
        match state.drag.take()? {
            Drag::Playhead { .. } | Drag::Loop { .. } | Drag::Pan { .. } => Some(Action::capture()),
            // A click on one of the boxed placements picks that one alone.
            Drag::Group {
                id, moved: false, ..
            } => Some(Action::publish(Message::SelectPlacement(Some(id))).and_capture()),
            // A box round one placement selects it as a click would, with its editor.
            Drag::Box { .. } => {
                let selected = &self.app.view.selected_placements;
                match selected.first() {
                    Some(id) if selected.len() == 1 => {
                        Some(Action::publish(Message::SelectPlacement(Some(*id))).and_capture())
                    }
                    _ => Some(Action::request_redraw().and_capture()),
                }
            }
            Drag::Group { .. } | Drag::Placement { .. } | Drag::Edge { .. } => {
                Some(Action::publish(Message::EndGesture).and_capture())
            }
            Drag::Cut {
                tick,
                first_y,
                last_y,
            } => {
                let placements = self.placements_crossed_by_cut(tick, first_y, last_y);
                Some(
                    Action::publish(Message::SplitPlacements {
                        placements,
                        at: tick,
                    })
                    .and_capture(),
                )
            }
        }
    }
}

/// What the overlay needs from the canvas state and the pointer.
struct OverlayInput {
    drag: Option<Drag>,
    hover: Option<Point>,
    alt: bool,
}

impl canvas::Program<Message> for Timeline<'_> {
    type State = TimelineState;

    fn update(
        &self,
        state: &mut Self::State,
        event: &canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<Action<Message>> {
        let local = cursor
            .position()
            .map(|point| Point::new(point.x - bounds.x, point.y - bounds.y));
        match event {
            canvas::Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
                state.modifiers = *modifiers;
                // Alt changes where the hovering cut line sits.
                (self.app.view.tool == Tool::Cut).then(Action::request_redraw)
            }
            canvas::Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                let position = cursor.position_in(bounds)?;
                let message = match wheel::read(*delta, state.modifiers) {
                    Wheel::Zoom { factor } => Message::Zoomed {
                        factor,
                        anchor_x: position.x,
                    },
                    Wheel::Scroll { dx_px, dy_px } => Message::Scrolled { dx_px, dy_px },
                };
                Some(Action::publish(message).and_capture())
            }
            canvas::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let position = cursor.position_in(bounds)?;
                self.drag_started_message(position, state)
            }
            canvas::Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let moved = self.drag_moved_message(local?, state);
                if moved.is_none() && self.app.view.tool == Tool::Cut {
                    return Some(Action::request_redraw());
                }
                let hovered = self.edges_shown_on(state.drag, cursor.position_in(bounds));
                if moved.is_none() && hovered != state.hovered {
                    state.hovered = hovered;
                    return Some(Action::request_redraw());
                }
                moved
            }
            canvas::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Middle)) => {
                if state.drag.is_some() {
                    return None;
                }
                let position = cursor.position_in(bounds)?;
                state.drag = Some(Drag::Pan { last: position });
                Some(Action::capture())
            }
            canvas::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)) => {
                if state.drag.is_some() {
                    return None;
                }
                let position = cursor.position_in(bounds)?;
                let placement = self.placement_hit(position)?.id;
                Some(Action::publish(Message::DeletePlacement(placement)).and_capture())
            }
            canvas::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                self.drag_ended_message(state)
            }
            canvas::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Middle)) => {
                if !matches!(state.drag, Some(Drag::Pan { .. })) {
                    return None;
                }
                self.drag_ended_message(state)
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
        if matches!(self.app.timeline_drop(), Some(TimelineDrop::Refused { .. })) {
            return mouse::Interaction::NotAllowed;
        }
        if let Some(Drag::Placement { id, origin, .. }) = state.drag
            && let Some(position) = cursor.position_in(bounds)
            && let Some(project) = self.state()
            && let Some(lane) = self.drop_lane(position.y, origin)
            && drop_refusal(project, id, lane.track).is_some()
        {
            return mouse::Interaction::NotAllowed;
        }
        match state.drag {
            Some(Drag::Edge { .. }) => return mouse::Interaction::ResizingHorizontally,
            Some(Drag::Pan { .. } | Drag::Placement { .. } | Drag::Group { .. }) => {
                return mouse::Interaction::Grabbing;
            }
            _ => {}
        }
        let Some(position) = cursor.position_in(bounds) else {
            return mouse::Interaction::default();
        };
        if state.drag.is_some() || position.y < RULER_HEIGHT {
            return mouse::Interaction::default();
        }
        if self.app.view.tool == Tool::Cut {
            return mouse::Interaction::Crosshair;
        }
        match self.grab_hit(position) {
            Some(hit) if hit.edge.is_some() => mouse::Interaction::ResizingHorizontally,
            Some(_) => mouse::Interaction::Grab,
            None => mouse::Interaction::default(),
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
        let caches = &self.app.caches;
        let grid = caches
            .grid
            .draw(renderer, size, |frame| self.draw_grid(frame, size));
        let placements = caches
            .placements
            .draw(renderer, size, |frame| self.draw_placements(frame, size));
        let mut exits = canvas::Frame::new(renderer, size);
        self.draw_exits(&mut exits, size);
        // Its own geometry, so that the overlay's ruler covers its text too.
        let mut overlay = canvas::Frame::new(renderer, size);
        let input = OverlayInput {
            drag: state.drag,
            hover: cursor.position_in(bounds),
            alt: state.modifiers.alt(),
        };
        self.draw_overlay(&mut overlay, size, &input);
        vec![
            grid,
            placements,
            exits.into_geometry(),
            overlay.into_geometry(),
        ]
    }
}
