//! Where a track may send its sound: the rules, and what a front end can offer. The two
//! must agree, so they sit together.

use super::broken;
use super::scope::Scope;
use crate::error::CoreError;
use daw_model::SendEdge;
use daw_model::{OutputTarget, ProjectState, TrackId, TrackKind};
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
    if scope.track_order {
        let ordered: BTreeSet<TrackId> = state.track_order.iter().copied().collect();
        let registered: BTreeSet<TrackId> = state.tracks.keys().copied().collect();
        if ordered != registered || state.track_order.len() != state.tracks.len() {
            return Err(broken(
                "track_order must list every track exactly once".to_owned(),
            ));
        }
    }
    if scope.sub_tracks {
        check_sub_tracks(state)?;
    }
    scope.tracks.visit(&state.tracks, |id, track| {
        if let OutputTarget::Bus(bus) = track.output
            && !state.tracks.contains_key(&bus)
        {
            return Err(broken(format!("track {id} outputs to missing track {bus}")));
        }
        if let OutputTarget::Bus(bus) = track.output
            && is_instrument(state, bus)
        {
            return Err(wrong_kind(bus, NO_SIGNAL_IN));
        }
        if track.kind == TrackKind::Instrument && track.input.is_some() {
            return Err(wrong_kind(id, "an instrument track has no input"));
        }
        Ok(())
    })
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
        for track in [send.from_track, send.to_bus] {
            if !state.tracks.contains_key(&track) {
                return Err(broken(format!("a send uses missing track {track}")));
            }
        }
        if is_instrument(state, send.to_bus) {
            return Err(wrong_kind(send.to_bus, NO_SIGNAL_IN));
        }
        if !seen_sends.insert((send.from_track, send.to_bus)) {
            return Err(broken(format!(
                "two sends go from track {} to track {}",
                send.from_track, send.to_bus
            )));
        }
    }
    for tap in &state.routing.sidechains {
        if !state.tracks.contains_key(&tap.from_track) {
            return Err(broken(format!(
                "a sidechain uses missing track {}",
                tap.from_track
            )));
        }
        if !state.devices.contains_key(&tap.to_device) {
            return Err(broken(format!(
                "a sidechain uses missing device {}",
                tap.to_device
            )));
        }
    }
    check_no_cycle(state)
}

/// Kahn's algorithm over track outputs and sends: if some tracks can never be reached from
/// a track with no incoming signal, they feed each other in a circle.
fn check_no_cycle(state: &ProjectState) -> Result<(), CoreError> {
    let mut incoming: BTreeMap<TrackId, usize> = state.tracks.keys().map(|id| (*id, 0)).collect();
    let mut targets: BTreeMap<TrackId, Vec<TrackId>> = BTreeMap::new();

    let output_edges = state
        .tracks
        .iter()
        .filter_map(|(id, track)| match track.output {
            OutputTarget::Bus(bus) => Some((*id, bus)),
            OutputTarget::Master => None,
        });
    let send_edges = state
        .routing
        .sends
        .iter()
        .map(|send| (send.from_track, send.to_bus));
    for (from, to) in output_edges.chain(send_edges) {
        targets.entry(from).or_default().push(to);
        *incoming.entry(to).or_default() += 1;
    }

    let mut ready: Vec<TrackId> = incoming
        .iter()
        .filter(|(_, count)| **count == 0)
        .map(|(id, _)| *id)
        .collect();
    let mut visited = 0;
    while let Some(track) = ready.pop() {
        visited += 1;
        for target in targets.get(&track).into_iter().flatten() {
            let count = incoming.get_mut(target).expect("every target is a track");
            *count -= 1;
            if *count == 0 {
                ready.push(*target);
            }
        }
    }
    if visited == state.tracks.len() {
        return Ok(());
    }
    Err(CoreError::RoutingCycle)
}

/// The tracks that `from` may output or send to without making the signal flow in a circle, in
/// track order. A track that already feeds `from`, directly or through other tracks, is left
/// out, and so is `from` itself, and so is every instrument track, which takes no signal.
///
/// One list serves both uses: replacing `from`'s output changes only edges that leave `from`,
/// and a path that leads back into `from` never uses those.
#[must_use]
pub fn routing_targets(state: &ProjectState, from: TrackId) -> Vec<TrackId> {
    let feeders = tracks_feeding(state, from);
    state
        .track_order
        .iter()
        .copied()
        .filter(|track| *track != from && !feeders.contains(track))
        .filter(|track| {
            state
                .tracks
                .get(track)
                .is_some_and(|track| track.kind == TrackKind::Audio)
        })
        .collect()
}

/// The tracks that output or send to `bus`, in track order. A track that does both is listed
/// once.
#[must_use]
pub fn bus_sources(state: &ProjectState, bus: TrackId) -> Vec<TrackId> {
    state
        .track_order
        .iter()
        .copied()
        .filter(|track| feeds_directly(state, *track, bus))
        .collect()
}

/// The sends that leave `from`, in target order, so a list of them does not move when sends
/// are added in another order.
#[must_use]
pub fn sends_from(state: &ProjectState, from: TrackId) -> Vec<&SendEdge> {
    let mut sends: Vec<&SendEdge> = state
        .routing
        .sends
        .iter()
        .filter(|send| send.from_track == from)
        .collect();
    sends.sort_by_key(|send| send.to_bus);
    sends
}

