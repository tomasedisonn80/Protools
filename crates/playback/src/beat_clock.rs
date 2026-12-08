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

/// One enabled clock destination and its independent sample offset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClockDestination {
    pub destination: String,
    pub offset: Samples,
}

/// Every configured clock destination. A session saved before multiple destinations were
/// supported keeps its single destination; a newer list overrides it.
pub fn clock_destinations(session: &Session) -> Vec<ClockDestination> {
    if session.edit.flag("midi.beat_clock") { configured_clock_destinations(session) } else { Vec::new() }
}

/// The saved destinations, even when transmission is switched off.
pub fn configured_clock_destinations(session: &Session) -> Vec<ClockDestination> {
    let mut list = Vec::new();
    for index in 0..4 {
        let prefix = format!("midi.beat_clock.destination.{index}=");
        let Some(destination) = session
            .edit
            .flags
            .range::<str, _>((std::ops::Bound::Included(prefix.as_str()), std::ops::Bound::Unbounded))
            .next()
            .and_then(|setting| setting.strip_prefix(&prefix))
            .filter(|destination| !destination.is_empty())
        else {
            continue;
        };
        let offset = session.edit.value(&format!("midi.beat_clock.offset.{index}"), 0.0) as Samples;
        list.push(ClockDestination { destination: destination.to_owned(), offset });
    }
    if !list.is_empty() {
        return list;
    }
    let (_, destination, offset) = settings(session);
    destination.map(|destination| ClockDestination { destination: destination.to_owned(), offset }).into_iter().collect()
}

pub(crate) fn output_slots<'a>(devices: &[crate::midi_output::Device; 4], destinations: &'a [ClockDestination]) -> [Option<&'a ClockDestination>; 4] {
    let mut slots = std::array::from_fn(|index| {
        let name = devices[index].destination()?;
        destinations.iter().find(|target| target.destination == name)
    });
    for target in destinations {
        if !slots.iter().flatten().any(|existing| existing.destination == target.destination)
            && let Some(empty) = slots.iter_mut().find(|entry| entry.is_none())
        {
            *empty = Some(target);
        }
    }
    slots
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

    #[test]
    fn simultaneous_clock_destinations_keep_independent_offsets_and_disabling_one_leaves_the_other() {
        let mut session = Session::default();
        session.tempo.set_tempo(960, 60.0).unwrap();
        session.edit.set_flag("midi.beat_clock", true);
        session.edit.flags.insert("midi.beat_clock.destination.0=Primary clock".into());
        session.edit.flags.insert("midi.beat_clock.destination.1=Delayed clock".into());
        session.edit.values.insert("midi.beat_clock.offset.1".into(), 120.0);
        let configured = clock_destinations(&session);
        assert_eq!(configured.len(), 2);
        let first = Output::default();
        let second = Output::default();
        let first_generation = first.configure(true, configured[0].offset);
        let second_generation = second.configure(true, configured[1].offset);
        let segment = |generation| Segment { generation, at: 0, end: 48_000, due: 0, micros_per_sample: 1.0 };
        let mut first_running = None;
        let mut second_running = None;
        schedule(&first, &session, &mut first_running, segment(first_generation));
        schedule(&second, &session, &mut second_running, segment(second_generation));
        let first_clocks: Vec<_> =
            std::iter::from_fn(|| first.next()).filter_map(|packet| (packet.message.bytes()[0] == 0xF8).then_some(packet.at)).collect();
        let second_clocks: Vec<_> =
            std::iter::from_fn(|| second.next()).filter_map(|packet| (packet.message.bytes()[0] == 0xF8).then_some(packet.at)).collect();
        assert!(!first_clocks.is_empty());
        assert_eq!(second_clocks.len(), first_clocks.len());
        for (first, second) in first_clocks.iter().zip(&second_clocks) {
            assert_eq!(*second, *first + 120, "each destination keeps its own offset");
        }

        session.edit.flags.retain(|flag| !flag.starts_with("midi.beat_clock.destination."));
        session.edit.flags.insert("midi.beat_clock.destination.0=Primary clock".into());
        assert_eq!(clock_destinations(&session), [ClockDestination { destination: "Primary clock".into(), offset: 0 }]);
        second.configure(false, 0);
        assert!(second.next().is_none(), "a disabled destination stops receiving clocks");
    }
}
