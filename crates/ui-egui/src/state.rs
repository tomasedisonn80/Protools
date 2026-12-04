/// Which main window is in front (Window › Mix / Edit).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum MainWindow {
    Edit,
    Mix,
}

/// Drag-and-drop payload: an audio file (source id) dragged from the Clip List.
#[derive(Debug, Clone, Copy)]
pub struct DragSource(pub u64);

/// Drag-and-drop payload for an independent captured audio range.
#[derive(Debug, Clone, Copy)]
pub(crate) struct DragCapture(pub soundcraft_model::ClipId);
