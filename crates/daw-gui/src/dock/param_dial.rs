//! A dial with its name above its value, for one device parameter.

use daw_model::{
    DeviceId, DrumParam, EditCommand, EqParam, GainParam, ParamId, PluginParamInfo, SynthParam,
    SynthWave,
};
use iced::widget::{Space, column, text};
use iced::{Alignment, Color, Element, Length};

use crate::app::Message;
use crate::inspector::{gain_text, pan_text};
use crate::layout;
use crate::theme;
use crate::widgets::knob::dial;
use crate::widgets::pan_hint::pan_hint;
use crate::widgets::param_knob::{from_knob, scale_for, to_knob};

/// The text under a dial: "+4.0 dB", "2.5 kHz", "0.90", "Center".
pub fn value_text(param: ParamId, value: f64) -> String {
    match param {
        ParamId::Gain(GainParam::GainDb)
        | ParamId::Eq {
            param: EqParam::GainDb,
            ..
        } => gain_text(value as f32),
        ParamId::Gain(GainParam::Pan) => pan_text(value as f32),
        ParamId::Eq {
            param: EqParam::FreqHz,
            ..
        } => frequency_text(value),
        ParamId::Eq {
            param: EqParam::Q, ..
        } => format!("{value:.2}"),
        ParamId::Synth(param) => synth_value_text(param, value),
        ParamId::Drum { param, .. } => drum_value_text(param, value),
        ParamId::Gain(_) | ParamId::Eq { .. } | ParamId::Plugin(_) => format!("{value}"),
    }
}

fn drum_value_text(param: DrumParam, value: f64) -> String {
    match param {
        DrumParam::GainDb => gain_text(value as f32),
        DrumParam::Pan => pan_text(value as f32),
        DrumParam::TuneSemitones => format!("{value:+.0} st"),
        DrumParam::Choke => format!("{value:.0}"),
        DrumParam::Start | DrumParam::Length => format!("{:.0} %", value * 100.0),
        DrumParam::DecaySeconds if value <= 0.0 => "Off".to_owned(),
        DrumParam::DecaySeconds => time_text(value),
        DrumParam::Gate => (if value >= 0.5 { "Gate" } else { "Trigger" }).to_owned(),
    }
}

fn synth_value_text(param: SynthParam, value: f64) -> String {
    match param {
        SynthParam::Osc1Wave | SynthParam::Osc2Wave => wave_text(value).to_owned(),
        SynthParam::Osc1Octave | SynthParam::Osc2Octave => format!("{value:+.0} oct"),
        SynthParam::Osc1Detune | SynthParam::Osc2Detune => format!("{value:+.0} ct"),
        SynthParam::OscMix
        | SynthParam::Resonance
        | SynthParam::AmpSustain
        | SynthParam::FilterSustain => format!("{:.0} %", value * 100.0),
        SynthParam::CutoffHz => frequency_text(value),
        SynthParam::FilterEnv => format!("{value:+.1} oct"),
        SynthParam::AmpAttack
        | SynthParam::AmpDecay
        | SynthParam::AmpRelease
        | SynthParam::FilterAttack
        | SynthParam::FilterDecay
        | SynthParam::FilterRelease => time_text(value),
        SynthParam::GainDb => gain_text(value as f32),
    }
}

/// `value` is a stepped parameter: an index into [`SynthWave::ALL`].
fn wave_text(value: f64) -> &'static str {
    match SynthWave::ALL.get(value as usize) {
        Some(SynthWave::Sine) => "Sine",
        Some(SynthWave::Triangle) => "Triangle",
        Some(SynthWave::Saw) => "Saw",
        Some(SynthWave::Square) => "Square",
        None => "?",
    }
}

fn time_text(seconds: f64) -> String {
    if seconds >= 1.0 {
        return format!("{seconds:.1} s");
    }
    format!("{:.0} ms", seconds * 1_000.0)
}

fn frequency_text(freq_hz: f64) -> String {
    if freq_hz >= 1_000.0 {
        return format!("{:.1} kHz", freq_hz / 1_000.0);
    }
    format!("{freq_hz:.0} Hz")
}

/// A dial that fills the width it is given. A drag is one undo step; a double-click resets the
/// parameter to its default.
pub fn param_dial<'a>(
    name: &'static str,
    device: DeviceId,
    param: ParamId,
    value: f64,
    enabled: bool,
    accent: Color,
) -> Element<'a, Message> {
    let spec = param
        .spec()
        .expect("a card only shows parameters that exist");
    let scale = scale_for(param);
    let set = move |value: f64| EditCommand::SetDeviceParam {
        device,
        param,
        value,
    };
    let label = format!("Change {}", name.to_lowercase());
    let knob = dial(
        layout::DIAL_SIZE,
        to_knob(&spec, value, scale),
        enabled,
        theme::RAISED,
        accent,
        move |knob| Message::DragEdit(label.clone(), set(from_knob(&spec, knob, scale))),
        Message::EndGesture,
        Message::Edit(set(spec.default)),
    );
    let pans = matches!(
        param,
        ParamId::Gain(GainParam::Pan)
            | ParamId::Drum {
                param: DrumParam::Pan,
                ..
            }
    );
    let knob = if pans {
        pan_hint(knob, value as f32)
    } else {
        knob
    };
    column![
        knob,
        text(name)
            .size(theme::SMALL_SIZE)
            .color(theme::TEXT_MUTED)
            .height(layout::DIAL_LABEL_HEIGHT)
            .align_y(Alignment::Center),
        text(value_text(param, value))
            .size(theme::SMALL_SIZE)
            .height(layout::DIAL_LABEL_HEIGHT)
            .align_y(Alignment::Center),
    ]
    .align_x(Alignment::Center)
    .width(Length::Fill)
    .into()
}

