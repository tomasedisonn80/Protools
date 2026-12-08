use super::*;
use crate::io::{self, PathKind};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::io::Read;
use std::path::{Path, PathBuf};

type ValueResult = Result<Value, Error>;
const MEDIA_QUOTA: u64 = 128 * 1024 * 1024;
const PROBE_LIMIT: usize = 8192;

pub(in crate::shared_project::collaboration) fn dispatch(
    project: &mut super::super::store::Project,
    store: &super::super::Store,
    id: u64,
    account: &str,
    action: Action,
) -> (ValueResult, bool) {
    let media = Media { store, project: id };
    if let Action::List = action {
        return (Ok(list(project)), false);
    }
    match action {
        Action::Probe { hashes } => (media.probe(hashes), false),
        Action::Put { hash, bytes } => (media.put(hash, &bytes), false),
        Action::Get { hash } => (get(project, &media, hash), false),
        other => metadata(project, &media, account, other),
    }
}

fn metadata(project: &mut super::super::store::Project, media: &Media<'_>, account: &str, action: Action) -> (ValueResult, bool) {
    if let Action::CheckPublish { key, base } = &action {
        return (check_publish(project, account, key, *base).map(|_| json!({"ready":true})), false);
    }
    if let Action::Review { key, revision } = action {
        let result = project.tracks.get(&key).and_then(|track| track.revisions.iter().find(|r| r.number == revision)).ok_or(Error::TrackUnavailable);
        return (result.map(|r| json!({"revision":r.number,"author":r.author,"snapshot":r.snapshot})), false);
    }
    let result = match action {
        Action::Share { snapshot } => share(project, media, account, snapshot),
        Action::Publish { key, base, snapshot } => publish(project, media, account, &key, base, snapshot),
        Action::RequestOwnership { key } => request_owner(project, account, &key),
        Action::TransferOwnership { key, member } => transfer(project, account, &key, &member),
        _ => Err(Error::InvalidInput),
    };
    let changed = result.is_ok();
    (result, changed)
}

fn list(project: &super::super::store::Project) -> Value {
    let tracks: Vec<_> = project
        .tracks
        .iter()
        .filter_map(|(key, t)| {
            let latest = t.revisions.last()?;
            Some(json!({"key":key,"name":latest.snapshot.name,"owner":t.owner,"revision":latest.number,"author":latest.author,
            "clips":latest.snapshot.clips.len(),"requests":t.requests,
            "revisions":t.revisions.iter().map(|r| json!({"revision":r.number,"author":r.author})).collect::<Vec<_>>()}))
        })
        .collect();
    json!({"tracks":tracks})
}

fn get(project: &super::super::store::Project, media: &Media<'_>, hash: String) -> ValueResult {
    if !valid_digest(&hash) {
        return Err(Error::InvalidInput);
    }
    let referenced = project.tracks.values().any(|t| t.revisions.iter().any(|r| r.snapshot.clips.iter().any(|c| c.blocks.contains(&hash))));
    if !referenced {
        return Err(Error::TrackUnavailable);
    }
    media.read(&hash).map(|bytes| json!({"bytes":bytes}))
}

fn share(project: &mut super::super::store::Project, media: &Media<'_>, account: &str, snapshot: Snapshot) -> ValueResult {
    if project.tracks.len() >= MAX_TRACKS {
        return Err(Error::Limit);
    }
    media.verify(&snapshot)?;
    let mut key = [0; 32];
    getrandom::fill(&mut key).map_err(|_| Error::StoreUnavailable)?;
    let key = digest(&key);
    if project.tracks.contains_key(&key) {
        return Err(Error::StoreUnavailable);
    }
    let number = project.issue_number();
    let initial = Revision { number, author: account.into(), snapshot };
    project.tracks.insert(key.clone(), SharedTrack { owner: account.into(), requests: Vec::new(), revisions: vec![initial] });
    Ok(json!({"key":key,"revision":number}))
}

fn check_publish<'a>(project: &'a super::super::store::Project, account: &str, key: &str, base: u64) -> Result<&'a Revision, Error> {
    let track = project.tracks.get(key).ok_or(Error::TrackUnavailable)?;
    let latest = track.revisions.last().ok_or(Error::TrackUnavailable)?;
    if track.owner != account {
        return Err(Error::TrackOwner);
    }
    if latest.number != base {
        return Err(Error::TrackConflict);
    }
    Ok(latest)
}

fn publish(project: &mut super::super::store::Project, media: &Media<'_>, account: &str, key: &str, base: u64, snapshot: Snapshot) -> ValueResult {
    let latest = check_publish(project, account, key, base)?;
    if latest.snapshot.hz != snapshot.hz || latest.snapshot.format != snapshot.format {
        return Err(Error::InvalidInput);
    }
    media.verify(&snapshot)?;
    let number = project.issue_number();
    let track = project.tracks.get_mut(key).ok_or(Error::TrackUnavailable)?;
    if track.revisions.len() >= MAX_REVISIONS {
        track.revisions.remove(0);
    }
    track.revisions.push(Revision { number, author: account.into(), snapshot });
    Ok(json!({"key":key,"revision":number}))
}

