//! What an edit touched, so that only that is checked again.

use crate::error::CoreError;
use daw_model::{
    AssetId, ChainId, ClipId, DeviceId, DeviceKind, PlacementId, ProjectState, TrackId,
};
use imbl::OrdMap;
use imbl::ordmap::DiffItem;

/// Which entities one run of the checks looks at.
#[derive(Debug)]
pub(super) enum Selection<K> {
    All,
    Only(Vec<K>),
}

impl<K: Ord + Copy> Selection<K> {
    /// Calls `visit` for each selected entity that is in `registry`. A selected ID that is
    /// not there was removed, and there is nothing left to check.
    pub(super) fn visit<V>(
        &self,
        registry: &OrdMap<K, V>,
        mut visit: impl FnMut(K, &V) -> Result<(), CoreError>,
    ) -> Result<(), CoreError> {
        match self {
            Selection::All => {
                for (id, value) in registry {
                    visit(*id, value)?;
                }
            }
            Selection::Only(ids) => {
                for id in ids {
                    if let Some(value) = registry.get(id) {
                        visit(*id, value)?;
                    }
                }
            }
        }
        Ok(())
    }
}

#[derive(Debug)]
pub(super) struct Scope {
    pub(super) assets: Selection<AssetId>,
    pub(super) clips: Selection<ClipId>,
    pub(super) placements: Selection<PlacementId>,
    pub(super) tracks: Selection<TrackId>,
    pub(super) devices: Selection<DeviceId>,
    pub(super) chains: Selection<ChainId>,
    /// The layout lists every track and group exactly once.
    pub(super) layout: bool,
    /// Every sub-track is listed exactly once, by one track.
    pub(super) sub_tracks: bool,
    /// The walk down every device chain: each device and chain is in exactly one place, and
    /// the rules of each chain hold.
    pub(super) device_chains: bool,
    /// Sends, sidechains and the routing cycle check.
    pub(super) routing: bool,
}

impl Scope {
    pub(super) fn everything() -> Self {
        Self {
            assets: Selection::All,
            clips: Selection::All,
            placements: Selection::All,
            tracks: Selection::All,
            devices: Selection::All,
            chains: Selection::All,
            layout: true,
            sub_tracks: true,
            device_chains: true,
            routing: true,
        }
    }

