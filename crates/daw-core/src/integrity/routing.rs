//! Where a track may send its sound: the rules, and what a front end can offer. The two
//! must agree, so they sit together.

use super::broken;
use super::scope::Scope;
use super::sidechain::{
    channel_of_device, channel_of_source, closes_loop, device_place_name, sidechain_source_name,
};
use crate::error::CoreError;
use daw_model::SendEdge;
use daw_model::{
    DeviceKind, GroupId, LayoutItem, MixerChannel, OutputTarget, ProjectState, SidechainSource,
    TrackId, TrackKind,
};
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn wrong_kind(track: TrackId, reason: &'static str) -> CoreError {
    CoreError::WrongTrackKind {
        track: track.get(),
        reason,
    }
}

const NO_SIGNAL_IN: &str = "an instrument track can't take another track's signal";

fn is_instrument(state: &ProjectState, track: TrackId) -> bool {
    state
        .tracks
        .get(&track)
        .is_some_and(|track| track.kind == TrackKind::Instrument)
}

pub(super) fn check_tracks(state: &ProjectState, scope: &Scope) -> Result<(), CoreError> {
    if scope.layout {
        check_layout(state)?;
    }
    if scope.sub_tracks {
        check_sub_tracks(state)?;
    }
    // There are few groups, so all of them are checked every time.
    for (id, group) in &state.groups {
        check_output(state, MixerChannel::Group(*id), group.output)?;
    }
    scope.tracks.visit(&state.tracks, |id, track| {
        check_output(state, MixerChannel::Track(id), track.output)?;
        if track.kind == TrackKind::Instrument && track.input.is_some() {
            return Err(wrong_kind(id, "an instrument track has no input"));
        }
        Ok(())
    })
}

/// A bus output goes to a track that exists and takes a signal.
fn check_output(
    state: &ProjectState,
    from: MixerChannel,
    output: OutputTarget,
) -> Result<(), CoreError> {
    let OutputTarget::Bus(bus) = output else {
        return Ok(());
    };
    if !state.tracks.contains_key(&bus) {
        return Err(broken(format!("{from} outputs to missing track {bus}")));
    }
    if is_instrument(state, bus) {
        return Err(wrong_kind(bus, NO_SIGNAL_IN));
    }
    Ok(())
}

/// Every track is listed exactly once, at the top level or in one group, and so is every
/// group at the top level.
fn check_layout(state: &ProjectState) -> Result<(), CoreError> {
    let mut tracks = BTreeSet::new();
    let mut groups = BTreeSet::<GroupId>::new();
    let mut list_track = |track: TrackId| {
        if !state.tracks.contains_key(&track) || !tracks.insert(track) {
            return Err(broken(format!(
                "the layout lists track {track} twice, or it is missing"
            )));
        }
        Ok(())
    };
    for item in &state.layout {
        match item {
            LayoutItem::Track(track) => list_track(*track)?,
            LayoutItem::Group(id) => {
                let found = state.groups.get(id);
                let Some(group) = found.filter(|_| groups.insert(*id)) else {
                    return Err(broken(format!(
                        "the layout lists group {id} twice, or it is missing"
                    )));
                };
                for track in &group.tracks {
                    list_track(*track)?;
                }
            }
        }
    }
    // Everything listed exists and is listed once, so the counts agree when nothing is left.
    if tracks.len() != state.tracks.len() || groups.len() != state.groups.len() {
        return Err(broken(
            "the layout must list every track and group".to_owned(),
        ));
    }
    Ok(())
}

/// Every sub-track is listed exactly once, by one track, and every listed one exists.
fn check_sub_tracks(state: &ProjectState) -> Result<(), CoreError> {
    let mut listed = BTreeSet::new();
    for (track, found) in &state.tracks {
        for row in &found.sub_tracks {
            if !state.sub_tracks.contains_key(row) {
                return Err(broken(format!(
                    "track {track} lists missing sub-track {row}"
                )));
            }
            if !listed.insert(*row) {
                return Err(broken(format!("sub-track {row} is listed twice")));
            }
        }
    }
    // Everything listed exists and is listed once, so the counts agree when nothing is left.
    if listed.len() != state.sub_tracks.len() {
        return Err(broken("a sub-track is on no track".to_owned()));
    }
    Ok(())
}

