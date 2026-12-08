use super::*;

/// A stream that builds; `starts` says whether the device lets it play (it can refuse after a
/// reconnect).
struct Fake {
    starts: bool,
}

impl cpal::traits::StreamTrait for Fake {
    /// Play reports the device's refusal when `starts` is false.
    fn play(&self) -> Result<(), cpal::Error> {
        if self.starts { Ok(()) } else { Err(cpal::Error::new(cpal::ErrorKind::DeviceNotAvailable)) }
    }
    /// Pause always succeeds on the fake stream.
    fn pause(&self) -> Result<(), cpal::Error> {
        Ok(())
    }
    /// The fake stream reports 0 frames, which says nothing about a buffer (see
    /// `a_stream_that_reports_no_buffer_size_has_no_running_buffer`).
    fn buffer_size(&self) -> Result<cpal::FrameCount, cpal::Error> {
        Ok(0)
    }
    /// The fake stream has no usable clock; these tests do not read it.
    fn now(&self) -> cpal::StreamInstant {
        cpal::StreamInstant::from_nanos(0)
    }
}

#[test]
fn a_stream_that_reports_no_buffer_size_has_no_running_buffer() {
    // The fake reports 0 frames, which says nothing about the device.
    assert_eq!(stream::running_buffer(&Fake { starts: true }), None);
}

#[test]
fn a_stream_that_will_not_start_is_reported_as_failed() {
    assert!(!start_stream(&Fake { starts: false }));
    assert!(start_stream(&Fake { starts: true }));
}

#[test]
fn the_first_config_that_starts_wins_and_later_ones_are_not_tried() {
    let mut tried = Vec::new();
    let won = first_started(
        [1u32, 2, 3],
        |&n| {
            tried.push(n);
            Ok::<_, String>(Fake { starts: n != 1 })
        },
        start_stream,
    );
    assert_eq!(won.map(|(n, _)| n), Some(2));
    assert_eq!(tried, vec![1, 2]);
}

#[test]
fn a_config_that_fails_to_build_falls_through_to_the_next() {
    let won = first_started([1u32, 2], |&n| if n == 1 { Err("no such buffer size".to_string()) } else { Ok(Fake { starts: true }) }, start_stream);
    assert_eq!(won.map(|(n, _)| n), Some(2));
}

/// Build a cpal configuration range for tests with a 64..1024-frame buffer.
fn range(channels: u16, min: u32, max: u32, format: cpal::SampleFormat) -> cpal::SupportedStreamConfigRange {
    cpal::SupportedStreamConfigRange::new(channels, min, max, cpal::SupportedBufferSize::Range { min: 64, max: 1024 }, format)
}

/// Rates are tried in order, so a stale configured rate falls through to the session rate; when no requested rate
/// is offered the caller uses the device default and resamples.
#[test]
fn output_config_uses_the_first_requested_rate_the_device_offers() {
    let configs = [
        range(2, 44_100, 48_000, cpal::SampleFormat::I16),
        range(2, 44_100, 96_000, cpal::SampleFormat::F32),
        range(8, 44_100, 96_000, cpal::SampleFormat::F32),
    ];
    let (config, buffers, format) = pick_output_config(&configs, &[96_000, 48_000], 8).unwrap();
    assert_eq!((config.sample_rate, config.channels, config.buffer_size), (96_000, 8, cpal::BufferSize::Default));
    assert_eq!(format, cpal::SampleFormat::F32);
    assert_eq!(buffers, cpal::SupportedBufferSize::Range { min: 64, max: 1024 });
    // 192 kHz is not offered: the session's 48 kHz is tried next.
    let (config, _, format) = pick_output_config(&configs, &[192_000, 48_000], 8).unwrap();
    assert_eq!((config.sample_rate, config.channels, format), (48_000, 8, cpal::SampleFormat::F32));
    // No requested rate is offered: the caller uses the device's default config and resamples.
    assert!(pick_output_config(&configs, &[192_000], 8).is_none());
}

/// At a supported rate, a preferred sample format wins over more channels; output stays between stereo and the
/// requested channel cap, and mono-only or wider devices take the default path.
#[test]
fn output_config_prefers_format_over_channels_and_needs_stereo_within_the_cap() {
    let configs = [range(8, 44_100, 48_000, cpal::SampleFormat::I16), range(2, 44_100, 48_000, cpal::SampleFormat::F32)];
    let (config, _, format) = pick_output_config(&configs, &[48_000], 8).unwrap();
    assert_eq!((config.channels, format), (2, cpal::SampleFormat::F32), "a preferred format wins over more channels");
    let (config, _, _) = pick_output_config(&configs, &[48_000], 2).unwrap();
    assert_eq!(config.channels, 2, "the channel cap applies");
    let mono = [range(1, 44_100, 48_000, cpal::SampleFormat::F32)];
    assert!(pick_output_config(&mono, &[48_000], 8).is_none(), "a mono-only device takes the default config path");
    let surround = [range(6, 44_100, 48_000, cpal::SampleFormat::F32)];
    assert!(pick_output_config(&surround, &[48_000], 2).is_none(), "a wider device is not narrowed here");
    assert_eq!(pick_output_config(&surround, &[48_000], 6).map(|(c, _, _)| c.channels), Some(6));
}

#[test]
fn configured_cue_pairs_get_the_smallest_device_layout_that_fits_them() {
    use crate::stream::pick_output_with_paths;
    let configs = [
        range(2, 44_100, 96_000, cpal::SampleFormat::F32),
        range(8, 44_100, 96_000, cpal::SampleFormat::F32),
        range(4, 44_100, 48_000, cpal::SampleFormat::I16),
        range(4, 44_100, 48_000, cpal::SampleFormat::F32),
    ];
    let (config, _, format) = pick_output_with_paths(&configs, &[48_000], 4).unwrap();
    assert_eq!((config.channels, config.sample_rate, format), (4, 48_000, cpal::SampleFormat::F32));
    let (config, _, _) = pick_output_with_paths(&configs, &[96_000, 48_000], 4).unwrap();
    assert_eq!((config.channels, config.sample_rate), (8, 96_000));
    assert!(pick_output_with_paths(&configs, &[48_000], 10).is_none());
}

#[test]
fn no_config_that_starts_yields_none_so_the_caller_falls_back_to_a_silent_clock() {
    let mut tried = 0;
    let won = first_started(
        [1u32, 2],
        |_| {
            tried += 1;
            Ok::<_, String>(Fake { starts: false })
        },
        start_stream,
    );
    assert!(won.is_none());
    assert_eq!(tried, 2);
}

#[test]
fn reusable_meter_snapshot_updates_and_drops_stale_tracks() {
    let keep = TrackId(1);
    let stale = TrackId(2);
    let mut source = MeterSnapshot::default();
    source.tracks.insert(keep, StripMeter { peak: [0.5, 0.25], peaks: vec![0.5, 0.25], gain_reduction_db: 3.0, ..StripMeter::default() });
    source.main.peaks = vec![0.75, 0.5];
    let mut out = MeterSnapshot::default();
    out.tracks.insert(stale, StripMeter::default());
    copy_meter_snapshot(&source, &mut out);
    assert_eq!(out.tracks.len(), 1);
    assert_eq!(out.tracks[&keep], source.tracks[&keep]);
    assert_eq!(out.main, source.main);
}

#[test]
fn meter_snapshot_tracks_saturation_for_the_latest_block() {
    let quiet = TrackId(1);
    let loud = TrackId(2);
    let mut tracks = HashMap::new();
    tracks.insert(quiet, StripMeter { console_activity: Some(0.125), ..StripMeter::default() });
    tracks.insert(loud, StripMeter { console_activity: Some(0.5), ..StripMeter::default() });
    let mut master = StripMeter { console_activity: Some(0.5), ..StripMeter::default() };
    let mut accumulator = MeterSnapshot::default();
    accumulator.accumulate(&master, &tracks);

    // Bypassing a previously louder track drops its reading even between UI polls.
    tracks.get_mut(&loud).unwrap().console_activity = None;
    master.console_activity = Some(0.125);
    accumulator.accumulate(&master, &tracks);
    let mut snapshot = MeterSnapshot::default();
    copy_meter_snapshot(&accumulator, &mut snapshot);
    assert_eq!(snapshot.tracks[&quiet].console_activity, Some(0.125));
    assert_eq!(snapshot.tracks[&loud].console_activity, None);
    assert_eq!(snapshot.main.console_activity, Some(0.125));
    snapshot.clear_levels();
    assert_eq!(snapshot.tracks[&quiet].console_activity, None);
    assert_eq!(snapshot.main.console_activity, None);
}

/// A mono track playing a quiet signal with one short spike in the block starting at
/// `spike_at`, and an audio thread ready to play it.
fn spike_session(spike_at: usize, amplitude: f32) -> (Arc<Shared>, AudioState, std::sync::mpsc::Sender<Cmd>, TrackId) {
    use soundcraft_model::{ChannelFormat, Clip, SourceAudio, SourceId, TrackKind};
    let mut s = soundcraft_model::Session::default();
    let t = s.add_track(TrackKind::Audio, ChannelFormat::Mono, None);
    let mut x = vec![0.01f32; 48_000];
    x[spike_at..spike_at + 32].fill(amplitude);
    s.pool.insert(SourceId(5), Arc::new(SourceAudio::new(craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![x] })));
    let id = s.new_clip_id();
    s.track_mut(t).unwrap().playlist_mut().unwrap().clips.push(Clip::audio(id, "x", SourceId(5), 0, 0, 48_000));
    let shared = Arc::new(Shared::default());
    let (tx, rx) = channel();
    let st = AudioState::new(rx, Arc::clone(&shared), Arc::new(s), 48_000.0, channel().0);
    tx.send(Cmd::Play { from: 0, end: None, looped: None }).unwrap();
    (shared, st, tx, t)
}

#[test]
fn internal_clock_override_scales_pcm_and_emitted_midi_pulses_until_bypassed() {
    use soundcraft_model::{audio_pull::AudioPull, clock_override::ClockOverride};
    let (shared, mut state, commands, _) = spike_session(24_000, 0.8);
    let mut session = (*state.session).clone();
    let generation = shared.beat_clock.configure(true, 0);
    let ratio = 1.03125;
    for (enabled, effective) in [(true, ratio), (false, 1.0)] {
        ClockOverride { enabled, ratio }.apply(&mut session.edit);
        commands.send(Cmd::fixture_session(Arc::new(session.clone()), Vec::new())).unwrap();
        if enabled {
            commands.send(Cmd::PlayLocal(PlaySpan { from: 0, end: None, looped: None }, AudioPull::Nominal, 0)).unwrap();
        } else {
            // Apply bypass through the session update during the same local pass.
            commands.send(Cmd::Locate(0)).unwrap();
        }
        let mut audio = vec![0.0; 30_000 * 2];
        state.fill(&mut audio, 2);
        let cue = audio.chunks_exact(2).position(|frame| frame[0].abs() > 0.25).unwrap();
        assert!((cue as f64 - 24_000.0 / effective).abs() <= 2.0);
        let mut pulses = Vec::new();
        while let Some(packet) = shared.beat_clock.next() {
            if packet.generation == generation && packet.message.bytes() == [0xF8] {
                pulses.push((packet.at, packet.due));
            }
        }
        assert!(pulses.len() >= 24);
        let (first, last) = (pulses[0], pulses[23]);
        let elapsed = (last.0 - first.0) as f64 * 1_000_000.0 / (48_000.0 * effective);
        let scheduled = last.1 - first.1;
        // Render boundaries fall on integer device frames, then deadlines are rounded to µs.
        let device_quantum = 1_000_000.0 / 48_000.0;
        assert!((elapsed - scheduled as f64).abs() <= device_quantum + 2.0, "{scheduled} µs for ratio {effective}");
        eprintln!("Effective ratio {effective}: PCM marker at device sample {cue}, 23 MIDI Clock intervals in {scheduled} µs");
    }
}

#[test]
fn playback_mutes_only_overrange_frames_when_peak_protection_is_enabled() {
    let (shared, mut ordinary, _, _) = spike_session(100, 24.0);
    let mut before = [0.0; 512];
    ordinary.fill(&mut before, 2);
    assert!(before[200..264].iter().any(|&sample| sample.abs() >= 1.0));

    let (protected, mut output, _, _) = spike_session(100, 24.0);
    protected.noise_burst_protection.store(true, Ordering::Relaxed);
    let mut after = [0.0; 512];
    output.fill(&mut after, 2);
    assert_eq!(&after[..200], &before[..200]);
    assert!(after[200..264].iter().all(|&sample| sample == 0.0));
    assert_eq!(&after[264..], &before[264..]);
    assert_eq!(protected.position.load(Ordering::Relaxed), shared.position.load(Ordering::Relaxed));
}

#[test]
fn scrub_output_reverses_two_generated_transients_without_starting_transport() {
    use soundcraft_model::{ChannelFormat, Clip, SourceAudio, SourceId, TrackKind};

    let mut s = Session::default();
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Transient pair"));
    let source = SourceId(90);
    let mut samples = vec![0.0; 12_000];
    samples[1_800..1_832].fill(0.7);
    samples[4_800..4_832].fill(-0.5);
    let buffer = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![samples] };
    s.pool.insert(source, Arc::new(SourceAudio::new(buffer)));
    let id = s.new_clip_id();
    let clip = Clip::audio(id, "Transients", source, 0, 0, 12_000);
    s.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(clip);
    let s = Arc::new(s);
    let shared = Arc::new(Shared { position: AtomicI64::new(123), ..Shared::default() });
    let (tx, rx) = channel();
    let mut state = AudioState::new(rx, Arc::clone(&shared), Arc::clone(&s), 48_000.0, channel().0);
    let queue = Arc::new(scrub::ScrubOutput::default());
    tx.send(Cmd::ScrubOutput(Arc::clone(&queue))).unwrap();
    for (from, to) in [(0, 6_000), (6_000, 0)] {
        let frames = scrub::render(&s, track, None, from, to, 48_000);
        assert!(frames.len() < 6_000, "fast scrubs use a bounded burst");
        queue.push(&frames);
        let mut out = vec![0.0; frames.len()];
        state.fill(&mut out, 1);
        let high = out.iter().position(|&sample| sample > 0.6).unwrap();
        let low = out.iter().position(|&sample| sample < -0.4).unwrap();
        assert_eq!(high < low, from < to);
        assert!(!shared.playing.load(Ordering::Relaxed));
        assert_eq!(shared.position.load(Ordering::Relaxed), 123);
    }
    // Trim audition also reads a transient in a source handle beyond the visible clip edge.
    let clip = Clip::audio(id, "Shortened", source, 0, 0, 4_000);
    let trim = scrub::render(&s, track, Some(&clip), 6_000, 0, 48_000);
    let upper = trim.iter().position(|frame| frame[0] < -0.4).unwrap();
    let lower = trim.iter().position(|frame| frame[0] > 0.6).unwrap();
    assert!(upper < lower);
    queue.push(&scrub::render(&s, track, None, 0, 6_000, 48_000));
    queue.clear();
    let mut out = [1.0; 512];
    state.fill(&mut out, 1);
    assert!(out.iter().all(|&sample| sample == 0.0), "release discards the pending preview");
}

#[test]
fn source_audition_isolates_channels_and_keeps_transport_still() {
    use soundcraft_model::SourceAudio;

    let mut session = soundcraft_model::Session::default();
    let source = SourceId(5);
    let audio = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.2; 128], vec![-0.6; 128]] };
    session.pool.insert(source, Arc::new(SourceAudio::new(audio)));
    let shared = Arc::new(Shared { position: AtomicI64::new(700), speed: AtomicU32::new(500), ..Shared::default() });
    let (tx, rx) = channel();
    let mut state = AudioState::new(rx, Arc::clone(&shared), Arc::new(session), 24_000.0, channel().0);
    let mut out = [0.0f32; 64];
    for (channel, tone) in [(0, 0.2), (1, -0.6)] {
        tx.send(Cmd::Audition(Some((source, channel)))).unwrap();
        state.fill(&mut out, 4);
        for frame in out.chunks_exact(4) {
            let expected = tone * std::f32::consts::FRAC_1_SQRT_2;
            assert_eq!(frame, &[expected, expected, 0.0, 0.0]);
        }
        assert_eq!(shared.position.load(Ordering::Relaxed), 700);
        assert!(!shared.playing.load(Ordering::Relaxed));
        assert!(state.session.tracks.is_empty());
    }

    tx.send(Cmd::Audition(None)).unwrap();
    state.fill(&mut out, 4);
    assert_eq!(out, [0.0; 64]);

    tx.send(Cmd::Audition(Some((source, 0)))).unwrap();
    state.fill(&mut out, 4);
    let mut replacement = soundcraft_model::Session::default();
    let different_audio = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.9; 128]] };
    replacement.pool.insert(source, Arc::new(SourceAudio::new(different_audio)));
    tx.send(Cmd::fixture_session(Arc::new(replacement), Vec::new())).unwrap();
    state.fill(&mut out, 4);
    assert_eq!(out, [0.0; 64]);
}

#[test]
fn a_spike_in_one_block_among_quiet_ones_reaches_the_ui() {
    // Eight 512-frame blocks per callback, as between two UI polls; the spike is in the 3rd.
    let (shared, mut st, _tx, t) = spike_session(2 * 512 + 100, 0.9);
    let mut out = vec![0.0f32; 2 * 8 * 512];
    st.fill(&mut out, 2);
    // The last block alone (what the UI used to see) is quiet.
    assert!(st.mix.meters[&t].peak[0] < 0.05);
    let mut ui = MeterSnapshot::default();
    assert!(take_meter_snapshot(&mut shared.meters.lock().unwrap(), &mut ui), "new blocks arrived");
    assert!(ui.tracks[&t].peak[0] > 0.85, "{:?}", ui.tracks[&t]);
    assert!(ui.tracks[&t].peaks[0] > 0.85);
    assert!(ui.main.peak[0] > 0.5 && ui.main.peaks.iter().all(|p| *p > 0.5), "{:?}", ui.main);
    // Taking starts a new period: the next quiet blocks read quiet.
    st.fill(&mut out, 2);
    assert!(take_meter_snapshot(&mut shared.meters.lock().unwrap(), &mut ui));
    assert!(ui.tracks[&t].peak[0] < 0.05 && ui.main.peak[0] < 0.05);
    // No block since the last take: the reading stays rather than dropping to silence, and the
    // reader is told, so it can clear readings that stay stale (the device stopped calling back).
    assert!(!take_meter_snapshot(&mut shared.meters.lock().unwrap(), &mut ui));
    assert!(ui.tracks[&t].peak[0] > 0.005);
    ui.clear_levels();
    assert!(ui.tracks[&t].peak[0] == 0.0 && ui.main.peak[0] == 0.0 && ui.tracks[&t].peaks.len() == 1, "{:?}", ui.tracks[&t]);
}

#[test]
fn strip_delay_snapshot_distinguishes_reported_insert_delay_from_compensation() {
    use soundcraft_model::{ChannelFormat, Insert, TrackKind};
    let mut s = Session::default();
    s.edit.delay_compensation = true;
    let slow = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Latent"));
    let aligned = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Aligned"));
    s.track_mut(slow).unwrap().mixer.inserts[0] = Some(Insert::new("maximizer"));
    let shared = Arc::new(Shared::default());
    let (tx, rx) = channel();
    let mut state = AudioState::new(rx, Arc::clone(&shared), Arc::new(s.clone()), 48_000.0, channel().0);
    let delay = soundcraft_dsp::create("maximizer").unwrap().latency();
    assert!(delay > 0);
    let mut out = [0.0; BLOCK * 2];
    let mut ui = MeterSnapshot::default();
    let read = |state: &mut AudioState, out: &mut [f32], ui: &mut MeterSnapshot| {
        state.fill(out, 2);
        assert!(take_meter_snapshot(&mut shared.meters.lock().unwrap(), ui));
        (ui.tracks[&slow].delay.unwrap(), ui.tracks[&aligned].delay.unwrap())
    };
    let (reported, compensated) = read(&mut state, &mut out, &mut ui);
    assert_eq!((reported.reported, reported.compensation), (delay, 0));
    assert_eq!((compensated.reported, compensated.compensation), (0, delay));
    tx.send(Cmd::Play { from: 0, end: None, looped: None }).unwrap();
    assert_eq!(read(&mut state, &mut out, &mut ui), (reported, compensated));

    s.edit.delay_compensation = false;
    tx.send(Cmd::fixture_session(Arc::new(s), Vec::new())).unwrap();
    let (reported, compensated) = read(&mut state, &mut out, &mut ui);
    assert_eq!((reported.reported, reported.compensation), (delay, 0));
    assert_eq!((compensated.reported, compensated.compensation), (0, 0));
}

