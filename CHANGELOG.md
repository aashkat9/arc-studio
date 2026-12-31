# Changelog

## 0.2.1

- Projects from 0.2.0 and earlier open in a new project format, which older versions cannot open. Before the first change to such a file, Arc keeps the original beside it under its format number, such as `<name> (format 13).arc`.
- One track can now hold several instruments, layered sounds and parallel effects, using containers. A container holds chains, each with its own devices, volume, pan, mute and solo, and in an instrument container the part it plays. Make and edit them with the new `arc container` and `arc chain` commands.
- The Devices tab shows what is in a container. It cannot create or edit one yet. The piano roll and `.mid` import work on the part of the track's first instrument.
- `arc` warns when an edit leaves notes without an instrument to play them.
- `.mid` export names its tracks after instruments, and `arc export-midi --track` picks which track's instruments give the names.
- `arc batch` scripts: `generator_replace` now takes `target` (a track or a chain) in place of `track`.
- A plugin effect that takes notes, placed after a Drum Kit, now gets a note that playback starts in the middle of.
- `arc device bypass <id> true|false` works.

## 0.2.0

- Projects from 0.1.0 and 0.1.1 open in the new project format. Before the first change to such a file, Arc keeps the original beside it as `<name> (format 12).arc`.
- Two notes on one key no longer cut each other off. Stock instruments, and plugins that support it, play both; other plugins hold the key until nothing holds it. **Allow overlapping notes** on a plugin's card overrides this. Existing projects sound different only where notes overlap on one key.
- A save that fails now says why and offers Save As.
- `arc note`, `arc cc` and `arc clip import-midi` take `--part`, to put notes and controllers in parts other than the first. A track's instrument plays part 1 only, and the piano roll says when a clip has notes it does not show.
- Exporting a `.mid` file keeps every part of a clip, each in its own track.
- After you stop or move the playhead, a plugin's leftover reverb or delay no longer sounds at the new position. If you press play at once, playback can start a second or two late while the plugin empties.
- Device cards are calmer: the cables between them and the piano-key stripes on instruments are gone.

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
