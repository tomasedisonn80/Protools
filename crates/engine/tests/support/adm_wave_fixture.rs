//! Original BW64 fixture with metadata after fully interleaved PCM.

pub fn mixed_master() -> Vec<u8> {
    let xml = br#"<?xml version="1.0" encoding="UTF-8"?>
<ebuCoreMain xmlns="urn:ebu:metadata-schema:ebuCore_2019"><coreMetadata><format><audioFormatExtended version="ITU-R_BS.2076-2">
  <audioProgramme audioProgrammeID="APR_1001" audioProgrammeName="Original Programme"><audioContentIDRef>ACO_1001</audioContentIDRef></audioProgramme>
  <audioContent audioContentID="ACO_1001" audioContentName="Fixture"><audioObjectIDRef>AO_1001</audioObjectIDRef><audioObjectIDRef>AO_1002</audioObjectIDRef></audioContent>
  <audioObject audioObjectID="AO_1001" audioObjectName="Music Bed">
    <audioPackFormatIDRef>AP_00010002</audioPackFormatIDRef><audioTrackUIDRef>ATU_00000002</audioTrackUIDRef><audioTrackUIDRef>ATU_00000003</audioTrackUIDRef>
  </audioObject>
  <audioObject audioObjectID="AO_1002" audioObjectName="Traveling Tone" start="00:00:00.2400S48000" duration="00:00:00.15000">
    <audioPackFormatIDRef>AP_00031001</audioPackFormatIDRef><audioTrackUIDRef>ATU_00000001</audioTrackUIDRef>
  </audioObject>
  <audioPackFormat audioPackFormatID="AP_00031001" audioPackFormatName="Moving Tone" typeLabel="0003" typeDefinition="Objects"><audioChannelFormatIDRef>AC_00031001</audioChannelFormatIDRef></audioPackFormat>
  <audioChannelFormat audioChannelFormatID="AC_00031001" audioChannelFormatName="Coordinates" typeLabel="0003" typeDefinition="Objects">
    <audioBlockFormat audioBlockFormatID="AB_00031001_00000001" rtime="00:00:00.00000" duration="00:00:00.05000"><cartesian>1</cartesian><position coordinate="X">-0.75</position><position coordinate="Y">0.25</position><position coordinate="Z">0.5</position></audioBlockFormat>
    <audioBlockFormat audioBlockFormatID="AB_00031001_00000002" rtime="00:00:00.05000" duration="00:00:00.05000"><cartesian>1</cartesian><position coordinate="X">0.5</position><position coordinate="Y">-0.5</position><position coordinate="Z">0.25</position><jumpPosition>1</jumpPosition></audioBlockFormat>
    <audioBlockFormat audioBlockFormatID="AB_00031001_00000003" rtime="00:00:00.10000" duration="00:00:00.05000"><position coordinate="azimuth">30</position><position coordinate="elevation">0</position><position coordinate="distance">1</position></audioBlockFormat>
  </audioChannelFormat>
  <audioTrackUID UID="ATU_00000001"><audioChannelFormatIDRef>AC_00031001</audioChannelFormatIDRef><audioPackFormatIDRef>AP_00031001</audioPackFormatIDRef></audioTrackUID>
  <audioTrackUID UID="ATU_00000002"><audioTrackFormatIDRef>AT_00010001_01</audioTrackFormatIDRef><audioPackFormatIDRef>AP_00010002</audioPackFormatIDRef></audioTrackUID>
  <audioTrackUID UID="ATU_00000003"><audioTrackFormatIDRef>AT_00010002_01</audioTrackFormatIDRef><audioPackFormatIDRef>AP_00010002</audioPackFormatIDRef></audioTrackUID>
</audioFormatExtended></format></coreMetadata></ebuCoreMain>"#;
    let mut chna = Vec::new();
    chna.extend_from_slice(&3_u16.to_le_bytes());
    chna.extend_from_slice(&3_u16.to_le_bytes());
    for (index, uid, channel, pack) in [
        (2_u16, b"ATU_00000003", &b"AT_00010002_01"[..], b"AP_00010002"),
        (1_u16, b"ATU_00000001", &b"AC_00031001"[..], b"AP_00031001"),
        (3_u16, b"ATU_00000002", &b"AT_00010001_01"[..], b"AP_00010002"),
    ] {
        chna.extend_from_slice(&index.to_le_bytes());
        chna.extend_from_slice(uid);
        chna.extend_from_slice(channel);
        chna.resize(chna.len() + 14 - channel.len(), 0);
        chna.extend_from_slice(pack);
        chna.push(0);
    }
    let mut fmt = Vec::new();
    fmt.extend_from_slice(&1_u16.to_le_bytes());
    fmt.extend_from_slice(&3_u16.to_le_bytes());
    fmt.extend_from_slice(&48_000_u32.to_le_bytes());
    fmt.extend_from_slice(&288_000_u32.to_le_bytes());
    fmt.extend_from_slice(&6_u16.to_le_bytes());
    fmt.extend_from_slice(&16_u16.to_le_bytes());
    let mut bext = vec![0; 602];
    bext[338..346].copy_from_slice(&96_000_u64.to_le_bytes());
    let mut bytes = b"BW64\xFF\xFF\xFF\xFFWAVE".to_vec();
    let frames = 9_600_u64;
    let mut ds64 = [0; 28];
    ds64[8..16].copy_from_slice(&(frames * 6).to_le_bytes());
    ds64[16..24].copy_from_slice(&frames.to_le_bytes());
    chunk(&mut bytes, b"ds64", &ds64);
    chunk(&mut bytes, b"fmt ", &fmt);
    chunk(&mut bytes, b"bext", &bext);
    bytes.extend_from_slice(b"data\xFF\xFF\xFF\xFF");
    for frame in 0..frames {
        for value in [if frame >= 2_400 { 4096_i16 } else { 0 }, -8192_i16, 16384_i16] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
    }
    chunk(&mut bytes, b"axml", xml);
    chunk(&mut bytes, b"chna", &chna);
    chunk(&mut bytes, b"iXML", br#"<BWFXML><SPEED><TIMECODE_RATE>25/1</TIMECODE_RATE><TIMECODE_FLAG>NDF</TIMECODE_FLAG></SPEED></BWFXML>"#);
    let length = (bytes.len() - 8) as u64;
    bytes[20..28].copy_from_slice(&length.to_le_bytes());
    bytes
}

fn chunk(bytes: &mut Vec<u8>, name: &[u8; 4], body: &[u8]) {
    bytes.extend_from_slice(name);
    bytes.extend_from_slice(&(body.len() as u32).to_le_bytes());
    bytes.extend_from_slice(body);
    if !body.len().is_multiple_of(2) {
        bytes.push(0);
    }
}
