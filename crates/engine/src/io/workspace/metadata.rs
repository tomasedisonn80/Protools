//! Text predicates over the author and description recorded in Broadcast Wave headers.

use super::{AudioFileProperties, EntryMatch, Path, Result};
use crate::io::probe_audio_file;
use serde::{Deserialize, Serialize};

const MAX_CRITERIA: usize = 8;
const MAX_VALUE_BYTES: usize = 1_024;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceMetadataField {
    #[default]
    Author,
    Comment,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceMetadataOperator {
    #[default]
    Contains,
    DoesNotContain,
    StartsWith,
    EndsWith,
    Equals,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceMetadataCriterion {
    pub field: WorkspaceMetadataField,
    pub op: WorkspaceMetadataOperator,
    pub value: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(super) struct FileText {
    author: String,
    comment: String,
}

pub(super) struct Header {
    pub(super) properties: AudioFileProperties,
    pub(super) text: Option<FileText>,
}

pub(super) fn probe(path: &Path) -> Result<Header> {
    let (info, length_known) = probe_audio_file(path)?;
    let properties = AudioFileProperties::from_probe(&info, length_known);
    let text = info.bwf.map(|bwf| FileText { author: bwf.originator, comment: bwf.description });
    Ok(Header { properties, text })
}

/// Read the embedded Broadcast Wave description from the current file header.
pub(crate) fn read_workspace_file_comment(path: &Path) -> Result<Option<String>> {
    Ok(probe(path)?.text.map(|text| text.comment).filter(|comment| !comment.trim().is_empty()))
}

pub(super) fn compile(input: &[WorkspaceMetadataCriterion]) -> Result<Vec<WorkspaceMetadataCriterion>> {
    if input.len() > MAX_CRITERIA || input.iter().any(|criterion| criterion.value.trim().is_empty() || criterion.value.len() > MAX_VALUE_BYTES) {
        return Err(crate::EngineError::BadParams(
            "workspace.search".into(),
            "enter up to eight nonempty metadata values of 1,024 bytes each".into(),
        ));
    }
    Ok(input.iter().map(|criterion| WorkspaceMetadataCriterion { value: criterion.value.trim().to_lowercase(), ..criterion.clone() }).collect())
}

pub(super) fn matches(text: Option<&FileText>, criteria: &[WorkspaceMetadataCriterion]) -> EntryMatch {
    if criteria.is_empty() {
        return EntryMatch::Confirmed;
    }
    let Some(text) = text else { return EntryMatch::MetadataUnavailable };
    EntryMatch::from(criteria.iter().all(|criterion| criterion.matches(text)))
}

impl WorkspaceMetadataCriterion {
    fn matches(&self, text: &FileText) -> bool {
        let value = match self.field {
            WorkspaceMetadataField::Author => &text.author,
            WorkspaceMetadataField::Comment => &text.comment,
        };
        let value = value.trim().to_lowercase();
        match self.op {
            WorkspaceMetadataOperator::Contains => value.contains(&self.value),
            WorkspaceMetadataOperator::DoesNotContain => !value.contains(&self.value),
            WorkspaceMetadataOperator::StartsWith => value.starts_with(&self.value),
            WorkspaceMetadataOperator::EndsWith => value.ends_with(&self.value),
            WorkspaceMetadataOperator::Equals => value == self.value,
        }
    }
}
