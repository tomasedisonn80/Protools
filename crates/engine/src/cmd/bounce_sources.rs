//! One delivery can queue several independently addressed mix renders. Every entry owns its
//! publication, so an unwritable destination cannot cancel or replace a sibling output.

use std::collections::{BTreeSet, VecDeque};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use soundcraft_model::{BusId, MAX_NAME_CHARS, Session};
use soundcraft_time::Range;

use super::bounce_destination::Destination;
use super::file::{BouncePlan, bounce_bus, plan_bounce};
use crate::io::{Bounce, Bounced};
use crate::{Engine, Result, cmd::bad};

const COMMAND: &str = "file.bounce_mix";
pub const MAX_BOUNCE_SOURCES: usize = 16;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NamedBounceSource {
    pub name: String,
    pub source: Option<BusId>,
}

fn suffix(name: &str) -> String {
    crate::io::sanitize_name(name).trim_end_matches([' ', '.']).to_owned()
}

pub fn usable_bounce_source_names(sources: &[NamedBounceSource]) -> bool {
    let mut seen = BTreeSet::new();
    sources.len() <= MAX_BOUNCE_SOURCES
        && sources.iter().all(|source| {
            let name = source.name.trim();
            !name.is_empty()
                && !name.chars().any(char::is_control)
                && name.chars().count() <= MAX_NAME_CHARS
                && seen.insert(suffix(name).to_lowercase())
        })
}

pub(super) fn parse_sources(session: &Session, value: &Value) -> Result<Vec<NamedBounceSource>> {
    let sources = value
        .as_array()
        .filter(|sources| (1..=MAX_BOUNCE_SOURCES).contains(&sources.len()))
        .ok_or_else(|| bad(COMMAND, format!("`sources` must contain between 1 and {MAX_BOUNCE_SOURCES} named sources")))?;
    let selections = sources
        .iter()
        .map(|entry| {
            if entry.as_object().is_none_or(|fields| fields.keys().any(|key| !matches!(key.as_str(), "name" | "source"))) {
                return Err(bad(COMMAND, "each bounce source contains a name and a route"));
            }
            let name = entry.get("name").and_then(Value::as_str).ok_or_else(|| bad(COMMAND, "each bounce source needs a name"))?;
            let selection = entry.get("source").ok_or_else(|| bad(COMMAND, "choose the main mix or a bus for each bounce source"))?;
            if selection.as_str().is_some_and(|value| value.trim().is_empty()) {
                return Err(bad(COMMAND, "choose the main mix or a bus for each bounce source"));
            }
            let source = bounce_bus(session, Some(selection))?;
            Ok(NamedBounceSource { name: name.trim().into(), source })
        })
        .collect::<Result<Vec<_>>>()?;
    if !usable_bounce_source_names(&selections) {
        return Err(bad(COMMAND, "choose distinct, nonempty bounce source names"));
    }
    Ok(selections)
}

struct Entry {
    source: NamedBounceSource,
    path: PathBuf,
}

#[derive(Clone, Debug)]
pub enum BounceFileOutcome {
    Written(Bounced),
    Failed(String),
    Cancelled,
}

#[derive(Clone, Debug)]
pub struct BounceFileReport {
    pub source: NamedBounceSource,
    pub path: PathBuf,
    pub outcome: BounceFileOutcome,
}

impl Entry {
    fn report(self, outcome: BounceFileOutcome) -> BounceFileReport {
        BounceFileReport { source: self.source, path: self.path, outcome }
    }
}

pub struct BounceBatch {
    plan: BouncePlan,
    destination: Destination,
    pending: VecDeque<Entry>,
    active: Option<(Entry, Bounce)>,
    completed: Vec<BounceFileReport>,
    total: usize,
}

/// Plan the named files without claiming any of them. They share the same session snapshot,
/// edit range, sample rate, encoder settings and destination folder.
pub fn bounce_batch_job(engine: &Engine, params: &Value) -> Result<Option<BounceBatch>> {
    let preset = super::bounce_presets::bounce_params(engine.session(), params)?;
    let params = preset.as_ref().unwrap_or(params);
    params.get("sources").map(|value| bounce_batch(engine, params, value)).transpose()
}

