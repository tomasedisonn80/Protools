//! Print pre-panner audio and editable spatial metadata in an ADM Broadcast Wave master.

use super::presentations::AudioPresentationPlan;
use crate::{EngineError, Result, io};
use craft_audio::{AudioBuffer, BitDepth, EncodeFormat, EncodeOptions};
use craft_xml::Writer;
use serde_json::{Value, json};
use soundcraft_model::{
    ChannelFormat, Clip, FileFormat, Session, Speaker, Track, TrackId, TrackKind, delivery_groups, object_presentation,
    surround_automation::SurroundLane,
};
use soundcraft_time::{Range, Samples};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

const MAX_CHANNELS: usize = 128;
const MAX_OBJECT_POINTS: usize = 50_000;

struct Component<'a> {
    track: &'a Track,
    id: String,
    pack: String,
    object: bool,
    channels: Vec<Channel>,
}

struct Channel {
    index: u16,
    uid: String,
    format: String,
    stream: String,
    track_format: String,
}

pub(crate) fn write(
    session: &Session,
    path: &Path,
    ids: &[TrackId],
    range: Range,
    renders: &[ChannelFormat],
    program: Option<super::program::Metadata>,
) -> Result<Value> {
    write_master(session, path, ids, range, renders, program, None)
}

pub(crate) fn write_presentations(session: &Session, path: &Path, range: Range, plan: &AudioPresentationPlan) -> Result<Value> {
    let tracks = plan.tracks(session)?;
    write_master(session, path, &tracks, range, &[], None, Some(plan))
}

fn write_master(
    session: &Session,
    path: &Path,
    ids: &[TrackId],
    range: Range,
    renders: &[ChannelFormat],
    program: Option<super::program::Metadata>,
    presentations: Option<&AudioPresentationPlan>,
) -> Result<Value> {
    if range.is_empty() || range.start < 0 {
        return Err(EngineError::Io("Choose a nonempty range at or after the session start".into()));
    }
    let (components, physical) = components(session, ids)?;
    let (xml, chna) = metadata(session, &components, physical as u16, range, presentations)?;
    let rate = session.sample_rate.hz();
    let stamp = session.timecode_start.saturating_add(range.start).max(0) as u64;
    let audio = print_components(session, &components, range)?;
    let bwf = craft_audio::BwfInfo::default().with_description(session.name.clone()).with_time_reference(stamp);
    let options = EncodeOptions::new(EncodeFormat::Wav).with_bit_depth(BitDepth::Int24).with_bwf(bwf).with_force_rf64(true);
    let mut wave = craft_audio::encode(&audio, &options).map_err(|error| EngineError::Io(error.to_string()))?;
    if wave.get(..4) != Some(b"RF64") || wave.get(12..16) != Some(b"ds64") || wave.len() < 48 {
        return Err(EngineError::Io("the audio encoder did not produce an RF64 header".into()));
    }
    let (num, den) = session.frame_rate.rational();
    let ixml = format!(
        "<BWFXML><SPEED><TIMECODE_RATE>{num}/{den}</TIMECODE_RATE><TIMECODE_FLAG>{}</TIMECODE_FLAG></SPEED></BWFXML>",
        if session.frame_rate.is_drop() { "DF" } else { "NDF" }
    );
    append_chunk(&mut wave, b"axml", xml.as_bytes());
    append_chunk(&mut wave, b"chna", &chna);
    append_chunk(&mut wave, b"iXML", ixml.as_bytes());
    if let Some(metadata) = &program {
        let data = serde_json::to_vec(metadata).map_err(|error| EngineError::Io(error.to_string()))?;
        append_chunk(&mut wave, &super::program::TAG, &data);
    }
    wave[..4].copy_from_slice(b"BW64");
    let riff_size = (wave.len() - 8) as u64;
    wave[20..28].copy_from_slice(&riff_size.to_le_bytes());
    let rendered = render_versions(session, &components, &audio, range, stamp, path, renders)?;
    let versions: Vec<_> = rendered.iter().map(|(path, _, channels)| json!({"path":path,"channels":channels,"frames":audio.frames()})).collect();
    io::write_adm_delivery(path, &wave, rendered)?;
    let mut report = json!({"path":path,"channels":physical,"frames":audio.frames(),"sample_rate":rate,"time_reference":stamp,"renders":versions,
        "objects":components.iter().filter(|part|part.object).count(),"beds":components.iter().filter(|part|!part.object).count()});
    if let Some(plan) = presentations {
        report["programmes"] = json!(
            plan.dialogue
                .iter()
                .enumerate()
                .map(|(index, entry)| { json!({"id":programme_id(index), "language":entry.language, "bed":plan.bed, "dialogue":entry.track}) })
                .collect::<Vec<_>>()
        );
    }
    if let Some(metadata) = program {
        report["program_metadata"] = json!(metadata);
    }
    Ok(report)
}

