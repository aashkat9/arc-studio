# Roadmap

Milestones 1 to 5 of the phased plan (Phases 5–25). Milestone 0 (the MVP, Phases 0–4) is done.

---

### Milestone 1: MIDI Core & Piano Roll

#### Phase 5: MIDI Core, Events & Clips *(Prerequisite for the Basic Synth, Piano Roll & CLAP Instruments)*

* **Goal:** Add sample-accurate note/CC events and file-based MIDI clips so the Basic Synth, the Piano Roll Editor and hosted CLAP instruments share one foundation.
* **Deliverables:**
  * ✅ Extend `Event` in `daw-dsp` (`crates/daw-dsp/src/event.rs`) with `Copy` variants for `NoteOn`, `NoteOff`, and `MidiCc`, keeping `EventBuffer` fixed-capacity and allocation-free.
  * ✅ Add MIDI clip data to `daw-model` (note pitch, velocity, start/length in `Tick`, channel/CC), generalize `Clip` or add a MIDI clip registry referenced by `Placement`, bump `SCHEMA_VERSION`, and add `EditCommand` variants for clip and note edits.
  * ✅ Implement edit handlers and integrity validation in `daw-core` (valid pitch/velocity ranges, non-zero lengths, cleanup on delete), plus `.mid` import/export via `midly`.
  * ✅ Schedule MIDI events per block in `daw-audio` (`compile.rs` / `graph.rs`), including loop wraps, seeks, and hanging-note `NoteOff` flushes on stop/seek.
  * ✅ Add `daw-cli` subcommands to create MIDI clips, edit notes, and import/export `.mid` files.

---

#### Phase 6: Basic Synth

* **Goal:** Give MIDI clips a built-in instrument, so notes can be heard without third-party plugins.
* **Deliverables:**
  * ✅ **Basic Synth:** Polyphonic virtual-analog synth with a voice pool pre-allocated in `prepare()`, oscillators, ADSR envelopes, filter, voice stealing, master gain, `SynthProcessor`, `synth_card.rs`, and end-to-end MIDI-to-audio golden tests.
  * ✅ **Release tails in exports:** add `AudioProcessor::tail_samples()` (default 0), and let an offline render run on after the last clip for the longest tail, so a synth's release is not cut off. Exports without a device that has a tail keep their exact length.
  * ✅ Add the synth to the device picker in `daw-gui` and to `daw-cli`'s device commands.

---

#### Phase 7: Piano Roll Editor

* **Goal:** Provide fast, mouse-first editing of MIDI clips inside the dock Editor tab, modelled on the FL Studio Piano Roll and immediately usable with the Basic Synth from Phase 6.
* **Deliverables:**
  * ✅ Add a MIDI mode to `daw-gui/src/dock/editor.rs` when a MIDI placement is selected, and create new MIDI clips from the Arrange view.
  * ✅ Extract pure coordinate, snapping, hit-testing, and drag math into a headless-testable module (`piano_roll_math.rs`, mirroring `timeline_math.rs`).
  * ✅ Build cached `iced::widget::canvas` layers for keyboard/grid, notes, event lane, and playhead following the existing timeline cache invalidation strategy.
  * ✅ **Mouse-first editing:** click to draw, right-click or right-drag to erase, drag to move, drag an edge to resize, box-select, Shift-drag to duplicate, and a modifier to bypass snap. A new note takes the length and velocity of the last note touched. Each gesture is one transaction of `EditCommand`s.
  * ✅ **Note audition:** hear a note when drawing it, moving it to a new pitch, or clicking the keyboard, through a live note `RuntimeAction` to the audio engine.
  * ✅ **Velocity lane:** edit note velocities in a lane under the notes.

---

---

### Milestone 2: CLAP Plugin Hosting

✅ VST3 plugins are hosted too, with their own windows, on Linux and Windows.

#### Phase 8: Third-Party CLAP Hosting & Wrapper Card

* **Goal:** Load, run, automate, and persist third-party CLAP effects and instruments safely in both CLI and GUI before tackling native floating windows.
* **Deliverables:**
  * ✅ Create `daw-plugin-host` using `clack-host` and `clack-extensions` (`0.2.0`), and register its allowed dependencies in `crates/daw-cli/tests/workspace_layers.rs`.
  * ✅ Add `DeviceKind::External` in `daw-model` (plugin ID, bundle path/metadata, cached/pinned parameter values), and store opaque plugin state chunks in the `.arc` SQLite project file (replacing the obsolete `state/` bundle folder design).
  * ✅ Build the RT-safe `AudioProcessor` adapter covering plugin scanning, instantiation, `NoteOn`/`NoteOff`/`MidiCc`/`ParamChange` bridging, state save/restore, and latency reporting into the existing PDC planner, with `assert_no_alloc` coverage in `rt_safety.rs`.
  * ✅ Add `daw-cli` subcommands to scan plugins, insert/remove external devices, inspect parameters, and set parameter values headlessly.
  * ✅ Build the native Iced **External Plugin Wrapper Card** in `daw-gui/src/dock/` matching the Uniform Device Shell: plugin browser/picker in `add_card.rs`, bypass, state/preset controls, pinned native parameter sliders/knobs, and an **Open UI** button.

