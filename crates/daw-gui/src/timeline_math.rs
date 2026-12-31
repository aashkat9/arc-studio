//! Pure maths for the timeline: scroll and zoom, snapping, and which part of a file a pixel
//! column shows. Nothing here touches iced or the session.

use daw_core::{PeakBucket, PeakLevel};
use daw_model::{
    Asset, AudioClip, MidiClip, PPQN, PartNumber, TempoMap, Tick, TickRange, TimeSignature,
    TimeSignatureMap, bar_beat_sixteenth, bar_start, loop_passes, sample_to_tick, tick_to_sample,
    ticks_per_beat,
};
use iced::Rectangle;

pub const MIN_PX_PER_TICK: f64 = 0.002;
pub const MAX_PX_PER_TICK: f64 = 1.0;
/// 52 px per 4/4 bar, as in the wireframes.
const DEFAULT_PX_PER_TICK: f64 = 52.0 / 3840.0;

/// How long a right-clicked clip or note takes to shrink away: the spring's first arrival at
/// nothing.
pub const EXIT_SECONDS: f32 = 0.05;

/// How much of its size a clip or note still has `seconds` after it was deleted: a spring of
/// mass 1, stiffness 7776 and damping 144 let go from full size.
#[must_use]
pub fn exit_scale(seconds: f32) -> f32 {
    // From the spring: it decays at damping / 2 and swings at sqrt(stiffness - decay²).
    const DECAY: f32 = 72.0;
    const SWING: f32 = 50.911_69;
    if seconds >= EXIT_SECONDS {
        return 0.0;
    }
    let (sin, cos) = (SWING * seconds).sin_cos();
    let left = (-DECAY * seconds).exp() * (cos + DECAY / SWING * sin);
    left.clamp(0.0, 1.0)
}

/// Which part of the project the timeline shows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Viewport {
    pub scroll_x_ticks: f64,
    pub px_per_tick: f64,
    pub scroll_y_px: f32,
}

impl Default for Viewport {
    fn default() -> Self {
        Self {
            scroll_x_ticks: 0.0,
            px_per_tick: DEFAULT_PX_PER_TICK,
            scroll_y_px: 0.0,
        }
    }
}

impl Viewport {
    #[must_use]
    pub fn tick_to_x(&self, tick: Tick) -> f32 {
        ((tick.0 as f64 - self.scroll_x_ticks) * self.px_per_tick) as f32
    }

    /// The tick under column `x`, never before the start of the project.
    #[must_use]
    pub fn x_to_tick(&self, x: f32) -> Tick {
        let tick = self.scroll_x_ticks + f64::from(x) / self.px_per_tick;
        Tick(tick.max(0.0).round() as u64)
    }

    /// Zooms by `factor` and keeps the tick under column `anchor_x` where it is.
    pub fn zoom_at(&mut self, anchor_x: f32, factor: f64) {
        let anchored_tick = self.scroll_x_ticks + f64::from(anchor_x) / self.px_per_tick;
        self.px_per_tick = (self.px_per_tick * factor).clamp(MIN_PX_PER_TICK, MAX_PX_PER_TICK);
        self.scroll_x_ticks = (anchored_tick - f64::from(anchor_x) / self.px_per_tick).max(0.0);
    }

    pub fn scroll_by(&mut self, dx_px: f32, dy_px: f32, max_scroll_y: f32) {
        self.scroll_x_ticks = (self.scroll_x_ticks + f64::from(dx_px) / self.px_per_tick).max(0.0);
        self.scroll_y_px = (self.scroll_y_px + dy_px).clamp(0.0, max_scroll_y.max(0.0));
    }

    /// The track row under `y`, measured from the top of the rows (below the ruler).
    #[must_use]
    pub fn row_at(&self, y: f32, row_height: f32) -> Option<usize> {
        let absolute = y + self.scroll_y_px;
        if absolute < 0.0 {
            return None;
        }
        Some((absolute / row_height) as usize)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Snap {
    #[default]
    Bar,
    Beat,
    Half,
    Quarter,
    Eighth,
    Sixteenth,
    ThirtySecond,
    Off,
}

/// A view's snap, the arrangement's or the piano roll's: the division picked and whether the
/// magnet is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SnapSetting {
    pub step: Snap,
    pub on: bool,
}

impl Default for SnapSetting {
    fn default() -> Self {
        Self {
            step: Snap::Beat,
            on: true,
        }
    }
}

impl SnapSetting {
    #[must_use]
    pub fn effective(self) -> Snap {
        if self.on { self.step } else { Snap::Off }
    }
}

/// The snap a drag uses: the chosen one, or none while Alt is held. Shared with the piano roll.
#[must_use]
pub fn effective_snap(chosen: Snap, alt_held: bool) -> Snap {
    if alt_held { Snap::Off } else { chosen }
}

impl Snap {
    pub const ARRANGE: [Snap; 7] = [
        Snap::Bar,
        Snap::Beat,
        Snap::Half,
        Snap::Quarter,
        Snap::Eighth,
        Snap::Sixteenth,
        Snap::ThirtySecond,
    ];
    pub const PIANO_ROLL: [Snap; 5] = [
        Snap::Bar,
        Snap::Beat,
        Snap::Eighth,
        Snap::Sixteenth,
        Snap::ThirtySecond,
    ];

