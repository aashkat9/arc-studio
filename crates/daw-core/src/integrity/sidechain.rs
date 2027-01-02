//! What may feed a side input without the signal flowing in a circle, and how to name it. The
//! project check and the menus ask the same question, [`closes_loop`], so they agree.

use std::collections::{BTreeMap, BTreeSet};

use daw_model::{
    ChainId, DeviceId, DeviceKind, DeviceTarget, LayoutItem, MixerChannel, ProjectState,
    SidechainEdge, SidechainSource,
};

use super::routing::channels_feeding;

/// The track or group a device is on, however deep in containers. `None` on the master.
#[must_use]
pub fn channel_of_device(state: &ProjectState, mut device: DeviceId) -> Option<MixerChannel> {
    loop {
        match state.chain_owner(device)? {
            DeviceTarget::Track(track) => return Some(MixerChannel::Track(track)),
            DeviceTarget::Group(group) => return Some(MixerChannel::Group(group)),
            DeviceTarget::Master => return None,
            DeviceTarget::Chain(chain) => device = state.container_of(chain)?,
        }
    }
}

/// The track or group a source is on. `None` only for a chain on the master.
#[must_use]
pub fn channel_of_source(state: &ProjectState, source: SidechainSource) -> Option<MixerChannel> {
    match source {
        SidechainSource::Track(track) => Some(MixerChannel::Track(track)),
        SidechainSource::Group(group) => Some(MixerChannel::Group(group)),
        SidechainSource::Chain(chain) => channel_of_device(state, state.container_of(chain)?),
    }
}

/// The devices of a channel, or of the master for `None`.
fn devices_of(state: &ProjectState, channel: Option<MixerChannel>) -> &[DeviceId] {
    let devices = match channel {
        None => Some(&state.master.device_chain),
        Some(MixerChannel::Track(id)) => state.tracks.get(&id).map(|track| &track.device_chain),
        Some(MixerChannel::Group(id)) => state.groups.get(&id).map(|group| &group.device_chain),
    };
    devices.map_or(&[], Vec::as_slice)
}

/// The chains inside a device chain, depth first in list order, with how deep each one is
/// (0 first).
#[must_use]
pub fn chains_within(state: &ProjectState, target: DeviceTarget) -> Vec<(ChainId, usize)> {
    let devices = match target {
        DeviceTarget::Master => devices_of(state, None),
        DeviceTarget::Track(id) => devices_of(state, Some(MixerChannel::Track(id))),
        DeviceTarget::Group(id) => devices_of(state, Some(MixerChannel::Group(id))),
        DeviceTarget::Chain(id) => state
            .chains
            .get(&id)
            .map_or(&[][..], |chain| &chain.devices),
    };
    let mut found = Vec::new();
    push_chains(state, devices, 0, &mut found);
    found
}

fn push_chains(
    state: &ProjectState,
    devices: &[DeviceId],
    depth: usize,
    found: &mut Vec<(ChainId, usize)>,
) {
    for device in devices {
        let Some(DeviceKind::Container(container)) =
            state.devices.get(device).map(|device| &device.kind)
        else {
            continue;
        };
        for &id in &container.chains {
            found.push((id, depth));
            if let Some(chain) = state.chains.get(&id) {
                push_chains(state, &chain.devices, depth + 1, found);
            }
        }
    }
}

/// Where sound is at one point of a channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Step {
    Device(DeviceId),
    ChainEnd(ChainId),
}

/// Adds the connections of one device chain that gets its sound from `before`, and returns
/// where its sound comes out.
fn walk(
    state: &ProjectState,
    devices: &[DeviceId],
    mut before: Option<Step>,
    edges: &mut Vec<(Step, Step)>,
) -> Option<Step> {
    for &id in devices {
        let here = Step::Device(id);
        match state.devices.get(&id).map(|device| &device.kind) {
            Some(DeviceKind::Container(container)) => {
                for &chain in &container.chains {
                    let inside = state.chains.get(&chain);
                    let devices = inside.map_or(&[][..], |chain| &chain.devices);
                    let end = walk(state, devices, before, edges);
                    edges.extend(end.map(|end| (end, Step::ChainEnd(chain))));
                    edges.push((Step::ChainEnd(chain), here));
                }
            }
            _ => edges.extend(before.map(|before| (before, here))),
        }
        before = Some(here);
    }
    before
}