pub(super) fn check_routing(state: &ProjectState, scope: &Scope) -> Result<(), CoreError> {
    if !scope.routing {
        return Ok(());
    }
    let mut seen_sends = BTreeSet::new();
    for send in &state.routing.sends {
        let has_sender = match send.from {
            MixerChannel::Track(id) => state.tracks.contains_key(&id),
            MixerChannel::Group(id) => state.groups.contains_key(&id),
        };
        if !has_sender {
            return Err(broken(format!("a send uses missing {}", send.from)));
        }
        if !state.tracks.contains_key(&send.to_bus) {
            return Err(broken(format!("a send uses missing track {}", send.to_bus)));
        }
        if is_instrument(state, send.to_bus) {
            return Err(wrong_kind(send.to_bus, NO_SIGNAL_IN));
        }
        if !seen_sends.insert((send.from, send.to_bus)) {
            return Err(broken(format!(
                "two sends go from {} to track {}",
                send.from, send.to_bus
            )));
        }
    }
    check_sidechains(state)?;
    check_no_cycle(state)
}

/// Each sidechain goes from something that exists to a plugin, one per input, and closes no
/// circle. A circle through one is reported here, so that it can be named.
fn check_sidechains(state: &ProjectState) -> Result<(), CoreError> {
    let mut seen_inputs = BTreeSet::new();
    for tap in &state.routing.sidechains {
        let has_source = match tap.from {
            SidechainSource::Track(id) => state.tracks.contains_key(&id),
            SidechainSource::Group(id) => state.groups.contains_key(&id),
            SidechainSource::Chain(id) => state.chains.contains_key(&id),
        };
        if !has_source {
            return Err(broken(format!("a sidechain uses missing {}", tap.from)));
        }
        let Some(device) = state.devices.get(&tap.to_device) else {
            return Err(broken(format!(
                "a sidechain uses missing device {}",
                tap.to_device
            )));
        };
        if !matches!(device.kind, DeviceKind::External(_)) {
            return Err(CoreError::NotAPlugin(tap.to_device.get()));
        }
        if !seen_inputs.insert((tap.to_device, tap.port)) {
            return Err(broken(format!(
                "two sidechains feed input {} of device {}",
                tap.port, tap.to_device
            )));
        }
    }
    let looping = state
        .routing
        .sidechains
        .iter()
        .find(|tap| closes_loop(state, tap.from, tap.to_device));
    match looping {
        Some(tap) => Err(CoreError::SidechainLoop {
            source_name: sidechain_source_name(state, tap.from),
            device: state.devices[&tap.to_device].name.clone(),
            place: device_place_name(state, tap.to_device),
        }),
        None => Ok(()),
    }
}

/// Every connection of the routing graph as (from, to): bus outputs, sends, and each member
/// to its group. Membership counts even while the track outputs to a bus, so that removing
/// the bus can never close a loop. A grouped track on `Parent` is covered by it. A sidechain
/// connects the channels its two ends are on; one inside a channel, or into the master, adds
/// nothing here.
fn edges(state: &ProjectState) -> impl Iterator<Item = (MixerChannel, MixerChannel)> {
    let track_outputs = state
        .tracks
        .iter()
        .map(|(id, track)| (MixerChannel::Track(*id), track.output));
    let group_outputs = state
        .groups
        .iter()
        .map(|(id, group)| (MixerChannel::Group(*id), group.output));
    let outputs = track_outputs
        .chain(group_outputs)
        .filter_map(|(from, output)| match output {
            OutputTarget::Bus(bus) => Some((from, MixerChannel::Track(bus))),
            OutputTarget::Parent => None,
        });
    let sends = state
        .routing
        .sends
        .iter()
        .map(|send| (send.from, MixerChannel::Track(send.to_bus)));
    let members = state.groups.iter().flat_map(|(id, group)| {
        let group_channel = MixerChannel::Group(*id);
        group
            .tracks
            .iter()
            .map(move |track| (MixerChannel::Track(*track), group_channel))
    });
    let sidechains = state.routing.sidechains.iter().filter_map(|tap| {
        let from = channel_of_source(state, tap.from)?;
        let to = channel_of_device(state, tap.to_device)?;
        (from != to).then_some((from, to))
    });
    outputs.chain(sends).chain(members).chain(sidechains)
}