#[test]
fn bus_and_hardware_input_meter_timing_follow_the_output_independently() {
    use soundcraft_model::{ChannelFormat, Clip, Insert, Route, SourceAudio, SourceId, TrackKind, meter_timing::MeterTiming};
    let mut session = Session::default();
    session.edit.click = false;
    session.edit.delay_compensation = true;
    let bus = session.add_bus("Metered return", ChannelFormat::Stereo);
    let voice = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Monitored input"));
    let clip_track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Bus source"));
    let aux = session.add_track(TrackKind::Aux, ChannelFormat::Stereo, Some("Bus return"));
    let master = session.add_track(TrackKind::Master, ChannelFormat::Stereo, Some("Delayed main"));
    let voice = session.track_mut(voice).unwrap();
    voice.mixer.input = Route::Hardware("In 1".into());
    voice.mixer.input_monitor = true;
    voice.mixer.pan = vec![-1.0];
    session.track_mut(aux).unwrap().mixer.input = Route::Bus(bus);
    let mut comp = Insert::new("compressor");
    comp.params.extend([("lookahead".into(), 5.0), ("ratio".into(), 1.0)]);
    session.track_mut(master).unwrap().mixer.inserts[0] = Some(comp);
    let mut samples = vec![0.0; 512];
    samples[8] = 0.25;
    let source = SourceId(900);
    session.pool.insert(source, Arc::new(SourceAudio::new(craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![samples] })));
    let clip = Clip::audio(session.new_clip_id(), "One bus impulse", source, 0, 0, 512);
    let source_track = session.track_mut(clip_track).unwrap();
    source_track.mixer.pan = vec![1.0];
    source_track.mixer.output = Route::Bus(bus);
    source_track.playlist_mut().unwrap().clips.push(clip);

    for block in [48, 64, 113] {
        for (busses, inputs) in [(false, false), (true, false), (false, true), (true, true)] {
            let mut config = session.clone();
            MeterTiming { busses, inputs }.store(&mut config.edit);
            let shared = Arc::new(Shared::default());
            let (tx, rx) = channel();
            let mut state = AudioState::new(rx, Arc::clone(&shared), Arc::new(config), 48_000.0, channel().0);
            let input = record::InputRing::new(2, 48_000);
            let mut input_pcm = vec![0.0; 2 * 1_024];
            input_pcm[16] = 0.375;
            input_pcm[17] = -0.625;
            input.push(&input_pcm);
            tx.send(Cmd::Input(Some(input))).unwrap();
            tx.send(Cmd::Play { from: 0, end: None, looped: None }).unwrap();
            let mut pcm = vec![0.0; block * 2];
            let mut meters = MeterSnapshot::default();
            let output_time = 248;
            for start in (0..512).step_by(block) {
                state.fill(&mut pcm, 2);
                assert!(take_meter_snapshot(&mut shared.meters.lock().unwrap(), &mut meters));
                let b = meters.busses[&bus].peak[1];
                let input = &meters.inputs;
                let expected_bus = if busses { output_time } else { 8 };
                let expected_input = if inputs { output_time } else { 8 };
                let contains = |at| (start..start + block).contains(&at);
                assert_eq!(b, if contains(expected_bus) { 0.25 } else { 0.0 }, "bus {busses}/{inputs}, block {start}");
                assert_eq!(input, if contains(expected_input) { &[0.375, 0.625] } else { &[0.0, 0.0] }, "input {busses}/{inputs}, block {start}");
                for (index, frame) in pcm.chunks_exact(2).enumerate() {
                    let expected = if start + index == output_time { [0.375, 0.25] } else { [0.0, 0.0] };
                    assert_eq!(frame, expected, "audio sample {} at bus {busses}/input {inputs}", start + index);
                }
            }
        }
    }
}

#[test]
fn total_mix_delay_reports_track_and_return_inserts_and_refreshes_after_removal() {
    use soundcraft_model::{ChannelFormat, Insert, Route, TrackKind};
    let mut s = Session::default();
    s.edit.delay_compensation = true;
    s.edit.click = false;
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Source"));
    let aux = s.add_track(TrackKind::Aux, ChannelFormat::Mono, Some("Return"));
    let bus = s.add_bus("Return Input", ChannelFormat::Mono);
    s.track_mut(track).unwrap().mixer.output = Route::Bus(bus);
    s.track_mut(aux).unwrap().mixer.input = Route::Bus(bus);
    let shared = Arc::new(Shared::default());
    let (tx, rx) = channel();
    let mut state = AudioState::new(rx, Arc::clone(&shared), Arc::new(s.clone()), 48_000.0, channel().0);
    let delay = soundcraft_dsp::create("maximizer").unwrap().latency();
    assert!(delay > 0);
    let mut out = [0.0; BLOCK * 2];
    let mut ui = MeterSnapshot::default();
    let read = |state: &mut AudioState, out: &mut [f32], ui: &mut MeterSnapshot| {
        state.fill(out, 2);
        assert!(take_meter_snapshot(&mut shared.meters.lock().unwrap(), ui));
        ui.output_delay_samples
    };
    assert_eq!(read(&mut state, &mut out, &mut ui), Some(0));

    s.track_mut(track).unwrap().mixer.inserts[0] = Some(Insert::new("maximizer"));
    s.track_mut(aux).unwrap().mixer.inserts[0] = Some(Insert::new("maximizer"));
    tx.send(Cmd::fixture_session(Arc::new(s.clone()), Vec::new())).unwrap();
    assert_eq!(read(&mut state, &mut out, &mut ui), Some(delay * 2));
    assert!(!shared.playing.load(Ordering::Relaxed));

    tx.send(Cmd::Play { from: 0, end: None, looped: None }).unwrap();
    assert_eq!(read(&mut state, &mut out, &mut ui), Some(delay * 2));
    assert_eq!(state.mix.latency, delay * 2);
    s.track_mut(aux).unwrap().mixer.inserts[0] = None;
    tx.send(Cmd::fixture_session(Arc::new(s.clone()), Vec::new())).unwrap();
    assert_eq!(read(&mut state, &mut out, &mut ui), Some(delay));

    tx.send(Cmd::Stop).unwrap();
    s.track_mut(track).unwrap().mixer.inserts[0] = None;
    tx.send(Cmd::fixture_session(Arc::new(s), Vec::new())).unwrap();
    assert_eq!(read(&mut state, &mut out, &mut ui), Some(0));
}

#[test]
fn bus_destination_meter_reports_the_sum_and_drops_a_muted_contribution() {
    use soundcraft_model::{ChannelFormat, Clip, Route, SendSlot, SourceAudio, SourceId, TrackKind};
    let mut s = Session::default();
    s.edit.click = false;
    let bus = s.add_bus("Destination", ChannelFormat::Mono);
    let unrelated_bus = s.add_bus("Unrelated", ChannelFormat::Mono);
    let frames = 4096;
    let mut tracks = Vec::new();
    for (index, level) in [0.125, 0.375].into_iter().enumerate() {
        let source = SourceId(50 + index as u64);
        s.pool.insert(source, Arc::new(SourceAudio::new(craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![level; frames]] })));
        let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, None);
        let clip = Clip::audio(s.new_clip_id(), "Contribution", source, 0, 0, frames as i64);
        let member = s.track_mut(track).unwrap();
        member.playlist_mut().unwrap().clips.push(clip);
        member.mixer.output = Route::None;
        let mut send = SendSlot::new(Route::Bus(bus));
        send.level_db = 0.0;
        send.pan = 0.0;
        member.mixer.sends[0] = Some(send);
        tracks.push(track);
    }
    let shared = Arc::new(Shared::default());
    let (tx, rx) = channel();
    let mut state = AudioState::new(rx, Arc::clone(&shared), Arc::new(s.clone()), 48_000.0, channel().0);
    tx.send(Cmd::Play { from: 0, end: None, looped: None }).unwrap();
    let mut output = [0.0; BLOCK * 2];
    let mut ui = MeterSnapshot::default();
    state.fill(&mut output, 2);
    assert!(take_meter_snapshot(&mut shared.meters.lock().unwrap(), &mut ui));
    // A centered mono send uses the mixer's −3 dB pan law before averaging L and R to mono.
    let center_gain = 10.0_f32.powf(-3.0 / 20.0);
    assert!((ui.busses[&bus].peaks[0] - 0.5 * center_gain).abs() < 1e-6, "{:?}", ui.busses[&bus]);
    assert_eq!(ui.busses[&unrelated_bus].peaks, [0.0]);
    assert_eq!(ui.main.peak, [0.0, 0.0]);

    s.track_mut(tracks[1]).unwrap().mixer.mute = true;
    s.busses.retain(|b| b.id != unrelated_bus);
    tx.send(Cmd::fixture_session(Arc::new(s), Vec::new())).unwrap();
    state.fill(&mut output, 2);
    assert!(take_meter_snapshot(&mut shared.meters.lock().unwrap(), &mut ui));
    assert!((ui.busses[&bus].peaks[0] - 0.125 * center_gain).abs() < 1e-6, "{:?}", ui.busses[&bus]);
    assert!(!ui.busses.contains_key(&unrelated_bus));
    ui.clear_levels();
    assert_eq!(ui.busses[&bus].peaks, [0.0]);
}

#[test]
fn a_spike_rendered_while_the_ui_holds_the_meters_arrives_later() {
    let (shared, mut st, _tx, t) = spike_session(100, 0.9);
    let mut out = vec![0.0f32; 2 * 512];
    {
        let _held = shared.meters.lock().unwrap();
        st.fill(&mut out, 2);
    }
    st.fill(&mut out, 2);
    let mut ui = MeterSnapshot::default();
    take_meter_snapshot(&mut shared.meters.lock().unwrap(), &mut ui);
    assert!(ui.tracks[&t].peak[0] > 0.85, "{:?}", ui.tracks[&t]);
}

#[test]
fn stopping_zeroes_meters_in_place_and_removed_tracks_are_pruned() {
    let (shared, mut st, tx, t) = spike_session(100, 0.9);
    let mut out = vec![0.0f32; 2 * 512];
    st.fill(&mut out, 2);
    tx.send(Cmd::Stop).unwrap();
    st.fill(&mut out, 2);
    {
        let m = shared.meters.lock().unwrap();
        let e = m.tracks.get(&t).expect("kept while stopped, so playing again does not allocate it");
        assert!(e.peak == [0.0; 2] && e.peaks.iter().all(|p| *p == 0.0) && e.peaks.len() == 1, "{e:?}");
        assert!(m.fresh, "the UI sees the silence");
    }
    // The track is deleted: the UI side works out which tracks went and says so.
    let mut side = Side::new(48_000.0, channel().1);
    side.gone_tracks(&st.session);
    let empty = soundcraft_model::Session::default();
    let gone = side.gone_tracks(&empty);
    assert_eq!(gone, vec![t]);
    tx.send(Cmd::fixture_session(Arc::new(empty), Vec::new())).unwrap();
    tx.send(Cmd::Forget(gone)).unwrap();
    tx.send(Cmd::Play { from: 0, end: None, looped: None }).unwrap();
    st.fill(&mut out, 2);
    assert!(!shared.meters.lock().unwrap().tracks.contains_key(&t));
    assert!(!st.unsent.tracks.contains_key(&t) && !st.mix.meters.contains_key(&t));
}

#[test]
fn a_take_without_new_blocks_still_drops_deleted_tracks() {
    let gone = TrackId(7);
    let mut source = MeterSnapshot::default();
    source.accumulate(&StripMeter::default(), &HashMap::from([(gone, StripMeter::default())]));
    let mut ui = MeterSnapshot::default();
    take_meter_snapshot(&mut source, &mut ui);
    source.forget(&[gone]);
    take_meter_snapshot(&mut source, &mut ui);
    assert!(ui.tracks.is_empty());
}

#[test]
fn a_channel_count_change_takes_the_new_stereo_peaks() {
    let mut acc = StripMeter { peak: [0.9, 0.9], peaks: vec![0.9], ..StripMeter::default() };
    acc.accumulate(&StripMeter { peak: [0.9, 0.0], peaks: vec![0.9, 0.0], ..StripMeter::default() });
    assert_eq!(acc.peak, [0.9, 0.0]);
}

#[test]
fn gain_reduction_keeps_its_maximum_until_taken() {
    let mut acc = StripMeter::default();
    for gr in [1.0, 9.0, 2.0, f32::NAN] {
        acc.accumulate(&StripMeter { peak: [0.1, 0.1], peaks: vec![0.1], gain_reduction_db: gr, ..StripMeter::default() });
    }
    assert_eq!(acc.gain_reduction_db, 9.0);
    acc.reset_levels();
    assert_eq!((acc.gain_reduction_db, acc.peak, acc.peaks.len()), (0.0, [0.0; 2], 1));
}

#[test]
fn a_block_that_panics_goes_silent_and_is_reported_once() {
    let shared = Shared { playing: AtomicBool::new(true), ..Shared::default() };
    let fault = Fault::default();
    let mut out = [0.5f32; 8];
    guarded_block(&fault, &shared, &mut out, |o| o.fill(0.25));
    assert_eq!((out, fault.trouble(false)), ([0.25; 8], None));
    guarded_block(&fault, &shared, &mut out, |_| std::panic::panic_any("a bug in the mix"));
    guarded_block(&fault, &shared, &mut out, |o| o.fill(0.25));
    assert_eq!(out, [0.0; 8]);
    assert!(!shared.playing.load(Ordering::Relaxed));
    assert_eq!((fault.trouble(false), fault.trouble(false)), (Some(OutputTrouble::Bug), None));
    assert_eq!(fault.beats.load(Ordering::Relaxed), 3);
}

#[test]
fn a_lost_or_stalled_device_is_reported_once() {
    let ago = |seen: &mut Option<(u64, std::time::Instant)>| {
        if let Some(s) = seen {
            s.1 = std::time::Instant::now().checked_sub(STALL).unwrap();
        }
    };
    let mut seen = None;
    assert!(!stalled(&mut seen, 5, true));
    ago(&mut seen);
    assert!(stalled(&mut seen, 5, true));
    assert!(!stalled(&mut seen, 6, true), "it asked again");
    ago(&mut seen);
    assert!(!stalled(&mut seen, 6, false), "stopped, so nothing to ask for");
    assert_eq!(Fault::default().trouble(true), Some(OutputTrouble::Stalled));
    let fault = Fault::default();
    fault.gone.store(true, Ordering::Relaxed);
    assert_eq!((fault.trouble(false), fault.trouble(true)), (Some(OutputTrouble::Gone), None));
}

#[test]
fn underruns_and_late_callbacks_are_counted_until_taken() {
    use std::time::Duration;
    let f = Fault::default();
    let error = |kind| cpal::Error::with_message(kind, "test");
    f.note_stream_error(&error(cpal::ErrorKind::Xrun));
    f.note_stream_error(&error(cpal::ErrorKind::Xrun));
    // 512 frames at 48 kHz last 10.67 ms.
    f.note_callback(Duration::from_millis(4), 512, 48_000.0);
    f.note_callback(Duration::from_millis(16), 512, 48_000.0);
    f.note_callback(Duration::from_millis(2), 512, 48_000.0);
    let h = f.health();
    assert_eq!(h, AudioHealth { callbacks: 3, xruns: 2, late_callbacks: 1, worst_load: 1.5 });
    assert!(!f.gone.load(Ordering::Relaxed), "an underrun is not a lost device");
    assert_eq!(f.take_health(), h);
    assert_eq!(f.health(), AudioHealth::default());
    f.note_callback(Duration::from_millis(2), 512, 48_000.0);
    assert_eq!(f.health().callbacks, 1);
    f.note_stream_error(&error(cpal::ErrorKind::DeviceNotAvailable));
    assert!(f.gone.load(Ordering::Relaxed));
}

#[test]
fn audio_state_plays_and_stops_at_end() {
    let s = Arc::new(soundcraft_model::Session::default());
    let shared = Arc::new(Shared::default());
    let (tx, rx) = channel();
    let mut st = AudioState::new(rx, Arc::clone(&shared), s, 48_000.0, channel().0);
    tx.send(Cmd::Play { from: 0, end: Some(1000), looped: None }).unwrap();
    let mut out = vec![0.0f32; 4096];
    st.fill(&mut out, 2);
    assert!(shared.position.load(Ordering::Relaxed) >= 1000);
    assert!(!shared.playing.load(Ordering::Relaxed));
}

#[test]
fn short_device_callbacks_render_short_mix_blocks() {
    let s = Arc::new(soundcraft_model::Session::default());
    let shared = Arc::new(Shared::default());
    let (tx, rx) = channel();
    let mut st = AudioState::new(rx, Arc::clone(&shared), s, 48_000.0, channel().0);
    tx.send(Cmd::Play { from: 0, end: None, looped: None }).unwrap();
    let mut out = vec![0.0f32; 2 * 64];
    st.fill(&mut out, 2);
    assert_eq!(shared.position.load(Ordering::Relaxed), 64);
}

fn audio_output_state(format: soundcraft_model::ChannelFormat, channels: Vec<Vec<f32>>) -> AudioState {
    use soundcraft_model::{Clip, SourceAudio, SourceId, TrackKind};
    let mut s = Session::default();
    s.edit.click = false;
    s.outputs[0].format = format;
    let t = s.add_track(TrackKind::Audio, format, None);
    let frames = channels[0].len();
    s.pool.insert(SourceId(5), Arc::new(SourceAudio::new(craft_audio::AudioBuffer { sample_rate: 48_000, channels })));
    let id = s.new_clip_id();
    s.track_mut(t).unwrap().playlist_mut().unwrap().clips.push(Clip::audio(id, "output", SourceId(5), 0, 0, frames as i64));
    let shared = Arc::new(Shared::default());
    let (tx, rx) = channel();
    let st = AudioState::new(rx, shared, Arc::new(s), 48_000.0, channel().0);
    tx.send(Cmd::Play { from: 0, end: None, looped: None }).unwrap();
    st
}

#[test]
fn mono_device_averages_stereo_before_clipping() {
    use soundcraft_model::ChannelFormat;
    // Right only, left only, identical, opposite polarity, and levels that must be averaged
    // before clipping either side to the device's range.
    let left = [0.0, 0.8, 0.8, 0.8, 2.0, -2.0, 2.0];
    let right = [0.8, 0.0, 0.8, -0.8, -0.5, 0.5, 2.0];
    let expected = [0.4, 0.4, 0.8, 0.0, 0.75, -0.75, 1.0];
    for callback in [1, 37, 512] {
        let channels = [left, right].map(|pattern| (0..2048).map(|i| pattern[i % pattern.len()]).collect());
        let mut st = audio_output_state(ChannelFormat::Stereo, channels.into());
        let mut out = vec![0.0; callback];
        for block in 0..3 {
            st.fill(&mut out, 1);
            for (i, actual) in out.iter().enumerate() {
                let at = block * callback + i;
                assert!((actual - expected[at % expected.len()]).abs() < 1e-6, "callback {callback}, sample {at}: {actual}");
            }
        }
    }
}

#[test]
fn resampling_at_a_short_block_edge_does_not_mix_in_stale_frames() {
    use soundcraft_model::ChannelFormat;
    // DC for the first long block, then silence. The device runs slower than the session, so
    // reads land between frames; a short block leaves the long block's DC past `pending_len`.
    let mut st = audio_output_state(ChannelFormat::Stereo, vec![vec![0.8; BLOCK]; 2]);
    st.device_rate = 44_100.0;
    let mut long = vec![0.0; 2 * 470];
    st.fill(&mut long, 2);
    assert_eq!(st.pending_len, BLOCK);
    let mut short = [0.0; 2 * 8];
    for call in 0..20 {
        st.fill(&mut short, 2);
        assert!(st.pending_len < BLOCK);
        // The first frame of the first short call still reads the DC block's last frame.
        let from = if call == 0 { 2 } else { 0 };
        assert!(short[from..].iter().all(|x| x.abs() < 1e-6), "call {call}: {short:?}");
    }
}

