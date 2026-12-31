//! Playing notes with the computer's keyboard, laid out as a piano: the home row holds the
//! white keys from C, the row above holds the black ones, and Z and X change the octave.
//! Keys go by where they are, so every layout plays the same notes. It works in Arc's window
//! and in a plugin's own window.

use std::collections::BTreeMap;

use daw_model::{DeviceId, PartNumber, RuntimeAction, TrackId};
use iced::keyboard::key::{Code, Physical};

use crate::app::App;

const VELOCITY: u8 = 100;
/// The pitch of the A key to begin with: middle C.
const START_BASE: u8 = 60;
const LOWEST_BASE: u8 = 12;
const HIGHEST_BASE: u8 = 108;

#[derive(Debug)]
pub(crate) struct TypingKeyboard {
    pub(crate) on: bool,
    base: u8,
    /// The pitch each held key started, so an octave change cannot strand a note.
    held: BTreeMap<char, u8>,
    /// The track and part the held notes sound on.
    plays: Option<(TrackId, PartNumber)>,
}

impl Default for TypingKeyboard {
    fn default() -> Self {
        Self {
            on: false,
            base: START_BASE,
            held: BTreeMap::new(),
            plays: None,
        }
    }
}

impl TypingKeyboard {
    /// Takes a key going down or up, for the notes of the track and part in `plays`. `true` when the notes to sound
    /// changed.
    fn key(&mut self, key: char, pressed: bool, plays: Option<(TrackId, PartNumber)>) -> bool {
        if !pressed {
            return self.held.remove(&key).is_some();
        }
        match key {
            'z' => self.base = self.base.saturating_sub(12).max(LOWEST_BASE),
            'x' => self.base = (self.base + 12).min(HIGHEST_BASE),
            _ => {
                let (Some(offset), Some(_)) = (semitone(key), plays) else {
                    return false;
                };
                if self.plays != plays {
                    self.held.clear();
                    self.plays = plays;
                }
                return self.held.insert(key, self.base + offset).is_none();
            }
        }
        false
    }

    /// What the engine should be sounding now.
    fn action(&self) -> Option<RuntimeAction> {
        let (track, part) = self.plays?;
        Some(RuntimeAction::HoldKeys {
            track,
            part,
            pitches: self.held.values().copied().collect(),
            velocity: VELOCITY,
        })
    }
}

/// How far above the A key's note a key plays.
fn semitone(key: char) -> Option<u8> {
    "awsedftgyhujkolp;"
        .chars()
        .position(|other| other == key)
        .and_then(|at| u8::try_from(at).ok())
}

/// The typing keyboard's letter for a key of Arc's own window.
pub(crate) fn typing_key(physical: Physical) -> Option<char> {
    let Physical::Code(code) = physical else {
        return None;
    };
    Some(match code {
        Code::KeyA => 'a',
        Code::KeyW => 'w',
        Code::KeyS => 's',
        Code::KeyE => 'e',
        Code::KeyD => 'd',
        Code::KeyF => 'f',
        Code::KeyT => 't',
        Code::KeyG => 'g',
        Code::KeyY => 'y',
        Code::KeyH => 'h',
        Code::KeyU => 'u',
        Code::KeyJ => 'j',
        Code::KeyK => 'k',
        Code::KeyO => 'o',
        Code::KeyL => 'l',
        Code::KeyP => 'p',
        Code::Semicolon => ';',
        Code::KeyZ => 'z',
        Code::KeyX => 'x',
        _ => return None,
    })
}

impl App {
    /// A key typed in Arc's window plays the selected track.
    pub(crate) fn typed_key(&mut self, key: char, pressed: bool) {
        let track = self.view.selected_track;
        self.play_typed_key(key, pressed, track);
    }

    /// A key typed in a plugin's window plays the instrument that plugin is in, or else the
    /// one chosen on its track.
    pub(crate) fn typed_in_plugin(&mut self, device: DeviceId, key: char, pressed: bool) {
        if !self.typing.on {
            return;
        }
        let plays = self.session.as_ref().and_then(|session| {
            let state = session.state();
            let track = state.track_of_device(device)?;
            match state.part_of_device(device) {
                Some(part) => Some((track, part)),
                None => self.picked(track),
            }
        });
        self.hold_typed_key(key, pressed, plays);
    }

    /// The track and the instrument chosen on it. An audio track has none.
    fn picked(&self, track: TrackId) -> Option<(TrackId, PartNumber)> {
        let parts = self.session.as_ref()?.state().parts_played(track);
        (!parts.is_empty()).then(|| (track, self.instrument_pick(track).part))
    }

    pub(crate) fn toggle_typing_keyboard(&mut self) {
        self.release_typed_keys();
        self.typing.on = !self.typing.on;
    }

    pub(crate) fn release_typed_keys(&mut self) {
        if !self.typing.held.is_empty() {
            self.typing.held.clear();
            self.send_typed_keys();
        }
    }

    fn play_typed_key(&mut self, key: char, pressed: bool, track: Option<TrackId>) {
        let plays = track.and_then(|track| self.picked(track));
        self.hold_typed_key(key, pressed, plays);
    }

