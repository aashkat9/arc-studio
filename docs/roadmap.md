# Roadmap

Milestones 1 to 5 of the phased plan (Phases 5–20). Milestone 0 (the MVP, Phases 0–4) is done.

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
  * Add macOS native AppKit (`NSView`) windows *(depends on macOS support in Phase 20)*.

---

### Done outside the phases

* ✅ **VST3 hosting**: the same scanning, editing, saving, windows and crash handling as CLAP, through our own `daw-vst3` host.
* ✅ **Sound library and Drum Kit**: two bundled kits, a browser panel with preview and drag and drop, and a sampler with velocity layers.
* ✅ **Windows VST3 plugins on Linux**: run through vstbridge, which the user installs. Deeper integration is postponed.

---

### Workspace extras

Small additions to the main window from the compact design. They have no phase yet.

* **Transport:** a metronome, tap tempo, a clock beside the bar position, and the song's key.
* **Timeline:** named song sections above the ruler, an overview of the whole song, a zoom slider, and a view that follows the playhead.
* **Tracks and mixing:** level meters in the track headers, hit meters on the Drum Kit's pads, and send knobs in the inspector.
* **Clips:** start, length and transpose for the selected clip, beside its track in the inspector.
* **Library:** favorite sounds.
* **Status bar:** hints, when the project was last saved, CPU load and dropouts.

---

### Milestone 3: Containers, Routing, Automation & Stock Devices

#### Phase 10: Nested Device Containers

* **Goal:** Let a device chain hold containers with their own chains, for parallel processing and instrument layers.
* **Deliverables:**
  * Add a container device in `daw-model` holding one or more child chains, each with its own gain, pan, mute and solo. Bump `SCHEMA_VERSION`, add `EditCommand` variants, and reject a container placed inside itself in `integrity/`.
  * Expand containers in `compile.rs` / `graph.rs` into parallel branches of the execution graph, with PDC across the branches and `rt_safety.rs` coverage.
  * Add `daw-cli` subcommands to create containers and to add, move and remove the devices inside them.
  * Show nested chains inside the Uniform Device Shell, with fold and unfold.

---

#### Phase 11: Sidechain Routing & UI

* **Goal:** Turn the stubbed `SidechainEdge` into a complete, PDC-aligned signal path for third-party CLAP and VST3 effects and, later, the stock Compressor.
* **Deliverables:**
  * Add `EditCommand::{RoutingAddSidechain, RoutingRemoveSidechain}` in `daw-model`, define `port: u32` semantics, implement handlers in `edit/`, and include `sidechains` in `integrity/`'s cycle check (plus duplicate and self-sidechain rejection).
  * Extend `AudioProcessor::process` / `AudioBuffers` in `daw-dsp` to carry an optional sidechain input without allocating or breaking existing processors.
  * Include `sidechains` in `compile.rs` topological sort, `collect_edges`, **PDC delay compensation**, and `graph.rs` routing, plus `rt_safety.rs` and `daw-cli` (`sidechain add/remove`) tests.
  * Feed the sidechain into compatible **plugin** devices.
  * Add a sidechain source dropdown to the device card header/shell (filtering out cycle-causing tracks) and a subtle source indicator on feeding tracks/mixer strips.

---

#### Phase 12: Automation (`AutomationLaneRegistry`)

* **Goal:** Support sample-accurate parameter automation across mixer controls, stock devices, and hosted plugins.
* **Deliverables:**
  * Add `AutomationLaneId`, `AutomationLane` (target track/device + `ParamId`, tick-sorted breakpoints, interpolation mode), and `automation: OrdMap<...>` on `ProjectState` in `daw-model`; bump `SCHEMA_VERSION` and add `EditCommand` variants.
  * Implement edit handlers and integrity validation in `daw-core` (valid targets, finite values, sorted ticks, cleanup on track/device removal).
  * Evaluate active lanes per block in `daw-audio` (`graph.rs`) and emit sample-accurate `Event::ParamChange` events within fixed `EventBuffer` capacity (verified by `rt_safety.rs` and offline render tests).
  * Add `daw-cli` subcommands for managing lanes and breakpoints.
  * Build automation lane UI in `daw-gui` (track lane toggle/selector, canvas breakpoint rendering and dragging backed by pure hit-testing math, undo transactions).

---

#### Phase 13: Additional Stock Devices

* **Goal:** Ship built-in mixing and sound-design devices using the existing `StockDevice` and Uniform Device Shell pattern. *(Delay, Compressor, and Reverb have no blockers and can be worked in parallel whenever convenient.)*
* **Deliverables:**
  * **Delay:** Stereo feedback delay line with tempo sync (via `TransportInfo`), damping filter, wet/dry mix, `DelayProcessor`, `delay_card.rs`, CLI + golden render test.
  * **Compressor:** Peak/RMS envelope follower, threshold, ratio, attack, release, knee, makeup gain, wet/dry, optional gain-reduction meter readout, `CompressorProcessor`, `compressor_card.rs`. Its external detector takes the sidechain input from Phase 11.
  * **Reverb:** Zero-allocation algorithmic stereo reverb (room size, damping, pre-delay, width, wet/dry) with clean tail clearing in `reset()`, `ReverbProcessor`, `reverb_card.rs`, RT-safety test.