#[test]
fn mono_device_preserves_centered_mono_level_and_includes_surround_right_channels() {
    use soundcraft_model::ChannelFormat;
    let h = std::f32::consts::FRAC_1_SQRT_2;
    let mut mono = audio_output_state(ChannelFormat::Mono, vec![vec![0.8; 512]]);
    let mut out = [0.0; 128];
    mono.fill(&mut out, 1);
    let centered = 0.8 * soundcraft_dsp::db_to_gain(-3.0);
    assert!(out.iter().all(|x| (*x - centered).abs() < 1e-6), "a centered mono track keeps its rendered level under the -3 dB pan law");

    // Independently exercise each SMPTE 5.1 channel: L, R, C, LFE, Ls, Rs.
    let channels = (0..6).map(|c| (0..512).map(|i| if i % 6 == c { 0.8 } else { 0.0 }).collect()).collect();
    let mut surround = audio_output_state(ChannelFormat::Surround51, channels);
    surround.fill(&mut out, 1);
    let expected = [0.4, 0.4, 0.8 * h, 0.0, 0.4 * h, 0.4 * h];
    for (i, actual) in out.iter().enumerate() {
        assert!((actual - expected[i % expected.len()]).abs() < 1e-6, "surround sample {i}: {actual}");
    }
}

#[test]
fn mono_device_contains_overflow_from_opposite_surround_sides() {
    use soundcraft_model::ChannelFormat;
    let channels = [f32::MAX, -f32::MAX, 0.0, 0.0, f32::MAX, -f32::MAX].map(|v| vec![v; 128]);
    let mut st = audio_output_state(ChannelFormat::Surround51, channels.into());
    let mut out = [0.5; 128];
    st.fill(&mut out, 1);
    assert!(out.iter().all(|x| *x == 0.0), "overflow in the stereo fold-down must not send NaN to a mono device");
}

#[test]
fn interpolation_overflow_between_huge_samples_never_reaches_the_device() {
    use soundcraft_model::ChannelFormat;
    let alternating: Vec<f32> = (0..512).map(|i| if i % 2 == 0 { -3.4e38 } else { 3.4e38 }).collect();
    for (format, nch, device) in [(ChannelFormat::Stereo, 2, 2), (ChannelFormat::Stereo, 2, 8), (ChannelFormat::Mono, 1, 1)] {
        let mut st = audio_output_state(format, vec![alternating.clone(); nch]);
        let mut out = vec![0.5; 64 * device];
        st.fill(&mut out, device);
        assert!(out.iter().all(|x| x.is_finite() && (-1.0..=1.0).contains(x)), "{format:?} on {device} channels: {out:?}");
    }
}

#[test]
fn surround_main_maps_to_device_channels_or_folds_down() {
    use soundcraft_model::{ChannelFormat, Clip, SourceAudio, SourceId, TrackKind};
    let mut s = soundcraft_model::Session::default();
    s.outputs[0].format = ChannelFormat::Surround51;
    let t = s.add_track(TrackKind::Audio, ChannelFormat::Surround51, None);
    let chans: Vec<Vec<f32>> = (0..6).map(|c| vec![0.1 * (c + 1) as f32; 48_000]).collect();
    s.pool.insert(SourceId(5), Arc::new(SourceAudio::new(craft_audio::AudioBuffer { sample_rate: 48_000, channels: chans })));
    let id = s.new_clip_id();
    s.track_mut(t).unwrap().playlist_mut().unwrap().clips.push(Clip::audio(id, "x", SourceId(5), 0, 0, 48_000));
    let s = Arc::new(s);
    let shared = Arc::new(Shared::default());
    let (tx, rx) = channel();
    let mut st = AudioState::new(rx, Arc::clone(&shared), Arc::clone(&s), 48_000.0, channel().0);
    tx.send(Cmd::Play { from: 0, end: None, looped: None }).unwrap();
    // An 8-channel device: channels in order, the rest silent.
    let mut out = vec![0.0f32; 8 * 256];
    st.fill(&mut out, 8);
    let f = &out[8 * 100..8 * 101];
    for c in 0..6 {
        assert!((f[c] - 0.1 * (c + 1) as f32).abs() < 1e-5, "{f:?}");
    }
    assert!(f[6] == 0.0 && f[7] == 0.0);
    // A stereo device: ITU fold-down.
    let mut out = vec![0.0f32; 2 * 256];
    st.fill(&mut out, 2);
    let h = std::f32::consts::FRAC_1_SQRT_2;
    let l = (0.1 + h * 0.3 + h * 0.5f32).min(1.0);
    assert!((out[200] - l).abs() < 1e-4, "{} vs {l}", out[200]);
    assert_eq!(shared.meters.lock().unwrap().main.peaks.len(), 6);
}

#[test]
fn renderer_monitor_trim_and_downmix_change_device_pcm_without_changing_authored_mix() {
    use soundcraft_model::{
        ChannelFormat, Clip, SourceAudio, SourceId, TrackKind,
        renderer_monitor::{Downmix, Profile},
    };
    let mut s = soundcraft_model::Session::default();
    s.outputs[0].format = ChannelFormat::Surround51;
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Surround51, None);
    let pcm = [0.1, 0.15, 0.24, 0.03, 0.2, 0.3];
    s.pool.insert(
        SourceId(5),
        Arc::new(SourceAudio::new(craft_audio::AudioBuffer { sample_rate: 48_000, channels: pcm.map(|sample| vec![sample; 4096]).into() })),
    );
    let clip = Clip::audio(s.new_clip_id(), "Generated 5.1", SourceId(5), 0, 0, 4096);
    s.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(clip);
    let range = Range::new(0, 256);
    let untrimmed = soundcraft_mix::render_range(&s, range, 256);
    for (profile, left, right) in [
        (
            Profile { downmix: Downmix::Itu, trim_db: [0.0, -6.0206, 0.0, 0.0] },
            pcm[0] + (pcm[2] * 0.5 + pcm[4]) * std::f32::consts::FRAC_1_SQRT_2,
            pcm[1] + (pcm[2] * 0.5 + pcm[5]) * std::f32::consts::FRAC_1_SQRT_2,
        ),
        (Profile { downmix: Downmix::FrontPair, trim_db: [-6.0206, 0.0, 0.0, 0.0] }, pcm[0] * 0.5, pcm[1] * 0.5),
    ] {
        profile.store(&mut s.edit);
        assert_eq!(soundcraft_mix::render_range(&s, range, 256), untrimmed);
        let (tx, rx) = channel();
        let mut output = AudioState::new(rx, Arc::new(Shared::default()), Arc::new(s.clone()), 48_000.0, channel().0);
        tx.send(Cmd::Play { from: 0, end: None, looped: None }).unwrap();
        let mut device = [0.0; 512];
        output.fill(&mut device, 2);
        assert!((device[200] - left).abs() < 1e-5, "{} vs {left}", device[200]);
        assert!((device[201] - right).abs() < 1e-5, "{} vs {right}", device[201]);
    }
}

#[test]
fn binaural_headphones_render_distinct_directions_without_altering_the_authored_mix() {
    use soundcraft_model::{
        ChannelFormat, Clip, SourceAudio, SourceId, Speaker, TrackKind,
        object_presentation::{ObjectPresentation, SpeakerZone},
        renderer_monitor::{Downmix, Profile},
    };
    let mut session = Session::default();
    let format = ChannelFormat::Surround71;
    session.outputs[0].format = format;
    let track = session.add_track(TrackKind::Audio, format, Some("Directional test impulses"));
    let mut pcm = vec![vec![0.0; 1024]; format.channels()];
    for (speaker, position) in [(Speaker::L, 60), (Speaker::Rrs, 300), (Speaker::C, 540)] {
        let channel = format.speakers().iter().position(|&channel| channel == speaker).unwrap();
        pcm[channel][position] = 0.4;
    }
    session.pool.insert(SourceId(9), Arc::new(SourceAudio::new(craft_audio::AudioBuffer { sample_rate: 48_000, channels: pcm })));
    let clip = Clip::audio(session.new_clip_id(), "Directional test impulses", SourceId(9), 0, 0, 1024);
    session.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(clip);
    let object = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Authored object"));
    let presentation = ObjectPresentation { zone: SpeakerZone::Overhead, extent: 0.2 };
    session.edit.set_flag(&format!("object.{object}"), true);
    presentation.store(&mut session.edit, object);

    let span = Range::new(0, 1024);
    let authored = soundcraft_mix::render_range(&session, span, 256);
    let profile = Profile { downmix: Downmix::Binaural, ..Profile::default() };
    profile.store(&mut session.edit);
    assert!(Profile::is_stored(&session.edit));
    assert_eq!(Profile::read(&session.edit), profile);
    assert_eq!(ObjectPresentation::read(&session.edit, object), presentation);
    assert_eq!(soundcraft_mix::render_range(&session, span, 256), authored);

    let (tx, rx) = channel();
    let mut audio = AudioState::new(rx, Arc::new(Shared::default()), Arc::new(session), 48_000.0, channel().0);
    tx.send(Cmd::Play { from: 0, end: None, looped: None }).unwrap();
    let mut device = [0.0; 1536];
    // Make both interaural arrivals span ordinary callback boundaries.
    for block in device.chunks_mut(2 * 71) {
        audio.fill(block, 2);
    }
    let at = |frame: usize, ear: usize| device[2 * frame + ear];
    assert!(at(60, 0) > 0.2 && at(60, 1) == 0.0);
    assert!((61..75).all(|frame| at(frame, 1) == 0.0));
    assert!((75..83).any(|frame| at(frame, 1) > 0.025));
    assert!(at(300, 1) > 0.12 && at(300, 0) == 0.0);
    assert!((301..315).all(|frame| at(frame, 0) == 0.0));
    assert!((315..325).any(|frame| at(frame, 0) > 0.01));
    assert!(at(301, 1) > 0.015, "rear coloration sustains after the impulse");
    assert!(at(540, 0) > 0.2 && (at(540, 0) - at(540, 1)).abs() < 1e-6);

    tx.send(Cmd::Play { from: 0, end: None, looped: None }).unwrap();
    let mut speaker_output = [0.0; 8 * 256];
    audio.fill(&mut speaker_output, 8);
    for (index, frame) in speaker_output.chunks_exact(8).enumerate() {
        assert_eq!(frame, &authored.iter().map(|channel| channel[index]).collect::<Vec<_>>());
    }

    // A locate discards any impulse still on the way to the opposite ear.
    tx.send(Cmd::Play { from: 60, end: None, looped: None }).unwrap();
    audio.fill(&mut [0.0; 2], 2);
    tx.send(Cmd::Locate(700)).unwrap();
    let mut after_locate = [9.0; 128];
    audio.fill(&mut after_locate, 2);
    assert!(after_locate.iter().all(|&sample| sample == 0.0));
}

#[test]
fn renderer_monitor_device_and_bus_bounce_share_the_master_filter_and_fader() {
    use soundcraft_model::{ChannelFormat, Clip, Insert, Route, SourceAudio, SourceId, TrackKind, renderer_inputs, renderer_monitor};
    let mut s = soundcraft_model::Session::default();
    let monitor = s.add_bus("Monitor Feed", ChannelFormat::Stereo);
    let raw = s.add_bus("Raw Object", ChannelFormat::Stereo);
    renderer_inputs::set_input(&mut s, 1, raw);
    renderer_monitor::set_bus(&mut s.edit, Some(monitor));
    let fader = s.add_track(TrackKind::Master, ChannelFormat::Stereo, Some("Monitor Fader"));
    let master = &mut s.track_mut(fader).unwrap().mixer;
    master.output = Route::Bus(monitor);
    master.volume_db = -6.0206;
    let mut filter = Insert::new("eq_7band");
    filter.params.extend([("lpf_on".to_owned(), 1.0), ("lpf_freq".to_owned(), 1500.0), ("lpf_slope".to_owned(), 3.0)]);
    master.inserts[0] = Some(filter);
    let pcm = [250.0, 6_000.0].map(|hz| (0..12_000).map(|n| (n as f32 * hz * std::f32::consts::TAU / 48_000.0).sin() * 0.2).collect::<Vec<_>>());
    s.pool.insert(SourceId(1), Arc::new(SourceAudio::new(craft_audio::AudioBuffer { sample_rate: 48_000, channels: pcm.clone().into() })));
    for (name, route) in [("Renderer Return", Route::Bus(monitor)), ("Authored Audio", Route::Bus(raw)), ("Direct Mix", Route::Main)] {
        let id = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some(name));
        let clip = Clip::audio(s.new_clip_id(), name, SourceId(1), 0, 0, 12_000);
        let t = s.track_mut(id).unwrap();
        t.mixer.output = route;
        t.playlist_mut().unwrap().clips.push(clip);
    }
    let span = Range::new(0, 12_000);
    let bounced = soundcraft_mix::render_bus(&s, monitor, span, 256);
    let raw_pcm = soundcraft_mix::render_bus(&s, raw, span, 256);
    let main = soundcraft_mix::render_range(&s, span, 256);
    let (tx, rx) = channel();
    let mut audio = AudioState::new(rx, Arc::new(Shared::default()), Arc::new(s), 48_000.0, channel().0);
    tx.send(Cmd::Play { from: 0, end: None, looped: None }).unwrap();
    let mut output = vec![0.0; 24_000];
    audio.fill(&mut output, 2);
    for channel in 0..2 {
        assert_eq!(raw_pcm[channel], pcm[channel][..12_000]);
        assert_eq!(main[channel], pcm[channel][..12_000]);
        for frame in 8_000..12_000 {
            assert!((bounced[channel][frame] - output[frame * 2 + channel]).abs() < 1e-5);
        }
    }
    // The EQ smooths its cutoff at startup. Measure after the filter settles.
    let peak = |values: &[f32]| values[8_000..12_000].iter().map(|v| v.abs()).fold(0.0f32, f32::max);
    assert!((0.095..0.105).contains(&peak(&bounced[0])));
    assert!(peak(&bounced[1]) < 0.005);
}

#[test]
fn height_automation_trajectory_moves_energy_upward_in_playback_and_bounce() {
    use soundcraft_model::{ChannelFormat, Clip, SourceAudio, SourceId, Speaker, SurroundPan, TrackKind, surround_automation::SurroundLane};

    let format = ChannelFormat::from_id("7.1.4").unwrap();
    let mut session = Session::default();
    session.outputs[0].format = format;
    session.edit.click = false;
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Flying object"));
    session.pool.insert(SourceId(30), Arc::new(SourceAudio::new(craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.4; 4096]] })));
    let clip = Clip::audio(session.new_clip_id(), "Flying object", SourceId(30), 0, 0, 4096);
    let height = SurroundLane::Height.id();
    {
        let track = session.track_mut(track).unwrap();
        track.mixer.surround = Some(SurroundPan { x: 0.5, y: -0.25, z: 0.0, ..SurroundPan::default() });
        track.playlist_mut().unwrap().clips.push(clip);
    }
    let mut engine = soundcraft_engine::Engine::new(session);
    for (at, value) in [(0, 0.0), (1024, 1.0)] {
        engine.execute("automation.set_point", &serde_json::json!({"track":track,"param":height,"at":at,"value":value})).unwrap();
    }
    let session = engine.session().clone();
    let low = SurroundLane::read_position(session.track(track).unwrap(), &session.edit, 0);
    let high = SurroundLane::read_position(session.track(track).unwrap(), &session.edit, 1024);
    assert_eq!((low.x, low.y), (high.x, high.y), "the trajectory keeps the lateral position");
    assert!(low.z < 0.05 && high.z > 0.95, "the height lane changes elevation: {low:?} {high:?}");

    let speakers = format.speakers();
    let heights: Vec<usize> = speakers
        .iter()
        .enumerate()
        .filter(|(_, speaker)| matches!(speaker, Speaker::Ltf | Speaker::Rtf | Speaker::Ltr | Speaker::Rtr))
        .map(|(index, _)| index)
        .collect();
    assert_eq!(heights.len(), 4);
    let energy = |pcm: &[Vec<f32>], frame: usize| heights.iter().map(|channel| pcm[*channel][frame].abs()).sum::<f32>();
    let range = Range::new(0, 2048);
    let bounce = soundcraft_mix::render_range(&session, range, 256);
    let floor = energy(&bounce, 64);
    assert!(energy(&bounce, 1088) > floor * 2.5 + 0.1, "the bounced object rises from {floor} to {}", energy(&bounce, 1088));

    let (tx, rx) = channel();
    let mut audio = AudioState::new(rx, Arc::new(Shared::default()), Arc::new(session), 48_000.0, channel().0);
    tx.send(Cmd::Play { from: 0, end: None, looped: None }).unwrap();
    let mut device = vec![0.0; format.channels() * 2048];
    audio.fill(&mut device, format.channels());
    let playback = |frame: usize| (0..format.channels()).map(|channel| device[frame * format.channels() + channel].abs()).collect::<Vec<_>>();
    let low_energy: f32 = heights.iter().map(|channel| playback(64)[*channel]).sum();
    let high_energy: f32 = heights.iter().map(|channel| playback(1088)[*channel]).sum();
    assert!(high_energy > low_energy * 2.5 + 0.1, "playback follows the height trajectory: {low_energy} to {high_energy}");
    assert!((high_energy - energy(&bounce, 1088)).abs() < 1e-5, "playback and bounce evaluate the same trajectory");
}

#[test]
fn stereo_and_multichannel_monitor_layouts_change_device_pcm_without_changing_the_project_output() {
    use soundcraft_model::{ChannelFormat, Clip, Route, SourceAudio, SourceId, SurroundPan, TrackKind, renderer_monitor};

    let mut s = Session::default();
    s.outputs[0].format = ChannelFormat::Surround51;
    let stereo = s.add_bus("Stereo Monitor", ChannelFormat::Stereo);
    let wide = s.add_bus("Wide Monitor", ChannelFormat::Surround51);
    for (index, (level, route)) in [(0.2, Route::Bus(stereo)), (0.4, Route::Bus(wide))].into_iter().enumerate() {
        s.pool.insert(
            SourceId(20 + index as u64),
            Arc::new(SourceAudio::new(craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![level; 512]] })),
        );
        let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some(&format!("Monitor source {index}")));
        let clip = Clip::audio(s.new_clip_id(), "Monitor source", SourceId(20 + index as u64), 0, 0, 512);
        let track = s.track_mut(track).unwrap();
        track.mixer.output = route;
        track.playlist_mut().unwrap().clips.push(clip);
    }
    // The same object session also carries a height-panned object to the project output.
    s.pool.insert(SourceId(22), Arc::new(SourceAudio::new(craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.3; 512]] })));
    let object = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Height object"));
    let object_clip = Clip::audio(s.new_clip_id(), "Height object", SourceId(22), 0, 0, 512);
    {
        let track = s.track_mut(object).unwrap();
        track.mixer.surround = Some(SurroundPan { x: 0.5, y: 0.0, z: 1.0, ..SurroundPan::default() });
        track.playlist_mut().unwrap().clips.push(object_clip);
    }
    let project_output = s.outputs.clone();
    let bounce = soundcraft_mix::render_range(&s, Range::new(0, 256), 256);

    let device_pcm = |session: &mut Session, layout| {
        renderer_monitor::set_bus(&mut session.edit, Some(layout));
        let (tx, rx) = channel();
        let mut audio = AudioState::new(rx, Arc::new(Shared::default()), Arc::new(session.clone()), 48_000.0, channel().0);
        tx.send(Cmd::Play { from: 0, end: None, looped: None }).unwrap();
        let mut out = [0.0; 512];
        audio.fill(&mut out, 2);
        out
    };
    let stereo_pcm = device_pcm(&mut s, stereo);
    let wide_pcm = device_pcm(&mut s, wide);
    let centre = std::f32::consts::FRAC_1_SQRT_2;
    assert!((stereo_pcm[200] - 0.2 * centre).abs() < 1e-3, "the stereo monitor plays its own bus: {}", stereo_pcm[200]);
    assert!((wide_pcm[200] - 0.4 * centre).abs() < 1e-3, "the multichannel monitor plays its own bus and folds to the device: {}", wide_pcm[200]);
    s.outputs[0].format = ChannelFormat::Stereo;
    assert_eq!(s.main_format(), ChannelFormat::Stereo, "the project output switches to stereo");
    assert_eq!(renderer_monitor::bus(&s).map(|bus| bus.format), Some(ChannelFormat::Surround51), "the monitor stays 5.1");
    assert_eq!(device_pcm(&mut s, wide), wide_pcm, "the object session's monitor feed does not follow the project output");
    assert_eq!(soundcraft_mix::render_range(&s, Range::new(0, 256), 256).len(), 2, "the program bounce follows the stereo project output");
    s.outputs[0].format = ChannelFormat::Surround51;
    assert_eq!(s.main_format(), ChannelFormat::Surround51, "the project output returns to 5.1");
    assert_eq!(soundcraft_mix::render_range(&s, Range::new(0, 256), 256), bounce, "the 5.1 bounce returns unchanged");
    assert_eq!(s.outputs, project_output, "the delivery paths are unchanged by monitor selection");
    assert_eq!(soundcraft_mix::render_range(&s, Range::new(0, 256), 256), bounce, "the project bounce is unaffected by the monitor layout");
}

