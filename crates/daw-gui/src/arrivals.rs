//! Clips that reached a track which cannot play all their parts, and the cards over the
//! bottom of the timeline that say so.

use std::collections::BTreeSet;
use std::fmt;

use daw_model::{ClipId, EditCommand, PartNumber, PlacementId, ProjectState, TrackId};
use iced::widget::{Space, button, column, container, opaque, row};
use iced::{Alignment, Element, Length};

use crate::app::{App, Message};
use crate::dock::piano_roll::instruments;
use crate::widgets::dropdown::dropdown;
use crate::{layout, older_project, theme};

/// An instrument of the track, as the notice's list shows it.
#[derive(Debug, Clone, PartialEq)]
struct PlayOn {
    part: PartNumber,
    name: String,
}

impl fmt::Display for PlayOn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.name)
    }
}

/// The clip of a placement on `track`, and the parts nothing there plays. `None` when the
/// placement is gone or moved on, or when everything is played.
fn silent(
    state: &ProjectState,
    placement: PlacementId,
    track: TrackId,
) -> Option<(ClipId, Vec<PartNumber>)> {
    let found = state.placements.get(&placement)?;
    if found.track != track {
        return None;
    }
    let clip = state.clips.get(&found.clip)?.as_midi()?;
    let parts = state.parts_not_played(track, clip);
    (!parts.is_empty()).then_some((found.clip, parts))
}

impl App {
    /// Applies an edit from a menu or a picker, noticing a clip it sends to another track.
    pub(crate) fn apply_noting_arrival(&mut self, command: EditCommand) {
        let from = match &command {
            EditCommand::PlacementMove {
                placement,
                track: Some(_),
                ..
            } => self.session.as_ref().and_then(|session| {
                let found = session.state().placements.get(placement)?;
                Some((*placement, found.track))
            }),
            _ => None,
        };
        if self.apply_edit(command).is_some() {
            self.note_arrivals(from);
        }
    }

    /// Remembers the placements that have just left `from` for a track that cannot play all
    /// their parts. A new arrival takes the notice over.
    pub(crate) fn note_arrivals(
        &mut self,
        moved: impl IntoIterator<Item = (PlacementId, TrackId)>,
    ) {
        let Some(state) = self.session.as_ref().map(|session| session.state()) else {
            return;
        };
        let arrived: Vec<(PlacementId, TrackId)> = moved
            .into_iter()
            .filter_map(|(placement, from)| {
                let track = state.placements.get(&placement)?.track;
                (track != from && silent(state, placement, track).is_some())
                    .then_some((placement, track))
            })
            .collect();
        if !arrived.is_empty() {
            self.arrivals = arrived;
        }
    }

    /// The arrivals the notice is about: those still with silent parts, on one track at a
    /// time, so that one choice of instrument fits them all.
    pub(crate) fn silent_arrivals(&self) -> Vec<(PlacementId, TrackId)> {
        let Some(state) = self.session.as_ref().map(|session| session.state()) else {
            return Vec::new();
        };
        let mut live = self
            .arrivals
            .iter()
            .filter(|&&(placement, track)| silent(state, placement, track).is_some())
            .copied()
            .peekable();
        let Some(&(_, first)) = live.peek() else {
            return Vec::new();
        };
        live.filter(|&(_, track)| track == first).collect()
    }

    /// Moves every silent part of the arrived clips into `part`, as one undo step.
    pub(crate) fn play_arrivals_on(&mut self, to: PartNumber) {
        let arrivals = self.silent_arrivals();
        // A part the track does not play would stay silent after the move, and be moved for ever.
        let played =
            self.session
                .as_ref()
                .zip(arrivals.first())
                .is_some_and(|(session, &(_, track))| {
                    session.state().parts_played(track).contains(&to)
                });
        if !played {
            return;
        }
        self.begin_gesture("Play notes on instrument".to_owned());
        if self.gesture.is_none() {
            return;
        }
        for (placement, track) in arrivals {
            // The first move may give the placement a copy of a shared clip, so the clip is
            // read again each time.
            while let Some((clip, parts)) = self
                .session
                .as_ref()
                .and_then(|session| silent(session.state(), placement, track))
            {
                let command = EditCommand::MidiPartMove {
                    clip,
                    from: parts[0],
                    to,
                    track: Some(track),
                };
                if self.apply_edit(command).is_none() {
                    break;
                }
            }
        }
        self.end_gesture();
    }

