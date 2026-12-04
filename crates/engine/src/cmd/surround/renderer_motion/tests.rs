use super::*;
use soundcraft_model::AutomationPoint;

#[test]
fn renderer_positions_record_only_the_addressed_object_and_replay_from_ordinary_automation() {
    let mut engine = Engine::default();
    engine.execute("setup.create_renderer_inputs", &json!({})).unwrap();
    engine.execute("track.new", &json!({"name":"Rendered object","format":"mono"})).unwrap();
    let track = engine.session().track_by_name("Rendered object").unwrap().id;
    engine.execute("mix.assign_renderer_object", &json!({"track":track,"address":2})).unwrap();
    engine.execute("automation.set_point", &json!({"track":track,"param":"volume","at":128,"value":-4.0})).unwrap();
    let data = json!({"positions":[
        {"address":2,"sample":128,"position":[-0.5,1.0,0.0]},
        {"address":2,"sample":512,"position":[0.5,-1.0,1.0]},
        {"address":1,"sample":512,"position":[1.0,1.0,1.0]}
    ]});
    assert!(engine.execute(ID, &data).is_err());
    engine.transport.playing = true;
    assert_eq!(engine.execute(ID, &data).unwrap()["points"], 6);
    let (bytes, _) = crate::io::session_bundle(engine.session()).unwrap();
    let mut reopened = Engine::default();
    crate::io::open_session_bytes(&mut reopened, "Object motion", &bytes).unwrap();
    let session = reopened.session();
    let track = session.track(track).unwrap();
    let at = SurroundLane::read_position(track, &session.edit, 320);
    assert_eq!([at.x, at.y, at.z], [0.0, 0.0, 0.5]);
    let at = SurroundLane::read_position(track, &session.edit, 512);
    assert_eq!([at.x, at.y, at.z], [0.5, -1.0, 1.0]);
    assert_eq!(track.lane(&AutoParam::Volume).unwrap().points, [AutomationPoint { at: 128, value: -4.0 }]);
}
