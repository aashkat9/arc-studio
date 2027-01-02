<img src="docs/images/logo.png" width="96" alt="Logo">

# Arc Studio

*Wake up babe, a new DAW just dropped*

A digital audio workstation that doesn't compromise on design, for Linux and Windows (macOS support coming soon!).

![Design preview of Arc Studio: the timeline, the sound library, and a Drum Kit beside its notes in the dock](docs/images/design-preview.png)

*Design preview: where Arc is heading. Some of what you see here isn't built yet.*

> **Status:** early pre-alpha (0.4.3). Expect rough edges, and keep backups of projects you care about.

## Why I created Arc
There are already a LOT of DAWs out there at this point, so why add to a growing list? There's a good answer for this: most of them lack something that was a deal breaker for me:
- OS Compatibility: My primary workstation runs Linux, and it has been an incredibly frustrating experience to find the perfect DAW that meets my needs as a music producer. Those needs are covered in the points below.
- Design: Almost all DAWs out there have a steep learning curve, with an unintuitive UI and poorly placed elements. And the ones that do have a good UI either lack support for CLAP and VST3 plugins, like the browser-based [openDAW](https://github.com/andremichelle/openDAW) (excellent DAW nonetheless, I recommend y'all check that one out too), or try to be one-to-one copies of existing DAWs, which again have UIs that make them hard to learn and navigate.
- Workflow: Every DAW out there has a stand-out feature that makes it unique: FL Studio has its ultra-intuitive piano roll and pattern-based system, Ableton has an excellent non-linear workflow with a powerful track system, Pro Tools has best-in-class audio editing features (Smart Tool, Tab to Transient, etc.), Bitwig has a crazy unified modulation system with sandboxed third-party plugin processes, and openDAW has one of the best, well-designed UIs I've ever seen. So that got me thinking: why not learn from what each DAW does best, and build the ultimate DAW that needs no compromises? That is what I want Arc Studio to be.
- Technical Debt: A lot of the existing DAWs out there have great workflows and UIs, but they're limited by years of legacy code, and keeping it backwards compatible can slow down UI improvements. With Arc, I get the advantage of building on decades' worth of best practices and research, to make a piece of software that can be a jack of all trades without the trade-off of being a master of none.

## Features

- Two kinds of track: audio tracks for recordings and audio files, instrument tracks for MIDI clips played by an instrument.
- Arrange clips on a timeline: import audio and `.mid` files, move, trim either edge, cut, loop, and draw clips with the pencil tool. Drag a box over clips on several tracks to move or delete them together. Drag a MIDI clip past its end and its notes repeat.
- Track groups: select several tracks and group them, drag tracks in and out, fold a group, and mix it and put effects on it as one.
- Sub-tracks: fold out extra rows under a track, each with its own mute and solo (and volume, on audio tracks), that play through the track's devices. One menu entry moves overlapping clips onto rows of their own.
- Record from the sound card with input monitoring.
- Mixer with per-track gain, pan, mute, solo, live meters, buses and sends. A track with an instrument rack or parallel effects unfolds into a strip for each chain.
- Put several instruments on a track in a rack, and run effects in parallel with containers. Both open in the device row as a list of chains, collapse, and take effects dragged between their chains. Show a rack as rows or as mixer strips and parallel effects as a signal split, or start a track with a rack already filled.
- Sidechains: let a track, group or chain trigger a plugin somewhere else, such as a kick that ducks a bass. Pick the source on the plugin's card, before or after its fader; the mixer and inspector show what each source feeds. Arc asks before you remove something that is still in use.
- Two kinds of device. Every instrument track has one generator, which you can swap, or put beside others in a rack, and any track or the master takes effects.
- Generators: Basic Synth, a two-oscillator polyphonic instrument, a Drum Kit with sixteen pads to a bank that plays one sound per note, with velocity layers, start, length, decay and gate (load a kit on its card, or drag kits and single sounds from the library), or an installed instrument plugin, picked from a searchable list. Effects: gain and parametric EQ.
- A resizable bottom dock with the device chain, the editor and the mixer.
- Piano roll: draw, move, resize, copy and erase notes with the mouse, set velocities, and hear each note as you touch it. Every MIDI clip of the track shows on the same timeline, ready to edit; a clip that plays at the same time as the edited one shows as outlines, and Ctrl+click on one switches to it. Click or drag its ruler to move the playhead. A list beside the keys holds the track's instruments: add one, switch by click, number key or Ctrl+click on a faint note, mute, solo, or edit them all together. Drag notes onto an instrument to move them there, or Shift+drag to copy.
- Try an instrument without pressing play: a plugin window's own on-screen keyboard sounds, and **Typing Keyboard** (Ctrl+K, or the Keys button) plays the selected track's chosen instrument from your computer keys. A to ; are the notes, Z and X change the octave. On Linux it also works while a plugin window has the focus.
- Undo history, autosave, and recovery of unsaved work and interrupted recordings.
- Export the mix to WAV.
- A library panel with two bundled drum kits (Big Rusty and DRS Kit): search, filter by category, and hear each sound, also while the song plays. Drag or double-click a sound onto the timeline or a Drum Kit pad, or drag a kit onto the empty timeline for a new track. Your own sounds go in **My Library** below them: make folders there, and add files or whole folders with the buttons at the top of the panel, or by dropping them on the window (not on Wayland, where the app's windowing library reports no file drops). The panel resizes from 200 to 360 px.
- Scan for installed CLAP and VST® 3 plugins, and add them as effects or instruments, in the window or from the command line. A plugin's card has up to 8 knobs you pin, loads and saves their state as a file, and says why one is not running. **Open UI** on the card opens the plugin's own window; a knob turned or a preset chosen there is one undo step. On Linux this needs X11 or XWayland. A project can be opened without its plugins. Playback, renders and exports play them. They load in the background, and one that crashes while loading is turned off the next time the project is opened. After any other crash, Arc names the plugin that was running and offers to turn it off. Saving keeps what a plugin holds, not only its parameters.
- On Linux, Windows VST® 3 plugins can run through Wine and [vstbridge](https://github.com/rations/vstbridge), which you install and set up yourself. After `vstbridgectl sync`, scan for plugins in Arc. One plugin has been tested so far, ESW Vinyl Guitar 2.
- `arc`, a command-line tool to edit, inspect, record, play and render projects without the GUI.

## Roadmap and updates

What's done and what's planned is in the [roadmap](docs/roadmap.md).

Arc is still early, so expect each version to bring drastic and sometimes breaking changes. I will do my best to keep every new version backwards compatible, and the [changelog](CHANGELOG.md) lists what changed in each one. Projects saved by 0.1.0 to 0.3.0 open in newer builds, which keep a copy of the original before first changing the file.

## Install

Download the latest build from [Releases](../../releases):

- **Windows 10/11:** `arc-<version>-x64.msi`. See [docs/windows.md](docs/windows.md).
- **Linux (x86_64):** `arc-<version>-x86_64-linux.tar.gz`. Unpack it and run `./arc-studio`.
- **Arch, CachyOS, Manjaro:** a `.pkg.tar.zst`. Install it with `sudo pacman -U arc-*.pkg.tar.zst`.

> **Windows may warn you when you install.** SmartScreen shows "Windows protected your PC" because the installer is not code-signed and Arc is too new to have built up a reputation. The warning does not mean Windows found anything wrong with the file. If you downloaded it from this repository's [Releases](../../releases) page, click **More info**, then **Run anyway**.

Releases after 0.1.0 can be checked before you install. `SHA256SUMS` lists the hash of each file (`sha256sum -c SHA256SUMS --ignore-missing` on Linux), and `gh attestation verify <file> --repo aashkat9/arc-studio` confirms that this repository's CI built it.

## Build from source

You need Rust 1.92 or later.

**Linux** also needs the ALSA, PipeWire and D-Bus headers, clang and the [wild](https://github.com/wild-linker/wild) linker on your `PATH`. On Arch, `sudo pacman -S wild`; elsewhere, `cargo install --locked wild-linker`. On Debian or Ubuntu, the rest is:

```sh
sudo apt install libasound2-dev libpipewire-0.3-dev libdbus-1-dev clang
```

**Windows** needs the MSVC toolchain and the Visual Studio Build Tools. See [docs/windows.md](docs/windows.md).

Then:

```sh
cargo run --release -p daw-gui            # the app (binary: arc-studio)
cargo run --release -p daw-cli -- --help  # the CLI (binary: arc)
cargo test --workspace
```

On Linux the tests of plugin windows need `Xvfb` (package `xvfb` on Debian and Ubuntu, `xorg-server-xvfb` on Arch).

## Usage

A project is one `<name>.arc` file: a SQLite database that holds the project, its audio files, its last saved versions and its autosaves. Open it from the app, or pass the file on the command line:

```sh
arc-studio MySong.arc
arc -p MySong.arc new                   # create an empty project
arc -p MySong.arc inspect               # print a summary
arc -p MySong.arc track add --name Keys --kind instrument  # default: audio; comes with a generator
arc -p MySong.arc device insert 1 eq    # add an effect (gain or eq) to track 1
arc -p MySong.arc device change 1 synth # give instrument track 1 a new generator
arc -p MySong.arc device change 1 drum-kit  # or a Drum Kit; prints its device ID
arc -p MySong.arc device kit load 4 "library/Big Rusty"  # fill its pads
arc -p MySong.arc device pad set 4 36 kick.wav  # one pad (also: pad clear, pad swap, pad layer)
arc -p MySong.arc device set 4 drum.36.gain_db -3  # also pan, tune_semitones, choke, start, length, decay_s, gate
arc -p MySong.arc clip import take.wav  # add audio
arc -p MySong.arc clip import-midi riff.mid  # add MIDI notes
arc -p MySong.arc note add 3 0 480 60   # add a note to MIDI clip 3
arc -p MySong.arc note add 3 0 480 48 --part 2  # in part 2; a plain instrument plays part 1
arc -p MySong.arc container wrap 2      # put instrument 2 in a container, so the track can hold more
arc -p MySong.arc chain add 5 drum-kit --part 2  # a second instrument in container 5, for part 2
arc -p MySong.arc part move 7 2 3         # move clip 7's notes and controllers from part 2 to part 3
arc -p MySong.arc sub-track add 1 --name Fills  # an extra row of clips under track 1
arc -p MySong.arc sub-track spread 1      # give each overlapping clip its own row
arc -p MySong.arc group add 1 2 --name Drums  # prints the group ID, say 9
arc -p MySong.arc device insert group:9 eq  # one effect over the whole group
arc -p MySong.arc sidechain set 7 1      # plugin 7's side input listens to track 1 (or group:9, chain:12)
arc -p MySong.arc sidechain remove 7
arc -p MySong.arc export-midi 3 riff.mid --track 1  # one .mid track per part, named after track 1's instruments
arc -p MySong.arc render --out mix.wav  # render the mix
arc -p MySong.arc play                  # play through the sound card
arc -p MySong.arc play --no-plugins     # play without loading any plugin
arc -p MySong.arc recover               # bring back unsaved work
arc devices                             # list output devices
arc plugin scan                         # look for installed plugins
arc plugin list --kind generator        # list what the scan found
arc plugin inspect <plugin-id>          # ports and parameters of one plugin
arc library list                        # list the bundled sounds (--json too)
arc -p MySong.arc device insert 1 --clap <plugin-id>  # add a plugin effect
arc -p MySong.arc device set 5 plugin.0 0.5             # set a plugin parameter
arc -p MySong.arc device params 5                     # list a device's parameters
arc -p MySong.arc device state import 5 preset.bin    # load a plugin state file
arc -p MySong.arc device overlap 5 on    # two notes on one key at once: on, off or auto
arc -p MySong.arc render --out mix.wav --no-plugins   # render without loading any plugin
```

`arc --help` lists every command. An `arc` command that removes something another track or plugin still uses as a sidechain source, output or send fails without `--force`.

The bundled sounds are read from the `library` folder beside the program, or from `../share/arc/library` next to it. Set `ARC_LIBRARY` to use another folder, laid out as `<kit>/<category>/<sound>.flac` (WAV, OGG and MP3 also work).

Your own sounds are copied into `arc/library` in your data folder (`~/.local/share/arc/library` on Linux), in any folders you like. The bundled library is never written to.

## Project layout

| Crate | What it does |
|---|---|
| `daw-model` | Project data and edit commands |
| `daw-core` | Sessions, undo, `.arc` project files, locking, import |
| `daw-audio` | Real-time engine and sound card input and output |
| `daw-dsp`, `daw-math` | Signal processing and maths helpers |
| `daw-plugin-host` | Finds and runs CLAP and VST3 plugins, and shows their windows |
| `daw-vst3` | A safe VST3 host |
| `daw-clap-test-plugin`, `daw-vst3-test-plugin`, `daw-test-plugins` | Plugins for the tests |
| `daw-gui` | The desktop app (iced) |
| `daw-cli` | The `arc` command-line tool |

Design docs live in [docs/](docs/), starting with [the architecture](docs/architecture.md).

## Contributing

Issues and pull requests are welcome, and AI-assisted coding is accepted, **as long as** you understand the code before opening a PR. Please keep the requests concise,
and to the point. Happy coding! :)

Before you open a PR, run `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace`.

## AI-Assisted Code
A lot of the software clones out there are made by fully autonomous agents, with no planning behind them and no human supervision. Granted, Arc is also built with a lot of AI-assisted code, but I carefully planned every feature, every UI design and every component, down to the individual buttons. The same goes for the architecture, the file structure and the smaller design decisions. I hold the code to strict architectural and coding standards, and I supervise every feature and enhancement as it goes in. That discipline is what has kept Arc surprisingly stable for how early it is, and well-tested from the get-go. That and, well, I regularly use it to make my own music, so I fix bugs as I find them along the way.

I also inspect all the code Claude writes, make sure none of it turns into over-engineered, over-abstracted bloat, and regularly run full, repo-wide quality checks across 10 dimensions to keep the code clean and modular. Claude catches edge cases before they even appear. Of course, I'm sure there are still bugs and minor abnormalities here and there, but so far I have yet to find any that are severe or high priority. If any arise, please let me know through an issue and I will be sure to squash the bugs ASAP!

## License

Arc Studio is licensed under the [GNU General Public License v3.0](LICENSE). Bundled fonts and icons keep their own licences: Instrument Sans (SIL OFL, `crates/daw-gui/assets/InstrumentSans-OFL.txt`) and Lucide (`crates/daw-gui/assets/Lucide-LICENSE.txt`).

DRS Kit samples: DRSKit by the DrumGizmo team (Lars Muldjord, Bent Bisballe Nyeng), with a kit lent by Jes Eiler of DRSDrums, licensed [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). SFZ port by kinwie. Changed for Audizer: mixed to stereo, converted, trimmed, level-matched and rendered as one-shots. Source: <https://drumgizmo.org/wiki/doku.php?id=kits:drskit>

If you use these samples in your music, credit "Drum samples provided by DrumGizmo.org" wherever you show other credits.

<img src="crates/daw-gui/assets/vst-compatible.png" width="150" alt="VST Compatible">

VST® is a registered trademark of Steinberg Media Technologies GmbH. All other product names are trademarks of their respective owners. I am not affiliated with, or endorsed by, any of the products or companies mentioned here.