#[test]
fn instances_arrive_with_the_session_and_leave_through_the_return_channel() {
    use soundcraft_model::{ChannelFormat, Insert, TrackKind};
    let mut s = soundcraft_model::Session::default();
    let t = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, None);
    s.track_mut(t).unwrap().mixer.inserts[1] = Some(Insert::new("clap:test.fake"));
    let s = Arc::new(s);
    let shared = Arc::new(Shared::default());
    let (tx, rx) = channel();
    let (gtx, grx) = channel();
    let mut st = AudioState::new(rx, Arc::clone(&shared), Arc::new(soundcraft_model::Session::default()), 48_000.0, gtx);
    let plugin = soundcraft_dsp::create("gain").unwrap();
    tx.send(Cmd::fixture_session(Arc::clone(&s), vec![PreparedInstance { track: t, slot: 1, id: "clap:test.fake".into(), ch: 2, plugin }])).unwrap();
    let mut out = vec![0.0f32; 256];
    st.fill(&mut out, 2);
    assert!(grx.try_recv().is_err(), "nothing retired yet");
    // A session without the insert retires the instance to the return channel.
    tx.send(Cmd::fixture_session(Arc::new(soundcraft_model::Session::default()), Vec::new())).unwrap();
    st.fill(&mut out, 2);
    assert_eq!(grx.try_recv().unwrap().len(), 1);
    // A sample-rate change rebuilds the engine without dropping plugins on this thread.
    tx.send(Cmd::fixture_session(
        Arc::clone(&s),
        vec![PreparedInstance { track: t, slot: 1, id: "clap:test.fake".into(), ch: 2, plugin: soundcraft_dsp::create("gain").unwrap() }],
    ))
    .unwrap();
    st.fill(&mut out, 2);
    let mut s44 = (*s).clone();
    s44.sample_rate = soundcraft_time::SampleRate::new(44_100).unwrap();
    tx.send(Cmd::fixture_session(Arc::new(s44), Vec::new())).unwrap();
    st.fill(&mut out, 2);
    assert_eq!(grx.try_recv().unwrap().len(), 1);
}

#[test]
fn plugin_states_are_read_without_the_audio_thread() {
    let mut side = Side::new(48_000.0, channel().1);
    let (a, b) = (TrackId(1), TrackId(2));
    side.states.insert((b, 0), Box::new(|| Some(b"b0".to_vec())));
    side.states.insert((a, soundcraft_mix::INSTRUMENT_SLOT), Box::new(|| Some(b"synth".to_vec())));
    side.states.insert((a, 3), Box::new(|| Some(b"a3".to_vec())));
    side.states.insert((a, 4), Box::new(|| None));
    let want = vec![(a, 3, b"a3".to_vec()), (a, soundcraft_mix::INSTRUMENT_SLOT, b"synth".to_vec()), (b, 0, b"b0".to_vec())];
    assert_eq!(side.capture_states(), want);
    side.forget((a, 3));
    assert_eq!(side.capture_states(), want[1..]);
}

struct Window;

impl PluginEditor for Window {
    fn open(&mut self) -> Result<(), String> {
        Ok(())
    }
    fn close(&mut self) {}
    fn is_open(&self) -> bool {
        false
    }
    fn idle(&mut self) -> Vec<(String, f32)> {
        Vec::new()
    }
}

#[test]
fn a_refused_state_is_kept_until_the_editor_opens() {
    let mut side = Side::new(48_000.0, channel().1);
    let k = (TrackId(1), 0);
    side.states.insert(k, Box::new(|| Some(b"defaults".to_vec())));
    side.editors.insert(k, Box::new(Window));
    side.refused.insert(k);
    assert!(side.capture_states().is_empty());
    side.open_editor(k).unwrap();
    assert_eq!(side.capture_states(), vec![(TrackId(1), 0, b"defaults".to_vec())]);
}

/// An editor whose plugin said its state changed (CLAP `state.mark_dirty`).
struct Dirty(bool);

impl PluginEditor for Dirty {
    fn open(&mut self) -> Result<(), String> {
        Ok(())
    }
    fn close(&mut self) {}
    fn is_open(&self) -> bool {
        true
    }
    fn idle(&mut self) -> Vec<(String, f32)> {
        Vec::new()
    }
    fn state_changed(&mut self) -> bool {
        std::mem::take(&mut self.0)
    }
}

#[test]
fn changed_states_are_reported_once_and_read_for_the_session() {
    let mut side = Side::new(48_000.0, channel().1);
    let (a, b) = (TrackId(1), TrackId(2));
    let synth = (a, soundcraft_mix::INSTRUMENT_SLOT);
    side.states.insert((a, 0), Box::new(|| Some(b"a0".to_vec())));
    side.states.insert((a, 1), Box::new(|| Some(b"a1".to_vec())));
    side.states.insert(synth, Box::new(|| Some(b"synth".to_vec())));
    side.states.insert((b, 0), Box::new(|| Some(b"b0".to_vec())));
    side.editors.insert((a, 0), Box::new(Dirty(true)));
    side.editors.insert((a, 1), Box::new(Dirty(false)));
    side.editors.insert((b, 0), Box::new(Dirty(true)));
    side.refused.insert((b, 0));
    let mut changed = side.changed_states();
    changed.sort();
    assert_eq!(changed, vec![(a, 0), (b, 0)]);
    assert!(side.changed_states().is_empty(), "each change is reported once");
    let want = vec![(a, 0, b"a0".to_vec()), (a, soundcraft_mix::INSTRUMENT_SLOT, b"synth".to_vec())];
    assert_eq!(side.capture_states_of(&[(a, 0), synth, (b, 0)]), want);
}

#[test]
fn a_state_marked_changed_while_loading_is_not_a_change() {
    let mut side = Side::new(48_000.0, channel().1);
    let k = (TrackId(1), 0);
    side.states.insert(k, Box::new(|| Some(b"loaded".to_vec())));
    side.add_editor(k, Box::new(Dirty(true)));
    assert!(side.changed_states().is_empty());
}

#[test]
fn side_creates_each_missing_instance_once() {
    use soundcraft_model::{ChannelFormat, Insert, TrackKind};
    let mut side = Side::new(48_000.0, channel().1);
    let mut s = soundcraft_model::Session::default();
    let t = s.add_track(TrackKind::Audio, ChannelFormat::Mono, None);
    s.track_mut(t).unwrap().mixer.inserts[0] = Some(Insert::new("clap:does.not.exist"));
    s.track_mut(t).unwrap().mixer.inserts[1] = Some(Insert::new("gain"));
    assert!(side.prepare(&s).is_empty(), "the plugin is not installed; built-ins stay with the engine");
    assert_eq!(side.shadow.get(&(t, 0)), Some(&("clap:does.not.exist".to_string(), 1, None, false)));
    assert!(side.prepare(&s).is_empty());
    assert_eq!(side.shadow.len(), 1, "failures are remembered, not retried every update");
    s.track_mut(t).unwrap().mixer.inserts[0] = None;
    side.prepare(&s);
    assert!(side.shadow.is_empty());
}

#[test]
fn realtime_prepares_a_new_convolution_only_when_the_response_changes() {
    use craft_audio::AudioBuffer;
    use soundcraft_model::{ChannelFormat, Insert, TrackKind};
    use soundcraft_model::{SourceAudio, SourceId};

    let mut side = Side::new(48_000.0, channel().1);
    let mut session = Session::default();
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, None);
    let source = SourceId(250);
    let mut insert = Insert::new(soundcraft_dsp::plugins::convolution::ID);
    insert.sample = Some(source);
    session.track_mut(track).unwrap().mixer.inserts[0] = Some(insert);
    let missing = side.prepare(&session);
    assert_eq!(missing[0].plugin.latency(), 0);

    let response = |gain| Arc::new(SourceAudio::new(AudioBuffer { sample_rate: 48_000, channels: vec![vec![gain]] }));
    for gain in [0.25, 0.75] {
        session.pool.insert(source, response(gain));
        let mut updated = side.prepare(&session);
        assert_eq!(updated.len(), 1);
        let plugin = &mut updated[0].plugin;
        assert!(plugin.set_param("mix", 100.0));
        let delay = plugin.latency();
        assert!(delay > 0);
        let mut input = vec![vec![0.0; delay + 1]; 2];
        input[0][0] = 1.0;
        plugin.process(&mut input, delay + 1);
        assert!((input[0][delay] - gain).abs() < 1.0e-5);
        assert!(input[1].iter().all(|sample| sample.abs() < 1.0e-6));
        assert!(side.prepare(&session).is_empty());
    }
    session.pool.remove(source);
    let cleared = side.prepare(&session);
    assert_eq!(cleared[0].plugin.latency(), 0);
}

#[test]
fn replaced_sessions_are_freed_on_the_ui_thread() {
    let shared = Arc::new(Shared::default());
    let (tx, rx) = channel();
    let (gtx, grx) = channel();
    let mut st = AudioState::new(rx, shared, Arc::new(soundcraft_model::Session::default()), 48_000.0, gtx);
    let mut side = Side::new(48_000.0, grx);
    side.return_old_sessions(&tx);
    let mut out = vec![0.0f32; 256];
    let mut watched = Vec::new();
    for _ in 0..3 * OLD_SESSIONS {
        let s = Arc::new(soundcraft_model::Session::default());
        watched.push(Arc::downgrade(&s));
        side.collect_garbage();
        tx.send(Cmd::fixture_session(s, Vec::new())).unwrap();
        st.fill(&mut out, 2);
        let replaced = watched.len().checked_sub(2).and_then(|i| watched.get(i));
        assert!(replaced.is_none_or(|w| w.strong_count() == 1), "freed on the audio thread");
    }
    side.collect_garbage();
    assert_eq!(watched.iter().filter(|w| w.strong_count() > 0).count(), 1, "only the live snapshot is left");
}

#[test]
fn looping_wraps() {
    let s = Arc::new(soundcraft_model::Session::default());
    let shared = Arc::new(Shared::default());
    let (tx, rx) = channel();
    let mut st = AudioState::new(rx, Arc::clone(&shared), s, 48_000.0, channel().0);
    tx.send(Cmd::Play { from: 0, end: None, looped: Some(Range::new(0, 1000)) }).unwrap();
    let mut out = vec![0.0f32; 20_000];
    st.fill(&mut out, 2);
    let p = shared.position.load(Ordering::Relaxed);
    assert!(p <= 1000, "position {p} should stay inside the loop");
    assert!(shared.playing.load(Ordering::Relaxed));
}

#[test]
fn locate_while_playing_drops_the_old_position_audio() {
    use soundcraft_model::{ChannelFormat, Clip, Insert, SourceAudio, SourceId, TrackKind};
    for (plugin, params) in [("compressor", &[("lookahead", 5.0), ("ratio", 1.0)][..]), ("room_reverb", &[][..])] {
        let mut s = soundcraft_model::Session::default();
        s.edit.click = false;
        let t = s.add_track(TrackKind::Audio, ChannelFormat::Mono, None);
        s.pool.insert(SourceId(5), Arc::new(SourceAudio::new(craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.5; 4800]] })));
        let id = s.new_clip_id();
        let tr = s.track_mut(t).unwrap();
        tr.playlist_mut().unwrap().clips.push(Clip::audio(id, "x", SourceId(5), 0, 0, 4800));
        let mut ins = Insert::new(plugin);
        for (k, v) in params {
            ins.params.insert((*k).into(), *v);
        }
        tr.mixer.inserts[0] = Some(ins);
        let shared = Arc::new(Shared::default());
        let (tx, rx) = channel();
        let mut st = AudioState::new(rx, Arc::clone(&shared), Arc::new(s), 48_000.0, channel().0);
        tx.send(Cmd::Play { from: 0, end: None, looped: None }).unwrap();
        let mut out = vec![0.0f32; 2 * 512];
        let mut before = 0.0f32;
        for _ in 0..9 {
            st.fill(&mut out, 2);
            before = out.iter().fold(before, |m, x| m.max(x.abs()));
        }
        assert!(before > 0.1, "{plugin}: the clip plays before the locate");
        tx.send(Cmd::Locate(1_000_000)).unwrap();
        for _ in 0..8 {
            st.fill(&mut out, 2);
            assert!(out.iter().all(|x| x.abs() < 1e-6), "{plugin}: audio from before the locate");
        }
    }
}

#[test]
fn armed_tracks_are_heard_and_metered_after_playback_stops() {
    use soundcraft_model::{ChannelFormat, TrackKind};
    let mut s = soundcraft_model::Session::default();
    let t = s.add_track(TrackKind::Audio, ChannelFormat::Mono, None);
    s.track_mut(t).unwrap().mixer.record_arm = true;
    s.track_mut(t).unwrap().mixer.input = soundcraft_model::Route::Hardware("In 1".into());
    let shared = Arc::new(Shared::default());
    let (tx, rx) = channel();
    let mut st = AudioState::new(rx, Arc::clone(&shared), Arc::new(s), 48_000.0, channel().0);
    let ring = record::InputRing::new(1, 48_000);
    tx.send(Cmd::Input(Some(Arc::clone(&ring)))).unwrap();
    tx.send(Cmd::Play { from: 0, end: Some(1000), looped: None }).unwrap();
    let mut out = vec![0.0f32; 4096];
    st.fill(&mut out, 2);
    assert!(!shared.playing.load(Ordering::Relaxed));
    ring.push(&[0.5; 4096]);
    st.fill(&mut out, 2);
    assert!(out.iter().any(|x| x.abs() > 0.1), "the input is heard");
    assert!(shared.meters.lock().unwrap().tracks.get(&t).is_some_and(|m| m.peak[0] > 0.1), "and metered");
}

/// A stopped engine with one record-enabled instrument track and a MIDI feed with one open port.
fn keyboard_session() -> (AudioState, std::sync::mpsc::Sender<Cmd>, Arc<midi::MidiFeed>, soundcraft_model::Session, TrackId) {
    use soundcraft_model::{ChannelFormat, Insert, TrackKind};
    let mut s = soundcraft_model::Session::default();
    let t = s.add_track(TrackKind::Instrument, ChannelFormat::Stereo, None);
    let tr = s.track_mut(t).unwrap();
    tr.instrument = Some(Insert::new("subtractive_synth"));
    tr.mixer.record_arm = true;
    let shared = Arc::new(Shared::default());
    let (tx, rx) = channel();
    let st = AudioState::new(rx, shared, Arc::new(s.clone()), 48_000.0, channel().0);
    let feed = Arc::new(midi::MidiFeed::default());
    feed.set_connected(1);
    tx.send(Cmd::Midi(Arc::clone(&feed))).unwrap();
    (st, tx, feed, s, t)
}

/// Runs `callbacks` device callbacks of 1024 frames; whether the last one has sound in it.
fn heard(st: &mut AudioState, callbacks: usize) -> bool {
    let mut out = vec![0.0f32; 2048];
    (0..callbacks).for_each(|_| st.fill(&mut out, 2));
    out.iter().any(|x| x.abs() > 0.003)
}

#[test]
fn stopped_midi_monitoring_can_follow_unarmed_instrument_selection() {
    use soundcraft_model::{ChannelFormat, Insert, MidiInput, TrackKind};

    let (mut state, tx, feed, mut session, first) = keyboard_session();
    feed.set_clock(1);
    let port = feed.ports().assign("Virtual Keyboard");
    let second = session.add_track(TrackKind::Instrument, ChannelFormat::Stereo, Some("Second"));
    for id in [first, second] {
        let track = session.track_mut(id).unwrap();
        track.instrument = Some(Insert::new("subtractive_synth"));
        track.mixer.record_arm = false;
        track.mixer.input = MidiInput { device: Some("Virtual Keyboard"), channel: Some(0) }.route();
    }
    session.edit.selected_tracks = vec![first];
    tx.send(Cmd::fixture_session(Arc::new(session.clone()), Vec::new())).unwrap();
    feed.receive(port, &[0x90, 60, 100]);
    assert!(!heard(&mut state, 4), "selecting a track is silent with selection monitoring disabled");

    session.edit.set_flag("options.midi_follow_selection", true);
    tx.send(Cmd::fixture_session(Arc::new(session.clone()), Vec::new())).unwrap();
    assert!(!heard(&mut state, 4), "an event discarded while disabled is not replayed");
    feed.receive(port, &[0x90, 60, 100]);
    assert!(heard(&mut state, 4));
    let peak = |state: &AudioState, id| state.mix.meters.get(&id).map_or(0.0, |meter| meter.peak[0]);
    assert!(peak(&state, first) > 0.003 && peak(&state, second) < 1e-4);

    session.edit.selected_tracks = vec![second];
    tx.send(Cmd::fixture_session(Arc::new(session.clone()), Vec::new())).unwrap();
    feed.receive(port, &[0x90, 64, 100]);
    assert!(heard(&mut state, 100));
    assert!(peak(&state, second) > 0.003 && peak(&state, first) < 1e-4, "the old target releases its held note");
    assert!(state.session.tracks.iter().all(|track| !track.mixer.record_arm));

    session.edit.selected_tracks.clear();
    tx.send(Cmd::fixture_session(Arc::new(session), Vec::new())).unwrap();
    assert!(!heard(&mut state, 4), "clearing focus ends monitoring");
    assert!(!state.mix.has_pending_live_midi(&state.session));
}

#[test]
fn virtual_audition_sounds_only_on_its_target_while_transport_is_stopped() {
    use soundcraft_mix::AuditionEvent;
    use soundcraft_model::{ChannelFormat, Insert, TrackKind};

    let (mut st, tx, feed, mut session, target) = keyboard_session();
    feed.set_connected(0);
    session.track_mut(target).unwrap().mixer.record_arm = false;
    let other = session.add_track(TrackKind::Instrument, ChannelFormat::Stereo, None);
    session.track_mut(other).unwrap().instrument = Some(Insert::new("subtractive_synth"));
    tx.send(Cmd::fixture_session(Arc::new(session), Vec::new())).unwrap();
    assert!(!heard(&mut st, 2));
    tx.send(Cmd::NoteAudition(Some(AuditionEvent { track: target, pitch: 64, velocity: 90 }))).unwrap();
    assert!(heard(&mut st, 3));
    {
        let meters = st.shared.meters.lock().unwrap();
        assert!(meters.tracks.get(&target).is_some_and(|m| m.peak[0] > 0.003));
        assert!(meters.tracks.get(&other).is_none_or(|m| m.peak[0] == 0.0));
    }
    tx.send(Cmd::NoteAudition(Some(AuditionEvent { track: target, pitch: 67, velocity: 90 }))).unwrap();
    assert!(heard(&mut st, 3));
    tx.send(Cmd::NoteAudition(None)).unwrap();
    assert!(heard(&mut st, 2), "the addressed instrument releases over more than one callback");
    assert!(!heard(&mut st, 24), "the release tail is bounded");
    assert!(!st.mix.has_pending_live_midi(&st.session));
    assert!(!st.shared.playing.load(Ordering::Relaxed));
    assert_eq!(st.shared.position.load(Ordering::Relaxed), 0);
    let mut recorded = Vec::new();
    feed.take_recorded(&mut recorded);
    assert!(recorded.is_empty());
}

