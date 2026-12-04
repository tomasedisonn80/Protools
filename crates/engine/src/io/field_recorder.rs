//! Original iXML production tags from imported polyphonic WAV files.

use craft_xml::{Doctype, El, Limits, Options};
use serde::{Deserialize, Serialize};
use soundcraft_model::{Session, SourceId};
use std::collections::BTreeMap;

mod alternates;
mod conform;
mod matching;
pub(crate) use alternates::expand_field_recorder_takes;
pub use alternates::{FieldRecorderTimecodeTake, FieldRecorderTimecodeTakes, field_recorder_timecode_takes};
pub(crate) use conform::expand_field_recorder;
pub(crate) use matching::replace_field_recorder_channel;
pub use matching::{
    FieldRecorderChannel, FieldRecorderCriteria, FieldRecorderMatches, FieldRecorderRecording, field_recorder_matches, field_recorder_matches_with,
};

pub(super) const MAX_IXML_BYTES: usize = 256 * 1024;
const MAX_SAVED_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldRecorderMetadata {
    pub scene: Option<String>,
    pub take: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roll: Option<String>,
    /// Channel names indexed by their one-based position in the audio file.
    pub channels: BTreeMap<u16, String>,
    /// Distinguishes midnight samples from a source without a stored BWF reference.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub has_sync_reference: bool,
    /// A managed extraction of one recorder channel, rather than another original take.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub extracted_channel: bool,
}

fn prefix(source: SourceId) -> String {
    format!("source.production.{}=", source.0)
}

/// Metadata captured during import, independent of the source's current path or file name.
pub fn field_recorder_metadata(session: &Session, source: SourceId) -> Option<FieldRecorderMetadata> {
    session.source(source)?;
    let record = metadata_record(session, source)?;
    (record.len() <= MAX_SAVED_BYTES).then_some(record).and_then(|record| serde_json::from_str(record).ok())
}

pub(super) fn metadata_record(session: &Session, source: SourceId) -> Option<&str> {
    let prefix = prefix(source);
    session.edit.flags.range(prefix.clone()..).next()?.strip_prefix(&prefix)
}

pub(crate) fn remove(session: &mut Session, source: SourceId) {
    let prefix = prefix(source);
    session.edit.flags.retain(|flag| !flag.starts_with(&prefix));
}

pub(super) fn store(session: &mut Session, source: SourceId, metadata: FieldRecorderMetadata) {
    if let Ok(serialized) = serde_json::to_string(&metadata)
        && serialized.len() <= MAX_SAVED_BYTES
    {
        session.edit.flags.insert(prefix(source) + &serialized);
    }
}

pub(super) fn parse_wave(bytes: &[u8], channels: u16) -> Option<FieldRecorderMetadata> {
    if !matches!(bytes.get(..4), Some(b"RIFF" | b"RF64")) || bytes.get(8..12)? != b"WAVE" {
        return None;
    }
    parse_ixml(super::pcm_depth::descriptor(bytes, b"iXML", u32::from_le_bytes)?, channels)
}

pub(super) fn parse_ixml(xml: &[u8], channels: u16) -> Option<FieldRecorderMetadata> {
    if xml.len() > MAX_IXML_BYTES {
        return None;
    }
    let end = xml.iter().rposition(|&byte| byte != 0)?.checked_add(1)?;
    let options = Options {
        limits: Limits { max_input: MAX_IXML_BYTES, max_depth: 32, max_nodes: 8_192, max_attrs: 16, ..Limits::DEFAULT },
        strict: true,
        doctype: Doctype::Reject,
        ..Options::default()
    };
    let root = options.parse(&xml[..end]).ok()?;
    if root.name != "BWFXML" {
        return None;
    }
    let scene = field(&root, "SCENE");
    let take = field(&root, "TAKE");
    let roll = field(&root, "TAPE").or_else(|| field(&root, "SOUND_ROLL"));
    let mut names = BTreeMap::new();
    if let Some(track_list) = root.child("TRACK_LIST") {
        for track in track_list.children("TRACK") {
            // INTERLEAVE_INDEX describes the position in this file. CHANNEL_INDEX can instead
            // identify an input on a recorder with more inputs than the written file.
            if let Some(index) = ixml_channel_index(track).filter(|index| (1..=channels).contains(index))
                && let Some(name) = field(track, "NAME")
            {
                names.entry(index).or_insert(name);
            }
        }
    }
    (scene.is_some() || take.is_some() || roll.is_some() || !names.is_empty()).then_some(FieldRecorderMetadata {
        scene,
        take,
        roll,
        channels: names,
        has_sync_reference: false,
        extracted_channel: false,
    })
}

