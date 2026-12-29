//! Canonical musical time: ticks at 960 PPQN, tempo and time-signature maps, and the
//! deterministic tick <-> sample conversion.

use std::collections::BTreeMap;
use std::fmt;
use std::num::ParseIntError;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::ModelError;

/// Pulses per quarter note. Divides evenly by 2, 3, 4, 5, 6, 8, 10, 12, 16, 24 and 32.
pub const PPQN: u64 = 960;

/// The slowest and fastest tempo a project may hold.
pub const BPM_RANGE: std::ops::RangeInclusive<f64> = 1.0..=1000.0;

/// The furthest position a project may hold: 100 000 bars of 4/4.
pub const MAX_TICK: u64 = PPQN * 4 * 100_000;

/// A musical position or length in ticks.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct Tick(pub u64);

impl fmt::Display for Tick {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl FromStr for Tick {
    type Err = ParseIntError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        text.parse().map(Self)
    }
}

/// A half-open tick range `[start, end)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TickRange {
    /// The first tick inside the range.
    pub start: Tick,
    /// The first tick after it.
    pub end: Tick,
}

impl TickRange {
    /// The length in ticks.
    #[must_use]
    pub fn length(&self) -> u64 {
        self.end.0.saturating_sub(self.start.0)
    }
}

/// Step tempo changes. Always has a point at tick 0.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "BTreeMap<Tick, f64>")]
pub struct TempoMap(BTreeMap<Tick, f64>);

impl TempoMap {
    /// # Errors
    ///
    /// Returns [`ModelError::InvalidBpm`] unless `bpm` is within [`BPM_RANGE`].
    pub fn constant(bpm: f64) -> Result<Self, ModelError> {
        check_bpm(bpm)?;
        Ok(Self(BTreeMap::from([(Tick(0), bpm)])))
    }

    /// Sets the tempo from `tick` on, replacing any point already at `tick`.
    ///
    /// # Errors
    ///
    /// Returns [`ModelError::InvalidBpm`] unless `bpm` is within [`BPM_RANGE`].
    pub fn set(&mut self, tick: Tick, bpm: f64) -> Result<(), ModelError> {
        check_bpm(bpm)?;
        self.0.insert(tick, bpm);
        Ok(())
    }

    /// The tempo changes in order, as ticks and BPM.
    pub fn points(&self) -> impl Iterator<Item = (Tick, f64)> + '_ {
        self.0.iter().map(|(tick, bpm)| (*tick, *bpm))
    }

    /// The tempo in force at `tick`.
    ///
    /// # Panics
    ///
    /// Never in practice: a tempo map always has a point at tick 0.
    #[must_use]
    pub fn bpm_at(&self, tick: Tick) -> f64 {
        let (_, bpm) = self
            .0
            .range(..=tick)
            .next_back()
            .expect("a tempo map has a point at tick 0");
        *bpm
    }

    fn segments(&self) -> impl Iterator<Item = TempoSegment> + '_ {
        let ends = self
            .0
            .keys()
            .skip(1)
            .map(|tick| Some(*tick))
            .chain(std::iter::once(None));
        self.0
            .iter()
            .zip(ends)
            .map(|((start, bpm), end)| TempoSegment {
                start: *start,
                bpm: *bpm,
                end,
            })
    }
}

impl TryFrom<BTreeMap<Tick, f64>> for TempoMap {
    type Error = ModelError;

    fn try_from(points: BTreeMap<Tick, f64>) -> Result<Self, Self::Error> {
        if !points.contains_key(&Tick(0)) {
            return Err(ModelError::MissingInitialPoint("tempo map"));
        }
        for bpm in points.values() {
            check_bpm(*bpm)?;
        }
        Ok(Self(points))
    }
}

fn check_bpm(bpm: f64) -> Result<(), ModelError> {
    if BPM_RANGE.contains(&bpm) {
        return Ok(());
    }
    Err(ModelError::InvalidBpm(bpm))
}

struct TempoSegment {
    start: Tick,
    bpm: f64,
    /// `None` for the last segment, which runs forever.
    end: Option<Tick>,
}

impl TempoSegment {
    fn samples_per_tick(&self, sample_rate: u32) -> f64 {
        60.0 * f64::from(sample_rate) / (self.bpm * PPQN as f64)
    }
}

