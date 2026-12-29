//! Plugin editors in X11 windows, on an X server that only this test uses.

#[cfg(target_os = "linux")]
mod common;

#[cfg(target_os = "linux")]
mod linux {
    use daw_clap_test_plugin::EDITOR_SIZE;
    use daw_clap_test_plugin::display::run_tests;
    use daw_model::{DeviceId, EditorState, PluginFormat};
    use daw_plugin_host::{PluginEdit, RackState};
    use daw_test_plugins::{CLAP, Editor, TestPlugins, VST3};
    use x11rb::connection::Connection;
    use x11rb::properties::WmSizeHints;
    use x11rb::protocol::xproto::{
        AtomEnum, ClientMessageEvent, ConfigureWindowAux, ConnectionExt, EventMask, MapState,
    };
    use x11rb::rust_connection::RustConnection;
    use x11rb::wrapper::ConnectionExt as _;

    use super::common::{DEVICE, Setup, setup, setup_clap, title};

    /// One entry per format, for each test.
    macro_rules! both {
        ($($name:ident),+) => {
            [$(
                (concat!(stringify!($name), "::clap"), (|| $name(&CLAP)) as fn()),
                (concat!(stringify!($name), "::vst3"), (|| $name(&VST3)) as fn()),
            )+]
        };
    }

    pub fn main() {
        let mut tests = both![
            opening_shows_a_window,
            resizing_reaches_the_plugin,
            a_new_window_floats_and_can_be_resized_later,
            asking_for_the_same_size_leaves_the_window_alone,
            the_plugin_resizes_its_window,
            a_fixed_editor_stays_its_size,
            the_user_closes_the_window,
            closing_the_device_closes_it,
            a_reloaded_plugin_opens_again,
            two_windows_of_one_plugin
        ]
        .to_vec();
        // CLAP only: VST3 has no floating windows.
        tests.push(("a_floating_editor", a_floating_editor));
        tests.push((
            "an_idle_plugin_processes_while_its_editor_is_open",
            an_idle_plugin_processes_while_its_editor_is_open,
        ));
        // VST3 only: a CLAP plugin's window and processor share their values.
        tests.push((
            "the_controller_follows_automation_while_its_window_is_open",
            the_controller_follows_automation_while_its_window_is_open,
        ));
        run_tests(&tests, &[("without_a_display", without_a_display)]);
    }

    fn is_loaded(state: RackState) -> bool {
        matches!(state, RackState::Loaded { .. })
    }

    struct Display {
        connection: RustConnection,
        root: u32,
    }

    impl Display {
        fn connect() -> Self {
            let (connection, screen) = x11rb::connect(None).unwrap();
            let root = connection.setup().roots[screen].root;
            Self { connection, root }
        }

        fn atom(&self, name: &str) -> u32 {
            let request = self.connection.intern_atom(false, name.as_bytes());
            request.unwrap().reply().unwrap().atom
        }

        fn find(&self, title: &str) -> Option<u32> {
            let name = self.atom("_NET_WM_NAME");
            let tree = self.connection.query_tree(self.root).unwrap();
            tree.reply().unwrap().children.into_iter().find(|&window| {
                self.connection
                    .get_property(false, window, name, AtomEnum::ANY, 0, 1024)
                    .unwrap()
                    .reply()
                    .is_ok_and(|property| property.value == title.as_bytes())
            })
        }

        fn window(&self, setup: &Setup) -> u32 {
            self.find(&title(&setup.bundle)).expect("no window")
        }

        fn size(&self, window: u32) -> (u32, u32) {
            let geometry = self.connection.get_geometry(window).unwrap();
            let geometry = geometry.reply().unwrap();
            (geometry.width.into(), geometry.height.into())
        }

        /// The smallest and the largest size the window may have.
        fn limits(&self, window: u32) -> [Option<(i32, i32)>; 2] {
            let hints = WmSizeHints::get_normal_hints(&self.connection, window).unwrap();
            let hints = hints.reply().unwrap().unwrap();
            [hints.min_size, hints.max_size]
        }

        fn resize(&self, window: u32, width: u32, height: u32) {
            let changes = ConfigureWindowAux::new().width(width).height(height);
            self.connection
                .configure_window(window, &changes)
                .unwrap()
                .check()
                .unwrap();
        }
    }