---

#### Phase 9: Native Plugin Windows

* **Goal:** Open third-party plugins' own editors on Linux (X11/XWayland) and Windows. Plugins run inside Arc, so one that crashes takes the program with it.
* **Deliverables:**
  * ✅ Run the editors in native top-level windows on the plugin thread (`daw-plugin-main`), and wire them to the wrapper card's **Open UI** toggle.
  * ✅ Turn what the user does in an editor, a knob or a preset, into undo steps, and keep the card in step.
  * Add macOS native AppKit (`NSView`) windows *(depends on macOS support in Phase 25)*.

---

### Done outside the phases

* ✅ **VST3 hosting**: the same scanning, editing, saving, windows and crash handling as CLAP, through our own `daw-vst3` host.
* ✅ **Sound library and Drum Kit**: two bundled kits, a browser panel with preview and drag and drop, and a sampler with velocity layers.
* ✅ **Windows VST3 plugins on Linux**: run through vstbridge, which the user installs. Deeper integration is postponed.
* ✅ **Device row and add-track redesign**: one instrument rack in place of layered instruments, filled from the add-track card, a plugin browser with kinds and vendors, and containers that show what is inside what.

---

### Milestone 3: Containers, Routing, Automation & Stock Devices

Phases 10 to 14 come before sidechains, automation and modulators, so those can reach chains and groups from the start.

From Phase 10 on, every phase that bumps `SCHEMA_VERSION` also adds a step that converts the previous format, and a sample project in that format to test it.

#### Phase 10: Clip Parts & Note IDs *(Prerequisite for containers and sub-tracks)*

* **Goal:** Let one MIDI clip hold separate notes for several instruments, let overlapping clips play the same key without cutting each other off, and keep older projects opening.
* **Deliverables:**
  * ✅ Move a MIDI clip's notes and controllers into numbered parts in `daw-model`. Bump `SCHEMA_VERSION`, and add a part to the note and controller `EditCommand`s, with part 1 as the default.
  * ✅ Give every sounding note an ID in `daw-dsp`'s `Event`, and pass it on to CLAP and VST3 plugins.
  * ✅ Convert older projects when they are read, starting with format 12: saved projects, recovered autosaves, and read-only opening such as `arc render`. Copy the file in its old format before the first write to it.
  * ✅ Let two notes on one key both ring in the stock instruments, and in CLAP plugins that report support for overlapping notes. Other plugins hold the key until nothing holds it any more, counting preview and typed keys too. **Allow overlapping notes** on the plugin's card overrides this.
  * Keep a hold pedal down while any clip playing the part holds it.
  * ✅ Replace the MIDI player's one bit per key with a fixed-size list of sounding notes, with `rt_safety.rs` coverage.
  * ✅ Add `--part` to `daw-cli`'s note, controller and `.mid` import subcommands, and write one track per part when exporting `.mid`.
  * ✅ Say in the piano roll when a clip has notes in parts it does not show.

---

#### Phase 11: Device Containers: Model, Engine & CLI

* **Goal:** Let a device chain hold containers with their own chains, for several instruments on one track, layers and parallel effects.
* **Deliverables:**
  * ✅ Add instrument and effect containers and a chain registry to `daw-model`, each chain with its own gain, pan, mute and solo, and the part it plays. Bump `SCHEMA_VERSION`, add `EditCommand` variants, and check the placement and nesting rules in `integrity/`.
  * ✅ Let a device move between chains and tracks, and let an instrument be replaced inside a chain. Refuse to remove or replace a track's whole instrument container, and add an unwrap for one with a single chain left.
  * ✅ Split a track into several graph nodes at its containers in `compile.rs`, reusing the existing PDC, faders and meters, with `rt_safety.rs` coverage.
  * ✅ Bypass an effect container by connecting what is before it to what is after it, and give chains a pan that leaves the level alone at the centre.
  * ✅ Give each instrument its own note schedule, built from the part it plays. Do the same for effects that take notes, inside a chain and after the container.
  * ✅ Add `daw-cli` subcommands for containers and chains, show them in `inspect`, and warn when a part has no instrument on its track.
  * ✅ Show containers in the Devices tab as a read-only card, so the GUI never hides what the CLI made. The piano roll and `.mid` import use the first instrument's part until Phase 12.
  * ✅ Name the tracks of an exported `.mid` file after their instruments, and add `export-midi --track`.