/// Converts a tick position to a sample index. Accumulates in `f64` across tempo segments
/// and rounds once at the end. Positions beyond `u64::MAX` samples saturate.
///
/// # Examples
///
/// ```
/// use daw_model::{ProjectState, Tick, tick_to_sample};
///
/// let project = ProjectState::new(48_000, 120.0)?;
/// // A quarter note is 960 ticks, which at 120 BPM lasts half a second.
/// assert_eq!(tick_to_sample(Tick(960), &project.tempo_map, 48_000), 24_000);
/// # Ok::<(), daw_model::ModelError>(())
/// ```
#[must_use]
pub fn tick_to_sample(tick: Tick, tempo: &TempoMap, sample_rate: u32) -> u64 {
    let mut samples = 0.0_f64;
    for segment in tempo.segments() {
        if tick <= segment.start {
            break;
        }
        let end = segment.end.map_or(tick, |end| end.min(tick));
        let ticks = (end.0 - segment.start.0) as f64;
        samples += ticks * segment.samples_per_tick(sample_rate);
    }
    samples.round() as u64
}

/// How many samples at `project_rate` hold `frames` frames of audio recorded at `clip_rate`.
/// Editing, playback and drawing all place audio with this, so they agree where a clip ends.
#[must_use]
pub fn frames_to_project_samples(frames: u64, clip_rate: u32, project_rate: u32) -> u64 {
    (frames as f64 * f64::from(project_rate) / f64::from(clip_rate)).round() as u64
}

/// Converts a sample index to the nearest tick. The inverse of [`tick_to_sample`].
#[must_use]
pub fn sample_to_tick(sample: u64, tempo: &TempoMap, sample_rate: u32) -> Tick {
    let mut remaining = sample as f64;
    for segment in tempo.segments() {
        let samples_per_tick = segment.samples_per_tick(sample_rate);
        if let Some(end) = segment.end {
            let segment_samples = (end.0 - segment.start.0) as f64 * samples_per_tick;
            if remaining >= segment_samples {
                remaining -= segment_samples;
                continue;
            }
        }
        let ticks_into_segment = (remaining / samples_per_tick).round() as u64;
        return Tick(segment.start.0.saturating_add(ticks_into_segment));
    }
    unreachable!("a tempo map always ends with an open segment")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
/// A time signature such as 4/4.
pub struct TimeSignature {
    /// Beats per bar.
    pub numerator: u8,
    /// The note value of one beat.
    pub denominator: u8,
}

impl TimeSignature {
    /// # Errors
    ///
    /// Returns [`ModelError::InvalidTimeSignature`] unless the numerator is above zero
    /// and the denominator is a power of two.
    pub fn new(numerator: u8, denominator: u8) -> Result<Self, ModelError> {
        if numerator == 0 || !denominator.is_power_of_two() {
            return Err(ModelError::InvalidTimeSignature {
                numerator,
                denominator,
            });
        }
        Ok(Self {
            numerator,
            denominator,
        })
    }
}

/// Time-signature changes. Always has a point at tick 0.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "BTreeMap<Tick, TimeSignature>")]
pub struct TimeSignatureMap(BTreeMap<Tick, TimeSignature>);

impl TimeSignatureMap {
    /// A map with `signature` throughout.
    #[must_use]
    pub fn constant(signature: TimeSignature) -> Self {
        Self(BTreeMap::from([(Tick(0), signature)]))
    }

    /// Puts `signature` at `tick`, replacing what was there.
    pub fn set(&mut self, tick: Tick, signature: TimeSignature) {
        self.0.insert(tick, signature);
    }

    /// The changes in order.
    pub fn points(&self) -> impl Iterator<Item = (Tick, TimeSignature)> + '_ {
        self.0.iter().map(|(tick, signature)| (*tick, *signature))
    }

    /// The signature in force at `tick`.
    ///
    /// # Panics
    ///
    /// Never in practice: a time signature map always has a point at tick 0.
    #[must_use]
    pub fn signature_at(&self, tick: Tick) -> TimeSignature {
        let (_, signature) = self
            .0
            .range(..=tick)
            .next_back()
            .expect("a time-signature map has a point at tick 0");
        *signature
    }
}

impl TryFrom<BTreeMap<Tick, TimeSignature>> for TimeSignatureMap {
    type Error = ModelError;

    fn try_from(points: BTreeMap<Tick, TimeSignature>) -> Result<Self, Self::Error> {
        if !points.contains_key(&Tick(0)) {
            return Err(ModelError::MissingInitialPoint("time-signature map"));
        }
        for signature in points.values() {
            TimeSignature::new(signature.numerator, signature.denominator)?;
        }
        Ok(Self(points))
    }
}

/// A position as bar, beat and sixteenth, all counted from 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BarPosition {
    /// The bar number.
    pub bar: u64,
    /// A beat is one note of the signature's denominator, so 480 ticks in 6/8.
    pub beat: u64,
    /// A quarter of a quarter note (240 ticks), counted from the start of the beat.
    pub sixteenth: u64,
}

impl fmt::Display for BarPosition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.bar, self.beat, self.sixteenth)
    }
}

