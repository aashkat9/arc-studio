use std::fmt;
use std::num::ParseIntError;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

macro_rules! define_id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(
            Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
        )]
        #[serde(transparent)]
        pub struct $name(u64);

        impl $name {
            /// Wraps a raw ID.
            pub const fn new(raw: u64) -> Self {
                Self(raw)
            }

            /// The raw ID.
            pub const fn get(self) -> u64 {
                self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt(f)
            }
        }

        impl FromStr for $name {
            type Err = ParseIntError;

            fn from_str(text: &str) -> Result<Self, Self::Err> {
                text.parse().map(Self)
            }
        }
    };
}

define_id!(
    /// Identifies an imported audio file in `ProjectState::assets`.
    AssetId
);
define_id!(
    /// Identifies a reusable clip in `ProjectState::clips`.
    ClipId
);
define_id!(
    /// Identifies a note in a `MidiClip`.
    NoteId
);
define_id!(
    /// Identifies one use of a clip on a track in `ProjectState::placements`.
    PlacementId
);
define_id!(
    /// Identifies a device in `ProjectState::devices`.
    DeviceId
);
define_id!(
    /// Identifies one chain of a container in `ProjectState::chains`.
    ChainId
);
define_id!(
    /// Identifies a track in `ProjectState::tracks`.
    TrackId
);
define_id!(
    /// Identifies a group of tracks in `ProjectState::groups`.
    GroupId
);
define_id!(
    /// Identifies an extra row of clips in `ProjectState::sub_tracks`.
    SubTrackId
);
