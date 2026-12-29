//! A sound's shape in a small well: one bar for each stretch of it.

use std::borrow::Cow;

use daw_core::{PeakBucket, Peaks};
use iced::widget::canvas::{self, Geometry, Path as Shape};
use iced::{Point, Rectangle, Renderer, Size, Theme, mouse};

use crate::theme;

/// The room left and right of the bars.
const INSET: f32 = 8.0;
/// How many bars a waveform folded from [`Peaks`] has.
const BARS: usize = 54;

pub struct Waveform<'a> {
    pub peaks: Cow<'a, [PeakBucket]>,
    /// The part that is played, from 0 to 1. The rest is drawn dim.
    pub played: (f32, f32),
}

/// The finest level of `peaks` as at most [`BARS`] bars over all channels.
pub fn bars(peaks: &Peaks) -> Vec<PeakBucket> {
    let Some(finest) = peaks.levels.first() else {
        return Vec::new();
    };
    let channels = peaks.channels.max(1);
    let buckets_per_bar = (finest.buckets.len() / channels).div_ceil(BARS).max(1);
    finest
        .buckets
        .chunks(buckets_per_bar * channels)
        .map(|chunk| PeakBucket {
            min: chunk.iter().map(|bucket| bucket.min).fold(0.0, f32::min),
            max: chunk.iter().map(|bucket| bucket.max).fold(0.0, f32::max),
        })
        .collect()
}

impl<Message> canvas::Program<Message> for Waveform<'_> {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let well = Shape::rounded_rectangle(Point::ORIGIN, bounds.size(), 6.0.into());
        frame.fill(&well, theme::CANVAS);

        let middle = bounds.height / 2.0;
        let half = middle - 4.0;
        let step = (bounds.width - INSET) / self.peaks.len().max(1) as f32;
        for (index, peak) in self.peaks.iter().enumerate() {
            let top = middle - peak.max.min(1.0) * half;
            let height = ((peak.max - peak.min).min(2.0) * half).max(1.0);
            let left = INSET / 2.0 + index as f32 * step;
            let middle_of_bar = (index as f32 + 0.5) / self.peaks.len() as f32;
            let ink = if (self.played.0..=self.played.1).contains(&middle_of_bar) {
                theme::TEXT
            } else {
                theme::LINE
            };
            frame.fill_rectangle(
                Point::new(left, top),
                Size::new((step - 1.0).max(1.0), height),
                ink,
            );
        }
        vec![frame.into_geometry()]
    }
}

#[cfg(test)]
mod tests {
    use daw_core::PeakLevel;

    use super::*;

    #[test]
    fn peaks_fold_into_bars_over_all_channels() {
        let bucket = |max: f32| PeakBucket { min: -max, max };
        let mut buckets = vec![bucket(0.1); 108 * 2];
        buckets[1] = bucket(0.9);
        let peaks = Peaks {
            channels: 2,
            levels: vec![PeakLevel {
                frames_per_bucket: 64,
                buckets,
            }],
        };

        let bars = bars(&peaks);

        assert_eq!(bars.len(), BARS);
        assert_eq!(bars[0], bucket(0.9));
        assert_eq!(bars[1], bucket(0.1));
    }
}
