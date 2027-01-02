//! Stereo level meters. A mixer strip has two bars on one dark well that rise from the bottom;
//! the control bar has two wells, one above the other, that fill from the left. Each bar has a
//! thin hold line.

use iced::widget::canvas::{self, Canvas, Geometry, Path};
use iced::{Color, Element, Length, Point, Rectangle, Renderer, Size, Theme, mouse};

use crate::meter_ballistics::{ChannelMeter, StereoMeter, meter_fraction};
use crate::theme;

pub const METER_WIDTH: f32 = 16.0;
const WELL_RADIUS: f32 = 3.0;
const WELL_PADDING: f32 = 2.0;
const BAR_WIDTH: f32 = 5.0;
const BAR_GAP: f32 = 2.0;
const BAR_RADIUS: f32 = 1.0;
const HOLD_LINE_HEIGHT: f32 = 1.0;
const HOLD_LINE_ALPHA: f32 = 0.7;

pub struct Meter {
    levels: StereoMeter,
}

pub fn meter<'a, Message: 'a>(levels: StereoMeter) -> Element<'a, Message> {
    Canvas::new(Meter { levels })
        .width(METER_WIDTH)
        .height(Length::Fill)
        .into()
}

/// The length of the bar for `db` in a well `inner_length` long.
fn bar_length(db: f32, inner_length: f32) -> f32 {
    meter_fraction(db) * inner_length
}

fn hold_color() -> Color {
    Color {
        a: HOLD_LINE_ALPHA,
        ..theme::TEXT
    }
}

impl Meter {
    fn draw_channel(
        frame: &mut canvas::Frame,
        channel: &ChannelMeter,
        left: f32,
        bottom: f32,
        inner_height: f32,
    ) {
        let height = bar_length(channel.level_db, inner_height);
        if height > 0.0 {
            let bar = Path::rounded_rectangle(
                Point::new(left, bottom - height),
                Size::new(BAR_WIDTH, height),
                BAR_RADIUS.into(),
            );
            frame.fill(&bar, theme::PLAY);
        }
        let hold = bar_length(channel.hold_db, inner_height);
        if hold > 0.0 {
            let line = Path::rectangle(
                Point::new(left, bottom - hold),
                Size::new(BAR_WIDTH, HOLD_LINE_HEIGHT),
            );
            frame.fill(&line, hold_color());
        }
    }
}

impl<Message> canvas::Program<Message> for Meter {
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
        let well = Path::rounded_rectangle(Point::ORIGIN, bounds.size(), WELL_RADIUS.into());
        frame.fill(&well, theme::CANVAS);

        let inner_height = bounds.height - 2.0 * WELL_PADDING;
        let bottom = bounds.height - WELL_PADDING;
        let left_x = WELL_PADDING;
        let right_x = WELL_PADDING + BAR_WIDTH + BAR_GAP;
        Self::draw_channel(&mut frame, &self.levels.left, left_x, bottom, inner_height);
        Self::draw_channel(
            &mut frame,
            &self.levels.right,
            right_x,
            bottom,
            inner_height,
        );
        vec![frame.into_geometry()]
    }
}

pub const MASTER_METER_WIDTH: f32 = 120.0;
const BAR_METER_BAR_HEIGHT: f32 = 5.0;
const PEAK_BAR_ALPHA: f32 = 0.4;
const RAIL_BAR_HEIGHT: f32 = 2.0;
const BAR_METER_BAR_GAP: f32 = 2.0;

pub struct StereoBarMeter {
    levels: StereoMeter,
    /// Whether the dark track behind the bars is drawn.
    well: Option<Color>,
    bar_height: f32,
    bar_gap: f32,
}

/// Two thin bars, one for each channel: the master readout in the control bar and the level
/// of a track in the inspector.
pub fn stereo_bar_meter<'a, Message: 'a>(
    levels: StereoMeter,
    width: impl Into<Length>,
) -> Element<'a, Message> {
    let meter = StereoBarMeter {
        levels,
        well: Some(theme::CANVAS),
        bar_height: BAR_METER_BAR_HEIGHT,
        bar_gap: BAR_METER_BAR_GAP,
    };
    bar_meter(meter, width)
}

