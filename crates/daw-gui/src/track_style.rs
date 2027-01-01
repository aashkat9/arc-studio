//! Track color and icon, worked out from the project; the model stores neither.

use std::collections::{HashMap, HashSet};

use daw_model::{
    ChainId, DeviceCategory, DeviceInstance, DeviceTarget, MixerChannel, OutputTarget, PartNumber,
    ProjectState, TrackId, TrackKind,
};
use iced::Color;

use crate::dock::piano_roll::instruments::instrument_container;
use crate::theme::{self, Icon};

/// The design's warm track tokens: coral and amber.
const AUDIO_PALETTE: [Color; 2] = [
    Color::from_rgb8(0xF0, 0x80, 0x6C),
    Color::from_rgb8(0xE5, 0xA9, 0x4B),
];
/// The cool ones: violet, blue and teal.
const INSTRUMENT_PALETTE: [Color; 3] = [
    Color::from_rgb8(0xAC, 0x8D, 0xF0),
    Color::from_rgb8(0x63, 0xA4, 0xF4),
    Color::from_rgb8(0x4F, 0xBF, 0xC4),
];
const BUS_COLOR: Color = Color::from_rgb8(0xA6, 0xA8, 0xAD);
/// The grey of notes that no instrument plays.
pub const UNPLAYED_COLOR: Color = BUS_COLOR;

/// The color a new track of `kind` is offered in, before it exists.
pub fn kind_color(kind: TrackKind) -> Color {
    match kind {
        TrackKind::Audio => AUDIO_PALETTE[0],
        TrackKind::Instrument => INSTRUMENT_PALETTE[0],
    }
}

/// The color of an instrument by its place on the track, counted from 0.
pub fn instrument_color(place: usize) -> Color {
    INSTRUMENT_PALETTE[place % INSTRUMENT_PALETTE.len()]
}

/// The color of each part `track` plays: the track's own for a plain instrument, and the
/// instrument's for one in a container. A part that nothing plays is left out, to be drawn
/// in [`UNPLAYED_COLOR`].
pub fn part_colors(state: &ProjectState, track: TrackId) -> HashMap<PartNumber, Color> {
    let parts = state.parts_played(track);
    if instrument_container(state, track).is_none() {
        let color = track_color(state, track);
        return parts.into_iter().map(|part| (part, color)).collect();
    }
    parts
        .into_iter()
        .enumerate()
        .map(|(place, part)| (part, instrument_color(place)))
        .collect()
}

/// The color of a chain: rose in an effect container, its instrument's in a track's own
/// instrument container, and in a nested instrument container that of the chain around it.
pub fn chain_color(state: &ProjectState, chain: ChainId) -> Color {
    let Some(container) = state.container_of(chain) else {
        return UNPLAYED_COLOR;
    };
    let category = state.devices.get(&container).map(DeviceInstance::category);
    if category == Some(DeviceCategory::Effect) {
        return theme::EFFECT;
    }
    match state.chain_owner(container) {
        Some(DeviceTarget::Chain(around)) => chain_color(state, around),
        Some(DeviceTarget::Track(track)) => {
            let part = state.chains.get(&chain).and_then(|chain| chain.part);
            part.and_then(|part| part_colors(state, track).remove(&part))
                .unwrap_or_else(|| track_color(state, track))
        }
        Some(DeviceTarget::Group(_)) => theme::TEXT_MUTED,
        Some(DeviceTarget::Master) | None => theme::PLAY,
    }
}

/// Which of its track's instruments a chain is, counted from 1. Layered chains share a number,
/// and only the chains of a track's own instrument container have one.
pub fn chain_number(state: &ProjectState, chain: ChainId) -> Option<usize> {
    let container = state.container_of(chain)?;
    let track = state.track_of_device(container)?;
    if instrument_container(state, track).map(|(id, _)| id) != Some(container) {
        return None;
    }
    let part = state.chains.get(&chain)?.part?;
    let parts = state.parts_played(track);
    parts
        .iter()
        .position(|played| *played == part)
        .map(|place| place + 1)
}

/// Every track's color. A bus is grey; the others cycle their own kind's palette in row order.
pub fn track_colors(state: &ProjectState) -> HashMap<TrackId, Color> {
    let tracks = state.tracks.values().map(|track| track.output);
    let groups = state.groups.values().map(|group| group.output);
    let outputs = tracks.chain(groups).filter_map(|output| match output {
        OutputTarget::Bus(bus) => Some(bus),
        OutputTarget::Parent => None,
    });
    let sends = state.routing.sends.iter().map(|send| send.to_bus);
    let buses: HashSet<TrackId> = outputs.chain(sends).collect();

    let (mut audio, mut instruments) = (0, 0);
    state
        .tracks_in_order()
        .iter()
        .map(|id| {
            let color = if buses.contains(id) {
                BUS_COLOR
            } else {
                let (palette, count): (&[Color], &mut usize) = match state.tracks[id].kind {
                    TrackKind::Audio => (&AUDIO_PALETTE, &mut audio),
                    TrackKind::Instrument => (&INSTRUMENT_PALETTE, &mut instruments),
                };
                *count += 1;
                palette[(*count - 1) % palette.len()]
            };
            (*id, color)
        })
        .collect()
}

