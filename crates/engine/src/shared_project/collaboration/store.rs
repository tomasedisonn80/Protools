use super::{Command, DB_LIMIT, Error, ProjectSummary, Reply, Store};
use crate::{EngineError, Result, io};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use subtle::ConstantTimeEq;

const SCHEMA: u8 = 1;
const MAX_ACCOUNTS: usize = 128;
const MAX_PROJECTS: usize = 64;
const MAX_INVITES: usize = 128;
const MAX_MESSAGES: usize = 128;
const MAX_HISTORY: usize = 256;
const MAX_CONDUCTOR_EVENTS: usize = 256;

#[derive(Clone, Serialize, Deserialize)]
struct Account {
    verifier: [u8; 32],
}

#[derive(Clone, Serialize, Deserialize)]
struct Invitation {
    id: u64,
    recipient: String,
}

#[derive(Clone, Serialize, Deserialize)]
struct Message {
    number: u64,
    from: String,
    body: String,
}

#[derive(Clone, Serialize, Deserialize)]
struct Conductor {
    revision: u64,
    map: soundcraft_time::TempoMap,
}

#[derive(Clone, Serialize, Deserialize)]
struct Attempt {
    number: u64,
    author: String,
    base: u64,
    outcome: Outcome,
    revision: u64,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Outcome {
    Accepted,
    Conflict,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Project {
    name: String,
    pub(super) owner: String,
    pub(super) members: BTreeSet<String>,
    #[serde(default)]
    pub(super) tracks: BTreeMap<String, super::tracks::SharedTrack>,
    invitations: Vec<Invitation>,
    messages: Vec<Message>,
    conductor: Option<Conductor>,
    history: Vec<Attempt>,
    next: u64,
}

impl Project {
    pub(super) fn issue_number(&mut self) -> u64 {
        let n = self.next;
        self.next = self.next.saturating_add(1);
        n
    }

    fn summary(&self, id: u64, current: &str) -> ProjectSummary {
        ProjectSummary { id, name: self.name.clone(), owner: self.owner == current }
    }
}

#[derive(Serialize, Deserialize)]
struct Database {
    schema: u8,
    accounts: BTreeMap<String, Account>,
    projects: BTreeMap<u64, Project>,
    next: u64,
}

impl Default for Database {
    fn default() -> Self {
        Self { schema: SCHEMA, accounts: BTreeMap::new(), projects: BTreeMap::new(), next: 1 }
    }
}

fn token_digest(token: &str) -> [u8; 32] {
    Sha256::digest(token.as_bytes()).into()
}

fn append_bounded<T>(items: &mut Vec<T>, value: T, max: usize) {
    if items.len() >= max {
        items.drain(..=items.len() - max);
    }
    items.push(value);
}

impl Store {
    fn load(&self) -> Result<Database> {
        let path = self.root.join("collaboration.json");
        match io::path_kind(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Database::default()),
            Ok(io::PathKind::File) => {}
            _ => return Err(EngineError::Io("Expected a regular collaboration database".into())),
        }
        let (file, resolved) = io::open_checked_file(&path)?;
        if resolved != path {
            return Err(EngineError::Io("Collaboration database must stay inside its host folder".into()));
        }
        let mut bytes = Vec::new();
        file.take(DB_LIMIT + 1).read_to_end(&mut bytes).map_err(|e| EngineError::Io(e.to_string()))?;
        if bytes.len() as u64 > DB_LIMIT {
            return Err(EngineError::Io("Collaboration database is too large".into()));
        }
        let db: Database = serde_json::from_slice(&bytes).map_err(|_| EngineError::Io("Invalid collaboration database".into()))?;
        if db.schema != SCHEMA {
            return Err(EngineError::Io("Unsupported collaboration database version".into()));
        }
        Ok(db)
    }

    fn save(&self, db: &Database) -> Result<()> {
        let bytes = serde_json::to_vec(db).map_err(|_| EngineError::Io("Cannot encode collaboration database".into()))?;
        if bytes.len() as u64 > DB_LIMIT {
            return Err(EngineError::Io("Collaboration database is too large".into()));
        }
        let path = self.root.join("collaboration.json");
        if io::path_kind(&path).is_ok() { io::replace_with_owned_temp(&path, &bytes) } else { io::write_new_session_file(&path, &bytes) }
    }

    pub(super) fn check(&self) -> Result<()> {
        self.load().map(drop)
    }

    pub(super) fn add_account(&self, name: &str) -> Result<String> {
        super::super::files::transaction(&self.root.join("collaboration.lock"), || {
            let mut db = self.load()?;
            if db.accounts.contains_key(name) {
                return Err(EngineError::Io("Collaboration account already exists".into()));
            }
            if db.accounts.len() >= MAX_ACCOUNTS {
                return Err(EngineError::Io("Collaboration account limit reached".into()));
            }
            let mut bytes = [0u8; 32];
            getrandom::fill(&mut bytes).map_err(|_| EngineError::Io("Could not generate collaboration credentials".into()))?;
            let token = const_hex(&bytes);
            db.accounts.insert(name.to_string(), Account { verifier: token_digest(&token) });
            self.save(&db)?;
            Ok(token)
        })
    }

    pub(super) fn request(&self, current: &str, token: &str, command: Command) -> Reply {
        let commit = super::super::files::transaction(&self.root.join("collaboration.lock"), || {
            let mut db = self.load()?;
            if !db.accounts.get(current).is_some_and(|account| bool::from(account.verifier.ct_eq(&token_digest(token)))) {
                return Ok(Reply::Err(Error::Unauthorized));
            }
            let (result, changed) = db.dispatch(self, current, command);
            if changed {
                self.save(&db)?;
            }
            Ok(match result {
                Ok(value) => Reply::Ok(value),
                Err(error) => Reply::Err(error),
            })
        });
        commit.unwrap_or(Reply::Err(Error::StoreUnavailable))
    }
}

fn const_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    bytes.iter().flat_map(|b| [char::from(HEX[usize::from(b >> 4)]), char::from(HEX[usize::from(b & 15)])]).collect()
}

