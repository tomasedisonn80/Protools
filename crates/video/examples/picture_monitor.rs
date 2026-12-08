//! Receive one native picture-output connection. Raw RGBA goes to stdout, diagnostics to stderr.
use soundcraft_video::output::{self, Mode, Packet};
use std::io::{self, Write};
use std::net::{SocketAddr, TcpListener};
use std::time::Duration;

fn main() -> io::Result<()> {
    let address: SocketAddr = std::env::args().nth(1).unwrap_or_else(|| "127.0.0.1:50321".into()).parse().map_err(io::Error::other)?;
    if !address.ip().is_loopback() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "Use a loopback listen address"));
    }
    let listener = TcpListener::bind(address)?;
    eprintln!("Waiting for picture output on {}", listener.local_addr()?);
    let (mut stream, _) = listener.accept()?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    let mut mode: Option<Mode> = None;
    let mut stdout = io::stdout().lock();
    loop {
        match output::receive(&mut stream, mode) {
            Ok(Packet::Mode(next)) => {
                eprintln!("{}x{} {}/{} fps {:?}", next.width, next.height, next.rate_numerator, next.rate_denominator, next.color);
                // The raw stdout consumer cannot renegotiate its read layout.
                if mode.is_some_and(|old| (old.width, old.height) != (next.width, next.height)) {
                    output::acknowledge(&mut stream, false)?;
                    return Err(io::Error::new(io::ErrorKind::InvalidData, "The monitor's raw output raster changed"));
                }
                mode = Some(next);
                output::acknowledge(&mut stream, true)?;
            }
            Ok(Packet::Frame(frame)) => {
                stdout.write_all(&frame.rgba)?;
                stdout.flush()?;
                output::acknowledge(&mut stream, true)?;
            }
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
            Err(error) => return Err(error),
        }
    }
}
