//! What the timeline paints: the grid, the placements and the overlay on top.

use std::collections::BTreeSet;

use daw_model::{Clip, PartNumber, frames_to_project_samples};

use crate::track_style::{UNPLAYED_COLOR, part_colors};

use super::*;
use crate::timeline_math::Snap;

impl Timeline<'_> {
    pub(super) fn draw_grid(&self, frame: &mut canvas::Frame, size: Size) {
        let Some(state) = self.state() else {
            return;
        };
        let view = self.viewport();
        let rows = self.rows.rows();
        let first = self.rows.nearest_row(view.scroll_y_px).unwrap_or(0);
        let visible_rows = rows
            .iter()
            .skip(first)
            .take_while(|row| ArrangeRows::screen_y(view, row.top) < size.height);
        for row in visible_rows.clone() {
            // The selected sub-track's row is lit, or else those of the selected tracks.
            let lit = match row.kind {
                RowKind::Track(track) => {
                    self.app.view.selected_sub_track.is_none() && self.app.is_selected(track)
                }
                RowKind::SubTrack(sub_track) => self.app.view.selected_sub_track == Some(sub_track),
                RowKind::Group(group) => self.app.view.selected_group == Some(group),
            };
            let color = match row.kind {
                _ if lit => theme::WINDOW,
                RowKind::Group(_) => theme::GROUP_LANE,
                RowKind::Track(_) | RowKind::SubTrack(_) => continue,
            };
            frame.fill_rectangle(
                Point::new(0.0, ArrangeRows::screen_y(view, row.top)),
                Size::new(size.width, row.height - 1.0),
                color,
            );
        }
        for line in grid_lines(
            &state.time_signatures,
            self.viewport(),
            size.width,
            Snap::Beat,
        ) {
            let color = match line.kind {
                LineKind::Bar => theme::SUBTLE_LINE,
                LineKind::Beat | LineKind::Step => Color {
                    a: 0.5,
                    ..theme::SUBTLE_LINE
                },
            };
            let path = Path::line(
                Point::new(line.x, RULER_HEIGHT),
                Point::new(line.x, size.height),
            );
            frame.stroke(&path, Stroke::default().with_width(1.0).with_color(color));
        }
        for row in visible_rows {
            let top = ArrangeRows::screen_y(view, row.top);
            let y = top + row.height - 0.5;
            let line = Path::line(Point::new(0.0, y), Point::new(size.width, y));
            frame.stroke(
                &line,
                Stroke::default()
                    .with_width(1.0)
                    .with_color(theme::SUBTLE_LINE),
            );
            let RowKind::Track(track) = row.kind else {
                continue;
            };
            let sources = bus_source_names(state, track);
            let hint_top = top + 19.0;
            // Text is not cut at the canvas's edge, so a hint that does not fit would be painted
            // over the dock.
            let fits = hint_top + BUS_HINT_HEIGHT <= size.height;
            if !sources.is_empty() && fits {
                frame.fill_text(Text {
                    content: bus_hint(&sources),
                    position: Point::new(12.0, hint_top),
                    color: theme::TEXT_MUTED,
                    size: theme::SMALL_SIZE.into(),
                    font: theme::BODY_FONT,
                    ..Text::default()
                });
            }
        }
    }

    pub(super) fn draw_placements(&self, frame: &mut canvas::Frame, size: Size) {
        let Some(state) = self.state() else {
            return;
        };
        let colors = track_colors(state);
        // Worked out once for each track, not once for each clip.
        let parts: HashMap<TrackId, PartColors> = state
            .tracks_in_order()
            .iter()
            .map(|&id| (id, part_colors(state, id)))
            .collect();
        let playing = rows_playing(state);
        let now = Instant::now();
        let fade_in_alpha = |id: &PlacementId| {
            self.app
                .clip_fades
                .iter()
                .find(|fade| matches!(&fade.kind, ClipFadeKind::In(fading) if fading == id))
                .map_or(1.0, |fade| fade.progress(now))
        };
        for (id, placement) in &state.placements {
            let Some(shape) = self.shape(Lane::of(placement), placement.range) else {
                continue;
            };
            if shape.x1 < 0.0
                || shape.x0 > size.width
                || shape.top + shape.height < RULER_HEIGHT
                || shape.top > size.height
            {
                continue;
            }
            let selected = self.app.view.selected_placement == Some(*id)
                || self.app.view.selected_placements.contains(id);
            let look = Look {
                color: colors[&placement.track],
                parts: &parts[&placement.track],
                selected,
                alpha: fade_in_alpha(id) * silence(&playing, placement),
            };
            self.draw_named_clip(frame, state, placement, shape, size.width, look);
        }
    }

    /// Where a clip of `range` on `lane` is drawn, or `None` for a lane that is gone.
    fn shape(&self, lane: Lane, range: TickRange) -> Option<ClipShape> {
        let slot = self.rows.slot(lane)?;
        let (top, height) = if slot.strip {
            (slot.top, slot.height)
        } else {
            (slot.top + CLIP_TOP, slot.height - CLIP_ROW_GAP)
        };
        let view = self.viewport();
        let x0 = view.tick_to_x(range.start) + CLIP_INSET_X;
        Some(ClipShape {
            x0,
            x1: (view.tick_to_x(range.end) - CLIP_INSET_X).max(x0),
            top: ArrangeRows::screen_y(view, top),
            height,
            strip: slot.strip,
        })
    }

    /// A clip with its name, unless it is a strip.
    fn draw_named_clip(
        &self,
        frame: &mut canvas::Frame,
        state: &ProjectState,
        placement: &Placement,
        shape: ClipShape,
        canvas_width: f32,
        look: Look<'_>,
    ) {
        self.draw_clip(frame, state, placement, shape, canvas_width, look);
        if shape.strip {
            return;
        }
        if let Some(title) = clip_title(state, placement) {
            let is_empty = matches!(state.clips.get(&placement.clip), Some(Clip::Empty(_)));
            let ink = if look.selected && !is_empty {
                TEXT_ON_COLOR
            } else {
                theme::TEXT
            };
            draw_clip_label(frame, title, shape, with_alpha(ink, look.alpha));
        }
    }

    /// A clip's body and what is in it, without its name.
    fn draw_clip(
        &self,
        frame: &mut canvas::Frame,
        state: &ProjectState,
        placement: &Placement,
        shape: ClipShape,
        canvas_width: f32,
        look: Look<'_>,
    ) {
        let ClipShape { x0, x1, top, .. } = shape;
        let Look {
            color,
            parts,
            selected,
            alpha,
        } = look;
        let body = Path::rounded_rectangle(
            Point::new(x0, top),
            Size::new(x1 - x0, shape.height),
            shape.radius().into(),
        );
        if shape.strip {
            let strength = if selected { 1.0 } else { STRIP_ALPHA };
            frame.fill(&body, with_alpha(color, strength * alpha));
            return;
        }
        if matches!(state.clips.get(&placement.clip), Some(Clip::Empty(_))) {
            draw_empty_clip_body(frame, &body, selected, alpha);
            return;
        }
        let midi = state.clips.get(&placement.clip).and_then(Clip::as_midi);
        // A selected clip with several instruments' notes keeps its body dark, so their
        // colors stay readable.
        let several = midi.is_some_and(|clip| {
            let with_notes = clip.parts.values().filter(|part| !part.notes.is_empty());
            with_notes.count() > 1
        });
        let solid = selected && !several;
        let dim = Color {
            a: UNSELECTED_ALPHA,
            ..color
        };
        frame.fill(&body, with_alpha(if solid { color } else { dim }, alpha));
        let wave = with_alpha(if solid { TEXT_ON_COLOR } else { color }, alpha);
        self.draw_waveform(frame, state, placement, shape, canvas_width, wave);
        let note_color = |part| {
            if solid {
                return wave;
            }
            let color = parts.get(&part).copied().unwrap_or(UNPLAYED_COLOR);
            with_alpha(color, alpha)
        };
        self.draw_notes(frame, state, placement, shape, note_color);
        if midi.is_some() && !selected {
            frame.fill_rectangle(
                Point::new(x0 + 2.0, top),
                Size::new((x1 - x0 - 4.0).max(0.0), shape.edge_height()),
                with_alpha(color, alpha),
            );
        }
        if selected && several {
            frame.with_clip(
                Rectangle {
                    x: x0.max(0.0),
                    y: top,
                    width: (x1 - x0.max(0.0)).max(0.0),
                    height: shape.name_height(),
                },
                |frame| frame.fill(&body, with_alpha(color, alpha)),
            );
            frame.stroke(
                &body,
                Stroke::default()
                    .with_width(SELECTED_OUTLINE)
                    .with_color(with_alpha(color, alpha)),
            );
        }
    }

    /// Right-clicked clips, shrinking towards their centres with everything in them.
    /// They have a layer of their own, so that a frame of this does not redraw the other clips.
    pub(super) fn draw_exits(&self, frame: &mut canvas::Frame, size: Size) {
        let Some(state) = self.state() else {
            return;
        };
        let colors = track_colors(state);
        let now = Instant::now();
        for fade in &self.app.clip_fades {
            let ClipFadeKind::Out {
                placement,
                selected,
            } = &fade.kind
            else {
                continue;
            };
            let Some(shape) = self.shape(Lane::of(placement), placement.range) else {
                continue;
            };
            let area = shape.bounds();
            let parts = part_colors(state, placement.track);
            let look = Look {
                color: colors[&placement.track],
                parts: &parts,
                selected: *selected,
                alpha: 1.0,
            };
            shrunk(frame, area, exit_scale(fade.seconds(now)), |frame| {
                self.draw_clip(frame, state, placement, shape, size.width, look);
                if let Some(title) = clip_title(state, placement).filter(|_| !shape.strip) {
                    let ink = if *selected {
                        TEXT_ON_COLOR
                    } else {
                        theme::TEXT
                    };
                    // Not `draw_clip_label`: a clip inside a clip would lose the scale.
                    frame.fill_text(clip_label_text(title, shape, ink));
                }
            });
        }
    }

    /// A thin line down each side of the clip under the pointer, to say it can be resized.
    fn draw_edge_lines(
        &self,
        frame: &mut canvas::Frame,
        state: &ProjectState,
        input: &OverlayInput,
    ) {
        let Some(id) = self.edges_shown_on(input.drag, input.hover) else {
            return;
        };
        let Some(placement) = state.placements.get(&id) else {
            return;
        };
        let Some(shape) = self.shape(Lane::of(placement), placement.range) else {
            return;
        };
        draw_grip(frame, Edge::Start, shape.bounds(), theme::TEXT);
        draw_grip(frame, Edge::End, shape.bounds(), theme::TEXT);
    }

    /// The notes of a MIDI clip, under its name.
    fn draw_notes(
        &self,
        frame: &mut canvas::Frame,
        state: &ProjectState,
        placement: &Placement,
        shape: ClipShape,
        color: impl Fn(PartNumber) -> Color,
    ) {
        let ClipShape { x0, x1, top, .. } = shape;
        let Some(clip) = state.clips.get(&placement.clip).and_then(Clip::as_midi) else {
            return;
        };
        let area = Rectangle {
            x: x0,
            y: top + shape.name_height(),
            width: x1 - x0,
            height: shape.content_height(),
        };
        let offset = Tick(placement.source_offset_ticks);
        let visible = Tick(placement.range.length());
        for (note, part) in note_rects(clip, offset, visible, area) {
            frame.fill_rectangle(note.position(), note.size(), color(part));
        }
        // A thin line wherever the clip starts again.
        let view = self.viewport();
        let line = with_alpha(theme::TEXT, color(PartNumber::FIRST).a);
        for pass in loop_passes(offset.0, visible.0, clip.length).skip(1) {
            let x = view.tick_to_x(Tick(placement.range.start.0 + pass.at));
            frame.fill_rectangle(
                Point::new(x, area.y),
                Size::new(LOOP_LINE_WIDTH, top + shape.height - area.y),
                line,
            );
        }
    }

    /// The top and height on the canvas of the row that holds `lane`. Without a lane, those of
    /// the empty row after the last track.
    fn row_box(&self, lane: Option<Lane>) -> (f32, f32) {
        let row = lane
            .and_then(|lane| self.rows.slot(lane))
            .map(|slot| self.rows.rows()[slot.row]);
        let (top, height) = row.map_or((self.rows.height(), TRACK_ROW_HEIGHT), |row| {
            (row.top, row.height)
        });
        (ArrangeRows::screen_y(self.viewport(), top), height)
    }

    /// What a drag out of the library would do here: the area that makes a new track, and
    /// the clip or the refusal under the pointer.
    fn draw_library_drop(&self, frame: &mut canvas::Frame, size: Size) {
        let Some(state) = self.state() else {
            return;
        };
        let drag = &self.app.browser.drag;
        if !drag.is_dragging() {
            return;
        }
        let drop = self.app.timeline_drop();
        let lit = matches!(
            drop,
            Some(TimelineDrop::KitTrack | TimelineDrop::AudioClip { lane: None, .. })
        );
        let ink = if lit { theme::TEXT } else { theme::TEXT_MUTED };
        let (top, height) = self.row_box(None);
        let area = lane_of(size, top, height);
        frame.fill(
            &area,
            with_alpha(theme::RAISED, if lit { 1.0 } else { 0.5 }),
        );
        frame.stroke(&area, Stroke::default().with_color(ink));
        let content = if drag.drags_kit() {
            "Drop here to add a Drum Kit track"
        } else {
            "Drop here to add an audio track"
        };
        frame.fill_text(Text {
            content: content.to_owned(),
            position: Point::new(8.0, top + 8.0),
            color: ink,
            size: theme::LABEL_SIZE.into(),
            font: theme::BODY_FONT,
            ..Text::default()
        });

        match drop {
            Some(TimelineDrop::AudioClip { lane, start }) => {
                let color = lane.map_or(theme::TEXT_MUTED, |lane| track_color(state, lane.track));
                self.draw_dropped_clip(frame, size, state, start, self.row_box(lane), color);
            }
            Some(TimelineDrop::Refused { track }) => {
                let (top, height) = self.row_box(Some(Lane::main(track)));
                let x = drag.timeline_pointer().map_or(0.0, |at| at.x);
                draw_refused_lane(frame, size, top, height);
                draw_reason(frame, size, top + height, x, AUDIO_ON_INSTRUMENT);
            }
            Some(TimelineDrop::KitTrack) | None => {}
        }
    }

    /// The clip a dragged sound would make, as long as the sound, and the line it snaps to.
    fn draw_dropped_clip(
        &self,
        frame: &mut canvas::Frame,
        size: Size,
        state: &ProjectState,
        start: Tick,
        (top, height): (f32, f32),
        color: Color,
    ) {
        let seconds = self.app.browser.drag.dragged_seconds().unwrap_or(0.0);
        let samples = (seconds * f64::from(state.project_sample_rate)).round() as u64;
        let extent = full_extent(
            TickRange { start, end: start },
            0,
            samples,
            &state.tempo_map,
            state.project_sample_rate,
        );
        let view = self.viewport();
        let x = view.tick_to_x(extent.start);
        let width = (view.tick_to_x(extent.end) - x).max(CLIP_INSET_X);
        let ghost = Path::rounded_rectangle(
            Point::new(x, top + CLIP_TOP),
            Size::new(width, height - CLIP_ROW_GAP),
            CLIP_RADIUS.into(),
        );
        frame.fill(&ghost, with_alpha(color, GHOST_ALPHA));
        let line = Path::line(Point::new(x, RULER_HEIGHT), Point::new(x, size.height));
        frame.stroke(
            &line,
            Stroke::default().with_width(1.0).with_color(theme::TEXT),
        );
    }

    fn draw_refused_drop(&self, frame: &mut canvas::Frame, size: Size, input: &OverlayInput) {
        let Some(Drag::Placement {
            id,
            grab_offset,
            origin,
            ..
        }) = input.drag
        else {
            return;
        };
        let (Some(state), Some(pointer)) = (self.state(), input.hover) else {
            return;
        };
        let view = self.viewport();
        let Some(lane) = self.drop_lane(pointer.y, origin) else {
            return;
        };
        let Some(reason) = drop_refusal(state, id, lane.track) else {
            return;
        };
        let (top, height) = self.row_box(Some(lane));
        draw_refused_lane(frame, size, top, height);

        let placement = &state.placements[&id];
        let width = view.tick_to_x(placement.range.end) - view.tick_to_x(placement.range.start);
        let start = self.dragged_tick(pointer.x, grab_offset, self.snap_for(input.alt));
        let x = view.tick_to_x(start);
        let ghost = Path::rounded_rectangle(
            Point::new(x, top + CLIP_TOP),
            Size::new(width, height - CLIP_ROW_GAP),
            CLIP_RADIUS.into(),
        );
        let color = track_color(state, placement.track);
        frame.fill(&ghost, with_alpha(color, GHOST_ALPHA));
        draw_reason(frame, size, top + height, x, reason);
    }

    /// While a clip is over another row than the one it came from: that row tinted, the clip
    /// outlined, and a faint copy where it was.
    fn draw_drag_marks(&self, frame: &mut canvas::Frame, size: Size, input: &OverlayInput) {
        let Some(Drag::Placement {
            id,
            origin,
            origin_start,
            ..
        }) = input.drag
        else {
            return;
        };
        let Some(state) = self.state() else {
            return;
        };
        let Some(placement) = state.placements.get(&id) else {
            return;
        };
        let lane = Lane::of(placement);
        if lane == origin {
            return;
        }
        let color = track_color(state, placement.track);
        let parts = part_colors(state, placement.track);
        let (top, height) = self.row_box(Some(lane));
        frame.fill_rectangle(
            Point::new(0.0, top),
            Size::new(size.width, height - 1.0),
            with_alpha(color, TARGET_TINT_ALPHA),
        );
        let mut left = placement.clone();
        left.track = origin.track;
        left.sub_track = origin.sub_track;
        left.range = TickRange {
            start: origin_start,
            end: Tick(origin_start.0 + placement.range.length()),
        };
        if let Some(shape) = self.shape(origin, left.range) {
            let look = Look {
                color: track_color(state, origin.track),
                parts: &part_colors(state, origin.track),
                selected: false,
                alpha: LEFT_BEHIND_ALPHA,
            };
            self.draw_named_clip(frame, state, &left, shape, size.width, look);
        }
        // Again on top of the tint.
        if let Some(shape) = self.shape(lane, placement.range) {
            let look = Look {
                color,
                parts: &parts,
                selected: self.app.view.selected_placement == Some(id),
                alpha: silence(&rows_playing(state), placement),
            };
            self.draw_named_clip(frame, state, placement, shape, size.width, look);
            let bounds = shape.bounds();
            let outline =
                Path::rounded_rectangle(bounds.position(), bounds.size(), shape.radius().into());
            frame.stroke(
                &outline,
                Stroke::default()
                    .with_width(SELECTED_OUTLINE)
                    .with_color(theme::TEXT),
            );
        }
    }

    fn draw_waveform(
        &self,
        frame: &mut canvas::Frame,
        state: &ProjectState,
        placement: &Placement,
        shape: ClipShape,
        canvas_width: f32,
        color: Color,
    ) {
        let ClipShape { x0, x1, top, .. } = shape;
        let Some(clip) = state.clips.get(&placement.clip).and_then(Clip::as_audio) else {
            return;
        };
        let asset_id = clip.asset;
        let (Some(asset), Some(peaks)) = (
            state.assets.get(&asset_id),
            self.app.view.peaks.get(&asset_id),
        ) else {
            return;
        };
        let view = self.viewport();
        let sizes: Vec<u32> = peaks
            .levels
            .iter()
            .map(|level| level.frames_per_bucket)
            .collect();
        let trim_end = clip.source_start + clip.source_length;

        let half_height = shape.content_height() / 2.0;
        let center_y = top + shape.name_height() + half_height;
        // Bars are anchored to the clip's left edge so they do not shimmer while scrolling.
        let first_bar = ((x0.max(0.0) - x0) / WAVE_BAR_STEP).floor() as i32;
        let last_bar = ((x1.min(canvas_width) - x0) / WAVE_BAR_STEP).ceil() as i32;
        for bar in first_bar..last_bar {
            let bar_x = x0 + bar as f32 * WAVE_BAR_STEP;
            if bar_x + WAVE_BAR_WIDTH > x1 {
                break;
            }
            let from = view.x_to_tick(bar_x);
            let to = view.x_to_tick(bar_x + WAVE_BAR_WIDTH);
            let source = |tick| {
                tick_to_source_frame(
                    tick,
                    placement.range.start,
                    placement.source_offset_samples,
                    clip,
                    asset,
                    &state.tempo_map,
                    state.project_sample_rate,
                )
            };
            let start_frame = source(from);
            if start_frame >= trim_end {
                break;
            }
            let untrimmed_end_frame = source(to);
            // Each bar picks its own level from the frames it covers, so a tempo change inside
            // the placement cannot leave the later bars on the wrong level.
            let frames_per_pixel =
                untrimmed_end_frame.saturating_sub(start_frame) as f64 / f64::from(WAVE_BAR_WIDTH);
            let level = &peaks.levels[peak_level_for(frames_per_pixel, &sizes)];
            let end_frame = untrimmed_end_frame.min(trim_end);
            let Some((min, max)) = bucket_extent(level, peaks.channels, start_frame, end_frame)
            else {
                continue;
            };
            // The square root lifts quiet passages so the bars read as a shape, not as spikes.
            let loudness = max.abs().max(min.abs()).clamp(0.0, 1.0).sqrt();
            let bar_height = (loudness * half_height * 2.0).max(WAVE_BAR_WIDTH);
            let bar_shape = Path::rounded_rectangle(
                Point::new(bar_x, center_y - bar_height / 2.0),
                Size::new(WAVE_BAR_WIDTH, bar_height),
                (WAVE_BAR_WIDTH / 2.0).into(),
            );
            frame.fill(&bar_shape, color);
        }
    }

    /// The loop strip, the ruler, the loop band and the playhead. Drawn fresh each frame
    /// because the header has to sit above placements that scroll under it, and the
    /// playhead moves.
    pub(super) fn draw_overlay(&self, frame: &mut canvas::Frame, size: Size, input: &OverlayInput) {
        let Some(state) = self.state() else {
            return;
        };
        let view = self.viewport();
        // Under the ruler, which covers the top of a line that has scrolled up.
        self.draw_drag_marks(frame, size, input);
        self.draw_edge_lines(frame, state, input);
        draw_selection_box(frame, input.drag);
        self.draw_cut(frame, input);
        self.draw_refused_drop(frame, size, input);
        self.draw_library_drop(frame, size);
        frame.fill_rectangle(
            Point::ORIGIN,
            Size::new(size.width, LOOP_STRIP_HEIGHT),
            theme::WINDOW,
        );
        frame.fill_rectangle(
            Point::new(0.0, LOOP_STRIP_HEIGHT),
            Size::new(size.width, RULER_HEIGHT - LOOP_STRIP_HEIGHT),
            theme::PANEL,
        );
        frame.fill_text(Text {
            content: "Double-click and drag to loop".to_owned(),
            position: Point::new(8.0, 3.0),
            color: theme::TEXT_MUTED,
            size: theme::SMALL_SIZE.into(),
            font: theme::BODY_FONT,
            ..Text::default()
        });
        let looping = self.app.is_looping();
        let loop_x = self
            .app
            .view
            .loop_range
            .map(|range| (view.tick_to_x(range.start), view.tick_to_x(range.end)));
        if let Some((x0, x1)) = loop_x {
            let alpha = if looping { 1.0 } else { 0.35 };
            let band = Path::rounded_rectangle(
                Point::new(x0, LOOP_STRIP_HEIGHT + LOOP_BAND_INSET),
                Size::new(
                    x1 - x0,
                    RULER_HEIGHT - LOOP_STRIP_HEIGHT - 2.0 * LOOP_BAND_INSET,
                ),
                4.0.into(),
            );
            frame.fill(
                &band,
                Color {
                    a: alpha,
                    ..theme::CYCLE
                },
            );
        }
        for line in grid_lines(&state.time_signatures, view, size.width, Snap::Beat) {
            if line.kind != LineKind::Bar {
                continue;
            }
            let inside_loop = looping && loop_x.is_some_and(|(x0, x1)| line.x >= x0 && line.x < x1);
            frame.fill_text(Text {
                content: line.bar.to_string(),
                position: Point::new(line.x + 6.0, LOOP_STRIP_HEIGHT + 3.0),
                color: if inside_loop {
                    TEXT_ON_COLOR
                } else {
                    theme::TEXT_MUTED
                },
                size: theme::SMALL_SIZE.into(),
                font: theme::BODY_FONT,
                ..Text::default()
            });
        }
        let x = view.tick_to_x(self.app.playhead());
        frame.fill_rectangle(
            Point::new(x - PLAYHEAD_WIDTH / 2.0, LOOP_STRIP_HEIGHT),
            Size::new(PLAYHEAD_WIDTH, size.height - LOOP_STRIP_HEIGHT),
            theme::TEXT,
        );
        let handle = Path::rounded_rectangle(
            Point::new(x - PLAYHEAD_HANDLE / 2.0, LOOP_STRIP_HEIGHT),
            Size::new(PLAYHEAD_HANDLE, PLAYHEAD_HANDLE),
            3.0.into(),
        );
        frame.fill(&handle, theme::TEXT);
        if let Some(Drag::Edge { id, edge }) = input.drag {
            self.draw_edge_drag(frame, id, edge);
        }
    }

    /// The Cut tool's line: following the pointer's row while hovering, and stretched over the
    /// rows it will cut while dragging, with those placements outlined.
    fn draw_cut(&self, frame: &mut canvas::Frame, input: &OverlayInput) {
        let Some(state) = self.state() else {
            return;
        };
        let (tick, y_a, y_b) = match input.drag {
            Some(Drag::Cut {
                tick,
                first_y,
                last_y,
            }) => (tick, first_y, last_y),
            Some(_) => return,
            None => {
                let Some(hover) = input.hover.filter(|_| self.app.view.tool == Tool::Cut) else {
                    return;
                };
                if hover.y < RULER_HEIGHT || self.row_under(hover.y).is_none() {
                    return;
                }
                (
                    self.snapped(hover.x, self.snap_for(input.alt)),
                    hover.y,
                    hover.y,
                )
            }
        };
        let (Some(first), Some(last)) = (
            self.nearest_row(y_a.min(y_b)),
            self.nearest_row(y_a.max(y_b)),
        ) else {
            return;
        };
        let view = self.viewport();
        let top = ArrangeRows::screen_y(view, self.rows.rows()[first].top);
        let bottom = ArrangeRows::screen_y(view, self.rows.rows()[last].bottom());
        let x = view.tick_to_x(tick);
        frame.fill_rectangle(
            Point::new(x - CUT_LINE_WIDTH / 2.0, top),
            Size::new(CUT_LINE_WIDTH, bottom - top),
            theme::TEXT,
        );
        if !matches!(input.drag, Some(Drag::Cut { .. })) {
            return;
        }
        for id in self.placements_crossed_by_cut(tick, y_a, y_b) {
            let Some(bounds) = self.placement_bounds(state, id) else {
                continue;
            };
            let outline =
                Path::rounded_rectangle(bounds.position(), bounds.size(), SHORT_CLIP_RADIUS.into());
            frame.stroke(
                &outline,
                Stroke::default().with_width(1.5).with_color(theme::TEXT),
            );
        }
    }

    /// Where a placement is drawn, without the scroll clipping.
    fn placement_bounds(&self, state: &ProjectState, id: PlacementId) -> Option<Rectangle> {
        let placement = state.placements.get(&id)?;
        Some(self.shape(Lane::of(placement), placement.range)?.bounds())
    }

    /// While an edge is dragged: a dashed outline of how far the placement can grow, the
    /// grip (amber at the limit) and the edge's position in the ruler.
    fn draw_edge_drag(&self, frame: &mut canvas::Frame, id: PlacementId, edge: Edge) {
        let Some(state) = self.state() else {
            return;
        };
        let Some(placement) = state.placements.get(&id) else {
            return;
        };
        let Some(clip) = state.clips.get(&placement.clip) else {
            return;
        };
        let Some(bounds) = self.placement_bounds(state, id) else {
            return;
        };
        let extent = match clip {
            // A MIDI clip loops, so it has no furthest edge: only the one being dragged shows.
            Clip::Midi(_) => placement.range,
            Clip::Audio(audio) => {
                let Some(asset) = state.assets.get(&audio.asset) else {
                    return;
                };
                let clip_samples = frames_to_project_samples(
                    audio.source_length,
                    asset.sample_rate,
                    state.project_sample_rate,
                );
                full_extent(
                    placement.range,
                    placement.source_offset_samples,
                    clip_samples,
                    &state.tempo_map,
                    state.project_sample_rate,
                )
            }
            Clip::Empty(empty) => full_extent(
                placement.range,
                placement.source_offset_samples,
                empty.length_samples,
                &state.tempo_map,
                state.project_sample_rate,
            ),
        };
        let view = self.viewport();
        let ghost_x0 = view.tick_to_x(extent.start) + CLIP_INSET_X;
        let ghost_x1 = (view.tick_to_x(extent.end) - CLIP_INSET_X).max(ghost_x0);
        let ghost = Path::rounded_rectangle(
            Point::new(ghost_x0, bounds.y),
            Size::new(ghost_x1 - ghost_x0, bounds.height),
            CLIP_RADIUS.min(bounds.height / 4.0).into(),
        );
        frame.stroke(
            &ghost,
            Stroke {
                line_dash: LineDash {
                    segments: &DASH,
                    offset: 0,
                },
                ..Stroke::default()
                    .with_width(1.5)
                    .with_color(theme::TEXT_MUTED)
            },
        );

        let (edge_tick, limit_tick) = match edge {
            Edge::Start => (placement.range.start, extent.start),
            Edge::End => (placement.range.end, extent.end),
        };
        let at_limit = !matches!(clip, Clip::Midi(_)) && edge_tick.0.abs_diff(limit_tick.0) <= 1;
        let color = if at_limit { theme::CYCLE } else { theme::TEXT };
        draw_grip(frame, edge, bounds, color);

        // The tag sits inside the clip, on the inner side of the moving edge: the ruler above
        // holds the bar numbers, and the dragged edge should stay in plain view.
        let edge_x = view.tick_to_x(edge_tick);
        let unclamped_x = match edge {
            Edge::Start => edge_x + TAG_GAP,
            Edge::End => edge_x - TAG_GAP - TAG_WIDTH,
        };
        let tag_x = unclamped_x.clamp(0.0, (frame.width() - TAG_WIDTH).max(0.0));
        let tag_y = bounds.y + (bounds.height - TAG_HEIGHT) / 2.0;
        let tag = Path::rounded_rectangle(
            Point::new(tag_x, tag_y),
            Size::new(TAG_WIDTH, TAG_HEIGHT),
            4.0.into(),
        );
        frame.fill(&tag, color);
        frame.fill_text(Text {
            content: bar_beat_sixteenth(&state.time_signatures, edge_tick).to_string(),
            position: Point::new(tag_x + 6.0, tag_y + 1.0),
            color: TEXT_ON_COLOR,
            size: theme::SMALL_SIZE.into(),
            font: theme::BODY_FONT,
            ..Text::default()
        });
    }
}

