//! What an edit would disconnect from things that stay in the project. The front ends ask
//! before they remove something. Comparing two states means that no list of the commands that
//! remove things can fall out of date.

use std::fmt;

use daw_model::{
    GroupId, LayoutItem, MixerChannel, OutputTarget, ProjectState, SidechainSource, TrackId,
};

use super::sidechain::device_place_name;

/// A connection that goes although what used it stays.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LostConnection {
    /// A plugin's side input loses its source.
    Sidechain {
        /// The plugin's name.
        device: String,
        /// Where it is.
        place: String,
    },
    /// A track or group goes somewhere else.
    Output {
        /// Its name.
        channel: String,
        /// Where it goes now.
        to: String,
    },
    /// A track or group no longer sends to a bus.
    Send {
        /// The sender's name.
        from: String,
        /// The bus's name.
        to: String,
    },
    /// The tracks of a removed group were heard on a bus through the group's send.
    GroupSend {
        /// The bus's name.
        to: String,
    },
}

impl fmt::Display for LostConnection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LostConnection::Sidechain { device, place } => {
                write!(f, "{device} on {place} loses its sidechain")
            }
            LostConnection::Output { channel, to } => {
                write!(f, "{channel} will output to {to} instead")
            }
            LostConnection::Send { from, to } => write!(f, "{from} loses its send to {to}"),
            LostConnection::GroupSend { to } => {
                write!(f, "Its tracks lose the group's send to {to}")
            }
        }
    }
}

fn channel_exists(state: &ProjectState, channel: MixerChannel) -> bool {
    match channel {
        MixerChannel::Track(id) => state.tracks.contains_key(&id),
        MixerChannel::Group(id) => state.groups.contains_key(&id),
    }
}

fn channel_name(state: &ProjectState, channel: MixerChannel) -> String {
    let name = match channel {
        MixerChannel::Track(id) => state.tracks.get(&id).map(|track| track.name.clone()),
        MixerChannel::Group(id) => state.groups.get(&id).map(|group| group.name.clone()),
    };
    name.unwrap_or_default()
}

fn track_name(state: &ProjectState, track: TrackId) -> String {
    channel_name(state, MixerChannel::Track(track))
}

fn output_setting(state: &ProjectState, channel: MixerChannel) -> Option<OutputTarget> {
    match channel {
        MixerChannel::Track(id) => state.tracks.get(&id).map(|track| track.output),
        MixerChannel::Group(id) => state.groups.get(&id).map(|group| group.output),
    }
}

/// What is disconnected in `after` although the thing that used it is still there. Sidechains
/// come first, then outputs, then sends, each in the order `before` lists them.
#[must_use]
pub fn lost_connections(before: &ProjectState, after: &ProjectState) -> Vec<LostConnection> {
    let mut lost = lost_sidechains(before, after);
    lost.extend(lost_outputs(before, after));
    lost.extend(lost_sends(before, after));
    lost
}

fn lost_sidechains(before: &ProjectState, after: &ProjectState) -> Vec<LostConnection> {
    let mut lost = Vec::new();
    for tap in &before.routing.sidechains {
        let source_stays = match tap.from {
            SidechainSource::Track(id) => after.tracks.contains_key(&id),
            SidechainSource::Group(id) => after.groups.contains_key(&id),
            SidechainSource::Chain(id) => after.chains.contains_key(&id),
        };
        let has_another = after
            .routing
            .sidechains
            .iter()
            .any(|found| found.to_device == tap.to_device && found.port == tap.port);
        if source_stays || has_another || !after.devices.contains_key(&tap.to_device) {
            continue;
        }
        lost.push(LostConnection::Sidechain {
            device: before
                .devices
                .get(&tap.to_device)
                .map(|device| device.name.clone())
                .unwrap_or_default(),
            place: device_place_name(before, tap.to_device),
        });
    }
    lost
}

/// Every track and group in display order, a group before its tracks.
fn channels(state: &ProjectState) -> Vec<MixerChannel> {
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
    channels
}

