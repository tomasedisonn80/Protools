use super::*;
use soundcraft_model::{ChannelFormat, Route, TrackKind, renderer_returns};
use std::sync::mpsc::channel;

#[test]
fn renderer_returns_deliver_aligned_stereo_and_surround_through_the_live_callback() {
    let mut session = Session::default();
    let mut buses = Vec::new();
    for (id, name, format, first) in [(1, "Renderer Stereo", ChannelFormat::Stereo, 1), (2, "Renderer Surround", ChannelFormat::Surround51, 4)] {
        let track = session.add_track(TrackKind::Audio, format, Some(name));
        let print = session.add_bus(name, format);
        let owner = session.track_mut(track).unwrap();
        owner.mixer.input = renderer_returns::route(id);
        owner.mixer.input_monitor = true;
        owner.mixer.output = Route::Bus(print);
        renderer_returns::store(&mut session.edit, renderer_returns::Feed { id, name, format, first, online: true });
        buses.push((track, print, first as usize, format.channels()));
    }
    // Renderer fixture has distinctive impulses and marker values for each output channel.
    // Two unused channels carry rogue samples so an accidental modulo or first-input fallback is audible.
    const N: usize = 32;
    const WIDTH: usize = 10;
    let data = |block: usize, frame: usize, ch: usize| {
        if frame == 4 + block || frame == 27 - block { ((ch + 1) as f32 * (block + 1) as f32) / 128.0 } else { 0.0 }
    };
    let fixture: Vec<_> = (0..(N * 3 + 2)).flat_map(|n| (0..WIDTH).map(move |ch| data(n / N, n % N, ch))).collect();
    let ring = crate::record::InputRing::new(WIDTH, 48_000);
    ring.push(&fixture);
    let (tx, rx) = channel();
    let mut audio = AudioState::new(rx, Arc::new(Shared::default()), Arc::new(session.clone()), 48_000.0, channel().0);
    tx.send(Cmd::Input(Some(Arc::clone(&ring)))).unwrap();
    tx.send(Cmd::Play { from: 1_000, end: None, looped: None }).unwrap();
    let mut out = [0.0f32; 2 * N];
    for block in 0..3 {
        if block > 0 {
            let feed = renderer_returns::feeds(&session.edit).find(|feed| feed.id == 1).unwrap();
            let name = feed.name.to_owned();
            let feed = renderer_returns::Feed { name: &name, online: block == 2, ..feed };
            renderer_returns::store(&mut session.edit, feed);
            tx.send(Cmd::fixture_session(Arc::new(session.clone()), Vec::new())).unwrap();
        }
        audio.fill(&mut out, 2);
        for &(track, bus, first, width) in &buses {
            assert_eq!(session.track(track).unwrap().mixer.input, renderer_returns::route(if width == 2 { 1 } else { 2 }));
            let output = audio.mix.bus_audio(bus).unwrap();
            assert_eq!(output.len(), width);
            for (ch, channel) in output.iter().enumerate().take(width) {
                for (frame, &sample) in channel.iter().enumerate().take(N) {
                    let expected = if width == 2 && block == 1 { 0.0 } else { data(block, frame, first + ch) };
                    assert_eq!(sample, expected, "block {block}, channel {ch}, frame {frame}");
                }
            }
        }
    }
    let missing = crate::record::InputRing::new(8, 48_000);
    missing.push(&[0.5; (N + 1) * 8]);
    tx.send(Cmd::Input(Some(missing))).unwrap();
    audio.fill(&mut out, 2);
    assert!(audio.mix.bus_audio(buses[1].1).unwrap().iter().all(|channel| channel[..N].iter().all(|&sample| sample == 0.0)));
    assert!(audio.mix.bus_audio(buses[0].1).unwrap()[0][..N].iter().all(|&sample| sample == 0.5));
}
