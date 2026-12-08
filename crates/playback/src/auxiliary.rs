//! Optional stereo host endpoints bridged to the primary callbacks. Each direction owns one
//! independent driver stream. A bounded FIFO crosses its clock domain without blocking either
//! device. Only equal nominal rates are accepted. Under/overruns use silence/drop old frames.
use crate::{AudioConfig, devices};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::collections::VecDeque;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

pub use soundcraft_model::io_paths::{AUX_FIRST, AUX_WIDTH};
const CAPACITY: usize = 4096;

pub(crate) struct Queue(Mutex<VecDeque<[f32; 2]>>);

impl Queue {
    fn new() -> Self {
        Self(Mutex::new(VecDeque::with_capacity(CAPACITY)))
    }

    pub(crate) fn push(&self, frames: impl Iterator<Item = [f32; 2]>) {
        if let Ok(mut queue) = self.0.try_lock() {
            for frame in frames {
                if queue.len() >= CAPACITY {
                    queue.pop_front();
                }
                queue.push_back(frame.map(|value| if value.is_finite() { value } else { 0.0 }));
            }
        }
    }

    pub(crate) fn read(&self, mut put: impl FnMut(usize, [f32; 2]), frames: usize) {
        let mut data = self.0.try_lock().ok();
        for index in 0..frames {
            put(index, data.as_mut().and_then(|queue| queue.pop_front()).unwrap_or([0.0; 2]));
        }
    }
}

pub(crate) struct Endpoint {
    _stream: cpal::Stream,
    pub(crate) queue: Arc<Queue>,
    fault: Arc<AtomicBool>,
    pub(crate) name: String,
}

impl Endpoint {
    pub(crate) fn healthy(&self) -> bool {
        !self.fault.load(Ordering::Relaxed)
    }
}

pub(crate) type Optional = Option<Result<Endpoint, String>>;

pub(crate) fn status(endpoint: &Optional) -> Result<Option<&str>, String> {
    match endpoint {
        Some(Ok(endpoint)) if endpoint.healthy() => Ok(Some(&endpoint.name)),
        Some(Ok(endpoint)) => Err(format!("{} is no longer available", endpoint.name)),
        Some(Err(error)) => Err(error.clone()),
        None => Ok(None),
    }
}

pub(crate) fn open(cfg: &AudioConfig, rate: u32, primary_name: &str, primary_channels: usize, output: bool) -> Optional {
    let name = if output { cfg.aux_output.as_deref() } else { cfg.aux_input.as_deref() }?;
    Some(open_exact(cfg, rate, primary_name, primary_channels, name, output))
}

fn open_exact(cfg: &AudioConfig, rate: u32, primary_name: &str, primary_channels: usize, name: &str, output: bool) -> Result<Endpoint, String> {
    if primary_name == name {
        return Err(format!("The auxiliary endpoint must differ from the primary device: {name}"));
    }
    if primary_channels > usize::from(AUX_FIRST) {
        return Err(format!("The primary device must use at most {AUX_FIRST} channels to add {name}"));
    }
    let host = devices::host(cfg);
    // Unlike the primary stream, a missing auxiliary endpoint must never silently become the
    // default device. That could send a private cue to the wrong loudspeakers.
    let mut found = if output { host.output_devices() } else { host.input_devices() }.map_err(|error| error.to_string())?;
    let device =
        found.find(|device| devices::device_name(device).as_deref() == Some(name)).ok_or_else(|| format!("Auxiliary endpoint not found: {name}"))?;
    let ranges: Vec<_> = if output {
        device.supported_output_configs().map(|list| list.collect())
    } else {
        device.supported_input_configs().map(|list| list.collect())
    }
    .map_err(|error| error.to_string())?;
    let range = ranges
        .into_iter()
        .filter(|config| config.channels() == 2 && config.contains_rate(rate))
        .filter_map(|config| Some((devices::format_rank(config.sample_format())?, config)))
        .min_by_key(|(rank, _)| *rank)
        .and_then(|(_, r)| r.try_with_sample_rate(rate))
        .ok_or_else(|| format!("{name} does not offer stereo at the primary device's {rate} Hz rate"))?;
    let config = range.config();
    let queue = Arc::new(Queue::new());
    let fault = Arc::new(AtomicBool::new(false));
    let stream = match range.sample_format() {
        cpal::SampleFormat::I16 => build::<i16>(&device, config, output, queue.clone(), fault.clone()),
        cpal::SampleFormat::I32 => build::<i32>(&device, config, output, queue.clone(), fault.clone()),
        _ => build::<f32>(&device, config, output, queue.clone(), fault.clone()),
    }
    .map_err(|error| error.to_string())?;
    stream.play().map_err(|error| error.to_string())?;
    Ok(Endpoint { _stream: stream, queue, fault, name: name.to_owned() })
}

