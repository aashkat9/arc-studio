# Third-party code in `daw-vst3`

`cargo deny` cannot see copied code, so this file is kept by hand.

## Copied files

All from [`vst3-host`](https://github.com/HelgeSverre/rust-vst3-host), commit `1f47ed1dcbaf38556b4d57719b99b0cf39704ec2`.

| Our file | Source file | Changes |
| --- | --- | --- |
| `src/class_id.rs` | `src/internal/utils.rs` | A `ClassId` type around the copied formatting and parsing; no acceptance of the old Windows spelling |
| `src/text.rs` | `src/internal/utils.rs` | A test for text without an end |
| `src/loader/arch.rs` | `src/internal/module_loader/mod.rs` | A file of its own, with its tests |
| `src/loader/linux.rs` | `src/internal/module_loader/linux.rs` | One function; the library is never unloaded and `ModuleExit` never called; no logging |
| `src/loader/windows.rs` | `src/internal/module_loader/windows.rs` | One function; `windows-sys` instead of `winapi`; no unloading and no `ExitDll` |
| `src/loader/bundle.rs` | `src/discovery.rs` | Linux and Windows only; our error type |
| `src/preset.rs` | `src/plugin.rs`, `mod vstpreset` | Works on bytes, not files; limit 256 MB; our error type |
| `src/stream.rs` | `src/internal/com_implementations.rs`, `MemoryStream` | Main thread only, no lock; sets the `StateType` attribute; limit 256 MB |

The host application, messages and connection proxies (`src/host_app.rs`, `src/messages.rs`) are our own, written with `src/internal/com_implementations.rs` beside us. The load order in `src/instance.rs` follows `src/internal/plugin_impl.rs`. The event and parameter lists (`src/lists.rs`) follow `eventlist.cpp` and `parameterchanges.cpp` of Steinberg's [`vst3_public_sdk`](https://github.com/steinbergmedia/vst3_public_sdk) (commit `586dc5e`, MIT, see below), and never grow. The buffers and silence flags (`src/buffers.rs`) follow `src/internal/plugin_impl.rs` of `vst3-host`.

The test plugin starts from the gain example of the `vst3` crate (MIT or Apache-2.0).

## `vst3-host`

```text
MIT License

Copyright (c) 2026 Helge Sverre

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## VST 3 SDK

The `vst3` bindings are generated from the SDK. The VST Compatible logo
(`crates/daw-gui/assets/vst-compatible.png`, and a resized copy in `vst-compatible.rgba`) is
`artwork/VST_Compatible_Logo_Steinberg.png` of
[`vst3_doc`](https://github.com/steinbergmedia/vst3_doc) at commit `8bfca19`, under the licence
below. Its use also follows Steinberg's
[usage guidelines](https://steinbergmedia.github.io/vst3_dev_portal/pages/VST+3+Licensing/Usage+guidelines.html).

VST® is a registered trademark of Steinberg Media Technologies GmbH.

```text
MIT License

Copyright (c) 2026, Steinberg Media Technologies GmbH

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```