/// `color` with its opacity scaled by `alpha`, for a clip that is fading.
/// A row of the timeline as a rounded box.
fn lane_of(size: Size, top: f32, height: f32) -> Path {
    Path::rounded_rectangle(
        Point::new(0.5, top + 0.5),
        Size::new(size.width - 1.0, height - 2.0),
        CLIP_RADIUS.into(),
    )
}

/// Marks the row at `top` as one that will not take the drop.
fn draw_refused_lane(frame: &mut canvas::Frame, size: Size, top: f32, height: f32) {
    let lane = lane_of(size, top, height);
    frame.fill(&lane, with_alpha(theme::RECORD, 0.16));
    frame.stroke(
        &lane,
        Stroke::default().with_width(1.0).with_color(theme::RECORD),
    );
}

/// The box under a refused row that says why, at `x` where the drop would have gone.
fn draw_reason(frame: &mut canvas::Frame, size: Size, bottom: f32, x: f32, reason: &str) {
    let position = Point::new(
        x.clamp(0.0, (size.width - REFUSAL_SIZE.width).max(0.0)),
        bottom + 4.0,
    );
    let message_box = Path::rounded_rectangle(position, REFUSAL_SIZE, CLIP_RADIUS.into());
    frame.fill(&message_box, theme::RAISED);
    frame.stroke(
        &message_box,
        Stroke::default().with_width(1.0).with_color(theme::RECORD),
    );
    frame.fill_text(Text {
        content: reason.to_owned(),
        position: Point::new(position.x + 14.0, position.y + 8.0),
        color: theme::TEXT,
        size: theme::SMALL_SIZE.into(),
        font: theme::BODY_FONT,
        ..Text::default()
    });
}

