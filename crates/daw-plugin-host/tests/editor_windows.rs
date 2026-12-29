//! Plugin editors in Win32 windows.

#![cfg(windows)]
#![allow(unsafe_code)]

mod common;

use std::ptr::{null, null_mut};
use std::sync::mpsc::channel;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use common::{DEVICE, Setup, setup, title};
use daw_clap_test_plugin::EDITOR_SIZE;
use daw_model::{DeviceId, EditorState, PluginFormat};
use daw_plugin_host::RackState;
use daw_test_plugins::{Editor, TestPlugins, both_formats};
use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEINPUT, SendInput,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GUI_INMOVESIZE, GUITHREADINFO, GWL_STYLE, GetClientRect, GetGUIThreadInfo,
    GetWindowLongW, GetWindowRect, GetWindowThreadProcessId, HWND_TOPMOST, IsWindowVisible,
    PostMessageW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SendMessageW, SetCursorPos,
    SetWindowPos, WM_CLOSE, WM_ENTERSIZEMOVE, WM_EXITSIZEMOVE, WS_MAXIMIZEBOX, WS_THICKFRAME,
};

fn find(setup: &Setup) -> Option<HWND> {
    find_title(&title(&setup.bundle))
}

fn find_title(title: &str) -> Option<HWND> {
    let title: Vec<u16> = title.encode_utf16().chain([0]).collect();
    // SAFETY: the title ends in a NUL, and null stands for any class.
    let window = unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        FindWindowW(null(), title.as_ptr())
    };
    (!window.is_null()).then_some(window)
}

fn open(plugins: &'static TestPlugins, editor: Editor) -> (Setup, HWND) {
    let mut setup = setup(plugins, editor);
    setup.open();
    let window = find(&setup).expect("no window");
    (setup, window)
}

/// The size of the inside.
fn size(window: HWND) -> (u32, u32) {
    let mut inside = RECT::default();
    // SAFETY: `inside` can be written to for the whole call.
    assert_ne!(unsafe { GetClientRect(window, &raw mut inside) }, 0);
    (inside.right as u32, inside.bottom as u32)
}

/// Makes the window larger, as a drag of its corner does.
fn grow(window: HWND, width: i32, height: i32) {
    let mut outside = RECT::default();
    // SAFETY: `outside` can be written to for the whole call, and the window exists.
    let done = unsafe {
        GetWindowRect(window, &raw mut outside);
        SetWindowPos(
            window,
            null_mut(),
            0,
            0,
            outside.right - outside.left + width,
            outside.bottom - outside.top + height,
            SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
        )
    };
    assert_ne!(done, 0);
}

fn send(window: HWND, message: u32) {
    // SAFETY: none of the messages sent here carries a pointer.
    unsafe { SendMessageW(window, message, 0, 0) };
}

fn post(window: HWND, message: u32) {
    // SAFETY: none of the messages posted here carries a pointer.
    assert_ne!(unsafe { PostMessageW(window, message, 0, 0) }, 0);
}

fn is_being_moved(window: HWND) -> bool {
    let mut info = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..GUITHREADINFO::default()
    };
    // SAFETY: `info` can be written to for the whole call and says how large it is.
    let found = unsafe {
        let thread = GetWindowThreadProcessId(window, null_mut());
        GetGUIThreadInfo(thread, &raw mut info)
    };
    found != 0 && info.flags & GUI_INMOVESIZE != 0
}

fn was_resized(setup: &mut Setup) -> usize {
    let calls = setup.calls().into_iter();
    calls.filter(|call| call.starts_with("set_size")).count()
}

fn opening_shows_a_window(plugins: &'static TestPlugins) {
    let (setup, window) = open(plugins, Editor::Plain);

    // SAFETY: any number is fine.
    assert_ne!(unsafe { IsWindowVisible(window) }, 0);
    assert_eq!(size(window), EDITOR_SIZE);
    let calls = setup.calls();
    assert_eq!(calls[0], "create embedded");
    assert!(calls[1].starts_with("set_scale"));
    let rest: &[&str] = match plugins.format {
        PluginFormat::Clap => &["get_size", "set_parent", "show"],
        // It is asked for its size again once it is in the window, and has no `show`.
        PluginFormat::Vst3 => &["get_size", "set_parent", "get_size"],
    };
    assert_eq!(calls[2..], *rest);
}

fn the_window_takes_the_size_of_the_plugin_when_a_drag_ends(plugins: &'static TestPlugins) {
    let (mut setup, window) = open(plugins, Editor::Plain);

    send(window, WM_ENTERSIZEMOVE);
    grow(window, 107, 109);
    setup.wait("resized", |setup| was_resized(setup) == 1);
    assert_eq!(size(window), (507, 409));
    send(window, WM_EXITSIZEMOVE);
    setup.wait("fitted", |_| size(window) == (500, 400));
    setup.settle();

    assert_eq!(was_resized(&mut setup), 1);
    assert_eq!(setup.calls().last().unwrap(), "set_size 500 400");
}

