//! The Editor tab's canvas: the whole source file as a waveform, the trimmed range lit between
//! two handles, and the clip-gain line across it. Dragging a handle sets the trim, dragging the
//! line sets the gain, and a double-click on the line resets the gain to 0 dB.

use daw_core::Peaks;
use daw_model::{ClipId, EditCommand};
use iced::advanced::mouse::{Click, click::Kind};
use iced::alignment::{Horizontal, Vertical};
use iced::widget::canvas::{self, Action, Canvas, Geometry, Path, Stroke, Text};
use iced::{Color, Element, Length, Point, Rectangle, Renderer, Size, Theme, mouse};

use crate::app::Message;
use crate::inspector::gain_text;
use crate::theme;
use crate::timeline_math::{channel_extent, peak_level_for};

use super::editor_math::{
    EditorAxes, RULER_HEIGHT, TrimHandle, dragged_trim, label_width, labels_fit, min_trim_frames,
    ruler_label, ruler_step_seconds, time_label,
};

const BAR_PITCH: f32 = 4.0;
const BAR_WIDTH: f32 = 3.0;
/// Bars outside the trim, and the tint behind the trimmed range.
const OUTSIDE_ALPHA: f32 = 0.35;
const TINT_ALPHA: f32 = 0.15;
const HANDLE_WIDTH: f32 = 4.0;
/// A press this close to a handle's column grabs it.
const HANDLE_HIT_PX: f32 = 6.0;
/// A press this close to the gain line grabs it.
const LINE_HIT_PX: f32 = 5.0;
const LINE_WIDTH: f32 = 2.0;
const TAG_SIZE: Size = Size::new(60.0, 20.0);
const LABEL_SIZE: f32 = theme::SMALL_SIZE;
/// The dB scale's labels, as a fraction of the waveform's half height, with the text beside it.
const SCALE: [(f32, &str); 5] = [
    (1.0, "0 dB"),
    (0.5, "-6"),
    (0.0, "-∞"),
    (-0.5, "-6"),
    (-1.0, "0 dB"),
];

pub struct EditorCanvas<'a> {
    pub clip: ClipId,
    pub source_start: u64,
    pub source_length: u64,
    pub gain_db: f32,
    pub asset_frames: u64,
    pub sample_rate: u32,
    /// `None` while the peaks are still being built.
    pub peaks: Option<&'a Peaks>,
    pub accent: Color,
}

