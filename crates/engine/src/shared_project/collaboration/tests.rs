use super::*;
use soundcraft_model::{ChannelFormat, Clip, FileFormat, TrackKind};

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Fixture {
    host: Engine,
    store: Scratch,
    port: u64,
}

impl Fixture {
    fn start() -> Self {
        let store = Scratch(crate::autosave::create_unique_folder(&std::env::temp_dir(), "sc-collaboration").unwrap());
        let mut host = Engine::default();
        let port = host.execute("collab.host_start", &json!({"root":store.0,"port":0})).unwrap()["port"].as_u64().unwrap();
        Self { host, store, port }
    }

    fn account(&mut self, name: &str) -> (Engine, String) {
        let account = self.host.execute("collab.account_create", &json!({"account":name})).unwrap();
        let token = account["token"].as_str().unwrap().to_owned();
        let mut client = Engine::default();
        login(&mut client, self.port, name, &token);
        (client, token)
    }

    fn restart(&mut self) {
        self.host.execute("collab.host_stop", &json!({})).unwrap();
        self.port = self.host.execute("collab.host_start", &json!({"root":self.store.0,"port":0})).unwrap()["port"].as_u64().unwrap();
    }
}

fn login(client: &mut Engine, port: u64, account: &str, token: &str) {
    client.execute("collab.sign_in", &json!({"port":port,"account":account,"token":token})).unwrap();
    assert!(!client.journal.iter().any(|(id, _)| id == "collab.sign_in"));
}

fn project(client: &mut Engine, name: &str) -> u64 {
    client.execute("collab.project_create", &json!({"name":name})).unwrap()["id"].as_u64().unwrap()
}

fn invite(owner: &mut Engine, id: u64, who: &str) -> u64 {
    owner.execute("collab.invite", &json!({"project":id,"recipient":who})).unwrap()["invitation"].as_u64().unwrap()
}

fn accept(client: &mut Engine, id: u64, invitation: u64) {
    client.execute("collab.accept", &json!({"project":id,"invitation":invitation})).unwrap();
}

fn sync(client: &mut Engine, id: u64) -> Value {
    client.execute("collab.sync", &json!({"project":id})).unwrap()
}

#[test]
fn collaboration_invitations_are_single_use_recipient_bound_and_project_scoped() {
    let mut server = Fixture::start();
    let (mut owner, _) = server.account("owner");
    let (mut guest, credential) = server.account("guest");
    let (mut other, _) = server.account("other");
    let mix = project(&mut owner, "Mix");
    let private = project(&mut owner, "Unrelated");
    let invitation = invite(&mut owner, mix, "guest");
    assert!(guest.execute("collab.sync", &json!({"project":mix})).is_err());
    assert!(other.execute("collab.accept", &json!({"project":mix,"invitation":invitation})).is_err());
    let pending = guest.execute("collab.projects", &json!({})).unwrap();
    assert_eq!(pending["projects"], json!([]));
    assert_eq!(pending["invitations"][0]["project"], mix);
    accept(&mut guest, mix, invitation);
    assert_eq!(sync(&mut guest, mix)["members"], json!(["guest", "owner"]));
    assert!(guest.execute("collab.accept", &json!({"project":mix,"invitation":invitation})).is_err());
    assert!(guest.execute("collab.sync", &json!({"project":private})).is_err());
    assert_eq!(guest.execute("collab.projects", &json!({})).unwrap()["projects"].as_array().unwrap().len(), 1);
    assert!(guest.execute("collab.invite", &json!({"project":mix,"recipient":"other"})).is_err());

    let mut impersonator = Engine::default();
    assert!(impersonator.execute("collab.sign_in", &json!({"port":server.port,"account":"owner","token":credential})).is_err());
    assert!(impersonator.execute("collab.projects", &json!({})).is_err());
    assert!(!std::fs::read_to_string(server.store.0.join("collaboration.json")).unwrap().contains(&credential));
}