    /// What the notice says, or `None` when there is nothing to say.
    fn arrival_text(&self) -> Option<String> {
        let state = self.session.as_ref()?.state();
        let arrivals = self.silent_arrivals();
        let mut clips = BTreeSet::new();
        let mut parts = BTreeSet::new();
        for (placement, track) in arrivals {
            let (clip, silent) = silent(state, placement, track)?;
            clips.insert(clip);
            parts.extend(silent.into_iter().map(|part| (clip, part)));
        }
        let of = match clips.len() {
            0 => return None,
            1 => "this clip",
            _ => "these clips",
        };
        let (count, have, stays) = match parts.len() {
            1 => ("1 part".to_owned(), "has", "It stays"),
            count => (format!("{count} parts"), "have", "They stay"),
        };
        Some(format!(
            "{count} of {of} {have} no instrument here. {stays} in the clip, silent, until you \
             choose."
        ))
    }
}

/// The frame every card over the timeline has.
pub(crate) fn card<'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    let framed = container(content)
        .padding([8, 12])
        .style(theme::card(theme::RAISED, 8.0));
    opaque(framed)
}

/// A button of a card.
pub(crate) fn card_button<'a>(
    label: &'static str,
    primary: bool,
    message: Message,
) -> Element<'a, Message> {
    let button = button(theme::centered(theme::body(label)))
        .height(32)
        .padding([0, 12])
        .on_press(message);
    if primary {
        button.style(theme::primary_button).into()
    } else {
        button.style(theme::flat_button(true)).into()
    }
}

fn arrival_card(app: &App) -> Option<Element<'_, Message>> {
    let text = app.arrival_text()?;
    let state = app.session.as_ref()?.state();
    let &(_, track) = app.silent_arrivals().first()?;
    let choices: Vec<PlayOn> = instruments::rows(state, track)
        .into_iter()
        .map(|row| PlayOn {
            part: row.part,
            name: row.name,
        })
        .collect();
    let play = dropdown(choices, None::<PlayOn>, |choice| {
        Message::PlayArrivalsOn(choice.part)
    })
    .placeholder("Play them on");
    let info = theme::icon(theme::Icon::Info).color(theme::CYCLE);
    let content = row![
        info,
        theme::label(text),
        card_button("Keep as is", false, Message::KeepArrivals),
        play,
    ]
    .spacing(12)
    .align_y(Alignment::Center);
    Some(card(content))
}

/// Sits over the bottom of the timeline and blocks nothing but its cards. Empty without one,
/// so the window's layers keep their shape.
pub(crate) fn layer(app: &App) -> Element<'_, Message> {
    let cards: Vec<Element<'_, Message>> = [arrival_card(app), older_project::card(app)]
        .into_iter()
        .flatten()
        .collect();
    if cards.is_empty() {
        return Space::new().into();
    }
    let dock = if app.view.dock_collapsed {
        0.0
    } else {
        app.dock_height()
    };
    container(column(cards).spacing(8).align_x(Alignment::Center))
        .padding(iced::Padding {
            bottom: dock + layout::DOCK_BAR_HEIGHT + 12.0,
            ..iced::Padding::ZERO
        })
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(iced::alignment::Horizontal::Center)
        .align_y(iced::alignment::Vertical::Bottom)
        .into()
}

#[cfg(test)]
mod tests {
    use crate::arrange_rows::Lane;
    use daw_model::{ClipId, OutputTarget, PPQN, Tick, TrackKind};
    use tempfile::TempDir;

    use super::*;
    use crate::app::tests::{add_chain, app_with_project, edit, wrap};

    fn send(app: &mut App, message: Message) {
        drop(app.update(message));
    }

    fn state(app: &App) -> &ProjectState {
        app.session.as_ref().unwrap().state()
    }

    fn part(number: u16) -> PartNumber {
        number.to_string().parse().unwrap()
    }

    fn add_track(app: &mut App, name: &str) -> TrackId {
        let command = EditCommand::TrackAdd {
            name: name.to_owned(),
            output: OutputTarget::Parent,
            kind: TrackKind::Instrument,
        };
        TrackId::new(edit(app, command).unwrap())
    }

