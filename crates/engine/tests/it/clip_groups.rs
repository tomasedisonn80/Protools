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

#[test]
fn nested_groups_move_together_and_ungroup_one_level_at_a_time_after_reopen() {
    let mut s = Session { bit_depth: BitDepthSetting::Float32, ..Default::default() };
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Nested group edit"));
    let buffer = craft_audio::AudioBuffer { sample_rate: s.sample_rate.hz(), channels: vec![vec![0.4; 256]] };
    let source = io::add_source(&mut s, "Generated group tone", buffer, None, FileFormat::Wav);
    let starts = [800, 1250, 2450, 3550];
    let ids = starts.map(|at| {
        let clip = Clip::audio(s.new_clip_id(), "Group member", source, 0, at, 256);
        let id = clip.id;
        place_clip(&mut s, track, clip);
        id
    });
    s.edit.selected_tracks = vec![track];
    let mut e = Engine::new(s);
    let a = e.execute("clip.group", &json!({"clips": ids[..2]})).unwrap()["group"].as_u64().unwrap();
    let b = e.execute("clip.group", &json!({"clips": ids[2..]})).unwrap()["group"].as_u64().unwrap();
    let before_nest = e.session_arc();
    let parent = e.execute("clip.group", &json!({"clips": [ids[1], ids[3]]})).unwrap()["group"].as_u64().unwrap();
    assert_ne!(parent, a);
    assert_ne!(parent, b);
    assert!(e.undo());
    assert_eq!(e.session(), before_nest.as_ref());
    assert!(e.redo());

    e.execute("edit.move_clips", &json!({"clip": ids[3], "by": 4200})).unwrap();
    let before = e.session_arc();
    let before_split = Range::new(5000, 8006);
    let expected = soundcraft_mix::render_clips(&before, track, before_split);
    for (id, start) in ids.into_iter().zip(starts) {
        assert_eq!(before.find_clip(id).unwrap().1.start, start + 4200);
    }
    let (bytes, _) = io::session_bundle(&before).unwrap();
    let mut e = Engine::default();
    io::open_session_bytes(&mut e, "Nested groups with their edited positions", &bytes).unwrap();
    assert_eq!(soundcraft_engine::cmd::clip_group_members(e.session(), &[ids[1]]).len(), 4);
    e.execute("clip.ungroup", &json!({"clips": [ids[1]]})).unwrap();
    for (id, group) in ids.into_iter().zip([a, a, b, b]) {
        assert_eq!(e.session().find_clip(id).unwrap().1.group, Some(group));
    }
    assert!(soundcraft_mix::render_clips(e.session(), track, before_split) == expected);
    assert_eq!(soundcraft_engine::cmd::clip_group_members(e.session(), &[ids[1]]).len(), 2);
    assert!(e.undo());
    assert_eq!(soundcraft_engine::cmd::clip_group_members(e.session(), &[ids[1]]).len(), 4);
    assert!(e.redo());

    for (range, keep) in [(ids[..2].to_vec(), (ids[3], Some(b))), (ids[2..].to_vec(), (ids[1], None))] {
        e.execute("edit.select", &json!({"clips": range})).unwrap();
        e.execute("clip.ungroup", &json!({})).unwrap();
        for id in range {
            assert_eq!(e.session().find_clip(id).unwrap().1.group, None);
        }
        assert_eq!(e.session().find_clip(keep.0).unwrap().1.group, keep.1);
    }
    assert!(soundcraft_mix::render_clips(e.session(), track, before_split) == expected);
}

#[test]
fn trimming_a_mixed_group_restores_audio_handles_and_original_midi_after_reopen() {
    let mut s = Session { bit_depth: BitDepthSetting::Float32, ..Default::default() };
    let audio = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Group audio"));
    let secondary = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Group late audio"));
    let sources = [0.43, -0.32].map(|sample| {
        let signal = craft_audio::AudioBuffer { sample_rate: s.sample_rate.hz(), channels: vec![vec![sample; 45_000]] };
        io::add_source(&mut s, "Original grouped signal", signal, None, FileFormat::Wav)
    });
    let primary = Clip::audio(s.new_clip_id(), "Group audio member", sources[0], 93, 2000, 36_000);
    let late = Clip::audio(s.new_clip_id(), "Entirely hidden member", sources[1], 143, 20_000, 8000);
    let neighbor = Clip::audio(s.new_clip_id(), "Following audio", sources[0], 112, 39_000, 1300);
    place_clip(&mut s, audio, primary.clone());
    place_clip(&mut s, secondary, late.clone());
    place_clip(&mut s, audio, neighbor.clone());
    let mut e = Engine::new(s);
    let instrument =
        e.execute("track.new", &json!({"kind": "instrument", "instrument": "subtractive_synth"})).unwrap()["tracks"][0].as_u64().unwrap();
    let midi = e.execute("midi.new_clip", &json!({"track": instrument, "start": 4000, "length": 30_000})).unwrap()["clip"].as_u64().unwrap();
    let midi = soundcraft_model::ClipId(midi);
    for (key, start) in [(60, 0), (67, 680)] {
        e.execute("midi.note_add", &json!({"clip": midi, "pitch": key, "start_ticks": start, "length_ticks": 120, "velocity": 90})).unwrap();
    }
    e.execute("edit.select", &json!({"clips": [primary.id, late.id, midi]})).unwrap();
    e.execute("clip.group", &json!({})).unwrap();

    let original = e.session_arc();
    let audio_span = Range::new(2000, 38_000);
    let original_pcm = [audio, secondary].map(|track| soundcraft_mix::render_clips(&original, track, audio_span));
    let trimmed = e.execute("clip.trim_group", &json!({"clip": primary.id, "edge": "end", "to": 16_000})).unwrap();
    assert_eq!(trimmed["end"], 16_000);
    let after_cut = e.session_arc();
    assert_eq!(after_cut.find_clip(primary.id).unwrap().1.range(), Range::new(2000, 16_000));
    assert!(after_cut.find_clip(late.id).is_none());
    let (_, midi_before) = after_cut.find_clip(midi).unwrap();
    assert_eq!(midi_before.range(), Range::new(4000, 16_000));
    let soundcraft_model::ClipContent::Midi { sequence } = &midi_before.content else { panic!("expected MIDI") };
    assert_eq!(sequence.notes.iter().map(|note| note.pitch).collect::<Vec<_>>(), vec![60]);
    for track in [audio, secondary] {
        assert!(soundcraft_mix::render_clips(&after_cut, track, Range::new(16_000, 38_000))[0].iter().all(|sample| *sample == 0.0));
    }
    assert_eq!(after_cut.find_clip(neighbor.id).unwrap().1, &neighbor);
    assert!(e.undo());
    assert_eq!(e.session(), original.as_ref());
    assert!(e.redo());
    assert_eq!(e.session(), after_cut.as_ref());

    let (bytes, _) = io::session_bundle(e.session()).unwrap();
    let mut opened = Engine::default();
    io::open_session_bytes(&mut opened, "A cut hiding audio and MIDI", &bytes).unwrap();
    assert!(opened.session().pool.get(sources[1]).is_some());
    opened.execute("clip.trim_group", &json!({"clip": primary.id, "edge": "end", "to": 38_000})).unwrap();
    let restored = opened.session();
    for id in [primary.id, late.id, midi, neighbor.id] {
        assert_eq!(restored.find_clip(id), original.find_clip(id));
    }
    let restored_pcm = [audio, secondary].map(|track| soundcraft_mix::render_clips(restored, track, audio_span));
    assert!(restored_pcm == original_pcm);
    assert_eq!(restored.sources.len(), 2);
}
