use super::{Rect, Samples, Session, Track, TrackId, pos2};
use soundcraft_model::{EditState, TimelineAxis, TimelineScale, playlist_lane};

pub const HEADER_W: f32 = 136.0;

pub(crate) const PINNED_AREA_HEIGHTS: std::ops::RangeInclusive<f32> = 16.0..=4_096.0;

pub const COLUMN_W: f32 = 112.0;

/// Insert, send and instrument columns: Pro Tools' narrow stacks of slots.
const PLUGIN_COLUMN_W: f32 = 75.0;

/// The track colour strip at the left of each track header.
pub(super) const STRIP_W: f32 = 14.0;

/// The row under the rulers that holds the column titles, when any column is shown.
pub(super) const COLUMN_TITLES_H: f32 = 16.0;

/// An optional Edit-window column: view id, menu label, title and width.
pub(super) type Column = (&'static str, &'static str, &'static str, f32);

pub(super) const COLUMNS: [Column; 7] = [
    ("instruments", "Instruments", "INSTRUMENT", PLUGIN_COLUMN_W),
    ("inserts_ae", "Inserts A-E", "INSERTS A-E", PLUGIN_COLUMN_W),
    ("inserts_fj", "Inserts F-J", "INSERTS F-J", PLUGIN_COLUMN_W),
    ("sends_ae", "Sends A-E", "SENDS A-E", PLUGIN_COLUMN_W),
    ("sends_fj", "Sends F-J", "SENDS F-J", PLUGIN_COLUMN_W),
    ("io", "I/O", "I/O", 94.0),
    ("comments", "Comments", "COMMENTS", COLUMN_W),
];

/// Optional Edit-window columns (View › Edit Window Views) that are switched on, left to right.
pub fn edit_columns(s: &Session) -> Vec<Column> {
    let all = s.edit.flag("edit_view.all");
    COLUMNS.into_iter().filter(|c| all || s.edit.flag(&format!("edit_view.{}", c.0))).collect()
}

/// The meter at the right of a track header: one bar per channel as Pro Tools draws it, at the
/// density of the stereo meter (2.5 pt bars, 1 pt apart, inside a 1 pt rim). Mono and stereo
/// meters share the stereo width.
pub(super) const METER_W: f32 = 8.0;

/// The width of a track header's meter for `channels` channels.
pub fn meter_width(channels: usize) -> f32 {
    let n = channels.clamp(1, soundcraft_mix::MAX_CHANNELS) as f32;
    (2.0 + 2.5 * n + (n - 1.0)).max(METER_W)
}

/// How many bars a track's header meter has: its own channels, or the main output's for the
/// master fader (as on its Mix window strip).
pub fn meter_channels(s: &Session, t: &Track) -> usize {
    let format = if t.kind == soundcraft_model::TrackKind::Master { s.main_format() } else { t.format };
    format.channels().clamp(1, soundcraft_mix::MAX_CHANNELS)
}

/// The width of the track headers (without the optional columns). Like Pro Tools, it widens to fit
/// the widest meter of the tracks shown, so every track's meter starts at the same place.
pub fn track_header_width(s: &Session) -> f32 {
    let widest = s.tracks.iter().filter(|t| super::tracks::in_edit_window(s, t)).map(|t| meter_channels(s, t)).max().unwrap_or(1);
    HEADER_W + meter_width(widest) - METER_W
}

pub fn header_width(s: &Session, cols: &[Column]) -> f32 {
    track_header_width(s) + cols.iter().map(|c| c.3).sum::<f32>()
}

pub const RULER_H: f32 = 17.0;

/// Geometry of the last frame, for hit testing and agents (`ui.inspect`).
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct EditLayout {
    pub timeline: [f32; 4],
    pub tempo_editor: super::tempo_editor::Editor,
    pub rows: Vec<(u64, [f32; 4])>,
    pub scroll_y: f32,
    pub content_h: f32,
    pub pinned_rows: usize,
    pub pinned_bottom: f32,
    pub pinned_scroll_y: f32,
    #[serde(skip)]
    pub(super) focus_options_for: Option<TrackId>,
    pub(crate) zoom_once: bool,
    #[serde(skip)]
    pub(super) zoom_drag: Option<super::zoom_drag::ZoomDrag>,
    /// While Zoom Toggle is on: the vertical scroll to go back to.
    pub(super) zoom_back: Option<f32>,
    /// Fitted tracks on the previous frame.
    #[serde(skip)]
    pub(super) zoom_tracks: Vec<TrackId>,
    /// Follow-hold: the view was moved by something other than the playhead
    /// follow (a manual pan, scrollbar, universe jump, or programmatic
    /// scroll) during playback, so timeline auto-scroll stays paused until
    /// the playhead is scrolled back into view (or the transport
    /// stops/starts, or a scrolling mode is re-selected). Lets the timeline
    /// be inspected anywhere while playing.
    pub follow_hold: bool,
    /// Session `zoom.scroll` seen by the last overlay frame, for telling our
    /// own follow jumps apart from outside view moves.
    pub last_scroll: Samples,
    /// Follow target issued by the last overlay frame (`None` when none).
    pub last_follow_to: Option<Samples>,
    #[serde(skip)]
    pub scroll_carry: f64,
    /// The current swipe's movement per axis until either passes 6 points; it scrolls only along the larger.
    #[serde(skip)]
    pub(super) swipe: egui::Vec2,
}

impl EditLayout {
    pub(crate) fn discard_zoom_drag(&mut self) {
        self.zoom_drag = None;
    }

    pub fn scroll_by(&mut self, dy: f32, view_h: f32) {
        self.scroll_y = (self.scroll_y + dy).clamp(0.0, (self.content_h - view_h + 40.0).max(0.0));
    }

    /// Settle the wheel's vertical scroll on the nearest ordinary lane boundary.
    /// `from` is the scroll offset the last laid-out rows were drawn with; the rows are one
    /// frame behind the offset `scroll_by` just applied.
    pub fn snap_to_track_boundaries(&mut self, view_h: f32, from: f32) {
        let top = self.scrolling_timeline().top();
        let target = self.scroll_y;
        let mut best = target;
        let mut nearest = f32::MAX;
        for (_, row) in self.rows.iter().skip(self.pinned_rows) {
            let boundary = (row[1] - top) + from;
            let distance = (boundary - target).abs();
            if distance < nearest {
                nearest = distance;
                best = boundary;
            }
        }
        self.scroll_y = best.clamp(0.0, (self.content_h - view_h + 40.0).max(0.0));
    }

    pub(super) fn scrolling_timeline(&self) -> Rect {
        let timeline = rect(self.timeline);
        timeline.with_min_y(self.pinned_bottom.max(timeline.top()))
    }

    pub(super) fn row_region(&self, index: usize, full: Rect) -> Rect {
        if index < self.pinned_rows { full.with_max_y(self.pinned_bottom) } else { full.with_min_y(self.pinned_bottom.max(full.top())) }
    }

    pub(crate) fn visible_row(&self, index: usize, bounds: [f32; 4]) -> Option<Rect> {
        let row = rect(bounds);
        let region = self.row_region(index, rect(self.timeline).with_min_x(row.left()));
        let visible = row.intersect(region);
        visible.is_positive().then_some(visible)
    }

    pub(super) fn nearest_track(&self, y: f32) -> Option<TrackId> {
        self.rows
            .iter()
            .enumerate()
            .filter_map(|(index, (id, row))| self.visible_row(index, *row).map(|visible| (TrackId(*id), visible)))
            .min_by(|(_, a), (_, b)| vertical_gap(*a, y).total_cmp(&vertical_gap(*b, y)))
            .map(|(id, _)| id)
    }

    pub(super) fn track_visible_row(&self, track: TrackId) -> Option<Rect> {
        let (index, (_, row)) = self.rows.iter().enumerate().find(|(_, (id, _))| *id == track.0)?;
        self.visible_row(index, *row)
    }

    /// Clears the vertical scroll position Zoom Toggle would restore, so Cancel Zoom Toggle keeps the current scroll.
    pub(crate) fn forget_zoom_back(&mut self) {
        self.zoom_back = None;
        self.zoom_tracks.clear();
    }
}

fn vertical_gap(rect: Rect, y: f32) -> f32 {
    (rect.top() - y).max(y - rect.bottom()).max(0.0)
}

pub fn rect([x0, y0, x1, y1]: [f32; 4]) -> Rect {
    Rect::from_min_max(pos2(x0, y0), pos2(x1, y1))
}

pub(super) fn lane_rect(track: &Track, row: Rect, tl: Rect) -> Rect {
    Rect::from_min_max(pos2(tl.min.x, row.min.y), pos2(tl.max.x, row.min.y + track.height.points()))
}

pub fn x_of(s: &Session, tl: Rect, at: Samples) -> f32 {
    let axis = TimelineAxis::new(s);
    tl.min.x + ((axis.project(at) - axis.project(s.edit.zoom.scroll)) / s.edit.zoom.samples_per_px.max(0.01)) as f32
}

pub fn sample_at(s: &Session, tl: Rect, x: f32) -> Samples {
    let offset = f64::from(x - tl.min.x) * s.edit.zoom.samples_per_px;
    if TimelineScale::for_session(s) == TimelineScale::Samples {
        s.edit.zoom.scroll.saturating_add(soundcraft_time::to_samples(offset))
    } else {
        let axis = TimelineAxis::new(s);
        axis.unproject(axis.project(s.edit.zoom.scroll) + offset)
    }
}

pub(super) fn pixel_span(s: &Session, start: Samples, end: Samples) -> f64 {
    let axis = TimelineAxis::new(s);
    (axis.project(end) - axis.project(start)) / s.edit.zoom.samples_per_px.max(0.01)
}

pub const LANE_H: f32 = playlist_lane::DEFAULT_HEIGHT;

/// Full unfiltered height of a track and its alternate lanes.
pub fn track_height(t: &Track) -> f32 {
    let alt = if t.view == "playlists" { t.playlists.len().saturating_sub(1) as f32 * LANE_H } else { 0.0 };
    t.height.points() + alt
}

pub(super) fn playlist_track_height(track: &Track, edit: &EditState, shown: impl Fn(usize) -> bool) -> f32 {
    let alt: f32 = if track.view == "playlists" {
        (0..track.playlists.len())
            .filter(|&index| index != track.active_playlist && shown(index))
            .map(|index| playlist_lane::height(edit, track.id, index))
            .sum()
    } else {
        0.0
    };
    track.height.points() + alt
}

pub(super) fn displayed_track_height(track: &Track, visibility: &super::PlaylistVisibility, edit: &EditState, pinned: bool) -> f32 {
    let main = if pinned { pinned_height_policy(edit).unwrap_or(track.height.points()) } else { track.height.points() };
    let alt: f32 = if track.view == "playlists" {
        (0..track.playlists.len())
            .filter(|&index| index != track.active_playlist && visibility.lane_is_shown(track, index, edit.selection))
            .map(|index| playlist_lane::height(edit, track.id, index))
            .sum()
    } else {
        0.0
    };
    main + alt
}

/// The pinned-lane height policy: index 0 keeps each track's own height, then the presets.
fn pinned_height_policy(edit: &EditState) -> Option<f32> {
    let height = match edit.value("view.pinned_track_height", 0.0).round().clamp(0.0, 7.0) as usize {
        0 => return None,
        1 => soundcraft_model::TrackHeight::Micro,
        2 => soundcraft_model::TrackHeight::Mini,
        3 => soundcraft_model::TrackHeight::Small,
        4 => soundcraft_model::TrackHeight::Medium,
        5 => soundcraft_model::TrackHeight::Large,
        6 => soundcraft_model::TrackHeight::Jumbo,
        _ => soundcraft_model::TrackHeight::Extreme,
    };
    Some(height.points())
}
