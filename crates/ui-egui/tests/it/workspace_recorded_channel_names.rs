//! Original BWF records prove a Workspace channel edit preserves the physical audio and metadata.
#![cfg(not(target_arch = "wasm32"))]

use craft_audio::{AudioBuffer, BitDepth, BwfInfo, EncodeFormat, EncodeOptions};
use egui::Role;
use egui_kittest::{Harness, kittest::Queryable};
use serde_json::json;
use soundcraft_engine::{
    Engine,
    file_access::{AutomationRoots, confine},
};
use soundcraft_ui_egui::{Services, SoundApp};
use std::path::Path;
use std::time::{Duration, Instant};

const XML: &str = "<?xml version=\"1.0\"?>\n<BWFXML>\n<!-- fixture production note --><SCENE>41</SCENE><TAKE>8</TAKE><TAPE>Card-Red</TAPE><TRACK_LIST>\n<TRACK><CHANNEL_INDEX>21</CHANNEL_INDEX><INTERLEAVE_INDEX>2</INTERLEAVE_INDEX><NAME>Close Lav</NAME><FUNCTION>dialogue</FUNCTION></TRACK>\n<TRACK><CHANNEL_INDEX>9</CHANNEL_INDEX><INTERLEAVE_INDEX>1</INTERLEAVE_INDEX><NAME>Room Boom</NAME></TRACK>\n</TRACK_LIST>\n</BWFXML>";
const NEW_NAME: &str = "Near Lav & understudy";

fn wav() -> Vec<u8> {
    let audio = AudioBuffer {
        sample_rate: 48_000,
        channels: vec![(0..320).map(|i| (i % 13 - 6) as f32 / 32.0).collect(), (0..320).map(|i| (i % 19 - 9) as f32 / 64.0).collect()],
    };
    let bwf = BwfInfo::default().with_description("Original location sound").with_originator("Generated fixture").with_time_reference(400_310);
    let mut bytes = craft_audio::encode(&audio, &EncodeOptions::new(EncodeFormat::Wav).with_bit_depth(BitDepth::Int24).with_bwf(bwf)).unwrap();
    let mut chunks = b"JUNK\x03\x00\x00\x00XYZ\x7f".to_vec();
    chunks.extend_from_slice(b"iXML");
    chunks.extend_from_slice(&(XML.len() as u32).to_le_bytes());
    chunks.extend_from_slice(XML.as_bytes());
    if !XML.len().is_multiple_of(2) {
        chunks.push(0);
    }
    bytes.splice(12..12, chunks);
    let size = (bytes.len() - 8) as u32;
    bytes[4..8].copy_from_slice(&size.to_le_bytes());
    bytes
}

struct Chunk<'a> {
    id: &'a [u8],
    payload: &'a [u8],
    encoded: &'a [u8],
}

fn chunks(mut file: &[u8]) -> Vec<Chunk<'_>> {
    assert_eq!(&file[..4], b"RIFF");
    assert_eq!(u32::from_le_bytes(file[4..8].try_into().unwrap()) as usize + 8, file.len());
    file = &file[12..];
    let mut result = Vec::new();
    while !file.is_empty() {
        let size = u32::from_le_bytes(file[4..8].try_into().unwrap()) as usize;
        let end = 8 + size + size % 2;
        result.push(Chunk { id: &file[..4], payload: &file[8..8 + size], encoded: &file[..end] });
        file = &file[end..];
    }
    result
}

fn wait(h: &mut Harness<'_, SoundApp>, ready: impl Fn(&Harness<'_, SoundApp>) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(4);
    while Instant::now() < deadline && !ready(h) {
        h.run_steps(2);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(ready(h), "{}", h.state().ui.status);
}

fn workspace(folder: &Path) -> Harness<'static, SoundApp> {
    let mut app = SoundApp::new(Engine::default(), None, Services::default());
    app.ui.workspace_dir = folder.to_str().unwrap().into();
    app.run("window.workspace", json!({})).unwrap();
    Harness::builder().with_context_setup(soundcraft_ui_egui::framework::install_headless).with_size(egui::vec2(1440.0, 1000.0)).build_ui_state(
        |ui, app: &mut SoundApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        app,
    )
}