#[test]
fn a_midi_keyboard_plays_and_records_through_a_record_enabled_instrument() {
    let (mut st, tx, feed, mut s, t) = keyboard_session();
    // The feed's clock stands still: an event's place does not depend on how fast the test runs.
    feed.set_clock(1);
    // Not record-enabled: the engine stays idle and the key press is not kept for later.
    s.track_mut(t).unwrap().mixer.record_arm = false;
    tx.send(Cmd::fixture_session(Arc::new(s.clone()), Vec::new())).unwrap();
    feed.receive(0, &[0x90, 60, 100]);
    assert!(!heard(&mut st, 4));
    s.track_mut(t).unwrap().mixer.record_arm = true;
    tx.send(Cmd::fixture_session(Arc::new(s), Vec::new())).unwrap();
    assert!(!heard(&mut st, 4), "the earlier key press is gone");
    feed.receive(0, &[0x90, 60, 100]);
    assert!(heard(&mut st, 4), "stopped, a record-enabled instrument plays the keyboard");
    let mut rec = Vec::new();
    feed.take_recorded(&mut rec);
    assert!(rec.is_empty(), "nothing is recorded while stopped");
    // Recording: the events come back with the position they were played at.
    tx.send(Cmd::Recording(true, 0)).unwrap();
    tx.send(Cmd::Play { from: 48_000, end: None, looped: None }).unwrap();
    let mut out = vec![0.0f32; 2048];
    st.fill(&mut out, 2);
    feed.receive(0, &[0x90, 64, 90]);
    st.fill(&mut out, 2);
    feed.receive(0, &[0x80, 64, 0]);
    st.fill(&mut out, 2);
    st.fill(&mut out, 2);
    feed.take_recorded(&mut rec);
    assert_eq!(rec.iter().map(|e| (e.status, e.data1)).collect::<Vec<_>>(), [(0x90, 64), (0x80, 64)]);
    // One callback is 1024 frames; each event arrived as its callback started.
    assert_eq!((rec[0].at, rec[1].at), (48_000 + 1024, 48_000 + 2048));
    assert_eq!(feed.take_recorded_lost(), 0);
}

#[test]
fn disabling_midi_thru_silences_the_keyboard_without_interrupting_the_take_or_clip() {
    use soundcraft_midi::{Note, Sequence};
    use soundcraft_model::{Clip, set_midi_thru_enabled};

    let (mut state, tx, feed, mut session, track) = keyboard_session();
    feed.set_clock(1);
    let clip_id = session.new_clip_id();
    // Original fixture: a single synthesized timeline note after a gap for the live key.
    let mut sequence = Sequence::default();
    sequence.notes.push(Note { pitch: 53, velocity: 100, release_velocity: 64, muted: false, channel: 0, start: 0, length: 960 });
    let instrument = session.track_mut(track).unwrap();
    instrument.mixer.input_monitor = true;
    instrument.playlist_mut().unwrap().clips.push(Clip::midi(clip_id, "Timeline note", 24_000, 24_000, sequence));
    session.edit.selected_tracks = vec![track];
    session.edit.set_flag("options.midi_follow_selection", true);
    tx.send(Cmd::fixture_session(Arc::new(session.clone()), Vec::new())).unwrap();
    feed.receive(0, &[0x90, 67, 100]);
    assert!(heard(&mut state, 4), "the armed instrument initially monitors the held key");

    set_midi_thru_enabled(&mut session.edit, false);
    tx.send(Cmd::fixture_session(Arc::new(session.clone()), Vec::new())).unwrap();
    assert!(!heard(&mut state, 40), "the previously monitored key releases without a note-off");
    feed.receive(0, &[0x90, 71, 100]);
    assert!(!heard(&mut state, 4), "arm, input monitor and selection cannot override MIDI Thru off");

    tx.send(Cmd::Recording(true, 0)).unwrap();
    tx.send(Cmd::Play { from: 0, end: None, looped: None }).unwrap();
    assert!(!heard(&mut state, 1));
    feed.receive(0, &[0x90, 73, 90]);
    assert!(!heard(&mut state, 5), "the key played during the take is silent in the timeline gap");
    feed.receive(0, &[0x80, 73, 0]);
    assert!(heard(&mut state, 22), "the existing clip plays on the same instrument");

    let mut recorded = Vec::new();
    feed.take_recorded(&mut recorded);
    assert_eq!(recorded.iter().map(|e| (e.status, e.data1)).collect::<Vec<_>>(), [(0x90, 73), (0x80, 73)]);
    assert!(recorded[0].at < recorded[1].at);
    assert_eq!(feed.take_recorded_lost(), 0);

    tx.send(Cmd::Stop).unwrap();
    tx.send(Cmd::Recording(false, 0)).unwrap();
    set_midi_thru_enabled(&mut session.edit, true);
    tx.send(Cmd::fixture_session(Arc::new(session), Vec::new())).unwrap();
    assert!(!heard(&mut state, 4), "re-enabling does not revive notes discarded while off");
    feed.receive(0, &[0x90, 71, 100]);
    assert!(heard(&mut state, 4), "new live input can be heard again");
}

#[test]
fn the_first_accepted_note_starts_a_stopped_take_at_its_armed_position() {
    use soundcraft_model::MidiInput;

    let (mut state, tx, feed, mut session, track) = keyboard_session();
    let keys = feed.ports().assign("Fixture keys");
    let other = feed.ports().assign("Fixture pads");
    session.track_mut(track).unwrap().mixer.input = MidiInput { device: Some("Fixture keys"), channel: Some(1) }.route();
    tx.send(Cmd::fixture_session(Arc::new(session), Vec::new())).unwrap();
    assert!(!heard(&mut state, 1));
    feed.set_clock(1);
    // Original synthetic input: a valid note from before arming, then non-triggering events.
    feed.receive(keys, &[0x91, 58, 100]);
    feed.set_clock(10);
    feed.begin_pass();
    let armed_at = 48_000;
    state.shared.waiting_for_midi_note.store(true, Ordering::Release);
    tx.send(Cmd::PlayOnMidi(PlaySpan { from: armed_at, end: None, looped: None })).unwrap();
    feed.receive(keys, &[0xB1, 7, 60]); // controller
    feed.receive(keys, &[0x91, 58, 0]); // note-on encoding a release
    feed.receive(other, &[0x91, 63, 100]); // another input
    feed.receive(keys, &[0x90, 63, 100]); // another channel
    let _ = heard(&mut state, 4);
    feed.set_clock(900_000);
    let _ = heard(&mut state, 4);
    assert_eq!(state.shared.position.load(Ordering::Relaxed), armed_at, "the idle time never moves the record position");
    assert!(!state.shared.playing.load(Ordering::Relaxed));
    let mut take = Vec::new();
    feed.take_recorded(&mut take);
    assert!(take.is_empty());

    feed.receive(keys, &[0x91, 67, 100]);
    feed.set_clock(905_000);
    let _ = heard(&mut state, 1);
    assert!(state.shared.playing.load(Ordering::Relaxed));
    assert!(!state.shared.waiting_for_midi_note.load(Ordering::Acquire));
    assert!(state.shared.position.load(Ordering::Relaxed) > armed_at);
    feed.set_clock(920_000);
    feed.receive(keys, &[0x81, 67, 0]);
    let _ = heard(&mut state, 1);
    feed.take_recorded(&mut take);
    assert_eq!(take.iter().map(|e| (e.status, e.data1)).collect::<Vec<_>>(), [(0x91, 67), (0x81, 67)]);
    assert_eq!(take[0].at, armed_at);
    assert!(take[1].at > take[0].at);
}

#[test]
fn a_note_arriving_before_the_callback_reads_the_wait_request_is_kept() {
    let (mut state, tx, feed, ..) = keyboard_session();
    let _ = heard(&mut state, 1);
    let first = 10_000;
    let shared = state.shared.clone();
    let input = feed.clone();
    state.before_capture = Some(Box::new(move || {
        input.set_clock(1);
        shared.waiting_for_midi_note.store(true, Ordering::Release);
        input.begin_pass();
        tx.send(Cmd::PlayOnMidi(PlaySpan { from: first, end: None, looped: None })).unwrap();
        input.receive(0, &[0x90, 71, 90]);
    }));
    let _ = heard(&mut state, 1);
    let mut take = Vec::new();
    feed.take_recorded(&mut take);
    assert!(take.iter().any(|e| e.status == 0x90 && e.data1 == 71 && e.at == first));
}

#[test]
fn stopping_before_the_first_note_cancels_the_wait_and_leaves_an_empty_take() {
    let (mut state, tx, feed, ..) = keyboard_session();
    let _ = heard(&mut state, 1);
    feed.set_clock(1);
    state.shared.waiting_for_midi_note.store(true, Ordering::Release);
    feed.begin_pass();
    tx.send(Cmd::PlayOnMidi(PlaySpan { from: 10_000, end: None, looped: None })).unwrap();
    let _ = heard(&mut state, 1);

    feed.set_clock(2);
    let pass = feed.end_pass();
    tx.send(Cmd::Stop).unwrap();
    tx.send(Cmd::Recording(false, pass)).unwrap();
    let _ = heard(&mut state, 1);
    assert!(feed.captured(pass));
    assert!(!state.shared.waiting_for_midi_note.load(Ordering::Acquire));

    feed.set_clock(3);
    feed.receive(0, &[0x90, 69, 100]);
    let _ = heard(&mut state, 4);
    assert!(!state.shared.playing.load(Ordering::Relaxed));
    let mut take = Vec::new();
    feed.take_recorded(&mut take);
    assert!(take.is_empty());
}

#[test]
fn a_full_midi_queue_releases_the_held_note_and_the_pedal_of_its_port_only() {
    // Either queue overflows: the one from the device (1024 events) and the audio thread's own
    // (256 a callback). The releases are among what is dropped.
    for flood in [midi::INCOMING, callback::MIDI_EVENTS] {
        let (mut st, _tx, feed, ..) = keyboard_session();
        // Port 0 holds one note with the pedal and one with a key; port 1 holds a key.
        for (port, msg) in [(0, [0xB0, 64, 127]), (0, [0x90, 60, 100]), (0, [0x80, 60, 0]), (0, [0x90, 64, 100]), (1, [0x90, 72, 100])] {
            feed.receive(port, &msg);
        }
        assert!(heard(&mut st, 4));
        // Port 0 floods the queue, so its note-off and pedal-up do not get through.
        for _ in 0..flood {
            feed.receive(0, &[0xB0, 1, 0]);
        }
        feed.receive(0, &[0x80, 64, 0]);
        feed.receive(0, &[0xB0, 64, 0]);
        assert!(heard(&mut st, 60), "{flood}: port 1 still holds its key");
        feed.receive(1, &[0x80, 72, 0]);
        assert!(!heard(&mut st, 60), "{flood}: port 0 holds nothing after its events were dropped");
        // The pedal went too: a new note ends with its key.
        feed.receive(0, &[0x90, 60, 100]);
        assert!(heard(&mut st, 4));
        feed.receive(0, &[0x80, 60, 0]);
        assert!(!heard(&mut st, 60), "{flood}");
    }
}

#[test]
fn a_note_on_queued_before_lost_events_is_not_played_after_the_release() {
    let (mut st, _tx, feed, ..) = keyboard_session();
    // One callback's worth: a key goes down, the flood drops its note-off.
    feed.receive(0, &[0x90, 60, 100]);
    for _ in 0..callback::MIDI_EVENTS {
        feed.receive(0, &[0xB0, 1, 0]);
    }
    feed.receive(0, &[0x80, 60, 0]);
    assert!(!heard(&mut st, 60), "the note-on went with the events that were dropped");
}

#[test]
fn keys_held_while_nothing_listens_or_the_port_closes_do_not_stay_on() {
    let (mut st, tx, feed, mut s, t) = keyboard_session();
    feed.receive(0, &[0x90, 60, 100]);
    assert!(heard(&mut st, 4));
    // The track leaves record with the key down; its note-off comes while nothing listens.
    s.track_mut(t).unwrap().mixer.record_arm = false;
    tx.send(Cmd::fixture_session(Arc::new(s.clone()), Vec::new())).unwrap();
    heard(&mut st, 2);
    feed.receive(0, &[0x80, 60, 0]);
    heard(&mut st, 2);
    s.track_mut(t).unwrap().mixer.record_arm = true;
    tx.send(Cmd::fixture_session(Arc::new(s), Vec::new())).unwrap();
    assert!(!heard(&mut st, 60), "the note does not come back");
    // The device is unplugged with a key down: no note-off will come.
    feed.receive(0, &[0x90, 62, 100]);
    assert!(heard(&mut st, 4));
    feed.port_lost(0);
    assert!(!heard(&mut st, 60));
}

#[test]
fn lost_midi_input_is_written_into_the_take() {
    let (mut st, tx, feed, ..) = keyboard_session();
    tx.send(Cmd::Recording(true, 0)).unwrap();
    tx.send(Cmd::Play { from: 0, end: None, looped: None }).unwrap();
    feed.receive(0, &[0x90, 60, 100]);
    heard(&mut st, 2);
    for _ in 0..midi::INCOMING {
        feed.receive(0, &[0xB0, 1, 0]);
    }
    feed.receive(0, &[0x80, 60, 0]);
    heard(&mut st, 2);
    let mut rec = Vec::new();
    feed.take_recorded(&mut rec);
    let lost: Vec<&midi::RecordedMidi> = rec.iter().filter(|e| e.is_lost()).collect();
    assert_eq!(lost.iter().map(|e| e.port).collect::<Vec<_>>(), [0], "one entry for the port that lost input");
    assert_eq!((rec[0].status, rec[0].data1), (0x90, 60));
    assert!(lost[0].at >= rec[0].at, "the held note ends at or after its start");
    assert!(!rec.iter().any(|e| e.status == 0x80), "its note-off was among the dropped events");
    assert!(feed.dropped() > 0);
}

#[test]
fn live_midi_keeps_its_order_and_its_time_at_another_device_rate() {
    // The device runs at 96 kHz, the session at 48 kHz: a callback of 1024 device frames is 512
    // session frames, and that is the delay every event gets.
    let (_, tx, feed, s, _) = keyboard_session();
    feed.set_clock(1);
    let shared = Arc::new(Shared::default());
    let (tx2, rx) = channel();
    drop(tx);
    let mut st = AudioState::new(rx, shared, Arc::new(s), 96_000.0, channel().0);
    tx2.send(Cmd::Midi(Arc::clone(&feed))).unwrap();
    tx2.send(Cmd::Recording(true, 0)).unwrap();
    tx2.send(Cmd::Play { from: 10_000, end: None, looped: None }).unwrap();
    let mut out = vec![0.0f32; 2048];
    st.fill(&mut out, 2);
    for note in [60, 62, 64, 65] {
        feed.receive(0, &[0x90, note, 100]);
    }
    for _ in 0..3 {
        st.fill(&mut out, 2);
    }
    let mut rec = Vec::new();
    feed.take_recorded(&mut rec);
    assert_eq!(rec.iter().map(|e| e.data1).collect::<Vec<_>>(), [60, 62, 64, 65], "in the order they arrived");
    assert!(rec.windows(2).all(|w| w[0].at <= w[1].at), "and in time order: {rec:?}");
    // They arrived as the second callback started, at 10 000 + 512.
    assert!(rec.iter().all(|e| e.at == 10_000 + 512), "{rec:?}");
}

#[test]
fn the_last_device_going_away_during_a_record_pass_is_written_into_the_take() {
    let (mut st, tx, feed, ..) = keyboard_session();
    tx.send(Cmd::Recording(true, 0)).unwrap();
    tx.send(Cmd::Play { from: 0, end: None, looped: None }).unwrap();
    feed.receive(0, &[0xB0, 64, 127]);
    feed.receive(0, &[0x90, 60, 100]);
    assert!(heard(&mut st, 4));
    // Unplugged with the key and the pedal down: no port is open any more.
    feed.port_lost(0);
    feed.set_connected(0);
    assert!(!heard(&mut st, 60), "nothing is left sounding");
    let mut rec = Vec::new();
    feed.take_recorded(&mut rec);
    let lost: Vec<&midi::RecordedMidi> = rec.iter().filter(|e| e.is_lost()).collect();
    assert_eq!(lost.iter().map(|e| e.port).collect::<Vec<_>>(), [0], "once, for the port that went");
    assert!(lost[0].at >= rec[1].at, "the note that was held ends there");
    // Playing on without a device adds nothing to the take.
    heard(&mut st, 10);
    rec.clear();
    feed.take_recorded(&mut rec);
    assert!(rec.is_empty());
}

#[test]
fn a_note_played_just_before_stop_is_in_the_take_and_the_end_of_the_pass_is_acknowledged() {
    let (mut st, tx, feed, ..) = keyboard_session();
    feed.set_clock(1);
    tx.send(Cmd::Recording(true, 0)).unwrap();
    tx.send(Cmd::Play { from: 0, end: None, looped: None }).unwrap();
    let mut out = vec![0.0f32; 2048];
    st.fill(&mut out, 2);
    // The key goes down, and Stop arrives before the audio thread runs again: the note has not
    // been played yet (it waits out its delay), but it belongs to the pass.
    feed.receive(0, &[0x90, 60, 100]);
    let pass = feed.end_pass();
    tx.send(Cmd::Stop).unwrap();
    tx.send(Cmd::Recording(false, pass)).unwrap();
    let mut rec = Vec::new();
    feed.take_recorded(&mut rec);
    assert!(rec.is_empty() && !feed.captured(pass), "the audio thread has not seen the stop yet");
    st.fill(&mut out, 2);
    assert!(feed.captured(pass), "it says when everything up to the stop is written down");
    feed.take_recorded(&mut rec);
    // The pass stopped at 1024, where its range ends: the key is the last thing inside it.
    assert_eq!(rec.iter().map(|e| (e.status, e.data1, e.at)).collect::<Vec<_>>(), [(0x90, 60, 1023)]);
    assert_eq!(feed.stopped_at(pass), Some(1024), "the answer says where the pass stopped");
    // What is played after the stop is not part of it.
    feed.receive(0, &[0x80, 60, 0]);
    st.fill(&mut out, 2);
    rec.clear();
    feed.take_recorded(&mut rec);
    assert!(rec.is_empty());
}

#[test]
fn the_recorded_position_does_not_move_with_the_size_of_later_callbacks() {
    let (mut st, tx, feed, ..) = keyboard_session();
    feed.set_clock(1);
    tx.send(Cmd::Recording(true, 0)).unwrap();
    tx.send(Cmd::Play { from: 0, end: None, looped: None }).unwrap();
    let (mut long, mut short) = (vec![0.0f32; 2048], vec![0.0f32; 256]);
    st.fill(&mut long, 2);
    // Arrives before a callback of 1024 frames, so it is due 1024 frames later; the callbacks
    // that follow are 128 frames long.
    feed.receive(0, &[0x90, 60, 100]);
    st.fill(&mut long, 2);
    let mut rec = Vec::new();
    feed.take_recorded(&mut rec);
    assert_eq!(rec.len(), 1, "written down when it is taken, not when it is played");
    assert_eq!(rec[0].at, 1024);
    let mut sounded = false;
    for _ in 0..40 {
        st.fill(&mut short, 2);
        sounded |= short.iter().any(|x| x.abs() > 0.003);
    }
    assert!(sounded, "and it is still played");
    feed.take_recorded(&mut rec);
    assert_eq!(rec.len(), 1, "once");
}

#[test]
fn more_events_than_a_callback_can_play_are_still_all_recorded() {
    let (mut st, tx, feed, ..) = keyboard_session();
    tx.send(Cmd::Recording(true, 0)).unwrap();
    tx.send(Cmd::Play { from: 0, end: None, looped: None }).unwrap();
    let mut out = vec![0.0f32; 2048];
    st.fill(&mut out, 2);
    feed.receive(0, &[0x90, 60, 100]);
    for _ in 0..callback::MIDI_EVENTS {
        feed.receive(0, &[0xB0, 1, 0]);
    }
    feed.receive(0, &[0x80, 60, 0]);
    st.fill(&mut out, 2);
    let mut rec = Vec::new();
    feed.take_recorded(&mut rec);
    assert_eq!(rec.len(), callback::MIDI_EVENTS + 2, "the take has them all");
    assert!(!rec.iter().any(|e| e.is_lost()), "nothing is missing from it, so it is not marked incomplete");
    assert_eq!((rec[0].status, rec.last().unwrap().status), (0x90, 0x80));
    assert!(!heard(&mut st, 60), "what could not be played ended the port's notes");
}

