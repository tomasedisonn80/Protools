//! Score chord annotation commands.

use super::{CommandSpec, always, bad, has_selection, str_param, tracks_required};
use crate::{Engine, Result};
use serde_json::{Value, json};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        crate::cmd!(
            "score.chord",
            "Score Chord Annotation",
            [],
            None,
            "{tracks? (one track), bar: 1..100000, symbol: string (empty clears), fingering?: string}",
            has_selection,
            set
        ),
        crate::cmd!(
            query "score.chords",
            "List Score Chord Annotations",
            [],
            None,
            "{tracks? (one track) — all bars for that track}",
            always,
            list
        ),
    ]
}

fn set(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "score.chord";
    let tracks = tracks_required(e, ID, p)?;
    let [track] = tracks.as_slice() else { return Err(bad(ID, "choose one track")) };
    let bar = p
        .get("bar")
        .and_then(Value::as_u64)
        .and_then(|bar| u32::try_from(bar).ok())
        .ok_or_else(|| bad(ID, "`bar` must be a positive whole number"))?;
    let symbol = str_param(p, "symbol").ok_or_else(|| bad(ID, "`symbol` is required (empty clears the bar)"))?;
    let fingering = p.get("fingering").and_then(Value::as_str);
    let annotation = crate::score_annotation::set(e.session_mut(), *track, bar, symbol, fingering).map_err(|error| bad(ID, error))?;
    Ok(json!({
        "track": track,
        "bar": bar,
        "symbol": annotation.as_ref().map(|a| a.symbol.clone()),
        "fingering": annotation.and_then(|a| a.fingering)
    }))
}

fn list(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "score.chords";
    let tracks = tracks_required(e, ID, p)?;
    let [track] = tracks.as_slice() else { return Err(bad(ID, "choose one track")) };
    let chords: Vec<_> = crate::score_annotation::annotations(e.session())
        .into_iter()
        .filter(|annotation| annotation.track == *track)
        .map(|annotation| json!({"track": annotation.track, "bar": annotation.bar, "symbol": annotation.symbol, "fingering": annotation.fingering}))
        .collect();
    Ok(json!({"chords": chords}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use soundcraft_model::ClipContent;

    #[test]
    fn chord_annotation_edits_and_reopens_without_touching_notes() {
        let mut e = crate::demo::demo_engine();
        let (track, clip, before) = e
            .session()
            .tracks
            .iter()
            .find_map(|track| {
                let clip = track.clips().iter().find(|clip| matches!(clip.content, ClipContent::Midi { .. }))?;
                let ClipContent::Midi { sequence } = &clip.content else { return None };
                Some((track.id, clip.id, sequence.notes.clone()))
            })
            .expect("demo has a MIDI clip");
        let base = json!({"track": track, "bar": 1, "symbol": "Cmaj7", "fingering": "x32010"});
        e.execute("score.chord", &base).unwrap();
        let changed = e.execute("score.chord", &json!({"track": track, "bar": 1, "symbol": "Dm7"})).unwrap();
        assert_eq!(changed["symbol"], "Dm7");
        assert!(changed["fingering"].is_null());
        let listed = e.execute("score.chords", &json!({"track": track})).unwrap();
        assert_eq!(listed["chords"].as_array().unwrap().len(), 1);
        assert_eq!(listed["chords"][0]["bar"], 1);

        let bytes = e.session().to_json().unwrap().into_bytes();
        let mut reopened = Engine::default();
        crate::io::open_session_bytes(&mut reopened, "Annotated.scraftz", &bytes).unwrap();
        let after = reopened.execute("score.chords", &json!({"track": track})).unwrap();
        assert_eq!(after["chords"][0]["symbol"], "Dm7");
        let ClipContent::Midi { sequence } = &reopened.session().find_clip(clip).unwrap().1.content else { panic!("expected MIDI") };
        assert_eq!(sequence.notes, before, "annotations leave note data intact");
        reopened.execute("score.chord", &json!({"track": track, "bar": 1, "symbol": ""})).unwrap();
        assert_eq!(reopened.execute("score.chords", &json!({"track": track})).unwrap()["chords"], json!([]));
    }
}