type ValueResult = std::result::Result<serde_json::Value, Error>;

impl Database {
    fn dispatch(&mut self, store: &Store, account: &str, command: Command) -> (ValueResult, bool) {
        match command {
            Command::Ping => (Ok(json!({"account":account})), false),
            Command::Projects => (self.projects(account), false),
            Command::Create { name } => mutation(self.create(account, name)),
            other => self.for_project(store, account, other),
        }
    }

    fn projects(&self, account: &str) -> ValueResult {
        let projects: Vec<_> = self.projects.iter().filter(|(_, p)| p.members.contains(account)).map(|(&id, p)| p.summary(id, account)).collect();
        let invitations: Vec<_> = self
            .projects
            .iter()
            .flat_map(|(&id, p)| {
                p.invitations
                    .iter()
                    .filter(|i| i.recipient == account)
                    .map(move |i| json!({"project":id,"name":p.name,"invitation":i.id,"from":p.owner}))
            })
            .collect();
        Ok(json!({"projects":projects,"invitations":invitations}))
    }

    fn create(&mut self, account: &str, name: String) -> ValueResult {
        if !super::is_text(&name, 100) {
            return Err(Error::InvalidInput);
        }
        if self.projects.len() >= MAX_PROJECTS {
            return Err(Error::Limit);
        }
        let id = self.next;
        self.next = self.next.saturating_add(1);
        let project = Project {
            name: name.trim().to_owned(),
            owner: account.into(),
            members: BTreeSet::from([account.into()]),
            tracks: BTreeMap::new(),
            invitations: Vec::new(),
            messages: Vec::new(),
            conductor: None,
            history: Vec::new(),
            next: 1,
        };
        let result = json!(project.summary(id, account));
        self.projects.insert(id, project);
        Ok(result)
    }