    /// The distance between the grid lines inside a bar of `signature`. A bar is one step of
    /// [`Snap::Bar`], and [`Snap::Off`] steps by a tick.
    #[must_use]
    pub fn step_ticks(self, signature: TimeSignature) -> u64 {
        match self {
            Snap::Bar => ticks_per_beat(signature) * u64::from(signature.numerator),
            Snap::Beat => ticks_per_beat(signature),
            Snap::Half => PPQN * 2,
            Snap::Quarter => PPQN,
            Snap::Eighth => PPQN / 2,
            Snap::Sixteenth => PPQN / 4,
            Snap::ThirtySecond => PPQN / 8,
            Snap::Off => 1,
        }
    }
}

impl std::fmt::Display for Snap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Snap::Bar => f.write_str("Bar"),
            Snap::Beat => f.write_str("Beat"),
            Snap::Half => f.write_str("1/2"),
            Snap::Quarter => f.write_str("1/4"),
            Snap::Eighth => f.write_str("1/8"),
            Snap::Sixteenth => f.write_str("1/16"),
            Snap::ThirtySecond => f.write_str("1/32"),
            Snap::Off => f.write_str("Off"),
        }
    }
}

/// The nearest grid line to `tick`, following every time-signature change. Grid lines count
/// from the start of each bar.
#[must_use]
pub fn snap_tick(signatures: &TimeSignatureMap, tick: Tick, snap: Snap) -> Tick {
    if snap == Snap::Off {
        return tick;
    }
    let bar = bar_beat_sixteenth(signatures, tick).bar;
    let this_bar = bar_start(signatures, bar);
    let next_bar = bar_start(signatures, bar + 1);
    if snap == Snap::Bar {
        let nearer_end = tick.0.abs_diff(next_bar.0) < tick.0.abs_diff(this_bar.0);
        return if nearer_end { next_bar } else { this_bar };
    }
    let step = snap.step_ticks(signatures.signature_at(this_bar));
    let steps_in = (tick.0 - this_bar.0 + step / 2) / step;
    let line = this_bar.0 + steps_in * step;
    // A step that does not divide the bar, such as a half note in 3/4, can end further from
    // `tick` than the next bar line.
    let nearer_bar = tick.0.abs_diff(next_bar.0) < tick.0.abs_diff(line);
    Tick(if nearer_bar || line > next_bar.0 {
        next_bar.0
    } else {
        line
    })
}

/// The last grid line at or before `tick`: the start of the cell `tick` is in.
#[must_use]
pub fn snap_tick_down(signatures: &TimeSignatureMap, tick: Tick, snap: Snap) -> Tick {
    if snap == Snap::Off {
        return tick;
    }
    let bar = bar_beat_sixteenth(signatures, tick).bar;
    let this_bar = bar_start(signatures, bar);
    if snap == Snap::Bar {
        return this_bar;
    }
    let step = snap.step_ticks(signatures.signature_at(this_bar));
    Tick(this_bar.0 + (tick.0 - this_bar.0) / step * step)
}

/// Index of the coarsest level that still has at least one bucket per pixel, or the finest
/// when even that is too coarse. `bucket_frames` lists the levels finest first.
#[must_use]
pub fn peak_level_for(frames_per_pixel: f64, bucket_frames: &[u32]) -> usize {
    bucket_frames
        .iter()
        .rposition(|frames| f64::from(*frames) <= frames_per_pixel)
        .unwrap_or(0)
}

/// The file frame shown at `tick` of a placement that starts at `placement_start`: the clip's
/// trimmed start, plus where the placement starts inside the clip, plus the time since the
/// placement began, converted to the file's own rate.
#[must_use]
pub fn tick_to_source_frame(
    tick: Tick,
    placement_start: Tick,
    source_offset_samples: u64,
    clip: &AudioClip,
    asset: &Asset,
    tempo: &TempoMap,
    project_rate: u32,
) -> u64 {
    let into_placement = tick_to_sample(tick, tempo, project_rate).saturating_sub(tick_to_sample(
        placement_start,
        tempo,
        project_rate,
    ));
    let rate_ratio = f64::from(asset.sample_rate) / f64::from(project_rate);
    let offset_frames = (source_offset_samples as f64 * rate_ratio).round() as u64;
    clip.source_start + offset_frames + (into_placement as f64 * rate_ratio).round() as u64
}