pub(super) fn bounce_batch(engine: &Engine, params: &Value, sources: &Value) -> Result<BounceBatch> {
    let named = parse_sources(engine.session(), sources)?;
    let (plan, destination) = plan_bounce(engine, params)?;
    let base = &destination.path;
    let stem = base.file_stem().and_then(|stem| stem.to_str()).ok_or_else(|| bad(COMMAND, "choose a Unicode file name for the bounce"))?;
    let format = plan.options.format;
    let extension =
        base.extension().and_then(|ext| ext.to_str()).filter(|ext| craft_audio::encode_format_for(ext) == Some(format)).unwrap_or(format.extension());
    let total = named.len();
    let pending = named
        .into_iter()
        .map(|source| {
            let path = base.with_file_name(format!("{stem} - {}.{extension}", suffix(&source.name)));
            Entry { source, path }
        })
        .collect();
    Ok(BounceBatch { plan, destination, pending, active: None, completed: Vec::with_capacity(total), total })
}

impl BounceBatch {
    pub fn path(&self) -> &Path {
        self.active.as_ref().map(|(entry, _)| entry).or_else(|| self.pending.front()).map_or(&self.destination.path, |entry| &entry.path)
    }

    pub fn range(&self) -> Range {
        self.plan.span.delivery
    }

    pub fn progress(&self) -> f32 {
        (self.completed.len() as f32 + self.active.as_ref().map_or(0.0, |(_, bounce)| bounce.progress())) / self.total as f32
    }

    /// Advance up to one destination. A failed file is dropped before the next one starts.
    pub fn step(&mut self, more: impl FnMut() -> bool) -> bool {
        if self.active.is_none()
            && let Some(entry) = self.pending.pop_front()
        {
            match self.plan.start(&entry.path, self.destination.project.as_ref(), entry.source.source) {
                Ok(bounce) => self.active = Some((entry, bounce)),
                Err(error) => self.completed.push(entry.report(BounceFileOutcome::Failed(error.to_string()))),
            }
        }
        if let Some((entry, mut bounce)) = self.active.take() {
            match bounce.step(more) {
                Ok(None) => self.active = Some((entry, bounce)),
                Ok(Some(done)) => self.completed.push(entry.report(BounceFileOutcome::Written(done))),
                Err(error) => self.completed.push(entry.report(BounceFileOutcome::Failed(error.to_string()))),
            }
        }
        self.active.is_none() && self.pending.is_empty()
    }

    /// Keep all committed files and report unfinished files as cancelled.
    pub fn into_reports(mut self) -> Vec<BounceFileReport> {
        if let Some((entry, bounce)) = self.active.take() {
            drop(bounce);
            self.completed.push(entry.report(BounceFileOutcome::Cancelled));
        }
        self.completed.extend(self.pending.drain(..).map(|entry| entry.report(BounceFileOutcome::Cancelled)));
        self.completed
    }

    pub(super) fn run(mut self) -> Value {
        while !self.step(|| true) {}
        let frames = soundcraft_dsp::offline::resampled_frames(self.range().len() as u64, self.plan.session_rate(), self.plan.rate.hz());
        let mut written = 0;
        let files: Vec<_> = self
            .completed
            .iter()
            .map(|file| {
                let mut result = json!({"name": file.source.name, "source": file.source.source, "path": file.path});
                match &file.outcome {
                    BounceFileOutcome::Written(done) => {
                        written += 1;
                        result["status"] = json!("written");
                        result["bytes"] = json!(done.bytes);
                        result["frames"] = json!(frames);
                        result["sample_rate"] = json!(self.plan.rate.hz());
                        result["seconds"] = json!(frames as f64 / self.plan.rate.as_f64());
                        result["peak_db"] = json!(done.peak_db);
                        result["lufs"] = json!(done.lufs);
                        result["true_peak_db"] = json!(done.true_peak_db);
                    }
                    BounceFileOutcome::Failed(error) => {
                        result["status"] = json!("failed");
                        result["error"] = json!(error);
                    }
                    BounceFileOutcome::Cancelled => result["status"] = json!("cancelled"),
                }
                result
            })
            .collect();
        let failed = self.total - written;
        let status = if failed == 0 {
            "complete"
        } else if written == 0 {
            "failed"
        } else {
            "partial_failure"
        };
        let mut result = json!({"status": status, "written": written, "failed": failed, "files": files});
        if self.plan.pad_to_frame {
            let span = self.plan.span;
            result["requested_range"] = json!(span.audio);
            result["delivery_range"] = json!(span.delivery);
            result["padding"] = json!({"before_samples": span.leading(), "after_samples": span.trailing()});
        }
        result
    }
}