    fn opening_shows_a_window(plugins: &'static TestPlugins) {
        let display = Display::connect();
        let mut setup = setup(plugins, Editor::Plain);
        assert_eq!(setup.editor(), Some(EditorState::Closed));

        setup.open();

        let window = display.window(&setup);
        let attributes = display.connection.get_window_attributes(window).unwrap();
        assert_eq!(attributes.reply().unwrap().map_state, MapState::VIEWABLE);
        assert_eq!(display.size(window), EDITOR_SIZE);
        let order: &[&str] = match plugins.format {
            PluginFormat::Clap => &[
                "create embedded",
                "set_scale 1",
                "get_size",
                "set_parent",
                "show",
            ],
            // It is asked for its size again once it is in the window, and has no `show`.
            PluginFormat::Vst3 => &[
                "create embedded",
                "set_scale 1",
                "get_size",
                "set_parent",
                "get_size",
            ],
        };
        assert_eq!(setup.calls(), order);
        for name in [
            "_NET_WM_PING",
            "_NET_WM_STATE",
            "_NET_WORKAREA",
            "WM_CHANGE_STATE",
            "WM_STATE",
            "WM_TAKE_FOCUS",
        ] {
            let request = display.connection.intern_atom(true, name.as_bytes());
            assert_ne!(request.unwrap().reply().unwrap().atom, 0, "{name}");
        }
    }

    fn resizing_reaches_the_plugin(plugins: &'static TestPlugins) {
        let display = Display::connect();
        let mut setup = setup(plugins, Editor::Plain);
        setup.open();
        let window = display.window(&setup);

        display.resize(window, 507, 409);
        setup.wait("resized", |setup| {
            setup
                .calls()
                .last()
                .is_some_and(|call| call == "set_size 500 400")
        });
        setup.settle();

        let sizes = setup.calls().into_iter();
        assert_eq!(sizes.filter(|call| call.starts_with("set_size")).count(), 1);
        // The window is not forced to the plugin's size.
        assert_eq!(display.size(window), (507, 409));
    }

    /// Tiling window managers let dialogs and windows of a fixed size float.
    fn a_new_window_floats_and_can_be_resized_later(plugins: &'static TestPlugins) {
        let display = Display::connect();
        let mut setup = setup(plugins, Editor::Plain);
        setup.open();
        let window = display.window(&setup);

        let kind = display.atom("_NET_WM_WINDOW_TYPE");
        let kind = display
            .connection
            .get_property(false, window, kind, AtomEnum::ATOM, 0, 1)
            .unwrap();
        let kind = kind.reply().unwrap().value32().unwrap().next();
        assert_eq!(kind, Some(display.atom("_NET_WM_WINDOW_TYPE_DIALOG")));
        let size = Some((EDITOR_SIZE.0 as i32, EDITOR_SIZE.1 as i32));
        assert_eq!(display.limits(window), [size, size]);

        // Nothing else wakes the plugin thread.
        setup.wait("resizable", |_| {
            let [smallest, largest] = display.limits(window);
            smallest < size && largest > size
        });
        assert_eq!(display.size(window), EDITOR_SIZE);
    }

    fn asking_for_the_same_size_leaves_the_window_alone(plugins: &'static TestPlugins) {
        let display = Display::connect();
        let mut setup = setup(plugins, Editor::Plain);
        setup.open();
        let window = display.window(&setup);
        display.resize(window, 507, 409);
        setup.wait("resized", |setup| {
            setup
                .calls()
                .last()
                .is_some_and(|call| call == "set_size 500 400")
        });

        setup.perform("resize 500 400");
        setup.settle();

        assert_eq!(display.size(window), (507, 409));
    }

    fn the_plugin_resizes_its_window(plugins: &'static TestPlugins) {
        let display = Display::connect();
        let mut setup = setup(plugins, Editor::Plain);
        setup.open();
        let window = display.window(&setup);

        setup.perform("resize 640 480");
        setup.wait("resized", |_| display.size(window) == (640, 480));
        setup.settle();

        let sizes = setup.calls().into_iter();
        let sizes: Vec<_> = sizes.filter(|call| call.starts_with("set_size")).collect();
        match plugins.format {
            // It knows the size it asked for.
            PluginFormat::Clap => assert_eq!(sizes, Vec::<String>::new()),
            // VST3 has the host say that the window took it.
            PluginFormat::Vst3 => assert_eq!(sizes, ["set_size 640 480"]),
        }
    }

    fn a_fixed_editor_stays_its_size(plugins: &'static TestPlugins) {
        let display = Display::connect();
        let mut setup = setup(plugins, Editor::Fixed);
        setup.open();
        let window = display.window(&setup);

        let size = Some((EDITOR_SIZE.0 as i32, EDITOR_SIZE.1 as i32));
        assert_eq!(display.limits(window), [size, size]);

        display.resize(window, 500, 500);
        setup.settle();
        assert!(
            !setup
                .calls()
                .iter()
                .any(|call| call.starts_with("set_size"))
        );
    }