---

#### Phase 12: Device Containers: Piano Roll, Devices & Mixer

* **Goal:** Write for several instruments in one clip without having to know what a container is.
* **Deliverables:**
  * ✅ Prototype the instrument list, container card and chain strips in FigCraft first.
  * ✅ **Instrument list** beside the piano roll's keys: switch by click, number key or Ctrl+click on a faint note, with mute, solo and an **All** view. A right-click menu renames, changes, moves and removes instruments, and the list narrows to colours and numbers.
  * ✅ **Add Instrument…** on an instrument card's menu, which creates the container when the track has only one instrument, and **Layer with this instrument**, which adds one that plays the same notes.
  * ✅ **Group into container**, **Insert effect container** and **Unwrap** on the device cards, with Shift+click to select a range of effects.
  * ✅ Drag notes onto an instrument to move or copy them, and list notes whose instrument was removed under **No instrument**, where they can be moved or deleted together with their controllers. A menu on the selected notes moves, copies and deletes them without dragging.
  * ✅ Import `.mid` files into the selected instrument, and offer to choose an instrument when a dropped clip has parts that nothing on the track plays.
  * ✅ Show the other instruments' notes faintly in their own colours in the piano roll.
  * ✅ Colour the notes in the Arrange view by instrument.
  * ✅ Show chains inside the Uniform Device Shell with fold and unfold, and unfold them as strips in the Mixer.

---

#### Phase 13: Sub-Tracks

* **Goal:** Show and edit clips that overlap on one track, all playing through the track's devices.
* **Deliverables:**
  * ✅ Add sub-tracks with a name, mute and solo to `daw-model`, and an optional sub-track on each placement. Bump `SCHEMA_VERSION` and add `EditCommand` variants. There is no limit on how many a track has.
  * ✅ Leave muted rows out of the note schedule in `daw-audio`, and give each audio row a gain ramp that survives a swap, so muting it does not click.
  * ✅ Replace the Arrange view's fixed row height with one list of rows, and add foldable sub-track rows. A row may hold no clips, for group headers and automation lanes.
  * ✅ Add **Move overlapping clips to sub-tracks** and **Mute all sub-tracks** to the track menu.
  * ✅ Show notes from overlapping clips on the same track as faint outlines in the piano roll.
  * ✅ Add `daw-cli` subcommands for sub-tracks, and `--sub-track` for placing clips.

---

#### Phase 14: Track Groups

* **Goal:** Fold, mix and process several tracks as one.
* **Deliverables:**
  * ✅ Add groups with their own fader, effects and output to `daw-model`, and store the track order as a list of tracks and groups. A grouped track outputs to its group by default. Bump `SCHEMA_VERSION` and add `EditCommand` variants.
  * ✅ Run a group as a graph node in `daw-audio`, and make soloing a group play its tracks.
  * ✅ Include groups in `integrity/`'s routing cycle check, and let a group send to buses. A bus may be in a group, and joining a group is refused, with the reason, when it would form a loop.
  * ✅ Select several tracks with Ctrl+click and Shift+click, then group or ungroup them, or drag tracks in and out.
  * ✅ Fold groups in the Arrange view and Mixer, and open a group's effects in the Devices tab.
  * ✅ Add `daw-cli` subcommands for groups.

---

#### Phase 15: Sidechain Routing & UI

* **Goal:** Turn the stubbed `SidechainEdge` into a complete, PDC-aligned signal path for third-party CLAP and VST3 effects and, later, the stock Compressor.
* **Deliverables:**
  * ✅ Prototype the card's Sidechain row, the source indicators and the removal dialog in FigCraft first.
  * ✅ Add `EditCommand::{RoutingSetSidechain, RoutingRemoveSidechain}`: one source per side input (a track, a group or a chain), taken before or after its fader. Bump `SCHEMA_VERSION`.
  * ✅ Refuse loops, between tracks and between the chains of one track, and name the sidechain in the way.
  * ✅ Split a track's nodes in front of a device that receives a sidechain, so that `plan_delays` lines the two signals up, and carry the side signal in `AudioBuffers` without allocating.
  * ✅ Let a muted or soloed-out source still trigger a sidechain without being heard.
  * ✅ Feed the side inputs of CLAP and VST3 effects, and of instruments that have one. Switch an input on only while it has a source.
  * ✅ Record the side inputs in the plugin list, without losing the list older versions wrote.
  * ✅ Ask before removing something that a sidechain, output or send still uses. `daw-cli` refuses without `--force`.
  * ✅ Add `daw-cli` subcommands (`sidechain set/remove`) and show sidechains in `inspect`.
  * ✅ Add a source dropdown with a pre/post switch to the plugin card, leaving out sources that would make a loop, an icon on the mixer strips that feed a sidechain, and a list of what a track feeds in the inspector.

