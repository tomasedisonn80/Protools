use serde_json::json;
use soundcraft_engine::{Engine, io};

#[test]
fn the_new_track_command_applies_elastic_to_audio_rows_and_reopens() {
    let mut e = Engine::default();
    e.execute("track.new", &json!({"name": "Existing audio"})).unwrap();
    let snapshot = e.session_arc();
    e.execute(
        "track.new",
        &json!({"rows":[
            {"name":"New rhythmic audio", "kind":"audio", "elastic":"rhythmic"},
            {"name":"New MIDI", "kind":"midi", "elastic":"rhythmic"},
            {"name":"New audio override", "elastic":"none"}
        ]}),
    )
    .unwrap();
    assert_eq!(e.session().tracks.iter().map(|t| t.elastic.as_deref()).collect::<Vec<_>>(), [None, Some("rhythmic"), None, None]);
    assert_eq!(e.session().tracks[0], snapshot.tracks[0]);
    let (bytes, _) = io::session_bundle(e.session()).unwrap();
    let mut reopened = Engine::default();
    io::open_session_bytes(&mut reopened, "Elastic defaults", &bytes).unwrap();
    assert_eq!(reopened.session().tracks, e.session().tracks);
    assert!(e.undo());
    assert_eq!(e.session(), snapshot.as_ref());
    assert!(e.execute("track.new", &json!({"rows":[{"elastic":"monophonic"}, {"elastic":"unknown"}]})).is_err());
    assert_eq!(e.session(), snapshot.as_ref());
}
