//! A test plugin with an editor, in a rack.

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant};

use assert_no_alloc::assert_no_alloc;
use daw_dsp::{AudioProcessor, Event, EventBuffer, ProcessConfig};
use daw_model::{DeviceCategory, DeviceId, EditorState, ParamId, PluginStateRef};
use daw_plugin_host::{
    NodeRequest, PluginAudioNode, PluginEdit, PluginHost, PluginRack, RackChange, RackState,
};
use daw_test_plugins::{CLAP, Editor, TestPlugins};
use tempfile::TempDir;

pub const DEVICE: DeviceId = DeviceId::new(1);
const CONFIG: ProcessConfig = ProcessConfig {
    sample_rate: 48_000.0,
    max_block_size: 512,
    input_channels: 2,
    output_channels: 2,
};

pub struct Setup {
    pub rack: PluginRack,
    pub bundle: PathBuf,
    pub request: NodeRequest,
    pub node: Option<Box<PluginAudioNode>>,
    pub plugins: &'static TestPlugins,
    _dir: TempDir,
}

/// The gain with a window of 400 by 300.
pub fn setup(plugins: &'static TestPlugins, editor: Editor) -> Setup {
    setup_gain(plugins, plugins.editor(editor))
}

/// CLAP, with a gain that only its file name picks, such as `floating`.
pub fn setup_clap(stem: &str) -> Setup {
    setup_gain(&CLAP, (stem, CLAP.gain))
}

fn setup_gain(plugins: &'static TestPlugins, (stem, plugin_id): (&str, &str)) -> Setup {
    let dir = TempDir::new().unwrap();
    let bundle = plugins.install(dir.path(), stem).unwrap();
    let request = NodeRequest {
        device: DEVICE,
        name: "Test".to_owned(),
        bundle: bundle.clone(),
        plugin_id: plugin_id.to_owned(),
        category: DeviceCategory::Effect,
        state: None,
        origin: PluginStateRef::default(),
        params: Vec::new(),
        side_inputs: Vec::new(),
        has_editor: true,
    };
    let mut setup = Setup {
        rack: PluginRack::new(CONFIG, None),
        bundle,
        request: request.clone(),
        node: None,
        plugins,
        _dir: dir,
    };
    setup.rack.set_wanted(vec![request]);
    setup.wait("loaded", |setup| setup.node.is_some());
    setup
}

impl Drop for Setup {
    /// The node goes before the rack, which waits for its instances to close. So nothing writes
    /// into the folder while it is removed.
    fn drop(&mut self) {
        self.node = None;
    }
}

impl Setup {
    pub fn wait(&mut self, what: &str, mut done: impl FnMut(&mut Self) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            for change in self.rack.poll() {
                match change {
                    RackChange::Ready { mut node, .. } => {
                        node.prepare(CONFIG);
                        self.node = Some(node);
                    }
                    RackChange::Withdraw { .. } => self.node = None,
                    RackChange::EditorFailed { reason, .. } => panic!("{reason}"),
                    _ => {}
                }
            }
            if done(self) {
                return;
            }
            assert!(Instant::now() < deadline, "not {what}: {:?}", self.calls());
            sleep(Duration::from_millis(5));
        }
    }

    pub fn editor(&self) -> Option<EditorState> {
        match self.rack.state(DEVICE) {
            Some(RackState::Loaded { editor, .. }) => Some(editor),
            _ => None,
        }
    }

    pub fn wait_for(&mut self, state: EditorState) {
        self.wait(&format!("{state:?}"), |setup| setup.editor() == Some(state));
    }

    pub fn open(&mut self) {
        self.rack.open_editor(DEVICE, title(&self.bundle));
        self.wait_for(EditorState::Open);
    }

    /// What an engine does in each callback while nothing plays.
    pub fn flush(&mut self) -> Vec<(DeviceId, PluginEdit)> {
        let node = self.node.as_mut().unwrap();
        let nothing = EventBuffer::new(0);
        assert!(assert_no_alloc(|| node.flush(&nothing)));
        self.rack.take_edits()
    }

    /// What an engine does with a lane's new value while nothing plays.
    pub fn automate(&mut self, param: u32, value: f64) {
        let mut events = EventBuffer::new(1);
        let change = Event::ParamChange {
            offset: 0,
            param: ParamId::Plugin(param),
            value,
        };
        events.push(change).unwrap();
        let node = self.node.as_mut().unwrap();
        assert!(assert_no_alloc(|| node.flush(&events)));
    }

    pub fn calls(&self) -> Vec<String> {
        self.plugins.calls(&self.bundle)
    }

    pub fn perform(&self, commands: &str) {
        self.plugins.perform(&self.bundle, commands).unwrap();
    }

    /// Waits until the plugin thread has done everything asked so far.
    pub fn settle(&self) {
        for _ in 0..3 {
            let deadline = Instant::now() + Duration::from_secs(20);
            PluginHost::global().flush(deadline).unwrap();
            sleep(Duration::from_millis(20));
        }
    }
}

/// Unique to each test, because closed windows of others may linger.
pub fn title(bundle: &Path) -> String {
    format!("Bass \u{2014} {}", bundle.display())
}
