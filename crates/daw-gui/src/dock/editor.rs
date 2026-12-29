//! The Editor tab: the clip behind the selected placement. An audio clip is one waveform with
//! trim handles and a gain line; a MIDI clip is a piano roll. The bar above names the clip.

use daw_model::{Asset, AssetId, AudioClip, Clip, ClipId, DeviceTarget, ProjectState};
use iced::widget::{Space, container, row};
use iced::{Alignment, Element, Length};

use crate::app::{App, Message};
use crate::theme::{self, Icon};
use crate::track_style::clip_label;

use super::accent_of;
use super::editor_canvas::{self, EditorCanvas};
use super::piano_roll;

/// The clip of the selected placement, with what the Editor shows about it.
struct SelectedClip<'a> {
    id: ClipId,
    asset_id: AssetId,
    clip: &'a AudioClip,
    asset: &'a Asset,
    accent: iced::Color,
}

fn selected_clip(app: &App) -> Option<SelectedClip<'_>> {
    let state: &ProjectState = app.session.as_ref()?.state();
    let placement = state.placements.get(&app.view.selected_placement?)?;
    let clip = state.clips.get(&placement.clip)?.as_audio()?;
    let asset_id = clip.asset;
    let asset = state.assets.get(&asset_id)?;
    Some(SelectedClip {
        id: placement.clip,
        asset_id,
        clip,
        asset,
        accent: accent_of(state, DeviceTarget::Track(placement.track)),
    })
}

/// Why the selected placement has no waveform to edit.
fn nothing_to_edit_message(app: &App) -> &'static str {
    let selected = app.session.as_ref().and_then(|session| {
        let state = session.state();
        let placement = state.placements.get(&app.view.selected_placement?)?;
        state.clips.get(&placement.clip)
    });
    match selected {
        Some(Clip::Empty(_)) => "Empty clip: nothing to edit until it can hold MIDI",
        Some(Clip::Audio(_) | Clip::Midi(_)) | None => "Select a clip to edit it",
    }
}

/// The clip's name in the dock bar; the inspector has the rest. Empty until a placement is
/// selected.
pub fn bar_items(app: &App) -> Element<'_, Message> {
    if let Some(shown) = piano_roll::shown_clip(app) {
        return piano_roll::bar_items(app, &shown);
    }
    let Some(selected) = selected_clip(app) else {
        return Space::new().width(Length::Fill).into();
    };
    row![
        theme::icon(Icon::AudioWaveform),
        theme::body(clip_label(&selected.asset.path)).font(theme::SEMIBOLD_FONT),
    ]
    .spacing(8)
    .align_y(Alignment::Center)
    .width(Length::Fill)
    .into()
}

pub fn body(app: &App) -> Element<'_, Message> {
    if let Some(shown) = piano_roll::shown_clip(app) {
        return piano_roll::view(app, shown);
    }
    let Some(selected) = selected_clip(app) else {
        let message = nothing_to_edit_message(app);
        return container(theme::label(message)).center(Length::Fill).into();
    };
    editor_canvas::view(EditorCanvas {
        clip: selected.id,
        source_start: selected.clip.source_start,
        source_length: selected.clip.source_length,
        gain_db: selected.clip.gain_db,
        asset_frames: selected.asset.frames,
        sample_rate: selected.asset.sample_rate,
        peaks: app.view.peaks.get(&selected.asset_id).map(|peaks| &**peaks),
        accent: selected.accent,
    })
}
