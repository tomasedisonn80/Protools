//! Structured skipped-edit diagnostics that can be saved independently of the session.

use super::bad;
use crate::Result;
use serde::{Deserialize, Serialize};
use soundcraft_interchange::{SkipReason, SkippedEdit};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct TranslationReport {
    schema_version: u32,
    composition: String,
    sample_rate: u32,
    warnings: Vec<String>,
    skipped_edits: Vec<SkippedInterval>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SkippedInterval {
    track_index: usize,
    track: String,
    start_sample: i64,
    end_sample: i64,
    reason: SkipReason,
    media: String,
}

impl TranslationReport {
    pub(super) fn new(composition: &str, sample_rate: u32, warnings: &[String], edits: &[SkippedEdit], shift: i64) -> Result<Self> {
        let skipped_edits = edits
            .iter()
            .map(|edit| {
                let sample = |at: soundcraft_interchange::Rational| {
                    at.samples(sample_rate)
                        .map_err(|error| bad(error.to_string()))?
                        .checked_add(shift)
                        .ok_or_else(|| bad("skipped edit time overflow"))
                };
                let start_sample = sample(edit.start)?;
                let end_sample = sample(edit.end)?;
                if end_sample < start_sample {
                    return Err(bad("skipped edit interval ends before it starts"));
                }
                Ok(SkippedInterval {
                    track_index: edit.track_index,
                    track: edit.track.clone(),
                    start_sample,
                    end_sample,
                    reason: edit.reason,
                    media: edit.media.clone(),
                })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Self { schema_version: 1, composition: composition.to_owned(), sample_rate, warnings: warnings.to_vec(), skipped_edits })
    }
}

pub(crate) fn save(path: &str, report: &serde_json::Value) -> Result<serde_json::Value> {
    let report: TranslationReport =
        serde_json::from_value(report.clone()).map_err(|error| bad(format!("Invalid AAF translation report: {error}")))?;
    if report.schema_version != 1 {
        return Err(bad("Unsupported AAF translation report version"));
    }
    let skipped_edits = report.skipped_edits.len();
    let bytes = serde_json::to_vec_pretty(&report).map_err(|error| bad(error.to_string()))?;
    crate::io::write_new_session_file(std::path::Path::new(path), &bytes)?;
    Ok(serde_json::json!({"path": path, "skipped_edits": skipped_edits}))
}
