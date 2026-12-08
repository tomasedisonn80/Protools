//! Framed RGBA transport for a separately running picture monitor. No codec or vendor device
//! API is assumed. A receiver must explicitly acknowledge each raster/rate/color mode.
use crate::{Frame, convert::ViewingSpace};
use std::io::{self, Read, Write};

const PROTOCOL: [u8; 4] = *b"SCV1";
const ACCEPT: u8 = 6;
const REJECT: u8 = 21;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mode {
    pub width: u32,
    pub height: u32,
    pub rate_numerator: u32,
    pub rate_denominator: u32,
    pub color: ViewingSpace,
}

impl Mode {
    pub fn bytes(self) -> io::Result<usize> {
        if !(1..=3840).contains(&self.width)
            || !(1..=2160).contains(&self.height)
            || self.rate_denominator == 0
            || !(1.0..=240.0).contains(&(f64::from(self.rate_numerator) / f64::from(self.rate_denominator)))
        {
            return Err(invalid("Unsupported picture raster or frame rate"));
        }
        Ok(self.width as usize * self.height as usize * 4)
    }
}

#[derive(Debug)]
pub enum Packet {
    Mode(Mode),
    Frame(Frame),
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

pub fn negotiate(stream: &mut (impl Read + Write), mode: Mode) -> io::Result<()> {
    mode.bytes()?;
    let mut header = [0; 21];
    header[..4].copy_from_slice(&PROTOCOL);
    for (dst, value) in header[4..20].chunks_exact_mut(4).zip([mode.width, mode.height, mode.rate_numerator, mode.rate_denominator]) {
        dst.copy_from_slice(&value.to_be_bytes());
    }
    header[20] = match mode.color {
        ViewingSpace::Srgb => 0,
        ViewingSpace::DisplayP3 => 1,
    };
    stream.write_all(&header)?;
    stream.flush()?;
    require_ack(stream, "Picture receiver rejected the proposed output mode")
}

/// Wait until the receiver has consumed the last frame. For a live stream, configure an I/O timeout.
pub fn confirm_frame(stream: &mut impl Read) -> io::Result<()> {
    require_ack(stream, "Picture receiver did not accept the frame")
}

fn require_ack(stream: &mut impl Read, error: &'static str) -> io::Result<()> {
    if read_array::<1>(stream)? != [ACCEPT] {
        return Err(invalid(error));
    }
    Ok(())
}

pub fn acknowledge(stream: &mut impl Write, accepted: bool) -> io::Result<()> {
    stream.write_all(&[if accepted { ACCEPT } else { REJECT }])?;
    stream.flush()
}

/// Write an image for the last accepted mode. TCP keeps accepted frames in order.
pub fn send_frame(stream: &mut impl Write, mode: Mode, frame: &Frame) -> io::Result<()> {
    if (frame.width, frame.height) != (mode.width, mode.height) || frame.rgba.len() != mode.bytes()? || !frame.time.is_finite() || frame.time < 0.0 {
        return Err(invalid("Picture frame does not match the negotiated mode"));
    }
    let mut header = [0; 17];
    header[0] = b'F';
    header[1..9].copy_from_slice(&(frame.index as u64).to_be_bytes());
    header[9..].copy_from_slice(&frame.time.to_be_bytes());
    stream.write_all(&header)?;
    stream.write_all(&frame.rgba)?;
    stream.flush()
}

fn read_array<const N: usize>(stream: &mut impl Read) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    stream.read_exact(&mut bytes)?;
    Ok(bytes)
}

/// Read a proposal or image. Pass the most recently accepted mode, if any. A proposal does not
/// take effect until the receiver has validated and acknowledged it.
pub fn receive(stream: &mut impl Read, mode: Option<Mode>) -> io::Result<Packet> {
    match read_array::<1>(stream)? {
        [b'S'] => {
            if read_array::<3>(stream)? != PROTOCOL[1..] {
                return Err(invalid("Unsupported picture transport version"));
            }
            let width = u32::from_be_bytes(read_array(stream)?);
            let height = u32::from_be_bytes(read_array(stream)?);
            let rate_numerator = u32::from_be_bytes(read_array(stream)?);
            let rate_denominator = u32::from_be_bytes(read_array(stream)?);
            let color = match read_array::<1>(stream)? {
                [0] => ViewingSpace::Srgb,
                [1] => ViewingSpace::DisplayP3,
                _ => return Err(invalid("Unsupported picture color space")),
            };
            let next = Mode { width, height, rate_numerator, rate_denominator, color };
            next.bytes()?;
            Ok(Packet::Mode(next))
        }
        [b'F'] => {
            let mode = mode.ok_or_else(|| invalid("Picture arrived before mode negotiation"))?;
            let index = usize::try_from(u64::from_be_bytes(read_array(stream)?)).map_err(|_| invalid("Invalid picture frame index"))?;
            let time = f64::from_be_bytes(read_array(stream)?);
            if !time.is_finite() || time < 0.0 {
                return Err(invalid("Invalid picture presentation timestamp"));
            }
            let mut rgba = vec![0; mode.bytes()?];
            stream.read_exact(&mut rgba)?;
            Ok(Packet::Frame(Frame { width: mode.width, height: mode.height, rgba, index, time }))
        }
        _ => Err(invalid("Unknown picture packet")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picture_wire_rejects_unnegotiated_and_mismatched_frames() {
        let mode = Mode { width: 2, height: 1, rate_numerator: 24000, rate_denominator: 1001, color: ViewingSpace::Srgb };
        let frame = Frame { width: 2, height: 1, index: 9, time: 0.35, rgba: vec![100; 8] };
        let mut wire = Vec::new();
        send_frame(&mut wire, mode, &frame).unwrap();
        assert!(receive(&mut &wire[..], None).is_err());
        assert!(matches!(receive(&mut &wire[..], Some(mode)).unwrap(), Packet::Frame(decoded) if decoded == frame));
        assert!(send_frame(&mut Vec::new(), Mode { width: 3, ..mode }, &frame).is_err());
        assert!(Mode { height: u32::MAX, ..mode }.bytes().is_err());
    }
}