/// The color of one track; grey for a track that is not in the project.
pub fn track_color(state: &ProjectState, track: TrackId) -> Color {
    track_colors(state).remove(&track).unwrap_or(BUS_COLOR)
}

/// A track that another track outputs to or sends to.
pub fn is_bus(state: &ProjectState, track: TrackId) -> bool {
    !daw_core::bus_sources(state, track).is_empty()
}

pub fn track_icon(state: &ProjectState, track: TrackId) -> Icon {
    if is_bus(state, track) {
        return Icon::AudioLines;
    }
    match state.tracks.get(&track).map(|track| track.kind) {
        Some(TrackKind::Instrument) => Icon::Piano,
        Some(TrackKind::Audio) | None => Icon::Mic,
    }
}

/// The word the inspector shows for what a track is.
pub fn track_kind_label(state: &ProjectState, track: TrackId) -> &'static str {
    if is_bus(state, track) {
        return "Bus";
    }
    match state.tracks.get(&track).map(|track| track.kind) {
        Some(TrackKind::Instrument) => "Instrument",
        Some(TrackKind::Audio) | None => "Audio",
    }
}

/// The file name of an imported asset as the user knows it: imports are stored as
/// `audio/<6 hex digits>_<name>`, and the prefix only keeps names apart.
pub fn clip_file_name(asset_path: &str) -> &str {
    let file_name = asset_path.rsplit('/').next().unwrap_or(asset_path);
    match file_name.split_once('_') {
        Some((prefix, rest))
            if prefix.len() == 6 && prefix.bytes().all(|b| b.is_ascii_hexdigit()) =>
        {
            rest
        }
        _ => file_name,
    }
}

/// The name shown on a clip: its file name without the extension.
pub fn clip_label(asset_path: &str) -> &str {
    let file_name = clip_file_name(asset_path);
    file_name
        .rsplit_once('.')
        .map_or(file_name, |(stem, _)| stem)
}

/// The name of a track or group.
pub fn channel_name(state: &ProjectState, channel: MixerChannel) -> &str {
    match channel {
        MixerChannel::Track(id) => &state.tracks[&id].name,
        MixerChannel::Group(id) => &state.groups[&id].name,
    }
}

/// What the `parent` output of `track` is called: its group, or "Master".
pub fn parent_name(state: &ProjectState, track: TrackId) -> String {
    match state.group_of(track) {
        Some(group) => state.groups[&group].name.clone(),
        None => "Master".to_owned(),
    }
}

/// The `parent` item of an output list: "Synths (group)", or "Master".
pub fn parent_choice(state: &ProjectState, track: TrackId) -> String {
    let name = parent_name(state, track);
    if state.group_of(track).is_some() {
        format!("{name} (group)")
    } else {
        name
    }
}

/// The names of the tracks and groups that feed `bus`, for the "Bus: X and Y send here" hint.
pub fn bus_source_names(state: &ProjectState, bus: TrackId) -> Vec<&str> {
    daw_core::bus_sources(state, bus)
        .into_iter()
        .map(|channel| channel_name(state, channel))
        .collect()
}

#[cfg(test)]
mod tests {
    use daw_model::{Chain, Container, Track};
    use daw_model::{DeviceId, DeviceKind};

    use super::*;

    #[test]
    fn clip_names_drop_the_import_prefix_and_the_extension() {
        assert_eq!(clip_file_name("audio/af036c_tone.wav"), "tone.wav");
        assert_eq!(clip_label("audio/af036c_tone.wav"), "tone");
        assert_eq!(clip_file_name("audio/my_take.wav"), "my_take.wav");
        assert_eq!(clip_label("vocal.v2.flac"), "vocal.v2");
    }

    fn project_with_a_bus() -> (ProjectState, TrackId, TrackId, TrackId) {
        let mut state = ProjectState::new(48_000, 120.0).unwrap();
        let mut add = |name: &str| {
            let id = TrackId::new(state.allocate_id());
            state.tracks.insert(
                id,
                daw_model::Track::new(name.to_owned(), OutputTarget::Parent),
            );
            state.layout.push(daw_model::LayoutItem::Track(id));
            id
        };
        let (drums, bass, reverb) = (add("Drums"), add("Bass"), add("Reverb"));
        state.tracks.get_mut(&drums).unwrap().output = OutputTarget::Bus(reverb);
        state.routing.sends.push(daw_model::SendEdge {
            from: MixerChannel::Track(bass),
            to_bus: reverb,
            gain_db: -6.0,
            pre_fader: false,
        });
        (state, drums, bass, reverb)
    }

