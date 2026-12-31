//! What the piano roll paints: the keyboard and grid, the notes, and the overlay on top.

use std::time::Instant;

use daw_model::{
    DeviceId, DeviceKind, DrumKit, MidiNote, PartNumber, ProjectState, StockDevice, Tick,
    TickRange, TrackId,
};
use iced::widget::canvas::{self, Path, Stroke, Text};
use iced::{Color, Point, Rectangle, Size, Vector};

use super::instruments::{self, InstrumentRow, instrument_container};
use super::{PianoRoll, ShownClip};
use crate::app::ClipFadeKind;
use crate::piano_roll_math::{
    KEYS_WIDTH, LANE_HEIGHT, RULER_HEIGHT, RollAxes, is_black_key, key_name,
};
use crate::theme;
use crate::timeline_hit::PLAYHEAD_HANDLE;
use crate::timeline_math::{LineKind, exit_scale, grid_lines};
use crate::track_style::track_color;

const WHITE_KEY: Color = Color::from_rgb8(0xD6, 0xD7, 0xD9);
const BLACK_KEY: Color = Color::from_rgb8(0x2F, 0x30, 0x33);
const BLACK_KEY_WIDTH: f32 = 50.0;
/// Laid over the part of the grid the placement does not play.
const OUTSIDE_SHADE: Color = Color::from_rgba(0.0, 0.0, 0.0, 0.35);
const OUTSIDE_NOTE_ALPHA: f32 = 0.4;
const REPEAT_NOTE_ALPHA: f32 = 0.6;
/// The notes of the instruments not being written for.
const FAINT_NOTE_ALPHA: f32 = 0.42;
/// The notes of a clip that plays at the same time as the edited one.
const OUTLINE_ALPHA: f32 = 0.65;
/// The ruler bar of such a clip.
const OUTLINED_BAR_ALPHA: f32 = 0.55;
const LOOP_LINE: Color = Color::from_rgba(1.0, 1.0, 1.0, 0.6);
const LOOP_LINE_WIDTH: f32 = 1.0;
const CLIP_BAR_HEIGHT: f32 = 3.0;
/// Notes narrower than this have no room for their name.
const NAMED_NOTE_WIDTH: f32 = 30.0;
/// Rows shorter than this have no room for a note's name.
const NAMED_ROW_HEIGHT: f32 = 12.0;
const STEM_WIDTH: f32 = 2.0;
const STEM_HEAD: f32 = 6.0;
const PLAYHEAD_WIDTH: f32 = 1.5;

/// The rows between the ruler and the velocity lane.
fn grid_area(size: Size) -> Rectangle {
    Rectangle {
        x: KEYS_WIDTH,
        y: RULER_HEIGHT,
        width: (size.width - KEYS_WIDTH).max(0.0),
        height: (size.height - RULER_HEIGHT - LANE_HEIGHT).max(0.0),
    }
}

/// The velocity lane, right of its label.
fn lane_area(size: Size) -> Rectangle {
    Rectangle {
        x: KEYS_WIDTH,
        y: size.height - LANE_HEIGHT,
        width: (size.width - KEYS_WIDTH).max(0.0),
        height: LANE_HEIGHT,
    }
}

/// The column of a project tick, no further left than the grid's edge.
fn column(axes: &RollAxes, tick: u64) -> f32 {
    axes.project_tick_to_x(tick.cast_signed()).max(KEYS_WIDTH)
}

/// The keys with a row in the grid area, top first.
fn visible_pitches(axes: &RollAxes) -> impl Iterator<Item = u8> {
    let top = axes.y_to_pitch(RULER_HEIGHT);
    let bottom = axes.y_to_pitch(axes.size.height - LANE_HEIGHT);
    (bottom..=top).rev()
}

/// The name of the pad on `pitch`, when the row is tall enough for it.
fn pad_name(kit: Option<&DrumKit>, pitch: u8, row_height: f32) -> Option<&str> {
    if row_height < NAMED_ROW_HEIGHT {
        return None;
    }
    Some(kit?.pads.get(&pitch)?.name.as_str())
}

