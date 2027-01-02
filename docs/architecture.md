# Arc architecture overview

Arc is a desktop DAW written in Rust. It ships as two programs that share one engine:

- `arc-studio`: the GUI, built with iced 0.14 (`crates/daw-gui`).
- `arc`: the headless CLI (`crates/daw-cli`).

Each project is stored as one `.arc` file, which is a SQLite database. Audio plays through cpal: PipeWire or ALSA on Linux, WASAPI on Windows.

This document is the map: which parts exist, where they live, and how data moves between them.

---

## 1. The big picture

```mermaid
flowchart TD
    GUI["daw-gui: arc-studio window"] --> CORE
    CLI["daw-cli: arc"] --> CORE
    CORE["daw-core: Session"] --> AUDIO
    CORE --> FILE[(".arc file: SQLite")]
    AUDIO["daw-audio: compiler, engine, backends"] --> DSP
    AUDIO --> PLUGIN["daw-plugin-host: CLAP and VST3 scanner and host"]
    PLUGIN --> DSP
    PLUGIN --> VST["daw-vst3: VST3 host"]
    PLUGIN -.-> MODEL
    DSP["daw-dsp: processors"] --> MATH
    MODEL --> MATH
    AUDIO --> MATH["daw-math"]
    GUI --> MATH
    MODEL["daw-model: plain data"]
    GUI -.-> MODEL
    CLI -.-> MODEL
    CORE -.-> MODEL
    AUDIO -.-> MODEL
    DSP -.-> MODEL
```

Four rules hold the design together:

1. **One source of truth.** `daw-core::Session` owns the canonical `ProjectState`. Front ends never change it directly. They send `EditCommand`s and read the result.
2. **Commands go down, telemetry comes up.** Front ends send `EditCommand` (undoable edits) and `RuntimeAction` (transport and engine control). They read back plain `daw-model` telemetry. No engine type reaches a front end.
3. **The audio thread never allocates, frees, locks or blocks.** All memory work happens on the control thread. Lock-free queues (`rtrb`), triple buffers and atomics connect the two threads.
4. **The GUI and the CLI are equal.** Every GUI edit is built from the same `EditCommand`s that `arc` subcommands map to. Anything the GUI can do to a project, a script can do too.

---

## 2. Crates (layers)

All crates live in `crates/`. The workspace is defined in `Cargo.toml`. The allowed dependencies are enforced by a test, `crates/daw-cli/tests/workspace_layers.rs`.

