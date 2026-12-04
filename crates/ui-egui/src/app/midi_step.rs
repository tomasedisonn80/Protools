//! Assemble note and chord steps from the selected MIDI track's live input.

use super::{Samples, SoundApp, TrackId, json};
use soundcraft_mix::LiveMidi;
use soundcraft_model::{MidiInput, Route};
use soundcraft_playback::midi::MidiFeed;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

#[derive(Default)]
pub(crate) struct LiveStepInput {
    pub(crate) enabled: bool,
    active: Option<StepCapture>,
}

struct StepCapture {
    track: TrackId,
    input: Route,
    feed: Arc<MidiFeed>,
    at: Samples,
    held: BTreeSet<(u8, u8, u8)>,
    notes: BTreeMap<u8, u8>,
}

impl StepCapture {
    fn new(track: TrackId, input: Route, feed: Arc<MidiFeed>, at: Samples) -> Self {
        feed.set_step_input(true);
        Self { track, input, feed, at, held: BTreeSet::new(), notes: BTreeMap::new() }
    }

    fn consume(&mut self, event: LiveMidi) -> bool {
        let channel = event.status & 0x0F;
        let device = self.feed.ports().name(event.port);
        if !MidiInput::of(&self.input).accepts(device, channel) {
            return false;
        }
        let key = (event.port, channel, event.data1);
        match event.status & 0xF0 {
            0x90 if event.data2 != 0 => {
                self.held.insert(key);
                self.notes.entry(event.data1).and_modify(|velocity| *velocity = (*velocity).max(event.data2)).or_insert(event.data2);
                false
            }
            0x80 | 0x90 => self.held.remove(&key) && self.held.is_empty(),
            _ => {
                self.cancel();
                false
            }
        }
    }

    fn cancel(&mut self) {
        self.held.clear();
        self.notes.clear();
    }

    fn drain(&mut self, at: Samples) -> Vec<BTreeMap<u8, u8>> {
        let (events, lost) = self.feed.take_step_input();
        if self.at != at || lost {
            self.cancel();
            self.at = at;
        }
        let mut steps = Vec::new();
        for event in events {
            if self.consume(event) {
                steps.push(std::mem::take(&mut self.notes));
            }
        }
        steps
    }
}

impl Drop for StepCapture {
    fn drop(&mut self) {
        self.feed.set_step_input(false);
    }
}

impl SoundApp {
    pub(crate) fn step_input_track(&self) -> Option<TrackId> {
        let session = self.engine.session();
        crate::midi_editor::target_clip(self)
            .and_then(|clip| session.find_clip(clip).map(|(track, _)| track))
            .or_else(|| session.edit.selected_tracks.iter().copied().find(|&id| session.track(id).is_some_and(|track| track.kind.is_midi())))
    }

    fn live_step_target(&self) -> Option<(TrackId, Route, Arc<MidiFeed>)> {
        if !self.midi_step.enabled || !self.ui.show_midi_keyboard || self.is_playing() || self.engine.transport.recording {
            return None;
        }
        let track = self.engine.session().track(self.step_input_track()?)?;
        let feed = Arc::clone(self.midi_inputs.as_ref()?.feed());
        Some((track.id, track.mixer.input.clone(), feed))
    }

    pub(crate) fn service_live_step_input(&mut self) {
        if !self.ui.show_midi_keyboard {
            self.midi_step.enabled = false;
        }
        let target = self.live_step_target();
        let at = self.engine.session().edit.selection.start;
        if !self
            .midi_step
            .active
            .as_ref()
            .zip(target.as_ref())
            .is_some_and(|(active, (track, input, feed))| active.track == *track && active.input == *input && Arc::ptr_eq(&active.feed, feed))
        {
            self.midi_step.active = None;
            self.midi_step.active = target.map(|(track, input, feed)| StepCapture::new(track, input, feed, at));
        }
        let Some(active) = &mut self.midi_step.active else { return };
        let track = active.track;
        for notes in active.drain(at) {
            self.enter_step(track, notes);
        }
        if let Some(active) = &mut self.midi_step.active {
            active.at = self.engine.session().edit.selection.start;
        }
    }

    pub(crate) fn enter_step(&mut self, track: TrackId, notes: impl IntoIterator<Item = (u8, u8)>) {
        let notes: Vec<_> = notes.into_iter().take(16).map(|(pitch, velocity)| json!({"pitch": pitch, "velocity": velocity})).collect();
        if let Ok(result) = self.run(
            "event.step_input",
            json!({
                "track": track.0,
                "notes": notes,
                "duration": self.ops.step_duration_ticks,
                "tuplet": {"notes": self.ops.step_tuplet_notes, "in_time_of": self.ops.step_tuplet_in_time_of},
                "gate_percent": self.ops.step_gate_percent,
            }),
        ) {
            let _ = self.run("transport.locate", json!({"at": result["next"]}));
        }
    }
}
