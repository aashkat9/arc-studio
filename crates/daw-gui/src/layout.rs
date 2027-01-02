//! Zone sizes, in logical pixels.

use iced::Size;

pub const WINDOW_SIZE: Size = Size::new(1440.0, 900.0);
pub const MIN_WINDOW_SIZE: Size = Size::new(1280.0, 800.0);

pub const MENU_BAR_HEIGHT: f32 = 24.0;
pub const CONTROL_BAR_HEIGHT: f32 = 44.0;
pub const TOOLBAR_HEIGHT: f32 = 32.0;
pub const TRACK_HEADER_WIDTH: f32 = 208.0;
pub const TRACK_ROW_HEIGHT: f32 = 52.0;
pub const SUB_TRACK_ROW_HEIGHT: f32 = 28.0;
pub const GROUP_ROW_HEIGHT: f32 = 40.0;
/// How far the headers of a group's tracks are moved to the right.
pub const GROUP_INDENT: f32 = 12.0;
pub const MENU_ITEM_HEIGHT: f32 = 24.0;
pub const MENU_WIDTH: f32 = 248.0;
/// Wider than a menu: "Add instrument track" and its key must fit on one line beside the swatch.
pub const QUICK_MENU_WIDTH: f32 = 272.0;
/// Space above the first and below the last row of a dropdown.
pub const MENU_PADDING: f32 = 6.0;
pub const SEPARATOR_HEIGHT: f32 = 9.0;
pub const MENU_BAR_INSET: f32 = 8.0;
/// The loop strip and the ruler, one above the other, 20 px each.
pub const RULER_HEIGHT: f32 = 40.0;
pub const LOOP_STRIP_HEIGHT: f32 = 20.0;
/// A button that holds one icon.
pub const ICON_BUTTON_SIZE: f32 = 26.0;
/// The same in a device card.
pub const CARD_ICON_BUTTON_SIZE: f32 = 22.0;
/// The mute, solo and record-arm buttons. They are small targets, so keep [`TOGGLE_GAP`]
/// between them: 24 px from centre to centre is the least that is easy to hit.
pub const TOGGLE_SIZE: f32 = 20.0;
pub const TOGGLE_GAP: f32 = 4.0;
pub const KNOB_SIZE: f32 = 20.0;
/// The range of every volume control: the track and send sliders, and the mixer faders. The
/// model allows more (-100 to +24 dB), which the CLI can still set.
pub const VOLUME_RANGE_DB: (f32, f32) = (-60.0, 6.0);
pub const INSPECTOR_WIDTH: f32 = 212.0;
/// The library panel, whose right edge is dragged between these.
pub const DEFAULT_BROWSER_WIDTH: f32 = 208.0;
pub const MIN_BROWSER_WIDTH: f32 = 200.0;
pub const MAX_BROWSER_WIDTH: f32 = 360.0;
pub const DOCK_BAR_HEIGHT: f32 = 32.0;
pub const DEFAULT_DOCK_HEIGHT: f32 = 318.0;
/// The pink frame around an effect container's dark panel.
pub const EFFECT_PADDING: f32 = 5.0;
/// The header of that panel, which the cards inside it give up.
pub const PANEL_HEADER: f32 = 26.0;
/// Between the cards in an open chain and the bottom of the panel.
pub const PANEL_BOTTOM: f32 = 4.0;
/// The "Add effects" box of an empty effect chain.
pub const EMPTY_CHAIN_WIDTH: f32 = 200.0;
pub const MIN_DOCK_HEIGHT: f32 = 240.0;
/// The gutter around the dock's cards and between them. Cards use it inside too, so every
/// background/foreground pair in the dock is inset by the same 10 px.
pub const DOCK_PADDING: f32 = 10.0;
pub const CARD_HEADER_HEIGHT: f32 = 28.0;
/// What a card shows under its header at the default dock height. A shorter dock scrolls it.
pub const MIN_CARD_BODY_HEIGHT: f32 = 240.0;
pub const CARD_PADDING: f32 = 10.0;
pub const CARD_RADIUS: f32 = 8.0;
pub const GAIN_CARD_WIDTH: f32 = 170.0;
pub const EQ_CARD_WIDTH: f32 = 368.0;
/// Seven dials across.
pub const SYNTH_CARD_WIDTH: f32 = 440.0;
/// The Drum Kit's pads with the selected pad's settings beside them.
pub const DRUM_CARD_WIDTH: f32 = 516.0;
/// Wide enough for a generator's header with its name and Change button.
pub const PLUGIN_GENERATOR_CARD_WIDTH: f32 = 280.0;
/// Four dials across, and two buttons side by side.
pub const PLUGIN_EFFECT_CARD_WIDTH: f32 = 220.0;
/// Without the edge an instrument container's card adds.
pub const CONTAINER_CARD_WIDTH: f32 = 290.0;
pub const ADD_CARD_WIDTH: f32 = 184.0;
/// The colored left edge of a generator's card and inspector row.
pub const GENERATOR_EDGE_WIDTH: f32 = 10.0;
/// Between two cards, and between a card and the frame beside it.
pub const CARD_GAP: f32 = 12.0;
/// Inside an instrument rack's card, and inside each of its rows.
pub const RACK_PADDING: f32 = 8.0;
pub const RACK_ROW_HEIGHT: f32 = 56.0;
/// A row of a collapsed rack, and one of its effect chips.
pub const LISTED_ROW_HEIGHT: f32 = 58.0;
pub const CHIP_WIDTH: f32 = 74.0;
pub const CHIP_HEIGHT: f32 = 20.0;
/// The mute and solo buttons and the pan dial of a rack row.
pub const RACK_CONTROL_SIZE: f32 = 18.0;
/// The least a rack's mixer strips take; in a shorter dock the card scrolls.
pub const MIN_STRIP_HEIGHT: f32 = 160.0;
/// "Collapse" and "Expand" under a rack.
pub const FOLD_LINK_HEIGHT: f32 = 20.0;
/// The "Add effects" strip of an instrument's frame while the pointer is on it.
pub const ADD_STRIP_WIDTH: f32 = 48.0;
/// The instrument list beside the piano roll, and its narrow form.
pub const INSTRUMENT_LIST_WIDTH: f32 = 168.0;
pub const NARROW_INSTRUMENT_LIST_WIDTH: f32 = 44.0;
pub const INSTRUMENT_ROW_HEIGHT: f32 = 28.0;
/// The knob in a device card: a 32 px dial, its name and its value (13 px each).
pub const DIAL_SIZE: f32 = 32.0;
pub const DIAL_LABEL_HEIGHT: f32 = 13.0;
pub const KNOB_GROUP_HEIGHT: f32 = DIAL_SIZE + 2.0 * DIAL_LABEL_HEIGHT;
/// A plugin card's dial, small enough for two rows of four under its sidechain.
pub const PLUGIN_DIAL_SIZE: f32 = 28.0;
/// A button in a card, such as a toggle.
pub const CARD_BUTTON_HEIGHT: f32 = 24.0;
/// The height of a card, which fills the dock but for its gutters.
#[must_use]
pub fn card_height(dock_height: f32) -> f32 {
    dock_height - 2.0 * DOCK_PADDING
}