| Layer | Crate | Kind | May depend on | Role |
| --- | --- | --- | --- | --- |
| Front end | `daw-gui` | bin `arc-studio` + lib | core, model, math | iced window, view state, input, dialogs |
| Front end | `daw-cli` | bin `arc` | core, model | clap subcommands, JSON batch scripts, render, play |
| Application | `daw-core` | lib | audio, model | Session, undo/redo, project file, lock, autosave, import, integrity, peaks, the bundled and the user's sound libraries |
| Engine | `daw-audio` | lib | plugin-host, dsp, model, math | decode, resample, graph compile, live engine, offline render, streaming, meters, FFT |
| Plugins | `daw-plugin-host` | lib | dsp, model, vst3 (plus `clack`) | Finds CLAP and VST3 plugins, scans them in child processes, keeps the catalog, runs CLAP and VST3 instances and shows their windows. What speaks CLAP is in `src/clap/`, what speaks VST3 in `src/vst3/`; the two meet in the `Module`, `Backend` and `Processor` enums of `src/format/`, and the rest reaches a plugin through those. The other folders are `scan/` (catalog and scanner child), `host/` (`daw-plugin-main`) and `rack/` (one session's plugins). A test in `workspace_layers.rs` checks this. `daw-audio` re-exports what `daw-core` needs |
| Plugins | `daw-vst3` | lib | none (plus `vst3`) | A safe VST3 host that knows nothing about Arc: loads a library once, creates, describes, activates and closes an instance, processes audio through a `Send` half that never allocates, locks or waits, saves and loads state as `.vstpreset` files, keeps controller and processor in step, maps MIDI controllers, and carries the plugin's messages and requests from any thread to the main thread. Only `daw-plugin-host` may use it |
| Test only | `daw-clap-test-plugin` | lib + cdylib | none | Two CLAP plugins (a gain with a delay and a sine synth) with faults on request, for the tests |
| Test only | `daw-vst3-test-plugin` | lib + cdylib | none | A VST3 library whose classes misbehave in chosen ways and record the calls they get |
| Test only | `daw-test-plugins` | lib | model, the two test plugins | The test plugins of each format, so that one test runs for both |
| DSP | `daw-dsp` | lib | model, math | `AudioProcessor` trait, Gain, Parametric EQ, Basic Synth and Drum Kit |
| Foundation | `daw-math` | lib | none | dB/gain, pan law, biquad coefficients and response |
| Foundation | `daw-model` | lib | math (plus `imbl`, `serde`) | IDs, musical time, `ProjectState`, commands, params, telemetry |

`unsafe` is forbidden across the workspace, with these exceptions: `crates/daw-audio/src/denormals.rs` turns on flush-to-zero, `crates/daw-audio/src/device/realtime.rs` sets the audio threads' priority and deals with the CPU limit of realtime threads on Linux, and in `crates/daw-plugin-host/src/`, `clap/loader.rs` loads a plugin library, `clap/gui.rs` hands a plugin the native window to draw in, `blame.rs` maps the file of running plugins, `platform/linux.rs` waits on file descriptors that plugins own, and `platform/windows.rs` makes Windows calls. In `crates/daw-vst3/src/`, every module that talks COM or loads a library opts out, with the safety argument at each block. (`daw-clap-test-plugin` needs it only to export its CLAP entry; `daw-vst3-test-plugin` is COM throughout.)

---

## 3. Core entities and where they live

### 3.1 Project data (`daw-model`)

`ProjectState` (`crates/daw-model/src/project.rs`) is normalized. It holds flat registries keyed by typed ID, and entities refer to each other only by ID. The registries are `imbl::OrdMap` persistent maps, so an undo snapshot shares memory with the live state instead of copying it.

| Entity | Meaning | File |
| --- | --- | --- |
| `Asset` | An audio file stored inside the project file | `project.rs` |
| `Clip` | What a placement plays, one of three kinds: `Audio` (a trimmed, gain-adjusted view of one asset), `Midi` (notes and controller points) or `Empty` (a silent placeholder) | `project.rs` |
| `MidiClip`, `MidiPart`, `PartNumber`, `MidiNote`, `MidiController` | MIDI contents, in ticks from the clip's start, held in numbered parts, one per instrument. A part is stored only while it holds something. Notes have IDs unique across the clip; a controller point is identified by part, tick, channel and controller. `ProjectState::parts_played` says which parts a track's instruments play (see Containers below). The GUI edits the part of the instrument chosen in the piano roll's list, and the CLI any part | `midi.rs` |
| `Placement` | A clip placed on a track at a tick, on its main row or on one of its sub-tracks. Its offset into the clip is in samples, or in ticks for MIDI | `project.rs` |
| `SubTrack` | An extra row of clips under a track, with a name, mute, solo and volume. `ProjectState::sub_tracks` is the registry, and `Track::sub_tracks` the order. Every row plays through the track's devices (see Sub-tracks below) | `project.rs` |
| `Track` / `MasterTrack` | Mixer channel: gain, pan, mute, solo, output, device chain. A `Track` also has a `TrackKind`, fixed when it is added (see below) | `project.rs` |
| `Group`, `LayoutItem`, `MixerChannel` | A group of tracks with its own gain, pan, mute, solo, output and effects. `ProjectState::groups` is the registry, `Group::tracks` the order inside one, and `ProjectState::layout` the top level, as tracks and groups. `MixerChannel` is a track or a group: what sends and feeds a bus (see Groups below) | `project.rs` |
| `DeviceInstance` / `DeviceKind` | A device in a chain: a `StockDevice` (Basic Synth, Drum Kit, Gain, Parametric EQ), an `ExternalDevice`, a third-party plugin, or a `Container`. A Drum Kit maps notes to pads (`Pad`: name, 1 to 8 velocity layers (`PadLayer`: asset, file, first velocity), gain, pan, tune, choke, start, length, decay, gate). `DeviceCategory` says generator or effect. An installed plugin (`PluginInfo`) has a `PluginRole`, which can also be both; the place it is added to picks the category | `device.rs`, `plugin.rs` |
| `Container`, `Chain` | A device holding chains side by side, as an instrument or an effect. `ProjectState::chains` is the registry of chains, each with a name, gain, pan, mute, solo, its devices and, in a track's own instrument container, the part it plays. `DeviceTarget::Chain` names one, so `DeviceInsert`, `DeviceRemove` and `DeviceMove` work inside it (see below) | `device.rs` |
| `ExternalDevice`, `ExternalParam`, `PluginStateRef` | A plugin in a project: its ID and name, the hash of the state it starts from, and every parameter that was edited or pinned, with its range, so it can be edited while the plugin is missing | `device.rs` |
| `RoutingGraph` (`SendEdge`, `SidechainEdge`) | Sends and sidechains. A `SidechainEdge` feeds one side input of a plugin (`to_device`, `port`: its index among the plugin's audio inputs, the main one included) from a `SidechainSource` (a track, a group or a chain), before or after the source's fader | `project.rs` |
| `TempoMap`, `TimeSignatureMap`, `Tick` | Musical time at 960 PPQN; tick to sample conversion | `time.rs` |
| `AssetId`, `ClipId`, `PlacementId`, `TrackId`, `GroupId`, `DeviceId`, `ChainId`, `SubTrackId`, `NoteId` | Typed IDs from one shared counter | `id.rs` |
| `ParamId`, `ParamSpec`, `get_param` / `set_param` | Addressing and validating device params (all `f64`, as in CLAP). A Drum Kit pad's is `drum.<note>.<name>`, and only filled pads have any. A plugin parameter is `plugin.<id>` in every format, checked by `ExternalDevice::set_param`; a stepped one takes only multiples of its `step` | `params.rs` |
| `EditCommand` | Undoable edits (track, group, sub-track, clip, MIDI note and controller, placement, device, container and chain, routing including `RoutingSetSidechain` and `RoutingRemoveSidechain`, tempo) | `command.rs` |
| `RuntimeAction` | Transport, loop, render, start/stop audio, note audition, held keys. Never undoable | `command.rs` |
| `Telemetry`, `AudioEvent`, `AudioOutputSettings` | What front ends read back from the engine | `telemetry.rs` |

**Track types.** Every track is an audio track (the default) or an instrument track, and no command changes it. `integrity` enforces the rules on load and after every edit, failing with `CoreError::WrongTrackKind`, so the GUI, the CLI and scripts agree:

- Audio clips only on audio tracks and MIDI clips only on instrument tracks (`TrackKind::accepts`). Empty clips go on either.
- An instrument track has exactly one generator, first in its chain. Audio tracks and the master take only effects (`CoreError::InvalidChain`). Adding an instrument track creates the generator, and `GeneratorReplace` is the only way to change it.
- An instrument track has no input, and nothing outputs or sends to it. So a bus is always an audio track.

**Groups.** `GroupAdd`, `GroupRemove`, `GroupMove`, `GroupRename`, `GroupSetMixer` and `GroupSetOutput` edit them, and `TrackMove` takes the `group` the track goes into (none for the top level). Every track is listed exactly once, in `layout` or in one group, and every group once in `layout`; groups do not nest. `tracks_in_order()` is the order front ends show. A new group goes above its first track, below that track's old group, and at the bottom when it has none. `GroupRemove` leaves its tracks where the group was; removing a track never fails. A track's default output is `parent`: its group, else the master (`output_of`). A group outputs to the master (`parent`) or a bus, can send to buses, and holds effects only (`DeviceTarget::Group`, `group:<id>`). Membership counts as a connection from the track to the group in the loop check, so a bus may be in a group only when the group does not feed it (`CoreError::GroupLoop` names both).

**Sub-tracks.** `SubTrackAdd`, `SubTrackRemove`, `SubTrackMove`, `SubTrackRename` and `SubTrackSetMixer` edit them; removing one removes its placements and keeps the clips. The placement commands take an optional `sub_track`, which has to be a row of the track (`CoreError::SubTrackNotOnTrack`). `PlacementMove` keeps the row when it names neither a track nor a sub-track. A sub-track added without a name is "Sub-track N", with the lowest N no row of its track has. A recorded take goes to the main row and cuts nothing on the others. `ProjectState::rows_playing` is the one rule for which rows are heard: with no solo, the main row and every unmuted sub-track; with a solo, only the soloed sub-tracks that are not muted. The track's own mute and solo are separate. A row's volume sits on top of the track's; only an audio track's rows have one (an instrument track's rows share one instrument, and the edit is refused with `CoreError::WrongTrackKind`). `arc sub-track` sends the same edits and `--sub-track` places clips on a row. `overlaps::apply_overlap_spread` turns a planned spread into commands for both front ends. `arc sub-track spread` sends it as one transaction and saves once, so it happens whole or not at all.

The Arrange view draws them from one list of rows, `ArrangeRows` in `daw-gui/src/arrange_rows.rs`: in layout order, each track's row, then its sub-tracks unless it is folded, when its own row takes their clips as thin strips. A group has a header row above its tracks; a folded group is that row alone, with a strip for every lane inside. Headers, drawing, hit testing, dragging, dropping and scrolling all read that list. A `Lane` (track and optional sub-track) names where a placement goes. Folding and the selected sub-track are view state and are not saved. The selected sub-track's row animates to a track's height (`ArrangeRows::grown`), where an audio track's row shows its volume slider; rows do not move while a press on the timeline is held, so a dragged clip cannot slide into another lane. A folded track has no selected sub-track, so Delete cannot remove a hidden row. A group dragged back to where it began returns each clip to its own row. `overlaps::spread_overlaps` in `daw-core` plans **Move Overlapping Clips to Sub-Tracks**, which the GUI applies in one undo step. A clip in a folded group is on no row that holds clips, so a drag with one moves the selection in time only.

**Selection and header drags.** Several selected tracks and a selected group are view state (`groups.rs`). With several, Delete, mute, solo and the menu items for one track are off, so that nothing acts on tracks the user cannot see acted on. Folding a group that holds the selected track selects the group. `track_drag.rs` turns the pointer's height into a place in the layout or in a group; nothing is edited until the release, which sends `TrackMove` and `GroupMove` as one undo step. A join that would form a loop is asked of `can_join_group`, the check the edit itself makes, and then nothing moves.

**Group strips.** The Mixer (`dock/mixer.rs`) walks `layout`. A folded group is its strip over up to three cards in its tracks' colors, the same cards a track with several chains has; unfolded, one frame holds it and its tracks' strips. Strips unfold apart from the Arrange view's folding (`ViewState::unfolded_strips`). A press on a group strip opens its effects in the Devices tab. The chains of a container on a group have no strips of their own.

**From the command line.** `arc group add|remove|move|rename|mixer|output` makes the group commands, `arc track move --group` puts a track in a group, and `arc send` and `arc device insert` take `group:<id>`.

**Containers.** `ContainerAdd` makes an effect container with one empty chain. `DeviceWrap` puts neighbouring devices in a new one, which is an instrument container when the instrument is among them; on an instrument track its first chain gets part 1. `ChainAdd`, `ChainRemove`, `ChainMove`, `ChainRename`, `ChainSetMixer` and `ChainSetPart` edit the chains. `DeviceInsert` and `GeneratorReplace` refuse a container, and an instrument container cannot be replaced or, on its track, removed or wrapped again. A new chain's part is one past the highest that the container's chains or the track's clips use. A chain that holds an instrument has that instrument's name: `ChainRename` renames both, and after every command `edit::execute` copies the device's name to the chain. A project saved with two different names is settled as it is read (`settle_instrument_names`): a device still named by its default takes the chain's name, and otherwise the chain takes the device's.

**Moving parts.** `MidiPartMove` moves a part's notes (keeping their IDs) and controllers into another part, where the moved controller wins a clash, and `MidiPartClear` removes a part. Both take an optional track: with one, a clip that other tracks also use is copied for that track first (`edit/clip.rs::clip_for_track`), and the copy's ID is returned. A transaction that only used up IDs, such as a drag taken back, records no undo step (`session/history.rs`).

`DeviceMove` with a `target` takes an effect or an effect container to another chain, a track or the master. An instrument stays where it is: `GeneratorReplace` swaps it, on a track or in a chain (`target`). `ContainerUnwrap` puts the devices of a container's only chain where the container was, and the chain's mixer settings go away. The devices of a bypassed container come out bypassed. On a track, the part of an instrument's chain swaps with part 1 in the track's MIDI clips, because a plain instrument plays part 1; a clip that is also on another track is copied first. When the chain starts with an instrument container, its chains get part 1. `arc` warns when the unwrap drops a volume, pan or mute that was not at its default.

`integrity` walks down from every track, group and the master and checks that:

- each device is in one chain, and each chain in one container;
- containers are at most 8 deep (`MAX_CONTAINER_DEPTH`) and each has a chain;
- every chain of an instrument container starts with its one instrument, and an effect container holds only effects;
- exactly the chains of a track's own instrument container have a part.

`ProjectState::parts_played` is the one rule for who plays what: part 1 for a plain instrument, the parts of the chains for an instrument container, nothing for an audio track. The engine, the CLI and the GUI all use it. The piano roll and the typing keyboard take the part of the instrument chosen in the piano roll's list (the first one until another is chosen); the Drum Kit card plays the part of its own kit (`part_of_device`), and `.mid` import the chosen instrument's. Notes in a part that nothing plays are kept and silent (`ProjectState::parts_not_played`); the instrument list shows them as **No instrument** rows. After an edit or a batch script, `arc` warns about notes that became silent, and `inspect` marks their placements. Section 4.4 says how containers sound.

The schema is 18. Formats 12 (0.1.0 and 0.1.1), 13 (0.2.0), 14 (up to 0.2.2), 15 (the last without groups), 16 (the last without sub-track volume) and 17 (the last without sidechains) are converted when they are read: saved projects, autosaves and read-only opening. Older and newer formats are refused with `CoreError::UnsupportedSchema` before parsing.

`daw-core/src/project/convert.rs` holds one step per older format, each a function on the parsed JSON. To raise `SCHEMA_VERSION`, add a step to `STEPS` (the array length checks that none is missing) and a sample project of the previous format in `tests/fixtures/`, with a test in `tests/older_projects.rs`. Before the first write to an older file, `project/file.rs` copies it beside itself as `<name> (format <old>).arc`; if the copy fails, nothing is written (`CoreError::KeepOriginal`).

### 3.2 Application layer (`daw-core`)

| Entity | Role | File |
| --- | --- | --- |
| `Session` | Owns `ProjectState`, the undo/redo stacks (200 snapshots), transactions, the dirty flag, the lock and an optional engine | `crates/daw-core/src/session/` (`History` in `history.rs`) |
| `edit::execute` | Pure state change for one `EditCommand` | `edit/` |
| `lost_connections` / `Session::lost_connections` | The sidechains, outputs and sends that an edit would take from things that stay, found by comparing the states before and after, so that no list of removing commands can fall out of date. Front ends ask before they remove; `arc` refuses without `--force` | `integrity/lost.rs` |
| `integrity::check` / `check_changes` | Validates a project on load (untrusted JSON) and after every edit | `integrity/` |
| `routing_targets` / `bus_sources` / `sends_from` | Which tracks a track may output or send to without a circle, which tracks and groups feed a bus, and the sends a track or group has. The GUI menus and inspector offer only these, and the project check agrees with them. Deleting a bus puts the tracks and groups that output to it back on `parent` | `integrity/routing.rs`, `edit/` |
| `ProjectFile` | The `.arc` SQLite file: tables `project` (JSON), `assets` (blobs + sha256), `plugin_states` (blobs by sha256), `history` (saves and autosaves) | `project/file.rs` |
| `ProjectLock` | Stops two processes editing one file. Lives in the user data folder, named by a hash of the path | `project/lock.rs`, `app_dirs.rs` |
| `PluginStateStore` | The plugin state blobs a session has seen, by hash. Kept until the session ends, so undo can bring any of them back | `plugins/states.rs` |
| `import::import_asset` | Copies an audio file into the project file as an `Asset` | `media/import.rs` |
| `EngineHandle` | Wraps the `daw-audio` controller and `AssetCache`. Loads audio from the project file and syncs the engine | `engine/mod.rs` |
| `render_mixdown` | Offline export to a 32-bit float WAV | `engine/render.rs` |
| `midi_file`, `export_midi` | Reads a `.mid` file into one part of a new MIDI clip (the `MidiImport` edit, all its tracks merged) and writes a clip back out with one track per part, after a tempo track when there are two or more. Those tracks are named after the instruments of the track asked for, or of the first track the clip is on; "Part N" when none plays the part | `media/midi_file.rs` |
| `library_dir`, `scan_library`, `load_sample` | The bundled sounds, plain folders `<kit>/<category>/<sound>`. Looked for in `ARC_LIBRARY`, `<program>/library`, `<program>/../share/arc/library`, and in debug builds the repo's `library/`. A sound over 30 s is refused | `library/scan.rs`, `library/sample.rs` |
| `user_library_dir`, `scan_user_library`, `create_folder`, `add_to_library` | The user's own sounds, in `<data dir>/arc/library`: folders to any depth, empty ones kept, links and hidden entries skipped. Adding copies audio and folders of it, never moves or overwrites (a taken name gets a number), and refuses a folder that holds the library | `library/scan.rs`, `library/user.rs` |
| `drum_kit_commands` | The edits that put a kit folder on a Drum Kit, laid out by its `kit.json` (or in browser order from note 36, with files that differ only by soft, medium or hard as one pad's layers, grouped by `sound_groups`), after checking every file (`check_kit` does only that), and name the device after the folder unless the user named it. Apply them as one transaction | `library/kit.rs` |
| `Session::preview_sample` / `stop_preview` | Plays a library sound outside the song. Not a `RuntimeAction`: it is never scripted | `session/transport.rs` |
| `waveform_peaks_cached` | Min/max peaks at five zoom levels, cached on disk | `media/peaks.rs` |
| `audio_hosts` / `audio_devices` | Lists sound cards for front ends | `engine/devices.rs` |
| `scan_plugins`, `plugin_catalog`, `catalog_plugin`, `inspect_plugin` | Installed CLAP and VST3 plugins, each known by its `PluginFormat` and ID. Decides where the catalog (`plugin_cache.json`, local data folder) and the extra folders (`plugins.json`, config folder) live | `plugins/mod.rs` |

### 3.3 Engine (`daw-audio`)

| Entity | Role | File |
| --- | --- | --- |
| `PluginInfo`, `PluginCatalog` (`daw-model`), `scan`, `find_bundles` (`daw-plugin-host`) | What the scanner found, and the scanner itself | `daw-model/src/plugin.rs`, `daw-plugin-host/src/` |
| `decode_bytes`, `resample` | Decode with symphonia (wav/flac/ogg/mp3), resample with rubato to the project rate | `media/decode.rs`, `media/resample.rs` |
| `AssetCache` | Decoded audio per asset: in RAM (`RamSource`) or streamed (`StreamSource` / `FileSource`) | `media/assets.rs` |
| `AudioSource` | Trait the graph reads clip audio through | `media/source.rs` |
| `DecodedFile` | `.apld` cache file of raw stereo f32 at the project rate | `media/decoded_file.rs` |
| `StreamSource`, `FileSource` | Chunked disk-backed sources for live and offline playback | `media/stream.rs` |
| `Prefetcher` | `daw-prefetch` thread that loads chunks ahead of the playhead. Counts chunks it could not read | `media/prefetch.rs` |
| `Worker` | A named background thread with a message channel, joined on drop. Runs the prefetcher and the analyser | `worker.rs` |
| `compile`, `plan_swap` | `ProjectState` to `Graph`, reusing processors that did not change | `compile.rs`, `compile/` |
| `Mirror` | The control thread's picture of which device sits in which pool slot | `compile/mirror.rs` |
| `plan_delays` / `PdcPlan` | Plugin delay compensation per edge | `compile/pdc.rs` |
| `Graph` = `ProcessorPool` + `Schedule` | Device processors in pool slots, plus the ordered nodes, clips, faders, delays and meters. `compile/pieces.rs` splits tracks into nodes at their containers (4.4) | `graph.rs`, `graph/pool.rs`, `graph/schedule.rs` |
| `SwapPacket`, rendering | Applying a swap, and what each node does with a block | `graph/swap.rs`, `graph/render.rs` |
| `MidiSchedule`, `MidiPlayer` | What a track's MIDI clips play, built at compile time, and the per-device state that sends it and tracks sounding notes (at most 512 holders, in lists allocated up front) | `graph/midi/` |
| `AudioEngine` | Audio-thread half. `fill()` is the whole callback | `engine/audio.rs` |
| `EngineController` | Control-thread half. Compiles, sends commands, collects garbage and status. Its state is split by job: `Committed` and `PluginNodes` (`sync.rs`), `TransportQueue` (`transport.rs`), `DiskStreaming` (`streaming.rs`), `Spectra` (`spectrum.rs`) | `engine/controller.rs`, `engine/controller/` |
| `AssetCache` pads | The sounds of Drum Kit pads: interleaved stereo at the project rate, always in RAM. `compile/slots.rs` builds each `DrumKitProcessor` with them and keeps it while every pad's layers are unchanged | `media/assets.rs`, `compile/slots.rs` |
| `Recorder`, `TakeSpec` | The `daw-recorder` thread: empties the capture ring into one 24-bit WAV per armed track, flushed about once a second | `engine/recorder.rs` |
| `Watchdog` | Takes the realtime priority away from a callback that runs too long (4.4) | `device/watchdog.rs` |
| `PreviewPlayer` | One library sound at a time, faded over 5 ms when replaced or stopped | `engine/preview.rs` |
| `engine_pair` | Builds both halves and the queues and counters between them | `engine.rs` |
| `MeterBank` / `PeakMeter` | Atomic peak-hold meters | `meter.rs` |
| `Analyser` | Low-rate FFT thread for the EQ spectrum | `engine/analysis.rs` |
| `CpalBackend`, `LiveStream` | Opens the sound card. The input stream runs only while a track has an input (`EngineHandle` in `daw-core` tells it), so the microphone is otherwise free | `device/backend.rs`, `device/backend/` |
| `EngineInput`, `InputPort` | The rings between the input callback and the audio callback. A sound card input primes on every start and resume: silence until it holds a cushion of at least one input packet | `engine/input.rs`, `engine/input/` |
| `OutputResampler` | Project rate to device rate, in real time | `engine/output_resampler.rs` |
| `AudioStatusEvent` | What the audio threads report to the control thread | `status.rs` |
| `render`, `write_wav` | Offline render. Also used as the engine's test backend | `offline.rs` |

The folders depend one way: `device` → `engine` → `compile` → `graph` → `media`. `error.rs`, `status.rs`, `meter.rs`, `worker.rs` and `denormals.rs` sit at the top level and any folder may use them. `device` is the sound card, `engine` the live engine's two halves, `compile` runs on the control thread and `graph` on the audio thread.

### 3.4 DSP (`daw-dsp`) and math (`daw-math`)

- `AudioProcessor` trait, `ProcessContext`, `AudioBuffers`: `crates/daw-dsp/src/process.rs`
- `create_processor(&StockDevice, tap)` builds the right processor: `crates/daw-dsp/src/devices.rs`
- `GainProcessor` (`devices/gain.rs`), `EqProcessor` with eight biquad bands (`devices/eq.rs`)
- `SynthProcessor` (`devices/synth.rs`, `devices/synth/`): the Basic Synth. 16 voices in a fixed array, each with two PolyBLEP/PolyBLAMP oscillators (`oscillator.rs`), a state-variable low-pass (`filter.rs`), and amp and filter envelopes (`envelope.rs`, `voice.rs`). It adds to its input, handles CC 64, 120 and 123, and updates pitch and filter every 32 frames counted from the note's start, so block size does not change the output
- `DrumKitProcessor` (`devices/drum_kit.rs`): the Drum Kit. A note's velocity picks the pad's layer, which plays from the pad's start for its length, faded by its decay; only a gated pad heeds the note's end. A layered pad's level follows velocity linearly, a single sound its square. 40 voices, at most 32 sounding; a choked or stolen voice and CC 120 fade over 4 ms. `create_processor` builds one without audio, so the engine calls `DrumKitProcessor::new`. A Drum Kit track's `MidiSchedule` does not restart a note the playhead lands in
- `AudioProcessor::tail_samples` says how long a processor sounds on after its input ends. `Graph::render_length_samples` adds the longest tail to an offline render
- `Ramp` for click-free changes (`ramp.rs`), `EventBuffer` for sample-accurate events: parameter changes, note on/off and MIDI CC (`event.rs`). Every note-on carries a `PlayedNoteId`, and its note-off repeats it. A processor gets its track's MIDI when `AudioProcessor::receives_midi` says so. Of the stock devices only the Basic Synth and the Drum Kit do
- `daw-math` (`crates/daw-math/src/lib.rs`): `db_to_gain`, `pan_gains` (constant power), `BiquadCoeffs`. The GUI uses the same math to draw the EQ curve.

### 3.5 Front ends

**GUI (`crates/daw-gui/src`)**

| Area | Files |
| --- | --- |
| Entry point and app loop (`App`, `Message`, `update`, `view`, `subscription`) | `main.rs`, `app.rs`, `nvidia_egl.rs` (restarts the app on Zink where NVIDIA's EGL would make a plugin's window abort it) |
| Edit path, gestures, undo grouping | `edit/`, `commands.rs`, `media/import.rs`, `save.rs` |
| Arrange view: tracks, timeline canvas, ruler, playhead | `arrange.rs`, `arrange_rows.rs` (the list of rows), `groups.rs` (track selection, group folding, menus, grouping and deleting), `track_drag.rs` (dragging track and group headers), `sub_tracks.rs` (fold, select, menus, spread, mute all, delete and its Undo), `tracks.rs`, `timeline.rs` (input), `timeline/draw.rs` (painting), `timeline_hit.rs`, `timeline_math.rs`, `track_style.rs`, `wheel.rs` (wheel handling shared with the piano roll) |
| Top bars | `menu_bar.rs` (also the add-track menu a right-click in the header column opens), `menus.rs` (menus as data), `toolbar.rs`, `control_bar.rs` |
| Inspector | `inspector.rs` |
| Library panel: search, category chips, the kit tree and below it the user's **My Library** (new folder; add files or folders through the system pickers or by dropping them on the window, which winit does not report on Wayland; copies run off the UI thread), preview footer, its arrow keys while it was the last thing used, and the resize handle on its right edge (limits in `layout.rs`, width saved on release) | `browser.rs` |
| Dragging out of the library: a row arms on press and drags past 4 px; it drops on a Drum Kit pad (sound, kit or a folder of the user's), its layer list (sound, as one more layer), its card (kit) or the timeline: a sound on an audio lane or below the tracks (snapped, Alt off), a kit below the tracks. `App::timeline_drop` decides once, for both `timeline/draw.rs` and the release. Targets report enter and leave, the timeline the pointer; rows are `mouse_area`s, since a button reports no press. A filled pad is dragged the same way, onto another to swap them | `library_drag.rs` |
| Dock: Devices, Editor and Mixer tabs | `dock/mod.rs`, `dock/actions.rs`, `dock/device_card.rs`, `dock/container_card.rs` (what the views of a container read about its chains), `dock/instrument_rack.rs` (a container's chains as rows with their mixers, or a rack as mixer strips, with the footer that collapses it or adds a chain), `dock/rack_list.rs` (a collapsed rack: its instruments with their effects as chips), `dock/split_view.rs` (an effect container as a signal split), `dock/chain_list.rs` (a collapsed effect container: its chains with their effects in signal order), `dock/row_layout.rs` (where each card, open chain's frame and "Add effects" strip sits in the row, and where a dragged card would land; the row ends at an open instrument rack, so the track's later effects and the add card show only while it is folded), `dock/gain_card.rs`, `dock/synth_card.rs`, `dock/drum_card.rs` (the Drum Kit's pads, the selected pad's Sound and Layers tabs, stepping through library sounds, and kit loading), `dock/eq_card.rs`, `dock/eq_canvas.rs`, `dock/editor*.rs`, `dock/piano_roll.rs` (view and input), `dock/piano_roll/actions.rs` (edits and audition), `dock/piano_roll/draw.rs`, `dock/piano_roll/instruments.rs` (the instrument list and its actions), `context_menu.rs` (the menu at the pointer), `arrivals.rs` (the notice about clips that arrived with silent parts), `dock/mixer.rs`, `dock/add_card.rs` (the card that ends the row, for adding an effect or a container), `widgets/rack_icon.rs`, `dock/param_dial.rs`, `dock/generator_picker.rs` (the pop-up that changes or adds an instrument), `instruments.rs` (the searchable list of built-in and plugin instruments that it shares with "Add a track"), `dock/pan_layer.rs` (middle-button panning of the card row, the wheel scrolling it sideways between cards, right-click for a card's menu and Shift+click for a range of effects) |
| Dialogs: new project, add a track, audio track needed (audio import with an instrument track selected), unsaved, recover, export, audio output, plugin crash notices, and About (with the app and VST logos, the trademark line and the sample credits). Enter presses the open card's primary button | `dialogs/*.rs` |
| System file pickers: owned by the app window, one at a time. Answers arrive as `Message::FileDialogClosed` | `file_dialog.rs` |
| Widgets: fader, knob, meter, dropdown, effect slot | `widgets/*.rs`; `widgets/gesture.rs` is the drag, shift-fine and double-click gesture fader and knob share; `widgets/waveform.rs` draws the peaks of a sound in the library panel and on a Drum Kit pad |
| Look and sizes | `theme.rs`, `layout.rs`, `assets/` (fonts, icons, and the app icon; `packaging/linux/app.png` is the same logo) |
| Pure helpers, tested without a window | `arrange_rows.rs`, `eq_math.rs`, `meter_ballistics.rs`, `timeline_math.rs`, `timeline_hit.rs`, `piano_roll_math.rs`, `dock/editor_math.rs` |
| Preferences between runs: the audio output (`audio.json`), and the dock height, the library panel, its width and its preview switch and volume (`view.json`) | `prefs.rs` |

**CLI (`crates/daw-cli/src`)**

| Command | File |
| --- | --- |
| clap definitions. Each edit subcommand maps to one `EditCommand` | `commands.rs` |
| `new`, `inspect`, `render`, `recover`, edits | `main.rs`, `inspect.rs` |
| `plugin scan`, `list`, `inspect`. Need no project | `plugin.rs` |
| `library list`. Needs no project | `library/kit.rs` |
| `device params`, `device kit load` and `device state export`/`import` | `device.rs` |
| The warning about notes that no instrument plays | `parts.rs` |
| `batch`: JSON script with `$alias` IDs, saved once at the end | `batch.rs` |
| `play`, `devices`: hear a project through the sound card | `play.rs` |

The project comes from `--project <file.arc>` or the `ARC_PROJECT` environment variable.

---

## 4. End-to-end pipelines

### 4.1 Opening a project

```mermaid
sequenceDiagram
    participant FE as GUI or CLI
    participant S as Session
    participant L as ProjectLock
    participant F as ProjectFile
    participant I as integrity
    FE->>S: Session::open(path)
    S->>L: take the lock (reports a crashed previous session)
    S->>F: open SQLite, read the project JSON
    F-->>S: ProjectState
    S->>I: check(state)
    S-->>FE: Session + OpenReport (crash flag, newer autosave)
    FE->>S: optional recover(autosave)
```

### 4.2 Scanning for plugins

Opening a plugin file runs its code, so a broken one could take Arc down. The scanner is therefore Arc run again: both `main()`s call `run_internal_plugin_scan` first, which handles the hidden `--internal-plugin-scan <bundle> <result file>` arguments and exits. The extension of the bundle, a `.clap` file or a `.vst3` file or folder, picks the loader and reader. The folder of a VST3 bundle is not searched further, and the catalog keeps the time and size of the library inside it.

```mermaid
sequenceDiagram
    participant CLI as arc plugin scan
    participant H as daw-plugin-host
    participant C as child process (arc)
    participant F as plugin_cache.json
    CLI->>H: scan_plugins(force)
    H->>F: read the last catalog
    loop each new or changed bundle
        H->>C: run with the bundle and a result file
        C-->>H: JSON in the result file
    end
    H->>F: write the catalog (temporary file, then rename)
```

New and changed bundles are read by up to 8 children at once (fewer on a machine with fewer cores); the catalog keeps the order the bundles were found in, which decides between two copies of a plugin.

The child appends one JSON line before it reads a plugin and one after, so the 30 s limit restarts with each plugin. After a crash or hang the parent keeps what was read and starts the child again with that plugin skipped; a bundle is blocked, until the file changes or the scan is forced, only when nothing can be read. The child runs in its own process group (a job object on Windows), which is killed after every scan, so processes a plugin started do not stay behind. On Linux it is not dumpable and dies with its parent. Each plugin's answers are cleaned: text is shortened and stripped of control characters, and parameters with unusable ranges are dropped.

A VST3 plugin takes its role from the sub-categories `Instrument` and `Fx`, and without either from its main buses. Its parameters run from 0 to 1. One that a MIDI controller is mapped to and that cannot be automated is marked hidden. `createView` is asked last, as a plugin may build its whole window to answer. The app and the CLI offer both formats. A plugin installed in both appears twice, CLAP first, so the instrument list, the effect browser and the card name each plugin's format.

### 4.3 An edit: from click to sound

```mermaid
sequenceDiagram
    participant G as GUI (iced update)
    participant S as Session
    participant E as edit and integrity
    participant H as EngineHandle / EngineController
    participant A as AudioEngine (audio thread)
    G->>S: apply(EditCommand), or begin_transaction / apply_live / commit_transaction for drags
    S->>S: import into the .arc file if ClipImport
    S->>E: execute, then check_changes(before, after)
    E-->>S: ok, or error (state rolled back)
    S->>S: push undo snapshot, mark dirty
    alt gain, pan or param change
        S->>H: SetParam / SetTrackMixer / SetChainMixer / SetMasterGain
    else structural change
        S->>H: sync(state): load new assets, compile, plan swap
        H->>H: compile reuses unchanged processors (Mirror)
    end
    H->>A: EngineCommand over rtrb queue
    A->>A: swap Schedule between blocks, carry fader ramps and delay lines
    A-->>H: retired packet over the garbage queue (freed on the control thread)
```

- Undo and redo replace the whole `ProjectState` with a snapshot. Then the engine resyncs.
- A plugin parameter the device does not hold yet is described by the plugin catalog; `Session` hands that to `execute`. It starts with no value, so the plugin's state still decides it. No edit loads a plugin.
- Renders, exports and live playback run plugins (4.9). Until a plugin's node is ready, and whenever it has none, the engine leaves the device out of its chain, so an effect passes audio through and a generator is silent.
- Live drags (`apply_live`) skip the check on each step. They are checked once at commit, and the engine rebuild waits until then.
- If a queue is full, the controller marks the engine for resync. `maintain()` resends the state later, so no update is lost.

### 4.4 The real-time audio callback

`AudioEngine::fill` in `crates/daw-audio/src/engine/audio.rs`, inside `assert_no_alloc` and with denormals off:

1. Drain the command queue: params, mixer values, transport, schedule swaps.
2. For each node of the `Schedule` in order (tracks, groups and buses with their chains, master last):
   - read clip audio from each `AudioSource` (RAM, or prefetched disk chunks),
   - run the device chain from the `ProcessorPool`,
   - apply PDC delay lines, the fader and pan, sends,
   - write peaks into the `MeterBank`.
3. Pass the master output through `OutputResampler` if the device rate differs.
4. Publish the transport position (triple buffer), the CPU load and xrun counters (atomics), and status events (`rtrb`).
5. EQ processors push samples into a tap ring for the FFT thread.

**Containers.** `compile/pieces.rs` splits a track, bus, chain or the master into several nodes at its containers, on the control thread. A track without one is a single node.

```
[devices before] ─┬→ [chain A] ─┬→ [devices after, fader] → output, sends
                  └→ [chain B] ─┘
```

- Clips and input enter at an owner's first node. Its fader, sends and output are on its last. `plan_delays` lines the chains up like any other connections, a muted one included.
- A `NodeKey` names a node by its owner (`NodeOwner`: track, group, chain or master) and the container it comes after. A swap matches the last node of an owner by owner, so its fader does not jump when a container is added at the end, and the others by key, which keeps their delay lines.
- A bypassed effect container is led around, and its latency leaves the plan. A bypassed instrument container is silent. The processors inside are kept either way.
- Mute and solo of chains count inside their container, on top of the track's.
- Each node gets notes from the parts of its place, and nodes with the same parts share one `MidiSchedule`. A track starts with every part its instruments play; a chain with a part of its own gets only that one, and any other chain gets what surrounds its container. So an effect in a chain hears that chain's notes, and one after the instrument container hears all that are played. Muted chains and a bypassed container count too.
- A chain's pan is 0 dB at the centre and +3 dB at the sides (`chain_pan_gains`), so wrapping a device changes no sample. A track's is -3 dB at the centre.
- Each chain has a meter after its fader. A container's is taken where its chains are added up, and is in the map of the device levels.

**Groups.** A group is one more channel, built on the control thread like a track with no clips: its effects, latency, fader, pan, sends and meter work the same. Its pan is the chain law (`chain_pan_gains`), so a group at its defaults changes no sample. `set_audibility` (`compile/mix.rs`) decides who is heard: a muted group silences only its own channel, so a member that outputs or sends elsewhere is still heard there. With any solo, a channel plays only if it is soloed or fed by a soloed one. A soloed group with no soloed track in it solos all its tracks. A group's fader changes go to the audio thread as `SetGroupMixer`, without a recompile.

**Sub-track rows.** `MidiSchedule::build` leaves out the placements of rows that do not play; the player then releases their notes and lifts their pedals as after any edit. Audio rows have a gain each (`RowGain`, on a track's first node), a 20 ms `Ramp` that rests at the row's volume, or at 0 when it is not heard, and that every region of the row follows from a copy. A swap glides each row from its old value, matching the node by its `NodeKey`. A ramp nobody hears is snapped to its target: on a reset, when a node's clips do not play, and on Play from stopped.

**Preview.** After step 3 the `PreviewPlayer` adds its sound to the output, so it is heard with the transport stopped and never reaches effects, meters, renders or recordings. The controller resamples it to the device rate and keeps a second `Arc` to it until the audio thread has let go, so the audio thread never frees it. `EngineHandle` drops the stream before the controller for the same reason.

**Realtime priority and CPU limit (Linux).** cpal's `realtime` feature is on for Windows only. On Linux it would get the priority from rtkit, which limits how long a realtime thread may compute without sleeping, for the whole process and for good: 200 ms hard. Wine inherits that limit and dies loading a Windows plugin. So `device/realtime.rs` sets the priority itself (`SCHED_RR` 10), with no limit, and only asks rtkit when the user may not do that. Where that is so, Wine may not either, so the limit does not touch it. If both fail, one warning is logged and playback goes on. PipeWire threads are promoted, and ALSA ones only on raw hardware (`hw:`), since other devices can spin or wait on a sound server. The audio thread only notes its own identity; the watchdog thread promotes it, because D-Bus blocks. For the rtkit case `realtime.rs` also ignores the soft limit's signal, and it takes a thread's priority away before its stream stops, because stopping can take longer than the hard limit.

**Slow callbacks.** A watchdog thread (`daw-audio/src/device/watchdog.rs`) takes the realtime priority away from a callback that has run for 100 ms, so a plugin that stalls gives a dropout instead of a killed process (rtkit) or a core lost to the rest of the system (no limit). A demoted thread is not promoted again. The session then stops playback, names the plugin and restarts the stream. A callback that has not returned after 5 s is given up: the stream is leaked, and the user is told to save and restart.

**MIDI.** Before a device that receives MIDI runs, its `MidiPlayer` adds the block's events to the device's `EventBuffer`. The player lives in the pool slot, so it survives swaps.

- When a block does not start where the last one ended (loop wrap, seek, return from mute or bypass), it releases every held note and hold pedal (CC 64, 66 and 69). Then it starts the notes that cover the new position and sends the latest value of each controller.
- After a swap without a jump, it releases only the notes that no longer cover the playhead.
- Stop and seek reset the processors at once. The note-offs come with the next block that runs, because a stopped graph does not process. Pause keeps notes held.
- A reset does not clear every plugin: some reverbs and delays carry on the next time the plugin runs. So a plugin's node reports `AudioProcessor::is_ringing` until its output has been below -60 dBFS for a second. After a reset with a ringing node, the engine sends the note-offs in one discarded block, then runs those plugins on silence (`AudioProcessor::drain`) for up to 60% of each callback, much faster than real time. It plays nothing and holds the position until they are quiet, or 3 s have passed.
- A drum hit is not started late: a Drum Kit gets no note that the playhead lands inside (`ChainEntry::one_shot`).
- A previewed or typed key names a part, and reaches the devices that get this part.
- A hold pedal that a clip leaves down is lifted where its placement ends.
- A MIDI clip loops in a placement longer than it: the clip's length is the loop length and `source_offset_ticks` the phase. `loop_passes` in `daw-model` gives the repeats (at most `MAX_LOOP_PASSES`) to the schedule, the arrange view and the piano roll, so they cannot disagree.
- Each note-on takes a new ID, and the stock devices and plugins end notes by it. Clip notes, previewed keys and typed keys are all holders of a key. How two on one key reach a device is its `NoteMode`:
  - **Layered**: each holder has its own ID and ends on its own. Stock instruments, CLAP plugins that report overlap support in `voice-info`, and any plugin the user turned on.
  - **Held**: one ID per key. A later holder strikes the key again (note-off and note-on on the same sample), holders starting together send one note-on at the highest velocity, and the note-off goes out when the last holder ends.
- The mode comes from what the plugin reported (`NoteSupport`) and the device's `overlapping_notes` setting. It is compiled into the swap, and a change releases what is held and starts it again, as after a jump. A CLAP plugin can change its answer while it runs; the rack passes that to the engine.
- The buffer keeps a place free for the release of every held note, so a note-off is never dropped. Other events that do not fit are counted and reported.

**Parts.** `dock/piano_roll/instruments.rs` turns `parts_played` into the rows of the instrument list, one per part. The GUI never puts two chains on one part; those of an old project or from `arc` share a row, which offers **Stop Layering**. The choice is view state, kept per track until the project closes (`PianoRollState::picks`), and checked against `parts_played` on each read, so undo and redo need no bookkeeping. `ShownClip` carries the chosen part and the notes to edit: that part's, or in **All** every played part merged, which note IDs allow because they are unique in a clip. The other parts are painted faintly, grey when nothing plays them, and each of those has a **No instrument** row that gives it an instrument, moves it or deletes it. Another clip of the track that plays at the same time as the edited one is **outlined** (`PianoRoll::is_outlined`, the one rule for drawing and clicks): all its notes are drawn as outlines under everything else, a plain click, erase or sweep passes over it, and Ctrl+click on an outline edits that clip. Dragging notes left of the grid puts them back and, over a row, moves or copies them there with `MidiNoteSet` or `MidiNoteAdd` in one undo step; the note and row menus do the same. `context_menu.rs` holds the one menu opened at the pointer: on rows, notes and device cards.

**Chains.** Which chain of a container is open, which containers are folded and which mixer strips are unfolded are view state (`ViewState::open_chains`, `folded_containers`, `unfolded_strips`). `App::open_chain` is the one answer to which chain is open, and `App::show_chain` opens a chain and everything around it, from the card, the inspector and a mixer strip alike. `ProjectState::chain_owner`, `container_of`, `track_of_device` and `part_of_device` find a device or chain however deep it is. The dock's target stays the track or master, never a chain. Each chain has its own meter (`MeterKey::Chain`). The Devices row also keeps whether an effect container shows as a split (`split_containers`), whether a rack shows as mixer strips (`mixer_containers`), and how far the "Add effects" strips of open chains and the hover of Collapse or Expand have animated (`effect_strips`, `fold_hover`). None of this is saved. Effects are added at the end of a chain only: from the strip that opens while the pointer is in a chain's frame, the add card, an empty chain's box or the Device menu, never between two cards. The GUI does not put an effect container inside another (`dock::takes_container`); `arc` can, and such projects open and sound as before.

**Arriving clips.** When a placement reaches a track that cannot play all its parts (a drag, Move to Track, the inspector's picker or Place on Selected Track), `arrivals.rs` keeps the placement and track IDs and shows a card over the timeline, worded afresh on each draw, that leaves the parts silent or moves them into one instrument. **Add Instrument…** (a card's menu, or a rack's button) wraps a plain instrument and its effects in a container and adds a chain, as one undo step. Clips in the Arrange view show the notes of every part.

**Audition.** The piano roll sends `RuntimeAction::AuditionNote` to hear one note on a track. It is state, not a queued event: each `MidiPlayer` holds the note that should sound and compares it with the one that does, before its clip's events. So a new note replaces the last, and a muted track plays nothing late. While stopped, the graph runs for the audition and for the release tail after it, then goes quiet; waking a silent graph resets it first, so paused notes stay silent. If the command queue is full, the controller keeps the latest request and sends it again, so a release is never lost.

While a plugin's window is open, the graph also runs while stopped (`AudioProcessor::wants_to_run`), so the window's own on-screen keyboard is heard. Waking a silent graph for it, or pausing with it open, resets the graph first.

**Typing keyboard.** With Transport > Typing Keyboard on, the computer keys play the instrument chosen in the piano roll, on the selected track. The GUI sends every held note as one `RuntimeAction::HoldKeys`, which shares the audition's slot. Keys typed in a plugin window never reach iced: on X11 the plugin thread reads XInput2 raw key events, keeps those typed while an editor has the focus, and reports them as `AudioEvent::PluginKey`, so they play the track that holds that plugin. Windows has no plugin-window capture yet, and played notes are not recorded.

**Sidechains.** `RoutingSetSidechain` gives a side input its one source, replacing the last. `integrity/sidechain.rs` refuses a loop, between tracks, groups and buses and between the chains of one track, and names the sidechain in the way. The master cannot be a source.

- `split_into_pieces` starts a new node at a device that receives a sidechain (`PieceStart::At`), whether or not its plugin has loaded, so pieces keep their names and delays while it does. A bypassed receiver is not split. The source connects to that node's side input (`NodeInput::Side`), and `plan_delays` lines the main and side signals up like any two connections.
- A connection can point from a later channel into an earlier one, so all pieces, across tracks, are ordered once by `sort_pieces`. It keeps the list order where it can, so a project without sidechains compiles as it did.
- Mute and solo now decide two things (`compile/mix.rs`). `heard` is whether a node's sound reaches the mix. `runs` is whether it is processed at all: it is heard, or a sidechain needs it. So a muted or soloed-out source still triggers, and `Output::carries` keeps what it sends out of everything else. A muted fader still silences a post-fader tap.
- Each receiving node holds one `SideBuffer` per connected port, allocated at compile time. The processor gets them in `AudioBuffers::side`, and an empty slice for every other device.
- A plugin's inputs are switched when it is activated, not while it processes. `PluginRack` compares the ports that have a source with the ones it activated with and restarts the plugin when they differ. That goes through `audio-ports-activation` in CLAP and `activateBus` in VST3. A side input without a source is off, or fed silence marked as constant when the plugin has no switch.
- The scan records each effect's side inputs, and an instrument's that has one, as `PluginInfo::side_inputs`. The field is optional, so a plugin list that an older version wrote still offers its plugins, and the next scan fills it in.
- `arc sidechain set` and `remove` send the two commands, `inspect` lists them under the receiver, and `plugin inspect` lists a plugin's side inputs.
- In the window, a plugin card's Sidechain row (`dock/sidechain_row.rs`) offers `sidechain_sources`, a source's mixer strip has an icon, and the inspector lists what a track or group and its chains feed.
- Everything the window removes goes through `App::request_removal` (`removal.rs`), which asks first when `lost_connections` names something. Do not send a removing `EditCommand` from anywhere else.

**Parameter changes** wait in the device's `EventBuffer` until the device runs, so a change made while it is bypassed, muted or stopped is not lost. Only the latest value of each parameter is kept.

### 4.5 Telemetry back to the screen

```mermaid
flowchart LR
    A["Audio thread"] -->|"atomic peaks, triple buffer, rtrb events"| C["EngineController"]
    FFT["Analyser thread"] -->|"triple buffer spectrum"| C
    C --> S["Session::telemetry / poll_audio"]
    S -->|"daw-model Telemetry, AudioEvent"| G["App::tick"]
    G --> M["meter ballistics, playhead, EQ spectrum, status line"]
```

The GUI ticks every frame while something moves (playing, meters falling). Otherwise it ticks every 250 ms (`App::subscription` in `app.rs`). Reading a peak meter resets it, so a short transient between two frames still shows.

### 4.6 Asset loading and disk streaming

```mermaid
flowchart TD
    IMP["import: file bytes into the assets table"] --> SYNC["EngineHandle::sync"]
    SYNC --> CACHE["AssetCache::update"]
    CACHE --> DEC["decode + resample to the project rate"]
    DEC -->|"under 32 MiB"| RAM["RamSource in RAM"]
    DEC -->|"32 MiB or more"| APLD[".apld cache file in the user cache folder"]
    APLD -->|live| STR["StreamSource: 24 chunks, filled by the daw-prefetch thread"]
    APLD -->|offline| FS["FileSource: blocking reads"]
```

- Play and seek wait until the first 0.5 s at the new position is loaded, or 500 ms have passed.
- A missing chunk plays as silence and raises `DiskTooSlow`.
- Above 2 GB of decoded audio in RAM, a warning is reported.

### 4.7 Saving, autosave and recovery

- **Save** (`Session::save` / `save_as`) writes the project JSON into the `project` table and adds a `save` row to `history`. The GUI keeps edits in memory until the user saves (`daw-gui/src/save.rs`). A save that fails opens a dialog with Try again and Save As. After the first write to an older project (3.1), the GUI shows a notice and the CLI prints where the original is.
- **Autosave** runs on a 30 s GUI timer and adds an `autosave` row. The last 10 rows of each kind are kept.
- **Plugin states**: a save or autosave writes, in the same transaction, the states the project names that the file lacks or holds damaged (at most 256 MB each). A save then deletes the states that neither the project nor any history row names. A missing or altered state does not stop a project from opening.
- **Captured states**: a save or export first asks every running plugin for its state and waits up to 5 s; an autosave writes what has already arrived and asks again for the next round. The written project names the captured state, while the project in memory keeps the one the device started from (4.9).
- **Recovery**: when a project opens with an autosave newer than its last save, `OpenReport.recovery` offers it. The GUI shows `dialogs/recover.rs`. The CLI has `arc recover [--discard]`.
- **Leftover takes**: while recording, the take folder holds `take.json`, naming the project and where the takes belong (`daw-core/src/session/leftovers.rs`). If the session ends without adding them, the next one offers them through the same card and `arc recover`. `recover_takes` saves before it deletes the files.
- **Failed batch**: imports store audio at once, so `discard_unsaved_imports` removes what a batch that saves nothing added.
- **Untrusted project files**: the loader checks that audio hashes are SHA-256 text and bounds tempo (1 to 1000 BPM), ticks, sample counts, the sample rate (8 to 384 kHz) and the next ID. Stored audio is loaded only when it matches its hash.
- A new project that has never been saved lives in a scratch folder until its first save.

**Recording.** `RuntimeAction` record start gives the controller one `TakeSpec` per armed track and starts playback. The input callback writes captured frames into a ring, so the audio thread never touches the disk; `Recorder` writes them out. On stop, `Session` trims the round-trip latency, imports each take as an asset, places it at the position where recording started, and adds all of them as one undo step. Then it deletes the take files. If the takes cannot be added, the files are kept (`CoreError::RecordingKept`).

### 4.8 Offline render (export)

`daw-core::render_mixdown_cancellable` opens the project file read-only, so it needs no lock. It loads assets with `StreamMode::Offline`, creates separate plugin instances (4.9, never the live ones), calls `compile_with_nodes`, runs `daw-audio::render_all_cancellable` in fixed blocks, and writes the WAV to a temporary name before renaming it. A project longer than one WAV file can hold is refused. The same path serves `arc render`, the GUI Export dialog (`dialogs/export.rs`) and the engine's golden tests (`crates/daw-core/tests/golden/mix.wav`).

---

### 4.9 Running plugins

One thread, `daw-plugin-main` (`daw-plugin-host/src/host.rs` and `host/`: its loop, mailbox, instances and editors), loads every plugin library and owns every instance. A library is never unloaded. Opening an instance loads, creates, restores the state, sets the saved parameter values, activates, and hands back a `PluginAudioNode`. The node is a `daw_dsp::AudioProcessor`, so the graph treats it like a stock device. An instance outlives its nodes: dropping a node only sends the audio processor back to the thread, which deactivates it. The instance is destroyed by an explicit close.

A render asks for instances with `PluginHost::create`, which waits and closes the instance when its node comes back:

```mermaid
sequenceDiagram
    participant R as render_mixdown
    participant T as daw-plugin-main
    participant G as Graph
    R->>T: create(NodeRequest) for each plugin device
    T-->>R: PluginAudioNode
    R->>G: compile_with_nodes(state, nodes)
    R->>G: render
    R->>G: drop
    G->>T: retire each node
    R->>T: flush
```

- A request takes its bundle path from the catalog, never from the project.
- A plugin that is missing, or cannot be set up, is left out and named in the render's warnings. One whose state cannot be restored is left out too, so it never plays with default settings.
- A block that fails or is not a number is silenced. After 10 in a row the node gives up: an effect then passes audio through.
- A render waits at most 60 s for its plugins, then fails and names the plugin.
- Processing allocates nothing. What a plugin sends back goes into a fixed-size queue (see [Plugin windows](#plugin-windows)); a render drops it.
- Plugins run inside `arc` and the GUI, so one that crashes takes the program with it (see [What was running](#a-plugin-that-crashes-later)). `arc render --no-plugins` and `arc play --no-plugins` work without them.

A Windows plugin on Linux comes as a bridged library, made by vstbridge or yabridge. `daw-vst3` recognises one by the exported `vstbridge_version` or `yabridge_version`, which it looks up and never calls. The scan stores that as `PluginInfo::bridged`, and the instrument and effect lists show it. A separate component and controller normally talk through `daw-vst3`'s own proxies, but a bridged pair is connected directly to each other: the bridge runs `dynamic_cast` on what `connect` is given, and only its own objects survive that. Their messages stay inside the bridge, so they skip the proxies' main-thread check. A bridged plugin's window is shown after `attached`, not before as for other plugins: vstbridge finishes embedding when it sees the window appear, and stays white if it already has.

#### Live playback

```mermaid
flowchart LR
    S["Session (plugins/live/)"] -->|"set_wanted"| R["PluginRack"]
    R -->|"open, activate, close"| T["daw-plugin-main"]
    T -->|"node, failed, retired, restart"| R
    R -->|"Ready / Withdraw / Failed"| S
    S -->|"offer_plugin_node, withdraw_plugin_node, sync"| E["EngineController"]
```

- `Session` marks the list of wanted devices stale when an edit, undo or redo changes it. `poll_audio` hands it to the `PluginRack` and forwards what the rack reports to the engine. No call blocks the UI: a full request queue is retried at the next poll. Only `arc play` and `record` wait for plugins before starting (60 s), and a closing session waits for its instances (5 s).
- Activation also reports how the plugin takes overlapping notes (`NoteSupport`): CLAP from its note dialect and `voice-info`, VST3 by ID only, as it has no way to report more. A CLAP plugin that calls `changed` is asked again (`Reply::NoteSupport`, `RackChange::NoteSupport`).
- A dropped node (swap, restart, engine closed) reports back, and the rack activates the same instance again if the device is still wanted. A new node has a new generation, so the engine never takes it for the old one.
- Each node remembers the parameter values it was given. A compile sends the differences as parameter updates, so a value changed while the plugin was loading still arrives. A plugin that did not run in a callback (stopped, bypassed, muted) gets its queued values through `AudioProcessor::flush`.
- The host handles restart requests, `request_callback`, plugin timers (10 ms or longer) and, on Linux, plugin file descriptors. `request_flush` and `request_process` need nothing: every active plugin is processed or flushed in each audio callback. After 3 restarts in 10 s, an instance's requests are ignored for 60 s.
- Status (`Loading`, `Loaded`, `Missing`, `Disabled`, `Failed`) is in `Telemetry::plugins`, and `AudioEvent::PluginFailed` reports a problem once.

#### What a plugin holds

A device's `state` is where its plugin starts from, and only a change to it reloads the plugin. What the running plugin saves is a *capture*, kept by `Session` outside `ProjectState` and undo, by device and starting state (`plugins/live/captures.rs`).

- A capture is taken before a save, export or autosave, and before an instance is closed (state load, undo across a load, removal). The close is queued behind the capture, and reopening the same starting state waits for the answer, so nothing blocks.
- A capture is used instead of the starting state when that state is opened again, written or rendered. Loading a state drops the capture for it, so a preset starts clean.
- A plugin that marks its state dirty makes the project dirty until the next save.
- A parameter the project does not set yet takes the running plugin's value before the undo step, so undo has a value to send back.
- A plugin that does not answer keeps its last capture; the user is told, and later saves do not wait until something answers.

- Undo and redo tell the rack before they sync the engine. A plugin that is about to be replaced would otherwise get the other version's values and save them in its last capture.

#### Plugin windows

`daw-plugin-main` also owns the plugins' editors, each in a top-level window of its own (`editor.rs`). Its loop (`host/thread.rs`) runs `turn()` (queue, timers, file descriptors, window events), then waits for whichever comes first. An `Editor` is a CLAP GUI or a VST3 view.

A VST3 plugin on Linux has no event loop of its own, so `daw-vst3` gives it `IRunLoop` in two places (`run_loop.rs`): the module's host object, whose timers and file descriptors stay while the library is loaded, and the editor's frame, whose entries are dropped when the editor closes, also the ones the plugin forgot.

| | Linux (`platform/linux.rs`, `x11.rs`) | Windows (`platform/windows.rs`) |
| --- | --- | --- |
| Waits with | `poll` on an eventfd, the X11 connection and plugin file descriptors | `MsgWaitForMultipleObjectsEx` with an event |
| Window | X11, so XWayland on a Wayland desktop | Win32, per-monitor DPI aware |
| While a window is dragged | the loop goes on | Windows runs its own loop, so a 10 ms timer calls `turn()` |

On X11 a new window is a dialog and claims a fixed size for its first second, so tiling window managers such as niri let it float. After that the user can resize it.

- A VST3 view closes in this order: `removed` (only if `attached` succeeded), `setFrame(null)`, its run loop entries, the view, our window.
- The editor goes first, then our window, then the instance. A plugin whose parent window disappears first can end the process.
- A window reports what happened to it as events; no plugin is called from a window procedure.
- `RuntimeAction::PluginOpenGui` and `PluginCloseGui` go through the rack. The state (`EditorState`) comes back in `Telemetry::plugins`, so a window closed from outside also moves the button. When undo or a state load replaces an instance, the new one opens its editor again. Without an engine the editors close.

What the user does in an editor reaches the project like this (`session/plugin_edits.rs`):

```mermaid
flowchart LR
    N["PluginAudioNode"] -->|"gestures and values, rtrb queue"| R["PluginRack"]
    T["daw-plugin-main"] -->|"Rescanned: all values and the state"| R
    R -->|"take_edits, poll"| S["Session (plugin_edits.rs)"]
    S -->|"note_plugin_param"| E["EngineController's mirror"]
```

- One gesture is one undo step. Gestures on one knob, and values without a gesture, join until there is a pause of 500 ms. The engine only notes the value, so the plugin is not sent its own edit.
- Edits wait while the user has a transaction open in Arc. Anything the user does in Arc ends an edit that a plugin left open, so a plugin cannot block saving or undo.
- A preset arrives as `params.rescan`. After 100 ms the plugin thread reads the values and the state together. If a value differs from what is known, the state becomes a `DeviceLoadState` step, and the rack adopts it instead of loading the plugin again. The same reading makes up for edits lost to a full queue.
- Some plugins change a parameter and report nothing. Open editors are read again when one closes and before a project is closed, and a difference counts as above. State that is not a parameter is only saved by a capture.
- While an editor is open, the engine runs the graph even when stopped. A node that still is not asked to process (on a muted track, for example) processes short blocks of silence and drops the output, because some plugins report edits only while they process.
- A value that the plugin does not want recorded is only shown (`Session::plugin_value`).

#### A hung plugin

Loading, activating, capturing and rescanning are timed. A call that takes 30 s means the plugin hangs, and it cannot be interrupted. `PluginHost` then leaves that thread behind and starts a new `daw-plugin-main`. The hung device fails with a message and is not retried by itself; the other plugins are opened again from their last captured state. The old thread and its instances leak until exit. Editor, timer and file descriptor calls are not timed, because a plugin may show a modal menu. The new thread takes over the run loop entries of other VST3 modules, never those of the module that hung.

#### A plugin that crashes while loading

A writable session has `daw-plugin-main` write the device ID to `loading-plugin`, in the project's lock folder, before it creates or activates a plugin, and remove it afterwards. A file left behind means that device crashed the program. The next session moves it to `disabled-plugins` beside it, and neither plays nor renders that device. `RuntimeAction::PluginRetry` turns it on again: Try again on the device's card. The GUI also shows a notice after opening such a project, and File > Open Without Plugins leaves every plugin unloaded (`Session::set_play_plugins`). The CLI's message names the file to delete.

#### A plugin that crashes later

`running-plugins`, a small memory-mapped file in the lock folder (`daw-plugin-host/src/blame.rs`), holds the device ID of each plugin being called, one slot each for live audio, offline render and the plugin thread, and more for open editors. Writing a slot is one atomic store, so the audio thread does it, and the value survives any way the process ends. A normal close removes the file. A file found on opening means the process died: the app asks whether to turn that plugin off (the CLI prints a warning), because a force quit looks the same. A crash on a plugin's own thread cannot be attributed.

#### Plugins in the window

- The card (`daw-gui/src/dock/external_card.rs`) draws `Telemetry::plugins` and the project's `ExternalDevice`. The card has one column of parts (identity, sidechain, knobs, footer) that fits the default dock without scrolling, and what explains a control is its tooltip (`theme::hint`). A knob's text is the plugin's own: the rack asks for it when a pinned value changes and reports it in `Telemetry::plugin_texts`.
- The browser (`dock/plugin_popup/browser.rs`, with search, kinds read from the plugin's features and a vendor list) and the pin list (`dock/plugin_popup.rs`) read the scan's catalog. Rescan runs `scan_plugins` on its own thread, then `Session::reread_plugin_catalog`. Once per run, if an older list says nothing about some plugin's side inputs, the same happens without `force`.
- Save state calls `Session::current_state`, which captures first and may wait up to 5 s.

## 5. Threads

| Thread | Runs | Talks to the others through |
| --- | --- | --- |
| Control / UI | iced loop or the CLI, `Session`, `EngineController`, compiling, dropping retired memory | owns everything |
| Audio (cpal callback) | `AudioEngine::fill`, `daw-dsp` processors | `rtrb` command and garbage queues, staging array, atomics, triple buffers |
| Input (cpal callback) | captures the sound card for monitoring, meters and recording | the monitor and capture `rtrb` rings |
| `daw-recorder` | writes takes to WAV files while recording | the capture ring |
| `daw-watchdog` | promotes and demotes the audio callback's thread | atomics |
| `daw-prefetch` | fills stream chunks ahead of the playhead | seqlock per chunk slot, published playhead |
| Analyser | FFT of the EQ tap for the spectrum display | `rtrb` tap ring in, triple buffer out |
| Workers in the GUI | waveform peaks, export render | iced `Task`s |
| `daw-plugin-main` | loads plugin libraries, creates and destroys instances, runs plugin timers and plugin windows | a bounded `std::sync::mpsc` queue with a waker; each instance replies on its owner's channel |

### Logging

Libraries report through `tracing` and never install a subscriber. `arc` and `arc-studio` print warnings to stderr; `RUST_LOG` widens that. `arc-studio` also writes them, and panics, to a daily file in `arc/logs` under the local data folder (`daw-gui/src/logging.rs`). The audio thread never logs: it counts, and the control thread turns the counts into `AudioEvent`s and log lines.

---

## 6. Tests, CI and packaging

| What | Where |
| --- | --- |
| Model format and fixtures | `crates/daw-model/tests/` |
| Graph, decoding, engine, Drum Kit, recording, real-time safety, streaming, hardware | `crates/daw-audio/tests/` |
| Session, render golden file, live engine, peaks, large and long projects | `crates/daw-core/tests/` |
| VST3 host, against its own test plugin | `crates/daw-vst3/tests/`: `load.rs`, `process.rs` (also: no allocation in `process`), `state.rs`, `params.rs`, `messages.rs`, `editor.rs`, `module_loop.rs`, `twin.rs`; and unit tests in `crates/daw-vst3/src` |
| Plugin hosting, each suite for CLAP and for VST3 (`both_formats!` in `daw-test-plugins`) | `crates/daw-plugin-host/tests/`: `node.rs`, `rack.rs`, `hung.rs`; `vst3.rs` for what only VST3 does; `crates/daw-audio/tests/rt_safety.rs`; `crates/daw-core/tests/plugin_*.rs` |
| CLI end to end, the layer rule, and plugin format types staying in their folders | `crates/daw-cli/tests/cli.rs`, `workspace_layers.rs` |
| Plugin scanner, both formats, with real child processes | `crates/daw-plugin-host/tests/scanner.rs` |
| GUI logic | unit tests inside `crates/daw-gui/src` |
| CI checks: fmt, clippy `-D warnings`, tests on Linux and Windows; `cargo deny`. The coverage job (a line floor on the non-UI code) is turned off | `.github/workflows/ci.yml` |
| What a CI run has to do, and the rules for versions | `packaging/ci-plan.sh`, `packaging/check-version.sh`, `packaging/release-notes.sh`; tests in `packaging/ci-plan-test.sh` |
| Windows installer (WiX) | `installer/app.wxs`, `docs/windows.md` |
| Linux desktop entry, MIME type, PKGBUILD | `packaging/linux/`, `packaging/arch/PKGBUILD` |
| Bundled sounds, shipped in the MSI, tarball and Arch package | `library/` |
| Local test runs: only the crates changed since `origin/main` and their dependents | `scripts/test-changed.sh` |

### From pull request to release

CI runs for pull requests, for merges into `main`, and by hand. A branch without a pull request gets no checks.

- **What counts as code:** every file except `docs/`, `.claude/`, `open_issues/`, `.gitignore` and the `.md` files at the top level. A change to only those runs no checks, builds no packages and needs no version.
- **CI files:** `.github/`, `deny.toml` and the CI scripts in `packaging/` do not change the app. A change to only those runs the checks, but builds no packages and needs no version.
- **Pull request into another branch:** the checks run.
- **Pull request into `main` that changes the app:** the checks run, then the MSI, tarball and Arch package are built (not for a draft). The version in `Cargo.toml` must be higher than the one on `main` and have a `CHANGELOG.md` section.
- **Merge of such a pull request:** the version is tagged and published with the packages the pull request built.
- **Proof of origin:** each package job attests the file it builds (`actions/attest`; fork and Dependabot runs have no token, so they skip it), and the release adds `SHA256SUMS`.
- **Carried-over results:** a run that passes stores a small artifact named after a hash of the code files. A later run on the same code finds it and skips the work. The hash for the checks leaves out the app's version number, so choosing a version does not repeat them. Packages are kept for 14 days. A merge after that builds them again.
- **By hand** (Actions > ci > Run workflow): everything runs, nothing is published.

The `ready` job is the one check a pull request has to pass.

---

## 7. Repository map

```
Arc/
├── Cargo.toml              workspace, pinned dependencies, MSRV, lints
├── deny.toml               allowed licenses, advisories and sources for `cargo deny`
├── CHANGELOG.md
├── library/                the bundled drum kits, as FLAC
├── crates/
│   ├── daw-model/          plain data: IDs, time, ProjectState, commands, telemetry
│   ├── daw-math/           shared stateless audio math
│   ├── daw-dsp/            AudioProcessor trait, Gain, Parametric EQ, Basic Synth, Drum Kit
│   ├── daw-audio/          decode, compile, live engine, streaming, offline render
│   │                       (src/: media, compile, graph, engine, device)
│   ├── daw-core/           Session, undo, .arc file, lock, autosave, import, peaks
│   │                       (src/: session, edit, integrity, project, media, engine,
│   │                       library, plugins)
│   ├── daw-cli/            `arc` binary
│   ├── daw-plugin-host/    CLAP and VST3 scanner, rack and plugin windows
│   ├── daw-vst3/           VST3 host
│   ├── daw-clap-test-plugin/, daw-vst3-test-plugin/, daw-test-plugins/   test only
│   └── daw-gui/            `arc-studio` binary (iced)
├── docs/
│   ├── architecture.md     this file
│   ├── roadmap.md          phases and what is done
│   └── windows.md
├── installer/              WiX MSI definition, its pictures and license page
├── packaging/              Linux and Arch packaging, CI and release scripts
├── scripts/                developer scripts
└── .claude/                project rules and skills for Claude Code
```

---

## 8. Renaming the product

The product's names live in one file, `crates/daw-model/src/brand.rs`: `APP_NAME` (Arc), `PROJECT_EXTENSION` (arc) and `CLI_NAME` (arc). Code uses these constants for window titles, file dialogs, error messages and the user folders (`APP_NAME` in lowercase). `packaging/brand.sh` reads the same file for CI, the Arch PKGBUILD and the WiX installer, and the Linux `.desktop` and MIME files are templates it fills in.

A few names must be literals and are not read from `brand.rs`. Tests check that they match:

- the `[[bin]]` names in `crates/daw-cli/Cargo.toml` (`CLI_NAME`) and `crates/daw-gui/Cargo.toml` (`CLI_NAME` plus `-studio`);
- `CARGO_BIN_EXE_<cli name>` in `crates/daw-cli/tests/cli.rs`;
- `PROJECT_ENV` (`<CLI_NAME>_PROJECT`) in `crates/daw-cli/src/commands.rs`.

The SQLite `application_id` inside each project file is a fixed tag and stays the same across renames.

## 9. Where to add things

| To add | Touch |
| --- | --- |
| A new project edit | `EditCommand` (`daw-model/src/command.rs`), `daw-core/src/edit/`, `integrity/` if it adds a rule, an `arc` subcommand in `daw-cli/src/commands.rs`, then the GUI message |
| A new stock device | `StockDevice` and params in `daw-model/src/device.rs` and `params.rs`, a processor in `daw-dsp/src/devices/`, `create_processor`, a card in `daw-gui/src/dock/` |
| New work in the engine | `daw-audio/src/`: files and decoding in `media/`, turning the project into a schedule in `compile/`, what runs per block in `graph/`, control-thread behaviour in `engine/controller/`, sound card code in `device/` |
| A new engine reading | `daw-audio` (meter, atomic or triple buffer), `daw-core/src/engine/telemetry.rs` to turn it into `daw-model` telemetry, then the GUI |
| A new routing rule (what a track may output or send to) | `daw-core/src/integrity/routing.rs` for the check, where what the GUI offers sits beside it, and keep the two in step (a test compares them) |
| A new file format field | `ProjectState` + `SCHEMA_VERSION` in `daw-model`, and the load check in `daw-core/src/integrity/` |
