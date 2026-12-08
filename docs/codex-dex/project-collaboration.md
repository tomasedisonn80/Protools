# Project collaboration

Open **File → Shared Projects → Project Collaboration**. This is an account-based service for a team that needs project membership, messages, and tempo and meter exchange. The ordinary synchronized-folder cache in the same dialog is separate. It continues to use the filesystem permissions of its share and is not an account-based project.

## Host and connect

1. Create an absolute, private host directory that participants cannot read or write directly. In **Collaboration Host**, choose that directory and start the host. On Unix, a directory with mode `0700` is appropriate. On Windows, restrict the directory to the host account in the folder ACL.
2. The host operator creates one collaboration account per participant and passes each account token to its recipient through a trusted private channel. **Copy New Account Token** is available after creation. The database stores token verifiers, not recoverable tokens. Tokens are not saved in project files or recorded in the command journal.
3. Clients enter the port, account name and token, and sign in. For a host on a different computer, use an authenticated encrypted tunnel. For example, run `ssh -N -L 9956:127.0.0.1:9956 user@host` from the client machine and connect SoundCraft to local port 9956. The service binds to IPv4 loopback only. It does not provide its own TLS or public endpoint.
4. **Stop Collaboration Host** closes the service. Restart using the same private directory to restore the accounts, project memberships, messages and history. A collaborator can sign out and then sign back in without discarding those records.

A local operator with access to the private database is its administrator. Participants interact only with the service. This does not protect data that a participant obtained before losing access.

## Projects

A signed-in account can create a project it owns. The owner invites an existing account by name. The invitation appears in that account's project list. It can be accepted only by that account and only once. The owner can revoke a pending invitation or remove a current collaborator without affecting anyone else. A collaborator can open a project from the list and choose **Leave Collaboration Project**. The project disappears from their list and the service denies subsequent synchronization. The owner and any other members stay connected.

**Project Messages** is a project-specific conversation. It is visible only to current members. **Synchronize Collaboration Project** retrieves the latest project state and message history without changing the currently open audio session. The server keeps up to the most recent 128 messages and 256 conductor publication attempts per project.

## Tempo and meter

Open a project, then expand **Project Transaction History**. **Publish Project Tempo and Meter** submits the open session's tempo and meter map using the last reviewed revision as its base. It does not submit tracks, clips, media, markers, or key signatures. A stale base is recorded as a conflict rather than overwriting the newer map. The history shows which account submitted each attempt and the result. **Apply Project Tempo and Meter** applies the reviewed revision to the local session and can be undone. It refuses a revision that changed since review. Ordinary session protections, such as fixed beat anchors, still apply.

## Command and Linux evidence

The same operations are available as registered `collab.*` engine commands. Start the server with `collab.host_start` and create identities with `collab.account_create` on the host. Clients use `collab.sign_in`, `collab.projects`, `collab.sync`, and the corresponding invitation, membership, message and conductor commands. Keep the host process running between requests. Native service requests use versioned JSON in a bounded length-prefixed frame and authenticate on each request. The protocol never receives a filesystem path from a participant.

Linux tests use separate engine clients and actual loopback connections. They check recipient binding, replay, isolation, revocation, removal after an authorized synchronization, self-removal, and preservation of other members. The message test restarts the host and uses a new client to retrieve the existing conversation. The conductor test publishes authored tempo and meter changes from two clients, detects a stale submission, reads the ordered history, and verifies the recipient's musical positioning without changing its private audio clips. A separate desktop test selects and leaves a project through the project list.

```sh
cargo test --locked -p soundcraft-engine --lib collaboration
cargo test --locked -p soundcraft-ui-egui --lib -- collaboration localization::tests
```