fn build<T>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    output: bool,
    queue: Arc<Queue>,
    fault: Arc<AtomicBool>,
) -> Result<cpal::Stream, cpal::Error>
where
    T: cpal::SizedSample + cpal::FromSample<f32>,
    f32: cpal::FromSample<T>,
{
    use cpal::Sample;
    let error = move |error: cpal::Error| {
        crate::mark_audio_thread();
        if devices::stream_lost(&error) {
            fault.store(true, Ordering::Relaxed);
        }
        log::warn!("auxiliary audio stream: {error}");
    };
    if output {
        device.build_output_stream(
            config,
            move |out: &mut [T], _| {
                crate::mark_audio_thread();
                let frames = out.len() / 2;
                queue.read(
                    |i, pair| {
                        out[i * 2] = T::from_sample(pair[0]);
                        out[i * 2 + 1] = T::from_sample(pair[1]);
                    },
                    frames,
                );
                if !out.len().is_multiple_of(2)
                    && let Some(last) = out.last_mut()
                {
                    *last = T::from_sample(0.0);
                }
            },
            error,
            None,
        )
    } else {
        device.build_input_stream(
            config,
            move |input: &[T], _| {
                crate::mark_audio_thread();
                queue.push(input.chunks_exact(2).map(|pair| [f32::from_sample(pair[0]), f32::from_sample(pair[1])]));
            },
            error,
            None,
        )
    }
}