pub fn view(canvas: EditorCanvas<'_>) -> Element<'_, Message> {
    Canvas::new(canvas)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    Handle(TrimHandle),
    GainLine,
}

#[derive(Default)]
pub struct EditorState {
    drag: Option<Target>,
    last_click: Option<Click>,
}

impl EditorCanvas<'_> {
    fn axes(&self, bounds: Rectangle) -> EditorAxes {
        EditorAxes::new(bounds.width, bounds.height, self.asset_frames)
    }

    fn trim_end(&self) -> u64 {
        self.source_start + self.source_length
    }

    /// What a press at `position` grabs. A handle wins where it crosses the gain line.
    fn target_at(&self, axes: &EditorAxes, position: Point) -> Option<Target> {
        let (start_x, end_x) = (
            axes.frame_to_x(self.source_start),
            axes.frame_to_x(self.trim_end()),
        );
        let in_waveform_rows = position.y >= axes.top() && position.y <= axes.bottom();
        let start_distance = (position.x - start_x).abs();
        let end_distance = (position.x - end_x).abs();
        if in_waveform_rows && start_distance.min(end_distance) <= HANDLE_HIT_PX {
            let handle = if start_distance <= end_distance {
                TrimHandle::Start
            } else {
                TrimHandle::End
            };
            return Some(Target::Handle(handle));
        }
        let on_line = (position.y - axes.gain_to_y(self.gain_db)).abs() <= LINE_HIT_PX;
        if on_line && position.x >= start_x && position.x <= end_x {
            return Some(Target::GainLine);
        }
        None
    }

    fn trim_step(&self, axes: &EditorAxes, handle: TrimHandle, x: f32) -> Option<Message> {
        let current = (self.source_start, self.source_length);
        let (source_start, source_length) = dragged_trim(
            current,
            self.asset_frames,
            min_trim_frames(self.sample_rate),
            handle,
            axes.x_to_frame(x),
        );
        if (source_start, source_length) == current {
            return None;
        }
        let trim = EditCommand::ClipSetTrim {
            clip: self.clip,
            source_start,
            source_length,
        };
        Some(Message::DragEdit("Trim clip".to_owned(), trim))
    }

    fn gain_step(&self, axes: &EditorAxes, y: f32) -> Option<Message> {
        let gain_db = axes.y_to_gain(y);
        if gain_db.to_bits() == self.gain_db.to_bits() {
            return None;
        }
        let set_gain = EditCommand::ClipSetGain {
            clip: self.clip,
            gain_db,
        };
        Some(Message::DragEdit("Clip gain".to_owned(), set_gain))
    }

    fn with_alpha(&self, alpha: f32) -> Color {
        Color {
            a: alpha,
            ..self.accent
        }
    }

    fn draw_ruler(&self, frame: &mut canvas::Frame, axes: &EditorAxes) {
        frame.fill_rectangle(
            Point::ORIGIN,
            Size::new(axes.width, RULER_HEIGHT),
            theme::WINDOW,
        );
        let seconds_total = self.asset_frames as f64 / f64::from(self.sample_rate);
        if seconds_total <= 0.0 {
            return;
        }
        let step = ruler_step_seconds(axes.wave_width() / seconds_total as f32);
        let mut seconds = 0.0;
        while seconds <= seconds_total {
            let x = axes.frame_to_x((seconds * f64::from(self.sample_rate)).round() as u64);
            frame.fill_text(Text {
                content: ruler_label(seconds, step),
                position: Point::new(x, RULER_HEIGHT / 2.0),
                color: theme::TEXT_MUTED,
                size: LABEL_SIZE.into(),
                font: theme::BODY_FONT,
                align_x: Horizontal::Center.into(),
                align_y: Vertical::Center,
                ..Text::default()
            });
            seconds += step;
        }
    }

    fn draw_scale(&self, frame: &mut canvas::Frame, axes: &EditorAxes) {
        let half = (axes.bottom() - axes.top()) / 2.0;
        for (fraction, label) in SCALE {
            let y = axes.center_y() - fraction * half;
            let line_y = y.round() + 0.5;
            frame.stroke(
                &Path::line(
                    Point::new(axes.left(), line_y),
                    Point::new(axes.right(), line_y),
                ),
                Stroke::default()
                    .with_width(1.0)
                    .with_color(theme::SUBTLE_LINE),
            );
            // The labels at the top and bottom sit inside the area, not on its edge.
            let label_y = y.clamp(axes.top() + 8.0, axes.bottom() - 8.0);
            frame.fill_text(Text {
                content: label.to_owned(),
                position: Point::new(12.0, label_y),
                color: theme::TEXT_MUTED,
                size: LABEL_SIZE.into(),
                font: theme::BODY_FONT,
                align_y: Vertical::Center,
                ..Text::default()
            });
        }
    }

    fn draw_waveform(&self, frame: &mut canvas::Frame, axes: &EditorAxes, peaks: &Peaks) {
        if peaks.levels.is_empty() {
            return;
        }
        let sizes: Vec<u32> = peaks
            .levels
            .iter()
            .map(|level| level.frames_per_bucket)
            .collect();
        let frames_per_pixel = self.asset_frames as f64 / f64::from(axes.wave_width());
        let level = &peaks.levels[peak_level_for(frames_per_pixel, &sizes)];
        let inside = self.with_alpha(1.0);
        let outside = self.with_alpha(OUTSIDE_ALPHA);
        let columns = (axes.wave_width() / BAR_PITCH).floor() as usize;
        for column in 0..columns {
            let bar_x = axes.left() + column as f32 * BAR_PITCH;
            let start_frame = axes.x_to_frame(bar_x);
            let end_frame = axes.x_to_frame(bar_x + BAR_PITCH);
            let is_trimmed = start_frame >= self.source_start && start_frame < self.trim_end();
            let color = if is_trimmed { inside } else { outside };
            for channel in 0..peaks.channels {
                let Some((min, max)) =
                    channel_extent(level, peaks.channels, channel, start_frame, end_frame)
                else {
                    continue;
                };
                let lane = axes.lane(channel, peaks.channels);
                let amplitude = max.abs().max(min.abs());
                let bar_height = (lane.amplitude_to_offset(amplitude) * 2.0).max(BAR_WIDTH);
                let shape = Path::rounded_rectangle(
                    Point::new(bar_x, lane.center_y - bar_height / 2.0),
                    Size::new(BAR_WIDTH, bar_height),
                    (BAR_WIDTH / 2.0).into(),
                );
                frame.fill(&shape, color);
            }
        }
    }

    fn draw_trim(&self, frame: &mut canvas::Frame, axes: &EditorAxes) {
        let (start_x, end_x) = (
            axes.frame_to_x(self.source_start),
            axes.frame_to_x(self.trim_end()),
        );
        let height = axes.bottom() - axes.top();
        frame.fill_rectangle(
            Point::new(start_x, axes.top()),
            Size::new(end_x - start_x, height),
            self.with_alpha(TINT_ALPHA),
        );
        for x in [start_x, end_x] {
            let handle = Path::rounded_rectangle(
                Point::new(x - HANDLE_WIDTH / 2.0, axes.top()),
                Size::new(HANDLE_WIDTH, height),
                (HANDLE_WIDTH / 2.0).into(),
            );
            frame.fill(&handle, theme::TEXT);
        }
        let label = |content: String, x: f32, align: Horizontal| Text {
            content,
            position: Point::new(x, axes.bottom() - 6.0),
            color: theme::TEXT,
            size: LABEL_SIZE.into(),
            font: theme::BODY_FONT,
            align_x: align.into(),
            align_y: Vertical::Bottom,
            ..Text::default()
        };
        let start_text = time_label(self.source_start, self.sample_rate);
        let end_text = time_label(self.trim_end(), self.sample_rate);
        if !labels_fit(
            start_x,
            end_x,
            start_text.chars().count(),
            end_text.chars().count(),
        ) {
            let combined = format!("{start_text} – {end_text}");
            let x = (start_x + 6.0).min(axes.width - label_width(combined.chars().count()));
            frame.fill_text(label(combined, x.max(0.0), Horizontal::Left));
            return;
        }
        frame.fill_text(label(start_text, start_x + 6.0, Horizontal::Left));
        frame.fill_text(label(end_text, end_x - 6.0, Horizontal::Right));
    }

    fn draw_gain_line(&self, frame: &mut canvas::Frame, axes: &EditorAxes) {
        let (start_x, end_x) = (
            axes.frame_to_x(self.source_start),
            axes.frame_to_x(self.trim_end()),
        );
        let y = axes.gain_to_y(self.gain_db);
        frame.stroke(
            &Path::line(Point::new(start_x, y), Point::new(end_x, y)),
            Stroke::default()
                .with_width(LINE_WIDTH)
                .with_color(theme::TEXT),
        );
        let center = Point::new(f32::midpoint(start_x, end_x), y);
        let tag = Path::rounded_rectangle(
            Point::new(
                center.x - TAG_SIZE.width / 2.0,
                center.y - TAG_SIZE.height / 2.0,
            ),
            TAG_SIZE,
            4.0.into(),
        );
        frame.fill(&tag, theme::TEXT);
        frame.fill_text(Text {
            content: gain_text(self.gain_db),
            position: center,
            color: theme::TEXT_ON_COLOR,
            size: LABEL_SIZE.into(),
            font: theme::SEMIBOLD_FONT,
            align_x: Horizontal::Center.into(),
            align_y: Vertical::Center,
            ..Text::default()
        });
    }
}

