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
    pub(super) decoder: Decoder,
    pub(super) latest: Option<MidiTimecode>,
    pub(super) stationary: Option<MidiTimecode>,
}

#[cfg(test)]
mod tests {
    use super::*;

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
