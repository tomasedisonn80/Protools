use super::*;
use soundcraft_engine::io::{Recording, Take};
use soundcraft_playback::record::{Recorder, RoutedInput, TakeFiles};

pub(crate) struct TrackPunch {
    pub(crate) recorder: Recorder,
    pub(crate) requested_start: Samples,
    take: Take,
    announced_start: bool,
}

impl TrackPunch {
    pub(crate) fn recovery_plan(&self) -> Recording {
        Recording {
            start: self.recorder.routed_start().unwrap_or(self.requested_start),
            pass: None,
            punch: None,
            rate: self.recorder.sample_rate,
            takes: vec![self.take.clone()],
            regions: Vec::new(),
        }
    }
}

impl SoundApp {
    pub(crate) fn use_track_punch_controls(&self) -> bool {
        !self.track_punches.is_empty() || (self.is_playing() && self.engine.session().edit.record_mode == "trackpunch")
    }

    pub(super) fn apply_track_punches(&mut self, tracks: Vec<TrackId>, value: Option<bool>) {
        if !self.use_track_punch_controls()
            || self.play_loop.is_some()
            || self.online_timecode_source().is_some()
            || self.deck_rehearsal
            || (self.engine.transport.recording && self.track_punches.is_empty())
            || self.player.as_ref().is_none_or(|player| player.speed() != 1.0)
        {
            self.ui.status = crate::localization::text("Track punch needs local linear playback at normal speed.").into();
            return;
        }
        for track in tracks {
            let open = self.track_punches.contains_key(&track);
            match (open, value.unwrap_or(!open)) {
                (true, false) => self.finish_track_punch(track),
                (false, true) => {
                    if let Err(error) = self.begin_track_punch(track) {
                        self.ui.status = crate::localized_format!("Cannot punch this track: {error}", error = error);
                    }
                }
                _ => {}
            }
        }
    }

    fn begin_track_punch(&mut self, track: TrackId) -> Result<(), String> {
        if self.track_punches.len() >= soundcraft_playback::MAX_TRACK_PUNCHES {
            return Err(crate::localization::text("Too many active track punches.").into());
        }
        let session = self.engine.session();
        let target = session.track(track).ok_or_else(|| crate::localization::text("The track no longer exists.").to_string())?;
        let eligible = session.edit.flag(&format!("mix.trackpunch_eligible.{}", track.0));
        if !eligible {
            return Err(crate::localization::text("Prepare this track for TrackPunch before punching it.").into());
        }
        let needs_arm = !target.mixer.record_arm;
        let bus_input = matches!(target.mixer.input, soundcraft_model::Route::Bus(_));
        let split_mono = soundcraft_model::recording::split_mono(session) && target.channels() > 1;
        let rate = session.sample_rate.hz();
        if !bus_input {
            self.ensure_input();
            if self.recorder.is_none() {
                return Err(crate::localization::text("No audio input device.").into());
            }
        }
        let unsaved = self.engine.path.is_none();
        let folder = if let Some(root) = &self.autosave_dir {
            root.join(soundcraft_engine::io::sanitize_name(&self.engine.session().name))
        } else if unsaved {
            self.fallback_take_dir()?
        } else {
            PathBuf::new()
        };
        if needs_arm {
            self.engine.session_mut().track_mut(track).unwrap().mixer.record_arm = true;
        }
        let prepared = (|| {
            let input_channels = self.recorder.as_ref().map_or(0, |input| input.channels);
            let plan = soundcraft_engine::io::plan_track_punch(&self.engine, track, &folder, input_channels).map_err(|error| error.to_string())?;
            plan.prepare_default_folder(unsaved).map_err(|error| error.to_string())?;
            Ok::<_, String>(plan)
        })();
        if prepared.is_err() && needs_arm {
            self.engine.session_mut().track_mut(track).unwrap().mixer.record_arm = false;
        }
        let mut plan = prepared?;
        let Some((_, indices, path)) = plan.takes.pop() else {
            if needs_arm {
                self.engine.session_mut().track_mut(track).unwrap().mixer.record_arm = false;
            }
            return Err(crate::localization::text("The track has no recording input.").into());
        };
        let channels = indices.len();
        let inputs = if let Some(&bus) = plan.bus_inputs.get(&track) {
            (0..channels).map(|channel| RoutedInput::Bus(bus, channel)).collect()
        } else {
            indices.into_iter().map(RoutedInput::Device).collect()
        };
        let Some(player) = self.player.as_ref() else {
            if needs_arm {
                self.engine.session_mut().track_mut(track).unwrap().mixer.record_arm = false;
            }
            return Err(crate::localization::text("No audio output engine.").into());
        };
        if let Some(input) = &self.recorder {
            player.set_input(std::sync::Arc::clone(&input.monitor));
        }
        let mut recorder = player.track_punch_recorder(track, rate, inputs);
        let files = TakeFiles { samples: soundcraft_engine::io::take_file_samples(rate, rate), part: soundcraft_engine::io::take_part };
        if let Err(error) = recorder.arm_in_existing_folders(vec![(track, (0..channels).collect(), path.clone())], files, split_mono) {
            player.clear_track_punch(track);
            if needs_arm {
                self.engine.session_mut().track_mut(track).unwrap().mixer.record_arm = false;
            }
            return Err(error);
        }
        let take = Take { track, path, channels, split_mono };
        let requested_start = self.position();
        self.track_punches.insert(track, TrackPunch { recorder, requested_start, take, announced_start: false });
        self.engine.transport.recording = true;
        self.ui.status = crate::localization::text("Track punch recording").into();
        if let Some(root) = self.autosave_dir.clone() {
            self.queue_autosave(root);
        }
        Ok(())
    }