#[test]
fn collaboration_revocation_removal_and_leaving_preserve_other_members_access() {
    let mut server = Fixture::start();
    let (mut owner, _) = server.account("owner");
    let (mut member, _) = server.account("member");
    let (mut keeper, _) = server.account("keeper");
    let (mut pending, _) = server.account("pending");
    let id = project(&mut owner, "Shared arrangement");
    let member_invite = invite(&mut owner, id, "member");
    let keeper_invite = invite(&mut owner, id, "keeper");
    let revoked = invite(&mut owner, id, "pending");
    accept(&mut member, id, member_invite);
    accept(&mut keeper, id, keeper_invite);
    owner.execute("collab.revoke", &json!({"project":id,"invitation":revoked})).unwrap();
    assert!(pending.execute("collab.accept", &json!({"project":id,"invitation":revoked})).is_err());
    assert!(sync(&mut member, id)["project"]["id"] == id);

    owner.execute("event.tempo", &json!({"bpm":93,"at":0})).unwrap();
    let submitted = owner.execute("collab.publish_conductor", &json!({"project":id,"base":0})).unwrap();
    assert_eq!(sync(&mut member, id)["conductor"]["revision"], submitted["revision"]);
    owner.execute("collab.remove", &json!({"project":id,"member":"member"})).unwrap();
    assert!(member.execute("collab.sync", &json!({"project":id})).is_err());
    assert!(member.execute("collab.publish_conductor", &json!({"project":id,"base":submitted["revision"]})).is_err());
    assert_eq!(sync(&mut keeper, id)["conductor"]["revision"], submitted["revision"]);

    let rejoin = invite(&mut owner, id, "member");
    accept(&mut member, id, rejoin);
    let projects = member.execute("collab.projects", &json!({})).unwrap();
    assert_eq!(projects["projects"][0]["id"], id);
    member.execute("collab.leave", &json!({"project":projects["projects"][0]["id"]})).unwrap();
    assert_eq!(member.execute("collab.projects", &json!({})).unwrap()["projects"], json!([]));
    assert!(member.execute("collab.sync", &json!({"project":id})).is_err());
    assert_eq!(sync(&mut owner, id)["members"], json!(["keeper", "owner"]));
    assert_eq!(sync(&mut keeper, id)["members"], json!(["keeper", "owner"]));
}

#[test]
fn collaboration_messages_survive_reconnect_and_stay_inside_their_project() {
    let mut server = Fixture::start();
    let (mut owner, owner_token) = server.account("owner");
    let (mut guest, guest_token) = server.account("guest");
    let id = project(&mut owner, "Dialogue");
    let other = project(&mut owner, "Foley");
    let invitation = invite(&mut owner, id, "guest");
    accept(&mut guest, id, invitation);
    owner.execute("collab.message", &json!({"project":id,"body":"Review the generated take."})).unwrap();
    guest.execute("collab.message", &json!({"project":id,"body":"The generated take is ready."})).unwrap();
    guest.execute("collab.sign_out", &json!({})).unwrap();
    assert!(guest.execute("collab.sync", &json!({"project":id})).is_err());

    server.restart();
    let mut reconnected = Engine::default();
    login(&mut reconnected, server.port, "guest", &guest_token);
    let messages = sync(&mut reconnected, id)["messages"].as_array().unwrap().clone();
    assert_eq!(messages.iter().map(|m| m["from"].as_str().unwrap()).collect::<Vec<_>>(), ["owner", "guest"]);
    assert_eq!(messages[1]["body"], "The generated take is ready.");
    assert!(messages[0]["number"].as_u64().unwrap() < messages[1]["number"].as_u64().unwrap());
    assert!(reconnected.execute("collab.sync", &json!({"project":other})).is_err());
    login(&mut owner, server.port, "owner", &owner_token);
    assert_eq!(sync(&mut owner, other)["messages"], json!([]));
}

