use super::{Range, Result, Samples, bad};
use serde::Deserialize;
use serde_json::{Value, json};
use soundcraft_time::SampleRate;

#[derive(Clone, Copy, Deserialize)]
pub(super) struct SourceMeter {
    numerator: u32,
    denominator: u32,
    bars: u32,
}

impl SourceMeter {
    pub(super) fn parse(params: &Value) -> Result<Option<Self>> {
        let Some(value) = params.get("source_meter").filter(|value| !value.is_null()) else { return Ok(None) };
        serde_json::from_value::<Self>(value.clone())
            .ok()
            .filter(|meter| {
                (1..=64).contains(&meter.numerator)
                    && meter.denominator.is_power_of_two()
                    && meter.denominator <= 64
                    && (1..=256).contains(&meter.bars)
            })
            .map(Some)
            .ok_or_else(|| bad("event.beat_detective", "source_meter needs a numerator of 1–64, a power-of-two denominator of 1–64 and 1–256 bars"))
    }

    pub(super) fn describe(self, range: Range, rate: SampleRate, hits: &[Samples]) -> Value {
        let total_beats = u64::from(self.bars) * u64::from(self.numerator);
        let quarter_beats = total_beats as f64 * 4.0 / f64::from(self.denominator);
        let bpm = (quarter_beats * 6_000.0 / rate.seconds(range.len())).round() / 100.0;
        let length = i128::from(range.len());
        let labels: Vec<_> = hits
            .iter()
            .map(|&sample| {
                let offset = i128::from(sample) - i128::from(range.start);
                let nearest = ((offset * i128::from(total_beats) + length / 2) / length).clamp(0, i128::from(total_beats - 1)) as u64;
                json!({"sample": sample, "bar": nearest / u64::from(self.numerator) + 1, "beat": nearest % u64::from(self.numerator) + 1})
            })
            .collect();
        json!({"numerator": self.numerator, "denominator": self.denominator, "bars": self.bars, "bpm": bpm, "triggers": labels})
    }
}
