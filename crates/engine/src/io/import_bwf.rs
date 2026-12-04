//! Per-source Broadcast Wave conversion requested by standard WAV import.

use soundcraft_model::{Session, SourceId};

fn flag(source: SourceId) -> String {
    format!("source.import.bwf.{}", source.0)
}

pub(super) fn mark(session: &mut Session, source: SourceId) {
    session.edit.set_flag(&flag(source), true);
}

pub(super) fn marked(session: &Session, source: SourceId) -> bool {
    session.edit.flag(&flag(source))
}

pub(crate) fn remove(session: &mut Session, source: SourceId) {
    session.edit.set_flag(&flag(source), false);
}

pub(super) fn metadata(time_reference: u64) -> craft_audio::BwfInfo {
    craft_audio::BwfInfo::default().with_description("Imported WAV").with_originator("SoundCraft").with_time_reference(time_reference)
}