#[test]
fn collaboration_conductor_history_orders_two_authors_and_keeps_failed_attempts() {
    let mut server = Fixture::start();
    let (mut owner, _) = server.account("owner");
    let (mut guest, _) = server.account("guest");
    let id = project(&mut owner, "Conductor exchange");
    let invitation = invite(&mut owner, id, "guest");
    accept(&mut guest, id, invitation);

    let source_track = owner.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Private source"));
    let local_track = guest.session_mut().add_track(TrackKind::Audio, ChannelFormat::Mono, Some("Private receiver"));
    let local_session = guest.session_mut();
    let local_source = crate::io::add_source(
        local_session,
        "Generated collaboration fixture",
        craft_audio::AudioBuffer { sample_rate: 48_000, channels: vec![vec![0.2; 4096]] },
        None,
        FileFormat::Wav,
    );
    let clip = Clip::audio(local_session.new_clip_id(), "Private audio", local_source, 1234, 0, 4096);
    crate::edit::place_clip(local_session, local_track, clip);
    let guest_clips = guest.session().track(local_track).unwrap().clips().to_vec();
    let before = guest.session().tempo.tick_to_samples(4 * soundcraft_time::TICKS_PER_QUARTER, guest.session().sample_rate);

    owner.execute("event.tempo", &json!({"bpm":87,"at":0})).unwrap();
    owner.execute("event.meter", &json!({"numerator":7,"denominator":8,"at":0})).unwrap();
    let one = owner.execute("collab.publish_conductor", &json!({"project":id,"base":0})).unwrap();
    let rev1 = one["revision"].as_u64().unwrap();
    assert_eq!(one["outcome"], "accepted");
    let received = sync(&mut guest, id);
    assert_eq!(received["conductor"]["revision"], rev1);
    assert!(!received.to_string().contains("Private source"));
    assert!(!received.to_string().contains("Private receiver"));
    guest.execute("collab.apply_conductor", &json!({"project":id,"revision":rev1})).unwrap();
    assert_eq!(guest.session().tempo, owner.session().tempo);
    assert!(guest.session().tempo.tick_to_samples(4 * soundcraft_time::TICKS_PER_QUARTER, guest.session().sample_rate) > before);
    assert_eq!(guest.session().track(local_track).unwrap().clips(), guest_clips);

    guest.execute("event.tempo", &json!({"bpm":101,"at":0})).unwrap();
    let two = guest.execute("collab.publish_conductor", &json!({"project":id,"base":rev1})).unwrap();
    let rev2 = two["revision"].as_u64().unwrap();
    owner.execute("event.tempo", &json!({"bpm":144,"at":0})).unwrap();
    let stale = owner.execute("collab.publish_conductor", &json!({"project":id,"base":rev1})).unwrap();
    assert_eq!(stale["outcome"], "conflict");
    assert_eq!(stale["revision"], rev2);
    assert!(owner.execute("collab.apply_conductor", &json!({"project":id,"revision":rev1})).is_err());
    let history = sync(&mut owner, id)["history"].as_array().unwrap().clone();
    assert_eq!(history.iter().map(|r| r["author"].as_str().unwrap()).collect::<Vec<_>>(), ["owner", "guest", "owner"]);
    assert_eq!(history.iter().map(|r| r["outcome"].as_str().unwrap()).collect::<Vec<_>>(), ["accepted", "accepted", "conflict"]);
    assert!(history.windows(2).all(|pair| pair[0]["number"].as_u64().unwrap() < pair[1]["number"].as_u64().unwrap()));
    owner.execute("collab.apply_conductor", &json!({"project":id,"revision":rev2})).unwrap();
    assert_eq!(owner.session().tempo, guest.session().tempo);
    assert_eq!(owner.session().track(source_track).unwrap().name, "Private source");
}

fn paired_project() -> (Fixture, Engine, Engine, u64) {
    let mut server = Fixture::start();
    let (mut owner, _) = server.account("owner");
    let (mut guest, _) = server.account("guest");
    let id = project(&mut owner, "Track exchange");
    let invitation = invite(&mut owner, id, "guest");
    accept(&mut guest, id, invitation);
    (server, owner, guest, id)
}

fn audio_track(e: &mut Engine, name: &str, level: f32) -> soundcraft_model::TrackId {
    let s = e.session_mut();
    let track = s.add_track(TrackKind::Audio, ChannelFormat::Mono, Some(name));
    let audio = craft_audio::AudioBuffer {
        sample_rate: 48_000,
        channels: vec![vec![90.0; 2048].into_iter().chain(vec![level; 6000]).chain(vec![-90.0; 2048]).collect()],
    };
    let source = crate::io::add_source(s, "Generated recording with private edges", audio, None, FileFormat::Wav);
    let clip = Clip::audio(s.new_clip_id(), "Shared excerpt", source, 2048, 6000, 6000);
    crate::edit::place_clip(s, track, clip);
    track
}