/// Where a placement would run if it showed all of its clip: how far its edges can be
/// dragged out. The clip's samples sit at fixed positions on the timeline, so this follows
/// from where the placement's own first sample is. Both counts are in project-rate samples.
#[must_use]
pub fn full_extent(
    range: TickRange,
    offset_samples: u64,
    clip_samples: u64,
    tempo: &TempoMap,
    project_rate: u32,
) -> TickRange {
    let start_sample =
        tick_to_sample(range.start, tempo, project_rate).saturating_sub(offset_samples);
    let end_sample = start_sample + clip_samples;
    TickRange {
        start: sample_to_tick(start_sample, tempo, project_rate),
        end: sample_to_tick(end_sample, tempo, project_rate),
    }
}

/// How tall one note block is drawn on a clip.
const NOTE_HEIGHT: f32 = 4.0;

/// One block per note of any instrument in the `visible` ticks that start `offset` ticks into `clip`,
/// looping it, with `area` spanning those ticks. The highest key sits at the top of `area`, the lowest at the
/// bottom, and a single key in the middle.
#[must_use]
pub fn note_rects(
    clip: &MidiClip,
    offset: Tick,
    visible: Tick,
    area: Rectangle,
) -> Vec<(Rectangle, PartNumber)> {
    let mut heard: Vec<(u64, u64, u8, PartNumber)> = Vec::new();
    for pass in loop_passes(offset.0, visible.0, clip.length) {
        // Every part, so a clip never looks emptier than it is.
        let notes = clip
            .parts
            .iter()
            .flat_map(|(&number, part)| part.notes.values().map(move |note| (number, note)));
        for (part, note) in notes {
            let from = note.start.0.max(pass.ticks.start);
            let to = note
                .start
                .0
                .saturating_add(note.length.0)
                .min(pass.ticks.end);
            if from < to {
                let in_area = |tick: u64| pass.at + (tick - pass.ticks.start);
                heard.push((in_area(from), in_area(to), note.pitch, part));
            }
        }
    }
    let (Some(low), Some(high)) = (
        heard.iter().map(|note| note.2).min(),
        heard.iter().map(|note| note.2).max(),
    ) else {
        return Vec::new();
    };
    let px_per_tick = f64::from(area.width) / visible.0 as f64;
    let travel = area.height - NOTE_HEIGHT;
    heard
        .into_iter()
        .map(|(from, to, pitch, part)| {
            let below_top = if low == high {
                0.5
            } else {
                f32::from(high - pitch) / f32::from(high - low)
            };
            let rect = Rectangle {
                x: area.x + (from as f64 * px_per_tick) as f32,
                y: area.y + below_top * travel,
                width: (((to - from) as f64 * px_per_tick) as f32).max(1.0),
                height: NOTE_HEIGHT,
            };
            (rect, part)
        })
        .collect()
}

/// The lowest and highest sample over the frames `start_frame..end_frame` (at least one
/// frame), across every channel, read from one peaks level. `None` past the end of the file.
#[must_use]
pub fn bucket_extent(
    level: &PeakLevel,
    channels: usize,
    start_frame: u64,
    end_frame: u64,
) -> Option<(f32, f32)> {
    let (first, last) = bucket_range(level, channels, start_frame, end_frame)?;
    let slice = &level.buckets[first * channels..last * channels];
    Some(extent_of(slice.iter()))
}

/// Like `bucket_extent`, but for one channel only.
#[must_use]
pub fn channel_extent(
    level: &PeakLevel,
    channels: usize,
    channel: usize,
    start_frame: u64,
    end_frame: u64,
) -> Option<(f32, f32)> {
    let (first, last) = bucket_range(level, channels, start_frame, end_frame)?;
    let slice = &level.buckets[first * channels..last * channels];
    Some(extent_of(slice.iter().skip(channel).step_by(channels)))
}

/// The frame-bucket indices `first..last` that cover `start_frame..end_frame`, or `None` past
/// the end of the file.
fn bucket_range(
    level: &PeakLevel,
    channels: usize,
    start_frame: u64,
    end_frame: u64,
) -> Option<(usize, usize)> {
    let frames_per_bucket = u64::from(level.frames_per_bucket);
    let first = usize::try_from(start_frame / frames_per_bucket).ok()?;
    let end_frame = end_frame.max(start_frame + 1);
    let last = usize::try_from(end_frame.div_ceil(frames_per_bucket)).ok()?;
    let last = last.min(level.buckets.len() / channels);
    if first >= last {
        return None;
    }
    Some((first, last))
}