/// Kahn's algorithm: if some channels can never be reached from one with no incoming signal,
/// they feed each other in a circle.
fn check_no_cycle(state: &ProjectState) -> Result<(), CoreError> {
    let tracks = state.tracks.keys().map(|id| MixerChannel::Track(*id));
    let groups = state.groups.keys().map(|id| MixerChannel::Group(*id));
    let mut incoming: BTreeMap<MixerChannel, usize> =
        tracks.chain(groups).map(|channel| (channel, 0)).collect();
    let mut targets: BTreeMap<MixerChannel, Vec<MixerChannel>> = BTreeMap::new();
    for (from, to) in edges(state) {
        targets.entry(from).or_default().push(to);
        *incoming.entry(to).or_default() += 1;
    }

    let mut ready: Vec<MixerChannel> = incoming
        .iter()
        .filter(|(_, count)| **count == 0)
        .map(|(channel, _)| *channel)
        .collect();
    let mut visited = 0;
    while let Some(channel) = ready.pop() {
        visited += 1;
        for target in targets.get(&channel).into_iter().flatten() {
            let count = incoming.get_mut(target).expect("every target is counted");
            *count -= 1;
            if *count == 0 {
                ready.push(*target);
            }
        }
    }
    if visited == incoming.len() {
        return Ok(());
    }
    Err(CoreError::RoutingCycle)
}

/// Refuses a track that the group already feeds, because a member feeds its group. `track` and
/// `group` must be in the project.
pub fn can_join_group(
    state: &ProjectState,
    track: TrackId,
    group: GroupId,
) -> Result<(), CoreError> {
    let channel = MixerChannel::Group(group);
    if !channels_feeding(state, MixerChannel::Track(track)).contains(&channel) {
        return Ok(());
    }
    let outputs_there = state.output_of(channel) == Some(MixerChannel::Track(track));
    let mut sends = state.routing.sends.iter();
    let triggers_there = state.routing.sidechains.iter().any(|tap| {
        channel_of_source(state, tap.from) == Some(channel)
            && channel_of_device(state, tap.to_device) == Some(MixerChannel::Track(track))
    });
    let verb = if outputs_there {
        "outputs to"
    } else if sends.any(|send| send.from == channel && send.to_bus == track) {
        "sends to"
    } else if triggers_there {
        "feeds a sidechain on"
    } else {
        "feeds"
    };
    Err(CoreError::GroupLoop {
        group: state.groups[&group].name.clone(),
        verb,
        track: state.tracks[&track].name.clone(),
    })
}

/// The tracks that `from` may output or send to without making the signal flow in a circle, in
/// display order. A track that `from` is already fed by, directly or through others, is left
/// out, and so is `from` itself, and so is every instrument track, which takes no signal.
///
/// One list serves both uses: replacing `from`'s output changes only edges that leave `from`,
/// and a path that leads back into `from` never uses those.
#[must_use]
pub fn routing_targets(state: &ProjectState, from: MixerChannel) -> Vec<TrackId> {
    let feeders = channels_feeding(state, from);
    state
        .tracks_in_order()
        .into_iter()
        .filter(|track| {
            let channel = MixerChannel::Track(*track);
            channel != from && !feeders.contains(&channel)
        })
        .filter(|track| {
            state
                .tracks
                .get(track)
                .is_some_and(|track| track.kind == TrackKind::Audio)
        })
        .collect()
}

/// The tracks and groups that output or send to `bus`, in display order, a group before its
/// tracks. One that does both is listed once.
#[must_use]
pub fn bus_sources(state: &ProjectState, bus: TrackId) -> Vec<MixerChannel> {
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
    channels.retain(|channel| feeds_directly(state, *channel, bus));
    channels
}

/// The sends that leave `from`, in target order, so a list of them does not move when sends
/// are added in another order.
#[must_use]
pub fn sends_from(state: &ProjectState, from: MixerChannel) -> Vec<&SendEdge> {
    let mut sends: Vec<&SendEdge> = state
        .routing
        .sends
        .iter()
        .filter(|send| send.from == from)
        .collect();
    sends.sort_by_key(|send| send.to_bus);
    sends
}

fn feeds_directly(state: &ProjectState, source: MixerChannel, bus: TrackId) -> bool {
    let output = match source {
        MixerChannel::Track(id) => state.tracks.get(&id).map(|track| track.output),
        MixerChannel::Group(id) => state.groups.get(&id).map(|group| group.output),
    };
    let mut sends = state.routing.sends.iter();
    output == Some(OutputTarget::Bus(bus))
        || sends.any(|send| send.from == source && send.to_bus == bus)
}

/// Every channel whose signal reaches `target`, however many it passes through.
pub(crate) fn channels_feeding(
    state: &ProjectState,
    target: MixerChannel,
) -> BTreeSet<MixerChannel> {
    // Built once, so the walk looks at every edge only once.
    let mut sources: BTreeMap<MixerChannel, Vec<MixerChannel>> = BTreeMap::new();
    for (from, to) in edges(state) {
        sources.entry(to).or_default().push(from);
    }

    let mut feeders = BTreeSet::new();
    let mut pending = vec![target];
    while let Some(destination) = pending.pop() {
        for &source in sources.get(&destination).into_iter().flatten() {
            if feeders.insert(source) {
                pending.push(source);
            }
        }
    }
    feeders
}