fn move_clip(e: &mut Engine, track: soundcraft_model::TrackId, at: i64) {
    e.session_mut().track_mut(track).unwrap().playlist_mut().unwrap().clips[0].start = at;
}

fn place(e: &Engine, track: soundcraft_model::TrackId) -> i64 {
    e.session().track(track).unwrap().clips()[0].start
}

fn shared(e: &mut Engine, id: u64, track: soundcraft_model::TrackId) -> (String, u64) {
    let result = e.execute("collab.track_share", &json!({"project":id,"track":track})).unwrap();
    (result["key"].as_str().unwrap().to_owned(), result["revision"].as_u64().unwrap())
}

fn applied(e: &mut Engine, id: u64, key: &str, revision: u64) -> (soundcraft_model::TrackId, usize) {
    let value = e.execute("collab.track_apply", &json!({"project":id,"key":key,"revision":revision})).unwrap();
    (soundcraft_model::TrackId(value["track"].as_u64().unwrap()), value["downloaded_chunks"].as_u64().unwrap() as usize)
}

fn published(e: &mut Engine, id: u64, key: &str) -> (u64, usize) {
    let result = e.execute("collab.track_publish", &json!({"project":id,"key":key})).unwrap();
    (result["revision"].as_u64().unwrap(), result["uploaded_chunks"].as_u64().unwrap() as usize)
}

#[test]
fn collaboration_shares_only_the_selected_track_and_its_referenced_audio_frames() {
    let (mut server, mut owner, mut guest, id) = paired_project();
    let wanted = audio_track(&mut owner, "Public voice", 0.25);
    let hidden = audio_track(&mut owner, "Private guide", 0.75);
    // Put a separate private track on the same source, outside the excerpt.
    let same = owner.session().track(wanted).unwrap().clips()[0].source().unwrap();
    owner.session_mut().track_mut(hidden).unwrap().playlist_mut().unwrap().clips[0].content =
        soundcraft_model::ClipContent::Audio { source: same, offset: 0 };
    let (key, version) = shared(&mut owner, id, wanted);
    let credential = guest.collaboration.connection.as_ref().unwrap().token.clone();
    server.restart();
    guest = Engine::default();
    login(&mut guest, server.port, "guest", &credential);
    let tracks = guest.execute("collab.tracks", &json!({"project":id})).unwrap();
    assert_eq!(tracks["tracks"].as_array().unwrap().len(), 1);
    assert_eq!(tracks["tracks"][0]["name"], "Public voice");
    let (received, downloaded) = applied(&mut guest, id, &key, version);
    assert_eq!(downloaded, 2);
    assert_eq!(guest.session().tracks.len(), 1);
    assert_eq!(guest.session().sources.len(), 1);
    let t = guest.session().track(received).unwrap();
    assert_eq!(t.name, "Public voice");
    assert_eq!(place(&guest, received), 6000);
    let clip = &t.clips()[0];
    assert_eq!(clip.source_offset(), 0);
    let source = guest.session().pool.get(clip.source().unwrap()).unwrap();
    assert_eq!(source.buffer.channels[0], vec![0.25; 6000]);
    assert_eq!(std::fs::read_dir(server.store.0.join("collaboration-media").join(id.to_string())).unwrap().count(), 2);
    let rendered = soundcraft_mix::render_range(guest.session(), soundcraft_time::Range::new(6000, 6020), 256);
    assert!(rendered[0].iter().all(|sample| *sample > 0.0 && *sample <= 0.25));
}

