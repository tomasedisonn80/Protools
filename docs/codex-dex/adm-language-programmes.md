# ADM language programmes

SoundCraft can export one BW64 ADM master containing a shared speaker bed and separate mono dialogue objects for each language. This is an ITU-R BS.2076 ADM interchange workflow. It does not encode MPEG-H, claim conformance to an MPEG-H production profile, or include any proprietary renderer.

Call `file.export_adm_presentations` with the output path, project range, ordinary audio bed track and an array of distinct mono audio object tracks. Use lower-case ISO language codes.

```json
{
  "path": "Dialogue.bw64",
  "start": 4800,
  "end": 9600,
  "bed": 1,
  "dialogue": [
    {"track": 2, "language": "eng", "name": "English"},
    {"track": 3, "language": "fra", "name": "French"}
  ]
}
```

The master writes the bed and each dialogue channel once. Each `audioProgramme` references the same bed content and only the corresponding dialogue content. The object positions and PCM remain editable through ADM. Export doesn't change the project, pan automation or routing.

In **File → Import → ADM Master…**, inspect the master and select the programme to import. The chooser lists the programme's bed and objects. When a file contains more than one programme, SoundCraft requires a selection rather than mixing all the dialogues together. The same choice can be made with `file.import_adm` and `{"programme":"APR_1002"}` alongside the path. `file.preview_adm` lists the available programme IDs and the audio objects each one references.

## Linux verification

The original source fixture generates four distinct tones, places object motion at known timeline samples, and writes one master. The engine test checks CHNA channel order via PCM decoding, programme membership, motion on reimport, and unchanged bed media for each language. The desktop test opens the ADM import dialog and verifies that only the selected programme's tracks are imported.

Use the independent [EBU ADM Renderer 2.1.0](https://github.com/ebu/ebu_adm_renderer/releases/tag/2.1.0) to check the master through its strict parser and stereo renderer. On current Python, use compatible dependencies such as `numpy<2`, `setuptools<81`, and `ruamel.yaml<0.18` with that release.

```sh
cargo test --locked -p soundcraft-engine --test adm_presentations
SOUNDCRAFT_TEST_EAR_RENDER=/path/to/ear-render \
  cargo test --locked -p soundcraft-engine --test adm_presentations -- --ignored
cargo test --locked -p soundcraft-ui-egui --test adm_programme_dialog
```

The independent test checks that both stereo renders preserve the same bed tones and add only the dialogue chosen by programme ID. The MPEG-H workflows remain open until validated with a supported MPEG-H renderer and the applicable production profile.
