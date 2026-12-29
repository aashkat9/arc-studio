//! Reading what a plugin reports about itself. Its counts and texts are not trusted.
#![allow(unsafe_code)]

use std::collections::{BTreeSet, HashMap};

use vst3::ComPtr;
use vst3::Steinberg::Vst::{
    self, IComponent, IComponentTrait, IEditController, IEditControllerTrait, IUnitInfo,
    IUnitInfoTrait,
};
use vst3::Steinberg::kResultOk;

use crate::text::vst_string_to_string;

const MAX_PARAMS: i32 = 10_000;
const MAX_UNITS: i32 = 1_000;
/// The most names taken into one group path, which bounds its length for every parameter.
const MAX_GROUP_DEPTH: usize = 16;
const ROOT_UNIT: i32 = 0;
/// Per kind and direction.
const MAX_BUSES: i32 = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BusKind {
    Audio,
    Event,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BusDirection {
    Input,
    Output,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BusInfo {
    pub kind: BusKind,
    pub direction: BusDirection,
    /// Not an auxiliary bus, such as a side chain.
    pub main: bool,
    pub name: String,
    pub channels: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParamInfo {
    pub id: u32,
    pub name: String,
    pub short_name: String,
    pub units: String,
    /// 0 for a continuous parameter.
    pub step_count: u32,
    /// Normalized, 0 to 1.
    pub default: f64,
    pub automatable: bool,
    pub read_only: bool,
    pub hidden: bool,
    pub bypass: bool,
    /// The names of the units it is in, with `/` between levels. Empty at the root.
    pub group: String,
}

/// A bus as the component numbers it.
pub(crate) struct Bus {
    pub(crate) media: Vst::MediaType,
    pub(crate) direction: Vst::BusDirection,
    pub(crate) index: i32,
    pub(crate) info: BusInfo,
}

pub(crate) fn buses(component: &ComPtr<IComponent>) -> Vec<Bus> {
    let mut buses = Vec::new();
    for (kind, media) in [
        (BusKind::Audio, Vst::MediaTypes_::kAudio),
        (BusKind::Event, Vst::MediaTypes_::kEvent),
    ] {
        for (direction, raw) in [
            (BusDirection::Input, Vst::BusDirections_::kInput),
            (BusDirection::Output, Vst::BusDirections_::kOutput),
        ] {
            let (media, raw) = (media as Vst::MediaType, raw as Vst::BusDirection);
            // SAFETY: the component is live and initialized.
            let count = unsafe { component.getBusCount(media, raw) }.clamp(0, MAX_BUSES);
            for index in 0..count {
                // SAFETY: as above; the struct is plain data for the plugin to fill.
                let info = unsafe {
                    let mut info: Vst::BusInfo = std::mem::zeroed();
                    if component.getBusInfo(media, raw, index, &mut info) != kResultOk {
                        continue;
                    }
                    info
                };
                buses.push(Bus {
                    media,
                    direction: raw,
                    index,
                    info: BusInfo {
                        kind,
                        direction,
                        main: info.busType == Vst::BusTypes_::kMain as Vst::BusType,
                        name: vst_string_to_string(&info.name),
                        channels: info.channelCount.max(0) as u32,
                    },
                });
            }
        }
    }
    buses
}

/// The index of the one audio bus that carries sound in that direction.
pub(crate) fn main_audio_bus(buses: &[Bus], direction: BusDirection) -> Option<i32> {
    buses
        .iter()
        .find(|bus| {
            bus.info.kind == BusKind::Audio && bus.info.direction == direction && bus.info.main
        })
        .map(|bus| bus.index)
}

pub(crate) fn params(controller: &ComPtr<IEditController>) -> Vec<ParamInfo> {
    use Vst::ParameterInfo_::ParameterFlags_ as Flags;

    let units = units(controller);
    // SAFETY: the controller is live and initialized.
    let count = unsafe { controller.getParameterCount() }.clamp(0, MAX_PARAMS);
    (0..count)
        .filter_map(|index| {
            // SAFETY: as above; the struct is plain data for the plugin to fill.
            let info = unsafe {
                let mut info: Vst::ParameterInfo = std::mem::zeroed();
                (controller.getParameterInfo(index, &mut info) == kResultOk).then_some(info)?
            };
            let has = |flag| info.flags & flag != 0;
            Some(ParamInfo {
                id: info.id,
                name: vst_string_to_string(&info.title),
                short_name: vst_string_to_string(&info.shortTitle),
                units: vst_string_to_string(&info.units),
                step_count: info.stepCount.max(0) as u32,
                default: info.defaultNormalizedValue,
                automatable: has(Flags::kCanAutomate),
                read_only: has(Flags::kIsReadOnly),
                hidden: has(Flags::kIsHidden),
                bypass: has(Flags::kIsBypass),
                group: group_path(&units, info.unitId),
            })
        })
        .collect()
}

/// A unit's parent and name, by its ID.
type Units = HashMap<i32, (i32, String)>;

fn units(controller: &ComPtr<IEditController>) -> Units {
    let Some(info) = controller.cast::<IUnitInfo>() else {
        return Units::new();
    };
    // SAFETY: the controller is live and initialized.
    let count = unsafe { info.getUnitCount() }.clamp(0, MAX_UNITS);
    (0..count)
        .filter_map(|index| {
            // SAFETY: as above; the struct is plain data for the plugin to fill.
            let unit = unsafe {
                let mut unit: Vst::UnitInfo = std::mem::zeroed();
                (info.getUnitInfo(index, &mut unit) == kResultOk).then_some(unit)?
            };
            let name = vst_string_to_string(&unit.name);
            Some((unit.id, (unit.parentUnitId, name)))
        })
        .collect()
}

/// The names from below the root down to `unit`. A parent that is missing, or one already
/// passed, ends the path.
fn group_path(units: &Units, unit: i32) -> String {
    let mut names = Vec::new();
    let mut seen = BTreeSet::new();
    let mut next = unit;
    while next != ROOT_UNIT && names.len() < MAX_GROUP_DEPTH && seen.insert(next) {
        let Some((parent, name)) = units.get(&next) else {
            break;
        };
        names.push(name.as_str());
        next = *parent;
    }
    names.reverse();
    names.join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_loop_of_units_ends() {
        let units = Units::from([
            (1, (2, "One".to_owned())),
            (2, (1, "Two".to_owned())),
            (3, (9, "Orphan".to_owned())),
        ]);

        assert_eq!(group_path(&units, 1), "Two/One");
        assert_eq!(group_path(&units, 3), "Orphan");
        assert_eq!(group_path(&units, 9), "");
        assert_eq!(group_path(&units, ROOT_UNIT), "");
    }
}
