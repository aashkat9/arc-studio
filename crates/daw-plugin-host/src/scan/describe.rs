//! What reading a plugin's description takes in every format. Everything a plugin reports is
//! untrusted, so text is cleaned, lengths are capped and unusable numbers dropped.

use daw_model::PluginRole;

pub(crate) const MAX_TEXT_CHARS: usize = 256;
pub(crate) const MAX_PLUGINS: usize = 2_000;
pub(crate) const MAX_PORTS: u32 = 64;
pub(crate) const MAX_FEATURES: usize = 64;
pub(crate) const MAX_PARAMS: u32 = 10_000;

/// Which kinds of ports a plugin has.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Ports {
    pub(crate) notes_in: bool,
    pub(crate) audio_in: bool,
    pub(crate) audio_out: bool,
}

/// The role of a plugin that does not say what it is, `None` when a chain has no place for it.
pub(crate) fn role_of_ports(ports: Ports) -> Option<PluginRole> {
    if !ports.audio_out {
        return None;
    }
    if ports.audio_in {
        return Some(PluginRole::Effect);
    }
    ports.notes_in.then_some(PluginRole::Generator)
}

/// Printable text of a sensible length, out of whatever bytes a plugin sent.
pub(crate) fn clean(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_TEXT_CHARS)
        .collect()
}
