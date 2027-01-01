//! The plugins of the session: their states and editors.

use super::Session;
use crate::engine::render::PluginStates;
use crate::error::{CoreError, EntityKind};
use crate::plugins::states::named_states;
use daw_model::{AudioEvent, DeviceId, DeviceKind, DeviceTarget, EditCommand};
use std::thread;
use std::time::{Duration, Instant};

/// How often [`Session::wait_for_plugins`] looks.
const PLUGIN_POLL: Duration = Duration::from_millis(10);

/// How long saving and exporting wait for the plugins to give their state.
const CAPTURE_DEADLINE: Duration = Duration::from_secs(5);

impl Session {
    /// Reads the states the project names that the session does not hold yet. One that is
    /// missing or damaged is left out: the project still opens.
    pub(super) fn load_named_states(&mut self) {
        for sha256 in named_states(&self.state) {
            if self.plugin_states.get(sha256).is_some() {
                continue;
            }
            match self.project.read_state(sha256) {
                Ok(Some(bytes)) => {
                    if let Err(error) = self.plugin_states.insert(bytes) {
                        tracing::warn!(%sha256, %error, "could not keep a plugin state");
                    }
                }
                Ok(None) => tracing::warn!(%sha256, "a plugin state is missing or damaged"),
                Err(error) => tracing::warn!(%sha256, %error, "could not read a plugin state"),
            }
        }
    }

    /// Starts a third-party device's plugin from `bytes`. This is an edit like any other.
    ///
    /// # Errors
    ///
    /// Fails when the state is over the size limit, or the device is not a plugin.
    pub fn load_state(&mut self, device: DeviceId, bytes: Vec<u8>) -> Result<(), CoreError> {
        self.ensure_writable()?;
        let sha256 = self.plugin_states.insert(bytes)?;
        self.apply(EditCommand::DeviceLoadState { device, sha256 })?;
        Ok(())
    }

    /// The state a third-party device's plugin starts from.
    ///
    /// # Errors
    ///
    /// Fails when the device is not a plugin, no state was ever loaded into it, or the project
    /// file lost the state.
    pub fn device_state(&self, device: DeviceId) -> Result<&[u8], CoreError> {
        let instance = self
            .state
            .devices
            .get(&device)
            .ok_or_else(|| CoreError::not_found(EntityKind::Device, device.get()))?;
        let DeviceKind::External(external) = &instance.kind else {
            return Err(CoreError::NotAPlugin(device.get()));
        };
        let sha256 = external
            .state
            .sha256
            .as_deref()
            .ok_or(CoreError::NoState(device.get()))?;
        self.plugin_states
            .get(sha256)
            .ok_or_else(|| CoreError::StateNotFound(sha256.to_owned()))
    }

    /// The plugin states the project's devices start from, saved or not, for a render on
    /// another thread.
    #[must_use]
    pub fn plugin_states(&self) -> PluginStates {
        named_states(&self.state)
            .into_iter()
            .filter_map(|sha256| Some((sha256.to_owned(), self.plugin_states.share(sha256)?)))
            .collect()
    }

    /// The name of a plugin's own window: where the device is and what it is called.
    pub(super) fn editor_title(&self, device: DeviceId) -> Result<String, CoreError> {
        let instance = self
            .state
            .devices
            .get(&device)
            .ok_or_else(|| CoreError::not_found(EntityKind::Device, device.get()))?;
        if !matches!(instance.kind, DeviceKind::External(_)) {
            return Err(CoreError::NotAPlugin(device.get()));
        }
        let owner = self.owner_name(device)?;
        Ok(format!("{owner} \u{2014} {}", instance.name))
    }

    /// The name of the track or group whose chain holds `device`, however deep in
    /// containers, else "Master".
    fn owner_name(&self, mut device: DeviceId) -> Result<&str, CoreError> {
        loop {
            let owner = self.state.chain_owner(device);
            match owner.ok_or_else(|| CoreError::not_found(EntityKind::Device, device.get()))? {
                DeviceTarget::Track(id) => return Ok(&self.state.tracks[&id].name),
                DeviceTarget::Group(id) => return Ok(&self.state.groups[&id].name),
                DeviceTarget::Master => return Ok("Master"),
                DeviceTarget::Chain(chain) => {
                    device = self
                        .state
                        .container_of(chain)
                        .ok_or_else(|| CoreError::not_found(EntityKind::Chain, chain.get()))?;
                }
            }
        }
    }