#[test]
fn collaboration_publishes_and_selectively_applies_track_updates_without_resending_audio() {
    let (_server, mut owner, mut guest, id) = paired_project();
    let voice = audio_track(&mut owner, "Voice", 0.25);
    let backing = audio_track(&mut owner, "Backing", 0.125);
    let (a, initial_a) = shared(&mut owner, id, voice);
    let (b, initial_b) = shared(&mut owner, id, backing);
    let (local_a, _) = applied(&mut guest, id, &a, initial_a);
    let (local_b, _) = applied(&mut guest, id, &b, initial_b);
    let media_count = guest.session().sources.len();

    move_clip(&mut owner, voice, 28_000);
    move_clip(&mut owner, backing, 44_000);
    let (rev_a, sent_a) = published(&mut owner, id, &a);
    let (rev_b, sent_b) = published(&mut owner, id, &b);
    assert_eq!((sent_a, sent_b), (0, 0));
    let incoming = guest.execute("collab.tracks", &json!({"project":id})).unwrap();
    assert!(incoming["tracks"].as_array().unwrap().iter().any(|track| track["revision"] == rev_a));
    assert!(incoming["tracks"].as_array().unwrap().iter().any(|track| track["revision"] == rev_b));
    assert_eq!(applied(&mut guest, id, &a, rev_a), (local_a, 0));
    assert_eq!(place(&guest, local_a), 28_000);
    assert_eq!(place(&guest, local_b), 6000);
    assert_eq!(guest.session().tracks.len(), 2);
    assert_eq!(guest.session().sources.len(), media_count);
    assert_eq!(applied(&mut guest, id, &b, rev_b), (local_b, 0));
    assert_eq!(place(&guest, local_b), 44_000);
}

#[test]
fn collaboration_transfers_track_ownership_and_preserves_both_conflict_choices() {
    let (_server, mut owner, mut guest, id) = paired_project();
    let voice = audio_track(&mut owner, "Voice", 0.25);
    let (key, initial) = shared(&mut owner, id, voice);
    let (local, _) = applied(&mut guest, id, &key, initial);

    // Both sessions edit without sending any changes to their peer.
    move_clip(&mut owner, voice, 12_000);
    move_clip(&mut guest, local, 16_000);
    let (first, _) = published(&mut owner, id, &key);
    assert!(guest.execute("collab.track_publish", &json!({"project":id,"key":key})).is_err());
    let info = guest.execute("collab.track_review", &json!({"project":id,"key":key,"revision":first})).unwrap();
    assert_eq!(info["conflict"], true);
    assert_eq!(info["local"]["clips"][0]["at"], 16_000);
    assert_eq!(info["incoming"]["clips"][0]["at"], 12_000);
    assert!(guest.execute("collab.track_apply", &json!({"project":id,"key":key,"revision":first})).is_err());
    assert_eq!(place(&guest, local), 16_000);

    guest.execute("collab.track_request_ownership", &json!({"project":id,"key":key})).unwrap();
    owner.execute("collab.track_transfer_ownership", &json!({"project":id,"key":key,"member":"guest"})).unwrap();
    move_clip(&mut owner, voice, 36_000);
    let former = owner.execute("collab.track_publish", &json!({"project":id,"key":key})).unwrap_err();
    assert!(former.to_string().contains("does not own"));
    let local_choice = guest.execute("collab.track_apply", &json!({"project":id,"key":key,"revision":first,"resolution":"keep_local"})).unwrap();
    let remote_copy = soundcraft_model::TrackId(local_choice["comparison"].as_u64().unwrap());
    assert_eq!(place(&guest, local), 16_000);
    assert_eq!(place(&guest, remote_copy), 12_000);
    assert!(guest.session().track(remote_copy).unwrap().inactive);
    let (accepted, sent) = published(&mut guest, id, &key);
    assert_eq!(sent, 0);
    assert!(accepted > first);

    let incoming_choice =
        owner.execute("collab.track_apply", &json!({"project":id,"key":key,"revision":accepted,"resolution":"use_incoming"})).unwrap();
    let local_copy = soundcraft_model::TrackId(incoming_choice["comparison"].as_u64().unwrap());
    assert_eq!(place(&owner, voice), 16_000);
    assert_eq!(place(&owner, local_copy), 36_000);
    assert!(owner.session().track(local_copy).unwrap().inactive);
    let visible = owner.execute("collab.tracks", &json!({"project":id})).unwrap();
    assert_eq!(visible["tracks"][0]["owner"], "guest");
}
