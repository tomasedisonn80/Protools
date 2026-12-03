use super::{Engine, Result, bad, clip_ids_param};
use serde_json::{Value, json};
use soundcraft_model::ClipId;
use std::collections::HashSet;

const COMMAND: &str = "clip.rename_batch";

enum Rule<'a> {
    Prefix(&'a str),
    Replace { find: &'a str, replace: &'a str },
}

impl<'a> Rule<'a> {
    fn from_params(params: &'a Value) -> Result<Self> {
        match (params.get("prefix"), params.get("find"), params.get("replace")) {
            (Some(Value::String(prefix)), None, None) if !prefix.trim().is_empty() => Ok(Self::Prefix(prefix)),
            (None, Some(Value::String(find)), Some(Value::String(replace))) if !find.is_empty() => Ok(Self::Replace { find, replace }),
            _ => Err(bad(COMMAND, "pass a nonblank prefix, or nonempty find text with replacement text")),
        }
    }

    fn apply(&self, name: &str) -> String {
        match self {
            Self::Prefix(prefix) => format!("{prefix}{name}"),
            Self::Replace { find, replace } => name.replace(find, replace),
        }
    }
}

pub(super) fn rename(e: &mut Engine, p: &Value) -> Result<Value> {
    let rule = Rule::from_params(p)?;
    let ids = if let Some(clips) = p.get("clips") {
        serde::Deserialize::deserialize(clips).map_err(|_| bad(COMMAND, "`clips` must be an array of clip IDs"))?
    } else if let Some(clip) = p.get("clip") {
        vec![ClipId(clip.as_u64().ok_or_else(|| bad(COMMAND, "`clip` must be a clip ID"))?)]
    } else {
        clip_ids_param(e, p)
    };
    let s = e.session();
    let mut seen = HashSet::new();
    let mut audio_count = 0usize;
    let mut changes = Vec::new();
    for id in ids.into_iter().filter(|id| seen.insert(*id)) {
        let (_, clip) = s.find_clip(id).ok_or_else(|| bad(COMMAND, format!("unknown clip {id}")))?;
        if !clip.is_audio() {
            continue;
        }
        audio_count += 1;
        let name = rule.apply(&clip.name);
        if name.trim().is_empty() {
            return Err(bad(COMMAND, format!("the rule would leave clip {id} without a name")));
        }
        if name != clip.name {
            changes.push((id, name));
        }
    }
    if audio_count == 0 {
        return Err(bad(COMMAND, "select audio clips to rename"));
    }
    let count = changes.len();
    if count != 0 {
        let s = e.session_mut();
        for (id, name) in changes {
            if let Some(clip) = s.find_clip_mut(id) {
                clip.name = name;
            }
        }
    }
    Ok(json!({"clips": count}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use soundcraft_model::{ChannelFormat, Clip, FileFormat, TrackKind};

    #[test]
    fn batch_names_use_the_rule_without_changing_source_or_unselected_clips() {
        let mut e = Engine::default();
        let s = e.session_mut();
        let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Vocals"));
        let rate = s.sample_rate.hz();
        let buffer = craft_audio::AudioBuffer { sample_rate: rate, channels: vec![vec![0.1; 128]] };
        let source = crate::io::add_source(s, "Original.wav", buffer, None, FileFormat::Wav);
        let clips = [("Lead doubler", 0), ("Lead", 100), ("Room", 200)].map(|(name, at)| Clip::audio(s.new_clip_id(), name, source, 0, at, 64));
        let [one, two, other] = clips.each_ref().map(|clip| clip.id);
        s.track_mut(track).unwrap().playlist_mut().unwrap().clips.extend(clips);
        e.execute("edit.select", &json!({"clips": [one, two]})).unwrap();
        let original = e.session_arc();
        let undo = e.undo_history().len();

        assert_eq!(e.execute(COMMAND, &json!({"prefix": "FX "})).unwrap()["clips"], 2);
        let s = e.session();
        assert_eq!(s.find_clip(one).unwrap().1.name, "FX Lead doubler");
        assert_eq!(s.find_clip(two).unwrap().1.name, "FX Lead");
        assert_eq!(s.find_clip(other).unwrap().1, original.find_clip(other).unwrap().1);
        assert_eq!(s.source(source), original.source(source));
        assert_eq!(s.edit.selected_clips, [one, two]);
        assert_eq!(e.undo_history().len(), undo + 1);
        assert!(e.undo());
        assert_eq!(e.session().track(track).unwrap().clips(), original.track(track).unwrap().clips());

        assert!(e.execute(COMMAND, &json!({"find": "Lead", "replace": ""})).is_err());
        assert_eq!(e.session().track(track).unwrap().clips(), original.track(track).unwrap().clips());
        assert_eq!(e.undo_history().len(), undo);
        assert_eq!(e.execute(COMMAND, &json!({"clips": [one, two, one], "find": "Lead", "replace": "Vocal"})).unwrap()["clips"], 2);
        assert_eq!(e.session().find_clip(one).unwrap().1.name, "Vocal doubler");
        assert_eq!(e.session().find_clip(two).unwrap().1.name, "Vocal");
        assert_eq!(e.execute(COMMAND, &json!({"find": "Missing", "replace": "No-op"})).unwrap()["clips"], 0);
        assert_eq!(e.undo_history().len(), undo + 1);
    }
}
