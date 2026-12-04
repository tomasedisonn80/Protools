//! SMPTE linear timecode on a selected hardware channel, downstream of the project mix.

use soundcraft_model::{
    Session,
    linear_timecode::{destination, supported},
};
use soundcraft_time::{FrameRate, Range, Samples, Timecode};

const BIT_CELLS: usize = 80;
const HALF_CELLS: usize = 2 * BIT_CELLS;
const AMPLITUDE: f32 = 0.2;

pub(crate) struct Encoder {
    last: Option<(FrameRate, i64)>,
    level: [f32; HALF_CELLS],
}

impl Default for Encoder {
    fn default() -> Self {
        Self { last: None, level: [0.0; HALF_CELLS] }
    }
}

impl Encoder {
    fn at(&mut self, position: f64, rate: FrameRate) -> f32 {
        let frame = position.floor() as i64;
        if self.last != Some((rate, frame)) {
            let day = Timecode { negative: false, hours: 24, minutes: 0, seconds: 0, frames: 0 }.to_frames(rate);
            let label = Timecode::from_frames(frame.rem_euclid(day), rate);
            let bytes = frame_word(label, rate);
            let mut level = AMPLITUDE;
            for (bit, cells) in self.level.chunks_exact_mut(2).enumerate() {
                level = -level;
                cells[0] = level;
                if bytes[bit / 8] & (1 << (bit % 8)) != 0 {
                    level = -level;
                }
                cells[1] = level;
            }
            self.last = Some((rate, frame));
        }
        let half_cell = ((position - position.floor()) * HALF_CELLS as f64) as usize;
        self.level[half_cell.min(HALF_CELLS - 1)]
    }
}

fn frame_word(label: Timecode, rate: FrameRate) -> [u8; 10] {
    let fields = [label.frames, label.seconds, label.minutes, label.hours];
    let mut bytes = [0; 10];
    for (field, output) in fields.into_iter().zip(bytes[..8].chunks_exact_mut(2)) {
        output[0] = (field % 10) as u8;
        output[1] = (field / 10) as u8;
    }
    if rate.is_drop() {
        bytes[1] |= 1 << 2;
    }
    // Sync bits in transmission order: 0011111111111101.
    bytes[8] = 0xfc;
    bytes[9] = 0xbf;
    // Keep the same transition polarity at each frame boundary. At 25 fps SMPTE uses bit 59
    // for polarity correction, while the other supported rates use bit 27.
    if !bytes.iter().map(|byte| byte.count_ones()).sum::<u32>().is_multiple_of(2) {
        let polarity_byte = if rate == FrameRate::Fps25 { 7 } else { 3 };
        bytes[polarity_byte] |= 1 << 3;
    }
    bytes
}

/// Physical output frames and their project-clock positions for one callback.
pub(crate) struct Block {
    channel: usize,
    rate: FrameRate,
    samples_per_frame: f64,
    offset: Samples,
    step: f64,
    looped: Option<Range>,
    first: f64,
    frames: usize,
}

impl Block {
    pub(crate) fn new(session: &Session, channels: usize, step: f64, looped: Option<Range>) -> Option<Self> {
        let channel = usize::from(destination(session)? - 1);
        let rate = session.frame_rate;
        if channel >= channels || !supported(rate) {
            return None;
        }
        let (fps_num, fps_den) = rate.rational();
        Some(Self {
            channel,
            rate,
            samples_per_frame: fps_den as f64 * session.sample_rate.as_f64() / fps_num as f64,
            offset: session.timecode_start,
            step,
            looped,
            first: 0.0,
            frames: 0,
        })
    }

    pub(crate) fn include(&mut self, at: f64) {
        if self.frames == 0 {
            self.first = at;
        }
        self.frames += 1;
    }

    pub(crate) fn write(self, encoder: &mut Encoder, out: &mut [f32], channels: usize) {
        for (n, output) in out.chunks_exact_mut(channels).take(self.frames).enumerate() {
            let mut position = self.first + n as f64 * self.step;
            if let Some(range) = self.looped
                && position >= range.end as f64
                && !range.is_empty()
            {
                position = range.start as f64 + (position - range.end as f64) % range.len() as f64;
            }
            let frame = (position + self.offset as f64) / self.samples_per_frame;
            output[self.channel] = encoder.at(frame, self.rate);
        }
    }
}