fn with_alpha(color: Color, alpha: f32) -> Color {
    Color {
        a: color.a * alpha,
        ..color
    }
}

/// An empty placeholder: a dashed outline over a faint fill, and no waveform.
fn draw_empty_clip_body(frame: &mut canvas::Frame, body: &Path, selected: bool, alpha: f32) {
    let (fill_alpha, outline) = if selected {
        (0.22, theme::TEXT)
    } else {
        (0.1, theme::TEXT_MUTED)
    };
    frame.fill(
        body,
        Color {
            a: fill_alpha * alpha,
            ..theme::TEXT
        },
    );
    let outline = with_alpha(outline, alpha);
    frame.stroke(
        body,
        Stroke {
            line_dash: LineDash {
                segments: &DASH,
                offset: 0,
            },
            ..Stroke::default().with_width(1.5).with_color(outline)
        },
    );
}

/// Where one clip is drawn, on the canvas.
#[derive(Clone, Copy)]
struct ClipShape {
    x0: f32,
    x1: f32,
    top: f32,
    height: f32,
    /// A strip of a folded track: no name and nothing in it.
    strip: bool,
}

impl ClipShape {
    fn is_short(self) -> bool {
        self.height < SHORT_CLIP
    }

    fn name_height(self) -> f32 {
        if self.is_short() {
            SHORT_CLIP_NAME_HEIGHT
        } else {
            CLIP_NAME_HEIGHT
        }
    }