pub(super) fn ixml_channel_index(track: &El) -> Option<u16> {
    track.child_text("INTERLEAVE_INDEX").or_else(|| track.child_text("CHANNEL_INDEX"))?.trim().parse().ok()
}

fn field(element: &El, name: &str) -> Option<String> {
    let value = element.child_text(name)?;
    let text = value.trim();
    (!text.is_empty() && text.len() <= 256 && !text.chars().any(char::is_control)).then(|| text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_audio::{AudioBuffer, BitDepth, EncodeFormat, EncodeOptions};

    fn wave_with_ixml(xml: &[u8]) -> Vec<u8> {
        let audio = AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.125; 1200], vec![-0.5; 1200]] };
        let mut bytes = craft_audio::encode(&audio, &EncodeOptions::new(EncodeFormat::Wav).with_bit_depth(BitDepth::Int24)).unwrap();
        bytes.extend_from_slice(b"iXML");
        bytes.extend_from_slice(&(xml.len() as u32).to_le_bytes());
        bytes.extend_from_slice(xml);
        if !xml.len().is_multiple_of(2) {
            bytes.push(0);
        }
        let len = (bytes.len() - 8) as u32;
        bytes[4..8].copy_from_slice(&len.to_le_bytes());
        bytes
    }

    #[test]
    fn polyphonic_wave_production_tags_survive_portable_session_reopen() {
        let xml = br#"<BWFXML><IXML_VERSION>2.00</IXML_VERSION><SCENE>37B &amp; 38</SCENE><TAKE>04</TAKE>
          <TRACK_LIST><TRACK_COUNT>2</TRACK_COUNT>
            <TRACK><CHANNEL_INDEX>10</CHANNEL_INDEX><INTERLEAVE_INDEX>2</INTERLEAVE_INDEX><NAME>Close Lav</NAME></TRACK>
            <TRACK><CHANNEL_INDEX>7</CHANNEL_INDEX><INTERLEAVE_INDEX>1</INTERLEAVE_INDEX><NAME>Long Boom</NAME></TRACK>
          </TRACK_LIST></BWFXML>"#;
        let bytes = wave_with_ixml(xml);
        let expected = FieldRecorderMetadata {
            scene: Some("37B & 38".into()),
            take: Some("04".into()),
            roll: None,
            channels: [(1, "Long Boom".into()), (2, "Close Lav".into())].into(),
            has_sync_reference: false,
            extracted_channel: false,
        };
        let path = std::env::temp_dir().join(format!("soundcraft-production-{}-unrelated.wav", std::process::id()));
        std::fs::write(&path, &bytes).unwrap();
        let mut engine = crate::Engine::default();
        let response = engine.execute("file.import_audio", &serde_json::json!({"path": path})).unwrap();
        std::fs::remove_file(&path).unwrap();
        let session = engine.session();
        let id = SourceId(response["imported"][0]["source"].as_u64().unwrap());
        assert_eq!(field_recorder_metadata(session, id), Some(expected.clone()));
        assert_eq!(session.pool.get(id).unwrap().buffer.channels.iter().map(|channel| channel[600]).collect::<Vec<_>>(), vec![0.125, -0.5]);
        let (bundle, _) = crate::io::session_bundle(session).unwrap();
        let mut reopened = crate::Engine::default();
        crate::io::open_session_bytes(&mut reopened, "Production.scraftz", &bundle).unwrap();
        assert_eq!(field_recorder_metadata(reopened.session(), id), Some(expected));
        assert_eq!(session.pool.get(id).unwrap().buffer.channels, reopened.session().pool.get(id).unwrap().buffer.channels);
    }

    #[test]
    fn invalid_ixml_does_not_block_decoding_the_wave() {
        let xml = br#"<!DOCTYPE BWFXML [<!ENTITY bad "ignore">]><BWFXML><SCENE>&bad;</SCENE></BWFXML>"#;
        let bytes = wave_with_ixml(xml);
        assert_eq!(parse_wave(&bytes, 2), None);
        let mut engine = crate::Engine::default();
        crate::io::import_audio_bytes(&mut engine, "Malformed tags.wav", &bytes, None, None, 0).unwrap();
        let source = &engine.session().sources[0];
        assert_eq!(field_recorder_metadata(engine.session(), source.id), None);
        assert_eq!((source.frames, source.channels), (1200, 2));
    }
}