/// Whether `channel` was heard on a bus that stays, through a group that is gone.
fn loses_its_groups_bus(
    before: &ProjectState,
    after: &ProjectState,
    channel: MixerChannel,
) -> bool {
    let MixerChannel::Track(track) = channel else {
        return false;
    };
    let Some(group) = before.group_of(track) else {
        return false;
    };
    let Some(OutputTarget::Bus(bus)) = before.groups.get(&group).map(|group| group.output) else {
        return false;
    };
    !after.groups.contains_key(&group)
        && after.tracks.contains_key(&bus)
        && output_setting(before, channel) == Some(OutputTarget::Parent)
}

fn lost_outputs(before: &ProjectState, after: &ProjectState) -> Vec<LostConnection> {
    let mut lost = Vec::new();
    for channel in channels(before) {
        if output_setting(after, channel) != Some(OutputTarget::Parent) {
            continue;
        }
        let bus_removed = matches!(
            output_setting(before, channel),
            Some(OutputTarget::Bus(bus)) if !after.tracks.contains_key(&bus)
        );
        if !bus_removed && !loses_its_groups_bus(before, after, channel) {
            continue;
        }
        let to = after
            .output_of(channel)
            .map_or_else(|| "Master".to_owned(), |parent| channel_name(after, parent));
        lost.push(LostConnection::Output {
            channel: channel_name(before, channel),
            to,
        });
    }
    lost
}

fn group_keeps_a_track(before: &ProjectState, after: &ProjectState, group: GroupId) -> bool {
    before.groups.get(&group).is_some_and(|group| {
        group
            .tracks
            .iter()
            .any(|track| after.tracks.contains_key(track))
    })
}

fn lost_sends(before: &ProjectState, after: &ProjectState) -> Vec<LostConnection> {
    let mut lost = Vec::new();
    for send in &before.routing.sends {
        let to = || track_name(before, send.to_bus);
        let bus_stays = after.tracks.contains_key(&send.to_bus);
        if channel_exists(after, send.from) {
            if !bus_stays {
                lost.push(LostConnection::Send {
                    from: channel_name(before, send.from),
                    to: to(),
                });
            }
        } else if let MixerChannel::Group(group) = send.from
            && bus_stays
            && group_keeps_a_track(before, after, group)
        {
            lost.push(LostConnection::GroupSend { to: to() });
        }
    }
    lost
}

#[cfg(test)]
mod tests {
    use daw_model::{DeviceTarget, EditCommand, OutputTarget};

    use super::*;
    use crate::integrity::sidechain::tests::Project;

    /// What `command` loses, as the front ends print it.
    fn lost(project: &mut Project, command: EditCommand) -> Vec<String> {
        let before = project.0.clone();
        project.run(command);
        let lost = lost_connections(&before, &project.0);
        lost.iter().map(ToString::to_string).collect()
    }

    fn send(project: &mut Project, from: MixerChannel, to_bus: TrackId) {
        project.run(EditCommand::RoutingAddSend {
            from,
            to_bus,
            gain_db: 0.0,
            pre_fader: false,
        });
    }

    fn output(project: &mut Project, track: TrackId, bus: TrackId) {
        project.run(EditCommand::TrackSetOutput {
            track,
            output: OutputTarget::Bus(bus),
        });
    }

    #[test]
    fn a_removed_source_loses_the_sidechain() {
        let mut project = Project::new();
        let kick = project.track("Kick");
        let bass = project.track("Bass");
        let receiver = project.effect(DeviceTarget::Track(bass));
        project
            .feed(SidechainSource::Track(kick), receiver)
            .unwrap();

        let lost = lost(&mut project, EditCommand::TrackRemove { track: kick });

        assert_eq!(lost, ["RF-76 COMP on Bass loses its sidechain"]);
    }