#[cfg(test)]
mod tests {
    use daw_model::{
        DeviceId, DeviceInstance, DeviceKind, DeviceTarget, Group, SidechainEdge, StockDevice,
        Track,
    };

    use super::*;
    use crate::integrity;
    use crate::integrity::sidechain::{sidechain_sources, tests::Project};

    fn project_with_tracks(count: usize) -> (ProjectState, Vec<TrackId>) {
        let mut state = ProjectState::new(48_000, 120.0).unwrap();
        let mut tracks = Vec::new();
        for index in 0..count {
            let id = TrackId::new(state.allocate_id());
            state
                .tracks
                .insert(id, Track::new(format!("T{index}"), OutputTarget::Parent));
            state.layout.push(LayoutItem::Track(id));
            tracks.push(id);
        }
        (state, tracks)
    }

    fn add_send(state: &mut ProjectState, from: TrackId, to: TrackId) {
        state.routing.sends.push(SendEdge {
            from: MixerChannel::Track(from),
            to_bus: to,
            gain_db: 0.0,
            pre_fader: false,
        });
    }

    #[test]
    fn a_track_with_no_routing_may_go_to_every_other_track() {
        let (state, tracks) = project_with_tracks(3);

        assert_eq!(
            routing_targets(&state, MixerChannel::Track(tracks[0])),
            [tracks[1], tracks[2]]
        );
    }

    #[test]
    fn tracks_that_feed_a_track_are_not_targets_of_it() {
        let (mut state, tracks) = project_with_tracks(4);
        let [a, b, c, d] = [tracks[0], tracks[1], tracks[2], tracks[3]];
        state.tracks.get_mut(&a).unwrap().output = OutputTarget::Bus(b);
        state.tracks.get_mut(&b).unwrap().output = OutputTarget::Bus(c);

        assert_eq!(routing_targets(&state, MixerChannel::Track(c)), [d]);
        assert_eq!(routing_targets(&state, MixerChannel::Track(b)), [c, d]);
        assert_eq!(routing_targets(&state, MixerChannel::Track(a)), [b, c, d]);
    }

    #[test]
    fn a_send_feeds_a_track_like_an_output_does() {
        let (mut state, tracks) = project_with_tracks(3);
        add_send(&mut state, tracks[0], tracks[1]);

        assert_eq!(
            routing_targets(&state, MixerChannel::Track(tracks[1])),
            [tracks[2]]
        );
        assert_eq!(
            bus_sources(&state, tracks[1]),
            [MixerChannel::Track(tracks[0])]
        );
    }

    #[test]
    fn a_track_that_outputs_and_sends_to_a_bus_is_listed_once() {
        let (mut state, tracks) = project_with_tracks(3);
        state.tracks.get_mut(&tracks[2]).unwrap().output = OutputTarget::Bus(tracks[0]);
        state.tracks.get_mut(&tracks[1]).unwrap().output = OutputTarget::Bus(tracks[0]);
        add_send(&mut state, tracks[1], tracks[0]);

        let sources = [tracks[1], tracks[2]].map(MixerChannel::Track);
        assert_eq!(bus_sources(&state, tracks[0]), sources);
        assert!(bus_sources(&state, tracks[1]).is_empty());
    }

    /// An instrument track has to have its generator to pass the check.
    fn make_instrument(state: &mut ProjectState, track: TrackId) {
        let id = DeviceId::new(state.allocate_id());
        state.devices.insert(
            id,
            DeviceInstance {
                id,
                name: "Synth".to_owned(),
                bypassed: false,
                kind: DeviceKind::Stock(StockDevice::Synth(Default::default())),
            },
        );
        let found = state.tracks.get_mut(&track).unwrap();
        found.kind = TrackKind::Instrument;
        found.device_chain.push(id);
    }

    /// A small xorshift generator, so the test is the same on every run.
    struct Dice(u64);

