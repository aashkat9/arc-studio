//! Pure maths for the Editor tab's canvas: where a source frame and a clip gain sit on the
//! canvas, where a dragged trim handle may go, and the seconds ruler. Nothing here touches
//! iced or the session.

/// What the clip-gain line can reach by dragging. The model allows -100 to +24 dB, but a line
/// spread over that range is too coarse to place; lower values pin the line to the bottom.
pub const GAIN_RANGE_DB: (f32, f32) = (-24.0, 24.0);

/// The seconds ruler across the top of the canvas.
pub const RULER_HEIGHT: f32 = 20.0;
/// Room left of the waveform for the dB scale.
pub const LEFT_GUTTER: f32 = 72.0;
pub const RIGHT_MARGIN: f32 = 24.0;
/// Space above and below the waveform, so a handle or the gain tag at either end stays visible.
pub const WAVE_PADDING: f32 = 12.0;

/// A trim never gets shorter than this.
const MIN_TRIM_SECONDS: f64 = 0.001;
/// Ruler labels are at least this far apart.
const MIN_LABEL_GAP_PX: f64 = 100.0;
const LARGEST_RULER_STEP_SECONDS: f64 = 50_000.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrimHandle {
    Start,
    End,
}

/// Maps the Editor canvas to source frames and clip gain. The waveform spans the whole source
/// file, so a frame's place does not change when the trim does.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EditorAxes {
    pub width: f32,
    pub height: f32,
    pub total_frames: u64,
}

impl EditorAxes {
    pub fn new(width: f32, height: f32, total_frames: u64) -> Self {
        Self {
            width,
            height,
            total_frames,
        }
    }

    pub fn left(&self) -> f32 {
        LEFT_GUTTER
    }

    pub fn right(&self) -> f32 {
        (self.width - RIGHT_MARGIN).max(LEFT_GUTTER + 1.0)
    }

    pub fn top(&self) -> f32 {
        RULER_HEIGHT + WAVE_PADDING
    }

    pub fn bottom(&self) -> f32 {
        (self.height - WAVE_PADDING).max(self.top() + 1.0)
    }

    pub fn center_y(&self) -> f32 {
        f32::midpoint(self.top(), self.bottom())
    }

    pub fn wave_width(&self) -> f32 {
        self.right() - self.left()
    }

    pub fn frame_to_x(&self, frame: u64) -> f32 {
        if self.total_frames == 0 {
            return self.left();
        }
        let position = frame.min(self.total_frames) as f64 / self.total_frames as f64;
        self.left() + position as f32 * self.wave_width()
    }

    /// The frame under column `x`, limited to the file.
    pub fn x_to_frame(&self, x: f32) -> u64 {
        let position = f64::from(((x - self.left()) / self.wave_width()).clamp(0.0, 1.0));
        (position * self.total_frames as f64).round() as u64
    }

    /// The top of the waveform is the highest gain, and 0 dB is the middle.
    pub fn gain_to_y(&self, gain_db: f32) -> f32 {
        let (min, max) = GAIN_RANGE_DB;
        let position = (gain_db.clamp(min, max) - min) / (max - min);
        self.bottom() - position * (self.bottom() - self.top())
    }

    /// The gain under row `y`, limited to the range and rounded to 0.1 dB, which is what the
    /// inspector shows.
    pub fn y_to_gain(&self, y: f32) -> f32 {
        let (min, max) = GAIN_RANGE_DB;
        let position = ((self.bottom() - y) / (self.bottom() - self.top())).clamp(0.0, 1.0);
        let gain_db = min + position * (max - min);
        (gain_db * 10.0).round() / 10.0
    }

    /// The row of one channel's waveform: the area is split into equal lanes with a gap
    /// between them. One channel gets the whole area.
    pub fn lane(&self, channel: usize, channel_count: usize) -> Lane {
        let count = channel_count.max(1) as f32;
        let height = (self.bottom() - self.top() - LANE_GAP * (count - 1.0)) / count;
        let top = self.top() + channel as f32 * (height + LANE_GAP);
        Lane {
            center_y: top + height / 2.0,
            half_height: height / 2.0,
        }
    }
}

/// Space between two channels' waveforms.
const LANE_GAP: f32 = 4.0;

/// Where one channel's waveform sits, and how far a full-scale peak reaches from its centre.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lane {
    pub center_y: f32,
    pub half_height: f32,
}

impl Lane {
    /// How far a bar of this peak amplitude (0 to 1) reaches from the centre line.
    pub fn amplitude_to_offset(&self, amplitude: f32) -> f32 {
        amplitude.clamp(0.0, 1.0) * self.half_height
    }
}

/// Rough width of a label at the canvas text size.
const LABEL_CHAR_PX: f32 = 6.5;
const LABEL_INSET_PX: f32 = 6.0;
const LABEL_GAP_PX: f32 = 8.0;

