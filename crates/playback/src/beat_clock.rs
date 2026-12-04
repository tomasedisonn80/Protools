//! Schedule tempo-following MIDI Beat Clock from the played timeline.
pub use crate::midi_output::destinations;
use crate::midi_output::{Message, Output, Segment};
use soundcraft_model::Session;
use soundcraft_time::{Samples, TICKS_PER_QUARTER};
use std::sync::atomic::Ordering;

const CLOCK: u8 = 0xF8;
const STEP: i64 = TICKS_PER_QUARTER / 24;

pub(crate) fn schedule(output: &Output, s: &Session, running: &mut Option<u64>, segment: Segment) {
    let Segment { generation, at, end, due, micros_per_sample } = segment;
    if running.replace(generation) != Some(generation) {
        output.send(generation, Message::single(if at == 0 { 0xFA } else { 0xFB }), at, due);
    }
    let offset = output.offset.load(Ordering::Relaxed);
    let sr = s.sample_rate;
    let before = at.saturating_sub(offset).saturating_sub(1);
    let tick = s.tempo.samples_to_ticks_f(before, sr).floor() as i64;
    let mut tick = tick.div_euclid(STEP).saturating_mul(STEP);
    for _ in 0..128 {
        let sample = s.tempo.tick_to_samples(tick, sr).saturating_add(offset);
        if sample >= end {
            break;
        }
        if sample >= at {
            let delay = ((sample - at) as f64 * micros_per_sample).max(0.0) as u64;
            output.send(generation, Message::single(CLOCK), sample, due.saturating_add(delay));
        }
        tick = tick.saturating_add(STEP);
    }
}

pub(crate) fn stop(output: &Output, running: &mut Option<u64>, at: Samples, due: u64) {
    if let Some(generation) = running.take() {
        output.send(generation, Message::single(0xFC), at, due);
    }
}

/// The configured clock state, destination, and sample offset in the current session.
pub fn settings(session: &Session) -> (bool, Option<&str>, Samples) {
    let prefix = "midi.beat_clock.destination=";
    let edit = &session.edit;
    let destination = edit
        .flags
        .range::<str, _>((std::ops::Bound::Included(prefix), std::ops::Bound::Unbounded))
        .next()
        .and_then(|setting| setting.strip_prefix(prefix))
        .filter(|name| !name.is_empty());
    (edit.flag("midi.beat_clock"), destination, edit.value("midi.beat_clock.offset", 0.0) as Samples)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AudioState, Cmd, Shared, midi_output::destination_index};
    use std::sync::{Arc, mpsc::channel};

    #[test]
    fn native_callback_sends_twenty_four_clocks_per_beat_only_to_the_named_receiver() {
        let mut session = Session::default();
        session.tempo.set_tempo(960, 60.0).unwrap();
        assert_eq!(session.sample_rate.hz(), 48_000);
        let (commands, rx) = channel();
        let (garbage, _retired) = channel();
        let shared = Arc::new(Shared::default());
        let mut callback = AudioState::new(rx, shared.clone(), Arc::new(session), 48_000.0, garbage);
        let port = "Fixture clock receiver";
        let mut receivers = [("Unselected receiver".into(), Vec::new()), (port.into(), Vec::new())];
        let selected = destination_index(&receivers, port).unwrap();
        let generation = shared.beat_clock.configure(true, 137);
        commands.send(Cmd::Play { from: 0, end: Some(72_000), looped: None }).unwrap();
        let mut audio = [0.0; 1024];
        for _ in 0..144 {
            callback.fill(&mut audio, 2);
        }
        while let Some(packet) = shared.beat_clock.next() {
            if packet.generation == generation {
                receivers[selected].1.push((packet.message.bytes()[0], packet.at));
            }
        }
        assert!(receivers[0].1.is_empty());
        let received = &receivers[selected].1;
        assert_eq!(received.first(), Some(&(0xFA, 0)));
        assert_eq!(received.last(), Some(&(0xFC, 72_000)));
        let actual: Vec<_> = received.iter().filter_map(|&(byte, at)| (byte == 0xF8).then_some(at)).collect();
        let expected: Vec<_> = (0..24).map(|pulse| pulse * 1000 + 137).chain((0..24).map(|pulse| 24_000 + pulse * 2000 + 137)).collect();
        assert_eq!(actual, expected);
        shared.beat_clock.configure(false, 0);
        commands.send(Cmd::Play { from: 0, end: None, looped: None }).unwrap();
        callback.fill(&mut audio, 2);
        assert!(shared.beat_clock.next().is_none());
    }
}
