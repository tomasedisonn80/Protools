//! Exact subframe encoding for the optional edit-list timecode columns.

use soundcraft_time::{FrameRate, SampleRate, Samples, Timecode};

const SUBFRAMES: i128 = 100;

pub(super) fn format(samples: Samples, rate: FrameRate, sample_rate: SampleRate) -> String {
    let (rate_num, rate_den) = rate.rational();
    let samples_den = i128::from(rate_num) * SUBFRAMES;
    let samples_num = i128::from(sample_rate.hz()) * i128::from(rate_den);
    let samples = i128::from(samples);
    let total_subframes = (samples * samples_den).div_euclid(samples_num);
    let frame = total_subframes.div_euclid(SUBFRAMES);
    let subframe = total_subframes.rem_euclid(SUBFRAMES);
    let subframe_start = -(-total_subframes * samples_num).div_euclid(samples_den);
    let remainder = samples - subframe_start;
    let frame = i64::try_from(frame).unwrap_or(if frame < 0 { i64::MIN } else { i64::MAX });
    let label = Timecode::from_frames(frame, rate).format(rate);
    format!("{label}.{subframe:02}+{remainder}")
}