    impl Dice {
        fn below(&mut self, limit: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % limit as u64) as usize
        }
    }

    /// Random routing with no circles: an edge is kept only when the project check accepts it.
    fn random_valid_routing(dice: &mut Dice) -> (ProjectState, Vec<TrackId>) {
        let (mut state, tracks) = project_with_tracks(6);
        make_instrument(&mut state, tracks[5]);
        for members in [&tracks[0..2], &tracks[2..3]] {
            let id = GroupId::new(state.allocate_id());
            let mut group = Group::new(id.to_string());
            group.tracks = members.to_vec();
            state.layout.retain(
                |item| !matches!(item, LayoutItem::Track(track) if members.contains(track)),
            );
            state.layout.push(LayoutItem::Group(id));
            state.groups.insert(id, group);
        }
        for _ in 0..8 {
            let from = tracks[dice.below(tracks.len())];
            let to = tracks[dice.below(tracks.len())];
            let before = state.clone();
            if dice.below(2) == 0 {
                state.tracks.get_mut(&from).unwrap().output = OutputTarget::Bus(to);
            } else {
                add_send(&mut state, from, to);
            }
            if integrity::check(&state).is_err() {
                state = before;
            }
        }
        add_random_sidechains(dice, &mut state, &tracks);
        (state, tracks)
    }

    /// Plugins and containers in containers on random channels and the master, then random
    /// sidechains, each kept only when the project check accepts it.
    fn add_random_sidechains(dice: &mut Dice, state: &mut ProjectState, tracks: &[TrackId]) {
        let mut project = Project(state.clone());
        let mut targets = vec![DeviceTarget::Master];
        targets.extend(state.groups.keys().map(|id| DeviceTarget::Group(*id)));
        // The last track is the instrument one.
        targets.extend(tracks[..5].iter().map(|id| DeviceTarget::Track(*id)));
        for _ in 0..8 {
            let target = targets[dice.below(targets.len())];
            if dice.below(2) == 0 {
                project.effect(target);
            } else {
                let (_, chain) = project.container(target);
                targets.push(DeviceTarget::Chain(chain));
            }
        }
        for _ in 0..6 {
            let receivers = plugins(&project.0);
            let sources = every_source(&project.0);
            if receivers.is_empty() {
                break;
            }
            let receiver = receivers[dice.below(receivers.len())];
            let source = sources[dice.below(sources.len())];
            let _refused = project.feed(source, receiver);
        }
        *state = project.0;
    }

    fn plugins(state: &ProjectState) -> Vec<DeviceId> {
        state
            .devices
            .iter()
            .filter(|(_, device)| matches!(device.kind, DeviceKind::External(_)))
            .map(|(id, _)| *id)
            .collect()
    }

    fn every_source(state: &ProjectState) -> Vec<SidechainSource> {
        let tracks = state.tracks.keys().map(|id| SidechainSource::Track(*id));
        let groups = state.groups.keys().map(|id| SidechainSource::Group(*id));
        let chains = state.chains.keys().map(|id| SidechainSource::Chain(*id));
        tracks.chain(groups).chain(chains).collect()
    }

    #[test]
    fn the_sources_are_exactly_what_the_project_check_accepts() {
        let mut dice = Dice(0x2545_F491_4F6C_DD1D);
        for _ in 0..100 {
            let (state, _) = random_valid_routing(&mut dice);
            for device in plugins(&state) {
                let offered = sidechain_sources(&state, device);
                for source in every_source(&state) {
                    let mut with_edge = state.clone();
                    with_edge.routing.sidechains.push(SidechainEdge {
                        from: source,
                        pre_fader: true,
                        to_device: device,
                        port: 7,
                    });
                    assert_eq!(
                        integrity::check(&with_edge).is_ok(),
                        offered.contains(&source),
                        "{source} into {device}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_targets_are_exactly_the_tracks_the_project_check_accepts() {
        let mut dice = Dice(0x9E37_79B9_7F4A_7C15);
        for _ in 0..200 {
            let (state, tracks) = random_valid_routing(&mut dice);
            for from in &tracks {
                let targets = routing_targets(&state, MixerChannel::Track(*from));
                for to in tracks.iter().filter(|track| *track != from) {
                    let mut by_output = state.clone();
                    by_output.tracks.get_mut(from).unwrap().output = OutputTarget::Bus(*to);
                    let mut by_send = state.clone();
                    add_send(&mut by_send, *from, *to);

                    let offered = targets.contains(to);
                    assert_eq!(integrity::check(&by_output).is_ok(), offered);
                    // An existing send cannot be added again, so it is not a valid new one.
                    let already_sends =
                        state.routing.sends.iter().any(|send| {
                            send.from == MixerChannel::Track(*from) && send.to_bus == *to
                        });
                    if !already_sends {
                        assert_eq!(integrity::check(&by_send).is_ok(), offered);
                    }
                }
            }
        }
    }
}