/// Whether the trim is wide enough to hold both time labels without them overlapping.
pub fn labels_fit(start_x: f32, end_x: f32, start_chars: usize, end_chars: usize) -> bool {
    let needed =
        (start_chars + end_chars) as f32 * LABEL_CHAR_PX + 2.0 * LABEL_INSET_PX + LABEL_GAP_PX;
    end_x - start_x >= needed
}

/// Estimated width of a label, for keeping it inside the canvas.
pub fn label_width(chars: usize) -> f32 {
    chars as f32 * LABEL_CHAR_PX
}

pub fn min_trim_frames(sample_rate: u32) -> u64 {
    ((f64::from(sample_rate) * MIN_TRIM_SECONDS).round() as u64).max(1)
}

/// The trim `(source_start, source_length)` after `handle` is dragged to `frame`. The other
/// edge stays where it is, the length stays at least `min_length`, and the trim stays inside the
/// file.
pub fn dragged_trim(
    (source_start, source_length): (u64, u64),
    total_frames: u64,
    min_length: u64,
    handle: TrimHandle,
    frame: u64,
) -> (u64, u64) {
    let source_end = source_start + source_length;
    match handle {
        TrimHandle::Start => {
            let new_start = frame.min(source_end.saturating_sub(min_length));
            (new_start, source_end - new_start)
        }
        TrimHandle::End => {
            let earliest_end = (source_start + min_length).min(total_frames);
            let new_end = frame.clamp(earliest_end, total_frames);
            (source_start, new_end - source_start)
        }
    }
}

/// The gap between ruler labels, from 1, 2 and 5 times a power of ten, so labels are at least
/// 100 px apart.
pub fn ruler_step_seconds(px_per_second: f32) -> f64 {
    let px_per_second = f64::from(px_per_second).max(f64::EPSILON);
    for exponent in -3..=4 {
        for mantissa in [1.0, 2.0, 5.0] {
            let step = mantissa * 10.0_f64.powi(exponent);
            if step * px_per_second >= MIN_LABEL_GAP_PX {
                return step;
            }
        }
    }
    LARGEST_RULER_STEP_SECONDS
}

/// "4s" for whole-second steps, "0.5s" or "0.05s" for finer ones.
pub fn ruler_label(seconds: f64, step_seconds: f64) -> String {
    let decimals = (-step_seconds.log10().floor()).max(0.0) as usize;
    format!("{seconds:.decimals$}s")
}