/// Whether the sound of `receiver` reaches the end of `chain`, both on `channel`.
fn reaches_chain(
    state: &ProjectState,
    channel: Option<MixerChannel>,
    receiver: DeviceId,
    chain: ChainId,
) -> bool {
    let mut edges = Vec::new();
    walk(state, devices_of(state, channel), None, &mut edges);
    for tap in &state.routing.sidechains {
        if let SidechainSource::Chain(source) = tap.from {
            edges.push((Step::ChainEnd(source), Step::Device(tap.to_device)));
        }
    }
    let mut targets: BTreeMap<Step, Vec<Step>> = BTreeMap::new();
    for (from, to) in edges {
        targets.entry(from).or_default().push(to);
    }

    let mut seen = BTreeSet::new();
    let mut pending = vec![Step::Device(receiver)];
    while let Some(step) = pending.pop() {
        for &next in targets.get(&step).into_iter().flatten() {
            if seen.insert(next) {
                pending.push(next);
            }
        }
    }
    seen.contains(&Step::ChainEnd(chain))
}

/// Whether feeding `receiver` from `source` would close a circle: whether the receiver's
/// sound already reaches the source. A bypassed device counts like any other, so that
/// turning it on again can never fail.
pub(super) fn closes_loop(
    state: &ProjectState,
    source: SidechainSource,
    receiver: DeviceId,
) -> bool {
    let from = channel_of_source(state, source);
    let to = channel_of_device(state, receiver);
    if from != to {
        // Nothing leaves the master, and everything feeds it.
        let Some(to) = to else { return false };
        return from.is_none_or(|from| channels_feeding(state, from).contains(&to));
    }
    match source {
        // A channel's own output comes after every device on it.
        SidechainSource::Track(_) | SidechainSource::Group(_) => true,
        SidechainSource::Chain(chain) => reaches_chain(state, from, receiver, chain),
    }
}

/// What may feed `device` without a loop: groups and tracks in project order, each followed by
/// its chains, then the chains of the master.
#[must_use]
pub fn sidechain_sources(state: &ProjectState, device: DeviceId) -> Vec<SidechainSource> {
    let mut channels = Vec::new();
    for item in &state.layout {
        match item {
            LayoutItem::Track(track) => channels.push(MixerChannel::Track(*track)),
            LayoutItem::Group(id) => {
                channels.push(MixerChannel::Group(*id));
                let tracks = state.groups.get(id).map(|group| group.tracks.as_slice());
                let tracks = tracks.into_iter().flatten();
                channels.extend(tracks.map(|track| MixerChannel::Track(*track)));
            }
        }
    }
    let chain_source = |(chain, _)| SidechainSource::Chain(chain);
    let mut sources = Vec::new();
    for channel in channels {
        let target = match channel {
            MixerChannel::Track(id) => DeviceTarget::Track(id),
            MixerChannel::Group(id) => DeviceTarget::Group(id),
        };
        sources.push(SidechainSource::from(channel));
        sources.extend(chains_within(state, target).into_iter().map(chain_source));
    }
    let master = chains_within(state, DeviceTarget::Master);
    sources.extend(master.into_iter().map(chain_source));
    sources.retain(|&source| !closes_loop(state, source, device));
    sources
}

/// The sidechains taken directly from `source`, in list order.
#[must_use]
pub fn sidechains_from(state: &ProjectState, source: SidechainSource) -> Vec<&SidechainEdge> {
    state
        .routing
        .sidechains
        .iter()
        .filter(|tap| tap.from == source)
        .collect()
}

/// A channel's or chain's name, with everything above a chain named too.
fn place_name(state: &ProjectState, target: DeviceTarget) -> String {
    let name = match target {
        DeviceTarget::Master => Some("Master".to_owned()),
        DeviceTarget::Track(id) => state.tracks.get(&id).map(|track| track.name.clone()),
        DeviceTarget::Group(id) => state.groups.get(&id).map(|group| group.name.clone()),
        DeviceTarget::Chain(id) => state.chains.get(&id).map(|chain| {
            let owner = state
                .container_of(id)
                .and_then(|container| state.chain_owner(container));
            match owner {
                Some(owner) => format!("{} › {}", place_name(state, owner), chain.name),
                None => chain.name.clone(),
            }
        }),
    };
    name.unwrap_or_default()
}

/// "Bass", or "Drums › Kick" for a chain.
#[must_use]
pub fn sidechain_source_name(state: &ProjectState, source: SidechainSource) -> String {
    let target = match source {
        SidechainSource::Track(id) => DeviceTarget::Track(id),
        SidechainSource::Group(id) => DeviceTarget::Group(id),
        SidechainSource::Chain(id) => DeviceTarget::Chain(id),
    };
    place_name(state, target)
}

