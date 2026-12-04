use serde_json::json;
use soundcraft_engine::{Engine, edit::place_clip, io};
use soundcraft_model::{BitDepthSetting, ChannelFormat, Clip, FileFormat, Session, TrackKind};
use soundcraft_time::Range;

#[test]
fn range_group_moves_partial_audio_and_trailing_silence_after_reopen() {
    let mut s = Session { bit_depth: BitDepthSetting::Float32, ..Default::default() };
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Range group edit"));
    let pcm: Vec<f32> = (0..6000).map(|sample| 0.2 + 0.3 * (sample as f32 * 0.25).sin()).collect();
    let buffer = craft_audio::AudioBuffer { sample_rate: s.sample_rate.hz(), channels: vec![pcm.clone()] };
    let media = io::add_source(&mut s, "Generated group input", buffer, None, FileFormat::Wav);
    let original = Clip::audio(s.new_clip_id(), "Partial source", media, 97, 4000, 1200);
    let destination = Clip::audio(s.new_clip_id(), "Material under the gap", media, 3200, 8000, 2200);
    for clip in [&original, &destination] {
        place_clip(&mut s, track, clip.clone());
    }
    let mut e = Engine::new(s);
    let selected = Range::new(4600, 5900);
    e.execute("edit.select", &json!({"track": track, "start": selected.start, "end": selected.end})).unwrap();
    let ungrouped = e.session_arc();
    let command = e.execute("clip.group", &json!({})).unwrap();
    let group = command["group"].as_u64().unwrap();
    let grouped = e.session_arc();
    let grouped_clip = grouped.edit.selected_clips[0];
    assert_eq!(grouped.find_clip(grouped_clip).unwrap().1.group, Some(group));
    let original_span = Range::new(original.start, original.end());
    assert!(soundcraft_mix::render_clips(&grouped, track, original_span) == soundcraft_mix::render_clips(&ungrouped, track, original_span));
    assert!(e.undo());
    assert_eq!(e.session(), ungrouped.as_ref());
    assert!(e.redo());

    let (bytes, _) = io::session_bundle(e.session()).unwrap();
    let mut opened = Engine::default();
    io::open_session_bytes(&mut opened, "Persistent group edge", &bytes).unwrap();
    let before = opened.session_arc();
    let target = Range::new(8200, 9500);
    opened.execute("edit.move_clips", &json!({"clip": grouped_clip, "to": target.start})).unwrap();
    let after = opened.session();
    assert_eq!(after.edit.selection, target);
    let moved = after.find_clip(grouped_clip).unwrap().1;
    assert_eq!((moved.start, moved.length, moved.source_offset(), moved.source()), (target.start, 600, 697, Some(media)));
    let head = Range::new(original.start, selected.start);
    assert_eq!(after.find_clip(original.id).unwrap().1.range(), head);
    assert!(soundcraft_mix::render_clips(after, track, head)[0] == pcm[97..697]);
    let mut expected = pcm[697..1297].to_vec();
    expected.resize(target.len() as usize, 0.0);
    assert!(soundcraft_mix::render_clips(after, track, target)[0] == expected);
    assert!(soundcraft_mix::render_clips(after, track, Range::new(9500, 10_200))[0] == pcm[4700..5400]);
    assert_eq!(after.sources.len(), 1);
    assert!(opened.undo());
    assert_eq!(opened.session(), before.as_ref());
}