---

#### Phase 16: Automation (`AutomationLaneRegistry`)

* **Goal:** Support sample-accurate parameter automation across mixer controls, stock devices, and hosted plugins.
* **Deliverables:**
  * Add `AutomationLaneId`, `AutomationLane` (a `ParamTarget`, tick-sorted breakpoints, interpolation mode), and `automation: OrdMap<...>` on `ProjectState` in `daw-model`; bump `SCHEMA_VERSION` and add `EditCommand` variants.
  * Define `ParamTarget` once, for modulators too: a `ParamId` on a device, chain, track, group or the master.
  * Implement edit handlers and integrity validation in `daw-core` (valid targets, finite values, sorted ticks, cleanup on track, group, chain and device removal).
  * Evaluate active lanes per block in `daw-audio` (`graph.rs`) and emit sample-accurate `Event::ParamChange` events within fixed `EventBuffer` capacity (verified by `rt_safety.rs` and offline render tests).
  * Add `daw-cli` subcommands for managing lanes and breakpoints.
  * Build automation lane UI in `daw-gui` (track lane toggle/selector, canvas breakpoint rendering and dragging backed by pure hit-testing math, undo transactions).

---

#### Phase 17: Additional Stock Devices

* **Goal:** Ship built-in mixing and sound-design devices using the existing `StockDevice` and Uniform Device Shell pattern. *(Delay, Compressor, and Reverb have no blockers and can be worked in parallel whenever convenient.)*
* **Deliverables:**
  * **Delay:** Stereo feedback delay line with tempo sync (via `TransportInfo`), damping filter, wet/dry mix, `DelayProcessor`, `delay_card.rs`, CLI + golden render test.
  * **Compressor:** Peak/RMS envelope follower, threshold, ratio, attack, release, knee, makeup gain, wet/dry, optional gain-reduction meter readout, `CompressorProcessor`, `compressor_card.rs`. Its external detector takes the sidechain input from Phase 15.
  * **Reverb:** Zero-allocation algorithmic stereo reverb (room size, damping, pre-delay, width, wet/dry) with clean tail clearing in `reset()`, `ReverbProcessor`, `reverb_card.rs`, RT-safety test.
  * **Drum Kit pad outputs:** let a single pad be a sidechain source, such as the kick of a kit.

---

#### Phase 18: Unified Shell Modulators

* **Goal:** Let any device's parameters be modulated from its shell, the same way for stock devices, containers, and CLAP and VST3 plugins.
* **Deliverables:**
  * Add modulators (LFO, envelope follower, macro knob) to `DeviceInstance` in `daw-model`, each with a list of `ParamTarget`s (Phase 16) and depths. A container's modulators can target its chains and any device inside it. Bump `SCHEMA_VERSION` and add `EditCommand` variants.
  * Evaluate modulators per block in `daw-audio` without allocating, as an offset on top of the stored parameter value, so the stored value stays the base that automation drives. Tempo-synced rates use `TransportInfo`.
  * Add `daw-cli` subcommands for adding modulators and assigning targets.
  * Add a modulator strip to the Uniform Device Shell, with click-to-assign targets and a moving indicator on modulated controls.

---

---

### Milestone 4: Feature Upgrades

#### Phase 19: Workspace Extras

* **Goal:** Add the small main-window features from the compact design.
* **Deliverables:**
  * **Transport:** a metronome, tap tempo, a clock beside the bar position, and the song's key.
  * **Timeline:** named song sections above the ruler, an overview of the whole song, a zoom slider, and a view that follows the playhead.
  * **Tracks and mixing:** level meters in the track headers, hit meters on the Drum Kit's pads, and send knobs in the inspector.
  * **Clips:** start, length and transpose for the selected clip, beside its track in the inspector.
  * **Library:** favorite sounds.
  * **Status bar:** hints, when the project was last saved, CPU load and dropouts.

---

#### Phase 20: Piano Roll Upgrades