/// "Bass", "Drums › Snare" for a device in a chain, or "Master".
#[must_use]
pub fn device_place_name(state: &ProjectState, device: DeviceId) -> String {
    state
        .chain_owner(device)
        .map(|owner| place_name(state, owner))
        .unwrap_or_default()
}

#[cfg(test)]
pub(crate) mod tests {
    use daw_model::{
        DeviceCategory, EditCommand, ExternalDevice, GroupId, OutputTarget, PluginFormat, TrackId,
    };

    use super::*;
    use crate::error::CoreError;
    use crate::integrity;

    /// A third-party device that no machine has.
    pub(crate) fn plugin(category: DeviceCategory) -> ExternalDevice {
        ExternalDevice {
            format: PluginFormat::Clap,
            plugin_id: "test.absent".to_owned(),
            plugin_name: "RF-76 COMP".to_owned(),
            vendor: String::new(),
            plugin_version: "1.0".to_owned(),
            category,
            bundle_hint: None,
            state: Default::default(),
            params: Default::default(),
            pinned_params: Vec::new(),
            overlapping_notes: None,
        }
    }

    /// A project built by commands, each checked as the session checks it.
    pub(crate) struct Project(pub(crate) ProjectState);

    impl Project {
        pub(crate) fn new() -> Self {
            Self(ProjectState::new(48_000, 120.0).unwrap())
        }

        pub(crate) fn apply(&mut self, command: EditCommand) -> Result<u64, CoreError> {
            let mut after = self.0.clone();
            let applied = crate::edit::execute(&mut after, command, None, None)?;
            integrity::check_changes(&self.0, &after)?;
            self.0 = after;
            Ok(applied.created.unwrap_or_default())
        }

        pub(crate) fn run(&mut self, command: EditCommand) -> u64 {
            self.apply(command).unwrap()
        }

        pub(crate) fn track(&mut self, name: &str) -> TrackId {
            TrackId::new(self.run(EditCommand::TrackAdd {
                name: name.to_owned(),
                output: OutputTarget::Parent,
                kind: Default::default(),
            }))
        }

        pub(crate) fn group(&mut self, name: &str, tracks: &[TrackId]) -> GroupId {
            GroupId::new(self.run(EditCommand::GroupAdd {
                name: Some(name.to_owned()),
                tracks: tracks.to_vec(),
            }))
        }

        pub(crate) fn effect(&mut self, target: DeviceTarget) -> DeviceId {
            DeviceId::new(self.run(EditCommand::DeviceInsert {
                target,
                index: None,
                name: None,
                device: DeviceKind::External(plugin(DeviceCategory::Effect)),
            }))
        }

        /// An effect container and its first chain.
        pub(crate) fn container(&mut self, target: DeviceTarget) -> (DeviceId, ChainId) {
            let container = DeviceId::new(self.run(EditCommand::ContainerAdd {
                target,
                index: None,
                name: None,
            }));
            let Some(DeviceKind::Container(found)) =
                self.0.devices.get(&container).map(|device| &device.kind)
            else {
                panic!("not a container");
            };
            (container, found.chains[0])
        }

        pub(crate) fn chain(&mut self, container: DeviceId) -> ChainId {
            ChainId::new(self.run(EditCommand::ChainAdd {
                container,
                name: None,
                part: None,
                device: None,
            }))
        }

        pub(crate) fn feed(
            &mut self,
            from: SidechainSource,
            to_device: DeviceId,
        ) -> Result<u64, CoreError> {
            self.apply(EditCommand::RoutingSetSidechain {
                to_device,
                port: 1,
                from,
                pre_fader: true,
            })
        }
    }

    fn refused(project: &mut Project, from: SidechainSource, to: DeviceId) {
        assert!(!sidechain_sources(&project.0, to).contains(&from));
        let error = project.feed(from, to).unwrap_err();
        assert!(
            matches!(error, CoreError::SidechainSourceLoop { .. }),
            "{error}"
        );
    }

    fn allowed(project: &mut Project, from: SidechainSource, to: DeviceId) {
        assert!(sidechain_sources(&project.0, to).contains(&from));
        project.feed(from, to).unwrap();
    }