impl canvas::Program<Message> for EditorCanvas<'_> {
    type State = EditorState;

    fn update(
        &self,
        state: &mut Self::State,
        event: &canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<Action<Message>> {
        let axes = self.axes(bounds);
        match event {
            canvas::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let position = cursor.position_in(bounds)?;
                let target = self.target_at(&axes, position)?;
                let click = Click::new(position, mouse::Button::Left, state.last_click);
                state.last_click = Some(click);
                if target == Target::GainLine && click.kind() == Kind::Double {
                    state.drag = None;
                    let reset = EditCommand::ClipSetGain {
                        clip: self.clip,
                        gain_db: 0.0,
                    };
                    return Some(Action::publish(Message::Edit(reset)).and_capture());
                }
                state.drag = Some(target);
                Some(Action::capture())
            }
            canvas::Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                let target = state.drag?;
                let pointer = cursor.position()?;
                let (x, y) = (pointer.x - bounds.x, pointer.y - bounds.y);
                let step = match target {
                    Target::Handle(handle) => self.trim_step(&axes, handle, x),
                    Target::GainLine => self.gain_step(&axes, y),
                };
                match step {
                    Some(message) => Some(Action::publish(message).and_capture()),
                    None => Some(Action::capture()),
                }
            }
            canvas::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                state.drag.take()?;
                Some(Action::publish(Message::EndGesture).and_capture())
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
        let axes = self.axes(bounds);
        self.draw_scale(&mut frame, &axes);
        match self.peaks {
            Some(peaks) => self.draw_waveform(&mut frame, &axes, peaks),
            None => {
                frame.fill_text(Text {
                    content: "Loading waveform…".to_owned(),
                    position: Point::new(axes.left() + axes.wave_width() / 2.0, axes.center_y()),
                    color: theme::TEXT_MUTED,
                    size: theme::BODY_SIZE.into(),
                    font: theme::BODY_FONT,
                    align_x: Horizontal::Center.into(),
                    align_y: Vertical::Center,
                    ..Text::default()
                });
            }
        }
        self.draw_trim(&mut frame, &axes);
        self.draw_gain_line(&mut frame, &axes);
        self.draw_ruler(&mut frame, &axes);
        vec![frame.into_geometry()]
    }

    fn mouse_interaction(
        &self,
        state: &Self::State,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        let target = state.drag.or_else(|| {
            let position = cursor.position_in(bounds)?;
            self.target_at(&self.axes(bounds), position)
        });
        match target {
            Some(Target::Handle(_)) => mouse::Interaction::ResizingHorizontally,
            Some(Target::GainLine) => mouse::Interaction::ResizingVertically,
            None => mouse::Interaction::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAMES: u64 = 441_000;

    fn canvas(source_start: u64, source_length: u64, gain_db: f32) -> EditorCanvas<'static> {
        EditorCanvas {
            clip: ClipId::new(1),
            source_start,
            source_length,
            gain_db,
            asset_frames: FRAMES,
            sample_rate: 44_100,
            peaks: None,
            accent: theme::PLAY,
        }
    }

    fn axes() -> EditorAxes {
        EditorAxes::new(1_200.0, 360.0, FRAMES)
    }

    #[test]
    fn a_press_on_a_handle_grabs_it_and_the_nearer_one_wins() {
        let canvas = canvas(100_000, 100_000, 0.0);
        let axes = axes();
        let middle_row = axes.center_y() + 40.0;
        let on_start = Point::new(axes.frame_to_x(100_000) + 2.0, middle_row);
        let on_end = Point::new(axes.frame_to_x(200_000) - 2.0, middle_row);
        assert_eq!(
            canvas.target_at(&axes, on_start),
            Some(Target::Handle(TrimHandle::Start))
        );
        assert_eq!(
            canvas.target_at(&axes, on_end),
            Some(Target::Handle(TrimHandle::End))
        );
    }

    #[test]
    fn a_press_on_the_gain_line_grabs_it_only_between_the_handles() {
        let canvas = canvas(100_000, 100_000, 6.0);
        let axes = axes();
        let line_y = axes.gain_to_y(6.0);
        let between = Point::new(axes.frame_to_x(150_000), line_y + 3.0);
        let outside = Point::new(axes.frame_to_x(300_000), line_y);
        assert_eq!(canvas.target_at(&axes, between), Some(Target::GainLine));
        assert_eq!(canvas.target_at(&axes, outside), None);
    }

    #[test]
    fn a_press_elsewhere_grabs_nothing() {
        let canvas = canvas(100_000, 100_000, 0.0);
        let axes = axes();
        let empty = Point::new(axes.frame_to_x(150_000), axes.top() + 10.0);
        assert_eq!(canvas.target_at(&axes, empty), None);
        let in_the_ruler = Point::new(axes.frame_to_x(100_000), 5.0);
        assert_eq!(canvas.target_at(&axes, in_the_ruler), None);
    }

    #[test]
    fn dragging_the_start_handle_sends_one_trim_step() {
        let canvas = canvas(100_000, 100_000, 0.0);
        let axes = axes();
        let x = axes.frame_to_x(120_000);
        let Some(Message::DragEdit(
            label,
            EditCommand::ClipSetTrim {
                source_start,
                source_length,
                ..
            },
        )) = canvas.trim_step(&axes, TrimHandle::Start, x)
        else {
            panic!("a trim step");
        };
        assert_eq!(label, "Trim clip");
        assert!(source_start.abs_diff(120_000) <= 1);
        assert_eq!(source_start + source_length, 200_000);
    }

    #[test]
    fn a_step_that_changes_nothing_sends_nothing() {
        let canvas = canvas(100_000, 100_000, 0.0);
        let axes = axes();
        let same = axes.frame_to_x(100_000);
        assert!(canvas.trim_step(&axes, TrimHandle::Start, same).is_none());
        assert!(canvas.gain_step(&axes, axes.gain_to_y(0.0)).is_none());
    }

    #[test]
    fn dragging_the_line_sends_the_gain_under_the_pointer() {
        let canvas = canvas(100_000, 100_000, 0.0);
        let axes = axes();
        let Some(Message::DragEdit(_, EditCommand::ClipSetGain { gain_db, .. })) =
            canvas.gain_step(&axes, axes.gain_to_y(12.0))
        else {
            panic!("a gain step");
        };
        assert!((gain_db - 12.0).abs() <= 0.1);
    }
}
