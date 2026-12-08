//! Resolve BS.2076 object and DirectSpeakers metadata to physical BW64 channels.

use super::{Error, ReadResult, ScenePart, presentations::Programme};
use craft_xml::{Doctype, El, Limits, Options};
use soundcraft_model::{ChannelFormat, Speaker, object_presentation::HeadphoneRender};
use std::collections::{HashMap, HashSet};

const MAX_PARTS: usize = 256;
const MAX_BLOCKS: usize = 100_000;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct MotionBlock {
    pub start: f64,
    pub duration: f64,
    pub interpolate: Option<f64>,
    pub position: [f32; 3],
    pub headphone: Option<HeadphoneRender>,
}

struct Assignment<'a> {
    index: usize,
    format: &'a str,
    pack: &'a str,
}

fn assignments(data: &[u8], channels: u16) -> ReadResult<HashMap<&str, Assignment<'_>>> {
    let field = |start| u16::from_le_bytes([data[start], data[start + 1]]);
    if data.len() < 4 || field(0) != channels || data.len() != 4 + usize::from(field(2)) * 40 {
        return Err(Error::invalid("ADM chna does not match the Wave channel count or assignment size"));
    }
    fn code(bytes: &[u8]) -> ReadResult<&str> {
        let end = bytes.iter().position(|byte| *byte == 0).unwrap_or(bytes.len());
        let text = std::str::from_utf8(&bytes[..end]).map_err(|_| Error::invalid("invalid text in chna channel assignment"))?;
        if text.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_') {
            Ok(text)
        } else {
            Err(Error::invalid("invalid identifiers in chna channel assignment"))
        }
    }
    let mut map = HashMap::new();
    for row in data[4..].chunks_exact(40) {
        let track = u16::from_le_bytes([row[0], row[1]]);
        let uid = code(&row[2..14])?;
        if !(1..=channels).contains(&track) || !uid.starts_with("ATU_") || uid.len() != 12 {
            return Err(Error::invalid("invalid physical track index or UID in chna"));
        }
        let row = Assignment { index: usize::from(track - 1), format: code(&row[14..28])?, pack: code(&row[28..39])? };
        if map.insert(uid, row).is_some() {
            return Err(Error::invalid("duplicate ADM channel UID"));
        }
    }
    Ok(map)
}

fn xml(bytes: &[u8]) -> ReadResult<El> {
    let end = bytes.iter().rposition(|&byte| byte != 0).map_or(0, |index| index + 1);
    let options = Options {
        limits: Limits { max_input: 16 * 1024 * 1024, max_depth: 48, max_nodes: 600_000, max_attrs: 32, ..Limits::DEFAULT },
        doctype: Doctype::Reject,
        ..Options::local().strict()
    };
    options.parse(&bytes[..end]).map_err(|error| Error::invalid(format!("invalid ADM XML: {error}")))
}

fn index<'a>(document: &'a El, node: &'a str, key: &str) -> ReadResult<HashMap<&'a str, &'a El>> {
    let mut result = HashMap::new();
    for element in document.children(node) {
        let id = element.attr(key).ok_or_else(|| Error::invalid(format!("{node} is missing {key}")))?;
        if result.insert(id, element).is_some() {
            return Err(Error::invalid(format!("duplicated ADM identifier {id}")));
        }
    }
    Ok(result)
}

fn references<'a>(node: &'a El, key: &'a str) -> impl Iterator<Item = String> + 'a {
    node.children(key).map(|child| child.text().trim().to_owned())
}