    fn finish_track_punch(&mut self, track: TrackId) {
        let Some(mut punch) = self.track_punches.remove(&track) else { return };
        if let Some(player) = &self.player {
            player.clear_track_punch(track);
        }
        let (paths, problem) = punch.recorder.finish();
        if punch.recorder.routed_start().is_some() {
            let plan = punch.recovery_plan();
            let clips = soundcraft_engine::io::place_recording(&mut self.engine, &plan, paths);
            self.refresh_playback_monitor();
            if !clips.is_empty() {
                self.ui.status = crate::localization::text("Placed the track punch take.").into();
            }
        }
        self.engine.transport.recording = !self.track_punches.is_empty();
        if let Some(problem) = problem {
            self.ui.status = crate::localized_format!("Track punch: {problem}", problem = problem);
        }
        if let Some(root) = self.autosave_dir.clone() {
            self.queue_autosave(root);
        }
    }

    pub(super) fn finish_track_punches(&mut self) {
        while let Some(&track) = self.track_punches.keys().next() {
            self.finish_track_punch(track);
        }
    }

    pub(super) fn cancel_track_punches(&mut self) {
        if let Some(player) = &self.player {
            for &track in self.track_punches.keys() {
                player.clear_track_punch(track);
            }
        }
        self.track_punches.clear();
    }