/// Fills a rectangle of the grid layer. That layer may only hold clipped shapes: the GPU
/// renderer paints a frame's own shapes over its clipped ones, so an unclipped background
/// would hide the keys and rows.
fn fill_clipped(frame: &mut canvas::Frame, area: Rectangle, color: Color) {
    frame.with_clip(area, |frame| {
        frame.fill_rectangle(area.position(), area.size(), color);
    });
}

fn small_text(content: String, position: Point, color: Color) -> Text {
    Text {
        content,
        position,
        color,
        size: 10.0.into(),
        font: theme::BODY_FONT,
        ..Text::default()
    }
}

/// The Drum Kit that plays `part` on `track`, in containers or not, if there is one.
fn drum_kit(state: &ProjectState, track: TrackId, part: PartNumber) -> Option<&DrumKit> {
    let Some((_, container)) = instrument_container(state, track) else {
        let chain = &state.tracks.get(&track)?.device_chain;
        return first_kit(state, chain.first()?);
    };
    container
        .chains
        .iter()
        .filter_map(|id| state.chains.get(id))
        .filter(|chain| chain.part == Some(part))
        .find_map(|chain| first_kit(state, chain.devices.first()?))
}

/// `device` if it is a Drum Kit, or the one that starts its first chain.
fn first_kit<'a>(state: &'a ProjectState, device: &DeviceId) -> Option<&'a DrumKit> {
    let mut device = state.devices.get(device)?;
    loop {
        match &device.kind {
            DeviceKind::Container(container) => {
                let chain = state.chains.get(container.chains.first()?)?;
                device = state.devices.get(chain.devices.first()?)?;
            }
            DeviceKind::Stock(StockDevice::DrumKit(kit)) => return Some(kit),
            DeviceKind::Stock(_) | DeviceKind::External(_) => return None,
        }
    }
}

/// Where a note's block is, or `None` when it is off the grid.
fn note_area(axes: &RollAxes, note: &MidiNote) -> Option<Rectangle> {
    let (left, right, top, bottom) = axes.note_bounds(note);
    let off_screen = right < KEYS_WIDTH
        || left > axes.size.width
        || bottom < RULER_HEIGHT
        || top > axes.size.height - LANE_HEIGHT;
    (!off_screen).then(|| Rectangle {
        x: left,
        y: top,
        width: (right - left - 1.0).max(1.0),
        height: bottom - top - 1.0,
    })
}

/// The colour of the instrument that plays `part`; grey for a part nothing plays.
fn part_color(rows: &[InstrumentRow], part: Option<PartNumber>) -> Color {
    rows.iter()
        .find(|row| Some(row.part) == part)
        .map_or(theme::TEXT_MUTED, |row| row.color)
}

