//! The EQ's response curve over the live spectrum, with a numbered node for each enabled band.
//! Dragging a node sets its frequency and gain; the wheel sets the selected band's Q.

use daw_model::{DeviceId, EQ_BAND_COUNT, EditCommand, EqBand, EqParam, ParamId, Spectrum};
use iced::alignment::{Horizontal, Vertical};
use iced::widget::canvas::{self, Action, Canvas, Geometry, LineJoin, Path, Stroke, Text};
use iced::{Color, Element, Length, Point, Rectangle, Renderer, Size, Theme, mouse};

use crate::app::Message;
use crate::eq_math::{
    EqAxes, GRID_FREQS_HZ, bar_height, grid_label, has_gain, response_curve, spectrum_columns,
};
use crate::theme;

use super::DockMessage;

const CORNER_RADIUS: f32 = 6.0;
const NODE_RADIUS: f32 = 6.5;
/// A press this close to a node's centre grabs it.
const NODE_HIT_RADIUS: f32 = 12.0;
const BAR_PITCH: f32 = 4.0;
const BAR_WIDTH: f32 = 3.0;
const CURVE_STEP: f32 = 2.0;
const CURVE_WIDTH: f32 = 2.0;
/// A grid label sits this far right of its line and above the canvas bottom.
const LABEL_INSET_X: f32 = 5.0;
const LABEL_INSET_BOTTOM: f32 = 6.0;
const WHEEL_PIXELS_PER_STEP: f32 = 40.0;
/// One wheel step multiplies Q by this.
const Q_PER_STEP: f32 = 1.1;

pub struct EqCanvas<'a> {
    pub device: DeviceId,
    pub bands: &'a [EqBand; EQ_BAND_COUNT],
    pub selected_band: u8,
    pub spectrum: Option<&'a Spectrum>,
    pub accent: Color,
    pub sample_rate: u32,
}

pub fn view(canvas: EqCanvas<'_>) -> Element<'_, Message> {
    Canvas::new(canvas)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

#[derive(Default)]
pub struct EqState {
    /// The band whose node is being dragged.
    drag: Option<u8>,
}

fn node_position(band: &EqBand, axes: &EqAxes) -> Point {
    let gain_db = if has_gain(band.kind) {
        band.gain_db
    } else {
        0.0
    };
    Point::new(axes.freq_to_x(band.freq_hz), axes.db_to_y(gain_db))
}

/// The enabled band whose node is nearest `position`, if one is within reach.
fn nearest_node(bands: &[EqBand; EQ_BAND_COUNT], axes: &EqAxes, position: Point) -> Option<u8> {
    bands
        .iter()
        .enumerate()
        .filter(|(_, band)| band.enabled)
        .map(|(index, band)| (index, position.distance(node_position(band, axes))))
        .filter(|(_, distance)| *distance <= NODE_HIT_RADIUS)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(index, _)| index as u8)
}

impl EqCanvas<'_> {
    fn axes(bounds: Rectangle) -> EqAxes {
        EqAxes::new(bounds.width, bounds.height)
    }

    fn draw_grid(&self, frame: &mut canvas::Frame, axes: &EqAxes) {
        for freq_hz in GRID_FREQS_HZ {
            let x = axes.freq_to_x(freq_hz).round() + 0.5;
            frame.stroke(
                &Path::line(Point::new(x, 0.0), Point::new(x, axes.height)),
                Stroke::default()
                    .with_width(1.0)
                    .with_color(theme::SUBTLE_LINE),
            );
            let Some(label) = grid_label(freq_hz) else {
                continue;
            };
            frame.fill_text(Text {
                content: label.to_owned(),
                position: Point::new(x + LABEL_INSET_X, axes.height - LABEL_INSET_BOTTOM),
                color: theme::TEXT_MUTED,
                size: theme::SMALL_SIZE.into(),
                font: theme::BODY_FONT,
                align_y: Vertical::Bottom,
                ..Text::default()
            });
        }
        let zero_db = axes.db_to_y(0.0).round() + 0.5;
        frame.stroke(
            &Path::line(Point::new(0.0, zero_db), Point::new(axes.width, zero_db)),
            Stroke::default().with_width(1.0).with_color(theme::LINE),
        );
    }

    fn draw_spectrum(&self, frame: &mut canvas::Frame, axes: &EqAxes) {
        let Some(spectrum) = self.spectrum else {
            return;
        };
        let color = Color {
            a: 0.6,
            ..theme::RAISED
        };
        for (column, level_db) in spectrum_columns(spectrum, axes, BAR_PITCH)
            .into_iter()
            .enumerate()
        {
            let height = bar_height(level_db, axes.height);
            if height < 1.0 {
                continue;
            }
            frame.fill_rectangle(
                Point::new(column as f32 * BAR_PITCH, axes.height - height),
                Size::new(BAR_WIDTH, height),
                color,
            );
        }
    }

    fn draw_curve(&self, frame: &mut canvas::Frame, axes: &EqAxes) {
        let points = response_curve(self.bands, axes, self.sample_rate, CURVE_STEP);
        let path = Path::new(|builder| {
            for (index, (x, y)) in points.iter().enumerate() {
                let point = Point::new(*x, *y);
                if index == 0 {
                    builder.move_to(point);
                } else {
                    builder.line_to(point);
                }
            }
        });
        frame.stroke(
            &path,
            Stroke::default()
                .with_width(CURVE_WIDTH)
                .with_color(self.accent)
                .with_line_join(LineJoin::Round),
        );
    }

    fn draw_nodes(&self, frame: &mut canvas::Frame, axes: &EqAxes) {
        for (index, band) in self.bands.iter().enumerate() {
            if !band.enabled {
                continue;
            }
            let center = node_position(band, axes);
            let fill = if index == usize::from(self.selected_band) {
                theme::TEXT
            } else {
                self.accent
            };
            frame.fill(&Path::circle(center, NODE_RADIUS), fill);
            frame.fill_text(Text {
                content: (index + 1).to_string(),
                position: center,
                color: theme::TEXT_ON_COLOR,
                size: 10.0.into(),
                font: theme::SEMIBOLD_FONT,
                align_x: Horizontal::Center.into(),
                align_y: Vertical::Center,
                ..Text::default()
            });
        }
    }
}

