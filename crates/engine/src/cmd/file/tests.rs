use super::*;
use crate::Engine;
use craft_audio::{AudioBuffer, EncodeOptions};
use soundcraft_model::ChannelFormat;

fn tone_wav(dir: &std::path::Path, name: &str) -> String {
    let tone: Vec<f32> = (0..4_800).map(|i| (i as f32 * 0.1).sin() * 0.2).collect();
    let buf = AudioBuffer { sample_rate: 48_000, channels: vec![tone] };
    let bytes = craft_audio::encode(&buf, &EncodeOptions::default()).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    path.to_string_lossy().into_owned()
}

fn score_print_fixture() -> Engine {
    use soundcraft_midi::{Note, Sequence};
    use soundcraft_model::Clip;

    let mut s = Session::default();
    let track = s.add_track(TrackKind::Midi, ChannelFormat::Mono, Some("Piano"));
    let clip = s.new_clip_id();
    let notes = [(0, 60), (960, 67), (4_800, 72)]
        .into_iter()
        .map(|(start, pitch)| Note { start, pitch, length: 960, velocity: 90, release_velocity: 64, muted: false, channel: 0 })
        .collect();
    let sequence = Sequence { notes, ..Default::default() };
    s.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(Clip::midi(clip, "Original phrase", 0, 192_000, sequence));
    Engine::new(s)
}