fn extent_of<'a>(buckets: impl Iterator<Item = &'a PeakBucket>) -> (f32, f32) {
    buckets.fold((f32::INFINITY, f32::NEG_INFINITY), |(min, max), bucket| {
        (min.min(bucket.min), max.max(bucket.max))
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    Bar,
    Beat,
    /// A division of a beat, for snaps finer than a beat.
    Step,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GridLine {
    pub x: f32,
    pub kind: LineKind,
    /// The bar number, counted from 1.
    pub bar: u64,
}

const MIN_BEAT_LINE_PX: f32 = 8.0;
const MIN_STEP_PX: f64 = 8.0;
const MIN_BAR_LINE_PX: f32 = 24.0;

/// The grid lines that fall in a canvas `width_px` wide, down to the step of `finest`. Bars
/// are thinned out by powers of two when they would crowd, and beats and steps are left out
/// below a few pixels apart.
#[must_use]
pub fn grid_lines(
    signatures: &TimeSignatureMap,
    viewport: &Viewport,
    width_px: f32,
    finest: Snap,
) -> Vec<GridLine> {
    let first_bar = bar_beat_sixteenth(signatures, viewport.x_to_tick(0.0)).bar;
    let mut lines = Vec::new();
    let mut step = 1;
    let mut bar = first_bar;
    loop {
        let start = bar_start(signatures, bar);
        let x = viewport.tick_to_x(start);
        if x > width_px {
            break;
        }
        let signature = signatures.signature_at(start);
        let beat_ticks = ticks_per_beat(signature);
        let bar_px = (beat_ticks * u64::from(signature.numerator)) as f64 * viewport.px_per_tick;
        while (bar_px as f32) * (step as f32) < MIN_BAR_LINE_PX && step < 1 << 20 {
            step *= 2;
        }
        if (bar - 1).is_multiple_of(step) {
            lines.push(GridLine {
                x,
                kind: LineKind::Bar,
                bar,
            });
        }
        let beat_px = beat_ticks as f64 * viewport.px_per_tick;
        if beat_px as f32 >= MIN_BEAT_LINE_PX {
            for beat in 1..u64::from(signature.numerator) {
                let beat_x = viewport.tick_to_x(Tick(start.0 + beat * beat_ticks));
                lines.push(GridLine {
                    x: beat_x,
                    kind: LineKind::Beat,
                    bar,
                });
            }
        }
        let step_ticks = finest.step_ticks(signature);
        let is_finer_than_a_beat = finest != Snap::Off && step_ticks < beat_ticks;
        if is_finer_than_a_beat && step_ticks as f64 * viewport.px_per_tick >= MIN_STEP_PX {
            let bar_ticks = beat_ticks * u64::from(signature.numerator);
            let steps = (1..bar_ticks / step_ticks).map(|step| step * step_ticks);
            for offset in steps.filter(|offset| offset % beat_ticks != 0) {
                lines.push(GridLine {
                    x: viewport.tick_to_x(Tick(start.0 + offset)),
                    kind: LineKind::Step,
                    bar,
                });
            }
        }
        bar += 1;
    }
    lines
}

#[cfg(test)]
mod tests {
    fn rects_of(
        clip: &daw_model::MidiClip,
        offset: daw_model::Tick,
        visible: daw_model::Tick,
        area: iced::Rectangle,
    ) -> Vec<iced::Rectangle> {
        let rects = super::note_rects(clip, offset, visible, area);
        rects.into_iter().map(|(rect, _)| rect).collect()
    }

    #[test]
    fn a_deleted_thing_shrinks_from_full_size_to_nothing_and_never_past_it() {
        use super::{EXIT_SECONDS, exit_scale};

        // Eighteen steps to the end of the spring, and two past it.
        let sizes: Vec<f32> = (0..=20)
            .map(|step| exit_scale(step as f32 * EXIT_SECONDS / 18.0))
            .collect();

        assert_eq!(sizes[0], 1.0);
        assert!(sizes.windows(2).all(|pair| pair[1] <= pair[0]));
        assert!((sizes[8] - 0.34).abs() < 0.01);
        assert_eq!(sizes[20], 0.0);
    }
    #[test]
    fn notes_are_cut_to_the_visible_part_and_higher_keys_sit_higher() {
        use daw_model::{MidiClip, MidiNote, NoteId, PartNumber, Tick};
        use iced::{Point, Rectangle, Size};

        let note = |start, pitch| MidiNote {
            start: Tick(start),
            length: Tick(200),
            pitch,
            velocity: 100,
            channel: 0,
        };
        let clip = MidiClip {
            grown_from: None,
            length: Tick(1_000),
            parts: std::iter::once((
                PartNumber::FIRST,
                MidiPart {
                    notes: [
                        note(0, 50),   // ends before the offset
                        note(300, 60), // crosses the left edge
                        note(600, 72),
                        note(1_000, 80), // past the clip's end
                    ]
                    .into_iter()
                    .enumerate()
                    .map(|(id, note)| (NoteId::new(id as u64 + 1), note))
                    .collect(),
                    controllers: Vec::new(),
                },
            ))
            .collect(),
        };
        let area = Rectangle::new(Point::new(10.0, 20.0), Size::new(60.0, 31.0));

        let rects = rects_of(&clip, Tick(400), Tick(600), area);

        assert_eq!(rects.len(), 2);
        assert_eq!((rects[0].x, rects[0].width), (10.0, 10.0));
        assert_eq!((rects[1].x, rects[1].width), (30.0, 20.0));
        assert!(rects[1].y < rects[0].y);
        for rect in &rects {
            assert!(rect.y >= area.y && rect.y + rect.height <= area.y + area.height);
        }
    }

    #[test]
    fn notes_repeat_with_each_loop_of_the_clip() {
        use daw_model::{MidiClip, MidiNote, NoteId, PartNumber, Tick};
        use iced::{Point, Rectangle, Size};

        let note = MidiNote {
            start: Tick(100),
            length: Tick(100),
            pitch: 60,
            velocity: 100,
            channel: 0,
        };
        let clip = MidiClip {
            grown_from: None,
            length: Tick(400),
            parts: std::iter::once((
                PartNumber::FIRST,
                MidiPart {
                    notes: [(NoteId::new(1), note)].into_iter().collect(),
                    controllers: Vec::new(),
                },
            ))
            .collect(),
        };
        let area = Rectangle::new(Point::ORIGIN, Size::new(1_000.0, 20.0));

        let rects = rects_of(&clip, Tick(0), Tick(1_000), area);

        let starts: Vec<f32> = rects.iter().map(|rect| rect.x).collect();
        assert_eq!(starts, [100.0, 500.0, 900.0]);
    }

    #[test]
    fn a_single_pitch_stays_inside_the_area() {
        use daw_model::{MidiClip, MidiNote, NoteId, PartNumber, Tick};
        use iced::{Point, Rectangle, Size};

        let note = MidiNote {
            start: Tick(0),
            length: Tick(100),
            pitch: 60,
            velocity: 100,
            channel: 0,
        };
        let clip = MidiClip {
            grown_from: None,
            length: Tick(100),
            parts: std::iter::once((
                PartNumber::FIRST,
                MidiPart {
                    notes: std::iter::once((NoteId::new(1), note)).collect(),
                    controllers: Vec::new(),
                },
            ))
            .collect(),
        };
        let area = Rectangle::new(Point::ORIGIN, Size::new(100.0, 31.0));

        let rects = rects_of(&clip, Tick(0), Tick(100), area);

        assert!(rects[0].y > 0.0 && rects[0].y + rects[0].height < area.height);
    }

    #[test]
    fn the_magnet_turns_snapping_off_and_keeps_the_division() {
        let mut snap = SnapSetting::default();
        assert_eq!(snap.effective(), Snap::Beat);
        snap.on = false;
        assert_eq!(snap.effective(), Snap::Off);
        assert_eq!(snap.step, Snap::Beat);
    }

    #[test]
    fn a_half_note_that_does_not_divide_the_bar_still_snaps_to_the_nearest_line() {
        // Bars of three quarter notes: the lines are at 0, one half note and the next bar.
        let map = TimeSignatureMap::constant(TimeSignature::new(3, 4).unwrap());
        assert_eq!(snap_tick(&map, Tick(2 * PPQN), Snap::Half), Tick(2 * PPQN));
        assert_eq!(
            snap_tick(&map, Tick(3 * PPQN - 100), Snap::Half),
            Tick(3 * PPQN)
        );
    }

    #[test]
    fn alt_turns_snapping_off_only_while_held() {
        assert_eq!(effective_snap(Snap::Beat, true), Snap::Off);
        assert_eq!(effective_snap(Snap::Beat, false), Snap::Beat);
        assert_eq!(effective_snap(Snap::Off, false), Snap::Off);
    }

    use super::*;
    use daw_model::MidiPart;
    use daw_model::{PPQN, TimeSignature};

    fn four_four_then_three_four() -> TimeSignatureMap {
        let mut map = TimeSignatureMap::constant(TimeSignature::new(4, 4).unwrap());
        map.set(Tick(8 * PPQN), TimeSignature::new(3, 4).unwrap());
        map
    }

    #[test]
    fn x_and_tick_invert_each_other() {
        let view = Viewport {
            scroll_x_ticks: 1_000.0,
            px_per_tick: 0.1,
            scroll_y_px: 0.0,
        };
        let x = view.tick_to_x(Tick(5_000));
        assert_eq!(x, 400.0);
        assert_eq!(view.x_to_tick(x), Tick(5_000));
        assert_eq!(view.x_to_tick(-1_000.0), Tick(0), "never before the start");
    }

    #[test]
    fn zooming_keeps_the_tick_under_the_cursor() {
        let mut view = Viewport {
            scroll_x_ticks: 2_000.0,
            ..Viewport::default()
        };
        let before = view.x_to_tick(300.0);
        view.zoom_at(300.0, 2.0);
        let after = view.x_to_tick(300.0);
        assert!(before.0.abs_diff(after.0) <= 1, "{before:?} vs {after:?}");
        assert_eq!(view.px_per_tick, DEFAULT_PX_PER_TICK * 2.0);
    }

    #[test]
    fn zoom_is_clamped() {
        let mut view = Viewport::default();
        view.zoom_at(0.0, 1e9);
        assert_eq!(view.px_per_tick, MAX_PX_PER_TICK);
        view.zoom_at(0.0, 1e-12);
        assert_eq!(view.px_per_tick, MIN_PX_PER_TICK);
    }

    #[test]
    fn scrolling_stays_inside_the_project() {
        let mut view = Viewport::default();
        view.scroll_by(-100.0, -100.0, 50.0);
        assert_eq!((view.scroll_x_ticks, view.scroll_y_px), (0.0, 0.0));
        view.scroll_by(0.0, 500.0, 50.0);
        assert_eq!(view.scroll_y_px, 50.0);
    }

    #[test]
    fn rows_are_found_through_the_scroll() {
        let view = Viewport {
            scroll_y_px: 36.0,
            ..Viewport::default()
        };
        assert_eq!(view.row_at(0.0, 72.0), Some(0));
        assert_eq!(view.row_at(40.0, 72.0), Some(1));
        assert_eq!(view.row_at(-100.0, 72.0), None);
    }

    #[test]
    fn bars_snap_to_the_nearest_bar_line_across_a_signature_change() {
        let map = four_four_then_three_four();
        let bar = 4 * PPQN;
        assert_eq!(snap_tick(&map, Tick(bar + 100), Snap::Bar), Tick(bar));
        assert_eq!(
            snap_tick(&map, Tick(2 * bar - 100), Snap::Bar),
            Tick(2 * bar)
        );
        // Bar 3 starts at 8 quarter notes and is 3/4, so bar 4 starts at 11.
        assert_eq!(
            snap_tick(&map, Tick(11 * PPQN - 50), Snap::Bar),
            Tick(11 * PPQN)
        );
        assert_eq!(snap_tick(&map, Tick(9 * PPQN), Snap::Bar), Tick(8 * PPQN));
    }

    #[test]
    fn beats_snap_to_the_denominator_note() {
        let eighth = TimeSignatureMap::constant(TimeSignature::new(6, 8).unwrap());
        assert_eq!(snap_tick(&eighth, Tick(500), Snap::Beat), Tick(480));
        assert_eq!(snap_tick(&eighth, Tick(750), Snap::Beat), Tick(960));

        let map = four_four_then_three_four();
        assert_eq!(snap_tick(&map, Tick(PPQN + 400), Snap::Beat), Tick(PPQN));
        assert_eq!(
            snap_tick(&map, Tick(PPQN + 600), Snap::Beat),
            Tick(2 * PPQN)
        );
    }

    #[test]
    fn off_leaves_the_tick_alone() {
        let map = four_four_then_three_four();
        assert_eq!(snap_tick(&map, Tick(1_234), Snap::Off), Tick(1_234));
    }

    #[test]
    fn the_peak_level_is_the_coarsest_with_a_bucket_per_pixel() {
        let levels = [64, 256, 1_024, 4_096, 16_384];
        assert_eq!(peak_level_for(10.0, &levels), 0);
        assert_eq!(peak_level_for(64.0, &levels), 0);
        assert_eq!(peak_level_for(300.0, &levels), 1);
        assert_eq!(peak_level_for(5_000.0, &levels), 3);
        assert_eq!(peak_level_for(1e6, &levels), 4);
    }

    #[test]
    fn the_full_extent_reaches_back_by_the_source_offset_and_forward_to_the_clip_end() {
        let tempo = TempoMap::constant(120.0).unwrap();
        // At 120 bpm, 1 s is 1,920 ticks. A placement at 0.5 s showing the clip from 0.25 s in
        // would start the whole 1 s clip at 0.25 s and end it at 1.25 s.
        let range = TickRange {
            start: Tick(960),
            end: Tick(1_200),
        };
        let extent = full_extent(range, 12_000, 48_000, &tempo, 48_000);
        assert_eq!(
            extent,
            TickRange {
                start: Tick(480),
                end: Tick(2_400)
            }
        );
    }

    #[test]
    fn the_full_extent_never_starts_before_the_project() {
        let tempo = TempoMap::constant(120.0).unwrap();
        let range = TickRange {
            start: Tick(0),
            end: Tick(480),
        };
        let extent = full_extent(range, 12_000, 48_000, &tempo, 48_000);
        assert_eq!(extent.start, Tick(0));
    }

    #[test]
    fn bars_after_a_tempo_change_pick_the_level_for_their_own_frames() {
        let mut tempo = TempoMap::constant(120.0).unwrap();
        tempo.set(Tick(4 * PPQN), 30.0).unwrap();
        let asset = Asset {
            path: "audio/a.wav".to_owned(),
            sample_rate: 48_000,
            channels: 1,
            frames: 10_000_000,
            sha256: String::new(),
        };
        let clip = AudioClip {
            asset: daw_model::AssetId::new(1),
            source_start: 0,
            source_length: 10_000_000,
            gain_db: 0.0,
        };
        let level_sizes = [64, 256, 1_024, 4_096];
        let ticks_per_bar_width = 20;
        let level_at = |tick: u64| {
            let source =
                |t| tick_to_source_frame(Tick(t), Tick(0), 0, &clip, &asset, &tempo, 48_000);
            let frames = source(tick + ticks_per_bar_width) - source(tick);
            peak_level_for(frames as f64 / 2.0, &level_sizes)
        };

        // 120 bpm: 25 file frames per tick. 30 bpm: 100 frames per tick, so the same pixels
        // cover four times the audio and need a coarser level.
        assert!(level_at(5 * PPQN) > level_at(0));
    }

    #[test]
    fn a_44100_hz_file_in_a_48000_hz_project_maps_through_the_rate_ratio() {
        let tempo = TempoMap::constant(120.0).unwrap();
        let asset = Asset {
            path: "audio/a.wav".to_owned(),
            sample_rate: 44_100,
            channels: 1,
            frames: 1_000_000,
            sha256: String::new(),
        };
        let clip = AudioClip {
            asset: daw_model::AssetId::new(1),
            source_start: 1_000,
            source_length: 100_000,
            gain_db: 0.0,
        };
        // 120 bpm: one quarter note is 0.5 s, which is 24 000 project frames, 22 050 file frames.
        let frame = tick_to_source_frame(
            Tick(3 * PPQN),
            Tick(2 * PPQN),
            0,
            &clip,
            &asset,
            &tempo,
            48_000,
        );
        assert_eq!(frame, 1_000 + 22_050);
        let before_start =
            tick_to_source_frame(Tick(PPQN), Tick(2 * PPQN), 0, &clip, &asset, &tempo, 48_000);
        assert_eq!(
            before_start, 1_000,
            "ticks before the placement clamp to its start"
        );
    }

    #[test]
    fn bucket_extent_merges_channels_and_buckets_and_stops_at_the_end() {
        use daw_core::PeakBucket;
        let bucket = |min, max| PeakBucket { min, max };
        // Two channels, three frame buckets of 64 frames.
        let level = PeakLevel {
            frames_per_bucket: 64,
            buckets: vec![
                bucket(-0.1, 0.2),
                bucket(-0.3, 0.1),
                bucket(-0.5, 0.4),
                bucket(-0.2, 0.9),
                bucket(0.0, 0.1),
                bucket(-0.1, 0.1),
            ],
        };
        assert_eq!(bucket_extent(&level, 2, 0, 64), Some((-0.3, 0.2)));
        assert_eq!(bucket_extent(&level, 2, 0, 128), Some((-0.5, 0.9)));
        assert_eq!(
            bucket_extent(&level, 2, 100, 100),
            Some((-0.5, 0.9)),
            "at least one frame"
        );
        assert_eq!(bucket_extent(&level, 2, 192, 256), None, "past the end");
    }

    #[test]
    fn channel_extent_reads_one_channel() {
        let bucket = |min, max| PeakBucket { min, max };
        let level = PeakLevel {
            frames_per_bucket: 64,
            buckets: vec![
                bucket(-0.1, 0.2),
                bucket(-0.9, 0.8),
                bucket(-0.3, 0.4),
                bucket(-0.2, 0.1),
            ],
        };
        assert_eq!(channel_extent(&level, 2, 0, 0, 128), Some((-0.3, 0.4)));
        assert_eq!(channel_extent(&level, 2, 1, 0, 128), Some((-0.9, 0.8)));
        assert_eq!(channel_extent(&level, 2, 1, 128, 192), None, "past the end");
    }

    #[test]
    fn note_value_snaps_divide_the_bar_from_its_start() {
        let map = TimeSignatureMap::constant(TimeSignature::new(4, 4).unwrap());
        assert_eq!(snap_tick(&map, Tick(500), Snap::Eighth), Tick(480));
        assert_eq!(snap_tick(&map, Tick(400), Snap::Sixteenth), Tick(480));
        assert_eq!(snap_tick(&map, Tick(100), Snap::ThirtySecond), Tick(120));
        assert_eq!(snap_tick_down(&map, Tick(470), Snap::Sixteenth), Tick(240));
        assert_eq!(snap_tick_down(&map, Tick(3_839), Snap::Bar), Tick(0));
        assert_eq!(snap_tick_down(&map, Tick(1_234), Snap::Off), Tick(1_234));
        assert_eq!(Snap::ThirtySecond.to_string(), "1/32");
    }

    #[test]
    fn step_lines_show_between_beats_when_there_is_room() {
        let map = TimeSignatureMap::constant(TimeSignature::new(4, 4).unwrap());
        let view = Viewport {
            px_per_tick: 0.05,
            ..Viewport::default()
        };
        // A sixteenth is 12 px: three step lines in each beat.
        let lines = grid_lines(&map, &view, 190.0, Snap::Sixteenth);
        let steps = lines.iter().filter(|l| l.kind == LineKind::Step).count();
        assert_eq!(steps, 4 * 3);
        // A thirty-second is 6 px, too close to draw.
        let lines = grid_lines(&map, &view, 190.0, Snap::ThirtySecond);
        assert!(lines.iter().all(|l| l.kind != LineKind::Step));
    }

    #[test]
    fn a_bar_is_52_px_wide_at_the_default_zoom() {
        let view = Viewport::default();
        assert_eq!(view.tick_to_x(Tick(3840)), 52.0);
    }

    #[test]
    fn grid_lines_follow_bars_and_beats() {
        let map = TimeSignatureMap::constant(TimeSignature::new(4, 4).unwrap());
        let view = Viewport {
            px_per_tick: 0.05,
            ..Viewport::default()
        };
        // 0.05 px per tick: a beat is 48 px and a bar 192 px.
        let lines = grid_lines(&map, &view, 400.0, Snap::Beat);
        let bars: Vec<f32> = lines
            .iter()
            .filter(|l| l.kind == LineKind::Bar)
            .map(|l| l.x)
            .collect();
        assert_eq!(bars, [0.0, 192.0, 384.0]);
        let beats = lines.iter().filter(|l| l.kind == LineKind::Beat).count();
        assert_eq!(beats, 3 * 3, "three beat lines inside each of three bars");
    }

    #[test]
    fn grid_lines_thin_out_when_zoomed_far_out() {
        let map = TimeSignatureMap::constant(TimeSignature::new(4, 4).unwrap());
        let view = Viewport {
            px_per_tick: MIN_PX_PER_TICK,
            ..Viewport::default()
        };
        let lines = grid_lines(&map, &view, 400.0, Snap::Beat);
        assert!(
            lines.iter().all(|l| l.kind == LineKind::Bar),
            "no beats at this zoom"
        );
        assert!(
            lines.windows(2).all(|pair| pair[1].x - pair[0].x >= 23.9),
            "{lines:?}"
        );
    }

    #[test]
    fn a_clip_shows_the_notes_of_every_part() {
        use daw_model::{MidiClip, MidiNote, NoteId, PartNumber, Tick};
        use iced::{Point, Rectangle, Size};

        let mut clip = MidiClip {
            grown_from: None,
            length: Tick(400),
            parts: Default::default(),
        };
        for (id, number) in [(1, "1"), (2, "3")] {
            let number: PartNumber = number.parse().unwrap();
            let note = MidiNote {
                start: Tick(0),
                length: Tick(100),
                pitch: 60 + id as u8,
                velocity: 100,
                channel: 0,
            };
            clip.edit_part(number, |part| {
                part.notes.insert(NoteId::new(id), note);
            });
        }
        let area = Rectangle::new(Point::ORIGIN, Size::new(100.0, 31.0));

        let rects = super::note_rects(&clip, Tick(0), Tick(400), area);
        let parts: Vec<String> = rects.iter().map(|(_, part)| part.to_string()).collect();
        assert_eq!(parts, ["1", "3"]);
    }
}