#[test]
fn what_a_port_sends_after_it_lost_input_is_kept_and_follows_the_loss_in_the_take() {
    let (mut st, tx, feed, ..) = keyboard_session();
    tx.send(Cmd::Recording(true, 0)).unwrap();
    tx.send(Cmd::Play { from: 0, end: None, looped: None }).unwrap();
    heard(&mut st, 1);
    // A key goes down, the port loses its input (the device is replugged: the key's release
    // will not come), and the device then plays another key. All before the next callback.
    feed.receive(0, &[0x90, 60, 100]);
    std::thread::sleep(std::time::Duration::from_millis(2));
    feed.port_lost(0);
    std::thread::sleep(std::time::Duration::from_millis(2));
    feed.receive(0, &[0x90, 64, 100]);
    assert!(heard(&mut st, 60), "the key pressed after the loss plays, and is still held");
    let mut rec = Vec::new();
    feed.take_recorded(&mut rec);
    assert_eq!(
        rec.iter().map(|e| (e.status, e.data1)).collect::<Vec<_>>(),
        [(0x90, 60), (midi::RecordedMidi::LOST, 0), (0x90, 64)],
        "the loss ends the first note in the take, not the one played after it"
    );
    assert!(rec.windows(2).all(|w| w[0].at <= w[1].at), "{rec:?}");
    // Only that second key is down: its release leaves nothing sounding.
    feed.receive(0, &[0x80, 64, 0]);
    assert!(!heard(&mut st, 60), "the key from before the loss was not played after the release");
}

#[test]
fn the_age_of_a_midi_event_is_counted_at_the_transport_speed() {
    let (_, tx, feed, s, _) = keyboard_session();
    drop(tx);
    // Half speed: the playhead covers 24 000 session frames a second.
    let shared = Arc::new(Shared { speed: AtomicU32::new(500), ..Shared::default() });
    let (tx, rx) = channel();
    let mut st = AudioState::new(rx, shared, Arc::new(s), 48_000.0, channel().0);
    tx.send(Cmd::Midi(Arc::clone(&feed))).unwrap();
    tx.send(Cmd::Recording(true, 0)).unwrap();
    tx.send(Cmd::Play { from: 48_000, end: None, looped: None }).unwrap();
    let mut out = vec![0.0f32; 2048];
    st.fill(&mut out, 2);
    // The event waits 20 ms for its callback: 480 session frames at half speed, not 960.
    let before = std::time::Instant::now();
    feed.receive(0, &[0x90, 60, 100]);
    std::thread::sleep(std::time::Duration::from_millis(20));
    st.fill(&mut out, 2);
    let waited = before.elapsed().as_secs_f64();
    let mut rec = Vec::new();
    feed.take_recorded(&mut rec);
    assert_eq!(rec.len(), 1);
    // The second callback starts at 48 000 + 512 (1024 device frames at half speed).
    let at = 48_000 + 512;
    let oldest = at - (waited * 24_000.0).ceil() as i64 - 1;
    assert!((oldest..=at - 480).contains(&rec[0].at), "{} is not within {oldest}..={}", rec[0].at, at - 480);
}

#[test]
fn loop_recording_says_in_the_take_where_the_loop_went_round() {
    let (mut st, tx, feed, ..) = keyboard_session();
    // The feed's clock stands still, so every event is taken at the very start of its callback.
    feed.set_clock(1);
    // The loop is four callbacks long.
    tx.send(Cmd::Recording(true, 0)).unwrap();
    tx.send(Cmd::Play { from: 0, end: None, looped: Some(Range::new(0, 4096)) }).unwrap();
    let mut out = vec![0.0f32; 2048];
    st.fill(&mut out, 2);
    // A key goes down at about 1024 in the first round and up at about 2048 in the second: later
    // on the timeline, but a round apart.
    feed.receive(0, &[0x90, 60, 100]);
    for _ in 0..5 {
        st.fill(&mut out, 2);
    }
    feed.receive(0, &[0x80, 60, 0]);
    st.fill(&mut out, 2);
    let mut rec = Vec::new();
    feed.take_recorded(&mut rec);
    assert_eq!(rec.iter().map(|e| e.status).collect::<Vec<_>>(), [0x90, midi::RecordedMidi::WRAP, 0x80]);
    assert!(rec[1].is_wrap() && !rec[1].is_lost());
    assert_eq!((rec[0].at, rec[2].at), (1024, 2048), "{rec:?}");
    // A key pressed while the playhead stands at the end of the loop stays inside the loop: just
    // before its end, in the round that is ending, or at its start, after the mark. Never at
    // the end itself, where the take would leave it out.
    st.fill(&mut out, 2);
    feed.receive(0, &[0x90, 62, 100]);
    st.fill(&mut out, 2);
    st.fill(&mut out, 2);
    rec.clear();
    feed.take_recorded(&mut rec);
    assert_eq!(rec.iter().filter(|e| e.is_wrap()).count(), 1, "the loop went round once: {rec:?}");
    let key = rec.iter().position(|e| e.status == 0x90).unwrap();
    let before_the_mark = key == 0;
    assert_eq!(rec.len(), 2, "{rec:?}");
    assert!(if before_the_mark { (4096 - 64..4096).contains(&rec[key].at) } else { rec[key].at == 0 }, "{rec:?}");
}

#[test]
fn the_late_answer_to_an_earlier_pass_does_not_end_the_wait_for_a_later_one() {
    let (mut st, tx, feed, ..) = keyboard_session();
    let mut out = vec![0.0f32; 2048];
    // Two passes end before the audio thread runs; it then sees only the first Stop.
    let (first, second) = (feed.end_pass(), feed.end_pass());
    tx.send(Cmd::Recording(false, first)).unwrap();
    st.fill(&mut out, 2);
    assert!(feed.captured(first) && !feed.captured(second), "the second pass is not written down yet");
    tx.send(Cmd::Recording(false, second)).unwrap();
    st.fill(&mut out, 2);
    assert!(feed.captured(second));
    // Switching recording off without a pass (a session reset) answers nobody.
    let third = feed.end_pass();
    tx.send(Cmd::Recording(false, 0)).unwrap();
    st.fill(&mut out, 2);
    assert!(!feed.captured(third));
}

#[test]
fn one_ports_loss_does_not_take_along_what_another_port_sent_before_it() {
    let (mut st, tx, feed, ..) = keyboard_session();
    tx.send(Cmd::Recording(true, 0)).unwrap();
    tx.send(Cmd::Play { from: 0, end: None, looped: None }).unwrap();
    heard(&mut st, 1);
    let pause = || std::thread::sleep(std::time::Duration::from_millis(2));
    // Port 0 loses its input and then plays a new key. After that port 1 loses its input, with
    // a key down. All within one callback.
    feed.receive(0, &[0x90, 60, 100]);
    pause();
    feed.port_lost(0);
    pause();
    feed.receive(0, &[0x90, 64, 100]);
    feed.receive(1, &[0x90, 72, 100]);
    pause();
    feed.port_lost(1);
    assert!(heard(&mut st, 60), "port 0's key from after its own loss plays: port 1's later loss is not its loss");
    let mut rec = Vec::new();
    feed.take_recorded(&mut rec);
    let lost = midi::RecordedMidi::LOST;
    assert_eq!(
        rec.iter().map(|e| (e.port, e.status, e.data1)).collect::<Vec<_>>(),
        [(0, 0x90, 60), (0, lost, 0), (0, 0x90, 64), (1, 0x90, 72), (1, lost, 0)],
        "each port's mark is where that port lost its input"
    );
    assert!(rec.windows(2).all(|w| w[0].at <= w[1].at), "{rec:?}");
    // Only port 0's second key sounds: its release leaves nothing.
    feed.receive(0, &[0x80, 64, 0]);
    assert!(!heard(&mut st, 60));
}

#[test]
fn a_loss_met_in_the_queue_is_not_taken_for_a_second_loss_by_the_next_callback() {
    // `late`: the port's flag is raised after the callback has read the flags (it drains the
    // queue meanwhile, and a new note gets in), so only the next callback sees it.
    for late in [false, true] {
        let (mut st, tx, feed, ..) = keyboard_session();
        tx.send(Cmd::Recording(true, 0)).unwrap();
        tx.send(Cmd::Play { from: 0, end: None, looped: None }).unwrap();
        heard(&mut st, 1);
        // Port 1 fills the queue, and a release of port 0 does not fit.
        for _ in 0..midi::INCOMING {
            feed.receive(1, &[0xB0, 1, 0]);
        }
        feed.receive(0, &[0x80, 60, 0]);
        let flag = if late { feed.take_lost() } else { 0 };
        // The queue is drained down to a few events, and port 0 plays a new key.
        assert_eq!(std::iter::from_fn(|| feed.next()).take(midi::INCOMING - 8).count(), midi::INCOMING - 8);
        std::thread::sleep(std::time::Duration::from_millis(2));
        feed.receive(0, &[0x90, 64, 100]);
        heard(&mut st, 1);
        feed.put_back_lost(flag);
        assert!(heard(&mut st, 60), "late {late}: the key pressed after the loss is still held");
        let mut rec = Vec::new();
        feed.take_recorded(&mut rec);
        let port0: Vec<(u8, u8)> = rec.iter().filter(|e| e.port == 0).map(|e| (e.status, e.data1)).collect();
        assert_eq!(port0, [(midi::RecordedMidi::LOST, 0), (0x90, 64)], "late {late}: one mark, before the new key");
        feed.receive(0, &[0x80, 64, 0]);
        assert!(!heard(&mut st, 60), "late {late}");
    }
}

#[test]
fn a_loop_pass_stopped_at_the_end_of_the_loop_does_not_start_another_round() {
    let (mut st, tx, feed, ..) = keyboard_session();
    tx.send(Cmd::Recording(true, 0)).unwrap();
    tx.send(Cmd::Play { from: 0, end: None, looped: Some(Range::new(0, 4096)) }).unwrap();
    let mut out = vec![0.0f32; 2048];
    st.fill(&mut out, 2);
    feed.receive(0, &[0x90, 60, 100]);
    // Three more callbacks: the playhead stands exactly at the end of the loop.
    for _ in 0..3 {
        st.fill(&mut out, 2);
    }
    assert_eq!(st.shared.position.load(Ordering::Relaxed), 4096);
    // Another key, and Stop, before the audio thread runs again.
    feed.receive(0, &[0x90, 62, 100]);
    let pass = feed.end_pass();
    tx.send(Cmd::Stop).unwrap();
    tx.send(Cmd::Recording(false, pass)).unwrap();
    st.fill(&mut out, 2);
    assert!(feed.captured(pass));
    let mut rec = Vec::new();
    feed.take_recorded(&mut rec);
    // The loop never went round, and the take does not say it did: with a mark, the first key
    // (held to the stop at the loop end) would count as held into a second round.
    assert_eq!(rec.iter().map(|e| (e.status, e.data1)).collect::<Vec<_>>(), [(0x90, 60), (0x90, 62)], "{rec:?}");
    assert!(rec.iter().all(|e| e.at < 4096), "both keys are inside the loop: {rec:?}");
    assert_eq!(st.shared.position.load(Ordering::Relaxed), 4096, "the pass stopped at the loop end");
    assert_eq!(feed.stopped_at(pass), Some(4096), "and the answer says so");
}

#[test]
fn a_pass_stays_owed_through_a_stalled_callback_whatever_the_devices_do() {
    let (mut st, tx, feed, ..) = keyboard_session();
    let mut out = vec![0.0f32; 2048];
    assert!(!feed.pass_owed());
    // Pass A records a key; then its only device is unplugged, and Stop follows.
    tx.send(Cmd::Recording(true, 0)).unwrap();
    tx.send(Cmd::Play { from: 0, end: None, looped: None }).unwrap();
    st.fill(&mut out, 2);
    feed.receive(0, &[0x90, 60, 100]);
    st.fill(&mut out, 2);
    feed.port_lost(0);
    feed.set_connected(0);
    let a = feed.end_pass();
    tx.send(Cmd::Stop).unwrap();
    tx.send(Cmd::Recording(false, a)).unwrap();
    // The audio callback stalls: it has not seen the Stop. The device comes back and a key is
    // played. Pass A is still owed, so pass B must not start: this key would be written down
    // with pass A's state, at pass A's position.
    assert!(feed.pass_owed() && !feed.captured(a));
    feed.set_connected(1);
    feed.receive(0, &[0x90, 72, 100]);
    assert!(feed.pass_owed(), "a device coming back changes nothing");
    // The callback runs again: pass A is confirmed, and only then may B start.
    st.fill(&mut out, 2);
    assert!(feed.captured(a) && !feed.pass_owed());
    let mut rec = Vec::new();
    feed.take_recorded(&mut rec);
    // What reached the take belongs to pass A (the UI clears it when B starts).
    assert!(rec.iter().all(|e| e.at <= 2048), "{rec:?}");
    tx.send(Cmd::Recording(true, 0)).unwrap();
    tx.send(Cmd::Play { from: 96_000, end: None, looped: None }).unwrap();
    st.fill(&mut out, 2);
    feed.receive(0, &[0x90, 74, 100]);
    st.fill(&mut out, 2);
    rec.clear();
    feed.take_recorded(&mut rec);
    assert_eq!(rec.iter().map(|e| e.data1).collect::<Vec<_>>(), [74]);
    assert!(rec[0].at >= 96_000, "pass B's key is at pass B's position: {}", rec[0].at);
    // An engine that is replaced no longer owes its passes.
    let b = feed.end_pass();
    assert!(feed.pass_owed());
    feed.forgive_passes();
    assert!(!feed.pass_owed() && feed.captured(b));
    assert_eq!(feed.stopped_at(b), None, "nobody said where that pass stopped");
}

#[test]
fn a_loop_pass_says_where_it_stopped_with_its_answer_not_where_the_engine_is_later() {
    let (mut st, tx, feed, ..) = keyboard_session();
    feed.set_clock(1);
    tx.send(Cmd::Recording(true, 0)).unwrap();
    tx.send(Cmd::Play { from: 0, end: None, looped: Some(Range::new(0, 4096)) }).unwrap();
    let mut out = vec![0.0f32; 2048];
    // Three callbacks: the playhead is at 3072, one callback before the loop end. A key is held.
    st.fill(&mut out, 2);
    feed.receive(0, &[0x90, 60, 100]);
    st.fill(&mut out, 2);
    st.fill(&mut out, 2);
    // Recording ends while playback goes on: in the callback that hears of it the loop goes
    // round, with recording off, so no mark of that round is in the take.
    let pass = feed.end_pass();
    assert_eq!(feed.stopped_at(pass), None, "not confirmed yet");
    tx.send(Cmd::Recording(false, pass)).unwrap();
    st.fill(&mut out, 2);
    st.fill(&mut out, 2);
    assert!(feed.captured(pass));
    let mut rec = Vec::new();
    feed.take_recorded(&mut rec);
    assert_eq!(rec.iter().map(|e| (e.status, e.at)).collect::<Vec<_>>(), [(0x90, 1024)], "no round is marked: {rec:?}");
    // The engine is in the next round by now. The stop that goes with the take is in the first.
    assert_eq!(st.shared.position.load(Ordering::Relaxed), 1024);
    assert_eq!(feed.stopped_at(pass), Some(3072));
}

#[test]
fn what_is_played_after_stop_is_not_in_the_take_however_late_the_audio_thread_hears_of_it() {
    let (mut st, tx, feed, ..) = keyboard_session();
    tx.send(Cmd::Recording(true, 0)).unwrap();
    tx.send(Cmd::Play { from: 0, end: None, looped: None }).unwrap();
    let mut out = vec![0.0f32; 2048];
    st.fill(&mut out, 2);
    // A controller before Stop and a key after it, both before the audio thread runs again
    // (playback goes on: only recording ends). The key is the only thing that can sound.
    feed.set_clock(1_000);
    feed.receive(0, &[0xB0, 1, 64]);
    feed.set_clock(2_000);
    let pass = feed.end_pass();
    feed.set_clock(3_000);
    feed.receive(0, &[0x90, 62, 100]);
    tx.send(Cmd::Recording(false, pass)).unwrap();
    st.fill(&mut out, 2);
    assert!(feed.captured(pass));
    let mut rec = Vec::new();
    feed.take_recorded(&mut rec);
    assert_eq!(rec.iter().map(|e| (e.status, e.data1)).collect::<Vec<_>>(), [(0xB0, 1)], "the key from after the Stop is not recorded");
    assert!(heard(&mut st, 4), "but it is played");
}

#[test]
fn a_note_that_arrives_between_the_queue_being_read_and_the_stop_is_in_the_take() {
    let (mut st, tx, feed, ..) = keyboard_session();
    feed.set_clock(1);
    tx.send(Cmd::Recording(true, 0)).unwrap();
    tx.send(Cmd::Play { from: 0, end: None, looped: None }).unwrap();
    let mut out = vec![0.0f32; 2048];
    st.fill(&mut out, 2);
    // The callback has read the MIDI queue (empty). Before it reads its commands a key goes
    // down and Stop follows: the key was played before the Stop, so the pass is not confirmed
    // without it.
    let ended = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let (f, tx2, e) = (Arc::clone(&feed), tx.clone(), Arc::clone(&ended));
    st.before_commands = Some(Box::new(move || {
        if e.load(Ordering::Relaxed) == 0 {
            f.receive(0, &[0x90, 60, 100]);
            let pass = f.end_pass();
            e.store(pass, Ordering::Relaxed);
            let _ = tx2.send(Cmd::Recording(false, pass));
        }
    }));
    st.fill(&mut out, 2);
    let pass = ended.load(Ordering::Relaxed);
    assert!(pass != 0 && feed.captured(pass), "confirmed in the same callback");
    let mut rec = Vec::new();
    feed.take_recorded(&mut rec);
    assert_eq!(rec.iter().map(|e| (e.status, e.data1, e.at)).collect::<Vec<_>>(), [(0x90, 60, 1023)]);
    assert!(feed.stopped_at(pass).is_some_and(|stop| rec[0].at < stop), "inside the range that ends at the stop");
}

#[test]
fn a_port_closed_after_its_overflow_keeps_a_mark_for_each_loss() {
    let (mut st, tx, feed, ..) = keyboard_session();
    tx.send(Cmd::Recording(true, 0)).unwrap();
    tx.send(Cmd::Play { from: 0, end: None, looped: None }).unwrap();
    heard(&mut st, 1);
    // Port 1 fills the queue, and a release of port 0 does not fit.
    feed.set_clock(1_000);
    for _ in 0..midi::INCOMING {
        feed.receive(1, &[0xB0, 1, 0]);
    }
    feed.receive(0, &[0x80, 60, 0]);
    // The queue is drained down to a few events, port 0 plays a new key (the mark of the
    // overflow goes in ahead of it), and then port 0 is unplugged. All before the next callback.
    assert_eq!(std::iter::from_fn(|| feed.next()).take(midi::INCOMING - 8).count(), midi::INCOMING - 8);
    feed.set_clock(2_000);
    feed.receive(0, &[0x90, 64, 100]);
    feed.set_clock(3_000);
    feed.port_lost(0);
    feed.set_clock(4_000);
    assert!(!heard(&mut st, 60), "the key from before the port went is not left sounding");
    let mut rec = Vec::new();
    feed.take_recorded(&mut rec);
    let lost = midi::RecordedMidi::LOST;
    let port0: Vec<(u8, u8)> = rec.iter().filter(|e| e.port == 0).map(|e| (e.status, e.data1)).collect();
    assert_eq!(port0, [(lost, 0), (0x90, 64), (lost, 0)], "the new key ends where the port went, not at the end of the take");
    assert!(rec.windows(2).all(|w| w[0].at <= w[1].at), "{rec:?}");
}

#[test]
fn a_loss_told_by_the_ports_flag_is_not_written_again_when_its_mark_arrives() {
    let (mut st, tx, feed, ..) = keyboard_session();
    tx.send(Cmd::Recording(true, 0)).unwrap();
    tx.send(Cmd::Play { from: 0, end: None, looped: None }).unwrap();
    heard(&mut st, 1);
    // Port 1 fills the queue, and a release of port 0 does not fit. Nothing more arrives before
    // the callback: it learns of the loss from the port's flag.
    feed.set_clock(1_000);
    for _ in 0..midi::INCOMING {
        feed.receive(1, &[0xB0, 1, 0]);
    }
    feed.receive(0, &[0x80, 60, 0]);
    heard(&mut st, 1);
    // The mark of that overflow gets into the queue only now, ahead of the next event.
    feed.set_clock(2_000);
    feed.receive(0, &[0x90, 64, 100]);
    heard(&mut st, 1);
    let mut rec = Vec::new();
    feed.take_recorded(&mut rec);
    let lost = midi::RecordedMidi::LOST;
    let port0 = |rec: &[midi::RecordedMidi]| rec.iter().filter(|e| e.port == 0).map(|e| (e.status, e.data1)).collect::<Vec<_>>();
    assert_eq!(port0(&rec), [(lost, 0), (0x90, 64)], "one mark for one loss");
    // Another loss of the same port is another mark.
    feed.set_clock(3_000);
    feed.port_lost(0);
    heard(&mut st, 1);
    rec.clear();
    feed.take_recorded(&mut rec);
    assert_eq!(port0(&rec), [(lost, 0)]);
}