/// Where on the dial `value` sits, from 0 to 1.
fn plugin_knob(info: &PluginParamInfo, value: f64) -> f32 {
    if info.max <= info.min {
        return 0.0;
    }
    ((value - info.min) / (info.max - info.min)).clamp(0.0, 1.0) as f32
}

/// The value at `knob` on the dial.
fn plugin_value(info: &PluginParamInfo, knob: f32) -> f64 {
    info.nearest(info.min + f64::from(knob) * (info.max - info.min))
}

/// The dial of a plugin parameter. `value` is `None` until one is known, and `display` is the
/// plugin's own text for it. A disabled dial stands for a parameter the plugin lost.
pub(super) fn plugin_dial<'a>(
    device: DeviceId,
    info: &'a PluginParamInfo,
    value: Option<f64>,
    display: Option<&'a String>,
    enabled: bool,
    accent: Color,
) -> Element<'a, Message> {
    let value = value.unwrap_or(info.default);
    let set = move |value: f64| EditCommand::SetDeviceParam {
        device,
        param: ParamId::Plugin(info.id),
        value,
    };
    let label = format!("Change {}", info.name);
    let range = info.clone();
    let knob = dial(
        layout::PLUGIN_DIAL_SIZE,
        plugin_knob(info, value),
        enabled,
        theme::RAISED,
        accent,
        move |knob| Message::DragEdit(label.clone(), set(plugin_value(&range, knob))),
        Message::EndGesture,
        Message::Edit(set(info.default)),
    );
    let shown = match display {
        _ if !enabled => "gone".to_owned(),
        Some(text) => text.clone(),
        // A step below 1 has values that are not whole.
        None if info.step.is_some_and(|step| step >= 1.0) => format!("{value:.0}"),
        None => format!("{value:.2}"),
    };
    let line = |content: String, color| {
        iced::widget::container(
            text(content)
                .size(theme::SMALL_SIZE)
                .line_height(iced::Pixels(PLUGIN_LINE_HEIGHT))
                .color(color)
                .wrapping(iced::widget::text::Wrapping::None),
        )
        .height(PLUGIN_LINE_HEIGHT)
        .padding([0, 2])
        .center_x(Length::Fill)
        .clip(true)
    };
    column![
        knob,
        Space::new().height(1),
        line(info.name.clone(), theme::TEXT_MUTED),
        line(shown, theme::TEXT),
    ]
    .align_x(Alignment::Center)
    .width(Length::Fill)
    .into()
}

/// The name and the value under a plugin's dial.
const PLUGIN_LINE_HEIGHT: f32 = 12.0;
/// A plugin's dial with its two lines.
pub(super) const PLUGIN_CELL_HEIGHT: f32 =
    layout::PLUGIN_DIAL_SIZE + 1.0 + 2.0 * PLUGIN_LINE_HEIGHT;

#[cfg(test)]
mod tests {
    use super::*;

    fn eq(param: EqParam) -> ParamId {
        ParamId::Eq { band: 5, param }
    }

    #[test]
    fn values_read_as_the_wireframe_shows_them() {
        assert_eq!(value_text(ParamId::Gain(GainParam::GainDb), 0.0), "+0.0 dB");
        assert_eq!(value_text(eq(EqParam::GainDb), 4.0), "+4.0 dB");
        assert_eq!(value_text(ParamId::Gain(GainParam::Pan), 0.0), "Center");
        assert_eq!(value_text(eq(EqParam::FreqHz), 2_500.0), "2.5 kHz");
        assert_eq!(value_text(eq(EqParam::Q), 0.9), "0.90");
    }

    #[test]
    fn synth_values_carry_their_units() {
        let text = |param, value| value_text(ParamId::Synth(param), value);

        assert_eq!(text(SynthParam::Osc1Wave, 2.0), "Saw");
        assert_eq!(text(SynthParam::Osc2Octave, -1.0), "-1 oct");
        assert_eq!(text(SynthParam::Osc2Detune, 7.0), "+7 ct");
        assert_eq!(text(SynthParam::OscMix, 0.5), "50 %");
        assert_eq!(text(SynthParam::AmpAttack, 0.005), "5 ms");
        assert_eq!(text(SynthParam::AmpRelease, 1.5), "1.5 s");
    }

    #[test]
    fn stepped_dials_move_in_whole_values() {
        let info: PluginParamInfo = serde_json::from_value(serde_json::json!({
            "id": 0, "name": "Mode", "module": "", "min": 0.0, "max": 3.0, "default": 0.0,
            "step": 1.0, "read_only": false, "hidden": false, "automatable": true,
            "modulatable": false,
        }))
        .unwrap();

        assert_eq!(plugin_value(&info, 0.6), 2.0);
        assert_eq!(plugin_knob(&info, 3.0), 1.0);
        assert_eq!(plugin_knob(&info, 9.0), 1.0);
    }

    #[test]
    fn frequencies_below_a_kilohertz_are_in_hertz() {
        assert_eq!(value_text(eq(EqParam::FreqHz), 250.0), "250 Hz");
        assert_eq!(value_text(eq(EqParam::FreqHz), 999.4), "999 Hz");
        assert_eq!(value_text(eq(EqParam::FreqHz), 20_000.0), "20.0 kHz");
    }
}