pub(super) fn parts(bytes: &[u8], chna: &[u8], channels: u16) -> ReadResult<(Vec<ScenePart>, Vec<Programme>)> {
    let root = xml(bytes)?;
    let document =
        root.descendants().find(|el| el.name == "audioFormatExtended").ok_or_else(|| Error::invalid("axml has no audioFormatExtended document"))?;
    let physical = assignments(chna, channels)?;
    let packs = index(document, "audioPackFormat", "audioPackFormatID")?;
    let channel_formats = index(document, "audioChannelFormat", "audioChannelFormatID")?;
    let track_formats = index(document, "audioTrackFormat", "audioTrackFormatID")?;
    let stream_formats = index(document, "audioStreamFormat", "audioStreamFormatID")?;
    let uids = index(document, "audioTrackUID", "UID")?;
    let objects = index(document, "audioObject", "audioObjectID")?;
    let mut timed_children = HashSet::new();
    for parent in document.children("audioObject") {
        for child in references(parent, "audioObjectIDRef") {
            if !objects.contains_key(child.as_str()) {
                return Err(Error::invalid(format!("unresolved nested ADM object {child}")));
            }
            if parent.attr("start").is_some() || parent.attr("duration").is_some() {
                timed_children.insert(child);
            }
        }
    }
    let mut parts = Vec::new();
    let mut used_indices = HashSet::new();
    let mut block_count = 0;
    for object in document.children("audioObject") {
        let Some(id) = object.attr("audioObjectID") else { continue };
        if id.len() != 7 || !id.starts_with("AO_") || !id[3..].bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(Error::invalid(format!("invalid audio object ID {id}")));
        }
        if object.child("audioComplementaryObjectIDRef").is_some() || object.child("alternativeValueSet").is_some() {
            return Err(Error::invalid(format!("alternative ADM mixes are unsupported on {id}")));
        }
        let track_refs: Vec<_> = references(object, "audioTrackUIDRef").collect();
        if track_refs.is_empty() {
            continue;
        }
        if timed_children.contains(id) {
            return Err(Error::invalid(format!("nested ADM start times are unsupported on {id}")));
        }
        let pack_refs: Vec<_> = references(object, "audioPackFormatIDRef").collect();
        let [pack] = pack_refs.as_slice() else { return Err(Error::invalid(format!("{id} requires one ADM pack"))) };
        let kind = packs.get(pack.as_str()).and_then(|entry| entry.attr("typeLabel")).or_else(|| pack.get(3..7));
        if !matches!(kind, Some("0001" | "0003")) {
            return Err(Error::invalid(format!("{id} uses an unsupported ADM pack type")));
        }
        let is_object = kind == Some("0003");
        let mut tracks = Vec::with_capacity(track_refs.len());
        for uid in &track_refs {
            let assignment = physical.get(uid.as_str()).ok_or_else(|| Error::invalid(format!("{id} refers to {uid}, absent from chna")))?;
            if !used_indices.insert(assignment.index) || (!assignment.pack.is_empty() && !assignment.pack.eq_ignore_ascii_case(pack)) {
                return Err(Error::invalid(format!("ambiguous or conflicting physical channel for {uid}")));
            }
            let declared = uids.get(uid.as_str());
            if declared.and_then(|node| node.child_text("audioPackFormatIDRef")).is_some_and(|value| value.trim() != pack) {
                return Err(Error::invalid(format!("mismatched ADM pack for {uid}")));
            }
            let from_assignment = resolve_channel(assignment.format, &track_formats, &stream_formats);
            let from_xml = declared.and_then(|node| {
                node.child_text("audioChannelFormatIDRef")
                    .or_else(|| node.child_text("audioTrackFormatIDRef"))
                    .and_then(|value| resolve_channel(value.trim(), &track_formats, &stream_formats))
            });
            let channel = match (from_assignment, from_xml) {
                (Some(a), Some(b)) if !a.eq_ignore_ascii_case(&b) => return Err(Error::invalid(format!("conflicting channel format for {uid}"))),
                (Some(channel), _) | (_, Some(channel)) => channel,
                _ => return Err(Error::invalid(format!("cannot resolve channel format for {uid}"))),
            };
            tracks.push((assignment.index, channel));
        }
        let start = time_attr(object, "start")?.unwrap_or(0.0);
        let duration = time_attr(object, "duration")?;
        let name = object.attr("audioObjectName").filter(|name| !name.trim().is_empty()).unwrap_or(id).to_owned();
        if is_object {
            let mut poses = Vec::with_capacity(tracks.len());
            for (_, channel) in &tracks {
                let channel =
                    channel_formats.get(channel.as_str()).ok_or_else(|| Error::invalid(format!("unknown object channel format {channel}")))?;
                let poses_for_channel = motion(channel)?;
                block_count += poses_for_channel.len();
                if block_count > MAX_BLOCKS {
                    return Err(Error::invalid("too many ADM motion blocks"));
                }
                poses.push(poses_for_channel);
            }
            if poses.len() == 2 && poses[0] == poses[1] {
                parts.push(ScenePart {
                    id: id.to_owned(),
                    name,
                    channels: tracks.into_iter().map(|(index, _)| index).collect(),
                    format: ChannelFormat::Stereo,
                    start,
                    duration,
                    motion: poses.pop(),
                });
            } else {
                let multiple = tracks.len() > 1;
                for ((index, _), pose) in tracks.into_iter().zip(poses) {
                    let name = if multiple { format!("{name} [{}]", index + 1) } else { name.clone() };
                    parts.push(ScenePart {
                        id: id.to_owned(),
                        name,
                        channels: vec![index],
                        format: ChannelFormat::Mono,
                        start,
                        duration,
                        motion: Some(pose),
                    });
                }
            }
        } else {
            let resolved = tracks
                .into_iter()
                .map(|(index, channel)| {
                    let speaker = bed_speaker(&channel, channel_formats.get(channel.as_str()).copied())
                        .ok_or_else(|| Error::invalid(format!("unsupported ADM bed speaker {channel}")))?;
                    Ok((speaker, index))
                })
                .collect::<ReadResult<Vec<_>>>()?;
            let format = ChannelFormat::ALL
                .into_iter()
                .find(|format| {
                    format.channels() == resolved.len() && format.speakers().iter().all(|speaker| resolved.iter().any(|(other, _)| other == speaker))
                })
                .ok_or_else(|| Error::invalid(format!("unsupported or repeated speaker layout on ADM bed {id}")))?;
            let channels =
                format.speakers().iter().filter_map(|speaker| resolved.iter().find(|(other, _)| other == speaker).map(|(_, index)| *index)).collect();
            parts.push(ScenePart { id: id.to_owned(), name, channels, format, start, duration, motion: None });
        }
        if parts.len() > MAX_PARTS {
            return Err(Error::invalid("too many ADM tracks"));
        }
    }
    if parts.is_empty() {
        return Err(Error::invalid("ADM master has no editable beds or objects"));
    }
    if used_indices.len() != usize::from(channels) {
        return Err(Error::invalid("some physical channels have no ADM bed or object assignment"));
    }
    let programmes = programmes(document, &objects, &parts)?;
    Ok((parts, programmes))
}

