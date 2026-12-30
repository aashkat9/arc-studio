# Windows

Arc builds and runs on Windows 10 and 11 (x86_64, MSVC toolchain). Audio goes through
WASAPI, which ships with Windows.

## Install

Download `arc-<version>-x64.msi` from [Releases](../../../releases). To try a pull request into
`main` before it is merged, use the `arc-windows-installer` artifact of its CI run.
The installer is not code-signed and Arc is too new to have a reputation, so SmartScreen may warn
that "Windows protected your PC". If the file came from the Releases page, click **More info**,
then **Run anyway**.

It installs to `Program Files\Arc`, or a folder you choose, and adds a Start-menu shortcut and an
association for `*.arc` project files, so double-clicking one opens it in Arc. You can turn off:

- the drum kits;
- the desktop shortcut;
- the command-line tool, `arc.exe` on the system `PATH` (open a new terminal after installing).

An update keeps your folder and these choices. Uninstalling removes everything it added and leaves
your projects and preferences alone.

To install without the pages, run `msiexec /i arc-<version>-x64.msi /qn` in a terminal opened as
administrator. Add `INSTALLFOLDER=D:\Arc` for another folder, or `ADDLOCAL=App,Sounds` to pick the
parts: `App`, `Sounds`, `DesktopShortcut`, `CommandLine`.

## Build from source

1. Install Rust with the `x86_64-pc-windows-msvc` toolchain and the Visual Studio Build Tools
   ("Desktop development with C++").
2. `cargo build --release -p daw-gui -p daw-cli` gives `target\release\arc-studio.exe` and
   `arc.exe`. No system libraries are needed.
3. `cargo test --workspace --locked` runs the tests. The one that plays through a sound card is
   ignored unless asked for.

## Where things live

| What | Where |
|---|---|
| Audio output preference | `%APPDATA%\arc\audio.json` |
| New, unsaved projects | `%LOCALAPPDATA%\arc\untitled\` |
| Project locks | `%LOCALAPPDATA%\arc\locks\` |
| Waveform cache | `%LOCALAPPDATA%\arc\peaks\` |
| Save As and Export start in | `Documents\Arc` and `Music\Arc` (follows OneDrive) |

## Audio

`arc play --host wasapi` picks the host by name. `arc devices` and the Audio Output dialog list the
devices WASAPI offers. WASAPI shared mode fixes the device rate, so projects at another rate are
resampled on the way out. ASIO is not supported.

The microphone (or other input) is used only while a track has an input chosen.

## Project files

A project is one `.arc` file and is the same on every OS. Audio file names stored inside it
avoid the characters and names Windows refuses (`CON`, `NUL`, `COM1`, `a:b`, a trailing dot), and
a project that contains one is rejected on every OS, so a project always opens everywhere.
The lock that stops a project opening twice lives under `%LOCALAPPDATA%\arc\locks\`, not
beside the file, so the project stays a single file.