fn components<'a>(session: &'a Session, ids: &[TrackId]) -> Result<(Vec<Component<'a>>, usize)> {
    let mut components = Vec::new();
    let mut physical = 0;
    for (number, id) in ids.iter().enumerate() {
        let track = session
            .track(*id)
            .filter(|track| matches!(track.kind, TrackKind::Audio | TrackKind::Instrument | TrackKind::Aux))
            .ok_or_else(|| EngineError::Io(format!("ADM export requires an audio, instrument or aux track ({id})")))?;
        let object = object_presentation::is_object(&session.edit, track.id);
        if (object && track.channels() > 2) || (!object && track.format.speakers().is_empty()) {
            return Err(EngineError::Io(format!("{} has no supported ADM bed or object layout", track.name)));
        }
        let channel_count = track.channels();
        if physical + channel_count > MAX_CHANNELS {
            return Err(EngineError::Io(format!("ADM export supports up to {MAX_CHANNELS} channels")));
        }
        let kind = if object { 3 } else { 1 };
        let component_id = 0x1001 + number;
        let channels = (physical + 1..=physical + channel_count)
            .map(|index| {
                let code = format!("{kind:04X}{:04X}", 0x1000 + index);
                Channel {
                    index: index as u16,
                    uid: format!("ATU_{index:08X}"),
                    format: format!("AC_{code}"),
                    stream: format!("AS_{code}"),
                    track_format: format!("AT_{code}_01"),
                }
            })
            .collect();
        physical += channel_count;
        components.push(Component {
            track,
            id: format!("AO_{component_id:04X}"),
            pack: format!("AP_{kind:04X}{component_id:04X}"),
            object,
            channels,
        });
    }
    if components.is_empty() {
        return Err(EngineError::Io("Select at least one ADM bed or object track".into()));
    }
    Ok((components, physical))
}