/// A position in the source file, as on the trim handles: "4.12 s".
pub fn time_label(frames: u64, sample_rate: u32) -> String {
    format!("{:.2} s", frames as f64 / f64::from(sample_rate))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOTAL: u64 = 441_000;
    const RATE: u32 = 44_100;

    fn axes() -> EditorAxes {
        EditorAxes::new(1_200.0, 360.0, TOTAL)
    }

    #[test]
    fn a_short_trim_cannot_hold_both_labels() {
        assert!(labels_fit(100.0, 600.0, 6, 6));
        assert!(!labels_fit(100.0, 130.0, 6, 6));
        let needed = 12.0 * 6.5 + 12.0 + 8.0;
        assert!(labels_fit(0.0, needed, 6, 6), "exactly enough fits");
        assert!(!labels_fit(0.0, needed - 0.5, 6, 6));
    }

    #[test]
    fn one_channel_gets_the_whole_area_and_two_share_it() {
        let axes = axes();
        let mono = axes.lane(0, 1);
        assert_eq!(mono.center_y, axes.center_y());
        assert_eq!(mono.half_height, (axes.bottom() - axes.top()) / 2.0);

        let (left, right) = (axes.lane(0, 2), axes.lane(1, 2));
        assert_eq!(left.half_height, right.half_height);
        assert!(left.center_y < right.center_y);
        let left_bottom = left.center_y + left.half_height;
        let right_top = right.center_y - right.half_height;
        assert_eq!(right_top - left_bottom, LANE_GAP);
        assert_eq!(right.center_y + right.half_height, axes.bottom());
    }

    #[test]
    fn the_file_spans_the_waveform_area() {
        let axes = axes();
        assert_eq!(axes.frame_to_x(0), axes.left());
        assert_eq!(axes.frame_to_x(TOTAL), axes.right());
        assert_eq!(axes.x_to_frame(axes.left() - 50.0), 0);
        assert_eq!(axes.x_to_frame(axes.right() + 50.0), TOTAL);
    }

    #[test]
    fn a_frame_survives_the_trip_to_a_column_and_back() {
        let axes = axes();
        for frame in [0, 1, 4_410, 123_456, TOTAL - 1, TOTAL] {
            let back = axes.x_to_frame(axes.frame_to_x(frame));
            assert!(back.abs_diff(frame) <= 1, "{frame} came back as {back}");
        }
    }

    #[test]
    fn an_empty_file_does_not_divide_by_zero() {
        let axes = EditorAxes::new(1_200.0, 360.0, 0);
        assert_eq!(axes.frame_to_x(10), axes.left());
        assert_eq!(axes.x_to_frame(500.0), 0);
    }

    #[test]
    fn zero_db_is_the_middle_and_the_ends_are_the_range() {
        let axes = axes();
        assert_eq!(axes.gain_to_y(0.0), axes.center_y());
        assert_eq!(axes.gain_to_y(24.0), axes.top());
        assert_eq!(axes.gain_to_y(-24.0), axes.bottom());
        assert_eq!(axes.y_to_gain(axes.center_y()), 0.0);
    }

    #[test]
    fn a_gain_beyond_the_range_pins_to_an_end() {
        let axes = axes();
        assert_eq!(axes.gain_to_y(-100.0), axes.bottom());
        assert_eq!(axes.gain_to_y(60.0), axes.top());
        assert_eq!(axes.y_to_gain(-500.0), 24.0);
        assert_eq!(axes.y_to_gain(5_000.0), -24.0);
    }

    #[test]
    fn a_gain_survives_the_trip_to_a_row_and_back_to_a_tenth() {
        let axes = axes();
        for gain_db in [-24.0, -6.5, -0.1, 0.0, 2.0, 12.3, 24.0] {
            let back = axes.y_to_gain(axes.gain_to_y(gain_db));
            assert!(
                (back - gain_db).abs() <= 0.1,
                "{gain_db} came back as {back}"
            );
        }
    }

    #[test]
    fn a_peak_reaches_from_the_centre_by_its_amplitude() {
        let lane = axes().lane(0, 1);
        let half = lane.half_height;
        assert_eq!(lane.amplitude_to_offset(1.0), half);
        assert_eq!(lane.amplitude_to_offset(0.5), half / 2.0);
        assert_eq!(lane.amplitude_to_offset(3.0), half);
        assert_eq!(lane.amplitude_to_offset(0.0), 0.0);
    }

    #[test]
    fn the_start_handle_keeps_the_end_where_it_is() {
        let trim = dragged_trim((1_000, 5_000), TOTAL, 44, TrimHandle::Start, 2_000);
        assert_eq!(trim, (2_000, 4_000));
        let to_the_start = dragged_trim((1_000, 5_000), TOTAL, 44, TrimHandle::Start, 0);
        assert_eq!(to_the_start, (0, 6_000));
    }

    #[test]
    fn the_end_handle_keeps_the_start_where_it_is() {
        let trim = dragged_trim((1_000, 5_000), TOTAL, 44, TrimHandle::End, 3_000);
        assert_eq!(trim, (1_000, 2_000));
        let to_the_end = dragged_trim((1_000, 5_000), TOTAL, 44, TrimHandle::End, u64::MAX);
        assert_eq!(to_the_end, (1_000, TOTAL - 1_000));
    }

    #[test]
    fn a_handle_cannot_cross_the_other_or_make_the_trim_shorter_than_the_minimum() {
        let past_the_end = dragged_trim((1_000, 5_000), TOTAL, 44, TrimHandle::Start, 90_000);
        assert_eq!(past_the_end, (5_956, 44));
        let before_the_start = dragged_trim((1_000, 5_000), TOTAL, 44, TrimHandle::End, 0);
        assert_eq!(before_the_start, (1_000, 44));
    }

    #[test]
    fn a_trim_at_the_very_end_of_a_tiny_file_stays_inside_it() {
        let trim = dragged_trim((90, 10), 100, 44, TrimHandle::End, 100);
        assert_eq!(trim, (90, 10));
        let start = dragged_trim((90, 10), 100, 44, TrimHandle::Start, 100);
        assert_eq!(start, (56, 44));
    }

    #[test]
    fn the_shortest_trim_is_a_millisecond_and_at_least_one_frame() {
        assert_eq!(min_trim_frames(44_100), 44);
        assert_eq!(min_trim_frames(100), 1);
    }

    #[test]
    fn ruler_labels_are_about_a_hundred_pixels_apart_or_more() {
        for px_per_second in [0.5_f32, 7.0, 51.0, 100.0, 480.0, 5_000.0] {
            let step = ruler_step_seconds(px_per_second);
            assert!(step * f64::from(px_per_second) >= 100.0);
            // The next smaller step would crowd, so this is the finest that fits.
            assert!(step * f64::from(px_per_second) < 100.0 * 2.5 + 1e-6);
        }
    }

    #[test]
    fn ruler_labels_show_only_the_decimals_the_step_needs() {
        assert_eq!(ruler_label(4.0, 2.0), "4s");
        assert_eq!(ruler_label(20.0, 20.0), "20s");
        assert_eq!(ruler_label(0.5, 0.5), "0.5s");
        assert_eq!(ruler_label(0.05, 0.05), "0.05s");
    }

    #[test]
    fn a_position_reads_in_seconds_to_two_decimals() {
        assert_eq!(time_label(RATE as u64 * 4 + 5_292, RATE), "4.12 s");
    }
}