impl canvas::Program<Message> for EqCanvas<'_> {
    type State = EqState;

    fn update(
        &self,
        state: &mut Self::State,
        event: &canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<Action<Message>> {
        let axes = Self::axes(bounds);
        match event {
            canvas::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let position = cursor.position_in(bounds)?;
                let band = nearest_node(self.bands, &axes, position)?;
                state.drag = Some(band);
                let select = DockMessage::SelectBand {
                    device: self.device,
                    band,
                };
                Some(Action::publish(Message::Dock(select)).and_capture())
            }
            canvas::Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let band = state.drag?;
                let pointer = cursor.position()?;
                let (x, y) = (pointer.x - bounds.x, pointer.y - bounds.y);
                let kind = self.bands[usize::from(band)].kind;
                let step = DockMessage::MoveBand {
                    device: self.device,
                    band,
                    freq_hz: axes.x_to_freq(x),
                    gain_db: has_gain(kind).then(|| axes.y_to_db(y)),
                };
                Some(Action::publish(Message::Dock(step)).and_capture())
            }
            canvas::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                state.drag.take()?;
                Some(Action::publish(Message::EndGesture).and_capture())
            }
            canvas::Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                cursor.position_in(bounds)?;
                let band = &self.bands[usize::from(self.selected_band)];
                if !band.enabled {
                    return None;
                }
                let steps = match delta {
                    mouse::ScrollDelta::Lines { y, .. } => *y,
                    mouse::ScrollDelta::Pixels { y, .. } => *y / WHEEL_PIXELS_PER_STEP,
                };
                let q = band.q * Q_PER_STEP.powf(steps);
                let set_q = EditCommand::SetDeviceParam {
                    device: self.device,
                    param: ParamId::Eq {
                        band: self.selected_band,
                        param: EqParam::Q,
                    },
                    value: f64::from(q),
                };
                Some(Action::publish(Message::WheelEdit("EQ Q".to_owned(), set_q)).and_capture())
            }
            _ => None,
        }
    }

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let axes = Self::axes(bounds);
        frame.fill(
            &Path::rounded_rectangle(Point::ORIGIN, bounds.size(), CORNER_RADIUS.into()),
            theme::CANVAS,
        );
        self.draw_spectrum(&mut frame, &axes);
        self.draw_grid(&mut frame, &axes);
        self.draw_curve(&mut frame, &axes);
        self.draw_nodes(&mut frame, &axes);
        vec![frame.into_geometry()]
    }

    fn mouse_interaction(
        &self,
        state: &Self::State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if state.drag.is_some() {
            return mouse::Interaction::Grabbing;
        }
        let Some(position) = cursor.position_in(bounds) else {
            return mouse::Interaction::default();
        };
        match nearest_node(self.bands, &Self::axes(bounds), position) {
            Some(_) => mouse::Interaction::Grab,
            None => mouse::Interaction::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    /// The graph's height at the default dock height.
    const CANVAS_HEIGHT: f32 = 156.0;

    use super::*;
    use daw_model::{EqBandKind, ParametricEqParams};

    fn axes() -> EqAxes {
        EqAxes::new(596.0, CANVAS_HEIGHT)
    }

    fn bands() -> [EqBand; EQ_BAND_COUNT] {
        let mut bands = ParametricEqParams::default().bands;
        bands[2].enabled = true;
        bands[2].freq_hz = 1_000.0;
        bands[2].gain_db = 6.0;
        bands[5].enabled = true;
        bands[5].freq_hz = 1_100.0;
        bands[5].gain_db = 6.0;
        bands
    }

    #[test]
    fn a_node_sits_at_its_frequency_and_gain() {
        let axes = axes();
        let node = node_position(&bands()[2], &axes);
        assert_eq!(node.x, axes.freq_to_x(1_000.0));
        assert_eq!(node.y, axes.db_to_y(6.0));
    }

    #[test]
    fn a_pass_filters_node_stays_on_the_zero_line() {
        let axes = axes();
        let mut band = bands()[2].clone();
        band.kind = EqBandKind::LowPass;
        assert_eq!(node_position(&band, &axes).y, axes.db_to_y(0.0));
    }

    #[test]
    fn a_press_grabs_the_nearest_enabled_node_within_reach() {
        let axes = axes();
        let bands = bands();
        let on_third = node_position(&bands[2], &axes);
        assert_eq!(nearest_node(&bands, &axes, on_third), Some(2));
        let near_sixth = Point::new(node_position(&bands[5], &axes).x + 1.0, on_third.y);
        assert_eq!(nearest_node(&bands, &axes, near_sixth), Some(5));
    }

    #[test]
    fn a_press_away_from_every_node_grabs_nothing() {
        let axes = axes();
        let far = Point::new(10.0, 10.0);
        assert_eq!(nearest_node(&bands(), &axes, far), None);
    }

    #[test]
    fn a_disabled_band_has_no_node_to_grab() {
        let axes = axes();
        let mut bands = bands();
        let on_third = node_position(&bands[2], &axes);
        bands[2].enabled = false;
        assert_ne!(nearest_node(&bands, &axes, on_third), Some(2));
    }
}
