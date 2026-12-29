use daw_core::AutosaveId;
use iced::widget::{Space, column, container, row};
use iced::{Alignment, Border, Element, Length};
use jiff::Timestamp;
use jiff::tz::TimeZone;

use crate::app::Message;
use crate::theme;

use super::DialogMessage;
use super::parts;

/// What the card offers to bring back, worked out once so it does not redo it on every
/// redraw: an autosave and the time it was written, and takes of an interrupted recording.
#[derive(Debug, Clone)]
pub struct Recovery {
    pub autosave: Option<AutosaveId>,
    pub label: String,
    pub takes: usize,
}

impl Recovery {
    /// `None` when there is nothing to offer.
    pub fn new(autosave: Option<AutosaveId>, takes: usize) -> Option<Self> {
        if autosave.is_none() && takes == 0 {
            return None;
        }
        let label = autosave.map_or_else(String::new, |autosave| {
            autosave_time_label(
                autosave.written_at_ms(),
                Timestamp::now(),
                &TimeZone::system(),
            )
        });
        Some(Self {
            autosave,
            label,
            takes,
        })
    }

    fn details(&self) -> String {
        let takes = self.takes;
        if self.autosave.is_none() {
            return format!("{takes} recorded take(s) are not in the project yet.");
        }
        let autosave = format!("Autosave from {} is newer than the last save.", self.label);
        if takes == 0 {
            return autosave;
        }
        format!("{autosave}\nAlso {takes} recorded take(s).")
    }
}

/// "14:32" for an autosave from today, "18 Dec 14:32" otherwise, "an earlier session" when the
/// time cannot be told.
pub fn autosave_time_label(written_at_ms: u64, now: Timestamp, zone: &TimeZone) -> String {
    let written = i64::try_from(written_at_ms)
        .ok()
        .and_then(|millis| Timestamp::from_millisecond(millis).ok());
    let Some(written) = written else {
        return "an earlier session".to_string();
    };
    let written = written.to_zoned_datetime(zone.clone());
    let now = now.to_zoned_datetime(zone.clone());
    if written.date() == now.date() {
        written.strftime("%H:%M").to_string()
    } else {
        written.strftime("%-d %b %H:%M").to_string()
    }
}

pub fn view(recovery: &Recovery) -> Element<'_, Message> {
    let notice = container(
        column![
            theme::body("The last session did not close cleanly."),
            theme::label(recovery.details()),
        ]
        .spacing(2),
    )
    .padding([9, 16])
    .width(Length::Fill)
    .height(Length::Shrink)
    .style(|_| container::Style {
        background: Some(theme::WINDOW.into()),
        border: Border {
            color: theme::CYCLE,
            width: 1.0,
            radius: 8.0.into(),
        },
        ..container::Style::default()
    });
    let explanation = theme::body(
        "Restore brings the work back and saves it. Set aside keeps a\n\
         backup and opens the saved project. Editing waits for your choice.",
    )
    .color(theme::TEXT_MUTED);
    let actions = row![
        parts::quiet_button("Set aside", Some(Message::Dialog(DialogMessage::SetAside))),
        Space::new().width(Length::Fill),
        parts::primary_button("Restore", Some(Message::Dialog(DialogMessage::Restore))),
    ]
    .align_y(Alignment::Center);
    column![
        theme::title("Recover unsaved work"),
        Space::new().height(10),
        notice,
        Space::new().height(20),
        explanation,
        Space::new().height(Length::Fill),
        actions,
    ]
    .height(Length::Fill)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    #[test]
    fn an_autosave_time_shows_the_date_only_when_it_is_not_today() {
        let now = at("2026-12-19T20:00:00Z");
        let label = |written| autosave_time_label(written, now, &TimeZone::UTC);
        let millis = |text| at(text).as_millisecond() as u64;

        assert_eq!(label(millis("2026-12-19T14:32:10Z")), "14:32");
        assert_eq!(label(millis("2026-12-18T14:32:10Z")), "18 Dec 14:32");
        assert_eq!(label(u64::MAX), "an earlier session");
    }
}
