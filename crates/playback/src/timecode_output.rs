//! MIDI Timecode generated from the session's absolute timeline.
use crate::midi_output::{Message, Output, Segment};
use soundcraft_model::Session;
use soundcraft_time::{FrameRate, SampleRate, Samples, Timecode};

fn rate_bits(rate: FrameRate) -> Option<u8> {
    match rate {
        FrameRate::Fps24 => Some(0),
        FrameRate::Fps25 => Some(1),
        FrameRate::Fps29_97Drop => Some(2),
        FrameRate::Fps30 => Some(3),
        _ => None,
    }
}

pub fn supported(rate: FrameRate) -> bool {
    rate_bits(rate).is_some()
}

pub fn destination(session: &Session) -> Option<&str> {
    let prefix = "midi.timecode.output=";
    session
        .edit
        .flags
        .range::<str, _>((std::ops::Bound::Included(prefix), std::ops::Bound::Unbounded))
        .next()
        .and_then(|setting| setting.strip_prefix(prefix))
        .filter(|name| !name.is_empty())
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Timebase {
    sample_rate: SampleRate,
    rate: FrameRate,
    start: Samples,
    bits: u8,
}

impl Timebase {
    fn of(session: &Session) -> Option<Self> {
        Some(Self { sample_rate: session.sample_rate, rate: session.frame_rate, start: session.timecode_start, bits: rate_bits(session.frame_rate)? })
    }

    fn fields(self, frame: i64) -> [u8; 4] {
        let day = Timecode { negative: false, hours: 24, minutes: 0, seconds: 0, frames: 0 }.to_frames(self.rate);
        let label = Timecode::from_frames(frame.rem_euclid(day), self.rate);
        [(self.bits << 5) | label.hours as u8, label.minutes as u8, label.seconds as u8, label.frames as u8]
    }

    fn quarter_at(self, at: Samples) -> i64 {
        let (numerator, denominator) = self.rate.rational();
        let samples = i128::from(at.saturating_add(self.start));
        (samples * i128::from(numerator) * 4).div_euclid(i128::from(self.sample_rate.hz()) * i128::from(denominator)) as i64
    }

    fn sample_for(self, quarter: i64) -> Samples {
        let (numerator, denominator) = self.rate.rational();
        let whole = i128::from(quarter) * i128::from(self.sample_rate.hz()) * i128::from(denominator);
        let divisor = i128::from(numerator) * 4;
        let sample = whole.div_euclid(divisor) + i128::from(whole.rem_euclid(divisor) != 0);
        (sample as i64).saturating_sub(self.start)
    }
}

#[derive(Default)]
pub(crate) struct Schedule {
    last: Option<(u64, Timebase)>,
    end: Samples,
    moving: bool,
    next_quarter: i64,
}

impl Schedule {
    fn update(&mut self, output: &Output, timebase: Timebase, generation: u64, at: Samples, due: u64, moving: bool) {
        if self.last != Some((generation, timebase)) || self.end != at || self.moving != moving {
            let quarter = timebase.quarter_at(at);
            let [hours, minutes, seconds, frame] = timebase.fields(quarter.div_euclid(4));
            output.send(generation, Message::full([0xF0, 0x7E, 0x7F, 0x01, 0x01, hours, minutes, seconds, frame, 0xF7]), at, due);
            // After a locate, begin with part zero of the next complete quarter-frame group.
            let aligned = quarter.div_euclid(8) * 8;
            self.next_quarter = if timebase.sample_for(aligned) >= at { aligned } else { aligned.saturating_add(8) };
            self.last = Some((generation, timebase));
        }
        self.moving = moving;
        self.end = at;
    }

    pub(crate) fn parked(&mut self, output: &Output, session: &Session, at: Samples, generation: u64, due: u64) {
        if let Some(timebase) = Timebase::of(session) {
            self.update(output, timebase, generation, at, due, false);
        }
    }

    pub(crate) fn play(&mut self, output: &Output, session: &Session, segment: Segment) {
        let Some(timebase) = Timebase::of(session) else { return };
        let Segment { generation, at, end, due, micros_per_sample } = segment;
        self.update(output, timebase, generation, at, due, true);
        self.end = end;
        for _ in 0..128 {
            let sample = timebase.sample_for(self.next_quarter);
            if sample >= end {
                break;
            }
            let part = self.next_quarter.rem_euclid(8) as u8;
            let [hour, min, sec, frame] = timebase.fields(self.next_quarter.div_euclid(8) * 2);
            let parts = [frame & 0x0F, frame >> 4, sec & 0x0F, sec >> 4, min & 0x0F, min >> 4, hour & 0x0F, hour >> 4];
            let data = (part << 4) | parts[usize::from(part)];
            let delay = ((sample - at) as f64 * micros_per_sample).max(0.0) as u64;
            output.send(generation, Message::quarter(data), sample, due.saturating_add(delay));
            self.next_quarter = self.next_quarter.saturating_add(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AudioState, Cmd, Shared, midi::MidiFeed};
    use std::sync::{Arc, mpsc::channel};

    #[test]
    fn native_timecode_output_advances_from_session_origin_and_reanchors_after_locate() {
        let session = Session { frame_rate: FrameRate::Fps25, timecode_start: 2 * 3600 * 48_000, ..Session::default() };
        let receiver = MidiFeed::default();
        let port = receiver.ports().assign("Fixture timecode output");
        receiver.timecode(Some(port));
        let (commands, rx) = channel();
        let (garbage, _retired) = channel();
        let shared = Arc::new(Shared::default());
        shared.timecode_output.configure(true, 0);
        let mut state = AudioState::new(rx, shared.clone(), Arc::new(session), 48_000.0, garbage);
        let mut frames = [0.0; 1024];
        let receive = || {
            std::iter::from_fn(|| shared.timecode_output.next())
                .filter_map(|packet| {
                    receiver.receive(port, packet.message.bytes());
                    receiver.timecode(Some(port)).1
                })
                .collect::<Vec<_>>()
        };

        commands.send(Cmd::Play { from: 24_000, end: None, looped: None }).unwrap();
        for _ in 0..48 {
            state.fill(&mut frames, 2);
        }
        let played = receive();
        assert!(played.len() > 3 && played.iter().all(|position| position.rate == FrameRate::Fps25));
        assert_eq!(played[0].frame, 2 * 3600 * 25 + 12);
        assert!(played.windows(2).all(|pair| pair[1].frame > pair[0].frame));

        commands.send(Cmd::Locate(153_600)).unwrap();
        for _ in 0..48 {
            state.fill(&mut frames, 2);
        }
        let relocated = receive();
        assert!(relocated.len() > 3 && relocated.iter().all(|position| position.rate == FrameRate::Fps25));
        assert_eq!(relocated[0].frame, 2 * 3600 * 25 + 80);
        assert!(relocated.windows(2).all(|pair| pair[1].frame > pair[0].frame));

        commands.send(Cmd::Stop).unwrap();
        commands.send(Cmd::Locate(288_000)).unwrap();
        state.fill(&mut frames, 2);
        let stationary = receive();
        assert_eq!(stationary.len(), 1);
        assert_eq!(stationary[0].frame, 2 * 3600 * 25 + 150);
        state.fill(&mut frames, 2);
        assert!(receive().is_empty());
    }
}