#[test]
fn workspace_renames_one_recorded_bwf_channel_without_changing_indices_metadata_or_pcm() {
    let folder =
        soundcraft_engine::autosave::create_unique_folder(&std::env::temp_dir(), "SoundCraft-Recorded-Channels").unwrap().canonicalize().unwrap();
    let file = folder.join("Room.bwf");
    let original = wav();
    std::fs::write(&file, &original).unwrap();
    let rename = json!({"path":file,"channel":2,"expected_name":"Close Lav","name":NEW_NAME});
    let read_only = AutomationRoots::new(&[&folder], &[]).unwrap().unwrap();
    confine(Some(&read_only), || {
        assert!(Engine::default().execute("workspace.rename_recorded_channel", &rename).is_err());
    });
    assert_eq!(std::fs::read(&file).unwrap(), original);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let previous = std::fs::metadata(&folder).unwrap().permissions();
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o500)).unwrap();
        let result = Engine::default().execute("workspace.rename_recorded_channel", &rename);
        std::fs::set_permissions(&folder, previous).unwrap();
        assert!(result.is_err(), "the staged write should fail in a directory without write permissions");
        assert_eq!(std::fs::read(&file).unwrap(), original);
    }

    let scope = AutomationRoots::new(&[&folder], &[&folder]).unwrap().unwrap();
    confine(Some(&scope), || {
        let mut h = workspace(&folder);
        wait(&mut h, |h| h.query_by_label("🔊 Room.bwf").is_some());
        h.get_by_label("🔊 Room.bwf").click_accesskit();
        h.run_steps(3);
        let project = h.state().engine.session_arc();
        for save in [false, true] {
            h.get_by_label("Edit Recorded Channel Names…").click_accesskit();
            wait(&mut h, |h| h.query_by_role_and_label(Role::ComboBox, "Recorded Channel").is_some());
            h.run_steps(3);
            h.get_by_role_and_label(Role::ComboBox, "Recorded Channel").click_accesskit();
            wait(&mut h, |h| h.query_by_label("Channel 2 — Close Lav").is_some());
            h.get_by_label("Channel 2 — Close Lav").click_accesskit();
            h.run_steps(3);
            let field = "Recorded Channel Name";
            assert_eq!(h.get_by_role_and_label(Role::TextInput, field).value().as_deref(), Some("Close Lav"));
            h.get_by_role_and_label(Role::TextInput, field).set_text_value_accesskit(NEW_NAME);
            h.run_steps(3);
            assert_eq!(h.get_by_role_and_label(Role::TextInput, field).value().as_deref(), Some(NEW_NAME));
            if save {
                h.get_by_label("Save Channel Name").click_accesskit();
                wait(&mut h, |h| h.query_by_label("Recorded channel name saved.").is_some());
            } else {
                h.get_by_label("Cancel Channel Edit").click_accesskit();
                h.run_steps(3);
                assert_eq!(std::fs::read(&file).unwrap(), original);
            }
        }
        assert!(std::sync::Arc::ptr_eq(&project, &h.state().engine.session_arc()));
    });
    let edited = std::fs::read(&file).unwrap();
    for (before, after) in chunks(&original).into_iter().zip(chunks(&edited)) {
        assert_eq!(before.id, after.id);
        if before.id == b"iXML" {
            assert_eq!(before.payload, XML.as_bytes());
            let expected = XML.replace("<NAME>Close Lav</NAME>", "<NAME>Near Lav &amp; understudy</NAME>");
            assert_eq!(after.payload, expected.as_bytes());
        } else {
            assert_eq!(after.encoded, before.encoded);
        }
    }
    assert_eq!(chunks(&edited).len(), chunks(&original).len());
    let (old_info, old_pcm) = craft_audio::decode(&original, Some("wav")).unwrap();
    let (new_info, new_pcm) = craft_audio::decode(&edited, Some("wav")).unwrap();
    assert_eq!(old_info.bwf, new_info.bwf);
    assert_eq!(old_pcm.channels, new_pcm.channels);
    let report = Engine::default().execute("workspace.recorded_channel_names", &json!({"path":file})).unwrap();
    assert_eq!(report["channels"], json!({"1":"Room Boom","2":NEW_NAME}));
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);
    std::fs::remove_dir_all(folder).unwrap();
}