/// The length of one beat (one note of the denominator) in ticks.
#[must_use]
pub fn ticks_per_beat(signature: TimeSignature) -> u64 {
    PPQN * 4 / u64::from(signature.denominator)
}

fn ticks_per_bar(signature: TimeSignature) -> u64 {
    ticks_per_beat(signature) * u64::from(signature.numerator)
}

/// A signature change always starts a new bar at its tick: a part-bar before it counts as one
/// bar. Returns the segment `tick` is in, its signature and the bars before it.
fn signature_segment(signatures: &TimeSignatureMap, tick: Tick) -> (Tick, TimeSignature, u64) {
    let mut bars_before = 0;
    let mut current: Option<(Tick, TimeSignature)> = None;
    for (start, signature) in signatures.points() {
        if start > tick {
            break;
        }
        if let Some((previous_start, previous)) = current {
            bars_before += (start.0 - previous_start.0).div_ceil(ticks_per_bar(previous));
        }
        current = Some((start, signature));
    }
    let (start, signature) = current.expect("a time-signature map has a point at tick 0");
    (start, signature, bars_before)
}

/// The bar, beat and sixteenth `tick` falls in, following every time signature change.
#[must_use]
pub fn bar_beat_sixteenth(signatures: &TimeSignatureMap, tick: Tick) -> BarPosition {
    let (start, signature, bars_before) = signature_segment(signatures, tick);
    let offset = tick.0 - start.0;
    let bar_ticks = ticks_per_bar(signature);
    let beat_ticks = ticks_per_beat(signature);
    let into_bar = offset % bar_ticks;
    BarPosition {
        bar: bars_before + offset / bar_ticks + 1,
        beat: into_bar / beat_ticks + 1,
        sixteenth: (into_bar % beat_ticks) / (PPQN / 4) + 1,
    }
}