fn programmes(document: &El, objects: &HashMap<&str, &El>, parts: &[ScenePart]) -> ReadResult<Vec<Programme>> {
    if document.children("audioProgramme").next().is_none() {
        return Ok(Vec::new());
    }
    let content = index(document, "audioContent", "audioContentID")?;
    let concrete = parts.iter().map(|part| part.id.as_str()).collect::<HashSet<_>>();
    let mut seen_ids = HashSet::new();
    let mut result = Vec::new();
    for programme in document.children("audioProgramme") {
        if result.len() >= super::presentations::LIMIT {
            return Err(Error::invalid("too many ADM programmes"));
        }
        let id = programme
            .attr("audioProgrammeID")
            .filter(|id| valid_programme_id(id))
            .ok_or_else(|| Error::invalid("invalid or missing ADM programme ID"))?;
        if !seen_ids.insert(id) {
            return Err(Error::invalid(format!("duplicate ADM programme {id}")));
        }
        let name = programme.attr("audioProgrammeName").filter(|name| !name.trim().is_empty()).unwrap_or(id);
        let language = programme.attr("audioProgrammeLanguage").filter(|lang| !lang.trim().is_empty()).map(str::to_owned);
        let refs = programme_objects(programme, &content, objects, &concrete)?;
        result.push(Programme { id: id.to_owned(), name: name.to_owned(), language, objects: refs });
    }
    Ok(result)
}

