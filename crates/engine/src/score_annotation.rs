//! Chord symbols and short fingering diagrams attached to score bars.
//!
//! The session document stores these as tagged edit flags so they survive a normal save and
//! reopen without changing the shared session schema. Each bar has at most one annotation.

use soundcraft_model::{Session, TrackId};

const PREFIX: &str = "score.chord.";

/// A chord symbol at a bar, with an optional original fingering diagram (for example `x32010`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChordAnnotation {
    pub track: TrackId,
    pub bar: u32,
    pub symbol: String,
    pub fingering: Option<String>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Payload {
    symbol: String,
    #[serde(default)]
    fingering: Option<String>,
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(char::from(DIGITS[usize::from(byte >> 4)]));
        out.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
    out
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    let nibble = |byte: u8| match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    };
    text.as_bytes().chunks_exact(2).map(|pair| Some(nibble(pair[0])? << 4 | nibble(pair[1])?)).collect()
}

fn prefix(track: TrackId, bar: u32) -> String {
    format!("{PREFIX}{}.{bar}.", track.0)
}

/// Every annotation in the session, ordered by track and bar.
pub fn annotations(session: &Session) -> Vec<ChordAnnotation> {
    let mut found = Vec::new();
    for flag in &session.edit.flags {
        let Some(rest) = flag.strip_prefix(PREFIX) else { continue };
        let mut parts = rest.splitn(3, '.');
        let (Some(track), Some(bar), Some(encoded)) = (parts.next(), parts.next(), parts.next()) else { continue };
        let (Ok(track), Ok(bar)) = (track.parse::<u64>(), bar.parse::<u32>()) else { continue };
        let Some(bytes) = unhex(encoded) else { continue };
        let Ok(payload) = serde_json::from_slice::<Payload>(&bytes) else { continue };
        found.push(ChordAnnotation {
            track: TrackId(track),
            bar,
            symbol: payload.symbol,
            fingering: payload.fingering.filter(|text| !text.trim().is_empty()),
        });
    }
    found.sort_by_key(|annotation| (annotation.track.0, annotation.bar));
    found
}

/// Set or clear the annotation for a bar. An empty symbol clears it.
pub fn set(session: &mut Session, track: TrackId, bar: u32, symbol: &str, fingering: Option<&str>) -> Result<Option<ChordAnnotation>, String> {
    if !(1..=100_000).contains(&bar) {
        return Err("bar must be between 1 and 100000".into());
    }
    let symbol = symbol.trim();
    if symbol.len() > 256 {
        return Err("chord symbol is longer than 256 bytes".into());
    }
    let fingering = fingering.map(str::trim).filter(|text| !text.is_empty());
    if fingering.is_some_and(|text| text.len() > 512) {
        return Err("fingering diagram is longer than 512 bytes".into());
    }
    let key = prefix(track, bar);
    session.edit.flags.retain(|flag| !flag.starts_with(&key));
    if symbol.is_empty() {
        return Ok(None);
    }
    let payload =
        serde_json::to_vec(&Payload { symbol: symbol.to_string(), fingering: fingering.map(str::to_string) }).map_err(|error| error.to_string())?;
    session.edit.flags.insert(format!("{key}{}", hex(&payload)));
    Ok(Some(ChordAnnotation { track, bar, symbol: symbol.to_string(), fingering: fingering.map(str::to_string) }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn annotations_replace_one_bar_and_clear_without_touching_other_bars() {
        let mut session = Session::default();
        let track = session.add_track(soundcraft_model::TrackKind::Instrument, soundcraft_model::ChannelFormat::Mono, Some("Keys"));
        let other = session.add_track(soundcraft_model::TrackKind::Instrument, soundcraft_model::ChannelFormat::Mono, Some("Pad"));
        set(&mut session, track, 2, "Cmaj7", Some("x32010")).unwrap();
        set(&mut session, other, 2, "Gm", None).unwrap();
        set(&mut session, track, 2, "Dm7", None).unwrap();
        let found = annotations(&session);
        assert_eq!(found.len(), 2);
        assert!(found.iter().any(|a| a.track == track && a.bar == 2 && a.symbol == "Dm7" && a.fingering.is_none()));
        assert!(found.iter().any(|a| a.track == other && a.bar == 2 && a.symbol == "Gm"));
        assert_eq!(set(&mut session, track, 2, "", None).unwrap(), None);
        assert_eq!(annotations(&session).len(), 1);
        assert!(set(&mut session, track, 0, "X", None).is_err());
    }
}
