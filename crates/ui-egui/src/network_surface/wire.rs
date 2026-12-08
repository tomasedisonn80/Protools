//! The bounded OSC 1.0 message subset used by the network surface. TCP stream framing is a
//! big-endian int32 packet size followed by one OSC message; bundles are not accepted.
use std::io::{self, Read, Write};

const MAX_PACKET: usize = 1024;

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Arg {
    Int(i32),
    Float(f32),
    Text(String),
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Message {
    pub address: String,
    pub args: Vec<Arg>,
}

impl Message {
    pub fn new(address: &str, args: Vec<Arg>) -> Self {
        Self { address: address.into(), args }
    }
}

fn bad() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Invalid OSC surface packet")
}

fn string(dst: &mut Vec<u8>, value: &str) -> io::Result<()> {
    if value.as_bytes().contains(&0) || value.len() > 255 {
        return Err(bad());
    }
    dst.extend_from_slice(value.as_bytes());
    dst.resize((dst.len() + 1).next_multiple_of(4), 0);
    Ok(())
}

pub(crate) fn send(stream: &mut impl Write, message: &Message) -> io::Result<()> {
    let bytes = packet(message)?;
    stream.write_all(&(bytes.len() as u32).to_be_bytes())?;
    stream.write_all(&bytes)
}

pub(crate) fn packet(message: &Message) -> io::Result<Vec<u8>> {
    if !message.address.starts_with('/') || message.args.len() > 8 {
        return Err(bad());
    }
    let mut bytes = Vec::with_capacity(128);
    string(&mut bytes, &message.address)?;
    let tags: String = std::iter::once(',')
        .chain(message.args.iter().map(|arg| match arg {
            Arg::Int(_) => 'i',
            Arg::Float(_) => 'f',
            Arg::Text(_) => 's',
        }))
        .collect();
    string(&mut bytes, &tags)?;
    for arg in &message.args {
        match arg {
            Arg::Int(value) => bytes.extend_from_slice(&value.to_be_bytes()),
            Arg::Float(value) => bytes.extend_from_slice(&value.to_be_bytes()),
            Arg::Text(value) => string(&mut bytes, value)?,
        }
    }
    if bytes.len() > MAX_PACKET {
        return Err(bad());
    }
    Ok(bytes)
}

fn take_string<'a>(bytes: &mut &'a [u8]) -> io::Result<&'a str> {
    let end = bytes.iter().position(|&byte| byte == 0).filter(|&len| len <= 255).ok_or_else(bad)?;
    let n = (end + 1).next_multiple_of(4);
    let pad = bytes.get(end..n).ok_or_else(bad)?;
    if pad.iter().any(|&byte| byte != 0) {
        return Err(bad());
    }
    let text = std::str::from_utf8(&bytes[..end]).map_err(|_| bad())?;
    *bytes = &bytes[n..];
    Ok(text)
}

fn take_word(bytes: &mut &[u8]) -> io::Result<[u8; 4]> {
    let (word, tail) = bytes.split_first_chunk::<4>().ok_or_else(bad)?;
    *bytes = tail;
    Ok(*word)
}

pub(crate) fn decode(mut bytes: &[u8]) -> io::Result<Message> {
    let address = take_string(&mut bytes)?;
    let tags = take_string(&mut bytes)?.strip_prefix(',').ok_or_else(bad)?;
    if !address.starts_with('/') || tags.len() > 8 {
        return Err(bad());
    }
    let mut args = Vec::with_capacity(tags.len());
    for tag in tags.bytes() {
        args.push(match tag {
            b'i' => Arg::Int(i32::from_be_bytes(take_word(&mut bytes)?)),
            b'f' => Arg::Float(f32::from_be_bytes(take_word(&mut bytes)?)),
            b's' => Arg::Text(take_string(&mut bytes)?.into()),
            _ => return Err(bad()),
        });
    }
    if !bytes.is_empty() {
        return Err(bad());
    }
    Ok(Message::new(address, args))
}

#[derive(Default)]
pub(crate) struct Receiver {
    pending: Vec<u8>,
}

impl Receiver {
    fn take(&mut self) -> io::Result<Option<Message>> {
        let Some((length, contents)) = self.pending.split_first_chunk::<4>() else { return Ok(None) };
        let len = u32::from_be_bytes(*length) as usize;
        if !(8..=MAX_PACKET).contains(&len) || !len.is_multiple_of(4) {
            return Err(bad());
        }
        let Some(packet) = contents.get(..len) else { return Ok(None) };
        let message = decode(packet)?;
        self.pending.drain(..4 + len);
        Ok(Some(message))
    }

    /// Read at most one chunk per call, preserving fragments over socket timeouts. This keeps
    /// connection deadlines effective even when a peer sends bytes continuously.
    pub fn next(&mut self, stream: &mut impl Read) -> io::Result<Option<Message>> {
        if let Some(message) = self.take()? {
            return Ok(Some(message));
        }
        let mut buf = [0; 512];
        match stream.read(&mut buf) {
            Ok(0) => Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => {
                self.pending.extend_from_slice(&buf[..n]);
                self.take()
            }
            Err(error) if matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted) => Ok(None),
            Err(error) => Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn osc_surface_matches_padded_network_order_and_rejects_oversized_frames() {
        let message = Message::new("/test", vec![Arg::Int(-2), Arg::Float(0.5), Arg::Text("ok".into())]);
        let mut actual = vec![];
        send(&mut actual, &message).unwrap();
        let expected = b"\0\0\0\x1c/test\0\0\0,ifs\0\0\0\0\xff\xff\xff\xfe\x3f\0\0\0ok\0\0";
        assert_eq!(actual, expected);
        assert_eq!(Receiver::default().next(&mut &expected[..]).unwrap(), Some(message));
        assert!(Receiver::default().next(&mut &[0, 1, 0, 0][..]).is_err());
    }
}