    #[test]
    fn the_table_of_loops() {
        let mut project = Project::new();
        let kick = project.track("Kick");
        let bass = project.track("Bass");
        let member = project.track("Snare");
        let drums = project.group("Drums", &[member]);
        let on_bass = project.effect(DeviceTarget::Track(bass));
        let on_kick = project.effect(DeviceTarget::Track(kick));
        let on_drums = project.effect(DeviceTarget::Group(drums));
        let on_member = project.effect(DeviceTarget::Track(member));
        let on_master = project.effect(DeviceTarget::Master);

        allowed(&mut project, SidechainSource::Track(kick), on_bass);
        allowed(&mut project, SidechainSource::Track(member), on_drums);
        refused(&mut project, SidechainSource::Group(drums), on_member);
        refused(&mut project, SidechainSource::Track(kick), on_kick);

        // Chains beside each other, on Bass.
        let before = project.effect(DeviceTarget::Track(bass));
        let (container, first) = project.container(DeviceTarget::Track(bass));
        let second = project.chain(container);
        let inside = project.effect(DeviceTarget::Chain(first));
        let beside = project.effect(DeviceTarget::Chain(second));
        let after = project.effect(DeviceTarget::Track(bass));
        let source = SidechainSource::Chain(first);
        allowed(&mut project, source, beside);
        allowed(&mut project, source, after);
        refused(&mut project, source, inside);
        refused(&mut project, source, before);
        // The two chains would feed each other.
        refused(&mut project, SidechainSource::Chain(second), inside);

        let (_, master_chain) = project.container(DeviceTarget::Master);
        refused(&mut project, SidechainSource::Chain(master_chain), on_bass);
        // On the master only a device after the chain may take it.
        refused(
            &mut project,
            SidechainSource::Chain(master_chain),
            on_master,
        );
        let after_it = project.effect(DeviceTarget::Master);
        allowed(&mut project, SidechainSource::Chain(master_chain), after_it);
    }

    #[test]
    fn channels_may_not_feed_each_others_chains() {
        let mut project = Project::new();
        let bass = project.track("Bass");
        let member = project.track("Snare");
        let drums = project.group("Drums", &[member]);
        let (_, on_drums) = project.container(DeviceTarget::Group(drums));
        let on_bass = project.effect(DeviceTarget::Track(bass));
        project
            .feed(SidechainSource::Chain(on_drums), on_bass)
            .unwrap();

        let (_, bass_chain) = project.container(DeviceTarget::Track(bass));
        let (_, other) = project.container(DeviceTarget::Group(drums));
        let receiver = project.effect(DeviceTarget::Chain(other));

        refused(&mut project, SidechainSource::Chain(bass_chain), receiver);
    }

    #[test]
    fn a_bypassed_receiver_still_counts() {
        let mut project = Project::new();
        let bass = project.track("Bass");
        let receiver = project.effect(DeviceTarget::Track(bass));
        project.run(EditCommand::DeviceSetBypass {
            device: receiver,
            bypassed: true,
        });

        refused(&mut project, SidechainSource::Track(bass), receiver);
    }

    #[test]
    fn an_empty_chain_passes_its_input_on() {
        let mut project = Project::new();
        let bass = project.track("Bass");
        let receiver = project.effect(DeviceTarget::Track(bass));
        let (_, empty) = project.container(DeviceTarget::Track(bass));

        refused(&mut project, SidechainSource::Chain(empty), receiver);
    }

    #[test]
    fn a_refused_move_names_the_sidechain() {
        let mut project = Project::new();
        let kick = project.track("Kick");
        let bass = project.track("Bass");
        let receiver = project.effect(DeviceTarget::Track(bass));
        project
            .feed(SidechainSource::Track(kick), receiver)
            .unwrap();
        let before = project.0.clone();

        let error = project
            .apply(EditCommand::TrackSetOutput {
                track: bass,
                output: OutputTarget::Bus(kick),
            })
            .unwrap_err();

        assert_eq!(
            error.to_string(),
            "Kick already feeds the sidechain of RF-76 COMP on Bass, so this would make a loop"
        );
        assert_eq!(project.0, before);
    }

    #[test]
    fn sources_are_named_with_everything_above_them() {
        let mut project = Project::new();
        let member = project.track("Snare");
        let drums = project.group("Drums", &[member]);
        let (_, outer) = project.container(DeviceTarget::Group(drums));
        let (_, inner) = project.container(DeviceTarget::Chain(outer));
        let device = project.effect(DeviceTarget::Chain(inner));

        assert_eq!(
            sidechain_source_name(&project.0, SidechainSource::Chain(inner)),
            "Drums › Chain 1 › Chain 1"
        );
        assert_eq!(
            device_place_name(&project.0, device),
            "Drums › Chain 1 › Chain 1"
        );
        assert_eq!(
            chains_within(&project.0, DeviceTarget::Group(drums)),
            [(outer, 0), (inner, 1)]
        );
    }
}