fn valid_programme_id(id: &str) -> bool {
    id.strip_prefix("APR_").is_some_and(|suffix| suffix.len() == 4 && suffix.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

fn programme_objects(
    programme: &El,
    content: &HashMap<&str, &El>,
    objects: &HashMap<&str, &El>,
    concrete: &HashSet<&str>,
) -> ReadResult<Vec<String>> {
    let mut pending = Vec::new();
    for id in references(programme, "audioContentIDRef") {
        let node = content.get(id.as_str()).ok_or_else(|| Error::invalid(format!("unresolved ADM programme content {id}")))?;
        pending.extend(references(node, "audioObjectIDRef"));
        if pending.len() > MAX_PARTS * 4 {
            return Err(Error::invalid("too many ADM programme object references"));
        }
    }
    let mut visited = HashSet::new();
    let mut concrete_refs = Vec::new();
    while let Some(id) = pending.pop() {
        if !visited.insert(id.clone()) {
            continue;
        }
        if visited.len() > MAX_PARTS * 4 {
            return Err(Error::invalid("ADM programme object graph is too large"));
        }
        let node = objects.get(id.as_str()).ok_or_else(|| Error::invalid(format!("unresolved ADM programme object {id}")))?;
        if concrete.contains(id.as_str()) {
            concrete_refs.push(id);
        }
        pending.extend(references(node, "audioObjectIDRef"));
        if pending.len() > MAX_PARTS * 4 {
            return Err(Error::invalid("too many nested ADM programme object references"));
        }
    }
    if concrete_refs.is_empty() {
        return Err(Error::invalid("the ADM programme has no editable audio"));
    }
    concrete_refs.sort();
    Ok(concrete_refs)
}

fn resolve_channel(form: &str, tracks: &HashMap<&str, &El>, streams: &HashMap<&str, &El>) -> Option<String> {
    if form.starts_with("AC_") {
        return Some(form.to_owned());
    }
    if let Some(track) = tracks.get(form) {
        let stream = track.child_text("audioStreamFormatIDRef")?;
        return streams.get(stream.trim())?.child_text("audioChannelFormatIDRef").map(|value| value.trim().to_owned());
    }
    // BS.2094 common definitions have parallel channel and track identifiers for DirectSpeakers.
    let (common_id, format) = form.strip_prefix("AT_")?.split_once('_')?;
    (common_id.starts_with("000100") && common_id.len() == 8 && format == "01").then(|| format!("AC_{common_id}"))
}

fn bed_speaker(id: &str, channel: Option<&El>) -> Option<Speaker> {
    use Speaker::*;
    let name = channel.and_then(|channel| channel.child("audioBlockFormat")).and_then(|block| block.child_text("speakerLabel"));
    if let Some(name) = name {
        let value = name.trim().rsplit(':').next()?;
        return Some(match value {
            "M+030" | "L" => L,
            "M-030" | "R" => R,
            "M+000" | "C" => C,
            "LFE" | "LFE1" => Lfe,
            "M+110" | "Ls" => Ls,
            "M-110" | "Rs" => Rs,
            "M+022" | "Lc" => Lc,
            "M-022" | "Rc" => Rc,
            "M+180" | "Cs" => Cs,
            "M+090" | "Lss" => Lss,
            "M-090" | "Rss" => Rss,
            "M+135" | "M+150" | "Lrs" => Lrs,
            "M-135" | "M-150" | "Rrs" => Rrs,
            "M+060" | "Lw" => Lw,
            "M-060" | "Rw" => Rw,
            "U+030" | "U+045" | "Ltf" => Ltf,
            "U-030" | "U-045" | "Rtf" => Rtf,
            "U+090" | "Ltm" => Ltm,
            "U-090" | "Rtm" => Rtm,
            "U+110" | "U+135" | "Ltr" => Ltr,
            "U-110" | "U-135" | "Rtr" => Rtr,
            _ => return None,
        });
    }
    common_speaker(id)
}

fn common_speaker(id: &str) -> Option<Speaker> {
    use Speaker::*;
    let id = u32::from_str_radix(id.strip_prefix("AC_")?, 16).ok()?;
    Some(match id {
        0x00010001 => L,
        0x00010002 => R,
        0x00010003 => C,
        0x00010004 => Lfe,
        0x00010005 => Ls,
        0x00010006 => Rs,
        0x00010007 => Lc,
        0x00010008 => Rc,
        0x00010009 => Cs,
        0x0001000a => Lss,
        0x0001000b => Rss,
        0x0001001c => Lrs,
        0x0001001d => Rrs,
        0x00010018 => Lw,
        0x00010019 => Rw,
        0x0001000d | 0x00010022 => Ltf,
        0x0001000f | 0x00010023 => Rtf,
        0x00010013 => Ltm,
        0x00010014 => Rtm,
        0x00010010 | 0x0001001e => Ltr,
        0x00010012 | 0x0001001f => Rtr,
        _ => return None,
    })
}

fn motion(channel: &El) -> ReadResult<Vec<MotionBlock>> {
    let mut result = Vec::new();
    for entry in channel.children("audioBlockFormat") {
        let start = time_attr(entry, "rtime")?.unwrap_or(0.0);
        let duration = time_attr(entry, "duration")?.unwrap_or(0.0);
        let jump = entry.child("jumpPosition").filter(|node| matches!(node.text().trim(), "1" | "true"));
        let interpolate = jump.map(|node| node.attr("interpolationLength").map_or(Ok(0.0), seconds)).transpose()?;
        let cartesian = entry.child_text("cartesian").is_some_and(|value| matches!(value.trim(), "1" | "true"));
        let mut coordinates = HashMap::new();
        for point in entry.children("position").filter(|node| node.attr("bound").is_none()) {
            let coordinate = point.attr("coordinate").ok_or_else(|| Error::invalid("ADM position does not name its coordinate"))?;
            let value: f64 = point
                .text()
                .trim()
                .parse()
                .ok()
                .filter(|value: &f64| value.is_finite())
                .ok_or_else(|| Error::invalid("invalid ADM position value"))?;
            if coordinates.insert(coordinate, value).is_some() {
                return Err(Error::invalid("duplicate ADM position coordinate"));
            }
        }
        let get = |key| coordinates.get(key).copied();
        let required = |key| get(key).ok_or_else(|| Error::invalid(format!("ADM object position lacks {key}")));
        let [x, y, z] = if cartesian || get("X").is_some() {
            [required("X")?, required("Y")?, get("Z").unwrap_or(0.0)]
        } else {
            let azimuth = required("azimuth")?.to_radians();
            let elevation = required("elevation")?.to_radians();
            let distance = get("distance").unwrap_or(1.0);
            [-azimuth.sin() * elevation.cos() * distance, azimuth.cos() * elevation.cos() * distance, elevation.sin() * distance]
        };
        let position = [x.clamp(-1.0, 1.0) as f32, y.clamp(-1.0, 1.0) as f32, z.clamp(0.0, 1.0) as f32];
        if result.last().is_some_and(|previous: &MotionBlock| start <= previous.start || start + 1e-8 < previous.start + previous.duration) {
            return Err(Error::invalid("overlapping or out-of-order ADM motion blocks"));
        }
        let headphone = entry.child("headphoneVirtualise").map(parse_headphone).transpose()?;
        result.push(MotionBlock { start, duration, interpolate, position, headphone });
    }
    if result.is_empty() {
        return Err(Error::invalid("ADM object must declare at least one position"));
    }
    Ok(result)
}

fn parse_headphone(element: &El) -> ReadResult<HeadphoneRender> {
    let bypass = match element.attr("bypass").map(str::trim) {
        None | Some("0" | "false") => false,
        Some("1" | "true") => true,
        _ => return Err(Error::invalid("invalid ADM headphone bypass")),
    };
    let direct_to_reverberant_db = element.attr("DRR").map_or(Ok(HeadphoneRender::DEFAULT_DRR), |value| {
        value
            .trim()
            .parse()
            .ok()
            .filter(|ratio| HeadphoneRender::DRR.contains(ratio))
            .ok_or_else(|| Error::invalid("invalid ADM headphone direct-to-reverberant ratio"))
    })?;
    Ok(HeadphoneRender { bypass, direct_to_reverberant_db })
}

fn time_attr(element: &El, key: &str) -> ReadResult<Option<f64>> {
    element.attr(key).map(seconds).transpose()
}

fn seconds(value: &str) -> ReadResult<f64> {
    let finite = |value: &str| value.parse::<f64>().ok().filter(|value| value.is_finite() && *value >= 0.0);
    let fields: Vec<_> = value.trim().split(':').collect();
    let result = match fields.as_slice() {
        [single] => finite(single),
        [hours, minutes, seconds] => {
            let leading = hours.parse::<u32>().ok().zip(minutes.parse::<u32>().ok().filter(|minute| *minute < 60));
            let second = if let Some((whole, fraction)) = seconds.split_once('.')
                && let Some((samples, rate)) = fraction.split_once('S')
            {
                let fraction = samples.parse::<u32>().ok().zip(rate.parse::<u32>().ok().filter(|rate| *rate > 0));
                whole
                    .parse::<u32>()
                    .ok()
                    .zip(fraction)
                    .and_then(|(whole, (samples, rate))| (samples < rate).then(|| f64::from(whole) + f64::from(samples) / f64::from(rate)))
            } else {
                finite(seconds)
            };
            leading
                .zip(second.filter(|second| *second < 60.0))
                .map(|((hour, minute), second)| f64::from(hour) * 3600.0 + f64::from(minute) * 60.0 + second)
        }
        _ => None,
    };
    result.ok_or_else(|| Error::invalid(format!("invalid ADM time {value}")))
}

pub(super) fn timecode_rate(bytes: &[u8]) -> Option<String> {
    let root = xml(bytes).ok()?;
    let speed = root.child("SPEED")?;
    let rate = speed.child_text("TIMECODE_RATE")?;
    let rate = rate.trim();
    let positive = |value: &str| value.parse::<u32>().ok().is_some_and(|value| value > 0);
    (positive(rate) || rate.split_once('/').is_some_and(|(a, b)| positive(a) && positive(b))).then(|| rate.to_owned())
}