    /// Gives the engine the plugin nodes that are ready and takes out the ones that are not
    /// wanted. Never waits for a plugin.
    pub(super) fn update_plugins(&mut self) -> Result<(), CoreError> {
        let Some(engine) = self.engine.as_mut() else {
            return Ok(());
        };
        self.plugins
            .update(engine, &self.state, &self.plugin_states)
    }

    /// Whether third-party plugins are loaded for playback and export. On by default.
    ///
    /// A running engine loads or unloads them at once.
    ///
    /// # Errors
    ///
    /// Fails when the engine cannot be synced.
    pub fn set_play_plugins(&mut self, play: bool) -> Result<(), CoreError> {
        self.plugins.set_play(play);
        self.update_plugins()
    }

    /// Reads the plugin catalog again, for a scan made since the project was opened.
    ///
    /// # Errors
    ///
    /// Fails when the engine cannot be synced.
    pub fn reread_plugin_catalog(&mut self) -> Result<(), CoreError> {
        self.plugins.reread_catalog();
        self.update_plugins()
    }

    /// The state a third-party device has now: what its loaded plugin saves, or what the
    /// device starts from when it is not loaded. May wait a few seconds for the plugin.
    ///
    /// # Errors
    ///
    /// Fails when the device is not there, is not a third-party one, or has no state.
    pub fn current_state(&mut self, device: DeviceId) -> Result<Vec<u8>, CoreError> {
        self.capture_plugins();
        if let Some(captured) = self.plugins.captured(&self.state).remove(&device) {
            return Ok(captured.to_vec());
        }
        self.device_state(device).map(<[u8]>::to_vec)
    }

    /// Reads the plugins whose windows are open, so that changes they did not report count.
    /// For just before the project is left. May wait a few seconds for them.
    pub fn read_open_editors(&mut self) {
        let deadline = Instant::now() + CAPTURE_DEADLINE;
        self.plugins.rescan_open_editors();
        // A plugin read too soon after an edit is read again.
        while Instant::now() < deadline && self.plugins.wait_rescans(self.engine.as_mut(), deadline)
        {
            self.settle_editors();
        }
    }

    /// Turns a third-party device's plugin off, as after a crash. [`RuntimeAction::PluginRetry`](daw_model::RuntimeAction::PluginRetry)(daw_model::RuntimeAction::PluginRetry)
    /// turns it on again.
    ///
    /// # Errors
    ///
    /// Fails when the engine cannot be synced.
    pub fn turn_plugin_off(&mut self, device: DeviceId) -> Result<(), CoreError> {
        self.plugins.disable(device);
        self.update_plugins()
    }

    /// Waits until no plugin is still loading, so playback starts with all of them. Returns
    /// what happened meanwhile. Returns at once without an engine.
    ///
    /// # Errors
    ///
    /// Returns [`CoreError::PluginNotResponding`] when the deadline passes, and the errors of
    /// [`Session::poll_audio`].
    pub fn wait_for_plugins(&mut self, deadline: Instant) -> Result<Vec<AudioEvent>, CoreError> {
        let mut events = Vec::new();
        loop {
            events.extend(self.poll_audio()?);
            let Some(plugin) = self.plugins.loading(&self.state) else {
                return Ok(events);
            };
            if self.engine.is_none() {
                return Ok(events);
            }
            if Instant::now() >= deadline {
                return Err(CoreError::PluginNotResponding { plugin });
            }
            thread::sleep(PLUGIN_POLL);
        }
    }

    /// Waits for the current state of every plugin, for up to 5 s, and takes in what was done
    /// in their editors until then.
    pub(super) fn capture_plugins(&mut self) {
        let deadline = Instant::now() + CAPTURE_DEADLINE;
        self.plugins.capture_now(self.engine.as_mut(), deadline);
        self.settle_editors();
    }
}
