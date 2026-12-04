/// Which main window is in front (Window › Mix / Edit).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum MainWindow {
    Edit,
    Mix,
}

/// Drag-and-drop payload: an audio file (source id) dragged from the Clip List.
#[derive(Debug, Clone, Copy)]
pub struct DragSource(pub u64);

/// A registered movie dragged from the Clip List.
#[derive(Debug, Clone, Copy)]
pub(crate) struct DragPicture(pub soundcraft_model::SourceId);

/// Drag-and-drop payload for a Clip List entry without a timeline track.
#[derive(Debug, Clone, Copy)]
pub(crate) struct DragCapture {
    pub id: soundcraft_model::ClipId,
    pub midi: bool,
}

impl DragCapture {
    pub fn accepts(self, kind: soundcraft_model::TrackKind) -> bool {
        if self.midi { kind.is_midi() } else { kind == soundcraft_model::TrackKind::Audio }
    }
}

pub(crate) struct PendingPictureStart {
    pub from: soundcraft_time::Samples,
    pub end: Option<soundcraft_time::Samples>,
    pub looped: Option<soundcraft_time::Range>,
    pub deadline: f64,
}

pub(crate) struct PendingOnlineRecord {
    pub source: String,
    pub mode: soundcraft_engine::cmd::OnlineRecordPolicy,
    pub range: Option<soundcraft_time::Range>,
}
