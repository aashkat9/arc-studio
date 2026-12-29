//! The controls of the parametric EQ: the response canvas, the eight band chips, and the
//! switch, type and dials of the selected band.

use std::fmt;

use daw_model::{
    DeviceId, DeviceInstance, EQ_BAND_COUNT, EditCommand, EqBandKind, EqParam, ParamId,
    ParametricEqParams,
};
use iced::widget::{Space, button, center, column, container, row, text};
use iced::{Alignment, Element, Length};

use crate::app::{App, Message};
use crate::eq_math::has_gain;
use crate::layout;
use crate::theme;
use crate::widgets::dropdown::dropdown;

use super::DockMessage;
use super::eq_canvas::{self, EqCanvas};
use super::param_dial::param_dial;

pub const CHIP_HEIGHT: f32 = 20.0;
const CHIP_WIDTH: f32 = 24.0;
const CHIP_GAP: f32 = 4.0;
const BANDS_LABEL_WIDTH: f32 = 40.0;
const DIAL_COLUMN_WIDTH: f32 = 64.0;
const SWITCH_GAP: f32 = 6.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct KindChoice(EqBandKind);

impl fmt::Display for KindChoice {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self.0 {
            EqBandKind::Bell => "Bell",
            EqBandKind::LowShelf => "Low shelf",
            EqBandKind::HighShelf => "High shelf",
            EqBandKind::LowPass => "Low pass",
            EqBandKind::HighPass => "High pass",
        })
    }
}

const KIND_CHOICES: [KindChoice; 5] = [
    KindChoice(EqBandKind::Bell),
    KindChoice(EqBandKind::LowShelf),
    KindChoice(EqBandKind::HighShelf),
    KindChoice(EqBandKind::LowPass),
    KindChoice(EqBandKind::HighPass),
];

/// The band the card edits: the last one chosen, or else the first enabled band, or the first.
fn selected_band(app: &App, device: DeviceId, params: &ParametricEqParams) -> u8 {
    let chosen = app
        .view
        .eq_bands
        .get(&device)
        .copied()
        .filter(|band| usize::from(*band) < EQ_BAND_COUNT);
    chosen.unwrap_or_else(|| {
        let first_enabled = params.bands.iter().position(|band| band.enabled);
        first_enabled.unwrap_or(0) as u8
    })
}

pub fn body<'a>(
    app: &'a App,
    device: &'a DeviceInstance,
    params: &'a ParametricEqParams,
    sample_rate: u32,
) -> Element<'a, Message> {
    let band = selected_band(app, device.id, params);
    let canvas = eq_canvas::view(EqCanvas {
        device: device.id,
        bands: &params.bands,
        selected_band: band,
        spectrum: app
            .telemetry
            .as_ref()
            .and_then(|telemetry| telemetry.spectra.get(&device.id)),
        accent: theme::EFFECT,
        sample_rate,
    });
    column![
        canvas,
        chips(device.id, params, band),
        band_controls(device.id, params, band),
    ]
    .spacing(layout::CARD_PADDING)
    .into()
}

/// "Bands" and one chip for each: selected is white, enabled is raised, off is dark.
fn chips<'a>(device: DeviceId, params: &ParametricEqParams, selected: u8) -> Element<'a, Message> {
    let mut chips = row![
        theme::label("Bands")
            .width(BANDS_LABEL_WIDTH)
            .wrapping(text::Wrapping::None)
    ]
    .spacing(CHIP_GAP)
    .height(CHIP_HEIGHT)
    .align_y(Alignment::Center);
    for (index, band) in params.bands.iter().enumerate() {
        let index = index as u8;
        let rest = if band.enabled {
            theme::RAISED
        } else {
            theme::WINDOW
        };
        let chip = button(center(
            text((index + 1).to_string()).size(theme::LABEL_SIZE),
        ))
        .width(CHIP_WIDTH)
        .height(CHIP_HEIGHT)
        .padding(0)
        .style(theme::toggle_button(index == selected, theme::TEXT, rest))
        .on_press(Message::Dock(DockMessage::SelectBand {
            device,
            band: index,
        }));
        chips = chips.push(chip);
    }
    chips.into()
}

/// The selected band: its name, the On switch and the type on the left, its dials on the right.
fn band_controls<'a>(
    device: DeviceId,
    params: &ParametricEqParams,
    band_index: u8,
) -> Element<'a, Message> {
    let band = &params.bands[usize::from(band_index)];
    let param = move |param: EqParam| ParamId::Eq {
        band: band_index,
        param,
    };
    let set = move |param: EqParam, value: f64| {
        Message::Edit(EditCommand::SetDeviceParam {
            device,
            param: ParamId::Eq {
                band: band_index,
                param,
            },
            value,
        })
    };

    let on = button(theme::centered(theme::body("On")))
        .height(layout::CARD_BUTTON_HEIGHT)
        .padding([0, 10])
        .style(theme::flat_button(band.enabled))
        .on_press(set(EqParam::Enabled, f64::from(u8::from(!band.enabled))));
    let kind = dropdown(KIND_CHOICES, Some(KindChoice(band.kind)), move |choice| {
        set(EqParam::Kind, choice.0.index() as f64)
    })
    .text_size(theme::LABEL_SIZE)
    .font(theme::BODY_FONT);
    let switches = row![on, kind]
        .spacing(SWITCH_GAP)
        .align_y(Alignment::Center);
    let left = column![
        theme::heading(format!("Band {}", band_index + 1)),
        Space::new().height(Length::Fill),
        switches,
    ]
    .width(Length::Fill)
    .height(Length::Fill);

    let dial = |name: &'static str, eq_param: EqParam, value: f32, enabled: bool| {
        container(param_dial(
            name,
            device,
            param(eq_param),
            f64::from(value),
            enabled,
            theme::EFFECT,
        ))
        .width(DIAL_COLUMN_WIDTH)
    };
    let dials = row![
        dial("Freq", EqParam::FreqHz, band.freq_hz, true),
        dial("Gain", EqParam::GainDb, band.gain_db, has_gain(band.kind)),
        dial("Q", EqParam::Q, band.q, true),
    ];
    row![left, dials].height(layout::KNOB_GROUP_HEIGHT).into()
}