/// The tallest dock that still leaves the bars, the ruler and one track in the window.
#[must_use]
pub fn max_dock_height(window_height: f32) -> f32 {
    let rest = MENU_BAR_HEIGHT
        + CONTROL_BAR_HEIGHT
        + TOOLBAR_HEIGHT
        + DOCK_BAR_HEIGHT
        + RULER_HEIGHT
        + TRACK_ROW_HEIGHT;
    (window_height - rest).max(MIN_DOCK_HEIGHT)
}

/// The arrangement gives way to nothing else: below this width the window is too small.
pub const MIN_ARRANGEMENT_WIDTH: f32 = 480.0;

/// The widest library panel that still leaves the arrangement its width.
#[must_use]
pub fn max_browser_width(window_width: f32, inspector_open: bool) -> f32 {
    let inspector = if inspector_open { INSPECTOR_WIDTH } else { 0.0 };
    let room = window_width - TRACK_HEADER_WIDTH - inspector - MIN_ARRANGEMENT_WIDTH;
    room.clamp(MIN_BROWSER_WIDTH, MAX_BROWSER_WIDTH)
}

/// The most of the list of what a removal disconnects that shows before it scrolls.
pub const LOST_LIST_HEIGHT: f32 = 200.0;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_minimum_window_still_leaves_the_arrangement_its_width() {
        let arrangement =
            MIN_WINDOW_SIZE.width - DEFAULT_BROWSER_WIDTH - TRACK_HEADER_WIDTH - INSPECTOR_WIDTH;
        assert!(arrangement >= MIN_ARRANGEMENT_WIDTH);
    }

    #[test]
    fn the_library_stops_where_the_arrangement_would_get_too_narrow() {
        assert_eq!(max_browser_width(1_920.0, true), MAX_BROWSER_WIDTH);
        assert_eq!(max_browser_width(1_200.0, true), 300.0);
        assert_eq!(max_browser_width(1_200.0, false), MAX_BROWSER_WIDTH);
        assert_eq!(max_browser_width(100.0, true), MIN_BROWSER_WIDTH);
    }

    #[test]
    fn the_dock_may_grow_until_one_track_row_is_left() {
        assert_eq!(max_dock_height(900.0), 676.0);
        assert_eq!(max_dock_height(800.0), 576.0);
        assert!(max_dock_height(MIN_WINDOW_SIZE.height) >= DEFAULT_DOCK_HEIGHT);
        assert_eq!(max_dock_height(100.0), MIN_DOCK_HEIGHT);
    }

    #[test]
    fn every_stock_card_fits_at_the_default_dock_height() {
        // A card in an open effect container still holds its controls without scrolling.
        let framed = PANEL_HEADER + PANEL_BOTTOM;
        let room = card_height(DEFAULT_DOCK_HEIGHT) - framed - CARD_HEADER_HEIGHT;
        assert_eq!(room, MIN_CARD_BODY_HEIGHT);
        assert!(crate::dock::drum_card::BODY_HEIGHT <= room);
        assert!(crate::dock::synth_card::BODY_HEIGHT <= room);
        assert!(crate::dock::gain_card::BODY_HEIGHT <= room);

        // The EQ's graph takes what its chips, its dials and the gaps leave.
        let eq_controls = crate::dock::eq_card::CHIP_HEIGHT + KNOB_GROUP_HEIGHT;
        assert_eq!(room - eq_controls - 4.0 * CARD_PADDING, 122.0);
    }
}