    pub(super) fn confirm_track_punch_starts(&mut self) {
        let mut started = false;
        for punch in self.track_punches.values_mut() {
            if !punch.announced_start && punch.recorder.routed_start().is_some() {
                punch.announced_start = true;
                started = true;
            }
        }
        if started && let Some(root) = self.autosave_dir.clone() {
            self.queue_autosave(root);
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use soundcraft_playback::Player;

    struct Fixture(PathBuf);

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn two_rolling_track_punches_write_only_their_own_callback_intervals() {
        let root = Fixture(soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-TrackPunch").unwrap());
        let mut app = SoundApp::new(crate::Engine::default(), None, crate::Services::default());
        app.run("session.new", json!({"name":"Rolling punches","location":root.0})).unwrap();
        app.handle_transport(0.0);
        let add = |app: &mut SoundApp, name, input| {
            let id = TrackId(app.run("track.new", json!({"name":name,"format":"mono"})).unwrap()["tracks"][0].as_u64().unwrap());
            app.run("track.input", json!({"track":id,"input":input})).unwrap();
            id
        };
        let a = add(&mut app, "First", "In 1");
        let b = add(&mut app, "Second", "In 2");
        let other = add(&mut app, "Unpunched", "In 1");
        for track in [a, b] {
            app.run("mix.trackpunch_eligible", json!({"track": track, "value": true})).unwrap();
        }
        app.run("mix.record_arm", json!({"track": a})).unwrap();
        assert!(!app.engine.session().track(b).unwrap().mixer.record_arm, "B is eligible but not armed yet");
        let bed = root.0.join("Original playback.wav");
        let mut wave = craft_audio::wav_float_header(48_000, 1, 12_000).unwrap();
        wave.extend((0..12_000).flat_map(|i| (0.15 * (i as f32 * 0.045).sin()).to_le_bytes()));
        std::fs::write(&bed, wave).unwrap();
        app.run("file.import_audio", json!({"path":bed,"at":9_500})).unwrap();
        let undo_before = app.engine.undo_history().len();
        let (player, mut callback) = Player::callback_fixture(app.engine.session_arc());
        let (reference, mut play_only) = Player::callback_fixture(app.engine.session_arc());
        let (recorder, mut input) = Recorder::callback_fixture(48_000, 2);
        player.set_input(std::sync::Arc::clone(&recorder.monitor));
        app.player = Some(player);
        app.recorder = Some(recorder);
        app.run("options.trackpunch", json!({"value":true})).unwrap();
        app.run("transport.play", json!({"from":10_000})).unwrap();
        app.handle_transport(0.0);
        reference.play(10_000, None, None);
        // Original stereo device signal. Each block has a distinct level on both channels.
        input(&[0.0; 2]);
        let mut render = |app: &mut SoundApp, level: f32| {
            input(&[level, -level].repeat(512));
            let mut actual = [0.0; 1_024];
            let mut baseline = [0.0; 1_024];
            callback(&mut actual);
            play_only(&mut baseline);
            assert!(baseline.iter().any(|sample| sample.abs() > 0.05));
            assert_eq!(actual, baseline, "recording must preserve the continuing playback mix");
            app.handle_transport(0.0);
            assert!(app.is_playing());
        };
        render(&mut app, 0.125);
        let start_a = app.position();
        app.run("transport.track_punch", json!({"track": other})).unwrap();
        app.handle_transport(0.0);
        assert!(!app.engine.transport.recording, "an unprepared track cannot enter TrackPunch");
        assert!(app.ui.status.contains("Prepare this track for TrackPunch"), "the refusal names the missing preparation: {}", app.ui.status);
        let punch = |app: &mut SoundApp, track| {
            app.run("transport.track_punch", json!({"track":track})).unwrap();
            app.handle_transport(0.0);
            assert!(app.is_playing());
        };
        punch(&mut app, a);
        assert!(app.engine.session().track(b).unwrap().mixer.record_arm == false, "opening A does not arm B ahead of time");
        render(&mut app, 0.20);
        render(&mut app, 0.25);
        let start_b = app.position();
        punch(&mut app, b);
        render(&mut app, 0.30);
        render(&mut app, 0.35);
        let end_b = app.position();
        punch(&mut app, b);
        assert!(app.engine.transport.recording);
        assert!(app.engine.session().track(a).unwrap().clips().is_empty());
        render(&mut app, 0.40);
        render(&mut app, 0.45);
        let end_a = app.position();
        punch(&mut app, a);
        assert!(!app.engine.transport.recording);
        render(&mut app, 0.50);
        assert!(app.position() > end_a);

        let s = app.engine.session();
        let intervals: [(TrackId, Samples, Samples, &[f32]); 2] =
            [(a, start_a, end_a, &[0.20, 0.25, 0.30, 0.35, 0.40, 0.45]), (b, start_b, end_b, &[-0.30, -0.35])];
        for (track, start, end, expected) in intervals {
            let [clip] = s.track(track).unwrap().clips() else { panic!("expected one take for {track:?}") };
            assert_eq!((clip.start, clip.end()), (start, end));
            let source = s.source(clip.source().unwrap()).unwrap();
            let (_, decoded) = craft_audio::decode(&std::fs::read(&source.path).unwrap(), None).unwrap();
            assert_eq!(decoded.channels[0].len() as i64, end - start);
            // Input interpolation keeps a look-ahead frame at the callback boundary.
            for (block, &level) in decoded.channels[0].chunks_exact(512).zip(expected) {
                assert!(block[4..508].iter().all(|sample| (sample - level).abs() < 1e-6));
            }
        }
        assert!(s.track(other).unwrap().clips().is_empty());
        assert_eq!(app.engine.undo_history().len(), undo_before + 2);
        app.run("edit.undo", json!({})).unwrap();
        assert!(app.engine.session().track(a).unwrap().clips().is_empty());
        assert_eq!(app.engine.session().track(b).unwrap().clips().len(), 1);
        app.run("edit.undo", json!({})).unwrap();
        assert!(app.engine.session().track(b).unwrap().clips().is_empty());
        assert!(app.is_playing());
    }
}