/// The tick where `bar` (counted from 1) starts. The inverse of the bar in
/// [`bar_beat_sixteenth`]. Bar 0 is read as bar 1.
#[must_use]
pub fn bar_start(signatures: &TimeSignatureMap, bar: u64) -> Tick {
    let mut bars_left = bar.saturating_sub(1);
    // No collecting: the audio thread calls this for the transport.
    let mut points = signatures.points().peekable();
    while let Some((start, signature)) = points.next() {
        let bar_ticks = ticks_per_bar(signature);
        if let Some((next_start, _)) = points.peek() {
            let bars_in_segment = (next_start.0 - start.0).div_ceil(bar_ticks);
            if bars_left >= bars_in_segment {
                bars_left -= bars_in_segment;
                continue;
            }
        }
        return Tick(start.0.saturating_add(bars_left.saturating_mul(bar_ticks)));
    }
    unreachable!("a time-signature map has a point at tick 0")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tempo(bpm: f64) -> TempoMap {
        TempoMap::constant(bpm).unwrap()
    }

    #[test]
    fn ticks_map_to_samples_from_zero_at_the_tempo() {
        assert_eq!(tick_to_sample(Tick(0), &tempo(97.0), 44_100), 0);
        // One quarter note at 120 bpm is half a second.
        assert_eq!(tick_to_sample(Tick(PPQN), &tempo(120.0), 48_000), 24_000);
    }

    #[test]
    fn file_frames_scale_to_the_project_rate_and_round_to_the_nearest_sample() {
        assert_eq!(frames_to_project_samples(100, 48_000, 48_000), 100);
        assert_eq!(frames_to_project_samples(44_100, 44_100, 48_000), 48_000);
        // 80 frames are 73.5 samples, which rounds up.
        assert_eq!(frames_to_project_samples(80, 48_000, 44_100), 74);
    }

    #[test]
    fn tempo_step_changes_the_rate_from_its_tick_on() {
        let mut map = tempo(120.0);
        map.set(Tick(PPQN * 4), 60.0).unwrap();

        // One bar at 120 bpm is 2 s, then one quarter at 60 bpm is 1 s.
        assert_eq!(tick_to_sample(Tick(PPQN * 4), &map, 48_000), 96_000);
        assert_eq!(tick_to_sample(Tick(PPQN * 5), &map, 48_000), 144_000);
    }

    #[test]
    fn sample_to_tick_inverts_tick_to_sample_across_a_tempo_step() {
        let mut map = tempo(120.0);
        map.set(Tick(PPQN * 4), 90.0).unwrap();

        for tick in [0, 1, 959, 960, 3_839, 3_840, 3_841, 10_000, 123_456] {
            let sample = tick_to_sample(Tick(tick), &map, 48_000);
            let back = sample_to_tick(sample, &map, 48_000);
            assert!(back.0.abs_diff(tick) <= 1, "{tick} -> {sample} -> {back}");
        }
    }

    #[test]
    fn tempo_map_without_tick_zero_is_rejected() {
        let result = TempoMap::try_from(BTreeMap::from([(Tick(10), 120.0)]));

        assert!(matches!(result, Err(ModelError::MissingInitialPoint(_))));
    }

    #[test]
    fn non_positive_or_non_finite_bpm_is_rejected() {
        for bpm in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert!(TempoMap::constant(bpm).is_err(), "{bpm}");
        }
    }

    #[test]
    fn time_signature_denominator_must_be_a_power_of_two() {
        assert!(TimeSignature::new(4, 4).is_ok());
        assert!(TimeSignature::new(7, 8).is_ok());
        assert!(TimeSignature::new(4, 6).is_err());
        assert!(TimeSignature::new(0, 4).is_err());
    }

    fn signatures(changes: &[(u64, u8, u8)]) -> TimeSignatureMap {
        let mut map = TimeSignatureMap::constant(TimeSignature::new(4, 4).unwrap());
        for (tick, numerator, denominator) in changes {
            map.set(
                Tick(*tick),
                TimeSignature::new(*numerator, *denominator).unwrap(),
            );
        }
        map
    }

    fn position(map: &TimeSignatureMap, tick: u64) -> String {
        bar_beat_sixteenth(map, Tick(tick)).to_string()
    }

    #[test]
    fn bars_follow_every_time_signature_change() {
        // Two 4/4 bars, then 3/4.
        let map = signatures(&[(8 * PPQN, 3, 4)]);

        assert_eq!(position(&map, 0), "1.1.1");
        assert_eq!(position(&map, 5 * PPQN + 2 * 240), "2.2.3");
        assert_eq!(position(&map, 8 * PPQN), "3.1.1");
        assert_eq!(position(&map, 11 * PPQN), "4.1.1");
    }

    #[test]
    fn a_beat_is_one_note_of_the_denominator() {
        let map = signatures(&[(0, 6, 8)]);

        assert_eq!(position(&map, 480), "1.2.1");
        assert_eq!(position(&map, 720), "1.2.2");
        assert_eq!(position(&map, 2_880), "2.1.1");
        assert_eq!(position(&map, 2_880 + 1_440), "2.4.1");
    }

    #[test]
    fn a_change_in_the_middle_of_a_bar_starts_a_new_bar() {
        let map = signatures(&[(2 * PPQN, 3, 4)]);

        assert_eq!(position(&map, 2 * PPQN - 1), "1.2.4");
        assert_eq!(position(&map, 2 * PPQN), "2.1.1");
        assert_eq!(bar_start(&map, 2), Tick(2 * PPQN));
        assert_eq!(bar_start(&map, 3), Tick(2 * PPQN + 3 * PPQN));
    }

    #[test]
    fn bar_start_finds_where_each_bar_begins() {
        let map = signatures(&[(8 * PPQN, 3, 4)]);

        assert_eq!(bar_start(&map, 1), Tick(0));
        assert_eq!(bar_start(&map, 2), Tick(4 * PPQN));
        assert_eq!(bar_start(&map, 3), Tick(8 * PPQN));
        assert_eq!(bar_start(&map, 4), Tick(11 * PPQN));
        assert_eq!(bar_start(&map, 0), Tick(0));
    }

    #[test]
    fn every_tick_lies_inside_the_bar_it_reports() {
        let map = signatures(&[(2 * PPQN, 3, 4), (20 * PPQN, 6, 8)]);

        for tick in (0..40 * PPQN).step_by(97) {
            let bar = bar_beat_sixteenth(&map, Tick(tick)).bar;
            assert!(bar_start(&map, bar).0 <= tick, "tick {tick} bar {bar}");
            assert!(tick < bar_start(&map, bar + 1).0, "tick {tick} bar {bar}");
        }
    }

    #[test]
    fn the_tempo_and_signature_in_force_follow_the_last_point() {
        let mut tempo = TempoMap::constant(120.0).unwrap();
        tempo.set(Tick(PPQN), 90.0).unwrap();
        assert_eq!(tempo.bpm_at(Tick(0)), 120.0);
        assert_eq!(tempo.bpm_at(Tick(PPQN - 1)), 120.0);
        assert_eq!(tempo.bpm_at(Tick(PPQN)), 90.0);

        let map = signatures(&[(8 * PPQN, 6, 8)]);
        assert_eq!(map.signature_at(Tick(0)).numerator, 4);
        assert_eq!(map.signature_at(Tick(8 * PPQN)).denominator, 8);
    }

    #[test]
    fn tempo_map_deserializes_through_validation() {
        let result: Result<TempoMap, _> = serde_json::from_str(r#"{"960": 120.0}"#);

        assert!(result.is_err());
    }
}
