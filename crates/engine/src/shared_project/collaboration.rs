//! Local, project-scoped collaboration service. Only its host process accesses the private store.
mod store;
mod tracks;
mod wire;

use crate::cmd::{CommandSpec, always, bad};
use crate::{Engine, EngineError, Result, cmd};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

const VERSION: u8 = 1;
const DB_LIMIT: u64 = 8 * 1024 * 1024;

#[derive(Clone)]
struct Store {
    root: PathBuf,
}

struct Credentials {
    port: u16,
    account: String,
    token: String,
}

#[derive(Default)]
pub(crate) struct Collaboration {
    host: Option<wire::Host>,
    connection: Option<Credentials>,
}

#[derive(Serialize, Deserialize)]
struct Request {
    version: u8,
    account: String,
    token: String,
    command: Command,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
enum Command {
    Ping,
    Projects,
    Create {
        name: String,
    },
    Sync {
        project: u64,
    },
    Invite {
        project: u64,
        recipient: String,
    },
    Accept {
        project: u64,
        invitation: u64,
    },
    Revoke {
        project: u64,
        invitation: u64,
    },
    Remove {
        project: u64,
        member: String,
    },
    Leave {
        project: u64,
    },
    Message {
        project: u64,
        body: String,
    },
    Publish {
        project: u64,
        base: u64,
        map: soundcraft_time::TempoMap,
    },
    Track {
        project: u64,
        #[serde(flatten)]
        change: tracks::Action,
    },
}

impl Command {
    fn project(&self) -> Option<u64> {
        match self {
            Self::Sync { project }
            | Self::Invite { project, .. }
            | Self::Accept { project, .. }
            | Self::Revoke { project, .. }
            | Self::Remove { project, .. }
            | Self::Leave { project }
            | Self::Message { project, .. }
            | Self::Publish { project, .. }
            | Self::Track { project, .. } => Some(*project),
            Self::Ping | Self::Projects | Self::Create { .. } => None,
        }
    }