pub(crate) fn first_primary_width(session: &soundcraft_model::Session, auxiliary: bool, required: u16) -> u16 {
    if !auxiliary {
        return required;
    }
    let inserts = soundcraft_model::hardware_insert::device_widths(session).1.min(AUX_FIRST);
    session
        .outputs
        .iter()
        .filter_map(|path| {
            let end = path.first_channel.saturating_add(path.format.channels() as u16);
            (end <= AUX_FIRST).then_some(end)
        })
        .fold(inserts, u16::max)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use serde_json::json;
    use soundcraft_engine::{Engine, io::add_source};
    use soundcraft_model::{ChannelFormat, Clip, FileFormat, Route, TrackKind};
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};
    use std::{fs, io::Write};

    const FIXTURE: &str = "SOUNDCRAFT_TEST_AUX_ALSA";

    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn alsa_auxiliary_plays_two_separate_named_devices_and_records_the_named_input_through_reconnect() {
        // An isolated subprocess gets its own ALSA setup before the native backend is loaded.
        // No global driver configuration, physical sound card, or root privileges are needed.
        if let Some(root) = std::env::var_os(FIXTURE) {
            exercise(Path::new(&root));
            return;
        }
        let folder = Scratch(std::env::temp_dir().join(format!("sc-aux-alsa-{}", std::process::id())));
        fs::create_dir(&folder.0).unwrap();
        let p = &folder.0;
        let output = p.join("main.raw");
        let aux = p.join("cue.raw");
        let source = p.join("input.raw");
        let mut wave = vec![];
        for _ in 0..8192 {
            for sample in [0.3125f32, -0.1875] {
                wave.extend_from_slice(&sample.to_ne_bytes());
            }
        }
        let mut input = fs::File::create(&source).unwrap();
        for _ in 0..512 {
            input.write_all(&wave).unwrap();
        }
        drop(input);
        let config = format!(
            r#"</usr/share/alsa/alsa.conf>
pcm.dex_main_out {{
    type file
    slave.pcm "null"
    file "{}"
    format "raw"
    hint.description "DEX Main Output"
}}
pcm.dex_cue {{
    type file
    slave.pcm "null"
    file "{}"
    format "raw"
    hint.description "DEX Cue Output"
}}
pcm.dex_main_in {{
    type null
    hint.description "DEX Main Input"
}}
pcm.dex_take {{
    type file
    slave.pcm "null"
    file "/dev/null"
    infile "{}"
    format "raw"
    hint.description "DEX Take Input"
}}
"#,
            output.display(),
            aux.display(),
            source.display()
        );
        let alsa_config = p.join("fixture.conf");
        fs::write(&alsa_config, config).unwrap();
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "auxiliary::tests::alsa_auxiliary_plays_two_separate_named_devices_and_records_the_named_input_through_reconnect",
                "--nocapture",
            ])
            .env(FIXTURE, p)
            .env("ALSA_CONFIG_PATH", &alsa_config)
            .output()
            .unwrap();
        assert!(child.status.success(), "{}\n{}", String::from_utf8_lossy(&child.stdout), String::from_utf8_lossy(&child.stderr));
    }

    fn deadline(mut ready: impl FnMut() -> bool) {
        let t = Instant::now() + Duration::from_secs(4);
        while !ready() {
            assert!(Instant::now() < t, "audio streams did not reach the required sample count");
            std::thread::sleep(Duration::from_millis(3));
        }
    }

    fn exercise(root: &Path) {
        let systems = devices::audio_systems();
        let host = systems.iter().find(|host| host.name.eq_ignore_ascii_case("ALSA")).unwrap();
        let named = |devices: &[devices::DeviceInfo], label: &str, id: &str| {
            devices
                .iter()
                .find(|d| d.name.contains(label) || d.name.contains(id))
                .unwrap_or_else(|| panic!("missing {label} / {id}: {devices:?}"))
                .name
                .clone()
        };
        let main_out = named(&host.outputs, "DEX Main Output", "dex_main_out");
        let main_in = named(&host.inputs, "DEX Main Input", "dex_main_in");
        let aux_out = named(&host.outputs, "DEX Cue Output", "dex_cue");
        let aux_in = named(&host.inputs, "DEX Take Input", "dex_take");
        let cfg = AudioConfig {
            system: Some(host.name.clone()),
            input: Some(main_in),
            output: Some(main_out.clone()),
            aux_input: Some(aux_in.clone()),
            aux_output: Some(aux_out.clone()),
            sample_rate: Some(48_000),
            buffer_size: Some(128),
        };
        let mut engine = Engine::default();
        let result = engine.execute("setup.io_auxiliary_routes", &json!({"input":aux_in,"output":aux_out})).unwrap();
        assert_eq!(result["input"], aux_in);
        assert_eq!(result["output"], aux_out);
        assert_eq!(result["first_channel"], AUX_FIRST);
        let s = engine.session_mut();
        s.sample_rate = soundcraft_time::SampleRate::HZ_48000;
        let cue_bus = s.bus_by_name(&aux_out).unwrap().id;
        for (name, value, route) in [("Program", 0.125f32, Route::Main), ("Cue", 0.5, Route::Bus(cue_bus))] {
            let track = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some(name));
            s.track_mut(track).unwrap().mixer.output = route;
            let source =
                add_source(s, name, craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![value; 16000]; 2] }, None, FileFormat::Wav);
            let clip = Clip::audio(s.new_clip_id(), name, source, 0, 0, 16000);
            soundcraft_engine::edit::place_clip(s, track, clip);
        }
        let input_track = s.add_track(TrackKind::Audio, ChannelFormat::Stereo, Some("Record auxiliary"));
        let record = &mut s.track_mut(input_track).unwrap().mixer;
        record.record_arm = true;
        assert!(soundcraft_model::io_paths::input_paths(&s.edit).iter().any(|path| path.name == aux_in && path.first_channel == AUX_FIRST));
        assert!(s.outputs.iter().any(|path| path.name == aux_out && path.first_channel == AUX_FIRST));
        engine.execute("track.input", &json!({"tracks":[input_track],"input":aux_in,"hardware":true})).unwrap();
        assert_eq!(engine.session().track(input_track).unwrap().mixer.input, Route::Hardware(aux_in.clone()));
        let session = engine.session_arc();

        for attempt in 0..2 {
            let player = crate::Player::with_config(session.clone(), &cfg);
            assert!(!player.silent);
            assert_eq!(player.device_name, main_out);
            assert_eq!(player.auxiliary_output().unwrap(), Some(aux_out.as_str()));
            assert_eq!(player.output_route_channels(), AUX_WIDTH);
            let mut recorder = crate::record::Recorder::open_for_session(&cfg, 2, &session).unwrap();
            assert_eq!(recorder.auxiliary_input().unwrap(), Some(aux_in.as_str()));
            assert_eq!(recorder.channels, usize::from(AUX_WIDTH));

            let path = root.join(format!("take-{attempt}.wav"));
            let plan = soundcraft_engine::io::plan_takes(&engine, root, recorder.channels).unwrap();
            assert_eq!(plan.len(), 1);
            let (track, channels, _) = plan[0].clone();
            assert_eq!(track, input_track);
            assert_eq!(channels, vec![usize::from(AUX_FIRST), usize::from(AUX_FIRST + 1)]);
            recorder
                .arm_bounded_in_existing_folders(
                    vec![(input_track, channels, path.clone())],
                    crate::record::TakeFiles { samples: 1 << 24, part: |file, n| file.with_extension(format!("{n}.wav")) },
                    false,
                    8000,
                )
                .unwrap();
            player.play(0, Some(14_000), None);
            deadline(|| player.position() >= 13_000);
            let got = recorder.finish();
            assert!(got.1.is_none(), "{got:?}");
            drop(recorder);
            drop(player);
            let audio = craft_audio::decode(&fs::read(path).unwrap(), None).unwrap().1;
            let accepted =
                audio.channels[0].iter().zip(&audio.channels[1]).filter(|&(a, b)| (a - 0.3125).abs() < 0.0001 && (b + 0.1875).abs() < 0.0001).count();
            assert!(accepted > 256, "captured {accepted} auxiliary frames over {} total (attempt {attempt})", audio.frames());

            for (file, want, exclude) in [("main.raw", 0.125f32, 0.5f32), ("cue.raw", 0.5, 0.125)] {
                let raw = fs::read(root.join(file)).unwrap();
                let (matched, crossed) = raw.chunks_exact(4).fold((0, 0), |(matched, crossed), chunk| {
                    let value = f32::from_ne_bytes(chunk.try_into().unwrap());
                    (matched + usize::from((value - want).abs() < 0.0001), crossed + usize::from((value - exclude).abs() < 0.0001))
                });
                assert!(matched > 256, "{file} got {matched} wanted samples, length {}, attempt {attempt}", raw.len());
                assert_eq!(crossed, 0, "{file} received the other device's signal");
            }
        }
    }
}
