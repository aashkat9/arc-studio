//! Playing notes with the computer's keyboard, laid out as a piano: the home row holds the
//! white keys from C, the row above holds the black ones, and Z and X change the octave.
//! Keys go by where they are, so every layout plays the same notes. It works in Arc's window
//! and in a plugin's own window.

use std::collections::BTreeMap;

use daw_model::{DeviceId, RuntimeAction, TrackId, TrackKind};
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
    /// The track the held notes sound on.
    track: Option<TrackId>,
}

impl Default for TypingKeyboard {
    fn default() -> Self {
        Self {
            on: false,
            base: START_BASE,
            held: BTreeMap::new(),
            track: None,
        }
    }
}

impl TypingKeyboard {
    /// Takes a key going down or up, for the notes of `track`. `true` when the notes to sound
    /// changed.
    fn key(&mut self, key: char, pressed: bool, track: Option<TrackId>) -> bool {
        if !pressed {
            return self.held.remove(&key).is_some();
        }
        match key {
            'z' => self.base = self.base.saturating_sub(12).max(LOWEST_BASE),
            'x' => self.base = (self.base + 12).min(HIGHEST_BASE),
            _ => {
                let (Some(offset), Some(track)) = (semitone(key), track) else {
                    return false;
                };
                if self.track != Some(track) {
                    self.held.clear();
                    self.track = Some(track);
                }
                return self.held.insert(key, self.base + offset).is_none();
            }
        }
        false
    }

    /// What the engine should be sounding now.
    fn action(&self) -> Option<RuntimeAction> {
        Some(RuntimeAction::HoldKeys {
            track: self.track?,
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

    /// A key typed in a plugin's window plays the track that plugin is on.
    pub(crate) fn typed_in_plugin(&mut self, device: DeviceId, key: char, pressed: bool) {
        if !self.typing.on {
            return;
        }
        let track = self.session.as_ref().and_then(|session| {
            let tracks = &session.state().tracks;
            tracks
                .iter()
                .find(|(_, track)| track.device_chain.contains(&device))
                .map(|(&id, _)| id)
        });
        self.play_typed_key(key, pressed, track);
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
        // Only an instrument track has something to play.
        let track = track.filter(|id| {
            self.session.as_ref().is_some_and(|session| {
                session
                    .state()
                    .tracks
                    .get(id)
                    .is_some_and(|track| track.kind == TrackKind::Instrument)
            })
        });
        if self.typing.key(key, pressed, track) {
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
    use super::*;

    fn pitches(keyboard: &TypingKeyboard) -> Vec<u8> {
        keyboard.held.values().copied().collect()
    }

    #[test]
    fn keys_hold_a_chord_and_an_octave_change_keeps_held_notes() {
        let track = Some(TrackId::new(1));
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
        keyboard.key('a', true, Some(TrackId::new(1)));
        keyboard.key('s', true, Some(TrackId::new(2)));

        assert_eq!(keyboard.track, Some(TrackId::new(2)));
        assert_eq!(pitches(&keyboard), [62]);
    }

    #[test]
    fn the_octave_stays_in_the_midi_range() {
        let mut keyboard = TypingKeyboard::default();
        for _ in 0..20 {
            keyboard.key('x', true, None);
        }
        keyboard.key(';', true, Some(TrackId::new(1)));
        assert_eq!(pitches(&keyboard), [124]);
    }
}
