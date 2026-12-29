//! What the app is, with its logo, and the VST Compatible logo and trademark line that
//! Steinberg's usage guidelines ask for.

use iced::widget::{Space, center_x, column, image, row};
use iced::{Alignment, Element, Length};

use crate::app::Message;
use crate::theme;

use super::{DialogMessage, parts};

/// Steinberg's logo, resized to twice the size it is shown at and decoded to RGBA. It may not
/// be redrawn.
const LOGO: &[u8] = include_bytes!("../../assets/vst-compatible.rgba");
const LOGO_WIDTH: u32 = 300;
const LOGO_HEIGHT: u32 = 193;
const _: () = assert!(LOGO.len() == (LOGO_WIDTH * LOGO_HEIGHT * 4) as usize);
/// Well over the smallest size the guidelines allow.
const SHOWN_WIDTH: f32 = 150.0;
/// Half the icon's pixels, so it stays sharp on a 2x display.
const APP_ICON_WIDTH: f32 = 32.0;

/// CC BY 4.0 asks for this wherever the DRS Kit samples are shared.
const DRS_KIT_CREDIT: &str = "DRS Kit samples: DRSKit by the DrumGizmo team (Lars Muldjord, \
    Bent Bisballe Nyeng), with a kit lent by Jes Eiler of DRSDrums, licensed CC BY 4.0 \
    (creativecommons.org/licenses/by/4.0). SFZ port by kinwie. Changed for Audizer: mixed to \
    stereo, converted, trimmed, level-matched and rendered as one-shots. \
    drumgizmo.org/wiki/doku.php?id=kits:drskit";

pub fn view<'a>() -> Element<'a, Message> {
    let logo = image::Handle::from_rgba(LOGO_WIDTH, LOGO_HEIGHT, LOGO);
    let app_icon = image::Handle::from_rgba(theme::ICON_SIZE, theme::ICON_SIZE, theme::ICON_RGBA);
    let heading = row![
        image(app_icon).width(APP_ICON_WIDTH),
        theme::title("Arc Studio"),
    ]
    .spacing(10)
    .align_y(Alignment::Center);
    let actions = row![
        Space::new().width(Length::Fill),
        parts::quiet_button("Close", Some(Message::Dialog(DialogMessage::CloseCard))),
    ];
    column![
        heading,
        theme::body(concat!("Version ", env!("CARGO_PKG_VERSION"))).color(theme::TEXT_MUTED),
        center_x(image(logo).width(SHOWN_WIDTH)).padding([12, 0]),
        theme::small("VST\u{ae} is a registered trademark of Steinberg Media Technologies GmbH."),
        theme::small(DRS_KIT_CREDIT),
        Space::new().height(4),
        actions,
    ]
    .spacing(8)
    .into()
}