    fn content_height(self) -> f32 {
        self.height - self.name_height() - CLIP_BOTTOM_MARGIN
    }

    fn radius(self) -> f32 {
        if self.strip {
            STRIP_RADIUS
        } else if self.is_short() {
            SHORT_CLIP_RADIUS
        } else {
            CLIP_RADIUS
        }
    }

    fn edge_height(self) -> f32 {
        if self.is_short() {
            SHORT_MIDI_EDGE_HEIGHT
        } else {
            MIDI_EDGE_HEIGHT
        }
    }

    fn bounds(self) -> Rectangle {
        Rectangle {
            x: self.x0,
            y: self.top,
            width: self.x1 - self.x0,
            height: self.height,
        }
    }
}

/// The rows that play, for each track that has sub-tracks.
type PlayingRows = HashMap<TrackId, BTreeSet<Option<SubTrackId>>>;

fn rows_playing(state: &ProjectState) -> PlayingRows {
    state
        .tracks
        .iter()
        .filter(|(_, track)| !track.sub_tracks.is_empty())
        .map(|(id, _)| (*id, state.rows_playing(*id)))
        .collect()
}

/// How faint `placement` is drawn because its row does not play.
fn silence(playing: &PlayingRows, placement: &Placement) -> f32 {
    let silent = playing
        .get(&placement.track)
        .is_some_and(|rows| !rows.contains(&placement.sub_track));
    if silent { SILENT_ALPHA } else { 1.0 }
}