impl PianoRoll<'_> {
    pub(super) fn draw_grid(&self, frame: &mut canvas::Frame, axes: &RollAxes) {
        let size = axes.size;
        fill_clipped(frame, Rectangle::with_size(size), theme::WINDOW);
        let grid = grid_area(size);
        let lines = self.app.session.as_ref().map_or_else(Vec::new, |session| {
            // The grid's columns start right of the keys.
            grid_lines(
                &session.state().time_signatures,
                &axes.viewport,
                grid.width,
                self.app.view.piano_roll.snap.step,
            )
        });

        frame.with_clip(grid, |frame| {
            for pitch in visible_pitches(axes) {
                let y = axes.pitch_to_y(pitch);
                if is_black_key(pitch) {
                    frame.fill_rectangle(
                        Point::new(KEYS_WIDTH, y),
                        Size::new(grid.width, axes.row_height),
                        theme::CANVAS,
                    );
                }
                // A line under every C marks the octaves.
                let line = if pitch % 12 == 0 {
                    theme::LINE
                } else {
                    theme::SUBTLE_LINE
                };
                frame.fill_rectangle(
                    Point::new(KEYS_WIDTH, y + axes.row_height - 1.0),
                    Size::new(grid.width, 1.0),
                    line,
                );
            }
        });

        let columns = Rectangle {
            height: size.height - RULER_HEIGHT,
            ..grid
        };
        frame.with_clip(columns, |frame| {
            for line in &lines {
                let color = match line.kind {
                    LineKind::Bar => theme::LINE,
                    LineKind::Beat => Color {
                        a: 0.6,
                        ..theme::LINE
                    },
                    LineKind::Step => Color {
                        a: 0.3,
                        ..theme::LINE
                    },
                };
                let x = KEYS_WIDTH + line.x;
                let path = Path::line(Point::new(x, RULER_HEIGHT), Point::new(x, size.height));
                frame.stroke(&path, Stroke::default().with_width(1.0).with_color(color));
            }
            self.shade_outside(frame, axes);
            self.draw_loop_lines(frame, axes);
        });

        let top_strip = Rectangle::with_size(Size::new(size.width, RULER_HEIGHT));
        fill_clipped(frame, top_strip, theme::PANEL);
        let ruler = Rectangle {
            y: 0.0,
            height: RULER_HEIGHT,
            ..grid
        };
        frame.with_clip(ruler, |frame| {
            self.draw_clip_bars(frame, axes);
            for line in lines.iter().filter(|line| line.kind == LineKind::Bar) {
                frame.fill_text(small_text(
                    line.bar.to_string(),
                    Point::new(KEYS_WIDTH + line.x + 6.0, 3.5),
                    theme::TEXT_MUTED,
                ));
            }
        });
        let lane_line = Rectangle {
            x: 0.0,
            y: size.height - LANE_HEIGHT,
            width: size.width,
            height: 1.0,
        };
        fill_clipped(frame, lane_line, theme::ZONE_LINE);
        self.draw_keyboard(frame, axes);
        frame.fill_text(small_text(
            "Velocity".to_owned(),
            Point::new(12.0, size.height - LANE_HEIGHT / 2.0 - 7.0),
            theme::TEXT_MUTED,
        ));
    }

    /// The edited clip and the others on its track: the outlined ones first, so they are
    /// under everything, and the edited one last so it paints over.
    fn clips_on_track(&self) -> Vec<ShownClip<'_>> {
        let mut clips = self.neighbours();
        clips.sort_by_key(|clip| !self.is_outlined(clip));
        clips.push(self.shown.clone());
        clips
    }

    /// Darkens what no clip of the track plays.
    fn shade_outside(&self, frame: &mut canvas::Frame, axes: &RollAxes) {
        let mut ranges: Vec<TickRange> = self
            .clips_on_track()
            .iter()
            .map(|clip| clip.range)
            .collect();
        ranges.sort_by_key(|range| range.start);
        let height = axes.size.height - RULER_HEIGHT;
        let mut shade = |from: f32, to: f32| {
            frame.fill_rectangle(
                Point::new(from, RULER_HEIGHT),
                Size::new((to - from).max(0.0), height),
                OUTSIDE_SHADE,
            );
        };
        let mut lit_to = KEYS_WIDTH;
        for range in ranges {
            shade(lit_to, column(axes, range.start.0));
            lit_to = lit_to.max(column(axes, range.end.0));
        }
        shade(lit_to, axes.size.width);
    }

    /// A thin white line wherever a clip starts again.
    fn draw_loop_lines(&self, frame: &mut canvas::Frame, axes: &RollAxes) {
        // An outlined clip's lines would look like repeats of the edited one.
        for clip in self.clips_on_track() {
            if self.is_outlined(&clip) {
                continue;
            }
            for (origin, ticks) in clip.passes().skip(1) {
                let x = axes.project_tick_to_x(origin + ticks.start.cast_signed());
                if x > axes.size.width {
                    break;
                }
                frame.fill_rectangle(
                    Point::new(x, RULER_HEIGHT),
                    Size::new(LOOP_LINE_WIDTH, axes.size.height - RULER_HEIGHT),
                    LOOP_LINE,
                );
            }
        }
    }

    /// A bar under the ruler's numbers for each clip, white for the edited one.
    fn draw_clip_bars(&self, frame: &mut canvas::Frame, axes: &RollAxes) {
        let Some(session) = self.app.session.as_ref() else {
            return;
        };
        let color = track_color(session.state(), self.shown.track);
        for clip in self.clips_on_track() {
            let from = column(axes, clip.range.start.0) + 1.0;
            let to = column(axes, clip.range.end.0) - 1.0;
            let fill = if clip.placement == self.shown.placement {
                theme::TEXT
            } else if self.is_outlined(&clip) {
                Color {
                    a: OUTLINED_BAR_ALPHA,
                    ..color
                }
            } else {
                color
            };
            frame.fill_rectangle(
                Point::new(from, RULER_HEIGHT - CLIP_BAR_HEIGHT),
                Size::new((to - from).max(0.0), CLIP_BAR_HEIGHT),
                fill,
            );
        }
    }

    fn draw_keyboard(&self, frame: &mut canvas::Frame, axes: &RollAxes) {
        let keys = Rectangle {
            x: 0.0,
            width: KEYS_WIDTH,
            ..grid_area(axes.size)
        };
        let session = self.app.session.as_ref();
        let kit = session
            .and_then(|session| drum_kit(session.state(), self.shown.track, self.shown.part));
        frame.with_clip(keys, |frame| {
            for pitch in visible_pitches(axes) {
                let y = axes.pitch_to_y(pitch);
                frame.fill_rectangle(
                    Point::new(0.0, y),
                    Size::new(KEYS_WIDTH, axes.row_height - 1.0),
                    WHITE_KEY,
                );
                let pad = pad_name(kit, pitch, axes.row_height);
                // A pad's row stays white: its name would not read across a black key.
                if is_black_key(pitch) && pad.is_none() {
                    frame.fill_rectangle(
                        Point::new(0.0, y),
                        Size::new(BLACK_KEY_WIDTH, axes.row_height - 1.0),
                        BLACK_KEY,
                    );
                }
                let label = match pad {
                    Some(name) => Some((name.to_owned(), 6.0)),
                    // C and A are enough to find your place.
                    None if matches!(pitch % 12, 0 | 9) => {
                        Some((key_name(pitch), BLACK_KEY_WIDTH + 6.0))
                    }
                    None => None,
                };
                if let Some((label, x)) = label {
                    let position = Point::new(x, y + 1.0);
                    frame.fill_text(small_text(label, position, theme::TEXT_ON_COLOR));
                }
            }
        });
    }

    pub(super) fn draw_notes(&self, frame: &mut canvas::Frame, axes: &RollAxes) {
        let Some(session) = self.app.session.as_ref() else {
            return;
        };
        let rows = instruments::rows(session.state(), self.shown.track);
        // Outlines and the other instruments' notes go under the ones being edited.
        for clip in self.clips_on_track() {
            self.draw_faint_notes(frame, axes, &clip, &rows);
        }
        for clip in self.clips_on_track() {
            if self.is_outlined(&clip) {
                continue;
            }
            let edited = clip.placement == self.shown.placement;
            let selected = self.selected_in(&clip);
            // The edited clip, when it plays only once, also shows the notes it leaves out.
            let shows_unplayed = edited && !clip.looped();
            for (index, (origin, played)) in clip.passes().enumerate() {
                let axes = RollAxes { origin, ..*axes };
                if axes.tick_to_x(played.start) > axes.size.width {
                    break;
                }
                if !shows_unplayed && axes.tick_to_x(played.end) < KEYS_WIDTH {
                    continue;
                }
                let notes = clip.contents().notes.iter().filter_map(|(id, note)| {
                    let end = note.start.0 + note.length.0;
                    let heard = note.start.0 < played.end && end > played.start;
                    if !heard && !shows_unplayed {
                        return None;
                    }
                    // In All a selected note keeps its colour, and takes an outline.
                    let fill = if clip.all {
                        part_color(&rows, clip.part_of(*id))
                    } else if selected.contains(id) {
                        theme::TEXT
                    } else {
                        part_color(&rows, Some(clip.part))
                    };
                    let alpha = if !heard {
                        OUTSIDE_NOTE_ALPHA
                    } else if index > 0 {
                        REPEAT_NOTE_ALPHA
                    } else {
                        1.0
                    };
                    // A note that runs past a repeat is cut where the clip starts again.
                    let mut drawn = *note;
                    if !shows_unplayed {
                        let start = note.start.0.max(played.start);
                        drawn.start = Tick(start);
                        drawn.length = Tick(end.min(played.end) - start);
                    }
                    Some((*id, drawn, Color { a: alpha, ..fill }))
                });
                let painted = notes.clone().map(|(_, note, color)| (note, color));
                self.draw_note_blocks(frame, &axes, painted.clone(), true);
                if !clip.all {
                    self.draw_stems(frame, &axes, painted);
                    continue;
                }
                // In All only the selected notes are outlined and show their velocity.
                let picked = notes.filter(|(id, ..)| selected.contains(id));
                let outlines = picked.clone().map(|(_, note, _)| (note, theme::TEXT));
                self.draw_outlines(frame, &axes, outlines);
                let stems = picked.map(|(_, note, color)| (note, color));
                self.draw_stems(frame, &axes, stems);
            }
        }
    }

    /// The notes of `clip` that are not edited, with no names or stems: see-through, or only
    /// outlined when the clip plays at the same time as the edited one.
    fn draw_faint_notes(
        &self,
        frame: &mut canvas::Frame,
        axes: &RollAxes,
        clip: &ShownClip,
        rows: &[InstrumentRow],
    ) {
        let edited = clip.placement == self.shown.placement;
        let shows_unplayed = edited && !clip.looped();
        let outlined = self.is_outlined(clip);
        let base_alpha = if outlined {
            OUTLINE_ALPHA
        } else {
            FAINT_NOTE_ALPHA
        };
        for (index, (origin, played)) in clip.passes().enumerate() {
            let axes = RollAxes { origin, ..*axes };
            if axes.tick_to_x(played.start) > axes.size.width {
                break;
            }
            for (&number, part) in &clip.clip.parts {
                let solid = if clip.all {
                    rows.iter().any(|row| row.part == number)
                } else {
                    number == clip.part
                };
                if solid && !outlined {
                    continue;
                }
                let color = part_color(rows, Some(number));
                let notes = part.notes.values().filter_map(|note| {
                    let end = note.start.0 + note.length.0;
                    let heard = note.start.0 < played.end && end > played.start;
                    if !heard && !shows_unplayed {
                        return None;
                    }
                    let alpha = if !heard {
                        OUTSIDE_NOTE_ALPHA
                    } else if index > 0 {
                        REPEAT_NOTE_ALPHA
                    } else {
                        1.0
                    };
                    let mut drawn = *note;
                    if !shows_unplayed {
                        let start = note.start.0.max(played.start);
                        drawn.start = Tick(start);
                        drawn.length = Tick(end.min(played.end) - start);
                    }
                    let fill = Color {
                        a: alpha * base_alpha,
                        ..color
                    };
                    Some((drawn, fill))
                });
                if outlined {
                    self.draw_outlines(frame, &axes, notes);
                } else {
                    self.draw_note_blocks(frame, &axes, notes, false);
                }
            }
        }
    }

    /// A 1 px line inside each note's edge.
    fn draw_outlines(
        &self,
        frame: &mut canvas::Frame,
        axes: &RollAxes,
        notes: impl Iterator<Item = (MidiNote, Color)>,
    ) {
        let size = axes.size;
        frame.with_clip(grid_area(size), |frame| {
            for (note, color) in notes {
                let Some(area) = note_area(axes, &note) else {
                    continue;
                };
                let body = Path::rounded_rectangle(
                    Point::new(area.x + 0.5, area.y + 0.5),
                    Size::new((area.width - 1.0).max(0.0), area.height - 1.0),
                    2.0.into(),
                );
                frame.stroke(&body, Stroke::default().with_width(1.0).with_color(color));
            }
        });
    }

    /// Erased notes, shrinking towards their centres wherever they were shown.
    fn draw_exits(&self, frame: &mut canvas::Frame, axes: &RollAxes) {
        let Some(session) = self.app.session.as_ref() else {
            return;
        };
        let rows = instruments::rows(session.state(), self.shown.track);
        let now = Instant::now();
        for fade in &self.app.clip_fades {
            let ClipFadeKind::Note { clip, part, note } = &fade.kind else {
                continue;
            };
            let scale = exit_scale(fade.seconds(now));
            let color = part_color(&rows, Some(*part));
            for shown in self.clips_on_track() {
                if shown.clip_id != *clip || self.is_outlined(&shown) {
                    continue;
                }
                let unplayed_too = shown.placement == self.shown.placement && !shown.looped();
                for (origin, played) in shown.passes() {
                    let end = note.start.0 + note.length.0;
                    let heard = note.start.0 < played.end && end > played.start;
                    if !heard && !unplayed_too {
                        continue;
                    }
                    let axes = RollAxes { origin, ..*axes };
                    let (left, right, top, bottom) = axes.note_bounds(note);
                    let area = Rectangle {
                        x: left,
                        y: top,
                        width: (right - left - 1.0).max(1.0),
                        height: bottom - top - 1.0,
                    };
                    frame.with_clip(grid_area(axes.size), |frame| {
                        frame.with_save(|frame| {
                            let center = area.center();
                            if scale < 0.02 {
                                return;
                            }
                            frame.translate(Vector::new(center.x, center.y));
                            frame.scale(scale);
                            frame.translate(Vector::new(-center.x, -center.y));
                            let body =
                                Path::rounded_rectangle(area.position(), area.size(), 2.0.into());
                            frame.fill(&body, color);
                            let named = area.width >= NAMED_NOTE_WIDTH
                                && axes.row_height >= NAMED_ROW_HEIGHT;
                            if named {
                                frame.fill_text(small_text(
                                    key_name(note.pitch),
                                    Point::new(left.max(KEYS_WIDTH) + 4.0, top + 1.0),
                                    theme::TEXT_ON_COLOR,
                                ));
                            }
                        });
                    });
                }
            }
        }
    }

    fn draw_note_blocks(
        &self,
        frame: &mut canvas::Frame,
        axes: &RollAxes,
        notes: impl Iterator<Item = (MidiNote, Color)>,
        named: bool,
    ) {
        let size = axes.size;
        frame.with_clip(grid_area(size), |frame| {
            for (note, fill) in notes {
                let Some(area) = note_area(axes, &note) else {
                    continue;
                };
                let body = Path::rounded_rectangle(area.position(), area.size(), 2.0.into());
                frame.fill(&body, fill);
                if named && area.width >= NAMED_NOTE_WIDTH && axes.row_height >= NAMED_ROW_HEIGHT {
                    frame.fill_text(small_text(
                        key_name(note.pitch),
                        Point::new(area.x.max(KEYS_WIDTH) + 4.0, area.y + 1.0),
                        theme::TEXT_ON_COLOR,
                    ));
                }
            }
        });
    }

    fn draw_stems(
        &self,
        frame: &mut canvas::Frame,
        axes: &RollAxes,
        notes: impl Iterator<Item = (MidiNote, Color)>,
    ) {
        let size = axes.size;
        frame.with_clip(lane_area(size), |frame| {
            for (note, fill) in notes {
                let x = axes.tick_to_x(note.start.0);
                if x < KEYS_WIDTH - STEM_HEAD || x > size.width + STEM_HEAD {
                    continue;
                }
                let top = axes.velocity_to_y(note.velocity);
                frame.fill_rectangle(
                    Point::new(x, top),
                    Size::new(STEM_WIDTH, size.height - top),
                    fill,
                );
                frame.fill_rectangle(
                    Point::new(x - STEM_HEAD / 2.0 + STEM_WIDTH / 2.0, top),
                    Size::new(STEM_HEAD, STEM_HEAD / 2.0),
                    fill,
                );
            }
        });
    }

    /// The hovered key, the selection box and the playhead. Drawn fresh each frame.
    pub(super) fn draw_overlay(
        &self,
        frame: &mut canvas::Frame,
        axes: &RollAxes,
        hovered_key: Option<u8>,
        selection_box: Option<(Point, Point)>,
    ) {
        if let Some((from, to)) = selection_box {
            let grid = grid_area(axes.size);
            let area = Path::rectangle(
                Point::new(from.x.min(to.x), from.y.min(to.y)),
                Size::new((to.x - from.x).abs(), (to.y - from.y).abs()),
            );
            frame.with_clip(grid, |frame| {
                frame.fill(
                    &area,
                    Color {
                        a: 0.12,
                        ..theme::TEXT
                    },
                );
                frame.stroke(
                    &area,
                    Stroke::default().with_width(1.0).with_color(theme::TEXT),
                );
            });
        }
        if let Some(pitch) = hovered_key {
            frame.fill_rectangle(
                Point::new(0.0, axes.pitch_to_y(pitch)),
                Size::new(KEYS_WIDTH, axes.row_height - 1.0),
                Color {
                    a: 0.35,
                    ..theme::PLAY
                },
            );
        }
        self.draw_exits(frame, axes);
        let playhead = self.app.playhead().0.cast_signed();
        let x = axes.project_tick_to_x(playhead);
        if x >= KEYS_WIDTH {
            frame.fill_rectangle(
                Point::new(x - PLAYHEAD_WIDTH / 2.0, 0.0),
                Size::new(PLAYHEAD_WIDTH, axes.size.height),
                theme::TEXT,
            );
            let handle = Path::rounded_rectangle(
                Point::new(x - PLAYHEAD_HANDLE / 2.0, 0.0),
                Size::new(PLAYHEAD_HANDLE, PLAYHEAD_HANDLE),
                3.0.into(),
            );
            frame.fill(&handle, theme::TEXT);
        }
    }
}