/// [`stereo_bar_meter`] thin enough to sit under a slider.
pub fn small_bar_meter<'a, Message: 'a>(
    levels: StereoMeter,
    width: impl Into<Length>,
) -> Element<'a, Message> {
    let meter = StereoBarMeter {
        levels,
        well: Some(theme::RAISED),
        bar_height: 3.0,
        bar_gap: 2.0,
    };
    bar_meter(meter, width)
}

/// The same bars with nothing behind them, for a device card: silent, it draws nothing and
/// still keeps its room.
pub fn level_meter<'a, Message: 'a>(
    levels: StereoMeter,
    width: impl Into<Length>,
) -> Element<'a, Message> {
    let meter = StereoBarMeter {
        levels,
        well: None,
        bar_height: BAR_METER_BAR_HEIGHT,
        bar_gap: BAR_METER_BAR_GAP,
    };
    bar_meter(meter, width)
}

/// A [`level_meter`] as thin as a slider's rail, to draw inside one.
pub fn rail_meter<'a, Message: 'a>(
    levels: StereoMeter,
    width: impl Into<Length>,
) -> Element<'a, Message> {
    let meter = StereoBarMeter {
        levels,
        well: None,
        bar_height: RAIL_BAR_HEIGHT,
        bar_gap: 0.0,
    };
    Canvas::new(meter)
        .width(width)
        .height(2.0 * RAIL_BAR_HEIGHT)
        .into()
}

fn bar_meter<'a, Message: 'a>(
    meter: StereoBarMeter,
    width: impl Into<Length>,
) -> Element<'a, Message> {
    let height = 2.0 * meter.bar_height + meter.bar_gap;
    Canvas::new(meter).width(width).height(height).into()
}

impl<Message> canvas::Program<Message> for StereoBarMeter {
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
        let rows = [
            (&self.levels.left, 0.0),
            (&self.levels.right, self.bar_height + self.bar_gap),
        ];
        for (channel, top) in rows {
            let well = Path::rounded_rectangle(
                Point::new(0.0, top),
                Size::new(bounds.width, self.bar_height),
                BAR_RADIUS.into(),
            );
            if let Some(color) = self.well {
                frame.fill(&well, color);
            }
            // The peak is the pale bar behind; the solid bar in front is the RMS level.
            let peak_length = bar_length(channel.level_db, bounds.width);
            if peak_length > 0.0 {
                let bar = Path::rounded_rectangle(
                    Point::new(0.0, top),
                    Size::new(peak_length, self.bar_height),
                    BAR_RADIUS.into(),
                );
                frame.fill(
                    &bar,
                    Color {
                        a: PEAK_BAR_ALPHA,
                        ..theme::PLAY
                    },
                );
            }
            let rms_length = bar_length(self.levels.rms_db, bounds.width);
            if rms_length > 0.0 {
                let bar = Path::rounded_rectangle(
                    Point::new(0.0, top),
                    Size::new(rms_length, self.bar_height),
                    BAR_RADIUS.into(),
                );
                frame.fill(&bar, theme::PLAY);
            }
            let hold = bar_length(channel.hold_db, bounds.width);
            if hold > 0.0 {
                let line = Path::rectangle(
                    Point::new((hold - HOLD_LINE_HEIGHT).max(0.0), top),
                    Size::new(HOLD_LINE_HEIGHT, self.bar_height),
                );
                frame.fill(&line, hold_color());
            }
        }
        vec![frame.into_geometry()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meter_ballistics::METER_FLOOR_DB;

    #[test]
    fn a_bar_rises_from_nothing_at_the_floor_to_the_whole_well_at_full_scale() {
        assert_eq!(bar_length(METER_FLOOR_DB, 100.0), 0.0);
        assert_eq!(bar_length(0.0, 100.0), 100.0);
        assert!((bar_length(-30.0, 100.0) - 50.0).abs() < 1e-4);
    }
}
