# Changelog

## 0.1.1

- A plugin window's own on-screen keyboard now makes sound while the song is stopped.
- Typing Keyboard (Ctrl+K, the Keys button, or the Transport menu) plays the selected instrument from your computer keys. A to ; are the notes, and Z and X change the octave. On Linux it also works while a plugin window has the focus. Played notes are not recorded.
- Each release now comes with `SHA256SUMS` and a GitHub attestation for every package, so you can check a download.

## 0.1.0

The first public release: an early version, for Linux and Windows. Keep backups of projects you care about.

- Audio tracks for recordings and audio files, and instrument tracks for MIDI, on one timeline.
- A piano roll, and a mixer with buses, sends and live meters.
- Recording from the sound card, with input monitoring.
- Two instruments, Basic Synth and Drum Kit, and two effects, gain and parametric EQ.
- CLAP and VST® 3 plugins, with their own windows. On Linux these need X11 or XWayland.
- A library with two drum kits, Big Rusty and DRS Kit, and room for your own sounds. If you use DRS Kit sounds in your music, credit "Drum samples provided by DrumGizmo.org".
- Undo history, autosave, and recovery of unsaved work and interrupted recordings.
- Export to WAV.
- `arc`, a command-line tool that edits, records, plays and renders projects without the window.