/// How one clip is drawn.
#[derive(Clone, Copy)]
struct Look<'a> {
    color: Color,
    parts: &'a PartColors,
    selected: bool,
    alpha: f32,
}

/// The color of each part a track plays.
type PartColors = HashMap<PartNumber, Color>;

/// The bar on one side of a placement that shows it can be dragged.
fn clip_title(state: &ProjectState, placement: &Placement) -> Option<String> {
    Some(match state.clips.get(&placement.clip)? {
        Clip::Audio(audio) => clip_label(&state.assets.get(&audio.asset)?.path).to_owned(),
        Clip::Midi(_) => "MIDI".to_owned(),
        Clip::Empty(_) => "Empty".to_owned(),
    })
}

fn clip_label_text(content: String, shape: ClipShape, color: Color) -> Text {
    let (down, size) = if shape.is_short() {
        (1.0, SHORT_CLIP_NAME_SIZE)
    } else {
        (4.0, theme::SMALL_SIZE)
    };
    Text {
        content,
        position: Point::new(shape.x0.max(0.0) + 6.0, shape.top + down),
        color,
        size: size.into(),
        font: theme::BODY_FONT,
        ..Text::default()
    }
}

/// The clip's name at its top left, cut off at the clip's edge.
fn draw_clip_label(frame: &mut canvas::Frame, title: String, shape: ClipShape, color: Color) {
    let left = shape.x0.max(0.0);
    let clip_bounds = Rectangle {
        x: left,
        y: shape.top,
        width: (shape.x1 - left).max(0.0),
        height: shape.height,
    };
    frame.with_clip(clip_bounds, |frame| {
        frame.fill_text(clip_label_text(title, shape, color));
    });
}

fn draw_selection_box(frame: &mut canvas::Frame, drag: Option<Drag>) {
    let Some(Drag::Box { from, to }) = drag else {
        return;
    };
    let area = Path::rectangle(
        Point::new(from.x.min(to.x), from.y.min(to.y)),
        Size::new((to.x - from.x).abs(), (to.y - from.y).abs()),
    );
    frame.fill(&area, with_alpha(theme::TEXT, 0.12));
    frame.stroke(
        &area,
        Stroke::default().with_width(1.0).with_color(theme::TEXT),
    );
}

fn draw_grip(frame: &mut canvas::Frame, edge: Edge, clip: Rectangle, color: Color) {
    let width = GRIP_WIDTH.min(clip.width / 3.0);
    let x = match edge {
        Edge::Start => clip.x,
        Edge::End => clip.x + clip.width - width,
    };
    let inset = GRIP_INSET_Y.min(clip.height / 4.0);
    let grip = Path::rounded_rectangle(
        Point::new(x, clip.y + inset),
        Size::new(width, clip.height - 2.0 * inset),
        Radius::new(width / 2.0),
    );
    frame.fill(&grip, Color { a: 0.85, ..color });
}
