//! The controls of the Basic Synth: a row of dials each for the oscillators, the filter and the
//! loudness envelope.

use daw_model::{DeviceId, ParamId, StockDevice, SynthParam, get_param};
use iced::widget::{Space, column, row};
use iced::{Color, Element, Length};

use crate::app::Message;
use crate::layout;
use crate::theme;

use super::param_dial::param_dial;

/// Dials in the widest row. Shorter rows leave the rest empty, so the columns line up.
const COLUMNS: usize = 7;
const ROW_GAP: f32 = 3.0;
const LABEL_HEIGHT: f32 = 13.0;
/// The three sections, with the card's padding.
#[cfg(test)]
pub const BODY_HEIGHT: f32 =
    3.0 * (LABEL_HEIGHT + layout::KNOB_GROUP_HEIGHT) + 2.0 * ROW_GAP + 2.0 * layout::CARD_PADDING;

const OSCILLATOR_DIALS: [(&str, SynthParam); 7] = [
    ("Wave 1", SynthParam::Osc1Wave),
    ("Octave 1", SynthParam::Osc1Octave),
    ("Tune 1", SynthParam::Osc1Detune),
    ("Wave 2", SynthParam::Osc2Wave),
    ("Octave 2", SynthParam::Osc2Octave),
    ("Tune 2", SynthParam::Osc2Detune),
    ("Mix", SynthParam::OscMix),
];
const FILTER_DIALS: [(&str, SynthParam); 7] = [
    ("Cutoff", SynthParam::CutoffHz),
    ("Reso", SynthParam::Resonance),
    ("Env", SynthParam::FilterEnv),
    ("Attack", SynthParam::FilterAttack),
    ("Decay", SynthParam::FilterDecay),
    ("Sustain", SynthParam::FilterSustain),
    ("Release", SynthParam::FilterRelease),
];
const AMP_DIALS: [(&str, SynthParam); 5] = [
    ("Attack", SynthParam::AmpAttack),
    ("Decay", SynthParam::AmpDecay),
    ("Sustain", SynthParam::AmpSustain),
    ("Release", SynthParam::AmpRelease),
    ("Gain", SynthParam::GainDb),
];

pub fn body<'a>(
    device: DeviceId,
    stock: &'a StockDevice,
    accent: Color,
    body_height: f32,
) -> Element<'a, Message> {
    // A taller card spreads the rows with half the extra between each pair.
    let spread = (body_height - layout::MIN_CARD_BODY_HEIGHT) / 2.0;
    column![
        section("Oscillators", device, stock, &OSCILLATOR_DIALS, accent),
        section("Filter", device, stock, &FILTER_DIALS, accent),
        section("Amp", device, stock, &AMP_DIALS, accent),
    ]
    .spacing(ROW_GAP + spread)
    .into()
}

/// A muted heading over a row of dials.
fn section<'a>(
    title: &'static str,
    device: DeviceId,
    stock: &StockDevice,
    dials: &[(&'static str, SynthParam)],
    accent: Color,
) -> Element<'a, Message> {
    let mut controls = row![];
    for (name, param) in dials {
        let param = ParamId::Synth(*param);
        let value = get_param(stock, param).expect("a synth has every synth parameter");
        controls = controls.push(param_dial(name, device, param, value, true, accent));
    }
    for _ in dials.len()..COLUMNS {
        controls = controls.push(Space::new().width(Length::Fill));
    }
    column![theme::label(title).height(LABEL_HEIGHT), controls].into()
}