#[test]
fn a_release_taken_by_a_shorter_callback_is_not_played_before_its_note_on() {
    let (mut st, _tx, feed, ..) = keyboard_session();
    feed.set_clock(1);
    let (mut long, mut mid, mut short) = (vec![0.0f32; 1536], vec![0.0f32; 512], vec![0.0f32; 256]);
    // 768 frames: two blocks of 512 are rendered, and 256 frames wait for the next callback.
    st.fill(&mut long, 2);
    // The key goes down before a callback of 256 frames, which plays those frames and renders
    // nothing: the note-on is still waiting, 256 frames from due.
    feed.receive(0, &[0x90, 60, 100]);
    st.fill(&mut mid, 2);
    // The key goes up before a callback of 128 frames. Counted from that callback alone the
    // release would be due first, the instrument would ignore it, and the note would stay on.
    feed.receive(0, &[0x80, 60, 0]);
    // What the engine is handed, block by block (a callback that renders nothing leaves the
    // last block's list in place: the same list twice is one block).
    let mut handed: Vec<Vec<u8>> = Vec::new();
    for _ in 0..500 {
        st.fill(&mut short, 2);
        let block: Vec<u8> = st.mix.midi.iter().map(|e| e.status).collect();
        if !block.is_empty() && handed.last() != Some(&block) {
            handed.push(block);
        }
    }
    assert_eq!(handed.concat(), [0x90, 0x80], "both reach the instrument, the note-on first");
    assert!(st.mix.midi.windows(2).all(|w| w[0].offset <= w[1].offset));
    let sounding = (0..40).any(|_| {
        st.fill(&mut short, 2);
        short.iter().any(|x| x.abs() > 0.003)
    });
    assert!(!sounding, "the note ended with its release");
}

#[test]
fn multiple_loop_wraps_in_one_callback_are_all_delivered_to_the_take() {
    let (mut st, tx, feed, ..) = keyboard_session();
    let looped = Range::new(0, 128);
    tx.send(Cmd::Recording(true, 0)).unwrap();
    tx.send(Cmd::Play { from: 0, end: None, looped: Some(looped) }).unwrap();
    let mut out = vec![0.0; 2048];
    st.fill(&mut out, 2);
    st.fill(&mut out, 2);
    let mut recorded = Vec::new();
    feed.take_recorded(&mut recorded);
    assert_eq!(recorded.iter().filter(|event| event.is_wrap()).count(), 7);
}

#[test]
fn a_short_loop_that_goes_round_several_times_in_a_callback_marks_one_round_between_two_events_a_round_apart() {
    let (mut st, tx, feed, ..) = keyboard_session();
    // The loop is 128 frames, a callback 512: four rounds to a callback.
    tx.send(Cmd::Recording(true, 0)).unwrap();
    tx.send(Cmd::Play { from: 0, end: None, looped: Some(Range::new(0, 128)) }).unwrap();
    let mut out = vec![0.0f32; 1024];
    feed.set_clock(0);
    st.fill(&mut out, 2);
    assert_eq!(st.shared.position.load(Ordering::Relaxed), 128, "the playhead stands at the loop end, after three rounds");
    // A key goes down 160 frames before the next callback (in the round before the last, at
    // about 96) and up 112 frames before it (in the last round, at about 16).
    feed.set_clock(16_667);
    feed.receive(0, &[0x90, 60, 100]);
    feed.set_clock(17_667);
    feed.receive(0, &[0x80, 60, 0]);
    feed.set_clock(20_000);
    st.fill(&mut out, 2);
    let mut rec = Vec::new();
    feed.take_recorded(&mut rec);
    let wrap = midi::RecordedMidi::WRAP;
    // The rounds before the key press come first; one round lies between press and release, so
    // the note is the end of the loop and its start, not the whole loop.
    assert_eq!(rec.iter().map(|e| e.status).collect::<Vec<_>>(), [wrap, wrap, 0x90, wrap, 0x80], "{rec:?}");
    assert!((95..=98).contains(&rec[2].at) && (15..=18).contains(&rec[4].at), "{rec:?}");
}

#[test]
fn a_note_played_before_the_transport_stop_is_in_the_take_when_the_end_of_the_pass_comes_a_callback_later() {
    let (mut st, tx, feed, ..) = keyboard_session();
    feed.set_clock(1);
    tx.send(Cmd::Recording(true, 0)).unwrap();
    tx.send(Cmd::Play { from: 0, end: None, looped: None }).unwrap();
    let mut out = vec![0.0f32; 2048];
    st.fill(&mut out, 2);
    // The callback has read the MIDI queue. A key goes down, and the transport is stopped: that
    // command is read in this callback, the one that ends the pass only in the next.
    let (f, tx2) = (Arc::clone(&feed), tx.clone());
    let mut once = true;
    st.before_commands = Some(Box::new(move || {
        if std::mem::take(&mut once) {
            f.receive(0, &[0x90, 60, 100]);
            let _ = tx2.send(Cmd::Stop);
        }
    }));
    st.fill(&mut out, 2);
    let pass = feed.end_pass();
    tx.send(Cmd::Recording(false, pass)).unwrap();
    st.fill(&mut out, 2);
    assert!(feed.captured(pass));
    let mut rec = Vec::new();
    feed.take_recorded(&mut rec);
    assert_eq!(rec.iter().map(|e| (e.status, e.data1, e.at)).collect::<Vec<_>>(), [(0x90, 60, 1023)]);
    assert_eq!(feed.stopped_at(pass), Some(1024), "the key is inside the range that ends at the stop");
}

#[test]
fn what_is_played_after_record_is_in_the_take_before_the_audio_thread_hears_of_the_pass() {
    let (mut st, tx, feed, ..) = keyboard_session();
    // Playing, not recording.
    tx.send(Cmd::Play { from: 0, end: None, looped: None }).unwrap();
    let mut out = vec![0.0f32; 2048];
    st.fill(&mut out, 2);
    // A key before Record and one after it, both before the audio thread runs again.
    feed.set_clock(1_000);
    feed.receive(0, &[0x90, 60, 100]);
    feed.set_clock(2_000);
    feed.begin_pass();
    tx.send(Cmd::Recording(true, 0)).unwrap();
    feed.set_clock(3_000);
    feed.receive(0, &[0x90, 62, 100]);
    st.fill(&mut out, 2);
    // The pass goes on as usual, and the next one does not start early.
    feed.receive(0, &[0x80, 62, 0]);
    st.fill(&mut out, 2);
    let mut rec = Vec::new();
    feed.take_recorded(&mut rec);
    assert_eq!(rec.iter().map(|e| (e.status, e.data1)).collect::<Vec<_>>(), [(0x90, 62), (0x80, 62)], "not the key from before Record");
    tx.send(Cmd::Recording(false, 0)).unwrap();
    st.fill(&mut out, 2);
    feed.receive(0, &[0x90, 64, 100]);
    st.fill(&mut out, 2);
    rec.clear();
    feed.take_recorded(&mut rec);
    assert!(rec.is_empty(), "{rec:?}");
}

#[test]
fn an_overflow_before_stop_is_in_the_take_when_the_port_closes_after_it() {
    let (mut st, tx, feed, ..) = keyboard_session();
    tx.send(Cmd::Recording(true, 0)).unwrap();
    tx.send(Cmd::Play { from: 0, end: None, looped: None }).unwrap();
    feed.set_clock(500);
    feed.receive(0, &[0x90, 60, 100]);
    heard(&mut st, 2);
    // Port 1 fills the queue and port 0's release does not fit. Stop. Then port 0 is unplugged,
    // before the audio thread has run: its time of loss is now after the Stop.
    feed.set_clock(1_000);
    for _ in 0..midi::INCOMING {
        feed.receive(1, &[0xB0, 1, 0]);
    }
    feed.receive(0, &[0x80, 60, 0]);
    feed.set_clock(2_000);
    let pass = feed.end_pass();
    feed.set_clock(3_000);
    feed.port_lost(0);
    tx.send(Cmd::Recording(false, pass)).unwrap();
    heard(&mut st, 1);
    assert!(feed.captured(pass));
    let mut rec = Vec::new();
    feed.take_recorded(&mut rec);
    let port0: Vec<(u8, u8)> = rec.iter().filter(|e| e.port == 0).map(|e| (e.status, e.data1)).collect();
    assert_eq!(port0, [(0x90, 60), (midi::RecordedMidi::LOST, 0)], "the dropped release is marked: the take is not complete");
}

#[test]
fn a_session_at_another_sample_rate_is_rendered_at_that_rate_from_the_callback_that_installs_it() {
    let (mut st, tx, ..) = keyboard_session();
    let mut out = vec![0.0f32; 2048];
    st.fill(&mut out, 2);
    // The device runs at 48 kHz. A 96 kHz session takes two session frames to a device frame.
    let s = soundcraft_model::Session::new("t", soundcraft_time::SampleRate::new(96_000).unwrap());
    tx.send(Cmd::fixture_session(Arc::new(s), Vec::new())).unwrap();
    tx.send(Cmd::Play { from: 0, end: None, looped: None }).unwrap();
    st.fill(&mut out, 2);
    assert_eq!(st.shared.position.load(Ordering::Relaxed), 2048, "1024 device frames");
}

#[test]
fn a_speed_change_during_a_callback_does_not_split_what_it_renders_at_from_what_it_keeps() {
    let (mut st, tx, feed, ..) = keyboard_session();
    feed.set_clock(0);
    tx.send(Cmd::Recording(true, 0)).unwrap();
    tx.send(Cmd::Play { from: 0, end: None, looped: None }).unwrap();
    let mut out = vec![0.0f32; 2048];
    st.fill(&mut out, 2);
    assert_eq!(st.shared.position.load(Ordering::Relaxed), 1024);
    // Half speed is asked for while the callback runs, after it has read the speed.
    let shared = Arc::clone(&st.shared);
    st.before_commands = Some(Box::new(move || shared.speed.store(500, Ordering::Relaxed)));
    st.fill(&mut out, 2);
    st.before_commands = None;
    // It rendered at full speed, the speed it read...
    assert_eq!(st.shared.position.load(Ordering::Relaxed), 2048);
    // ...and that is the speed the next callback counts the age of an event at: 10 ms is 480
    // frames at full speed, though half speed is in force by then.
    feed.receive(0, &[0x90, 60, 100]);
    feed.set_clock(10_000);
    st.fill(&mut out, 2);
    let mut rec = Vec::new();
    feed.take_recorded(&mut rec);
    assert_eq!(rec.iter().map(|e| e.at).collect::<Vec<_>>(), [2048 - 480]);
    assert_eq!(st.shared.position.load(Ordering::Relaxed), 2048 + 512, "half speed from the callback after");
}

#[test]
fn what_was_played_before_record_stays_out_of_the_take_when_it_is_taken_in_after_the_start_command() {
    let (mut st, tx, feed, ..) = keyboard_session();
    tx.send(Cmd::Play { from: 0, end: None, looped: None }).unwrap();
    let mut out = vec![0.0f32; 2048];
    st.fill(&mut out, 2);
    // The callback has read the MIDI queue. A key goes down, then Record: the callback reads
    // the start command now, and takes the key in only with its next run, while recording.
    let (f, tx2) = (Arc::clone(&feed), tx.clone());
    let mut once = true;
    st.before_commands = Some(Box::new(move || {
        if std::mem::take(&mut once) {
            f.set_clock(1_000);
            f.receive(0, &[0x90, 60, 100]);
            f.set_clock(2_000);
            f.begin_pass();
            let _ = tx2.send(Cmd::Recording(true, 0));
        }
    }));
    st.fill(&mut out, 2);
    feed.set_clock(3_000);
    feed.receive(0, &[0x90, 62, 100]);
    st.fill(&mut out, 2);
    let mut rec = Vec::new();
    feed.take_recorded(&mut rec);
    assert_eq!(rec.iter().map(|e| (e.status, e.data1)).collect::<Vec<_>>(), [(0x90, 62)], "only the key from after Record");
}

#[test]
fn the_stop_cutoff_holds_before_the_stop_command_arrives() {
    let (mut st, tx, feed, ..) = keyboard_session();
    tx.send(Cmd::Recording(true, 0)).unwrap();
    tx.send(Cmd::Play { from: 0, end: None, looped: None }).unwrap();
    let mut out = vec![0.0f32; 2048];
    st.fill(&mut out, 2);
    // The pass is ended; the command that says so has not reached the audio thread when it
    // takes in a key played after that.
    feed.set_clock(1_000);
    let pass = feed.end_pass();
    feed.set_clock(2_000);
    feed.receive(0, &[0x90, 60, 100]);
    st.fill(&mut out, 2);
    let mut rec = Vec::new();
    feed.take_recorded(&mut rec);
    assert!(rec.is_empty() && !feed.captured(pass), "{rec:?}");
    // Once the pass is confirmed, the cutoff is gone: the next pass records.
    tx.send(Cmd::Recording(false, pass)).unwrap();
    st.fill(&mut out, 2);
    assert!(feed.captured(pass));
    tx.send(Cmd::Recording(true, 0)).unwrap();
    st.fill(&mut out, 2);
    feed.set_clock(3_000);
    feed.receive(0, &[0x90, 62, 100]);
    st.fill(&mut out, 2);
    feed.take_recorded(&mut rec);
    assert_eq!(rec.iter().map(|e| e.data1).collect::<Vec<_>>(), [62]);
}

#[test]
fn a_close_met_through_the_mark_of_an_earlier_overflow_is_not_a_second_loss_when_its_flag_comes() {
    let (mut st, tx, feed, ..) = keyboard_session();
    tx.send(Cmd::Recording(true, 0)).unwrap();
    tx.send(Cmd::Play { from: 0, end: None, looped: None }).unwrap();
    heard(&mut st, 1);
    // Port 0 overflows, plays on (the mark of the overflow goes into the queue), and is closed.
    feed.set_clock(1_000);
    for _ in 0..midi::INCOMING {
        feed.receive(1, &[0xB0, 1, 0]);
    }
    feed.receive(0, &[0x80, 60, 0]);
    assert_eq!(std::iter::from_fn(|| feed.next()).take(midi::INCOMING - 8).count(), midi::INCOMING - 8);
    feed.set_clock(2_000);
    feed.receive(0, &[0x90, 64, 100]);
    feed.set_clock(3_000);
    feed.port_lost(0);
    heard(&mut st, 1);
    // The flag of the close reaches the audio thread a callback late (it was raised while the
    // queue was being read). By then a new connection of the port plays a key.
    feed.put_back_lost(soundcraft_mix::midi_port_bit(0));
    feed.set_clock(4_000);
    feed.receive(0, &[0x90, 67, 100]);
    assert!(heard(&mut st, 60), "the key of the new connection is not ended by the old close");
    let mut rec = Vec::new();
    feed.take_recorded(&mut rec);
    let lost = midi::RecordedMidi::LOST;
    let port0: Vec<(u8, u8)> = rec.iter().filter(|e| e.port == 0).map(|e| (e.status, e.data1)).collect();
    assert_eq!(port0, [(lost, 0), (0x90, 64), (lost, 0), (0x90, 67)], "one mark for the overflow, one for the close");
}

#[test]
fn two_overflows_of_one_port_in_one_callback_each_keep_their_mark() {
    let (mut st, tx, feed, ..) = keyboard_session();
    tx.send(Cmd::Recording(true, 0)).unwrap();
    tx.send(Cmd::Play { from: 0, end: None, looped: None }).unwrap();
    heard(&mut st, 1);
    let drain = |left: usize| {
        let take = midi::INCOMING - left;
        assert_eq!(std::iter::from_fn(|| feed.next()).take(take).count(), take);
    };
    // Port 1 fills the queue and a release of port 0 does not fit. The audio thread is part of
    // the way through the queue (500 events are left) when port 0 plays a new key: the mark of
    // the overflow goes in ahead of it.
    feed.set_clock(1_000);
    for _ in 0..midi::INCOMING {
        feed.receive(1, &[0xB0, 1, 0]);
    }
    feed.receive(0, &[0x80, 60, 0]);
    drain(500);
    feed.set_clock(2_000);
    feed.receive(0, &[0x90, 64, 100]);
    // The queue fills again, and the release of that key does not fit either. The audio thread
    // reads on a little (it has not reached the first mark), and the next message puts the
    // second mark in: both marks are in the queue of one callback.
    feed.set_clock(3_000);
    for _ in 0..midi::INCOMING - 502 {
        feed.receive(1, &[0xB0, 1, 0]);
    }
    feed.receive(0, &[0x80, 64, 0]);
    assert_eq!(feed.dropped(), 2);
    for _ in 0..100 {
        feed.next();
    }
    feed.set_clock(4_000);
    feed.receive(1, &[0xB0, 1, 0]);
    feed.set_clock(5_000);
    heard(&mut st, 1);
    let mut rec = Vec::new();
    feed.take_recorded(&mut rec);
    let lost = midi::RecordedMidi::LOST;
    let port0: Vec<(u8, u8)> = rec.iter().filter(|e| e.port == 0).map(|e| (e.status, e.data1)).collect();
    assert_eq!(port0, [(lost, 0), (0x90, 64), (lost, 0)], "both marks, and the key between them ends at the second");
}

#[test]
fn what_is_played_as_playback_runs_to_its_end_is_in_the_take_and_what_follows_is_not() {
    let (mut st, tx, feed, ..) = keyboard_session();
    feed.set_clock(1_000);
    // Playback ends by itself at 1536, in the second callback.
    tx.send(Cmd::Recording(true, 0)).unwrap();
    tx.send(Cmd::Play { from: 0, end: Some(1536), looped: None }).unwrap();
    let mut out = vec![0.0f32; 2048];
    st.fill(&mut out, 2);
    // A key goes down after the second callback has read the MIDI queue, before playback
    // reaches the end in it.
    let f = Arc::clone(&feed);
    let mut once = true;
    st.before_commands = Some(Box::new(move || {
        if std::mem::take(&mut once) {
            f.receive(0, &[0x90, 60, 100]);
        }
    }));
    st.fill(&mut out, 2);
    assert!(!st.shared.playing.load(Ordering::Relaxed), "playback has run out");
    // Another key after that, before the UI has noticed and ended the pass.
    feed.set_clock(2_000);
    feed.receive(0, &[0x90, 62, 100]);
    st.fill(&mut out, 2);
    let pass = feed.end_pass();
    tx.send(Cmd::Recording(false, pass)).unwrap();
    st.fill(&mut out, 2);
    assert!(feed.captured(pass));
    let mut rec = Vec::new();
    feed.take_recorded(&mut rec);
    assert_eq!(rec.iter().map(|e| (e.status, e.data1)).collect::<Vec<_>>(), [(0x90, 60)], "the key from before the end, not the one after");
    // It was played as playback ran out, and that is where it is: the time the audio thread
    // stood still after that does not move it back.
    assert_eq!(rec[0].at, 1535);
}

#[test]
fn a_pass_begun_while_the_queue_is_being_read_records_from_when_it_began() {
    let (mut st, tx, feed, ..) = keyboard_session();
    tx.send(Cmd::Play { from: 0, end: None, looped: None }).unwrap();
    let mut out = vec![0.0f32; 2048];
    st.fill(&mut out, 2);
    // The callback has seen that no pass is begun. Before it takes the queue in, a key goes
    // down, Record is pressed, and another key goes down.
    let (f, tx2) = (Arc::clone(&feed), tx.clone());
    let mut once = true;
    st.before_capture = Some(Box::new(move || {
        if std::mem::take(&mut once) {
            f.set_clock(1_000);
            f.receive(0, &[0x90, 60, 100]);
            f.set_clock(2_000);
            f.begin_pass();
            let _ = tx2.send(Cmd::Recording(true, 0));
            f.set_clock(3_000);
            f.receive(0, &[0x90, 62, 100]);
        }
    }));
    st.fill(&mut out, 2);
    let mut rec = Vec::new();
    feed.take_recorded(&mut rec);
    assert_eq!(rec.iter().map(|e| (e.status, e.data1)).collect::<Vec<_>>(), [(0x90, 62)], "the key from after Record, not the one before");
}

