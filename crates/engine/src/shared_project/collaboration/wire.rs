use super::{Credentials, Error, Reply, Request, Store};
use crate::{EngineError, Result, file_access};
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const FRAME_LIMIT: usize = 2 * 1024 * 1024;
const DEADLINE: Duration = Duration::from_millis(850);
const LISTEN_INTERVAL: Duration = Duration::from_millis(8);

pub(super) struct Host {
    pub(super) store: Store,
    pub(super) port: u16,
    stop: Arc<AtomicBool>,
}

impl Host {
    pub(super) fn start(store: Store, port: u16) -> Result<Self> {
        store.check()?;
        let roots = file_access::AutomationRoots::new(&[&store.root], &[&store.root]).map_err(|e| EngineError::Io(e.to_string()))?;
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).map_err(local)?;
        listener.set_nonblocking(true).map_err(local)?;
        let port = listener.local_addr().map_err(local)?.port();
        let stop = Arc::new(AtomicBool::new(false));
        let shutdown = Arc::clone(&stop);
        let worker_store = store.clone();
        std::thread::Builder::new()
            .name("soundcraft-collaboration".into())
            .spawn(move || {
                file_access::confine(roots.as_ref(), || {
                    while !shutdown.load(Ordering::Acquire) {
                        match listener.accept() {
                            Ok((mut stream, _)) => {
                                let _ = serve(&worker_store, &mut stream);
                            }
                            Err(e) if e.kind() == io::ErrorKind::WouldBlock => std::thread::sleep(LISTEN_INTERVAL),
                            Err(_) => break,
                        }
                    }
                });
            })
            .map_err(local)?;
        Ok(Self { store, port, stop })
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

fn local(e: io::Error) -> EngineError {
    EngineError::Io(format!("Collaboration host: {e}"))
}

fn serve(store: &Store, stream: &mut TcpStream) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_nodelay(true)?;
    let request: Request = read(stream)?;
    let reply = if request.version == super::VERSION && super::is_account(&request.account) && super::is_token(&request.token) {
        store.request(&request.account, &request.token, request.command)
    } else {
        Reply::Err(Error::Unauthorized)
    };
    write(stream, &reply)
}

pub(super) fn exchange(credentials: &Credentials, command: super::Command) -> Result<serde_json::Value> {
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, credentials.port));
    let wrapped = || {
        let mut stream = TcpStream::connect_timeout(&address, DEADLINE)?;
        stream.set_nodelay(true)?;
        let request = Request { version: super::VERSION, account: credentials.account.clone(), token: credentials.token.clone(), command };
        write(&mut stream, &request)?;
        read::<Reply>(&mut stream)
    };
    match wrapped().map_err(|_| EngineError::Io("Could not reach the collaboration service".into()))? {
        Reply::Ok(value) => Ok(value),
        Reply::Err(reason) => Err(EngineError::Io(reason.label().into())),
    }
}

fn remaining(before: Instant) -> io::Result<Duration> {
    DEADLINE.checked_sub(before.elapsed()).filter(|d| !d.is_zero()).ok_or_else(|| io::ErrorKind::TimedOut.into())
}

fn read_exact(stream: &mut TcpStream, mut out: &mut [u8], started: Instant) -> io::Result<()> {
    while !out.is_empty() {
        stream.set_read_timeout(Some(remaining(started)?))?;
        match stream.read(out) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => out = &mut out[n..],
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn read<T: serde::de::DeserializeOwned>(stream: &mut TcpStream) -> io::Result<T> {
    let started = Instant::now();
    let mut prefix = [0; 4];
    read_exact(stream, &mut prefix, started)?;
    let size = u32::from_be_bytes(prefix) as usize;
    if size == 0 || size > FRAME_LIMIT {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut body = vec![0; size];
    read_exact(stream, &mut body, started)?;
    serde_json::from_slice(&body).map_err(io::Error::other)
}

fn write(stream: &mut TcpStream, data: &impl serde::Serialize) -> io::Result<()> {
    let started = Instant::now();
    let body = serde_json::to_vec(data).map_err(io::Error::other)?;
    if body.len() > FRAME_LIMIT {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let prefix = (body.len() as u32).to_be_bytes();
    for mut bytes in [prefix.as_slice(), body.as_slice()] {
        while !bytes.is_empty() {
            stream.set_write_timeout(Some(remaining(started)?))?;
            match stream.write(bytes) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(n) => bytes = &bytes[n..],
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
    }
    Ok(())
}
