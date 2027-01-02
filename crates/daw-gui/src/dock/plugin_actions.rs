//! What the plugin card, browser and pin list do.

use std::path::PathBuf;

use daw_model::{
    DeviceCategory, DeviceId, DeviceKind, ExternalDevice, PluginFormat, PluginInfo, RuntimeAction,
};
use iced::Task;
use iced::widget::operation;

use crate::app::{App, Message};
use crate::dialogs::on_thread;
use crate::file_dialog::{FileDialog, Purpose};

use super::plugin_popup::{Destination, PluginPopup, insert_effect, search_id};

/// The ending of a state file, which each format has its own.
fn state_extensions(format: PluginFormat) -> &'static [&'static str] {
    match format {
        PluginFormat::Clap => &["clapstate"],
        PluginFormat::Vst3 => &["vstpreset"],
    }
}

fn state_picker(
    purpose: Purpose,
    title: &'static str,
    format: PluginFormat,
    file_name: Option<String>,
) -> FileDialog {
    FileDialog {
        purpose,
        title,
        filter_name: "Plugin state".to_owned(),
        extensions: state_extensions(format),
        folder: None,
        file_name,
    }
}

impl App {
    /// The scan's entry for an installed plugin.
    pub(crate) fn plugin_info(&self, format: PluginFormat, plugin_id: &str) -> Option<&PluginInfo> {
        self.plugin_catalog.find(format, plugin_id)
    }

    pub(super) fn open_plugin_popup(&mut self, popup: PluginPopup) -> Task<Message> {
        self.view.plugin_popup = Some(popup);
        operation::focus(search_id())
    }

    pub(super) fn choose_plugin(&mut self, format: PluginFormat, plugin_id: &str) {
        let Some(PluginPopup::Browser { destination, .. }) = self.view.plugin_popup else {
            return;
        };
        let Some(plugin) = self.plugin_info(format, plugin_id) else {
            return;
        };
        match destination {
            Destination::At(at) => {
                let command = insert_effect(at, plugin);
                self.view.plugin_popup = None;
                self.apply_edit(command);
            }
            Destination::NewChain(container) => {
                let device = ExternalDevice::new(plugin, DeviceCategory::Effect);
                self.view.plugin_popup = None;
                self.add_chain_to(container, Some(DeviceKind::External(device)));
            }
        }
    }

    /// Scans off the UI thread. A second request while one runs does nothing.
    pub(crate) fn rescan_plugins(&mut self) -> Task<Message> {
        self.start_scan(true)
    }

    /// Reads again, once per run of the app, the plugins an older list says too little about.
    pub(crate) fn complete_plugin_list(&mut self) -> Task<Message> {
        let plugins = &self.plugin_catalog.plugins;
        // An empty list waits for the first tick that has one, and never starts a scan itself.
        if plugins.is_empty() {
            return Task::none();
        }
        self.side_inputs_looked_for = true;
        if plugins.iter().all(|plugin| plugin.side_inputs.is_some()) {
            return Task::none();
        }
        self.start_scan(false)
    }

    /// `force` reads every plugin again, the blocked ones included.
    fn start_scan(&mut self, force: bool) -> Task<Message> {
        if self.scanning {
            return Task::none();
        }
        self.scanning = true;
        let scan = on_thread(move || {
            daw_core::scan_plugins(force)
                .map(|_| ())
                .map_err(|error| error.to_string())
        });
        Task::perform(scan, |result| {
            let result = result.unwrap_or_else(|| Err("the scan stopped".to_owned()));
            Message::PluginsScanned(result)
        })
    }

    /// Reads the plugin list the app offers from the last scan.
    pub(crate) fn reread_plugin_list(&mut self) {
        self.plugin_catalog = daw_core::plugin_catalog();
    }

    pub(crate) fn plugins_scanned(&mut self, result: Result<(), String>) {
        self.scanning = false;
        if let Err(error) = result {
            self.add_status(format!("Plugin scan: {error}"));
            return;
        }
        self.reread_plugin_list();
        self.drop_missing_picks();
        let reread = self
            .session
            .as_mut()
            .map_or(Ok(()), |session| session.reread_plugin_catalog());
        if let Err(error) = reread {
            self.add_status(format!("Plugins: {error}"));
        }
    }

