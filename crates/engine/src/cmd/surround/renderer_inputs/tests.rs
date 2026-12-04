use super::*;
use soundcraft_model::ChannelFormat;

#[test]
fn renderer_defaults_keep_their_addresses_and_do_not_repurpose_existing_bus_names() {
    let mut engine = Engine::default();
    let existing = engine.session_mut().add_bus("Renderer Bed", ChannelFormat::Stereo);
    let create = engine.execute("setup.create_renderer_inputs", &json!({})).unwrap();
    let inputs = create["inputs"].as_array().unwrap();
    let expected = [(0, 10), (1, 1), (2, 1), (3, 2), (4, 2)];
    let actual: Vec<_> = inputs.iter().map(|input| (input["address"].as_u64().unwrap(), input["channels"].as_u64().unwrap())).collect();
    assert_eq!(actual, expected);
    assert_ne!(inputs[0]["bus"], json!(existing));
    assert_eq!(engine.session().bus(existing).unwrap().format, ChannelFormat::Stereo);
    let count = engine.session().busses.len();
    assert_eq!(engine.execute("setup.create_renderer_inputs", &json!({})).unwrap(), create);
    assert_eq!(engine.session().busses.len(), count);

    let (bundle, _) = crate::io::session_bundle(engine.session()).unwrap();
    let mut reopened = Engine::default();
    crate::io::open_session_bytes(&mut reopened, "Renderer routing", &bundle).unwrap();
    assert_eq!(reopened.execute("setup.renderer_inputs", &json!({})).unwrap(), create);
}