    #[test]
    fn each_kind_cycles_its_own_colors_by_row() {
        let mut state = ProjectState::new(48_000, 120.0).unwrap();
        let ids = [
            TrackKind::Audio,
            TrackKind::Instrument,
            TrackKind::Audio,
            TrackKind::Instrument,
            TrackKind::Audio,
        ]
        .map(|kind| {
            let id = TrackId::new(state.allocate_id());
            let mut track = daw_model::Track::new("T".to_owned(), OutputTarget::Parent);
            track.kind = kind;
            state.tracks.insert(id, track);
            state.layout.push(daw_model::LayoutItem::Track(id));
            id
        });

        let colors = ids.map(|id| track_color(&state, id));

        assert_eq!(
            colors,
            [
                AUDIO_PALETTE[0],
                INSTRUMENT_PALETTE[0],
                AUDIO_PALETTE[1],
                INSTRUMENT_PALETTE[1],
                AUDIO_PALETTE[0],
            ]
        );
    }

    #[test]
    fn a_bus_is_grey_and_takes_no_place_in_the_warm_colors() {
        let (mut state, drums, bass, reverb) = project_with_a_bus();
        state.layout = [reverb, drums, bass]
            .map(daw_model::LayoutItem::Track)
            .into_iter()
            .collect();

        assert_eq!(track_color(&state, reverb), BUS_COLOR);
        assert_eq!(track_color(&state, drums), AUDIO_PALETTE[0]);
    }

    #[test]
    fn the_icon_says_what_the_track_is() {
        let (mut state, drums, bass, reverb) = project_with_a_bus();
        state.tracks.get_mut(&bass).unwrap().kind = TrackKind::Instrument;

        assert_eq!(track_icon(&state, drums), Icon::Mic);
        assert_eq!(track_icon(&state, bass), Icon::Piano);
        assert_eq!(track_icon(&state, reverb), Icon::AudioLines);
    }

    #[test]
    fn the_parent_output_is_named_after_the_group_or_master() {
        let (mut state, drums, bass, _) = project_with_a_bus();
        let group = daw_model::GroupId::new(state.allocate_id());
        let mut kit = daw_model::Group::new("Kit".to_owned());
        kit.tracks.push(bass);
        state.groups.insert(group, kit);

        assert_eq!(parent_name(&state, bass), "Kit");
        assert_eq!(parent_name(&state, drums), "Master");
    }

    #[test]
    fn only_a_track_something_feeds_is_a_bus() {
        let (state, drums, bass, reverb) = project_with_a_bus();
        assert!(is_bus(&state, reverb));
        assert!(!is_bus(&state, drums));
        assert!(!is_bus(&state, bass));
    }

    #[test]
    fn a_bus_lists_everything_that_outputs_or_sends_to_it() {
        let (state, _, _, reverb) = project_with_a_bus();
        assert_eq!(bus_source_names(&state, reverb), ["Drums", "Bass"]);
    }

    #[test]
    fn a_part_takes_its_instruments_color_and_an_unplayed_one_has_none() {
        let mut state = ProjectState::new(48_000, 120.0).expect("a valid project");
        let track = TrackId::new(1);
        let mut found = Track::new("Keys".to_owned(), OutputTarget::Parent);
        found.kind = TrackKind::Instrument;
        state.tracks.insert(track, found);
        state.layout.push(daw_model::LayoutItem::Track(track));
        let one = PartNumber::FIRST;
        let two: PartNumber = "2".parse().expect("a part number");

        // A plain instrument takes the track's color.
        let plain = part_colors(&state, track);
        assert_eq!(plain.get(&one), Some(&track_color(&state, track)));
        assert_eq!(plain.get(&two), None);

        let [container, first, second] = [2, 3, 4];
        let container = DeviceId::new(container);
        let chains = [ChainId::new(first), ChainId::new(second)];
        state.devices.insert(
            container,
            DeviceInstance {
                id: container,
                name: "Instruments".to_owned(),
                bypassed: false,
                kind: DeviceKind::Container(Container {
                    category: DeviceCategory::Generator,
                    chains: chains.to_vec(),
                }),
            },
        );
        state.tracks[&track].device_chain.push(container);
        for (id, part) in chains.into_iter().zip([one, two]) {
            let mut chain = Chain::new("Chain".to_owned());
            chain.part = Some(part);
            state.chains.insert(id, chain);
        }

        let parts = part_colors(&state, track);
        assert_eq!(parts.get(&one), Some(&instrument_color(0)));
        assert_eq!(parts.get(&two), Some(&instrument_color(1)));
        assert_eq!(chain_color(&state, chains[1]), instrument_color(1));
    }
}