fn print_components(session: &Session, components: &[Component<'_>], range: Range) -> Result<AudioBuffer> {
    let stems: Vec<_> = components.iter().map(|component| (component.track.id, None, component.channels.len())).collect();
    let channels = soundcraft_mix::render_aligned_commit_stems(session, &stems, range)
        .ok_or_else(|| {
            EngineError::Io("ADM audio could not be rendered within the offline limit; check that the selected tracks and inserts are online".into())
        })?
        .into_iter()
        .flatten()
        .collect();
    Ok(AudioBuffer { sample_rate: session.sample_rate.hz(), channels })
}

pub(crate) fn write_group(session: &Session, path: &Path, group: u16, range: Range, format: ChannelFormat) -> Result<Value> {
    if range.is_empty() || range.start < 0 {
        return Err(EngineError::Io("Choose a nonempty range at or after the session start".into()));
    }
    let names = delivery_groups::groups(&session.edit);
    let group = names.iter().find(|candidate| candidate.id == group).ok_or_else(|| EngineError::Io("Choose an existing delivery group".into()))?;
    let tracks = session
        .tracks
        .iter()
        .filter(|track| delivery_groups::membership(&session.edit, track.id) == Some(group.id))
        .map(|track| track.id)
        .collect::<Vec<_>>();
    if tracks.is_empty() {
        return Err(EngineError::Io("The delivery group has no assigned tracks".into()));
    }
    let (components, _) = components(session, &tracks)?;
    let source = print_components(session, &components, range)?;
    let stamp = session.timecode_start.saturating_add(range.start).max(0) as u64;
    let layout = if format == ChannelFormat::Stereo { ChannelFormat::Surround51 } else { format };
    let mut channels = render_scene(session, &components, &source, range, layout)?;
    if format == ChannelFormat::Stereo {
        channels = super::downmix::stereo(&session.edit, &channels)?;
    }
    let result = AudioBuffer { sample_rate: source.sample_rate, channels };
    let data = encode_speakers(&result, &session.name, stamp, path)?;
    io::write_adm_delivery(path, &data, Vec::new())?;
    Ok(json!({"path":path,"group":group.id,"name":group.name,"tracks":tracks,"format":format,"frames":result.frames(),
        "channels":result.channels.len(),"sample_rate":result.sample_rate,"time_reference":stamp}))
}

fn render_versions(
    session: &Session,
    components: &[Component<'_>],
    audio: &AudioBuffer,
    original: Range,
    stamp: u64,
    master: &Path,
    formats: &[ChannelFormat],
) -> Result<Vec<(std::path::PathBuf, Vec<u8>, usize)>> {
    if formats.is_empty() {
        return Ok(Vec::new());
    }
    let surround = ChannelFormat::Surround51;
    let speaker_audio = render_scene(session, components, audio, original, surround)?;
    let mut files = Vec::new();
    for &format in formats {
        let channels = if format == ChannelFormat::Stereo { super::downmix::stereo(&session.edit, &speaker_audio)? } else { speaker_audio.clone() };
        let rendered = AudioBuffer { sample_rate: audio.sample_rate, channels };
        let path = render_path(master, format)?;
        let encoded = encode_speakers(&rendered, &session.name, stamp, &path)?;
        files.push((path, encoded, format.channels()));
    }
    Ok(files)
}

pub(super) fn render_path(master: &Path, format: ChannelFormat) -> Result<std::path::PathBuf> {
    let stem = master
        .file_stem()
        .and_then(std::ffi::OsStr::to_str)
        .filter(|stem| !stem.is_empty())
        .ok_or_else(|| EngineError::Io("The ADM master needs a file name".into()))?;
    Ok(master.with_file_name(format!("{stem} {}.wav", format.label())))
}

fn encode_speakers(audio: &AudioBuffer, name: &str, stamp: u64, path: &Path) -> Result<Vec<u8>> {
    let opts = EncodeOptions::new(EncodeFormat::Wav)
        .with_bit_depth(BitDepth::Int24)
        .with_bwf(craft_audio::BwfInfo::default().with_description(name).with_time_reference(stamp));
    craft_audio::encode(audio, &opts).map_err(|error| EngineError::Io(format!("{}: {error}", path.display())))
}

fn render_scene(
    session: &Session,
    components: &[Component<'_>],
    audio: &AudioBuffer,
    original: Range,
    layout: ChannelFormat,
) -> Result<Vec<Vec<f32>>> {
    let mut scene = Session::new(&session.name, session.sample_rate);
    let local = Range::new(0, original.len());
    let mut first = 0;
    for component in components {
        let take = component.channels.len();
        let channel_audio = AudioBuffer { sample_rate: audio.sample_rate, channels: audio.channels[first..first + take].to_vec() };
        first += take;
        let source = io::add_source(&mut scene, "ADM print", channel_audio, None, FileFormat::Wav);
        let track = scene.add_track(TrackKind::Audio, component.track.format, Some(&component.track.name));
        let clip = scene.new_clip_id();
        crate::edit::place_clip(&mut scene, track, Clip::audio(clip, component.track.name.clone(), source, 0, 0, local.len()));
        if component.object {
            let motion = points(session, component.track, original)?;
            scene.edit.set_flag(&format!("object.{track}"), true);
            let presentation = object_presentation::ObjectPresentation::read(&session.edit, component.track.id);
            presentation.store(&mut scene.edit, track);
            if let Some(track) = scene.track_mut(track) {
                let fields = [SurroundLane::LeftRight, SurroundLane::FrontBack, SurroundLane::Height];
                for (axis, field) in fields.into_iter().enumerate() {
                    if let Some(param) = soundcraft_model::AutoParam::parse(field.id()) {
                        let lane = track.lane_mut(&param);
                        for (at, position) in &motion {
                            lane.set_point(*at, position[axis]);
                        }
                    }
                }
                track.mixer.surround = Some(SurroundLane::read_position(component.track, &session.edit, original.start));
            }
        }
    }
    crate::cmd::set_main_format(&mut scene, layout);
    let speaker_audio = soundcraft_mix::render_range(&scene, local, 1024);
    if speaker_audio.len() != layout.channels() || speaker_audio.iter().any(|channel| channel.len() != audio.frames()) {
        return Err(EngineError::Io("The ADM re-render exceeded the offline limit".into()));
    }
    Ok(speaker_audio)
}

fn programme_id(index: usize) -> String {
    format!("APR_{:04X}", 0x1001 + index)
}

fn content_id(index: usize) -> String {
    format!("ACO_{:04X}", 0x1001 + index)
}

fn language_programmes(document: &mut Writer, components: &[Component<'_>], end: &str, plan: &AudioPresentationPlan) {
    // Validation placed the shared bed first and dialogue tracks in programme order.
    for (index, (entry, component)) in plan.dialogue.iter().zip(components.iter().skip(1)).enumerate() {
        document
            .tag("audioProgramme")
            .attr("audioProgrammeID", programme_id(index))
            .attr("audioProgrammeName", entry.name.as_deref().unwrap_or(&component.track.name))
            .attr("audioProgrammeLanguage", &entry.language)
            .attr("start", "00:00:00.00000")
            .attr("end", end)
            .open();
        document.tag("audioContentIDRef").text(&content_id(0));
        document.tag("audioContentIDRef").text(&content_id(index + 1));
        document.close();
    }
    for (index, component) in components.iter().enumerate() {
        let content = document.tag("audioContent").attr("audioContentID", content_id(index)).attr("audioContentName", &component.track.name);
        if let Some(entry) = index.checked_sub(1).and_then(|index| plan.dialogue.get(index)) {
            content.attr("audioContentLanguage", &entry.language).open();
        } else {
            content.open();
        }
        document.tag("audioObjectIDRef").text(&component.id);
        document.close();
    }
}

fn single_programme(document: &mut Writer, session: &Session, components: &[Component<'_>], end: &str) {
    document
        .tag("audioProgramme")
        .attr("audioProgrammeID", "APR_1001")
        .attr("audioProgrammeName", &session.name)
        .attr("start", "00:00:00.00000")
        .attr("end", end)
        .open();
    let names = delivery_groups::groups(&session.edit).into_iter().map(|group| (group.id, group.name)).collect::<BTreeMap<_, _>>();
    let mut content: BTreeMap<u16, Vec<&str>> = BTreeMap::new();
    for component in components {
        let group = delivery_groups::membership(&session.edit, component.track.id).filter(|id| names.contains_key(id)).unwrap_or(0);
        content.entry(group).or_default().push(&component.id);
    }
    let content_id = |group| format!("ACO_{:04X}", 0x1001u16 + group);
    for &group in content.keys() {
        document.tag("audioContentIDRef").text(&content_id(group));
    }
    document.close();
    for (group, objects) in content {
        let name = names.get(&group).copied().unwrap_or("SoundCraft mix");
        document.tag("audioContent").attr("audioContentID", &content_id(group)).attr("audioContentName", name).open();
        for object in objects {
            document.tag("audioObjectIDRef").text(object);
        }
        document.close();
    }
}

fn metadata(
    session: &Session,
    components: &[Component<'_>],
    channels: u16,
    range: Range,
    plan: Option<&AudioPresentationPlan>,
) -> Result<(String, Vec<u8>)> {
    let rate = session.sample_rate.hz();
    let mut document = Writer::document();
    document.tag("ebuCoreMain").attr("xmlns", "urn:ebu:metadata-schema:ebuCore_2017").open();
    document.tag("coreMetadata").open();
    document.tag("format").open();
    document.tag("audioFormatExtended").attr("version", "ITU-R_BS.2076-2").open();
    let end = sample_time(range.len(), rate);
    if let Some(plan) = plan {
        language_programmes(&mut document, components, &end, plan);
    } else {
        single_programme(&mut document, session, components, &end);
    }
    let mut chna = Vec::with_capacity(4 + usize::from(channels) * 40);
    chna.extend_from_slice(&channels.to_le_bytes());
    chna.extend_from_slice(&channels.to_le_bytes());
    let mut position_count = 0;
    for component in components {
        document
            .tag("audioObject")
            .attr("audioObjectID", &component.id)
            .attr("audioObjectName", &component.track.name)
            .attr("start", "00:00:00.00000")
            .attr("duration", sample_time(range.len(), rate))
            .open();
        document.tag("audioPackFormatIDRef").text(&component.pack);
        for channel in &component.channels {
            document.tag("audioTrackUIDRef").text(&channel.uid);
            chna.extend_from_slice(&channel.index.to_le_bytes());
            chna.extend_from_slice(channel.uid.as_bytes());
            chna.extend_from_slice(channel.track_format.as_bytes());
            chna.extend_from_slice(component.pack.as_bytes());
            chna.push(0);
        }
        document.close();
        let (kind, code) = if component.object { ("Objects", "0003") } else { ("DirectSpeakers", "0001") };
        document
            .tag("audioPackFormat")
            .attr("audioPackFormatID", &component.pack)
            .attr("audioPackFormatName", &component.track.name)
            .attr("typeDefinition", kind)
            .attr("typeLabel", code)
            .open();
        for channel in &component.channels {
            document.tag("audioChannelFormatIDRef").text(&channel.format);
        }
        document.close();
        let motion = if component.object {
            let values = points(session, component.track, range)?;
            position_count += values.len() * component.channels.len();
            if position_count > MAX_OBJECT_POINTS {
                return Err(EngineError::Io("The selected objects have too many ADM positions to export together".into()));
            }
            Some(values)
        } else {
            None
        };
        let headphone = object_presentation::HeadphoneRender::read(&session.edit, component.track.id);
        for (ordinal, channel) in component.channels.iter().enumerate() {
            document
                .tag("audioChannelFormat")
                .attr("audioChannelFormatID", &channel.format)
                .attr("audioChannelFormatName", format!("{} {}", component.track.name, ordinal + 1))
                .attr("typeDefinition", kind)
                .attr("typeLabel", code)
                .open();
            if let Some(motion) = &motion {
                object_blocks(&mut document, channel, motion, rate, headphone);
            } else {
                bed_block(&mut document, channel, component.track.format.speakers()[ordinal]);
            }
            document.close();
        }
        for channel in &component.channels {
            document
                .tag("audioStreamFormat")
                .attr("audioStreamFormatID", &channel.stream)
                .attr("audioStreamFormatName", "PCM stream")
                .attr("formatLabel", "0001")
                .attr("formatDefinition", "PCM")
                .open();
            document.tag("audioChannelFormatIDRef").text(&channel.format);
            document.tag("audioTrackFormatIDRef").text(&channel.track_format);
            document.close();
            document
                .tag("audioTrackFormat")
                .attr("audioTrackFormatID", &channel.track_format)
                .attr("audioTrackFormatName", "PCM track")
                .attr("formatLabel", "0001")
                .attr("formatDefinition", "PCM")
                .open();
            document.tag("audioStreamFormatIDRef").text(&channel.stream);
            document.close();
            document.tag("audioTrackUID").attr("UID", &channel.uid).attr("sampleRate", rate).attr("bitDepth", 24).open();
            document.tag("audioTrackFormatIDRef").text(&channel.track_format);
            document.tag("audioPackFormatIDRef").text(&component.pack);
            document.close();
        }
    }
    let xml = document.finish();
    if xml.len() > 16 * 1024 * 1024 {
        return Err(EngineError::Io("ADM object metadata exceeds the export limit".into()));
    }
    Ok((xml, chna))
}

fn points(session: &Session, track: &Track, range: Range) -> Result<Vec<(Samples, [f32; 3])>> {
    let mut times = BTreeSet::from([range.start, range.end - 1]);
    for lane in track.automation.iter().filter(|lane| SurroundLane::from_param(&lane.param).is_some()) {
        for point in lane.points.iter().filter(|point| range.contains(point.at)) {
            times.insert(point.at);
            if times.len() > MAX_OBJECT_POINTS {
                return Err(EngineError::Io(format!("{} has too many ADM object positions in the selected range", track.name)));
            }
        }
    }
    Ok(times
        .into_iter()
        .map(|time| {
            let pan = SurroundLane::read_position(track, &session.edit, time);
            (time - range.start, [pan.x, pan.y, pan.z])
        })
        .collect())
}

fn object_blocks(
    xml: &mut Writer,
    channel: &Channel,
    points: &[(Samples, [f32; 3])],
    rate: u32,
    headphone: Option<object_presentation::HeadphoneRender>,
) {
    let mut start = 0;
    for (number, &(end, position)) in points.iter().enumerate() {
        block(xml, channel, number + 1).attr("rtime", sample_time(start, rate)).attr("duration", sample_time(end - start + 1, rate)).open();
        xml.tag("cartesian").text("1");
        for (axis, value) in ["X", "Y", "Z"].into_iter().zip(position) {
            xml.tag("position").attr("coordinate", axis).text(&value.to_string());
        }
        if number > 0 {
            xml.tag("jumpPosition").attr("interpolationLength", format!("{:.10}", (end - start) as f64 / f64::from(rate))).text("1");
        }
        if let Some(headphone) = headphone {
            xml.tag("headphoneVirtualise").attr("bypass", u8::from(headphone.bypass)).attr("DRR", headphone.direct_to_reverberant_db).empty();
        }
        xml.close();
        start = end + 1;
    }
}

fn block<'a>(xml: &'a mut Writer, channel: &Channel, number: usize) -> craft_xml::Tag<'a> {
    let id = &channel.format[3..];
    xml.tag("audioBlockFormat").attr("audioBlockFormatID", format!("AB_{id}_{number:08X}"))
}

fn bed_block(xml: &mut Writer, channel: &Channel, speaker: Speaker) {
    block(xml, channel, 1).open();
    let label = match speaker {
        Speaker::L => "M+030",
        Speaker::R => "M-030",
        Speaker::C => "M+000",
        Speaker::Lfe => "LFE",
        Speaker::Ls => "M+110",
        Speaker::Rs => "M-110",
        Speaker::Lc => "M+022",
        Speaker::Rc => "M-022",
        Speaker::Cs => "M+180",
        Speaker::Lss => "M+090",
        Speaker::Rss => "M-090",
        Speaker::Lrs => "M+150",
        Speaker::Rrs => "M-150",
        Speaker::Lw => "M+060",
        Speaker::Rw => "M-060",
        Speaker::Ltf => "U+045",
        Speaker::Rtf => "U-045",
        Speaker::Ltm => "U+090",
        Speaker::Rtm => "U-090",
        Speaker::Ltr => "U+135",
        Speaker::Rtr => "U-135",
    };
    xml.tag("speakerLabel").text(&format!("urn:itu:bs:2051:0:speaker:{label}"));
    xml.tag("position").attr("coordinate", "azimuth").text(&(-speaker.azimuth()).to_string());
    xml.tag("position").attr("coordinate", "elevation").text(&speaker.elevation().to_string());
    xml.tag("position").attr("coordinate", "distance").text("1");
    xml.close();
}

fn sample_time(samples: Samples, rate: u32) -> String {
    let count = samples / i64::from(rate);
    let remainder = samples % i64::from(rate);
    let fraction = i128::from(remainder) * 1_000_000_000_000 / i128::from(rate);
    format!("{:02}:{:02}:{:02}.{fraction:012}", count / 3600, (count / 60) % 60, count % 60)
}

fn append_chunk(wave: &mut Vec<u8>, id: &[u8; 4], chunk: &[u8]) {
    wave.extend_from_slice(id);
    wave.extend_from_slice(&(chunk.len() as u32).to_le_bytes());
    wave.extend_from_slice(chunk);
    if !chunk.len().is_multiple_of(2) {
        wave.push(0);
    }
}