#[cfg(test)]
mod tests {
    use daw_model::{AssetId, DeviceTarget, EditCommand, Pad, PadLayer};

    use super::*;
    use crate::app::tests::{app_with_project, edit, wrap};

    #[test]
    fn a_row_with_a_pad_takes_its_name_unless_it_is_too_short() {
        let mut kit = DrumKit::default();
        let kick = Pad {
            name: "Kick".to_owned(),
            layers: vec![PadLayer {
                asset: AssetId::new(1),
                file: "Kick.wav".to_owned(),
                from: 1,
            }],
            gain_db: 0.0,
            pan: 0.0,
            tune_semitones: 0.0,
            choke: 0,
            start: 0.0,
            length: 1.0,
            decay_s: 0.0,
            gate: false,
        };
        kit.pads.insert(36, kick);

        assert_eq!(pad_name(Some(&kit), 36, 14.0), Some("Kick"));
        assert_eq!(pad_name(Some(&kit), 37, 14.0), None);
        assert_eq!(pad_name(Some(&kit), 36, 8.0), None);
        assert_eq!(pad_name(None, 36, 14.0), None);
    }

    #[test]
    fn the_keys_name_the_pads_of_a_drum_kit_in_a_container() {
        let dir = tempfile::TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let (_, chain) = wrap(&mut app);
        let track = app.view.selected_track.unwrap();
        let found = |app: &crate::app::App| {
            let state = app.session.as_ref().unwrap().state();
            drum_kit(state, track, PartNumber::FIRST).is_some()
        };
        assert!(!found(&app));

        let replace = EditCommand::GeneratorReplace {
            target: DeviceTarget::Chain(chain),
            device: DeviceKind::Stock(StockDevice::DrumKit(DrumKit::default())),
        };
        edit(&mut app, replace);
        assert!(found(&app));
    }
}