* **Goal:** Bring the Piano Roll closer to the speed and depth of the FL Studio Piano Roll.
* **Deliverables:**
  * **Paint:** drag to draw a run of notes.
  * **Ghost notes from other tracks:** show their notes that play at the same time faintly behind the edited clip, with a toggle. Notes from the same track are shown since Phases 12 and 13.
  * **Scale highlighting and chord stamp:** shade the rows outside a chosen key and scale, and place a chosen chord with one click.
  * **Quick tools:** quantize, legato and chop for the selection (or every note), each one undo step, with the note transforms in `daw-core` so `daw-cli` offers them too.
  * **CC lane:** edit any MIDI CC in the velocity lane, including drawing a ramp across several values.

---

#### Phase 21: Track Upgrades

* **Goal:** Make projects with many tracks quicker to organise and work in.
* **Deliverables:**
  * Duplicate a track with its devices, containers, sub-tracks, sends and placements, as one undo step, in `daw-gui` and `daw-cli`.
  * Choose a track's colour, saved in the project. Bump `SCHEMA_VERSION` and add an `EditCommand` variant.
  * Move, delete, mute, solo or recolour several selected tracks together, building on the selection from Phase 14.
  * Resize and collapse track rows in the Arrange view, as view state only.

---

#### Phase 22: Return Tracks

* **Goal:** Promote return tracks from an inferred bus convention (`track_style.rs`) into a distinct, predictable mixing workflow.
* **Deliverables:**
  * Add a track role in `daw-model` that marks buses and returns (`TrackKind` already tells audio from instrument tracks), bump `SCHEMA_VERSION`, and update `integrity/` and `edit/`. A return cannot be in a group.
  * Define solo-safe / mute / default-output behavior for return tracks in `daw-audio`.
  * Add dedicated return-track creation/management flags in `daw-cli`.
  * Render a distinct Return section in the Mixer (kept separate from arrange clip lanes if desired).

---

#### Phase 23: Floating Piano Roll

* **Goal:** Let the Piano Roll leave the dock and float above the rest of the window, inside the app, so the dock can show devices or the mixer at the same time.
* **Deliverables:**
  * A float/dock button, and a floating panel stacked over the other UI, with a title bar to drag it by and a corner to resize it. It is not a separate OS window.
  * Block clicks and scrolling from reaching what is under the panel, and keep the panel inside the app window when the window shrinks.
  * Size the Piano Roll from its own panel instead of the dock's height, so it behaves the same docked and floating.
  * Moving or resizing the panel must not clear unrelated canvas caches.
  * The first version has one floating Piano Roll and does not remember its place after a restart.

---

---

### Milestone 5: Live MIDI, IPC & Cross-Platform

#### Phase 24: Live MIDI Hardware I/O (`midir`)

* **Goal:** Support live MIDI controllers for playing/monitoring instruments and recording performances into MIDI clips.
* **Done early:** ✅ Typing keyboard (the computer keys play the selected instrument, without recording), and plugin windows' on-screen keyboards are heard while stopped.
* **Deliverables:**
  * Add `midir` device enumeration, selection, and hot-plug/error handling mirroring the `cpal` pattern in `daw-audio`, `daw-core/src/engine/devices.rs`, and `daw-gui/src/dialogs/`.
  * Bridge incoming MIDI messages from the `midir` callback into `AudioEngine::fill` over a lock-free `rtrb` ring buffer for live monitoring on armed tracks (feeding stock instruments and hosted plugin instruments).
  * Record live MIDI input into a new MIDI clip committed as one undo step (mirroring audio recording semantics), for the chosen instrument and sub-track.

---

#### Phase 25: Live IPC & Cross-Platform Expansion

* **Goal:** Let scripts drive a live GUI session and round out cross-platform support and packaging.
* **Deliverables:**
  * Add local IPC (Unix socket on Linux/macOS; named pipe or `interprocess` on Windows) feeding an `iced::Subscription` in `daw-gui`, reusing `EditCommand` / `RuntimeAction` JSON serialization with cache-invalidation/state-change events, plus a live mode in `daw-cli`.
  * Verify the Windows MSI build via `workflow_dispatch`, that the MSI replaces an installed older version (including an Apollo install and its `.aplo` file association), and that the Arch package installs cleanly. Also remove obsolete pre-SQLite directory-bundle tasks (`sync_parent_dir`, symlink-escape test) from older notes.
  * Add macOS support: non-Linux Unix hostname lookup in `crates/daw-core/src/project/lock.rs`, `cpal` CoreAudio verification, macOS menu/shortcut polish, and a `macos-latest` CI + `.app`/`.dmg` packaging job in `.github/workflows/ci.yml`.