    fn hold_typed_key(&mut self, key: char, pressed: bool, plays: Option<(TrackId, PartNumber)>) {
        if self.typing.key(key, pressed, plays) {
            self.send_typed_keys();
        }
    }

    fn send_typed_keys(&mut self) {
        let Some(action) = self.typing.action() else {
            return;
        };
        if let Some(session) = self.session.as_mut() {
            // Without sound there is nothing to play, and the status already says why.
            drop(session.run(&action));
        }
    }
}

#[cfg(test)]
mod tests {
    use daw_model::{DeviceKind, EditCommand, OutputTarget, StockDevice, TrackKind};
    use tempfile::TempDir;

    use super::*;
    use crate::app::tests::{add_chain, app_with_project, wrap};
    use crate::dock::piano_roll::InstrumentPick;

    fn pitches(keyboard: &TypingKeyboard) -> Vec<u8> {
        keyboard.held.values().copied().collect()
    }

    #[test]
    fn keys_hold_a_chord_and_an_octave_change_keeps_held_notes() {
        let track = Some((TrackId::new(1), PartNumber::FIRST));
        let mut keyboard = TypingKeyboard::default();

        assert!(keyboard.key('a', true, track));
        assert!(keyboard.key('d', true, track));
        assert!(!keyboard.key('a', true, track), "a repeat changes nothing");
        assert_eq!(pitches(&keyboard), [60, 64]);

        assert!(!keyboard.key('x', true, track));
        assert!(keyboard.key('g', true, track));
        assert_eq!(pitches(&keyboard), [60, 64, 79]);

        assert!(keyboard.key('a', false, None));
        assert_eq!(pitches(&keyboard), [64, 79]);
        assert!(!keyboard.key('q', true, track));
    }

    #[test]
    fn a_key_for_another_track_lets_go_of_the_first() {
        let mut keyboard = TypingKeyboard::default();
        keyboard.key('a', true, Some((TrackId::new(1), PartNumber::FIRST)));
        keyboard.key('s', true, Some((TrackId::new(2), PartNumber::FIRST)));

        assert_eq!(keyboard.plays, Some((TrackId::new(2), PartNumber::FIRST)));
        assert_eq!(pitches(&keyboard), [62]);
    }

    #[test]
    fn typed_keys_play_the_first_instrument_of_the_track() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let session = app.session.as_mut().unwrap();
        let mut add_track = |kind| {
            let track = EditCommand::TrackAdd {
                name: "Track".to_owned(),
                output: OutputTarget::Master,
                kind,
            };
            TrackId::new(session.apply(track).unwrap().created.unwrap())
        };
        let audio = add_track(TrackKind::Audio);
        let keys = add_track(TrackKind::Instrument);
        app.play_typed_key('a', true, Some(audio));
        assert_eq!(app.typing.plays, None);

        let session = app.session.as_mut().unwrap();
        let synth = session.state().tracks[&keys].device_chain[0];
        let wrap = EditCommand::DeviceWrap {
            devices: vec![synth],
            name: None,
        };
        session.apply(wrap).unwrap();
        let chain = *session.state().chains.keys().next().unwrap();
        let part = "4".parse().unwrap();
        let set_part = EditCommand::ChainSetPart {
            chain,
            part: Some(part),
        };
        session.apply(set_part).unwrap();
        app.play_typed_key('a', true, Some(keys));

        assert_eq!(app.typing.plays, Some((keys, part)));
    }

    #[test]
    fn switching_instrument_lets_go_of_held_keys_and_typing_plays_the_chosen_one() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let (container, _) = wrap(&mut app);
        let second = "2".parse().unwrap();
        add_chain(&mut app, container, "Sub", Some(second), None);
        let track = app.view.selected_track.unwrap();
        app.play_typed_key('a', true, Some(track));
        assert_eq!(app.typing.plays, Some((track, PartNumber::FIRST)));

        app.choose_instrument(
            track,
            InstrumentPick {
                part: second,
                all: false,
            },
        );
        assert!(app.typing.held.is_empty());
        app.play_typed_key('a', true, Some(track));
        assert_eq!(app.typing.plays, Some((track, second)));
    }

    #[test]
    fn the_octave_stays_in_the_midi_range() {
        let mut keyboard = TypingKeyboard::default();
        for _ in 0..20 {
            keyboard.key('x', true, None);
        }
        keyboard.key(';', true, Some((TrackId::new(1), PartNumber::FIRST)));
        assert_eq!(pitches(&keyboard), [124]);
    }

    #[test]
    fn a_plugin_in_a_container_plays_its_own_instrument() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let (container, _) = wrap(&mut app);
        let synth = DeviceKind::Stock(StockDevice::Synth(Default::default()));
        let second = add_chain(&mut app, container, "Lead", None, Some(synth));
        let state = app.session.as_ref().unwrap().state();
        let chain = &state.chains[&second];
        let (device, part) = (chain.devices[0], chain.part.unwrap());
        let track = state.track_of_device(device).unwrap();
        app.typing.on = true;

        app.typed_in_plugin(device, 'a', true);

        assert_eq!(app.typing.plays, Some((track, part)));
    }
}
