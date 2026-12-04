//! Resolve catalog placeholders on a single worker while the session remains open.

use crate::{SoundApp, import::with_launch_access};
use soundcraft_engine::{
    file_access::{self, Access, AutomationRoots},
    io::{CatalogPlaceholder, WorkspaceFileVersion},
};
use soundcraft_model::{Session, SourceAudio, SourceId};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{
    Arc,
    mpsc::{Receiver, TryRecvError, channel},
};
use web_time::{Duration, Instant};

const POLL_INTERVAL: Duration = Duration::from_secs(2);

type Rejected = Vec<(SourceId, WorkspaceFileVersion)>;
type Restored = (CatalogPlaceholder, Arc<SourceAudio>);

#[derive(Default)]
pub(crate) struct CatalogAudioResolver {
    scopes: BTreeMap<SourceId, Option<Arc<AutomationRoots>>>,
    rejected: BTreeMap<SourceId, WorkspaceFileVersion>,
    next: Option<Instant>,
    running: Option<Worker>,
}

struct Worker {
    document: u64,
    result: Receiver<(Option<Restored>, Rejected)>,
}

struct Request {
    placeholder: CatalogPlaceholder,
    scope: Option<Arc<AutomationRoots>>,
    rejected: Option<WorkspaceFileVersion>,
}

impl CatalogAudioResolver {
    pub(crate) fn for_session(session: &Session) -> Self {
        let mut resolver = Self::default();
        resolver.reset(session);
        resolver
    }

    pub(crate) fn reset(&mut self, session: &Session) {
        let scope = file_access::current();
        self.scopes = CatalogPlaceholder::pending(session).into_iter().map(|request| (request.source.id, scope.clone())).collect();
        self.rejected.clear();
        self.next = None;
    }

    pub(crate) fn enroll(&mut self, source: SourceId) {
        self.scopes.insert(source, file_access::current());
        self.next = None;
    }
}

pub(crate) fn step(app: &mut SoundApp, ctx: &egui::Context) {
    if cfg!(target_arch = "wasm32") {
        return;
    }
    finish(app);
    let resolver = &mut app.catalog_audio;
    if resolver.scopes.is_empty() || resolver.running.is_some() {
        return;
    }
    let now = Instant::now();
    if let Some(next) = resolver.next
        && next > now
    {
        ctx.request_repaint_after(next.saturating_duration_since(now));
        return;
    }
    if app.engine.transport.recording {
        return;
    }
    let requests: Vec<_> = CatalogPlaceholder::pending(app.engine.session())
        .into_iter()
        .filter_map(|placeholder| {
            let id = placeholder.source.id;
            let scope = resolver.scopes.get(&id)?.clone();
            let rejected = resolver.rejected.get(&id).cloned();
            Some(Request { placeholder, scope, rejected })
        })
        .collect();
    if requests.is_empty() {
        resolver.next = None;
        return;
    }
    resolver.next = Some(now + POLL_INTERVAL);
    ctx.request_repaint_after(POLL_INTERVAL);
    let (send, result) = channel();
    let ctx = ctx.clone();
    let current = file_access::current();
    match std::thread::Builder::new().name("catalog-audio-restore".into()).spawn(move || {
        let _ = send.send(resolve(requests, current.as_ref()));
        ctx.request_repaint();
    }) {
        Ok(_) => resolver.running = Some(Worker { document: app.doc_epoch, result }),
        Err(error) => log::warn!("start catalog audio resolver: {error}"),
    }
}

fn finish(app: &mut SoundApp) {
    let resolver = &mut app.catalog_audio;
    let Some(worker) = &resolver.running else { return };
    let document = worker.document;
    let result = match worker.result.try_recv() {
        Ok(result) => Some(result),
        Err(TryRecvError::Empty) => return,
        Err(TryRecvError::Disconnected) => None,
    };
    resolver.running = None;
    if document != app.doc_epoch {
        return;
    }
    if let Some((restored, rejected)) = result {
        resolver.rejected.extend(rejected);
        if let Some((placeholder, audio)) = restored
            && placeholder.publish(&mut app.engine, audio)
        {
            resolver.rejected.remove(&placeholder.source.id);
            app.ui.status = crate::localized_format!("Catalog audio available: {}", placeholder.source.name);
        }
    }
}

fn resolve(requests: Vec<Request>, current: Option<&Arc<AutomationRoots>>) -> (Option<Restored>, Rejected) {
    let mut rejected = Vec::new();
    for request in requests {
        let path = &request.placeholder.source.path;
        if current.is_some_and(|scope| scope.check(path, Access::Read).is_err()) {
            continue;
        }
        let tried = with_launch_access(request.scope.as_ref().or(current), || {
            let version = WorkspaceFileVersion::read(Path::new(path)).ok()?;
            if request.rejected.as_ref() == Some(&version) {
                return None;
            }
            Some((version, request.placeholder.decode()))
        });
        if let Some((version, result)) = tried {
            match result {
                Ok(audio) => return (Some((request.placeholder, audio)), rejected),
                Err(error) => {
                    log::debug!("catalog audio still unavailable: {error}");
                    rejected.push((request.placeholder.source.id, version));
                }
            }
        }
    }
    (None, rejected)
}