#[test]
fn print_score_uses_saved_page_size_and_orientation() {
    let dir = std::env::temp_dir().join(format!("sc-score-paper-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut e = score_print_fixture();
    e.execute("file.score_setup", &json!({"title": "Paper size fixture"})).unwrap();

    let print = |e: &mut Engine, stem| {
        let path = dir.join(format!("{stem}.svg"));
        e.execute("file.print_score", &json!({"path": path})).unwrap();
        std::fs::read_to_string(path).unwrap()
    };
    let automatic = print(&mut e, "automatic");
    for (stem, page, orientation, dimensions) in
        [("a4", "a4", "portrait", "width=\"210mm\" height=\"297mm\""), ("letter", "letter", "landscape", "width=\"279.4mm\" height=\"215.9mm\"")]
    {
        e.execute("file.score_setup", &json!({"paper_size": page, "orientation": orientation})).unwrap();
        assert!(e.execute("file.score_setup", &json!({"paper_size": "automatic", "orientation": "invalid"})).is_err());
        let session_path = dir.join(format!("{stem}.scraft"));
        e.execute("session.save_as", &json!({"path": session_path})).unwrap();
        let mut reopened = Engine::default();
        reopened.execute("session.open", &json!({"path": session_path})).unwrap();
        let settings = reopened.execute("file.score_setup", &json!({})).unwrap();
        assert_eq!(settings["paper_size"], page);
        assert_eq!(settings["orientation"], orientation);

        let output = print(&mut reopened, stem);
        let (header, drawing) = output.split_once('\n').unwrap();
        let (original_header, original_drawing) = automatic.split_once('\n').unwrap();
        assert!(header.contains(dimensions), "{header}");
        assert!(header.contains("preserveAspectRatio=\"xMidYMid meet\""));
        assert_eq!(header.split_once("viewBox=").unwrap().1, original_header.split_once("viewBox=").unwrap().1);
        assert_eq!(drawing, original_drawing);
        assert!(drawing.contains("<ellipse"));
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn print_score_preserves_physical_staff_height_and_asymmetric_margins() {
    let dir = std::env::temp_dir().join(format!("sc-score-margins-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("score.scraft");
    let mut e = score_print_fixture();
    let margins = json!({"top": 13.0, "bottom": 29.0, "left": 11.0, "right": 19.0});
    e.execute("file.score_setup", &json!({"paper_size": "a4", "margins_mm": margins, "staff_height_mm": 5.6})).unwrap();
    assert!(e.execute("file.score_setup", &json!({"margins_mm": {"left": 191.0}})).is_err());
    e.execute("session.save_as", &json!({"path": path})).unwrap();
    let mut reopened = Engine::default();
    reopened.execute("session.open", &json!({"path": path})).unwrap();
    let settings = reopened.execute("file.score_setup", &json!({"units": "in"})).unwrap();
    assert_eq!(settings["margins_mm"], margins);
    assert_eq!(settings["staff_height_mm"], 5.6);
    assert_eq!(settings["units"], "in");

    let output = dir.join("printed.svg");
    reopened.execute("file.print_score", &json!({"path": output})).unwrap();
    let svg = std::fs::read_to_string(&output).unwrap();
    let inner = svg.lines().filter(|line| line.starts_with("<svg ")).nth(1).unwrap();
    let number_after = |line: &str, key: &str| line.split_once(key).unwrap().1.split_once('"').unwrap().0.parse::<f64>().unwrap();
    let x = number_after(inner, " x=\"");
    let y = number_after(inner, " y=\"");
    let width = number_after(inner, " width=\"");
    let height = number_after(inner, " height=\"");
    assert!(x >= 11.0 && 210.0 - x - width >= 19.0);
    assert!(y >= 13.0 && 297.0 - y - height >= 29.0);
    assert!((x - (210.0 - x - width) - (11.0 - 19.0)).abs() < 1e-8);
    assert!((y - (297.0 - y - height) - (13.0 - 29.0)).abs() < 1e-8);
    let lines: Vec<_> = svg.lines().filter(|line| line.starts_with("<line ")).take(5).map(|line| number_after(line, " y1=\"")).collect();
    assert_eq!(lines.len(), 5);
    let view_width = inner.split_once("viewBox=\"0 0 ").unwrap().1.split_whitespace().next().unwrap().parse::<f64>().unwrap();
    assert!(((lines[4] - lines[0]) * width / view_width - 5.6).abs() < 1e-8);

    reopened.execute("file.score_setup", &json!({"staff_height_mm": 20.0})).unwrap();
    assert!(reopened.execute("file.print_score", &json!({"path": output})).is_err());
    assert_eq!(std::fs::read_to_string(output).unwrap(), svg);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn print_score_controls_staff_and_system_spacing_independently() {
    use soundcraft_midi::{Note, Sequence};
    use soundcraft_model::Clip;

    let dir = std::env::temp_dir().join(format!("sc-score-spacing-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = Session::default();
    for (name, pitch) in [("Upper", 67), ("Lower", 55)] {
        let track = s.add_track(TrackKind::Midi, ChannelFormat::Mono, Some(name));
        let id = s.new_clip_id();
        let notes = [(0, 960), (3840, 480), (7680, 1920)]
            .into_iter()
            .map(|(start, length)| Note { start, length, pitch, velocity: 90, release_velocity: 64, muted: false, channel: 0 })
            .collect();
        let sequence = Sequence { notes, ..Default::default() };
        s.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(Clip::midi(id, "Three bars", 0, 288_000, sequence));
    }
    let authored_tracks = s.tracks.clone();
    let mut e = Engine::new(s);
    let margins = json!({"top": 13.0, "bottom": 29.0, "left": 11.0, "right": 19.0});
    e.execute(
        "file.score_setup",
        &json!({
            "paper_size": "a4", "margins_mm": margins, "staff_height_mm": 5.6, "bars_per_system": 1, "staff_gap_mm": 5.0, "system_gap_mm": 10.0,
        }),
    )
    .unwrap();

    let print = |e: &mut Engine, stem| {
        let output = dir.join(format!("{stem}.svg"));
        e.execute("file.print_score", &json!({"path": output})).unwrap();
        std::fs::read_to_string(output).unwrap()
    };
    let before = print(&mut e, "before");
    e.execute("file.score_setup", &json!({"staff_gap_mm": 12.0})).unwrap();
    let staff_changed = print(&mut e, "staff");
    e.execute("file.score_setup", &json!({"system_gap_mm": 18.0})).unwrap();
    let saved = dir.join("score.scraft");
    e.execute("session.save_as", &json!({"path": saved})).unwrap();
    let mut opened = Engine::default();
    opened.execute("session.open", &json!({"path": saved})).unwrap();
    let settings = opened.execute("file.score_setup", &json!({})).unwrap();
    assert_eq!(settings["staff_gap_mm"], 12.0);
    assert_eq!(settings["system_gap_mm"], 18.0);
    assert_eq!(settings["staff_height_mm"], 5.6);
    assert_eq!(settings["margins_mm"], margins);
    let system_changed = print(&mut opened, "system");

    for (svg, staff_gap, system_gap) in [(&before, 5.0, 10.0), (&staff_changed, 12.0, 10.0), (&system_changed, 12.0, 18.0)] {
        assert_printed_score_gaps(svg, staff_gap, system_gap);
    }
    // Removing the page and staff placement wrappers leaves the exact local pitch and rhythm engraving.
    let notation = score_spacing_engraving(&before);
    assert_eq!(score_spacing_engraving(&staff_changed), notation);
    assert_eq!(score_spacing_engraving(&system_changed), notation);
    assert_eq!(opened.session().tracks, authored_tracks);
    let _ = std::fs::remove_dir_all(dir);
}

fn score_spacing_engraving(svg: &str) -> Vec<&str> {
    svg.lines().filter(|line| !line.starts_with("<svg ") && !line.starts_with("<g transform=\"translate(0 ")).collect()
}

fn assert_printed_score_gaps(svg: &str, staff_gap: f64, system_gap: f64) {
    let number_after = |line: &str, key: &str| {
        line.split_once(key).unwrap().1.split(|ch: char| ch == '"' || ch == ')' || ch.is_whitespace()).next().unwrap().parse::<f64>().unwrap()
    };
    let inner = svg.lines().filter(|line| line.starts_with("<svg ")).nth(1).unwrap();
    let width = number_after(inner, " width=\"");
    let scale = width / number_after(inner, "viewBox=\"0 0 ");
    let x = number_after(inner, " x=\"");
    let y = number_after(inner, " y=\"");
    assert!(x >= 11.0 && 210.0 - x - width >= 19.0);
    assert!(y >= 13.0 && 297.0 - y - number_after(inner, " height=\"") >= 29.0);

    let staff_edges: Vec<_> = svg
        .split("<g transform=\"translate(0 ")
        .skip(1)
        .map(|staff| {
            let shift = staff.split_once(')').unwrap().0.parse::<f64>().unwrap();
            let mut lines =
                staff.lines().filter(|line| line.starts_with("<line ")).take(5).map(|line| (number_after(line, " y1=\"") + shift) * scale + y);
            let top = lines.next().unwrap();
            let bottom = lines.last().unwrap();
            assert!((bottom - top - 5.6).abs() < 1e-8);
            (top, bottom)
        })
        .collect();
    assert_eq!(staff_edges.len(), 6);
    for (i, pair) in staff_edges.windows(2).enumerate() {
        let expected = if i % 2 == 0 { staff_gap } else { system_gap };
        assert!((pair[1].0 - pair[0].1 - expected).abs() < 1e-8);
    }
}

#[test]
fn export_writes_a_b_flat_parts_transposition_without_changing_playback_notes() {
    use soundcraft_midi::{Note, Sequence};
    use soundcraft_model::Clip;

    let dir = std::env::temp_dir().join(format!("sc-written-transposition-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = Session::default();
    s.key_signatures.extend([(0, "Bb major".into()), (96_000, "Eb major".into())]);
    let pitches = vec![
        Note { start: 960, length: 480, pitch: 58, velocity: 96, release_velocity: 64, muted: false, channel: 0 },
        Note { start: 4800, length: 480, pitch: 58, velocity: 89, release_velocity: 50, muted: false, channel: 0 },
    ];
    let mut tracks = Vec::new();
    let mut clips = Vec::new();
    for name in ["Clarinet", "Piano"] {
        let track = s.add_track(TrackKind::Midi, ChannelFormat::Mono, Some(name));
        let clip = s.new_clip_id();
        let sequence = Sequence { notes: pitches.clone(), ..Default::default() };
        s.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(Clip::midi(clip, "Unison", 0, 192_000, sequence));
        tracks.push(track);
        clips.push(clip);
    }
    let mut e = Engine::new(s);
    let printed_heads = |engine: &mut Engine, name| {
        let path = dir.join(format!("{name}.svg"));
        engine.execute("file.print_score", &json!({"path": path})).unwrap();
        std::fs::read_to_string(path)
            .unwrap()
            .lines()
            .filter(|line| line.starts_with("<ellipse "))
            .map(|line| line.split_once(" cy=\"").unwrap().1.split_once('"').unwrap().0.parse::<f64>().unwrap())
            .collect::<Vec<_>>()
    };
    let concert_heads = printed_heads(&mut e, "concert");
    e.execute("file.score_transposition", &json!({"track": tracks[0].0, "transposition": "bb"})).unwrap();
    let saved = dir.join("score.scraft");
    e.execute("session.save_as", &json!({"path": saved})).unwrap();
    let mut reopened = Engine::default();
    reopened.execute("session.open", &json!({"path": saved})).unwrap();
    let settings = |engine: &mut Engine, track: TrackId| {
        engine.execute("file.score_transposition", &json!({"track": track.0})).unwrap()["transposition"].clone()
    };
    assert_eq!(settings(&mut reopened, tracks[0]), "bb");
    assert_eq!(settings(&mut reopened, tracks[1]), "concert");

    let xml_path = dir.join("parts.musicxml");
    reopened.execute("file.export_sibelius", &json!({"path": xml_path})).unwrap();
    let xml = std::fs::read_to_string(xml_path).unwrap();
    let clarinet = xml.split_once("<part id=\"P1\">").unwrap().1.split_once("</part>").unwrap().0;
    let piano = xml.split_once("<part id=\"P2\">").unwrap().1.split_once("</part>").unwrap().0;
    assert_eq!(clarinet.matches("<pitch><step>C</step><octave>4</octave></pitch>").count(), 2);
    assert!(clarinet.contains("<fifths>0</fifths><mode>major</mode>"));
    assert!(clarinet.contains("<fifths>-1</fifths><mode>major</mode>"));
    assert!(clarinet.contains("<transpose><diatonic>-1</diatonic><chromatic>-2</chromatic></transpose>"));
    assert_eq!(piano.matches("<pitch><step>A</step><alter>1</alter><octave>3</octave></pitch>").count(), 2);
    assert!(!piano.contains("<transpose>"));

    let written_heads = printed_heads(&mut reopened, "written");
    assert_eq!(concert_heads.len(), 4);
    assert_eq!(written_heads.len(), 4);
    assert!(written_heads[..2].iter().zip(&concert_heads[..2]).all(|(written, concert)| written < concert));
    assert_eq!(written_heads[2..], concert_heads[2..]);

    for id in clips {
        let (_, clip) = reopened.session().find_clip(id).unwrap();
        let soundcraft_model::ClipContent::Midi { sequence } = &clip.content else { panic!("expected MIDI clip") };
        assert_eq!(sequence.notes, pitches);
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn score_exports_independent_written_clefs_after_reopening() {
    use soundcraft_midi::{Note, Sequence};
    use soundcraft_model::Clip;

    let dir = std::env::temp_dir().join(format!("sc-score-clefs-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = Session::default();
    let mut tracks = Vec::new();
    let mut clips = Vec::new();
    let note = Note { start: 960, length: 480, pitch: 48, velocity: 93, release_velocity: 61, muted: false, channel: 0 };
    for name in ["Upper", "Lower"] {
        let track = s.add_track(TrackKind::Midi, ChannelFormat::Mono, Some(name));
        let id = s.new_clip_id();
        let sequence = Sequence { notes: vec![note], ..Default::default() };
        s.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(Clip::midi(id, "Unison", 0, 96_000, sequence));
        tracks.push(track);
        clips.push(id);
    }
    let mut e = Engine::new(s);
    assert!(crate::score::layout(e.session(), &[]).iter().all(|part| part.bass));
    for (track, clef) in [(tracks[0], "treble"), (tracks[1], "bass")] {
        e.execute("file.score_clef", &json!({"track": track.0, "clef": clef})).unwrap();
    }
    let path = dir.join("score.scraft");
    e.execute("session.save_as", &json!({"path": path})).unwrap();
    let mut opened = Engine::default();
    opened.execute("session.open", &json!({"path": path})).unwrap();
    for (track, clef) in [(tracks[0], "treble"), (tracks[1], "bass")] {
        assert_eq!(opened.execute("file.score_clef", &json!({"track": track.0})).unwrap()["clef"], clef);
    }

    let xml_path = dir.join("score.musicxml");
    opened.execute("file.export_sibelius", &json!({"path": xml_path})).unwrap();
    let xml = std::fs::read_to_string(xml_path).unwrap();
    for (part, sign) in [("P1", "<sign>G</sign><line>2</line>"), ("P2", "<sign>F</sign><line>4</line>")] {
        let body = xml.split_once(&format!("<part id=\"{part}\">")).unwrap().1.split_once("</part>").unwrap().0;
        assert!(body.contains(sign));
        assert!(body.contains("<pitch><step>C</step><octave>3</octave></pitch>"));
    }

    let svg_path = dir.join("score.svg");
    opened.execute("file.print_score", &json!({"path": svg_path})).unwrap();
    let svg = std::fs::read_to_string(svg_path).unwrap();
    assert_eq!(svg.matches("𝄞").count(), 1);
    assert_eq!(svg.matches("𝄢").count(), 1);
    assert!(svg.find("𝄞").unwrap() < svg.find("𝄢").unwrap());
    for id in clips {
        let (_, clip) = opened.session().find_clip(id).unwrap();
        let soundcraft_model::ClipContent::Midi { sequence } = &clip.content else { panic!("expected MIDI clip") };
        assert_eq!(sequence.notes, [note]);
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn score_exports_only_the_chosen_parts_saved_display_quantization() {
    use soundcraft_midi::{Note, Sequence};
    use soundcraft_model::{Clip, Insert};

    let dir = std::env::temp_dir().join(format!("sc-score-display-grid-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let original = Note { start: 620, length: 480, pitch: 60, velocity: 91, release_velocity: 63, muted: false, channel: 0 };
    let mut s = Session::default();
    let mut tracks = Vec::new();
    let mut clips = Vec::new();
    for name in ["Lead", "Counterline"] {
        let track = s.add_track(TrackKind::Instrument, ChannelFormat::Stereo, Some(name));
        let id = s.new_clip_id();
        let sequence = Sequence { notes: vec![original], ..Default::default() };
        let instrument = s.track_mut(track).unwrap();
        instrument.instrument = Some(Insert::new("subtractive_synth"));
        instrument.playlist_mut().unwrap().clips.push(Clip::midi(id, "Passage", 0, 96_000, sequence));
        tracks.push(track);
        clips.push(id);
    }
    let mut engine = Engine::new(s);
    let export = |engine: &mut Engine, stem| {
        let output = dir.join(format!("{stem}.musicxml"));
        engine.execute("file.export_sibelius", &json!({"path": output})).unwrap();
        std::fs::read_to_string(output).unwrap()
    };
    let render = |engine: &mut Engine, stem| {
        let path = dir.join(format!("{stem}.wav"));
        engine.execute("file.bounce_mix", &json!({"path": path, "start": 0, "end": 96000, "dither": false})).unwrap();
        let (_, audio) = craft_audio::decode(&std::fs::read(path).unwrap(), Some("wav")).unwrap();
        audio.channels
    };
    let before = export(&mut engine, "before");
    let sounding = render(&mut engine, "before");
    assert!(sounding.iter().flatten().any(|sample| sample.abs() > 1e-3));
    engine.execute("file.score_display_grid", &json!({"track": tracks[0].0, "grid": "1/4"})).unwrap();
    let path = dir.join("score.scraft");
    engine.execute("session.save_as", &json!({"path": path})).unwrap();
    let mut reopened = Engine::default();
    reopened.execute("session.open", &json!({"path": path})).unwrap();
    assert_eq!(reopened.execute("file.score_display_grid", &json!({"track": tracks[0].0})).unwrap()["grid"], "1/4");
    assert_eq!(reopened.execute("file.score_display_grid", &json!({"track": tracks[1].0})).unwrap()["grid"], "source");

    let written = export(&mut reopened, "written");
    assert_eq!(render(&mut reopened, "written"), sounding);
    let lead = |xml: &str| xml.split_once("<part id=\"P1\">").unwrap().1.split_once("</part>").unwrap().0.to_owned();
    let other = |xml: &str| xml.split_once("<part id=\"P2\">").unwrap().1.split_once("</part>").unwrap().0.to_owned();
    assert_eq!(other(&before), other(&written));
    let pitch = "<pitch><step>C</step><octave>4</octave></pitch>";
    let (before_lead, written_lead) = (lead(&before), lead(&written));
    assert!(before_lead.split_once(pitch).unwrap().0.contains("<rest/><duration>3</duration>"));
    assert!(written_lead.split_once(pitch).unwrap().0.contains("<rest/><duration>4</duration>"));
    assert!(before_lead.contains(&format!("{pitch}<duration>2</duration><voice>1</voice><type>eighth</type>")));
    assert!(written_lead.contains(&format!("{pitch}<duration>4</duration><voice>1</voice><type>quarter</type>")));
    for id in clips {
        let (_, clip) = reopened.session().find_clip(id).unwrap();
        let soundcraft_model::ClipContent::Midi { sequence } = &clip.content else { panic!("expected MIDI clip") };
        assert_eq!(sequence.notes, [original]);
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn score_setup_default_grid_updates_only_inheriting_parts_after_reopening() {
    use soundcraft_midi::{Note, Sequence};
    use soundcraft_model::Clip;

    let dir = std::env::temp_dir().join(format!("sc-score-grid-default-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let note = Note { start: 620, length: 480, pitch: 60, velocity: 91, release_velocity: 63, muted: false, channel: 0 };
    let mut s = Session::default();
    let mut parts = Vec::new();
    for name in ["Lead", "Counterline", "Solo"] {
        let track = s.add_track(TrackKind::Midi, ChannelFormat::Mono, Some(name));
        let id = s.new_clip_id();
        let sequence = Sequence { notes: vec![note], ..Default::default() };
        s.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(Clip::midi(id, "Passage", 0, 96_000, sequence));
        parts.push((track, id));
    }
    let mut e = Engine::new(s);
    e.execute("file.score_setup", &json!({"display_grid": "1/8"})).unwrap();
    e.execute("file.score_display_grid", &json!({"track": parts[2].0, "grid": "source"})).unwrap();
    let export = |e: &mut Engine, stem| {
        let path = dir.join(format!("{stem}.musicxml"));
        e.execute("file.export_sibelius", &json!({"path": path})).unwrap();
        let xml = std::fs::read_to_string(path).unwrap();
        let read_part = |index| xml.split_once(&format!("<part id=\"P{index}\">")).unwrap().1.split_once("</part>").unwrap().0.to_owned();
        [read_part(1), read_part(2), read_part(3)]
    };
    let before = export(&mut e, "before");
    e.execute("file.score_setup", &json!({"display_grid": "1/4"})).unwrap();
    let path = dir.join("score.scraft");
    e.execute("session.save_as", &json!({"path": path})).unwrap();
    let mut opened = Engine::default();
    opened.execute("session.open", &json!({"path": path})).unwrap();
    assert_eq!(opened.execute("file.score_setup", &json!({})).unwrap()["display_grid"], "1/4");

    let written = export(&mut opened, "written");
    let pitch = "<pitch><step>C</step><octave>4</octave></pitch>";
    for index in 0..2 {
        assert!(before[index].split_once(pitch).unwrap().0.contains("<rest/><duration>2</duration>"));
        assert!(written[index].split_once(pitch).unwrap().0.contains("<rest/><duration>4</duration>"));
        assert!(before[index].contains(&format!("{pitch}<duration>2</duration>")));
        assert!(written[index].contains(&format!("{pitch}<duration>4</duration>")));
    }
    assert_eq!(written[2], before[2]);
    for (index, (track, id)) in parts.into_iter().enumerate() {
        let settings = opened.execute("file.score_display_grid", &json!({"track": track})).unwrap();
        let expected = if index == 2 { ("source", "source") } else { ("1/4", "inherit") };
        assert_eq!(settings["grid"], expected.0);
        assert_eq!(settings["override"], expected.1);
        let (_, clip) = opened.session().find_clip(id).unwrap();
        let soundcraft_model::ClipContent::Midi { sequence } = &clip.content else { panic!("expected a MIDI clip") };
        assert_eq!(sequence.notes, [note]);
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// Issue #597: the app decodes on a worker thread and hands the audio over; the command then
/// only places it. Audio decoded for another rate is ignored and the file is read again.
#[test]
fn import_audio_places_audio_offered_by_a_worker() {
    let dir = std::env::temp_dir().join(format!("sc-import-offered-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let wav = tone_wav(&dir, "tone.wav");

    let mut e = Engine::default();
    let rate = e.session().sample_rate.hz();
    let decoded = std::thread::spawn({
        let wav = wav.clone();
        move || crate::io::decode_import(&wav, rate)
    })
    .join()
    .unwrap()
    .unwrap();
    assert_eq!(decoded.frames(), 4_800);
    e.offer_import(decoded);
    // The file changes after decoding: the offered audio is placed, not the new bytes.
    std::fs::write(&wav, b"not audio").unwrap();
    let r = e.execute("file.import_audio", &json!({"path": wav, "at": 960})).unwrap();
    assert_eq!(r["imported"][0]["frames"], 4_800);
    assert_eq!(e.session().tracks.len(), 1);
    assert_eq!(e.session().tracks[0].clips()[0].start, 960);
    assert_eq!(e.session().sources[0].path, wav);
    // Taken once: the next import reads the (now broken) file.
    assert!(e.execute("file.import_audio", &json!({"path": wav})).is_err());

    // Decoded for another rate: ignored, so the broken file is read and refused.
    let good = tone_wav(&dir, "good.wav");
    let other = crate::io::decode_import(&good, rate / 2).unwrap();
    std::fs::write(&good, b"not audio").unwrap();
    e.offer_import(other);
    assert!(e.execute("file.import_audio", &json!({"path": good})).is_err());
    e.drop_offered_imports();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn import_audio_refuses_a_non_audio_target() {
    let dir = std::env::temp_dir().join(format!("sc-import-non-audio-target-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let wav = tone_wav(&dir, "tone.wav");

    let mut e = Engine::default();
    e.execute("track.new", &json!({"kind": "instrument", "name": "Keys"})).unwrap();
    let err = e.execute("file.import_audio", &json!({"path": wav, "track": "Keys"})).unwrap_err();
    assert!(err.to_string().contains("audio track"), "{err}");
    assert_eq!(e.session().tracks.len(), 1);
    assert!(e.session().sources.is_empty());
    assert!(e.session().tracks[0].clips().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn export_session_text_needs_replace_to_overwrite() {
    let dir = std::env::temp_dir().join(format!("sc-export-text-replace-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("info.txt");
    let path_str = path.to_string_lossy().into_owned();
    let mut e = Engine::default();
    e.execute("file.export_session_text", &json!({"path": path_str})).unwrap();
    std::fs::write(&path, "keep me").unwrap();
    let err = e.execute("file.export_session_text", &json!({"path": path_str})).unwrap_err();
    assert!(err.to_string().contains("replace: true"), "{err}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "keep me");
    e.execute("file.export_session_text", &json!({"path": path_str, "replace": true})).unwrap();
    assert_ne!(std::fs::read_to_string(&path).unwrap(), "keep me");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn export_session_text_treats_an_empty_track_list_as_explicit_and_keeps_legacy_defaults() {
    let mut e = Engine::default();
    e.execute("track.new", &json!({"name": "Voice"})).unwrap();
    e.execute("track.new", &json!({"name": "Room"})).unwrap();
    let id = "file.export_session_text";
    let default = e.execute(id, &json!({})).unwrap();
    assert_eq!(default["text"], crate::inspect::session_text(&e));
    let scoped = e.execute(id, &json!({"tracks": [], "include_markers": false})).unwrap();
    let scoped = scoped["text"].as_str().unwrap();
    assert!(!scoped.contains("TRACK NAME:"));
    assert!(!scoped.contains("M A R K E R S"));
    assert!(e.execute(id, &json!({"tracks": "Room"})).is_err());
}

#[test]
fn export_session_text_round_trips_subframes_and_the_independent_user_timestamp() {
    use soundcraft_model::{Clip, FileFormat};
    use soundcraft_time::{FrameRate, TimeFormat, Timecode};

    let dir = std::env::temp_dir().join(format!("sc-subframe-report-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let report_path = dir.join("edits.txt");
    let session_path = dir.join("off-frame.scraft");
    // First frame after a drop-frame minute boundary.
    let mut session = Session { frame_rate: FrameRate::Fps29_97Drop, timecode_start: 2_882_880, ..Session::default() };
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Timestamp fixture"));
    let source = crate::io::add_source(
        &mut session,
        "Generated source",
        AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.125; 2048]] },
        None,
        FileFormat::Wav,
    );
    session.sources[0].time_reference = 58_001;
    let id = session.new_clip_id();
    let start = 1729;
    let length = 137;
    let offset = 13;
    crate::edit::place_clip(&mut session, track, Clip::audio(id, "Off frame", source, offset, start, length));
    let mut e = Engine::new(session);
    // A negative stamp also exercises signed subframe parsing.
    let stamp = -273_551;
    e.execute("clip.set_user_timestamp", &json!({"source": source, "timestamp": stamp})).unwrap();
    e.execute("clip.set_user_timestamp", &json!({"source": source, "timestamp": null})).unwrap();
    assert!(e.undo());
    e.execute("setup.reset_edit_state", &json!({})).unwrap();
    e.execute("session.save_as", &json!({"path": session_path})).unwrap();
    let mut e = Engine::default();
    e.execute("session.open", &json!({"path": session_path})).unwrap();
    assert_eq!(e.session().sources[0].time_reference, 58_001);

    let legacy = e.execute("file.export_session_text", &json!({})).unwrap();
    let legacy = legacy["text"].as_str().unwrap();
    assert!(!legacy.contains("USER TIMESTAMP") && !legacy.contains("TIMECODE START SAMPLES"));
    let edit_fields = |line: &str| line.split('\t').map(str::to_owned).collect::<Vec<_>>();
    let legacy_row = edit_fields(legacy.lines().find(|line| line.contains("\tOff frame\t")).unwrap());
    assert_eq!(legacy_row.len(), 7);
    assert_eq!(legacy_row[3], e.session().format_position(start, TimeFormat::MinSecs));

    e.execute("file.export_session_text", &json!({"path": report_path, "timecode_subframes": true, "include_user_timestamps": true})).unwrap();
    let report = std::fs::read_to_string(&report_path).unwrap();
    let header =
        |field: &str| report.lines().find_map(|line| line.split_once(":\t").filter(|(key, _)| *key == field).map(|(_, value)| value)).unwrap();
    let sample_rate: i64 = header("SAMPLE RATE").parse().unwrap();
    let origin: i64 = header("TIMECODE START SAMPLES").parse().unwrap();
    let rate = FrameRate::ALL.into_iter().find(|rate| rate.label() == header("TIMECODE FORMAT")).unwrap();
    let row = edit_fields(report.lines().find(|line| line.contains("\tOff frame\t")).unwrap());
    assert_eq!(row.len(), 8);
    assert!(report.contains("\tSTATE\tUSER TIMESTAMP\n") && row[3].contains(';'));
    let parse = |value: &str| {
        let (timecode, tail) = value.rsplit_once('.').unwrap();
        let (subframe, samples) = tail.split_once('+').unwrap();
        let subframe = subframe.parse::<i64>().unwrap();
        assert!((1..100).contains(&subframe));
        let frame = Timecode::parse(timecode).unwrap().to_frames(rate);
        let (num, den) = rate.rational();
        let divisor = 100 * num;
        let dividend = (100 * frame + subframe) * sample_rate * den;
        let ceil = dividend.div_euclid(divisor) + i64::from(dividend.rem_euclid(divisor) != 0);
        ceil + samples.parse::<i64>().unwrap()
    };
    assert_eq!(parse(&row[3]) - origin, start);
    assert_eq!(parse(&row[4]) - origin, start + length);
    assert_eq!(parse(&row[5]), length);
    assert_eq!(parse(&row[7]), stamp + offset);
    assert_ne!(parse(&row[7]), 58_001 + offset);

    e.execute("clip.set_user_timestamp", &json!({"source": source, "timestamp": null})).unwrap();
    let without_stamp = e.execute("file.export_session_text", &json!({"include_user_timestamps": true})).unwrap();
    let row = edit_fields(without_stamp["text"].as_str().unwrap().lines().find(|line| line.contains("\tOff frame\t")).unwrap());
    assert_eq!(row[7], "");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn import_audio_honours_new_tracks() {
    let dir = std::env::temp_dir().join(format!("sc-import-new-tracks-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let wav = tone_wav(&dir, "tone.wav");

    // Default / new_tracks:true: create a new track even when one is selected.
    let mut e = Engine::default();
    e.execute("track.new", &json!({"count": 1, "name": "Target", "format": "mono"})).unwrap();
    let target = e.session().tracks[0].id;
    e.session_mut().edit.selected_tracks = vec![target];
    e.execute("file.import_audio", &json!({"path": wav, "new_tracks": true})).unwrap();
    assert_eq!(e.session().tracks.len(), 2);
    assert_eq!(e.session().track(target).unwrap().clips().len(), 0);
    assert_eq!(e.session().tracks[1].clips().len(), 1);

    // new_tracks:false with a selected audio track: import onto it.
    let mut e = Engine::default();
    e.execute("track.new", &json!({"count": 1, "name": "Target", "format": "mono"})).unwrap();
    let target = e.session().tracks[0].id;
    e.session_mut().edit.selected_tracks = vec![target];
    e.execute("file.import_audio", &json!({"path": wav, "new_tracks": false})).unwrap();
    assert_eq!(e.session().tracks.len(), 1);
    assert_eq!(e.session().track(target).unwrap().clips().len(), 1);

    // new_tracks:false with no selection and no track: clear error.
    let mut e = Engine::default();
    let err = e.execute("file.import_audio", &json!({"path": wav, "new_tracks": false})).unwrap_err();
    assert!(err.to_string().contains("new_tracks: false"), "{err}");

    // Explicit track wins over new_tracks:true.
    let mut e = Engine::default();
    e.execute("track.new", &json!({"count": 1, "name": "Target", "format": "mono"})).unwrap();
    e.execute("file.import_audio", &json!({"path": wav, "track": "Target", "new_tracks": true})).unwrap();
    assert_eq!(e.session().tracks.len(), 1);
    assert_eq!(e.session().tracks[0].clips().len(), 1);

    // Omitted new_tracks still creates a track on a blank session.
    let mut e = Engine::default();
    e.execute("file.import_audio", &json!({"path": wav})).unwrap();
    assert_eq!(e.session().tracks.len(), 1);
    assert_eq!(e.session().tracks[0].kind, TrackKind::Audio);
    assert_eq!(e.session().tracks[0].format, ChannelFormat::Mono);

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn bounce_stems_rejects_unsupported_formats_before_writing() {
    let dir = std::env::temp_dir().join(format!("sc-stems-unsupported-format-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir(&dir).unwrap();
    let stems = dir.join("stems");
    let mut e = Engine::default();
    e.execute("track.new", &json!({"count": 1, "name": "Tone", "format": "mono"})).unwrap();
    let result = e.execute("file.bounce_stems", &json!({"dir": stems, "format": "not-a-format", "start": 0, "end": 1}));
    let created_output = stems.exists();
    // Own this directory exclusively; remove any baseline output before the assertion can fail.
    std::fs::remove_dir_all(&dir).unwrap();
    let err = result.map(|_| ()).unwrap_err();
    assert!(err.to_string().contains("cannot write `not-a-format`"), "{err}");
    assert!(err.to_string().contains("supported: wav"), "{err}");
    assert!(!created_output, "an unsupported format must not create the output directory");
}

#[test]
fn bounce_stems_rejects_non_string_formats_before_writing() {
    let dir = std::env::temp_dir().join(format!("sc-stems-format-type-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir(&dir).unwrap();
    let mut e = Engine::default();
    e.execute("track.new", &json!({"count": 1, "name": "Tone", "format": "mono"})).unwrap();
    let results: Vec<_> = [json!(null), json!(123), json!(false), json!([]), json!({})]
        .into_iter()
        .enumerate()
        .map(|(index, format)| {
            let stems = dir.join(index.to_string());
            let result = e.execute("file.bounce_stems", &json!({"dir": stems, "format": format, "start": 0, "end": 1}));
            (result, stems.exists())
        })
        .collect();
    std::fs::remove_dir_all(&dir).unwrap();
    for (result, created_output) in results {
        let err = result.map(|_| ()).unwrap_err();
        assert!(err.to_string().contains("`format` must be a string"), "{err}");
        assert!(!created_output, "a non-string format must not create the output directory");
    }
}

#[test]
fn bounce_stems_accepts_explicit_wav_format() {
    let dir = std::env::temp_dir().join(format!("sc-stems-explicit-wav-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir(&dir).unwrap();
    let mut e = Engine::default();
    let wav = tone_wav(&dir, "tone.wav");
    e.execute("file.import_audio", &json!({"path": wav})).unwrap();
    let stems = dir.join("stems");
    let result = e.execute("file.bounce_stems", &json!({"dir": stems, "format": "wav", "start": 0, "end": 32, "dither": false})).unwrap();
    let files = result["files"].as_array().unwrap();
    assert_eq!(files.len(), 1);
    let path = std::path::Path::new(files[0].as_str().unwrap());
    assert_eq!(path.parent(), Some(stems.as_path()));
    assert_eq!(path.extension().and_then(|extension| extension.to_str()), Some("wav"));
    let (info, audio) = craft_audio::decode(&std::fs::read(path).unwrap(), None).unwrap();
    assert_eq!(info.container, craft_audio::Container::Wav);
    assert_eq!(audio.frames(), 32);
    assert_eq!(audio.channels.len(), e.session().main_format().channels());
    assert!(audio.channels.iter().flatten().any(|sample| sample.abs() > 0.01));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn split_mono_bounce_writes_isolated_left_and_right_files() {
    let dir = std::env::temp_dir().join(format!("sc-bounce-split-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let source = dir.join("stereo.wav");
    let audio = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.25; 4_800], vec![-0.5; 4_800]] };
    std::fs::write(&source, craft_audio::encode(&audio, &craft_audio::EncodeOptions::default()).unwrap()).unwrap();
    let mut e = Engine::default();
    e.execute("file.import_audio", &json!({"path": source})).unwrap();
    let target = dir.join("Mix.wav");
    let result = e
        .execute("file.bounce_mix", &json!({"path": target, "start": 0, "end": 4_800, "split_mono": true, "bit_depth": "32f", "dither": false}))
        .unwrap();
    let files = result["files"].as_array().unwrap();
    assert_eq!(files.len(), 2, "{result}");
    assert_eq!(files[0]["role"], "L");
    assert_eq!(files[1]["role"], "R");
    assert_eq!(files[0]["frames"], 4_800);
    assert_eq!(files[1]["frames"], 4_800);
    let left = craft_audio::decode(&std::fs::read(files[0]["path"].as_str().unwrap()).unwrap(), None).unwrap().1;
    let right = craft_audio::decode(&std::fs::read(files[1]["path"].as_str().unwrap()).unwrap(), None).unwrap().1;
    assert_eq!((left.channels.len(), right.channels.len()), (1, 1));
    assert_eq!(left.frames(), right.frames());
    let middle = left.frames() / 2;
    assert!((left.channels[0][middle] - 0.25).abs() < 1e-5, "{}", left.channels[0][middle]);
    assert!((right.channels[0][middle] + 0.5).abs() < 1e-5, "{}", right.channels[0][middle]);
    assert_ne!(files[0]["path"], files[1]["path"]);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn bounce_refuses_formats_it_cannot_write() {
    let mut e = Engine::default();
    let dir = std::env::temp_dir().join(format!("sc-bounce-ext-{}", std::process::id()));
    assert!(std::fs::create_dir_all(&dir).is_ok());
    for name in ["mix.ogg", "mix.xyz"] {
        let path = dir.join(name);
        let err = e.execute("file.bounce_mix", &json!({"path": path.to_string_lossy(), "start": 0, "end": 480})).map(|_| ()).unwrap_err();
        assert!(err.to_string().contains("supported: wav"), "{name}: {err}");
        assert!(!path.exists(), "{name} must not be written");
    }
    for name in ["mix.flac", "mix.mp3"] {
        let target = dir.join(name);
        assert!(e.execute("file.bounce_mix", &json!({"path": target, "start": 0, "end": 480})).is_ok());
        assert!(target.is_file(), "{name} must be written");
    }
    assert!(std::fs::remove_dir_all(&dir).is_ok());
}

#[test]
fn bounce_source_renders_the_named_bus() {
    let dir = std::env::temp_dir().join(format!("sc-bounce-source-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let wav = tone_wav(&dir, "tone.wav");
    let mut e = Engine::default();
    e.execute("file.import_audio", &json!({"path": wav})).unwrap();
    let stem = e.session_mut().add_bus("Stem", ChannelFormat::Stereo);
    e.session_mut().add_bus("Empty", ChannelFormat::Stereo);
    let track = e.session().tracks[0].id;
    {
        let tr = e.session_mut().track_mut(track).unwrap();
        let mut send = soundcraft_model::SendSlot::new(soundcraft_model::Route::Bus(stem));
        send.level_db = -12.0;
        tr.mixer.sends[0] = Some(send);
    }
    let bounce = |e: &mut Engine, name: &str, source: Option<&str>| {
        let path = dir.join(name);
        let mut params = json!({"path": path.to_string_lossy(), "start": 0, "end": 4800, "bit_depth": "32f", "dither": false});
        if let Some(source) = source {
            params["source"] = json!(source);
        }
        let value = e.execute("file.bounce_mix", &params).unwrap();
        let peak = value.get("peak_db").and_then(serde_json::Value::as_f64).unwrap_or(0.0);
        (std::fs::read(&path).unwrap(), peak)
    };
    let (main_bytes, main_peak) = bounce(&mut e, "main.wav", None);
    let (named_main, named_peak) = bounce(&mut e, "named-main.wav", Some("main"));
    let (stem_bytes, stem_peak) = bounce(&mut e, "stem.wav", Some("STEM"));
    let (empty_bytes, empty_peak) = bounce(&mut e, "empty.wav", Some("Empty"));
    assert_eq!(main_bytes, named_main);
    assert!((main_peak - named_peak).abs() < 1e-4, "{main_peak} vs {named_peak}");
    assert!(main_peak > -20.0, "{main_peak}");
    assert_ne!(stem_bytes, main_bytes);
    assert!(main_peak - stem_peak > 6.0 && main_peak - stem_peak < 18.0, "main {main_peak} stem {stem_peak}");
    assert_ne!(empty_bytes, main_bytes);
    assert!(empty_peak < -100.0, "{empty_peak}");
    let by_id = dir.join("stem-by-id.wav");
    e.execute("file.bounce_mix", &json!({"path": by_id, "source": stem.0, "start": 0, "end": 4800, "bit_depth": "32f", "dither": false})).unwrap();
    assert_eq!(std::fs::read(by_id).unwrap(), stem_bytes);
    let missing = dir.join("missing.wav");
    let err = e
        .execute("file.bounce_mix", &json!({"path": missing.to_string_lossy(), "source": "NoSuchBus", "start": 0, "end": 4800, "dither": false}))
        .unwrap_err();
    assert!(err.to_string().contains("unknown bus"), "{err}");
    let invalid = e.execute("file.bounce_mix", &json!({"path": missing, "source": u64::MAX, "start": 0, "end": 4800})).unwrap_err();
    assert!(invalid.to_string().contains("unknown bus ID"), "{invalid}");
    assert!(!missing.exists());
    assert!(std::fs::remove_dir_all(&dir).is_ok());
}

#[test]
fn bounce_frame_padding_preserves_an_exact_exclusive_end_at_fractional_rates() {
    let dir = crate::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Bounce-Frames").unwrap();
    let file = dir.join("Fractional.wav");
    let mut e = Engine::default();
    e.session_mut().frame_rate = soundcraft_time::FrameRate::Fps29_97Drop;
    // 48 kHz at 30000/1001 fps has sample boundaries 0, 1602, 3204, 4805 and so on.
    let result = e
        .execute("file.bounce_mix", &json!({"path": file, "start": 1650, "end": 3204, "pad_to_frame": true, "normalize": true, "dither": false}))
        .unwrap();
    assert_eq!(result["requested_range"], json!({"start": 1650, "end": 3204}));
    assert_eq!(result["delivery_range"], json!({"start": 1602, "end": 3204}));
    assert_eq!(result["padding"], json!({"before_samples": 48, "after_samples": 0}));
    let bytes = std::fs::read(&file).unwrap();
    let (_, audio) = craft_audio::decode(&bytes, Some("wav")).unwrap();
    assert_eq!(audio.frames(), 1602);
    assert_eq!(craft_audio::probe(&bytes, None).unwrap().bwf.unwrap().time_reference, 1602);
    std::fs::remove_dir_all(dir).unwrap();
}

fn remove_media(dir: &std::path::Path) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = entry.path();
        if p.is_dir() {
            remove_media(&p);
        } else if p.extension().is_some_and(|x| x != "scraft") {
            let _ = std::fs::remove_file(&p);
        }
    }
}

#[test]
fn session_open_reports_missing_media() {
    let mut e = crate::demo::demo_engine();
    let dir = std::env::temp_dir().join(format!("soundcraft-open-missing-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("Gone.scraft").to_string_lossy().into_owned();
    e.execute("session.save_as", &json!({"path": path})).unwrap();
    let mut ok = Engine::default();
    assert!(ok.execute("session.open", &json!({"path": path})).unwrap()["missing"].as_array().is_some_and(Vec::is_empty));
    remove_media(&dir);
    let mut r = Engine::default();
    let res = r.execute("session.open", &json!({"path": path})).unwrap();
    assert!(res["missing"].as_array().is_some_and(|m| !m.is_empty()), "{res}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn saving_a_session_without_audio_creates_its_folder() {
    let dir = std::env::temp_dir().join(format!("soundcraft-new-folder-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("Song").join("Song.scraft");
    Engine::default().execute("session.save_as", &json!({"path": path.to_string_lossy()})).unwrap();
    assert!(path.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn realtime_bounce_clocks_padded_audio_before_publication_and_validates_pass_options() {
    use std::time::{Duration, Instant};
    let dir = crate::autosave::create_unique_folder(&std::env::temp_dir(), "sc-realtime-bounce").unwrap();
    let path = dir.join("Clocked.wav");
    let (mut engine, _) = tone_engine();
    engine.session_mut().frame_rate = soundcraft_time::FrameRate::Fps25;
    engine.session_mut().timecode_start = 500;
    let protected = b"previous complete output";
    std::fs::write(&path, protected).unwrap();
    for options in [
        json!({"path":path,"realtime":"yes"}),
        json!({"path":path,"realtime":true,"normalize":true}),
        json!({"path":path,"realtime":true,"sources":[{"name":"Main","source":null}],"interleave_stems":true}),
    ] {
        assert!(engine.execute("file.bounce_mix", &options).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), protected);
    }
    let payload = json!({"path":path,"start":0,"end":900,"pad_to_frame":true,"realtime":true,"bit_depth":"32f"});
    let mut cancelled = crate::cmd::bounce_job(&engine, &payload).unwrap();
    assert!(cancelled.step(|| true).unwrap().is_none());
    assert_eq!(std::fs::read(&path).unwrap(), protected);
    drop(cancelled);
    assert_eq!(std::fs::read(&path).unwrap(), protected);

    let start = Instant::now();
    let report = engine.execute("file.bounce_mix", &payload).unwrap();
    assert!(start.elapsed() >= Duration::from_millis(40));
    assert_eq!(report["padding"], json!({"before_samples":500,"after_samples":520}));
    assert_eq!(report["frames"], 1920);
    let (_, pcm) = craft_audio::decode(&std::fs::read(path).unwrap(), Some("wav")).unwrap();
    for samples in pcm.channels {
        assert!(samples[..500].iter().all(|sample| *sample == 0.0));
        assert!(samples[500..1400].iter().any(|sample| sample.abs() > 0.01));
        assert!(samples[1400..1920].iter().all(|sample| *sample == 0.0));
    }
    std::fs::remove_dir_all(dir).unwrap();
}

fn tone_engine() -> (Engine, u64) {
    let mut e = Engine::default();
    e.execute("track.new", &json!({"count": 1, "name": "Tone", "format": "mono"})).unwrap();
    let track = e.session().tracks[0].id;
    let tone: Vec<f32> = (0..4_800).map(|i| (i as f32 * 0.05).sin() * 0.5).collect();
    let buf = AudioBuffer { sample_rate: 48_000, channels: vec![tone] };
    let src = crate::io::add_source(e.session_mut(), "tone", buf, None, soundcraft_model::FileFormat::Wav);
    let id = e.session_mut().new_clip_id();
    crate::edit::place_clip(e.session_mut(), track, soundcraft_model::Clip::audio(id, "tone", src, 0, 0, 4_800));
    e.session_mut().edit.selected_tracks = vec![track];
    (e, track.0)
}

#[test]
fn same_named_clips_export_as_separate_files() {
    let (mut e, track) = tone_engine();
    let first = e.session().tracks[0].clips()[0].id;
    let src = e.session().tracks[0].clips()[0].source().unwrap();
    let second = e.session_mut().new_clip_id();
    crate::edit::place_clip(e.session_mut(), soundcraft_model::TrackId(track), soundcraft_model::Clip::audio(second, "tone", src, 0, 10_000, 4_800));
    for id in [first, second] {
        e.session_mut().find_clip_mut(id).unwrap().name = "Take".into();
    }
    let dir = std::env::temp_dir().join(format!("sc-export-clips-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let n = e.execute("file.export_clips", &json!({"dir": dir.to_string_lossy(), "clips": [first.0, second.0]})).unwrap();
    assert_eq!(n["written"], 2);
    let mut wavs: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    wavs.sort();
    assert_eq!(wavs, vec!["Take-2.wav".to_string(), "Take.wav".to_string()]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn exports_the_selected_clips_and_refuses_an_empty_selection() {
    let mut e = crate::demo::demo_engine();
    let dir = std::env::temp_dir().join(format!("soundcraft-clips-{}", std::process::id()));
    let p = json!({"dir": dir.to_string_lossy()});
    e.execute("edit.select_none", &json!({})).unwrap();
    assert!(e.execute("file.export_clips", &p).is_err());
    e.execute("edit.select", &json!({"tracks": ["Kick"], "start": {"seconds": 10.0}, "end": {"seconds": 11.0}})).unwrap();
    let r = e.execute("file.export_clips", &p).unwrap();
    let files = std::fs::read_dir(&dir).map_or(0, Iterator::count);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(files >= 1 && r["written"] == files, "{r}, {files} files");
}

fn midi_engine() -> Engine {
    use soundcraft_midi::{CtrlEvent, CtrlKind, Note, Sequence};
    use soundcraft_model::{ChannelFormat, Clip, TrackKind};
    let mut s = Session::default();
    let keys = s.add_track(TrackKind::Midi, ChannelFormat::Mono, Some("Keys"));
    let drums = s.add_track(TrackKind::Midi, ChannelFormat::Mono, Some("Drums"));
    let _audio = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Room"));
    let mut keys_seq = Sequence::default();
    keys_seq.notes.push(Note { pitch: 60, velocity: 100, release_velocity: 64, muted: false, channel: 0, start: 0, length: 480 });
    keys_seq.ctrls.push(CtrlEvent { tick: 10, channel: 0, kind: CtrlKind::Cc(7), value: 90 });
    let mut drum_seq = Sequence::default();
    drum_seq.notes.push(Note { pitch: 36, velocity: 110, release_velocity: 64, muted: false, channel: 9, start: 0, length: 120 });
    drum_seq.ctrls.push(CtrlEvent { tick: 20, channel: 9, kind: CtrlKind::Cc(11), value: 40 });
    let a = s.new_clip_id();
    let b = s.new_clip_id();
    crate::edit::place_clip(&mut s, keys, Clip::midi(a, "Keys", 0, 48_000, keys_seq));
    crate::edit::place_clip(&mut s, drums, Clip::midi(b, "Drums", 0, 48_000, drum_seq));
    Engine::new(s)
}

fn cc_numbers(bytes: &[u8]) -> Vec<(String, u8, i32)> {
    let smf = soundcraft_midi::read_smf(bytes).unwrap();
    let mut out = Vec::new();
    for t in &smf.tracks {
        for c in &t.sequence.ctrls {
            if let soundcraft_midi::CtrlKind::Cc(n) = c.kind {
                out.push((t.name.clone(), n, c.value));
            }
        }
    }
    out
}

#[test]
fn midi_export_keeps_controllers_and_honours_tracks() {
    let mut e = midi_engine();
    let dir = std::env::temp_dir().join(format!("sc-midi-export-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let all = dir.join("all.mid");
    e.execute("file.export_midi", &json!({"path": all.to_string_lossy()})).unwrap();
    let ctrls = cc_numbers(&std::fs::read(&all).unwrap());
    assert!(ctrls.iter().any(|(n, cc, v)| n == "Keys" && *cc == 7 && *v == 90), "{ctrls:?}");
    assert!(ctrls.iter().any(|(n, cc, v)| n == "Drums" && *cc == 11 && *v == 40), "{ctrls:?}");
    assert!(ctrls.iter().all(|(n, _, _)| n != "Room"));

    let keys = dir.join("keys.mid");
    e.execute("file.export_midi", &json!({"path": keys.to_string_lossy(), "tracks": ["Keys"]})).unwrap();
    let ctrls = cc_numbers(&std::fs::read(&keys).unwrap());
    assert_eq!(ctrls.len(), 1, "{ctrls:?}");
    assert_eq!(ctrls[0].0, "Keys");

    let err = e.execute("file.export_midi", &json!({"path": dir.join("nope.mid").to_string_lossy(), "tracks": ["Room"]})).unwrap_err();
    assert!(err.to_string().contains("none of the requested tracks hold MIDI"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn import_surround_creates_a_matching_track() {
    let channels: Vec<Vec<f32>> = (0..6).map(|ch| vec![0.1 * (ch as f32 + 1.0); 32]).collect();
    let buf = AudioBuffer { sample_rate: 48_000, channels };
    let bytes = craft_audio::encode(&buf, &EncodeOptions::default()).unwrap();
    let mut e = Engine::default();
    let v = crate::io::import_audio_bytes(&mut e, "bed.wav", &bytes, None, None, 0).unwrap();
    assert_eq!(v["channels"], 6);
    assert_eq!(e.session().tracks.len(), 1);
    assert_eq!(e.session().tracks[0].format, ChannelFormat::Surround51);
    let src = e.session().sources[0].id;
    let audio = e.session().pool.get(src).unwrap();
    assert_eq!(audio.buffer.channels.len(), 6);
    assert!((audio.buffer.channels[5][0] - 0.6).abs() < 1e-3);

    let mut e = Engine::default();
    e.execute("track.new", &json!({"name": "Bed", "format": "5.1"})).unwrap();
    let id = e.session().tracks[0].id;
    crate::io::import_audio_bytes(&mut e, "bed.wav", &bytes, None, Some(id), 0).unwrap();
    assert_eq!(e.session().tracks.len(), 1);
    assert_eq!(e.session().tracks[0].format, ChannelFormat::Surround51);
    assert_eq!(e.session().tracks[0].clips().len(), 1);
}

#[test]
fn repeated_consolidate_keeps_distinct_audio_files() {
    let (mut e, track) = tone_engine();
    e.execute("edit.consolidate", &json!({"track": track, "start": 0, "end": 4800})).unwrap();
    let cid = e.session().tracks[0].clips()[0].id;
    e.execute("clip.gain", &json!({"clip": cid.0, "db": -24.0})).unwrap();
    e.execute("edit.consolidate", &json!({"track": track, "start": 0, "end": 4800})).unwrap();
    let consolidated: Vec<_> = e.session().sources.iter().filter(|s| s.name.contains("consolidated")).map(|s| s.path.clone()).collect();
    assert_eq!(consolidated.len(), 2, "{consolidated:?}");
    assert_ne!(consolidated[0], consolidated[1]);

    let dir = std::env::temp_dir().join(format!("sc-consolidate-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("Tone.scraft");
    e.execute("session.save_as", &json!({"path": path.to_string_lossy()})).unwrap();
    let mut opened = Engine::default();
    opened.execute("session.open", &json!({"path": path.to_string_lossy()})).unwrap();
    let files: Vec<_> = opened.session().sources.iter().filter(|s| s.name.contains("consolidated")).map(|s| dir.join(&s.path)).collect();
    assert_eq!(files.len(), 2, "{:?}", opened.session().sources);
    let a = std::fs::read(&files[0]).unwrap();
    let b = std::fs::read(&files[1]).unwrap();
    assert_ne!(a, b, "the second consolidation replaced the first file");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn synchronized_writer_protection_gives_a_second_client_a_separate_copy_and_releases_on_close() {
    let root = crate::autosave::create_unique_folder(&std::env::temp_dir(), "sc-writer-fixture").unwrap();
    let path = root.join("Original/Shared.scraft");
    let copy = root.join("Separate/Shared copy.scraft");
    let marker = path.with_file_name("Shared.scraft.soundcraft-writer");
    let (mut owner, _) = tone_engine();
    owner.execute("session.save_as", &json!({"path": path})).unwrap();
    assert!(!marker.exists());
    let protected = owner.execute("session.open", &json!({"path": path, "writer_protection": true})).unwrap();
    assert_eq!(protected["writer_access"], "protected");
    assert!(marker.is_file());

    let mut second = Engine::default();
    // A normal Open, including Open Recent, still respects a previously claimed marker.
    let opened = second.execute("session.open", &json!({"path": path})).unwrap();
    assert_eq!(opened["writer_access"], "separate_copy_required");
    assert_eq!(opened["missing"], json!([]));
    assert!(second.path.is_none());
    assert!(second.session().folder.is_none());
    let sample = |engine: &Engine| engine.session().pool.get(engine.session().sources[0].id).unwrap().buffer.channels[0][32];
    assert_eq!(sample(&owner), sample(&second));
    let unchanged = std::fs::read(&path).unwrap();
    second.session_mut().tracks[0].name = "Independent edits".into();
    for command in ["session.save", "session.save_as", "session.save_copy", "session.save_template"] {
        assert!(second.execute(command, &json!({"path": path, "replace": true})).is_err(), "{command} overwrote the first client's session");
    }
    let mut unrelated = Engine::default();
    assert!(unrelated.execute("session.save_as", &json!({"path": path, "replace": true})).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), unchanged);
    second.execute("session.save_as", &json!({"path": copy})).unwrap();
    let mut checked_copy = Engine::default();
    checked_copy.execute("session.open", &json!({"path": copy})).unwrap();
    assert_eq!(checked_copy.session().tracks[0].name, "Independent edits");
    assert_eq!(sample(&checked_copy), sample(&owner));

    owner.session_mut().tracks[0].name = "Saved by first client".into();
    owner.execute("session.save", &json!({})).unwrap();
    let owned_marker = std::fs::read(&marker).unwrap();
    owner.execute("session.revert", &json!({})).unwrap();
    assert_eq!(std::fs::read(&marker).unwrap(), owned_marker);
    assert_eq!(owner.session().tracks[0].name, "Saved by first client");
    owner.execute("session.close", &json!({})).unwrap();
    assert!(!marker.exists());

    let reopened = second.execute("session.open", &json!({"path": path, "writer_protection": true})).unwrap();
    assert_eq!(reopened["writer_access"], "protected");
    assert_eq!(second.session().tracks[0].name, "Saved by first client");
    second.session_mut().tracks[0].name = "Saved by second client".into();
    second.execute("session.save", &json!({})).unwrap();
    drop(second);
    assert!(!marker.exists());
    let opened = unrelated.execute("session.open", &json!({"path": path})).unwrap();
    assert!(opened["writer_access"].is_null());
    assert_eq!(unrelated.session().tracks[0].name, "Saved by second client");
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn close_removes_only_the_application_owned_empty_support_folder_when_asked() {
    let (mut e, _) = tone_engine();
    let dir = std::env::temp_dir().join(format!("sc-close-cleanup-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("Cleanup.scraft");
    e.execute("session.save_as", &json!({"path": path.to_string_lossy()})).unwrap();
    let audio = dir.join("Audio Files");
    assert!(dir.join(crate::io::SESSION_FOLDER_MARKER).is_file(), "saving records the folder it made");
    for entry in std::fs::read_dir(&audio).unwrap() {
        std::fs::remove_file(entry.unwrap().path()).unwrap();
    }
    let preexisting = dir.join("Preexisting");
    std::fs::create_dir(&preexisting).unwrap();
    let nonempty = dir.join("Nonempty");
    std::fs::create_dir(&nonempty).unwrap();
    std::fs::write(nonempty.join("keep.txt"), b"keep").unwrap();
    let user_audio = dir.join("Audio Files (copy)");
    std::fs::create_dir(&user_audio).unwrap();

    e.execute("session.close", &json!({})).unwrap();
    assert!(audio.is_dir(), "retain is the default");
    let mut retain = Engine::default();
    retain.execute("session.open", &json!({"path": path.to_string_lossy()})).unwrap();
    retain.execute("options.cleanup_empty_support_folders", &json!({"value": true})).unwrap();
    retain.execute("session.close", &json!({})).unwrap();
    assert!(!audio.exists(), "the application-owned empty folder is removed");
    assert!(preexisting.is_dir(), "a user folder is untouched");
    assert!(nonempty.join("keep.txt").is_file(), "a nonempty folder is untouched");
    assert!(user_audio.is_dir(), "an unmarked support-named folder is untouched");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn save_copy_packages_selected_presets_and_installs_them_into_a_clean_profile() {
    let (mut e, _) = tone_engine();
    let dir = std::env::temp_dir().join(format!("sc-preset-copy-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let profile = dir.join("profile/EQ");
    let clean = dir.join("clean");
    std::fs::create_dir_all(&profile).unwrap();
    let preset = profile.join("Vocal.json");
    std::fs::write(&preset, b"{\"gain\":-3}").unwrap();
    let copy = dir.join("Copy.scraft");
    let response = e.execute("session.save_copy", &json!({"path": copy.to_string_lossy(), "preset_files": [preset]})).unwrap();
    assert!(Path::new(response["preset_bundle"].as_str().unwrap()).join("Vocal.json").is_file());
    e.execute("session.install_copy_presets", &json!({"copy": copy.to_string_lossy(), "destination": clean.to_string_lossy()})).unwrap();
    assert_eq!(std::fs::read(clean.join("Vocal.json")).unwrap(), b"{\"gain\":-3}");
    assert_eq!(std::fs::read(&preset).unwrap(), b"{\"gain\":-3}", "the original profile is untouched");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cloud_backup_copies_the_project_and_media_then_disable_leaves_the_local_copy() {
    let (mut e, _) = tone_engine();
    let dir = std::env::temp_dir().join(format!("sc-cloud-backup-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let project = dir.join("Local");
    std::fs::create_dir_all(&project).unwrap();
    let path = project.join("Local.scraft");
    e.execute("session.save_as", &json!({"path": path.to_string_lossy()})).unwrap();
    let root = dir.join("sync");
    let status = e.execute("session.cloud_backup", &json!({"root": root.to_string_lossy()})).unwrap();
    assert_eq!(status["enabled"], false);
    let enabled = e.execute("session.cloud_backup", &json!({"root": root.to_string_lossy(), "enabled": true})).unwrap();
    assert_eq!(enabled["enabled"], true);
    assert!(root.join("Local/Local.scraft").is_file(), "the project is backed up");
    assert!(root.join("Local/Audio Files").is_dir(), "media is backed up");

    let disabled = e.execute("session.cloud_backup", &json!({"root": root.to_string_lossy(), "enabled": false})).unwrap();
    assert_eq!(disabled["enabled"], false);
    assert!(!root.join("Local").exists(), "remote backup is removed");
    assert!(path.is_file(), "the local project stays");
    assert!(e.session().tracks[0].clips().len() == 1, "local edits stay accessible");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn safe_mode_open_disables_plugin_instances_and_normal_open_restores_them() {
    let (mut e, _) = tone_engine();
    let track = e.session().tracks[0].id;
    e.execute("mix.insert", &json!({"track": track, "slot": 0, "plugin": "gain"})).unwrap();
    let dir = std::env::temp_dir().join(format!("sc-safe-mode-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("Safe.scraft");
    e.execute("session.save_as", &json!({"path": path.to_string_lossy()})).unwrap();

    let mut safe = Engine::default();
    let opened = safe.execute("session.open", &json!({"path": path.to_string_lossy(), "safe_mode": true})).unwrap();
    assert_eq!(opened["safe_mode"], true);
    assert_eq!(opened["plugins_disabled"], 1);
    assert!(safe.session().tracks[0].mixer.inserts[0].as_ref().is_some_and(|insert| !insert.active));
    assert_eq!(safe.session().tracks[0].clips().len(), 1, "audio stays in the edit");

    let mut normal = Engine::default();
    normal.execute("session.open", &json!({"path": path.to_string_lossy()})).unwrap();
    assert!(normal.session().tracks[0].mixer.inserts[0].as_ref().is_some_and(|insert| insert.active));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn save_copy_attaches_the_current_sketch_only_when_requested() {
    let (mut e, _) = tone_engine();
    let dir = std::env::temp_dir().join(format!("sc-sketch-copy-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    e.execute("scene.new", &json!({"name":"Copy Sketch","tracks":["A"],"scenes":["Scene 1"]})).unwrap();

    let attached = dir.join("Attached.scraft");
    e.execute("session.save_copy", &json!({"path": attached.to_string_lossy(), "include_sketch": true})).unwrap();
    assert!(attached.with_extension(crate::scene_sketch::EXTENSION).exists());
    assert!(!e.session().edit.flag(crate::scene_sketch::ATTACHED_FLAG), "the open session is unchanged");
    let mut opened = Engine::default();
    opened.execute("session.open", &json!({"path": attached.to_string_lossy()})).unwrap();
    assert_eq!(opened.sketch.as_ref().map(|sketch| sketch.name.as_str()), Some("Copy Sketch"));
    assert!(opened.sketch_path.as_deref().is_some_and(|path| path.ends_with("Attached.scsketch")));

    let plain = dir.join("Plain.scraft");
    e.execute("session.save_copy", &json!({"path": plain.to_string_lossy()})).unwrap();
    assert!(!plain.with_extension(crate::scene_sketch::EXTENSION).exists());
    let mut without = Engine::default();
    without.execute("session.open", &json!({"path": plain.to_string_lossy()})).unwrap();
    assert!(without.sketch.is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn save_copy_leaves_the_open_session_alone() {
    let (mut e, _) = tone_engine();
    let dir = std::env::temp_dir().join(format!("sc-save-copy-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let original = dir.join("Original.scraft");
    e.execute("session.save_as", &json!({"path": original.to_string_lossy()})).unwrap();
    e.execute("track.new", &json!({"count": 1, "name": "Extra", "format": "mono"})).unwrap();
    assert!(e.is_dirty());
    let copy_dir = dir.join("copy");
    std::fs::create_dir_all(&copy_dir).unwrap();
    let copy = copy_dir.join("Copy.scraft");
    e.execute("session.save_copy", &json!({"path": copy.to_string_lossy()})).unwrap();
    assert_eq!(e.path.as_deref(), Some(original.to_string_lossy().as_ref()));
    assert_eq!(e.session().name, "Original");
    assert!(e.is_dirty());
    assert_eq!(e.session().tracks.len(), 2);

    let mut from_original = Engine::default();
    from_original.execute("session.open", &json!({"path": original.to_string_lossy()})).unwrap();
    assert_eq!(from_original.session().tracks.len(), 1);
    let mut from_copy = Engine::default();
    from_copy.execute("session.open", &json!({"path": copy.to_string_lossy()})).unwrap();
    assert_eq!(from_copy.session().tracks.len(), 2);
    assert!(from_copy.session().track_by_name("Extra").is_some());
    let _ = std::fs::remove_dir_all(&dir);
}