    #[test]
    fn a_removed_bus_loses_outputs_and_sends() {
        let mut project = Project::new();
        let snare = project.track("Snare");
        let bus = project.track("Reverb bus");
        let vocals = project.track("Vocals");
        output(&mut project, snare, bus);
        send(&mut project, MixerChannel::Track(vocals), bus);

        let lost = lost(&mut project, EditCommand::TrackRemove { track: bus });

        assert_eq!(
            lost,
            [
                "Snare will output to Master instead",
                "Vocals loses its send to Reverb bus"
            ]
        );
    }

    #[test]
    fn a_grouped_track_falls_back_to_its_group() {
        let mut project = Project::new();
        let snare = project.track("Snare");
        let bus = project.track("Reverb bus");
        project.group("Drums", &[snare]);
        output(&mut project, snare, bus);

        let lost = lost(&mut project, EditCommand::TrackRemove { track: bus });

        assert_eq!(lost, ["Snare will output to Drums instead"]);
    }

    #[test]
    fn ungrouping_loses_the_groups_bus_and_send() {
        let mut project = Project::new();
        let snare = project.track("Snare");
        let bus = project.track("Drum bus");
        let reverb = project.track("Reverb bus");
        let group = project.group("Drums", &[snare]);
        project.run(EditCommand::GroupSetOutput {
            group,
            output: OutputTarget::Bus(bus),
        });
        send(&mut project, MixerChannel::Group(group), reverb);

        let lost = lost(&mut project, EditCommand::GroupRemove { group });

        assert_eq!(
            lost,
            [
                "Snare will output to Master instead",
                "Its tracks lose the group's send to Reverb bus"
            ]
        );
    }

    #[test]
    fn nothing_is_lost_when_both_ends_go() {
        let mut project = Project::new();
        let kick = project.track("Kick");
        let bass = project.track("Bass");
        let receiver = project.effect(DeviceTarget::Track(bass));
        project
            .feed(SidechainSource::Track(kick), receiver)
            .unwrap();
        let before = project.0.clone();

        project.run(EditCommand::TrackRemove { track: bass });
        project.run(EditCommand::TrackRemove { track: kick });

        assert_eq!(lost_connections(&before, &project.0), []);
    }

    #[test]
    fn nothing_is_lost_with_the_receiver() {
        let mut project = Project::new();
        let kick = project.track("Kick");
        let bass = project.track("Bass");
        let receiver = project.effect(DeviceTarget::Track(bass));
        project
            .feed(SidechainSource::Track(kick), receiver)
            .unwrap();

        let command = EditCommand::DeviceRemove { device: receiver };

        assert!(lost(&mut project, command).is_empty());
    }

    #[test]
    fn a_sidechain_removed_on_purpose_is_not_lost() {
        let mut project = Project::new();
        let kick = project.track("Kick");
        let snare = project.track("Snare");
        let bass = project.track("Bass");
        let receiver = project.effect(DeviceTarget::Track(bass));
        project
            .feed(SidechainSource::Track(kick), receiver)
            .unwrap();
        let before = project.0.clone();

        let command = EditCommand::RoutingRemoveSidechain {
            to_device: receiver,
            port: 1,
        };
        assert!(lost(&mut project, command).is_empty());

        // Another source, and then the first one goes.
        project.0 = before.clone();
        project
            .feed(SidechainSource::Track(snare), receiver)
            .unwrap();
        project.run(EditCommand::TrackRemove { track: kick });
        assert_eq!(lost_connections(&before, &project.0), []);
    }

    #[test]
    fn removing_a_container_loses_what_its_chains_trigger() {
        let mut project = Project::new();
        let drums = project.track("Drums");
        let bass = project.track("Bass");
        let (container, chain) = project.container(DeviceTarget::Track(drums));
        let receiver = project.effect(DeviceTarget::Track(bass));
        project
            .feed(SidechainSource::Chain(chain), receiver)
            .unwrap();

        let command = EditCommand::DeviceRemove { device: container };

        assert_eq!(
            lost(&mut project, command),
            ["RF-76 COMP on Bass loses its sidechain"]
        );
    }
}