    fn the_user_closes_the_window(plugins: &'static TestPlugins) {
        let display = Display::connect();
        let mut setup = setup(plugins, Editor::Plain);
        setup.open();
        let window = display.window(&setup);

        let data = [display.atom("WM_DELETE_WINDOW"), 0, 0, 0, 0];
        let message = ClientMessageEvent::new(32, window, display.atom("WM_PROTOCOLS"), data);
        let connection = &display.connection;
        connection
            .send_event(false, window, EventMask::NO_EVENT, message)
            .unwrap();
        connection.sync().unwrap();
        setup.wait_for(EditorState::Closed);

        assert_eq!(display.find(&title(&setup.bundle)), None);
        // The view is taken out while the window is still there.
        let calls = setup.calls();
        assert_eq!(calls[calls.len() - 2..], ["hide", "destroy"]);
        assert!(!calls.iter().any(|call| call.contains("window gone")));
        assert!(setup.node.is_some(), "the plugin no longer plays");

        setup.open();
        display.window(&setup);
        setup.rack.close_editor(DEVICE);
        setup.wait_for(EditorState::Closed);
    }

    fn closing_the_device_closes_it(plugins: &'static TestPlugins) {
        let display = Display::connect();
        let mut setup = setup(plugins, Editor::Plain);
        setup.open();

        setup.rack.set_wanted(Vec::new());
        // The engine still has the node.
        setup.settle();
        assert_eq!(display.find(&title(&setup.bundle)), None);
        assert_eq!(setup.calls().last().unwrap(), "destroy");

        setup.node = None;
        setup.wait("destroyed", |setup| {
            setup
                .calls()
                .last()
                .is_some_and(|call| call == "plugin destroyed")
        });
        let calls = setup.calls();
        assert_eq!(calls.iter().filter(|call| *call == "destroy").count(), 1);
    }

    fn a_reloaded_plugin_opens_again(plugins: &'static TestPlugins) {
        let display = Display::connect();
        let mut setup = setup(plugins, Editor::Plain);
        setup.open();

        let mut request = setup.request.clone();
        request.origin.load += 1;
        setup.rack.set_wanted(vec![request]);
        setup.wait("reopened", |setup| {
            let creates = setup.calls().into_iter();
            let creates = creates.filter(|call| call == "create embedded").count();
            creates == 2 && setup.editor() == Some(EditorState::Open)
        });

        display.window(&setup);
    }

    fn two_windows_of_one_plugin(plugins: &'static TestPlugins) {
        let display = Display::connect();
        let mut setup = setup(plugins, Editor::Plain);
        let other = DeviceId::new(2);
        let mut request = setup.request.clone();
        request.device = other;
        setup.rack.set_wanted(vec![setup.request.clone(), request]);
        setup.wait("loaded", |setup| {
            setup.rack.state(other).is_some_and(is_loaded)
        });
        setup.open();
        let second = format!("Second {}", setup.bundle.display());
        setup.rack.open_editor(other, second.clone());
        setup.wait("both open", |_| display.find(&second).is_some());

        setup.rack.close_editor(DEVICE);
        setup.wait_for(EditorState::Closed);

        assert_eq!(display.find(&title(&setup.bundle)), None);
        assert!(display.find(&second).is_some());
    }

    fn a_floating_editor() {
        let display = Display::connect();
        let mut setup = setup_clap("floating");
        setup.open();

        assert_eq!(display.find(&title(&setup.bundle)), None);
        let suggest = format!("suggest_title {}", title(&setup.bundle));
        assert_eq!(setup.calls(), ["create floating", suggest.as_str(), "show"]);

        setup.perform("closed");
        setup.wait_for(EditorState::Closed);
        assert_eq!(setup.calls().last().unwrap(), "destroy");
    }

    fn an_idle_plugin_processes_while_its_editor_is_open() {
        let mut setup = setup_clap("floating");
        let edit = (DEVICE, PluginEdit::Begin { param: 0 });
        setup.perform("begin 0");
        assert_eq!(setup.flush(), []);

        setup.open();
        assert_eq!(setup.flush(), [edit]);
    }

    fn the_controller_follows_automation_while_its_window_is_open() {
        let mut setup = setup(&VST3, Editor::Plain);
        setup.open();
        let half = VST3.gain_value(-24.0);

        setup.automate(VST3.gain_param(), half);

        let call = format!("controller {} {half}", VST3.gain_param());
        setup.wait("followed", |setup| setup.calls().contains(&call));
    }

    fn without_a_display() {
        let mut setup = setup(&CLAP, Editor::Plain);
        assert_eq!(setup.editor(), Some(EditorState::Unavailable));

        setup.rack.open_editor(DEVICE, "Editor".to_owned());
        setup.settle();

        assert_eq!(setup.calls(), Vec::<String>::new());
        assert!(setup.node.is_some());
    }
}

fn main() {
    #[cfg(target_os = "linux")]
    linux::main();
}
