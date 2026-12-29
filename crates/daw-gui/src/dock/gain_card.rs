//! The controls of the Gain device: gain and pan, phase inverts, and mute.

use daw_model::{DeviceId, DeviceInstance, EditCommand, GainParam, GainParams, ParamId};
use iced::widget::{Space, column, row};
use iced::{Element, Length};

use crate::app::Message;
use crate::theme;

use super::device_card::toggle;
use super::param_dial::param_dial;

/// Between the dials and a section, and between sections.
const SECTION_GAP: f32 = 12.0;
const LABEL_GAP: f32 = 4.0;
const TOGGLE_GAP: f32 = 6.0;
const LABEL_HEIGHT: f32 = 13.0;
/// The dials and both sections, with the card's padding.
pub const BODY_HEIGHT: f32 = 184.0;

pub fn body<'a>(device: &'a DeviceInstance, params: &'a GainParams) -> Element<'a, Message> {
    let id = device.id;
    let dials = row![
        param_dial(
            "Gain",
            id,
            ParamId::Gain(GainParam::GainDb),
            f64::from(params.gain_db),
            true,
            theme::EFFECT
        ),
        param_dial(
            "Pan",
            id,
            ParamId::Gain(GainParam::Pan),
            f64::from(params.pan),
            true,
            theme::EFFECT
        ),
    ];
    column![
        dials,
        Space::new().height(SECTION_GAP),
        section(
            "Phase",
            row![
                flag(id, "Invert L", GainParam::InvertLeft, params.invert_left),
                flag(id, "Invert R", GainParam::InvertRight, params.invert_right),
            ]
            .spacing(TOGGLE_GAP)
            .into(),
        ),
        Space::new().height(SECTION_GAP),
        section(
            "Output",
            row![
                flag(id, "Mute", GainParam::Mute, params.mute),
                Space::new().width(Length::Fill),
            ]
            .spacing(TOGGLE_GAP)
            .into(),
        ),
    ]
    .into()
}

/// A muted heading over a row of controls.
fn section<'a>(title: &'static str, controls: Element<'a, Message>) -> Element<'a, Message> {
    column![
        theme::label(title).height(LABEL_HEIGHT),
        Space::new().height(LABEL_GAP),
        controls,
    ]
    .into()
}

fn flag<'a>(
    device: DeviceId,
    label: &'static str,
    param: GainParam,
    on: bool,
) -> Element<'a, Message> {
    toggle(
        label,
        on,
        Message::Edit(EditCommand::SetDeviceParam {
            device,
            param: ParamId::Gain(param),
            value: f64::from(u8::from(!on)),
        }),
    )
}
