use soundcraft_time::{FrameRate, Timecode};

/// Position decoded from MIDI Timecode, in frames of the transmitted format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MidiTimecode {
    pub frame: i64,
    pub rate: FrameRate,
    /// A full-frame position request, rather than a moving quarter-frame reference.
    pub locate: bool,
}

fn position(hour: u8, min: u8, sec: u8, frame: u8) -> Option<MidiTimecode> {
    let hours = i64::from(hour & 0x1F);
    let (minutes, seconds, frames) = (i64::from(min), i64::from(sec), i64::from(frame));
    let rate = match (hour >> 5) & 3 {
        0 => FrameRate::Fps24,
        1 => FrameRate::Fps25,
        2 => FrameRate::Fps29_97Drop,
        _ => FrameRate::Fps30,
    };
    if hour & 0x80 != 0 || hours >= 24 || minutes >= 60 || seconds >= 60 || frames >= rate.nominal() {
        return None;
    }
    if rate.is_drop() && minutes % 10 != 0 && seconds == 0 && frames < 2 {
        return None;
    }
    let label = Timecode { negative: false, hours, minutes, seconds, frames };
    Some(MidiTimecode { frame: label.to_frames(rate), rate, locate: false })
}

#[derive(Default)]
pub(super) struct Decoder {
    next: u8,
    parts: [u8; 8],
}

impl Decoder {
    pub(super) fn recognizes(bytes: &[u8]) -> bool {
        matches!(bytes, [0xF1, 0..=127] | [0xF0, 0x7E, 0..=127, 0x01, 0x01, _, _, _, _, 0xF7])
    }

    pub(super) fn receive(&mut self, bytes: &[u8]) -> Option<MidiTimecode> {
        if let &[0xF0, 0x7E, _, 0x01, 0x01, hour, min, sec, frame, 0xF7] = bytes {
            self.next = 0;
            return position(hour, min, sec, frame).map(|mut position| {
                position.locate = true;
                position
            });
        }
        let &[0xF1, data] = bytes else { return None };
        let part = data >> 4;
        if part == 0 {
            self.next = 0;
        } else if part != self.next {
            self.next = 0;
            return None;
        }
        self.parts[usize::from(part)] = data & 0x0F;
        self.next = (part + 1) & 7;
        if part != 7 {
            return None;
        }
        let [fl, fh, sl, sh, ml, mh, hl, hh] = self.parts;
        let mut at = position(hl | (hh << 4), ml | (mh << 4), sl | (sh << 4), fl | (fh << 4))?;
        // Eight quarter-frame messages deliver a label two frames behind the moving source.
        at.frame += 2;
        Some(at)
    }
}

#[derive(Default)]
pub(super) struct Input {
    pub(super) source: Option<u8>,
    decoder: Decoder,
    pub(super) latest: Option<(MidiTimecode, u16)>,
    pub(super) stationary: Option<MidiTimecode>,
    previous: Option<MidiTimecode>,
    last_byte: Option<i64>,
    stable_frames: u16,
}

impl Input {
    fn gap(&self, now: i64) -> bool {
        let limit = self.previous.map_or(100_000, |position| {
            let (num, den) = position.rate.rational();
            2_000_000 * den / num
        });
        self.last_byte.is_some_and(|last| now.saturating_sub(last) > limit)
    }

    pub(super) fn reset_stability(&mut self) {
        self.previous = None;
        self.stable_frames = 0;
        if let Some((_, stable)) = &mut self.latest {
            *stable = 0;
        }
    }

    fn discontinuity(&mut self) {
        self.reset_stability();
        self.decoder = Decoder::default();
    }

    pub(super) fn take(&mut self, now: i64) -> Option<(MidiTimecode, u16)> {
        if self.gap(now) {
            self.discontinuity();
        }
        self.latest.take()
    }

    /// Observe the real callback sequence even when the UI drains every few complete labels.
    /// Return whether a new pending position should wake the transport host.
    pub(super) fn receive(&mut self, bytes: &[u8], now: i64) -> bool {
        if self.gap(now) {
            self.discontinuity();
        }
        self.last_byte = Some(now);
        let quarter = match bytes {
            [0xF1, data] => {
                self.stationary = None;
                let part = *data >> 4;
                if part != self.decoder.next {
                    self.discontinuity();
                }
                Some(part)
            }
            _ => {
                self.discontinuity();
                None
            }
        };
        let Some(position) = self.decoder.receive(bytes) else {
            if quarter == Some(7) {
                self.reset_stability();
            }
            return false;
        };
        if position.locate {
            self.stationary = Some(position);
        } else {
            let contiguous = self.previous.is_some_and(|prior| prior.rate == position.rate && advances_two_frames(prior, position));
            self.stable_frames = if contiguous { self.stable_frames.saturating_add(2) } else { 0 };
            self.previous = Some(position);
        }
        if !position.locate && self.latest.is_some_and(|(pending, _)| pending.locate) {
            return false;
        }
        self.latest.replace((position, self.stable_frames)).is_none()
    }
}

fn advances_two_frames(previous: MidiTimecode, current: MidiTimecode) -> bool {
    let midnight = Timecode { negative: false, hours: 24, minutes: 0, seconds: 0, frames: 0 }.to_frames(current.rate);
    (current.frame - previous.frame).rem_euclid(midnight) == 2
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lost_quarter_frame_or_long_gap_disarms_the_stable_reference_even_before_the_ui_poll() {
        let mut input = Input::default();
        let send = |input: &mut Input, frame: u8, at: i64| {
            let nibbles = [frame & 15, frame >> 4, 0, 0, 0, 0, 0, 0];
            for (index, nibble) in nibbles.into_iter().enumerate() {
                input.receive(&[0xF1, (index as u8) << 4 | nibble], at + index as i64 * 10_000);
            }
        };
        send(&mut input, 0, 0);
        send(&mut input, 2, 80_000);
        send(&mut input, 4, 160_000);
        assert_eq!(input.take(230_000).unwrap().1, 4);
        send(&mut input, 6, 240_000);
        input.receive(&[0xF1, 0x41], 320_000); // Partial packet missing its opening labels.
        assert_eq!(input.take(321_000).unwrap().1, 0);
        send(&mut input, 10, 400_000);
        send(&mut input, 12, 480_000);
        assert_eq!(input.take(550_001).unwrap().1, 2);
        send(&mut input, 14, 680_000); // Plausible label, but the reference paused over two frames.
        assert_eq!(input.take(750_000).unwrap().1, 0);
    }

    #[test]
    fn quarter_frames_require_order_and_compensate_across_the_drop_frame_boundary() {
        let mut decoder = Decoder::default();
        for data in [0x0D, 0x11, 0x2B, 0x33, 0x40, 0x50, 0x60] {
            assert!(decoder.receive(&[0xF1, data]).is_none());
        }
        assert_eq!(decoder.receive(&[0xF1, 0x74]), Some(MidiTimecode { frame: 1801, rate: FrameRate::Fps29_97Drop, locate: false }));
        for data in [0x0D, 0x11, 0x33, 0x2B, 0x40, 0x50, 0x60, 0x74] {
            assert!(decoder.receive(&[0xF1, data]).is_none());
        }
        // Minute one starts at label 02 in drop-frame timecode.
        for (label, expected) in [(1, None), (2, Some(MidiTimecode { frame: 1800, rate: FrameRate::Fps29_97Drop, locate: true }))] {
            assert_eq!(decoder.receive(&[0xF0, 0x7E, 0x7F, 0x01, 0x01, 0x40, 1, 0, label, 0xF7]), expected);
        }
    }
}