    fn owner_only(&self) -> bool {
        matches!(self, Self::Invite { .. } | Self::Revoke { .. } | Self::Remove { .. })
    }
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Error {
    Unauthorized,
    Forbidden,
    UnknownAccount,
    AlreadyInvited,
    InvitationUnavailable,
    OwnerCannotLeave,
    InvalidInput,
    Limit,
    StoreUnavailable,
    TrackUnavailable,
    TrackOwner,
    TrackConflict,
}

impl Error {
    fn label(self) -> &'static str {
        match self {
            Self::Unauthorized => "Collaboration credentials were not accepted",
            Self::Forbidden => "This account does not have the required project access",
            Self::UnknownAccount => "Collaboration account not found",
            Self::AlreadyInvited => "This account is already a member or has a pending invitation",
            Self::InvitationUnavailable => "This project invitation is no longer available",
            Self::OwnerCannotLeave => "The owner cannot leave their own project",
            Self::InvalidInput => "Invalid collaboration request",
            Self::Limit => "The collaboration service limit was reached",
            Self::StoreUnavailable => "The collaboration store is unavailable",
            Self::TrackUnavailable => "The shared track revision or media is unavailable",
            Self::TrackOwner => "This account does not own the shared track",
            Self::TrackConflict => "The shared track has a newer revision",
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "result", content = "data", rename_all = "snake_case")]
enum Reply {
    Ok(Value),
    Err(Error),
}

#[derive(Serialize, Deserialize)]
struct ProjectSummary {
    id: u64,
    name: String,
    owner: bool,
}

fn is_account(text: &str) -> bool {
    (1..=32).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn is_token(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

fn is_text(text: &str, limit: usize) -> bool {
    !text.trim().is_empty() && text.len() <= limit && !text.chars().any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
}

pub(super) fn specs() -> Vec<CommandSpec> {
    // Network commands are deliberately not journaled. In particular sign-in parameters must
    // never be recorded in a macro, the document, or the routine engine journal.
    let mut commands = vec![
        cmd!(query "collab.host_start", "Start Collaboration Host", [], None, "{root: private absolute host folder, port?: 0..65535}", always, host_start),
        cmd!(query "collab.host_stop", "Stop Collaboration Host", [], None, "{}", always, |e, _| {
            e.collaboration.host = None;
            Ok(json!({"running":false}))
        }),
        cmd!(query "collab.account_create", "Create Collaboration Account", [], None, "{account: name} creates a host-managed credential", always, account_create),
        cmd!(query "collab.sign_in", "Sign In to Collaboration", [], None, "{port, account, token} connects only to loopback", always, sign_in),
        cmd!(query "collab.sign_out", "Sign Out of Collaboration", [], None, "{}", always, |e, _| {
            e.collaboration.connection = None;
            Ok(json!({"signed_in":false}))
        }),
        cmd!(query "collab.status", "Collaboration Status", [], None, "{}", always, |e, _| Ok(json!({
            "host_port":e.collaboration.host.as_ref().map(|host| host.port),
            "account":e.collaboration.connection.as_ref().map(|client| &client.account),
            "port":e.collaboration.connection.as_ref().map(|client| client.port)
        }))),
        cmd!(query "collab.projects", "Collaboration Projects", [], None, "{}", always, |e, _| request(e, Command::Projects)),
        cmd!(query "collab.project_create", "Create Collaboration Project", [], None, "{name}", always, project_create),
        cmd!(query "collab.sync", "Synchronize Collaboration Project", [], None, "{project}", always, |e, p| request(e, Command::Sync {project:number("collab.sync",p,"project")?})),
        cmd!(query "collab.invite", "Invite Project Collaborator", [], None, "{project, recipient}", always, invite),
        cmd!(query "collab.accept", "Accept Project Invitation", [], None, "{project, invitation}", always, |e, p| invitation_action(e,p,true)),
        cmd!(query "collab.revoke", "Revoke Project Invitation", [], None, "{project, invitation}", always, |e, p| invitation_action(e,p,false)),
        cmd!(query "collab.remove", "Remove Project Collaborator", [], None, "{project, member}", always, remove),
        cmd!(query "collab.leave", "Leave Collaboration Project", [], None, "{project}", always, |e, p| request(e, Command::Leave {project:number("collab.leave",p,"project")?})),
        cmd!(query "collab.message", "Post Project Message", [], None, "{project, body}", always, post_message),
        cmd!(query "collab.publish_conductor", "Publish Project Tempo and Meter", [], None, "{project, base} sends current tempo and meter only", always, publish),
        cmd!(
            "collab.apply_conductor",
            "Apply Project Tempo and Meter",
            [],
            None,
            "{project, revision} applies the reviewed conductor revision",
            always,
            apply
        ),
    ];
    commands.extend(tracks::specs());
    commands
}

fn number(id: &str, p: &Value, key: &str) -> Result<u64> {
    p.get(key).and_then(Value::as_u64).ok_or_else(|| bad(id, format!("a nonnegative {key} is required")))
}

fn string<'a>(id: &str, p: &'a Value, key: &str) -> Result<&'a str> {
    p.get(key).and_then(Value::as_str).ok_or_else(|| bad(id, format!("{key} is required")))
}

fn port(id: &str, p: &Value) -> Result<u16> {
    u16::try_from(number(id, p, "port")?).map_err(|_| bad(id, "choose a port up to 65535"))
}

fn request(e: &Engine, command: Command) -> Result<Value> {
    let credentials = e.collaboration.connection.as_ref().ok_or_else(|| EngineError::Io("Sign in to collaboration first".into()))?;
    wire::exchange(credentials, command)
}

fn host_start(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "collab.host_start";
    if e.collaboration.host.is_some() {
        return Err(bad(ID, "stop the existing collaboration host first"));
    }
    let folder = Path::new(string(ID, p, "root")?);
    let root = super::files::existing_dir(folder, true)?;
    let port = if p.get("port").is_some() { port(ID, p)? } else { 9956 };
    let host = wire::Host::start(Store { root }, port)?;
    let address = host.port;
    e.collaboration.host = Some(host);
    Ok(json!({"port":address}))
}

fn account_create(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "collab.account_create";
    let account = string(ID, p, "account")?;
    if !is_account(account) {
        return Err(bad(ID, "use 1 to 32 letters, digits, dots, underscores or dashes for an account name"));
    }
    let host = e.collaboration.host.as_ref().ok_or_else(|| bad(ID, "start the private collaboration host first"))?;
    let token = host.store.add_account(account)?;
    Ok(json!({"account":account,"token":token}))
}

fn sign_in(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "collab.sign_in";
    let (port, account, token) = (port(ID, p)?, string(ID, p, "account")?, string(ID, p, "token")?);
    if port == 0 || !is_account(account) || !is_token(token) {
        return Err(bad(ID, "enter a valid port, account and collaboration token"));
    }
    let credentials = Credentials { port, account: account.into(), token: token.into() };
    wire::exchange(&credentials, Command::Ping)?;
    e.collaboration.connection = Some(credentials);
    Ok(json!({"account":account,"port":port}))
}

fn project_create(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "collab.project_create";
    let name = string(ID, p, "name")?;
    if !is_text(name, 100) {
        return Err(bad(ID, "enter a project name of up to 100 bytes"));
    }
    request(e, Command::Create { name: name.into() })
}

fn invite(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "collab.invite";
    let recipient = string(ID, p, "recipient")?;
    if !is_account(recipient) {
        return Err(bad(ID, "enter a valid collaboration account name"));
    }
    request(e, Command::Invite { project: number(ID, p, "project")?, recipient: recipient.into() })
}

fn invitation_action(e: &mut Engine, p: &Value, accept: bool) -> Result<Value> {
    let id = if accept { "collab.accept" } else { "collab.revoke" };
    let (project, invitation) = (number(id, p, "project")?, number(id, p, "invitation")?);
    request(e, if accept { Command::Accept { project, invitation } } else { Command::Revoke { project, invitation } })
}

fn remove(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "collab.remove";
    let member = string(ID, p, "member")?;
    if !is_account(member) {
        return Err(bad(ID, "enter a valid collaboration account name"));
    }
    request(e, Command::Remove { project: number(ID, p, "project")?, member: member.into() })
}

fn post_message(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "collab.message";
    let body = string(ID, p, "body")?;
    if !is_text(body, 2_000) {
        return Err(bad(ID, "enter a project message of up to 2000 bytes"));
    }
    request(e, Command::Message { project: number(ID, p, "project")?, body: body.into() })
}

fn publish(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "collab.publish_conductor";
    request(e, Command::Publish { project: number(ID, p, "project")?, base: number(ID, p, "base")?, map: e.session().tempo.clone() })
}

fn apply(e: &mut Engine, p: &Value) -> Result<Value> {
    const ID: &str = "collab.apply_conductor";
    let revision = number(ID, p, "revision")?;
    let data = request(e, Command::Sync { project: number(ID, p, "project")? })?;
    let conductor = &data["conductor"];
    if conductor["revision"].as_u64() != Some(revision) {
        return Err(bad(ID, "the reviewed conductor revision is no longer current"));
    }
    let map = serde_json::from_value(conductor["map"].clone()).map_err(|_| bad(ID, "invalid conductor tempo or meter"))?;
    if e.session().tempo != map {
        e.session_mut().tempo = map;
    }
    Ok(json!({"applied":revision}))
}

#[cfg(test)]
mod tests;