fn the_plugin_resizes_its_window(plugins: &'static TestPlugins) {
    let (mut setup, window) = open(plugins, Editor::Plain);

    setup.perform("resize 640 480");
    setup.wait("resized", |_| size(window) == (640, 480));
    setup.settle();

    // CLAP knows the size it asked for. VST3 has the host say that the window took it.
    let told = usize::from(plugins.format == PluginFormat::Vst3);
    assert_eq!(was_resized(&mut setup), told);
}

fn a_fixed_editor_cannot_be_resized(plugins: &'static TestPlugins) {
    let (_setup, window) = open(plugins, Editor::Fixed);

    // SAFETY: the window exists, and the number names its style.
    let style = unsafe { GetWindowLongW(window, GWL_STYLE) }.cast_unsigned();
    assert_eq!(style & (WS_THICKFRAME | WS_MAXIMIZEBOX), 0);
    assert_eq!(size(window), EDITOR_SIZE);
}

fn the_user_closes_the_window(plugins: &'static TestPlugins) {
    let (mut setup, window) = open(plugins, Editor::Plain);

    post(window, WM_CLOSE);
    setup.wait_for(EditorState::Closed);

    assert_eq!(find(&setup), None);
    // The view is taken out while the window is still there.
    let calls = setup.calls();
    assert_eq!(calls[calls.len() - 2..], ["hide", "destroy"]);
    assert!(!calls.iter().any(|call| call.contains("window gone")));
    assert!(setup.node.is_some(), "the plugin no longer plays");

    setup.open();
    assert!(find(&setup).is_some());
    setup.rack.close_editor(DEVICE);
    setup.wait_for(EditorState::Closed);
}

fn closing_the_device_closes_it(plugins: &'static TestPlugins) {
    let (mut setup, _) = open(plugins, Editor::Plain);

    setup.rack.set_wanted(Vec::new());
    // The engine still has the node.
    setup.settle();
    assert_eq!(find(&setup), None);
    assert_eq!(setup.calls().last().unwrap(), "destroy");

    setup.node = None;
    setup.wait("destroyed", |setup| {
        setup
            .calls()
            .last()
            .is_some_and(|call| call == "plugin destroyed")
    });
}

/// There is one pointer, and tests run side by side: one test's release ends another's drag.
static MOUSE: Mutex<()> = Mutex::new(());

/// Presses or lets go of the left mouse button where the pointer is.
fn mouse(flags: u32) {
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dwFlags: flags,
                ..MOUSEINPUT::default()
            },
        },
    };
    // SAFETY: `input` is one filled-in mouse input, and the size is its own.
    let sent = unsafe { SendInput(1, &raw const input, size_of::<INPUT>() as i32) };
    assert_eq!(sent, 1);
}

/// Windows runs its own loop while a window is moved. The plugin takes its commands from a timer.
fn plugins_keep_working_while_a_window_is_moved(plugins: &'static TestPlugins) {
    let (setup, window) = open(plugins, Editor::Plain);
    let mut place = RECT::default();
    // The other format's test may have failed with it, which leaves nothing broken.
    let _mouse = MOUSE.lock().unwrap_or_else(PoisonError::into_inner);
    // SAFETY: `place` can be written to for the whole call, and the window exists. It goes in
    // front of those of other tests, and the pointer on its title bar.
    unsafe {
        let flags = SWP_NOMOVE | SWP_NOSIZE;
        SetWindowPos(window, HWND_TOPMOST, 0, 0, 0, 0, flags);
        GetWindowRect(window, &raw mut place);
        SetCursorPos(place.left + 150, place.top + 12);
    }
    mouse(MOUSEEVENTF_LEFTDOWN);
    let deadline = Instant::now() + Duration::from_secs(10);
    while !is_being_moved(window) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    let began = is_being_moved(window);

    let bundle = setup.bundle.clone();
    let (done, answer) = channel();
    std::thread::spawn(move || done.send(plugins.perform(&bundle, "rescan").is_ok()));
    let worked = answer.recv_timeout(Duration::from_secs(5));
    let still_moving = is_being_moved(window);

    // Ends the move, also when the test fails.
    mouse(MOUSEEVENTF_LEFTUP);
    assert!(began && still_moving, "the window was not being moved");
    assert_eq!(worked, Ok(true));
}

fn two_windows_of_one_plugin(plugins: &'static TestPlugins) {
    let (mut setup, first) = open(plugins, Editor::Plain);
    let other = DeviceId::new(2);
    let mut request = setup.request.clone();
    request.device = other;
    setup.rack.set_wanted(vec![setup.request.clone(), request]);
    setup.wait("loaded", |setup| {
        matches!(setup.rack.state(other), Some(RackState::Loaded { .. }))
    });
    let second = format!("Second {}", setup.bundle.display());
    setup.rack.open_editor(other, second.clone());
    setup.wait("both open", |_| find_title(&second).is_some());

    setup.rack.close_editor(DEVICE);
    setup.wait_for(EditorState::Closed);

    assert_ne!(find(&setup), Some(first));
    assert!(find_title(&second).is_some());
}

both_formats!(
    opening_shows_a_window,
    the_window_takes_the_size_of_the_plugin_when_a_drag_ends,
    the_plugin_resizes_its_window,
    a_fixed_editor_cannot_be_resized,
    the_user_closes_the_window,
    closing_the_device_closes_it,
    plugins_keep_working_while_a_window_is_moved,
    two_windows_of_one_plugin,
);