    /// A track with two instruments, a clip on it with notes in parts 1 to 3, and a plain
    /// instrument track.
    fn setup(dir: &TempDir) -> (App, PlacementId, TrackId, TrackId) {
        let mut app = app_with_project(dir);
        let (container, _) = wrap(&mut app);
        add_chain(&mut app, container, "Sub", Some(part(2)), None);
        let from = app.view.selected_track.unwrap();
        send(
            &mut app,
            Message::PencilClick {
                lane: Lane::main(from),
                tick: Tick(0),
            },
        );
        let (&placement, found) = state(&app).placements.iter().next().unwrap();
        let clip = found.clip;
        for number in 1..=3 {
            edit(
                &mut app,
                EditCommand::MidiNoteAdd {
                    clip,
                    part: part(number),
                    start: Tick(0),
                    length: Tick(PPQN),
                    pitch: 60,
                    velocity: 100,
                    channel: 0,
                },
            );
        }
        let plain = add_track(&mut app, "Plain");
        (app, placement, from, plain)
    }

    fn drag_to(app: &mut App, placement: PlacementId, track: TrackId) {
        send(
            app,
            Message::MovePlacement {
                placement,
                start: Tick(0),
                lane: Lane::main(track),
            },
        );
        send(app, Message::EndGesture);
    }

    fn clip_of(app: &App, placement: PlacementId) -> ClipId {
        state(app).placements[&placement].clip
    }

    fn parts_of(app: &App, clip: ClipId) -> Vec<PartNumber> {
        let midi = state(app).clips[&clip].as_midi().unwrap();
        midi.parts.keys().copied().collect()
    }

    #[test]
    fn a_dragged_clip_with_silent_parts_is_noticed() {
        let dir = TempDir::new().unwrap();
        let (mut app, placement, from, plain) = setup(&dir);
        assert_eq!(app.arrival_text(), None);

        drag_to(&mut app, placement, plain);
        assert_eq!(
            app.arrival_text().as_deref(),
            Some(
                "2 parts of this clip have no instrument here. They stay in the clip, silent, \
                 until you choose."
            )
        );
        send(&mut app, Message::Undo);
        assert_eq!(app.arrival_text(), None);
        send(&mut app, Message::Redo);
        assert!(app.arrival_text().is_some());
        send(&mut app, Message::KeepArrivals);

        // Away and back within one drag is no arrival.
        for track in [from, plain] {
            send(
                &mut app,
                Message::MovePlacement {
                    placement,
                    start: Tick(0),
                    lane: Lane::main(track),
                },
            );
        }
        send(&mut app, Message::EndGesture);
        assert_eq!(app.arrival_text(), None);
    }

    #[test]
    fn moving_or_placing_a_clip_is_noticed_and_keep_as_is_closes_it() {
        let dir = TempDir::new().unwrap();
        let (mut app, placement, _, plain) = setup(&dir);
        send(
            &mut app,
            Message::Edit(EditCommand::PlacementMove {
                placement,
                start: Tick(0),
                track: Some(plain),
                sub_track: None,
            }),
        );
        assert!(app.arrival_text().is_some());
        send(&mut app, Message::KeepArrivals);
        assert_eq!(app.arrival_text(), None);

        let other = add_track(&mut app, "Other");
        send(&mut app, Message::SelectPlacement(Some(placement)));
        app.view.selected_track = Some(other);
        send(&mut app, Message::PlaceOnSelectedTrack);
        assert!(app.arrival_text().is_some());
    }

    #[test]
    fn play_them_on_moves_the_silent_parts_of_a_shared_clip_on_this_track_only() {
        let dir = TempDir::new().unwrap();
        let (mut app, placement, from, plain) = setup(&dir);
        let shared = clip_of(&app, placement);
        // A second use stays behind, so the clip is shared.
        edit(
            &mut app,
            EditCommand::PlacementAdd {
                clip: shared,
                track: from,
                start: Tick(8 * PPQN),
                end: None,
                sub_track: None,
            },
        );
        drag_to(&mut app, placement, plain);

        send(&mut app, Message::PlayArrivalsOn(PartNumber::FIRST));

        let copy = clip_of(&app, placement);
        assert_ne!(copy, shared);
        assert_eq!(parts_of(&app, copy), [PartNumber::FIRST]);
        assert_eq!(parts_of(&app, shared), [part(1), part(2), part(3)]);
        assert_eq!(app.arrival_text(), None);
        send(&mut app, Message::Undo);
        assert_eq!(clip_of(&app, placement), shared);
    }

    #[test]
    fn play_them_on_a_part_the_track_does_not_play_does_nothing() {
        let dir = TempDir::new().unwrap();
        let (mut app, placement, _, plain) = setup(&dir);
        drag_to(&mut app, placement, plain);
        let clip = clip_of(&app, placement);

        send(&mut app, Message::PlayArrivalsOn(part(2)));

        assert_eq!(parts_of(&app, clip), [part(1), part(2), part(3)]);
        assert!(app.arrival_text().is_some());
    }
}
