# Changelog

## Unreleased

- Add a track in a wider card: filter instruments by Built in or Plugins, and start with **Layered instruments** to stack several on the same notes, as one undo step.
- Hover between two device cards to add an effect there, or use **Add Effect After…** in a card's menu.
- The effect plugin list has kinds, vendors and Up, Down and Enter.
- An effect container is framed around its chains, or shows as a **Signal split**. A folded container shows as a stack of its chains.
- Several instruments show as an **Instrument rack** that looks unlike a single instrument, as rows or as mixer strips, and **+ Layer** beside a single instrument layers a second one.

## 0.4.0

- Projects from 0.3.0 and earlier open in a new project format, which older versions cannot open. Before the first change to such a file, Arc keeps the original beside it under its format number, such as `<name> (format 15).arc`.
- Track groups: select several tracks with Ctrl+click or Shift+click and group them, or add an empty group. A group has its own level, pan, mute, solo, output, sends and effects, and its tracks play through it unless they output elsewhere.
- Fold a group in the Arrange view, drag tracks into and out of it, and drag the whole group. Ungroup it, or delete it with its tracks.
- The Mixer shows a strip for each group, which unfolds into its tracks. Click the strip to open the group's effects. Folded strips, also those of tracks with containers, look different.
- `arc group` adds, removes, moves, renames and mixes groups, `arc track move --group` puts a track in one, and `arc send`, `arc device insert` and `arc inspect` work with groups.
- Changed, which breaks older scripts: the output `master` is now `parent` (the track's group, or else the master), and in `arc batch` a send's `"from_track": 1` is now `"from": {"track": 1}`.

## 0.3.0

- Projects from 0.2.2 and earlier open in a new project format, which older versions cannot open. Before the first change to such a file, Arc keeps the original beside it under its format number, such as `<name> (format 14).arc`.
- Sub-tracks: a track can have extra rows of clips under it, each with its own mute and solo, all playing through the track's devices. Add, rename, move and delete them from the header's right-click menu, drag clips between rows, and fold the rows away.
- **Move Overlapping Clips to Sub-Tracks** in the track menu gives overlapping clips rows of their own, and the track sounds the same afterwards. **Mute All Sub-Tracks** leaves only the main row.
- In the piano roll, a clip that plays at the same time as the one you are editing shows its notes as outlines.
- Changed: a plain click in the piano roll no longer switches to a clip that overlaps the edited one. Ctrl+click on one of its outlined notes does.
- `arc sub-track` does the same from the command line, and `--sub-track` on the `arc place` commands puts a clip on a row.
- Building from source on Linux now needs the [wild](https://github.com/wild-linker/wild) linker.

## 0.2.2

- The piano roll has a list of the track's instruments beside the keys. Switch with a click, a number key or Ctrl+click on a faint note, mute or solo an instrument, or edit them all together with **All**. The list narrows to colours and numbers.
- **+ Instrument** adds another instrument to a track, and **Layer with This Instrument** adds one that plays the same notes. Right-click an instrument to rename, change, move or remove it.
- The other instruments' notes show faintly in their own colours.
- Drag notes onto an instrument to move them there, or Shift+drag to copy them. Double-click a note, or right-click with several selected, for **Move to**, **Copy to** and **Delete Notes**.
- Notes of a removed instrument are listed under **No instrument**, where you can give them an instrument, move them or delete them.
- A clip that reaches a track which cannot play all its parts now says so and offers an instrument for them. `.mid` import goes into the chosen instrument.
- Right-click a device's card to **Group into Container**, **Insert Effect Container** or **Unwrap**. Shift+click effect headers to select several, then group, bypass or delete them together.
- `arc part move` and `arc part clear` move or delete all of a part's notes and controllers.
- Typing Keyboard plays the instrument chosen in the list.
- Containers open in the Devices tab: click a chain to see its devices beside the card, fold a container away, drag effects into, out of and between chains, and set each chain's level, pan, mute and solo. Add, rename, move and remove chains.
- In the Mixer, a track with a container unfolds into a strip for each chain. Click a chain strip to open its devices.
- The inspector lists a track's instruments under its container.
- Notes in the Arrange view take the colour of the instrument that plays them.
- Fixed: a Drum Kit's pads inside a container now play their own instrument, and so do computer keys typed into a contained plugin's window.
- A menu's submenu no longer closes when you move the pointer onto one of its items.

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