    fn for_project(&mut self, store: &Store, account: &str, command: Command) -> (ValueResult, bool) {
        let Some(id) = command.project() else { return (Err(Error::InvalidInput), false) };
        let Some(project) = self.projects.get_mut(&id) else { return (Err(Error::Forbidden), false) };
        if let Command::Accept { invitation, .. } = command {
            return mutation(project.accept(account, invitation));
        }
        if !project.members.contains(account) || (command.owner_only() && project.owner != account) {
            return (Err(Error::Forbidden), false);
        }
        match command {
            Command::Sync { .. } => (Ok(project.sync(id, account)), false),
            Command::Invite { recipient, .. } if self.accounts.contains_key(&recipient) => mutation(project.invite(recipient)),
            Command::Invite { .. } => (Err(Error::UnknownAccount), false),
            Command::Revoke { invitation, .. } => mutation(project.revoke(invitation)),
            Command::Remove { member, .. } => mutation(project.leave(&member)),
            Command::Leave { .. } => mutation(project.leave(account)),
            Command::Message { body, .. } => mutation(project.message(account, body)),
            Command::Publish { base, map, .. } => project.publish(account, base, map),
            Command::Track { change, .. } => super::tracks::dispatch(project, store, id, account, change),
            _ => (Err(Error::InvalidInput), false),
        }
    }
}

fn mutation(result: ValueResult) -> (ValueResult, bool) {
    let changed = result.is_ok();
    (result, changed)
}

impl Project {
    fn sync(&self, id: u64, account: &str) -> serde_json::Value {
        let summary = self.summary(id, account);
        let invitations = (self.owner == account).then_some(&self.invitations);
        json!({"project":summary,"members":self.members,"invitations":invitations,"messages":self.messages,"conductor":self.conductor,
               "history":self.history})
    }

    fn invite(&mut self, recipient: String) -> ValueResult {
        if self.members.contains(&recipient) || self.invitations.iter().any(|i| i.recipient == recipient) {
            return Err(Error::AlreadyInvited);
        }
        if self.invitations.len() >= MAX_INVITES {
            return Err(Error::Limit);
        }
        let id = self.issue_number();
        self.invitations.push(Invitation { id, recipient });
        Ok(json!({"invitation":id}))
    }

    fn accept(&mut self, account: &str, invitation: u64) -> ValueResult {
        let Some(i) = self.invitations.iter().position(|i| i.id == invitation && i.recipient == account) else {
            return Err(Error::InvitationUnavailable);
        };
        self.invitations.remove(i);
        self.members.insert(account.into());
        Ok(json!({"accepted":true}))
    }

    fn revoke(&mut self, invitation: u64) -> ValueResult {
        let Some(i) = self.invitations.iter().position(|i| i.id == invitation) else { return Err(Error::InvitationUnavailable) };
        self.invitations.remove(i);
        Ok(json!({"revoked":true}))
    }

    fn leave(&mut self, member: &str) -> ValueResult {
        if self.owner == member {
            return Err(Error::OwnerCannotLeave);
        }
        if !self.members.remove(member) {
            return Err(Error::Forbidden);
        }
        for track in self.tracks.values_mut() {
            track.requests.retain(|request| request != member);
            if track.owner == member {
                track.owner.clone_from(&self.owner);
            }
        }
        Ok(json!({"left":true}))
    }

    fn message(&mut self, account: &str, body: String) -> ValueResult {
        if !super::is_text(&body, 2_000) {
            return Err(Error::InvalidInput);
        }
        let n = self.issue_number();
        append_bounded(&mut self.messages, Message { number: n, from: account.into(), body: body.trim().to_string() }, MAX_MESSAGES);
        Ok(json!({"posted":n}))
    }

    fn publish(&mut self, account: &str, base: u64, map: soundcraft_time::TempoMap) -> (ValueResult, bool) {
        if map.tempos().len().saturating_add(map.meters().len()) > MAX_CONDUCTOR_EVENTS {
            return (Err(Error::Limit), false);
        }
        let current = self.conductor.as_ref().map_or(0, |c| c.revision);
        let number = self.issue_number();
        let mut attempt = Attempt { number, author: account.into(), base, outcome: Outcome::Conflict, revision: current };
        if current == base {
            attempt.outcome = Outcome::Accepted;
            attempt.revision = number;
            self.conductor = Some(Conductor { revision: number, map });
        }
        let value = json!(attempt);
        append_bounded(&mut self.history, attempt, MAX_HISTORY);
        (Ok(value), true)
    }
}