#[test]
fn an_overflow_before_stop_whose_mark_never_came_is_in_the_take_though_an_older_mark_shows_a_later_close() {
    let (mut st, tx, feed, ..) = keyboard_session();
    tx.send(Cmd::Recording(true, 0)).unwrap();
    tx.send(Cmd::Play { from: 0, end: None, looped: None }).unwrap();
    heard(&mut st, 1);
    // Port 0 overflows, and plays a key while the audio thread is part of the way through the
    // queue: the mark of that overflow is in the queue, ahead of the key.
    feed.set_clock(1_000);
    for _ in 0..midi::INCOMING {
        feed.receive(1, &[0xB0, 1, 0]);
    }
    feed.receive(0, &[0x80, 60, 0]);
    assert_eq!(std::iter::from_fn(|| feed.next()).take(midi::INCOMING - 500).count(), midi::INCOMING - 500);
    feed.set_clock(2_000);
    feed.receive(0, &[0x90, 64, 100]);
    // The queue fills again and the key's release is dropped. Nothing more arrives, so that
    // overflow has no mark in the queue. Stop; and then the port is closed.
    feed.set_clock(3_000);
    for _ in 0..midi::INCOMING - 502 {
        feed.receive(1, &[0xB0, 1, 0]);
    }
    feed.receive(0, &[0x80, 64, 0]);
    feed.set_clock(3_500);
    let pass = feed.end_pass();
    feed.set_clock(4_000);
    feed.port_lost(0);
    tx.send(Cmd::Recording(false, pass)).unwrap();
    heard(&mut st, 1);
    assert!(feed.captured(pass));
    let mut rec = Vec::new();
    feed.take_recorded(&mut rec);
    let lost = midi::RecordedMidi::LOST;
    let port0: Vec<(u8, u8)> = rec.iter().filter(|e| e.port == 0).map(|e| (e.status, e.data1)).collect();
    assert_eq!(port0, [(lost, 0), (0x90, 64), (lost, 0)], "the key whose release was dropped has its end");
}

#[test]
fn a_loss_in_a_pass_begun_while_the_queue_is_being_read_is_written_into_the_take() {
    let (mut st, tx, feed, ..) = keyboard_session();
    tx.send(Cmd::Play { from: 0, end: None, looped: None }).unwrap();
    let mut out = vec![0.0f32; 2048];
    st.fill(&mut out, 2);
    // The callback has seen that no pass is begun. Before it takes the queue in: a port is
    // lost (not part of the pass), Record, a key goes down, and its port is lost.
    let (f, tx2) = (Arc::clone(&feed), tx.clone());
    let mut once = true;
    st.before_capture = Some(Box::new(move || {
        if std::mem::take(&mut once) {
            f.set_clock(1_000);
            f.port_lost(1);
            f.set_clock(2_000);
            f.begin_pass();
            let _ = tx2.send(Cmd::Recording(true, 0));
            f.set_clock(3_000);
            f.receive(0, &[0x90, 62, 100]);
            f.set_clock(4_000);
            f.port_lost(0);
        }
    }));
    st.fill(&mut out, 2);
    let mut rec = Vec::new();
    feed.take_recorded(&mut rec);
    let lost = midi::RecordedMidi::LOST;
    assert_eq!(
        rec.iter().map(|e| (e.port, e.status, e.data1)).collect::<Vec<_>>(),
        [(0, 0x90, 62), (0, lost, 0)],
        "the key ends where its port went"
    );
}

#[test]
fn a_pass_started_and_ended_by_the_commands_of_one_callback_keeps_what_was_played_in_it() {
    let (mut st, tx, feed, ..) = keyboard_session();
    tx.send(Cmd::Play { from: 0, end: None, looped: None }).unwrap();
    let mut out = vec![0.0f32; 2048];
    st.fill(&mut out, 2);
    // Record while playing. After the callback has read the MIDI queue, a key goes down and
    // recording is ended: both commands are read by this one callback.
    feed.set_clock(1_000);
    feed.begin_pass();
    tx.send(Cmd::Recording(true, 0)).unwrap();
    let ended = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let (f, tx2, e) = (Arc::clone(&feed), tx.clone(), Arc::clone(&ended));
    st.before_commands = Some(Box::new(move || {
        if e.load(Ordering::Relaxed) == 0 {
            f.set_clock(2_000);
            f.receive(0, &[0x90, 60, 100]);
            f.set_clock(3_000);
            let pass = f.end_pass();
            e.store(pass, Ordering::Relaxed);
            let _ = tx2.send(Cmd::Recording(false, pass));
        }
    }));
    st.fill(&mut out, 2);
    let pass = ended.load(Ordering::Relaxed);
    assert!(pass != 0 && feed.captured(pass));
    let mut rec = Vec::new();
    feed.take_recorded(&mut rec);
    assert_eq!(rec.iter().map(|e| (e.status, e.data1)).collect::<Vec<_>>(), [(0x90, 60)]);
    // The next callback is outside any pass.
    st.before_commands = None;
    feed.set_clock(4_000);
    feed.receive(0, &[0x90, 62, 100]);
    st.fill(&mut out, 2);
    rec.clear();
    feed.take_recorded(&mut rec);
    assert!(rec.is_empty(), "{rec:?}");
}

#[test]
fn stopping_or_locating_releases_notes_held_on_an_external_program_destination() {
    use soundcraft_midi::{Note, Sequence};
    use soundcraft_model::{ChannelFormat, Clip, MidiProgramOutput, Session, TrackKind, set_midi_program_output};

    let mut session = Session::default();
    let track = session.add_track(TrackKind::Midi, ChannelFormat::Mono, Some("External"));
    let mut sequence = Sequence::default();
    sequence.notes.push(Note { start: 0, length: 240_000, pitch: 60, channel: 0, velocity: 100, release_velocity: 64, muted: false });
    let clip = Clip::midi(session.new_clip_id(), "Held", 0, 240_000, sequence);
    session.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(clip);
    assert!(set_midi_program_output(
        &mut session,
        track,
        Some(&MidiProgramOutput { destination: "Fixture synth".into(), channel: 1, bank: [0, 0], program: 0 })
    ));
    let session = Arc::new(session);
    let (player, mut callback) = Player::callback_fixture(Arc::clone(&session));
    let mut receiver = player.program_receiver_fixture("Fixture synth");
    player.update_session(Arc::clone(&session));
    let mut out = [0.0; 1024];
    let mut heard = Vec::new();
    player.play(0, None, None);
    for _ in 0..4 {
        callback(&mut out);
        heard.extend(receiver());
    }
    assert!(heard.iter().any(|message| message[0] == 0x90), "the note reached the destination: {heard:?}");
    assert!(!heard.iter().any(|message| message[0] == 0xB0 && message[1] == 123), "starting playback does not release a live note: {heard:?}");

    player.stop();
    callback(&mut out);
    let stopped = receiver();
    assert!(
        stopped.contains(&vec![0xB0, 64, 0]) && stopped.contains(&vec![0xB0, 123, 0]),
        "stopping releases sustain and sounding notes: {stopped:?}"
    );

    player.play(0, None, None);
    heard.clear();
    for _ in 0..4 {
        callback(&mut out);
        heard.extend(receiver());
    }
    assert!(heard.iter().any(|message| message[0] == 0x90), "the note sounds again: {heard:?}");
    player.locate(0);
    callback(&mut out);
    let located = receiver();
    assert!(
        located.contains(&vec![0xB0, 64, 0]) && located.contains(&vec![0xB0, 123, 0]),
        "locating releases sustain and sounding notes: {located:?}"
    );

    // Muting the only track on a port closes that port. The note it is holding must still be
    // released, even though the muted track no longer contributes a destination to the timeline.
    player.play(0, None, None);
    heard.clear();
    for _ in 0..4 {
        callback(&mut out);
        heard.extend(receiver());
    }
    assert!(heard.iter().any(|message| message[0] == 0x90), "the note sounds again: {heard:?}");
    let mut muted = (*session).clone();
    muted.track_mut(track).unwrap().mixer.mute = true;
    player.update_session(Arc::new(muted));
    let released = receiver();
    assert!(
        released.contains(&vec![0xB0, 64, 0]) && released.contains(&vec![0xB0, 123, 0]),
        "muting the sounding track releases its notes before the port closes: {released:?}"
    );
}

#[test]
fn a_generated_asset_preview_from_the_engine_reaches_only_its_cue_pair() {
    use soundcraft_engine::TransportRequest;
    use soundcraft_model::{ChannelFormat, Clip, OutputPath, SourceAudio, SourceId, TrackKind};
    use soundcraft_time::Range;

    let mut session = Session::default();
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Program"));
    session.pool.insert(
        SourceId(7),
        Arc::new(SourceAudio::new(craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.2; 512], vec![0.2; 512]] })),
    );
    let clip = Clip::audio(session.new_clip_id(), "Program", SourceId(7), 0, 0, 512);
    session.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(clip);
    session.outputs.push(OutputPath { name: "Cue".into(), first_channel: 2, format: ChannelFormat::Stereo });
    let mut engine = soundcraft_engine::Engine::new(session);
    engine.execute("setup.io_audition_output", &serde_json::json!({"output":"Cue"})).unwrap();
    engine.execute("edit.select", &serde_json::json!({"tracks":[track],"start":0,"end":256})).unwrap();
    engine.execute("audiosuite.preview", &serde_json::json!({"process":"signal_generator","params":{"freq":440.0}})).unwrap();
    let Some(TransportRequest::OfflinePreview(preview)) = engine.transport_requests.last() else { panic!("the generated preview is queued") };
    assert_eq!(preview.audition, Some((2, 2)));
    assert!(preview.processed.channels.iter().flatten().any(|sample| sample.abs() > 1e-4));

    let session = Arc::new(engine.session().clone());
    let (player, mut callback) = Player::callback_fixture_with_channels(Arc::clone(&session), 4);
    player.play(0, None, None);
    let mut out = [0.0; 4 * 256];
    callback(&mut out);
    assert!((out[0] - 0.2).abs() < 1e-5 && (out[1] - 0.2).abs() < 1e-5, "the program is on the main output");
    assert_eq!((out[2], out[3]), (0.0, 0.0));

    assert!(player.play_offline_preview_on(&preview.processed, &preview.dry, preview.bypass, preview.audition));
    callback(&mut out);
    let at = 4 * 200;
    assert!((out[at] - 0.2).abs() < 1e-5 && (out[at + 1] - 0.2).abs() < 1e-5, "the generated audition leaves the main output alone");
    assert!(out[at + 2].abs() > 0.01 && out[at + 3].abs() > 0.01, "the generated tone is audible on its cue pair");
    let bounce = soundcraft_mix::render_range(&session, Range::new(0, 256), 256);
    assert!(bounce[0].iter().all(|sample| (sample - 0.2).abs() < 1e-5), "the project bounce contains no audition");
}

#[test]
fn a_dedicated_audition_output_plays_on_its_pair_while_the_main_mix_keeps_playing() {
    use soundcraft_model::{ChannelFormat, Clip, SourceAudio, SourceId, TrackKind};
    use soundcraft_time::Range;

    let mut session = Session::default();
    let track = session.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Tone"));
    session.pool.insert(
        SourceId(1),
        Arc::new(SourceAudio::new(craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.2; 512], vec![0.2; 512]] })),
    );
    let clip = Clip::audio(session.new_clip_id(), "Tone", SourceId(1), 0, 0, 512);
    session.track_mut(track).unwrap().playlist_mut().unwrap().clips.push(clip);
    let session = Arc::new(session);
    let (player, mut callback) = Player::callback_fixture_with_channels(Arc::clone(&session), 4);
    player.play(0, None, None);
    let mut out = [0.0; 4 * 256];
    callback(&mut out);
    assert!((out[0] - 0.2).abs() < 1e-5 && (out[1] - 0.2).abs() < 1e-5, "the main mix is on output 1-2: {out:?}");
    assert_eq!((out[2], out[3]), (0.0, 0.0));

    let preview = craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.4; 256], vec![-0.3; 256]] };
    assert!(player.play_offline_preview_on(&preview, &preview, false, Some((2, 2))));
    callback(&mut out);
    let at = 4 * 200;
    assert!((out[at] - 0.2).abs() < 1e-5 && (out[at + 1] - 0.2).abs() < 1e-5, "the audition leaves the main mix alone");
    assert!((out[at + 2] - 0.4).abs() < 1e-5 && (out[at + 3] + 0.3).abs() < 1e-5, "the preview is on the dedicated pair");

    let bounce = soundcraft_mix::render_range(&session, Range::new(0, 256), 256);
    assert!(bounce[0].iter().all(|sample| (sample - 0.2).abs() < 1e-5), "the bounce contains the project, not the preview");
}

#[test]
fn a_reopened_surround_session_monitors_on_the_remapped_pair_without_changing_delivery() {
    use soundcraft_model::{ChannelFormat, Clip, FileFormat, OutputPath, Route, TrackKind, io_paths};
    use soundcraft_time::Range;

    let mut engine = soundcraft_engine::Engine::default();
    engine.execute("setup.main_format", &serde_json::json!({"format":"5.1"})).unwrap();
    let session = engine.session_mut();
    session.outputs = vec![
        OutputPath { name: "Studio 5.1".into(), first_channel: 0, format: ChannelFormat::Surround51 },
        OutputPath { name: "Laptop stereo".into(), first_channel: 0, format: ChannelFormat::Stereo },
    ];
    let master = session.add_track(TrackKind::Master, ChannelFormat::Surround51, Some("Monitor"));
    let delivery = session.add_track(TrackKind::Audio, ChannelFormat::Surround51, Some("Delivery"));
    for id in [master, delivery] {
        session.track_mut(id).unwrap().mixer.output = Route::Hardware("Studio 5.1".into());
    }
    let program = session.add_track(TrackKind::Audio, ChannelFormat::Surround51, Some("Program"));
    let source = soundcraft_engine::io::add_source(
        session,
        "Surround channels",
        craft_audio::AudioBuffer { sample_rate: 48_000, channels: [0.1, 0.2, 0.4, 0.0, 0.0, 0.0].map(|gain| vec![gain; 512]).into() },
        None,
        FileFormat::Wav,
    );
    let clip = Clip::audio(session.new_clip_id(), "Surround channels", source, 0, 0, 512);
    session.track_mut(program).unwrap().playlist_mut().unwrap().clips.push(clip);
    let bounce_before = soundcraft_mix::render_range(session, Range::new(0, 256), 256);
    let (bundle, _) = soundcraft_engine::io::session_bundle(session).unwrap();

    let mut reopened = soundcraft_engine::Engine::default();
    assert!(soundcraft_engine::io::open_session_bytes(&mut reopened, "Studio session", &bundle).unwrap().is_empty());
    reopened.execute("setup.io_monitor_remap", &serde_json::json!({"output":"Laptop stereo"})).unwrap();
    let session = Arc::new(reopened.session().clone());
    assert_eq!(session.track(delivery).unwrap().mixer.output, Route::Hardware("Studio 5.1".into()));
    let bounce_after = soundcraft_mix::render_range(&session, Range::new(0, 256), 256);
    assert_eq!(bounce_before, bounce_after);
    let expected = soundcraft_mix::fold_down_stereo(ChannelFormat::Surround51, &bounce_after);
    let (player, mut playback) = Player::callback_fixture_with_channels(Arc::clone(&session), 2);
    player.play(0, None, None);
    let mut stereo_pcm = [0.0; 512];
    playback(&mut stereo_pcm);
    for (i, expected) in expected.iter().enumerate() {
        assert!(expected[200] > 0.1 && (stereo_pcm[400 + i] - expected[200]).abs() < 1e-5);
    }

    // A non-default pair, with physical order reversed, must receive the same logical stereo feed.
    let mut session = (*session).clone();
    session.outputs[1].first_channel = 2;
    io_paths::set_output_order(&mut session.edit, "Laptop stereo", &[1, 0]);
    let (player, mut playback) = Player::callback_fixture_with_channels(Arc::new(session), 4);
    player.play(0, None, None);
    let mut pcm = [0.0; 1024];
    playback(&mut pcm);
    assert_eq!(&pcm[800..802], &[0.0, 0.0], "the default pair does not leak the monitor signal");
    assert!((pcm[802] - expected[1][200]).abs() < 1e-5 && (pcm[803] - expected[0][200]).abs() < 1e-5);
}

#[test]
fn a_loaded_headphone_calibration_changes_only_binaural_monitoring_of_an_authored_object() {
    use serde_json::json;
    use soundcraft_model::{
        ChannelFormat, Clip, FileFormat, SurroundPan, TrackKind,
        renderer_monitor::{Downmix, Profile},
    };

    let folder = soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "soundcraft-headphone-calibration").unwrap();
    let file = folder.join("personal.json");
    std::fs::write(&file, r#"{"version":1,"interaural_delay_us":450,"ear_trim_db":[-6.0,3.0]}"#).unwrap();
    let calibration = soundcraft_engine::io::read_headphone_profile(&file).unwrap();
    std::fs::write(&file, r#"{"version":1,"interaural_delay_us":10000,"ear_trim_db":[0.0,0.0]}"#).unwrap();
    assert!(soundcraft_engine::io::read_headphone_profile(&file).is_err());
    std::fs::write(&file, [b' '; 4097]).unwrap();
    assert!(soundcraft_engine::io::read_headphone_profile(&file).is_err());

    let mut engine = soundcraft_engine::Engine::default();
    let session = engine.session_mut();
    session.outputs[0].format = ChannelFormat::Surround71;
    let object = session.add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Authored impulse"));
    let mut pcm = vec![0.0; 512];
    pcm[20] = 0.35;
    let source = soundcraft_engine::io::add_source(
        session,
        "Impulse",
        craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![pcm] },
        None,
        FileFormat::Wav,
    );
    let clip = Clip::audio(session.new_clip_id(), "Impulse", source, 0, 0, 512);
    let track = session.track_mut(object).unwrap();
    track.mixer.surround = Some(SurroundPan { x: -1.0, y: 1.0, z: 0.0, ..SurroundPan::default() });
    track.playlist_mut().unwrap().clips.push(clip);
    session.edit.set_flag(&format!("object.{object}"), true);
    Profile { downmix: Downmix::Binaural, ..Profile::default() }.store(&mut session.edit);
    let original = session.to_json().unwrap();
    let export = |engine: &mut soundcraft_engine::Engine, name: &str| {
        let path = folder.join(name);
        engine.execute("file.export_adm", &json!({"path":path,"tracks":[object],"start":0,"end":512})).unwrap();
        let preview = engine.execute("file.preview_adm", &json!({"path":path})).unwrap();
        assert_eq!(preview["objects"], 1);
        (preview["tracks"].clone(), std::fs::read(path).unwrap())
    };
    let before = export(&mut engine, "before.wav");
    let (player, mut callback) = Player::callback_fixture_with_channels(engine.session_arc(), 2);
    let mut render = || {
        let mut pcm = [0.0; 512];
        player.play(0, None, None);
        callback(&mut pcm);
        pcm
    };
    let standard = render();
    player.set_headphone_profile(Some(calibration));
    let personal = render();
    let arrival = |pcm: &[f32], ear: usize| pcm.chunks_exact(2).position(|frame| frame[ear].abs() > 1e-4).unwrap();
    assert!(arrival(&personal, 1) < arrival(&standard, 1), "shorter delay brings the far-ear arrival forward");
    let near = arrival(&standard, 0) * 2;
    assert!(personal[near].abs() < standard[near].abs(), "left ear gain correction reduces the near impulse");
    player.set_headphone_profile(None);
    assert_eq!(render(), standard, "clearing calibration restores the default response");

    assert_eq!(engine.session().to_json().unwrap(), original, "calibration never mutates the authored object");
    assert_eq!(export(&mut engine, "after.wav"), before, "export metadata and samples are unchanged");
    std::fs::remove_dir_all(folder).unwrap();
}