    pub(super) fn run_plugin_action(&mut self, action: &RuntimeAction) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        if let Err(error) = session.run(action) {
            self.add_status(format!("Plugins: {error}"));
        }
    }

    /// The name and format of a third-party device.
    fn external_device(&self, device: DeviceId) -> Option<(&str, PluginFormat)> {
        let device = self.session.as_ref()?.state().devices.get(&device)?;
        match &device.kind {
            DeviceKind::External(external) => Some((&device.name, external.format)),
            DeviceKind::Stock(_) | DeviceKind::Container(_) => None,
        }
    }

    pub(super) fn choose_state_file(&mut self, device: DeviceId) -> Task<Message> {
        let Some((_, format)) = self.external_device(device) else {
            return Task::none();
        };
        self.state_file_device = Some(device);
        let picker = state_picker(Purpose::Open, "Load plugin state", format, None);
        self.show_file_dialog(picker, Message::PluginStateChosen)
    }

    pub(super) fn choose_state_target(&mut self, device: DeviceId) -> Task<Message> {
        let Some((name, format)) = self.external_device(device) else {
            return Task::none();
        };
        let name = format!("{name}.{}", state_extensions(format)[0]);
        self.state_file_device = Some(device);
        let picker = state_picker(Purpose::Save, "Save plugin state", format, Some(name));
        self.show_file_dialog(picker, Message::PluginStateTarget)
    }

    pub(crate) fn load_plugin_state(&mut self, path: Option<PathBuf>) {
        let device = self.state_file_device.take();
        let (Some(path), Some(device), Some(session)) = (path, device, self.session.as_mut())
        else {
            return;
        };
        let loaded = std::fs::read(&path)
            .map_err(|error| error.to_string())
            .and_then(|bytes| {
                session
                    .load_state(device, bytes)
                    .map_err(|error| error.to_string())
            });
        if let Err(error) = loaded {
            self.add_status(format!("Could not load the state: {error}"));
        }
    }

    pub(crate) fn save_plugin_state(&mut self, path: Option<PathBuf>) {
        let device = self.state_file_device.take();
        let (Some(path), Some(device), Some(session)) = (path, device, self.session.as_mut())
        else {
            return;
        };
        let saved = session
            .current_state(device)
            .map_err(|error| error.to_string())
            .and_then(|bytes| std::fs::write(&path, bytes).map_err(|error| error.to_string()));
        if let Err(error) = saved {
            self.add_status(format!("Could not save the state: {error}"));
        }
    }
}

#[cfg(test)]
mod tests {
    use daw_model::{
        DeviceCategory, DeviceId, DeviceKind, DeviceTarget, EditCommand, ExternalDevice,
        PluginCatalog, PluginInfo,
    };
    use tempfile::TempDir;

    use crate::app::Message;
    use crate::app::tests::app_with_project;

    #[test]
    fn a_second_rescan_is_ignored_while_one_runs() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        app.scanning = true;

        assert_eq!(app.rescan_plugins().units(), 0);
    }

    fn catalog_of(plugin: PluginInfo) -> PluginCatalog {
        PluginCatalog {
            plugins: vec![plugin],
            blocked: Vec::new(),
        }
    }

    #[test]
    fn a_list_without_side_inputs_is_completed_once() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        app.plugin_catalog = catalog_of(absent_plugin());

        assert_eq!(app.complete_plugin_list().units(), 1);
        app.plugins_scanned(Err("the scan stopped".to_owned()));

        assert!(app.side_inputs_looked_for, "so the tick asks no more");
        drop(app.update(Message::Tick));
        assert!(!app.scanning);
    }

    #[test]
    fn a_complete_or_empty_list_starts_no_scan() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);

        assert_eq!(app.complete_plugin_list().units(), 0);
        assert!(!app.side_inputs_looked_for, "a list may still arrive");

        let mut plugin = absent_plugin();
        plugin.side_inputs = Some(Vec::new());
        app.plugin_catalog = catalog_of(plugin);
        assert_eq!(app.complete_plugin_list().units(), 0);
        assert!(!app.scanning);
    }

    #[test]
    fn a_state_file_loads_into_the_device_and_saves_back() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let insert = EditCommand::DeviceInsert {
            target: DeviceTarget::Master,
            index: None,
            name: None,
            // Not installed, so its state is stored and handed back untouched.
            device: DeviceKind::External(ExternalDevice::new(
                &absent_plugin(),
                DeviceCategory::Effect,
            )),
        };
        let session = app.session.as_mut().unwrap();
        let device = DeviceId::new(session.apply(insert).unwrap().created.unwrap());
        let (from, to) = (dir.path().join("in"), dir.path().join("out"));
        std::fs::write(&from, b"state").unwrap();

        app.state_file_device = Some(device);
        app.load_plugin_state(Some(from));
        app.state_file_device = Some(device);
        app.save_plugin_state(Some(to.clone()));

        assert_eq!(std::fs::read(to).unwrap(), b"state");
    }

    fn absent_plugin() -> PluginInfo {
        serde_json::from_value(serde_json::json!({
            "id": "test.absent", "name": "Absent", "vendor": "", "version": "1",
            "description": "", "role": "effect", "features": [],
            "format": "clap", "bundle_path": "/x.clap", "audio_inputs": [], "audio_outputs": [],
            "receives_midi": false, "has_gui": false, "params": [],
        }))
        .unwrap()
    }

    #[test]
    fn open_without_plugins_loads_none() {
        let dir = TempDir::new().unwrap();
        let mut app = app_with_project(&dir);
        let file = app.session.as_ref().unwrap().file().to_path_buf();

        app.open_without_plugins(&file);

        let session = app.session.as_mut().unwrap();
        assert!(!session.render_options().play_plugins);
    }
}