fn request_owner(project: &mut super::super::store::Project, account: &str, key: &str) -> ValueResult {
    let track = project.tracks.get_mut(key).ok_or(Error::TrackUnavailable)?;
    if track.owner == account {
        return Err(Error::TrackOwner);
    }
    if !track.requests.iter().any(|r| r == account) {
        track.requests.push(account.into());
    }
    Ok(json!({"requested":true}))
}

fn transfer(project: &mut super::super::store::Project, account: &str, key: &str, member: &str) -> ValueResult {
    let track = project.tracks.get_mut(key).ok_or(Error::TrackUnavailable)?;
    if track.owner != account && project.owner != account {
        return Err(Error::TrackOwner);
    }
    if !project.members.contains(member) || !track.requests.iter().any(|r| r == member) {
        return Err(Error::Forbidden);
    }
    track.owner = member.into();
    track.requests.clear();
    Ok(json!({"owner":member}))
}

struct Media<'a> {
    store: &'a super::super::Store,
    project: u64,
}

impl Media<'_> {
    fn folder(&self, create: bool) -> Result<Option<PathBuf>, Error> {
        let root = self.store.root.join("collaboration-media");
        let project = root.join(self.project.to_string());
        if !create && matches!(io::path_kind(&project), Err(e) if e.kind() == std::io::ErrorKind::NotFound) {
            return Ok(None);
        }
        let root = crate::shared_project::files::child_dir(&self.store.root, "collaboration-media", create).map_err(|_| Error::StoreUnavailable)?;
        crate::shared_project::files::child_dir(&root, &self.project.to_string(), create).map(Some).map_err(|_| Error::StoreUnavailable)
    }

    fn present(folder: Option<&Path>, hash: &str) -> Result<bool, Error> {
        let Some(folder) = folder else { return Ok(false) };
        match io::path_kind(&folder.join(hash)) {
            Ok(PathKind::File) => Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            _ => Err(Error::StoreUnavailable),
        }
    }

    fn probe(&self, hashes: Vec<String>) -> ValueResult {
        if hashes.len() > PROBE_LIMIT || hashes.iter().any(|hash| !valid_digest(hash)) {
            return Err(Error::InvalidInput);
        }
        let folder = self.folder(false)?;
        let mut missing = BTreeSet::new();
        for hash in hashes {
            if !Self::present(folder.as_deref(), &hash)? {
                missing.insert(hash);
            }
        }
        Ok(json!({"missing":missing}))
    }

    fn put(&self, hash: String, bytes: &[u8]) -> ValueResult {
        if !valid_digest(&hash) || bytes.is_empty() || bytes.len() > MAX_BLOB || digest(bytes) != hash {
            return Err(Error::InvalidInput);
        }
        let folder = self.folder(true)?.ok_or(Error::StoreUnavailable)?;
        if Self::present(Some(&folder), &hash)? {
            return Ok(json!({"stored":false}));
        }
        let mut used = 0u64;
        for entry in io::read_dir_checked(&folder).map_err(|_| Error::StoreUnavailable)? {
            let entry = entry.map_err(|_| Error::StoreUnavailable)?;
            let meta = entry.metadata().map_err(|_| Error::StoreUnavailable)?;
            if meta.is_file() {
                used = used.saturating_add(meta.len());
            }
        }
        if used.saturating_add(bytes.len() as u64) > MEDIA_QUOTA {
            return Err(Error::Limit);
        }
        io::write_new_session_file(&folder.join(hash), bytes).map_err(|_| Error::StoreUnavailable)?;
        Ok(json!({"stored":true}))
    }

    fn verify(&self, snapshot: &Snapshot) -> Result<(), Error> {
        let manifest = snapshot.manifest()?;
        if manifest.is_empty() {
            return Ok(());
        }
        let folder = self.folder(false)?.ok_or(Error::TrackUnavailable)?;
        for (hash, size) in manifest {
            let path = folder.join(hash);
            if !Self::present(Some(&folder), hash)? {
                return Err(Error::TrackUnavailable);
            }
            let (file, actual) = io::open_checked_file(&path).map_err(|_| Error::TrackUnavailable)?;
            if actual != path || file.metadata().map_err(|_| Error::TrackUnavailable)?.len() != size as u64 {
                return Err(Error::TrackUnavailable);
            }
        }
        Ok(())
    }

    fn read(&self, hash: &str) -> Result<Vec<u8>, Error> {
        let folder = self.folder(false)?.ok_or(Error::TrackUnavailable)?;
        if !Self::present(Some(&folder), hash)? {
            return Err(Error::TrackUnavailable);
        }
        let requested = folder.join(hash);
        let (file, actual) = io::open_checked_file(&requested).map_err(|_| Error::StoreUnavailable)?;
        if actual != requested {
            return Err(Error::StoreUnavailable);
        }
        let mut bytes = Vec::new();
        file.take(MAX_BLOB as u64 + 1).read_to_end(&mut bytes).map_err(|_| Error::StoreUnavailable)?;
        if bytes.len() > MAX_BLOB || digest(&bytes) != hash {
            return Err(Error::StoreUnavailable);
        }
        Ok(bytes)
    }
}