---

#### Phase 14: Unified Shell Modulators

* **Goal:** Let any device's parameters be modulated from its shell, the same way for stock devices, containers, and CLAP and VST3 plugins.
* **Deliverables:**
  * Add modulators (LFO, envelope follower, macro knob) to `DeviceInstance` in `daw-model`, each with a list of target `ParamId`s and depths. Bump `SCHEMA_VERSION` and add `EditCommand` variants.
  * Evaluate modulators per block in `daw-audio` without allocating, as an offset on top of the stored parameter value, so the stored value stays the base that automation drives. Tempo-synced rates use `TransportInfo`.
  * Add `daw-cli` subcommands for adding modulators and assigning targets.
  * Add a modulator strip to the Uniform Device Shell, with click-to-assign targets and a moving indicator on modulated controls.

---

---

### Milestone 4: Feature Upgrades

#### Phase 15: Piano Roll Upgrades

* **Goal:** Bring the Piano Roll closer to the speed and depth of the FL Studio Piano Roll.
* **Deliverables:**
  * **Paint:** drag to draw a run of notes.
  * **Ghost notes:** show the notes of other MIDI clips playing at the same time faintly behind the edited clip, with a toggle.
  * **Scale highlighting and chord stamp:** shade the rows outside a chosen key and scale, and place a chosen chord with one click.
  * **Quick tools:** quantize, legato and chop for the selection (or every note), each one undo step, with the note transforms in `daw-core` so `daw-cli` offers them too.
  * **CC lane:** edit any MIDI CC in the velocity lane, including drawing a ramp across several values.

---

#### Phase 16: Track Upgrades

* **Goal:** Make projects with many tracks quicker to organise and work in.
* **Deliverables:**
  * Duplicate a track with its devices, sends and placements, as one undo step, in `daw-gui` and `daw-cli`.
  * Choose a track's colour, saved in the project. Bump `SCHEMA_VERSION` and add an `EditCommand` variant.
  * Select several tracks to move, delete, mute, solo or recolour them together.
  * Resize and collapse track rows in the Arrange view, as view state only.
  * Group tracks under a bus that folds them in the Arrange view and Mixer, reusing `OutputTarget::Bus`.

---

#### Phase 17: Return Tracks

* **Goal:** Promote return tracks from an inferred bus convention (`track_style.rs`) into a distinct, predictable mixing workflow.
* **Deliverables:**
  * Add a track role in `daw-model` that marks buses and returns (`TrackKind` already tells audio from instrument tracks), bump `SCHEMA_VERSION`, and update `integrity/` and `edit/`.
  * Define solo-safe / mute / default-output behavior for return tracks in `daw-audio`.
  * Add dedicated return-track creation/management flags in `daw-cli`.
  * Render a distinct Return section in the Mixer (kept separate from arrange clip lanes if desired).

---

#### Phase 18: Floating Piano Roll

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

#### Phase 19: Live MIDI Hardware I/O (`midir`)

* **Goal:** Support live MIDI controllers for playing/monitoring instruments and recording performances into MIDI clips.
* **Done early:** ✅ Typing keyboard (the computer keys play the selected instrument, without recording), and plugin windows' on-screen keyboards are heard while stopped.
* **Deliverables:**
  * Add `midir` device enumeration, selection, and hot-plug/error handling mirroring the `cpal` pattern in `daw-audio`, `daw-core/src/engine/devices.rs`, and `daw-gui/src/dialogs/`.
  * Bridge incoming MIDI messages from the `midir` callback into `AudioEngine::fill` over a lock-free `rtrb` ring buffer for live monitoring on armed tracks (feeding stock instruments and hosted plugin instruments).
  * Record live MIDI input into a new MIDI clip committed as one undo step (mirroring audio recording semantics).

---

#### Phase 20: Live IPC & Cross-Platform Expansion

* **Goal:** Let scripts drive a live GUI session and round out cross-platform support and packaging.
* **Deliverables:**
  * Add local IPC (Unix socket on Linux/macOS; named pipe or `interprocess` on Windows) feeding an `iced::Subscription` in `daw-gui`, reusing `EditCommand` / `RuntimeAction` JSON serialization with cache-invalidation/state-change events, plus a live mode in `daw-cli`.
  * Verify the Windows MSI build via `workflow_dispatch`, that the MSI replaces an installed older version (including an Apollo install and its `.aplo` file association), and that the Arch package installs cleanly. Also remove obsolete pre-SQLite directory-bundle tasks (`sync_parent_dir`, symlink-escape test) from older notes.
  * Add macOS support: non-Linux Unix hostname lookup in `crates/daw-core/src/project/lock.rs`, `cpal` CoreAudio verification, macOS menu/shortcut polish, and a `macos-latest` CI + `.app`/`.dmg` packaging job in `.github/workflows/ci.yml`.