fn feeds_directly(state: &ProjectState, source: TrackId, destination: TrackId) -> bool {
    let outputs_there = state
        .tracks
        .get(&source)
        .is_some_and(|track| track.output == OutputTarget::Bus(destination));
    let sends_there = state
        .routing
        .sends
        .iter()
        .any(|send| send.from_track == source && send.to_bus == destination);
    outputs_there || sends_there
}

/// Every track whose signal reaches `target` through outputs and sends, however many tracks
/// it passes through.
fn tracks_feeding(state: &ProjectState, target: TrackId) -> BTreeSet<TrackId> {
    // Built once, so the walk looks at every edge only once.
    let outputs = state
        .tracks
        .iter()
        .filter_map(|(id, track)| match track.output {
            OutputTarget::Bus(bus) => Some((bus, *id)),
            OutputTarget::Master => None,
        });
    let sends = state
        .routing
        .sends
        .iter()
        .map(|send| (send.to_bus, send.from_track));
    let mut sources: BTreeMap<TrackId, Vec<TrackId>> = BTreeMap::new();
    for (bus, source) in outputs.chain(sends) {
        sources.entry(bus).or_default().push(source);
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
    use daw_model::{DeviceId, DeviceInstance, DeviceKind, StockDevice, Track};

    use super::*;
    use crate::integrity;

    fn project_with_tracks(count: usize) -> (ProjectState, Vec<TrackId>) {
        let mut state = ProjectState::new(48_000, 120.0).unwrap();
        let mut tracks = Vec::new();
        for index in 0..count {
            let id = TrackId::new(state.allocate_id());
            state
                .tracks
                .insert(id, Track::new(format!("T{index}"), OutputTarget::Master));
            state.track_order.push(id);
            tracks.push(id);
        }
        (state, tracks)
    }

    fn add_send(state: &mut ProjectState, from: TrackId, to: TrackId) {
        state.routing.sends.push(SendEdge {
            from_track: from,
            to_bus: to,
            gain_db: 0.0,
            pre_fader: false,
        });
    }

    #[test]
    fn a_track_with_no_routing_may_go_to_every_other_track() {
        let (state, tracks) = project_with_tracks(3);

        assert_eq!(routing_targets(&state, tracks[0]), [tracks[1], tracks[2]]);
    }

    #[test]
    fn tracks_that_feed_a_track_are_not_targets_of_it() {
        let (mut state, tracks) = project_with_tracks(4);
        let [a, b, c, d] = [tracks[0], tracks[1], tracks[2], tracks[3]];
        state.tracks.get_mut(&a).unwrap().output = OutputTarget::Bus(b);
        state.tracks.get_mut(&b).unwrap().output = OutputTarget::Bus(c);

        assert_eq!(routing_targets(&state, c), [d]);
        assert_eq!(routing_targets(&state, b), [c, d]);
        assert_eq!(routing_targets(&state, a), [b, c, d]);
    }

    #[test]
    fn a_send_feeds_a_track_like_an_output_does() {
        let (mut state, tracks) = project_with_tracks(3);
        add_send(&mut state, tracks[0], tracks[1]);

        assert_eq!(routing_targets(&state, tracks[1]), [tracks[2]]);
        assert_eq!(bus_sources(&state, tracks[1]), [tracks[0]]);
    }

    #[test]
    fn a_track_that_outputs_and_sends_to_a_bus_is_listed_once() {
        let (mut state, tracks) = project_with_tracks(3);
        state.tracks.get_mut(&tracks[2]).unwrap().output = OutputTarget::Bus(tracks[0]);
        state.tracks.get_mut(&tracks[1]).unwrap().output = OutputTarget::Bus(tracks[0]);
        add_send(&mut state, tracks[1], tracks[0]);

        assert_eq!(bus_sources(&state, tracks[0]), [tracks[1], tracks[2]]);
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
        (state, tracks)
    }

    #[test]
    fn the_targets_are_exactly_the_tracks_the_project_check_accepts() {
        let mut dice = Dice(0x9E37_79B9_7F4A_7C15);
        for _ in 0..200 {
            let (state, tracks) = random_valid_routing(&mut dice);
            for from in &tracks {
                let targets = routing_targets(&state, *from);
                for to in tracks.iter().filter(|track| *track != from) {
                    let mut by_output = state.clone();
                    by_output.tracks.get_mut(from).unwrap().output = OutputTarget::Bus(*to);
                    let mut by_send = state.clone();
                    add_send(&mut by_send, *from, *to);

                    let offered = targets.contains(to);
                    assert_eq!(integrity::check(&by_output).is_ok(), offered);
                    // An existing send cannot be added again, so it is not a valid new one.
                    let already_sends = state
                        .routing
                        .sends
                        .iter()
                        .any(|send| send.from_track == *from && send.to_bus == *to);
                    if !already_sends {
                        assert_eq!(integrity::check(&by_send).is_ok(), offered);
                    }
                }
            }
        }
    }
}