    /// What an edit from `before` to `after` can have broken. An entity that was added or
    /// changed is checked. Something that others refer to, when it was changed or removed,
    /// sends its dependents to be checked in full.
    pub(super) fn of_changes(before: &ProjectState, after: &ProjectState) -> Self {
        let assets = RegistryChanges::between(&before.assets, &after.assets, |_, _| {});
        let mut clip_kind_changed = false;
        let clips = RegistryChanges::between(&before.clips, &after.clips, |old, new| {
            clip_kind_changed |= std::mem::discriminant(old) != std::mem::discriminant(new);
        });
        let placements = RegistryChanges::between(&before.placements, &after.placements, |_, _| {});
        let mut device_shape_changed = false;
        let devices = RegistryChanges::between(&before.devices, &after.devices, |old, new| {
            device_shape_changed |= match (&old.kind, &new.kind) {
                (DeviceKind::Container(old), DeviceKind::Container(new)) => {
                    old.chains != new.chains
                }
                (old, new) => std::mem::discriminant(old) != std::mem::discriminant(new),
            };
        });
        let mut chain_shape_changed = false;
        let chains = RegistryChanges::between(&before.chains, &after.chains, |old, new| {
            chain_shape_changed |= old.devices != new.devices || old.part != new.part;
        });
        let chains_added_or_removed = chains.membership_changed();
        let mut chain_edited = before.master.device_chain != after.master.device_chain;
        let mut output_edited = false;
        let mut kind_changed = false;
        let sub_tracks = RegistryChanges::between(&before.sub_tracks, &after.sub_tracks, |_, _| {});
        let mut rows_edited = false;
        let mut row_unlisted = false;
        let tracks = RegistryChanges::between(&before.tracks, &after.tracks, |old, new| {
            rows_edited |= old.sub_tracks != new.sub_tracks;
            row_unlisted |= old
                .sub_tracks
                .iter()
                .any(|row| !new.sub_tracks.contains(row));
            chain_edited |= old.device_chain != new.device_chain;
            output_edited |= old.output != new.output;
            kind_changed |= old.kind != new.kind;
        });

        let mut members_edited = false;
        let groups = RegistryChanges::between(&before.groups, &after.groups, |old, new| {
            members_edited |= old.tracks != new.tracks;
            chain_edited |= old.device_chain != new.device_chain;
            output_edited |= old.output != new.output;
        });
        let groups_added_or_removed = groups.membership_changed();

        // A clip must fit inside its asset, so a changed or missing asset affects its clips.
        let every_clip = assets.updated || assets.removed;
        // A placement needs its clip, its track, both their kinds, and its row on that track.
        let every_placement = clips.removed
            || tracks.removed
            || clip_kind_changed
            || kind_changed
            || sub_tracks.removed
            || row_unlisted;
        // A bus output needs its target track, of the audio kind.
        let every_track = tracks.removed || kind_changed;
        let tracks_added_or_removed = tracks.membership_changed();
        let devices_added_or_removed = devices.membership_changed();

        Self {
            assets: Selection::Only(assets.touched),
            clips: pick(every_clip, clips.touched),
            placements: pick(every_placement, placements.touched),
            tracks: pick(every_track, tracks.touched),
            // A Drum Kit pad needs its asset.
            devices: pick(assets.removed, devices.touched),
            layout: tracks_added_or_removed
                || groups_added_or_removed
                || members_edited
                || before.layout != after.layout,
            chains: Selection::Only(chains.touched),
            sub_tracks: sub_tracks.membership_changed() || tracks_added_or_removed || rows_edited,
            device_chains: chain_edited
                || chain_shape_changed
                || chains_added_or_removed
                || kind_changed
                || tracks_added_or_removed
                || devices_added_or_removed
                || devices.updated
                || groups_added_or_removed,
            routing: before.routing != after.routing
                || output_edited
                || kind_changed
                || tracks_added_or_removed
                || devices_added_or_removed
                || members_edited
                || groups_added_or_removed
                // Moving a device can close a loop through a sidechain.
                || (!after.routing.sidechains.is_empty()
                    && (chain_edited
                        || chain_shape_changed
                        || chains_added_or_removed
                        || device_shape_changed)),
        }
    }
}

fn pick<K>(everything: bool, touched: Vec<K>) -> Selection<K> {
    if everything {
        Selection::All
    } else {
        Selection::Only(touched)
    }
}

/// How one registry differs between two states.
struct RegistryChanges<K> {
    /// Added or changed, so present in the new state.
    pub(super) touched: Vec<K>,
    pub(super) added: bool,
    pub(super) updated: bool,
    pub(super) removed: bool,
}

impl<K: Ord + Copy> RegistryChanges<K> {
    /// Cost is in proportion to the number of differences, because the diff skips whatever
    /// the two maps still share. `on_update` sees the old and new value of each changed entry.
    pub(super) fn between<V: PartialEq>(
        before: &OrdMap<K, V>,
        after: &OrdMap<K, V>,
        mut on_update: impl FnMut(&V, &V),
    ) -> Self {
        let mut changes = Self {
            touched: Vec::new(),
            added: false,
            updated: false,
            removed: false,
        };
        for change in before.diff(after) {
            match change {
                DiffItem::Add(id, _) => {
                    changes.touched.push(*id);
                    changes.added = true;
                }
                DiffItem::Update { old, new } => {
                    changes.touched.push(*new.0);
                    changes.updated = true;
                    on_update(old.1, new.1);
                }
                DiffItem::Remove(..) => changes.removed = true,
            }
        }
        changes
    }

    pub(super) fn membership_changed(&self) -> bool {
        self.added || self.removed
    }
}
