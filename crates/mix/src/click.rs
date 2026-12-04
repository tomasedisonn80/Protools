use super::db_to_gain;
use soundcraft_model::{MeterClick, Session};
use soundcraft_time::{MeterEvent, Samples};

/// Blip length in seconds.
const LEN_S: f64 = 0.03;

pub fn render(s: &Session, pos: Samples, frames: usize, main: &mut [Vec<f32>]) {
    let sr = s.sample_rate;
    let rate = sr.as_f64();
    let len = (LEN_S * rate) as i64;
    let end = pos.saturating_add(frames as i64);
    let gain = f64::from(db_to_gain(s.edit.value("click.volume_db", -6.0).clamp(-60.0, 12.0) as f32));
    let accent = (note_hz(s.edit.value("click.accent_note", 84.0)), s.edit.value("click.accent_velocity", 127.0));
    let normal = (note_hz(s.edit.value("click.normal_note", 72.0)), s.edit.value("click.normal_velocity", 100.0));
    // Start one blip length early so a click that began in an earlier block still rings into this one.
    let t0 = s.tempo.samples_to_ticks(pos.saturating_sub(len), sr).max(0).saturating_sub(1);
    let meters = s.tempo.meters();
    let mut index = meters.partition_point(|meter| meter.tick <= t0).saturating_sub(1);
    let mut meter = meters.get(index).copied().unwrap_or(MeterEvent { tick: 0, numerator: 4, denominator: 4 });
    let mut step = click_step(s, meter);
    let mut bar = meter.tick + (t0 - meter.tick).div_euclid(meter.ticks_per_bar()) * meter.ticks_per_bar();
    let mut tick = bar + (t0 - bar).div_euclid(step) * step;

    // Blocks hold only a few pulses. The guard bounds unusual offline blocks and damaged files.
    for _ in 0..4096 {
        let at = s.tempo.tick_to_samples(tick, sr);
        if at >= end {
            break;
        }
        if at.saturating_add(len) > pos {
            let (hz, vel) = if tick == bar { accent } else { normal };
            let amp = gain * (vel.clamp(1.0, 127.0) / 127.0);
            blip(main, at - pos, frames, hz, amp as f32, rate);
        }
        let next_bar = bar.saturating_add(meter.ticks_per_bar());
        let next = tick.saturating_add(step).min(next_bar);
        // A meter can begin before the previous bar would otherwise finish.
        if let Some(change) = meters.get(index + 1).filter(|m| m.tick <= next) {
            index += 1;
            meter = *change;
            step = click_step(s, meter);
            tick = meter.tick;
            bar = tick;
        } else {
            tick = next;
            if tick == next_bar {
                bar = next_bar;
            }
        }
    }
}

fn click_step(s: &Session, meter: MeterEvent) -> i64 {
    s.meter_click_unit(meter.tick).map_or_else(|| meter.ticks_per_beat(), |unit| unit.ticks())
}

/// Adds one decaying sine blip whose first sample sits `rel` frames into the block (negative
/// when it began before the block) to every channel.
fn blip(main: &mut [Vec<f32>], rel: i64, frames: usize, hz: f64, amp: f32, rate: f64) {
    let len = (LEN_S * rate) as usize;
    let w = std::f64::consts::TAU * hz / rate;
    let first = usize::try_from(-rel).unwrap_or(0);
    for i in first..len {
        let Ok(at) = usize::try_from(rel + i as i64) else { continue };
        if at >= frames {
            break;
        }
        let env = (-6.0 * i as f64 / len as f64).exp() as f32;
        let v = ((w * i as f64).sin() as f32) * env * amp;
        for ch in main.iter_mut() {
            if let Some(d) = ch.get_mut(at) {
                *d += v;
            }
        }
    }
}

/// Click pitch for a MIDI note setting (clamped to the MIDI range).
fn note_hz(note: f64) -> f64 {
    soundcraft_dsp::midi_to_hz(note.clamp(0.0, 127.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use soundcraft_model::BeatUnit;

    #[test]
    fn metronome_pulses_follow_the_explicit_subdivision_in_six_eight() {
        let mut session = Session::default();
        session.tempo.set_meter(0, 6, 8).unwrap();
        let meter = session.tempo.meter_at_tick(0);
        let bar = session.tempo.tick_to_samples(meter.ticks_per_bar(), session.sample_rate) as usize;
        let beat = bar / 6;
        let rendered_pulses = |session: &Session| {
            let mut pulses = Vec::new();
            // Render in chunks smaller than a beat and off its grid to cover pulse tails.
            let mut wave = Vec::new();
            let mut pos = 0;
            while pos < bar {
                let frames = (bar - pos).min(997);
                let mut out = [vec![0.0; frames]];
                render(session, pos as i64, frames, &mut out);
                wave.extend_from_slice(&out[0]);
                pos += frames;
            }
            for (beat_index, segment) in wave.chunks_exact(beat).enumerate() {
                if segment.iter().any(|value| value.abs() > 0.05) {
                    pulses.push(beat_index);
                }
            }
            pulses
        };
        session.set_meter_click_unit(0, BeatUnit::by_id("1/4."));
        assert_eq!(rendered_pulses(&session), [0, 3]);
        session.set_meter_click_unit(0, BeatUnit::by_id("1/8"));
        assert_eq!(rendered_pulses(&session), [0, 1, 2, 3, 4, 5]);
        assert_eq!(session.tempo.tick_to_samples(meter.ticks_per_bar(), session.sample_rate) as usize, bar);
    }
}
