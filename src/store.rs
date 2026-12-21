//! An in-memory index over durable records, plus content-addressed blobs.
//!
//! Each account, document, revision list, launcher list, session and grant
//! is its own small record (NVS on the board, one file per record on the
//! desktop), so a write touches only what changed. Folder versions are not
//! stored: they are derived from the documents below them.
//!
//! Per-account document maps are shared (`Arc`), so a transaction copies
//! only the account it changes, and the diff that decides which records to
//! write skips every untouched account.
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::{random, Error, Result};

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct User {
    #[serde(default)]
    pub admin: bool,
    pub salt: String,
    pub password: String,
    pub mastodon_id: Option<String>,
    pub quota: u64,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Document {
    pub blob: String,
    pub version: String,
    pub content_type: String,
    pub length: u64,
    pub modified: u64,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    pub user: String,
    pub csrf: String,
    pub expires: u64,
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grant {
    #[serde(default)]
    pub credential_id: String,
    pub user: String,
    pub client: String,
    pub scopes: Vec<String>,
    pub expires: u64,
    /// When it was granted (0: before this was recorded).
    #[serde(default)]
    pub created: u64,
    /// Made in the manager's developer tools, not through the consent page.
    #[serde(default)]
    pub developer: bool,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Launcher {
    pub name: String,
    pub url: String,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Revision {
    pub path: String,
    pub document: Document,
    pub archived: u64,
}

/// Household-wide settings an administrator changed in the manager. `None`
/// means "use the machine profile's default".
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HouseholdSettings {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub default_quota: Option<u64>,
    #[serde(default)]
    pub lan_app_origins: Option<Vec<String>>,
}

/// A one-time link to create an account (the token's digest is the key).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Invite {
    /// Preset username, or `None` to let the person choose.
    pub username: Option<String>,
    pub admin: bool,
    pub created_by: String,
    pub created: u64,
    pub expires: u64,
}

/// One entry of the security log.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    pub seq: u64,
    pub at: u64,
    pub kind: String,
    /// Who did it ("" when nobody was signed in).
    pub actor: String,
    /// The account it concerns.
    pub account: String,
    pub detail: String,
}

/// The security log is a ring of this many records: bounded flash, and the
/// oldest entries make room for new ones.
pub const EVENT_SLOTS: u64 = 256;

/// One account's documents, shared between snapshots until changed.
pub type Docs = Arc<BTreeMap<String, Document>>;

#[derive(Clone, Default)]
pub struct State {
    pub security_version: u32,
    pub settings: HouseholdSettings,
    pub invites: BTreeMap<String, Invite>,
    /// Security log, keyed by ring slot (`seq % EVENT_SLOTS`).
    pub events: BTreeMap<u64, Event>,
    pub setup_complete: bool,
    pub launchers: BTreeMap<String, BTreeMap<String, Launcher>>,
    pub history: BTreeMap<String, Vec<Revision>>,
    pub users: BTreeMap<String, User>,
    pub documents: BTreeMap<String, Docs>,
    pub sessions: BTreeMap<String, Session>,
    pub grants: BTreeMap<String, Grant>,
}

impl State {
    /// Compares unequal to any real state, so persisting against it writes
    /// every record, the meta record included.
    fn unwritten() -> Self {
        Self {
            security_version: u32::MAX,
            ..Self::default()
        }
    }
    /// One account's documents, for changing (copied only if shared).
    pub fn docs_mut(&mut self, user: &str) -> &mut BTreeMap<String, Document> {
        Arc::make_mut(self.documents.entry(user.to_owned()).or_default())
    }
    pub fn document_count(&self) -> usize {
        self.documents.values().map(|d| d.len()).sum()
    }
    /// Append to the security log, replacing the oldest entry when full.
    pub fn log(&mut self, kind: &str, actor: &str, account: &str, detail: &str) {
        let seq = self.events.values().map(|e| e.seq + 1).max().unwrap_or(0);
        let detail: String = detail.chars().take(200).collect();
        self.events.insert(
            seq % EVENT_SLOTS,
            Event {
                seq,
                at: crate::now(),
                kind: kind.into(),
                actor: actor.into(),
                account: account.into(),
                detail,
            },
        );
    }
}

/// Retention for previous document versions, per account.
#[derive(Clone, Copy)]
pub struct StoreOptions {
    pub history_count: usize,
    pub history_seconds: u64,
}
impl Default for StoreOptions {
    fn default() -> Self {
        Self {
            history_count: 20,
            history_seconds: 30 * 86400,
        }
    }
}

/// Durable small records. Keys are 1-15 characters of `[a-z0-9]` (the NVS
/// key limit, and safe on case-insensitive file systems).
pub trait Records: Send + Sync {
    /// Every record, for building the index at startup.
    fn load(&self) -> io::Result<Vec<(String, Vec<u8>)>>;
    fn get(&self, key: &str) -> io::Result<Option<Vec<u8>>>;
    fn set(&self, key: &str, value: &[u8]) -> io::Result<()>;
    fn remove(&self, key: &str) -> io::Result<()>;
    /// Make the writes so far durable (a directory sync on Unix).
    fn flush(&self) -> io::Result<()> {
        Ok(())
    }
    /// (used, total) storage slots, when the medium is bounded (NVS entries).
    fn capacity(&self) -> Option<(u64, u64)> {
        None
    }
}

fn check_key(key: &str) -> io::Result<()> {
    if key.is_empty()
        || key.len() > 15
        || !key
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    {
        return Err(io::Error::other(format!("invalid record key {key:?}")));
    }
    Ok(())
}

/// One file per record: written to a temporary name, synced, renamed.
pub struct DirRecords {
    dir: PathBuf,
}
impl DirRecords {
    pub fn open(dir: impl Into<PathBuf>) -> io::Result<Self> {
        let dir = dir.into();
        fs::create_dir_all(&dir)?;
        Ok(Self { dir })
    }
}
impl Records for DirRecords {
    fn load(&self) -> io::Result<Vec<(String, Vec<u8>)>> {
        let mut out = Vec::new();
        for entry in fs::read_dir(&self.dir)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.ends_with(".tmp") {
                // An interrupted write; the record it replaced is intact.
                fs::remove_file(entry.path())?;
                continue;
            }
            check_key(&name)?;
            out.push((name, fs::read(entry.path())?));
        }
        Ok(out)
    }
    fn get(&self, key: &str) -> io::Result<Option<Vec<u8>>> {
        check_key(key)?;
        match fs::read(self.dir.join(key)) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }
    fn set(&self, key: &str, value: &[u8]) -> io::Result<()> {
        check_key(key)?;
        let temp = self.dir.join(format!("{key}.tmp"));
        let mut file = File::create(&temp)?;
        file.write_all(value)?;
        file.sync_all()?;
        drop(file);
        fs::rename(temp, self.dir.join(key))
    }
    fn remove(&self, key: &str) -> io::Result<()> {
        check_key(key)?;
        match fs::remove_file(self.dir.join(key)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            other => other,
        }
    }
    fn flush(&self) -> io::Result<()> {
        #[cfg(unix)]
        File::open(&self.dir)?.sync_all()?;
        Ok(())
    }
}

/// Short record key: a kind letter and 14 base32 characters (70 bits) of
/// SHA-256 over the identifying parts. A record stores its full identity,
/// so a collision is detected, never silently merged.
pub fn record_key(kind: char, parts: &[&str]) -> String {
    const ALPHABET: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update(part.as_bytes());
        hasher.update([0]);
    }
    let digest = hasher.finalize();
    let mut bits: u128 = 0;
    for byte in &digest[..9] {
        bits = bits << 8 | u128::from(*byte);
    }
    let mut key = String::with_capacity(15);
    key.push(kind);
    for i in (0..14).rev() {
        key.push(ALPHABET[((bits >> (2 + 5 * i)) & 31) as usize] as char);
    }
    key
}

const SCHEMA: u32 = 2;

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(tag = "k")]
enum Record {
    #[serde(rename = "meta")]
    Meta {
        schema: u32,
        security_version: u32,
        setup_complete: bool,
    },
    #[serde(rename = "user")]
    User { name: String, user: User },
    #[serde(rename = "doc")]
    Doc {
        user: String,
        path: String,
        doc: Document,
    },
    #[serde(rename = "hist")]
    History {
        user: String,
        revisions: Vec<Revision>,
    },
    #[serde(rename = "apps")]
    Launchers {
        user: String,
        apps: BTreeMap<String, Launcher>,
    },
    #[serde(rename = "sess")]
    Session { id: String, session: Session },
    #[serde(rename = "grant")]
    Grant { id: String, grant: Grant },
    #[serde(rename = "settings")]
    Settings { settings: HouseholdSettings },
    #[serde(rename = "invite")]
    Invite { id: String, invite: Invite },
    #[serde(rename = "event")]
    Event { slot: u64, event: Event },
}

impl Record {
    fn key(&self) -> String {
        match self {
            Record::Meta { .. } => "meta".into(),
            Record::User { name, .. } => record_key('u', &[name]),
            Record::Doc { user, path, .. } => record_key('d', &[user, path]),
            Record::History { user, .. } => record_key('h', &[user]),
            Record::Launchers { user, .. } => record_key('l', &[user]),
            Record::Session { id, .. } => record_key('s', &[id]),
            Record::Grant { id, .. } => record_key('g', &[id]),
            Record::Settings { .. } => "settings".into(),
            Record::Invite { id, .. } => record_key('i', &[id]),
            Record::Event { slot, .. } => record_key('e', &[&slot.to_string()]),
        }
    }
    /// What the record is about, independent of its contents.
    fn identity(&self) -> String {
        match self {
            Record::Meta { .. } => "meta".into(),
            Record::User { name, .. } => format!("u\0{name}"),
            Record::Doc { user, path, .. } => format!("d\0{user}\0{path}"),
            Record::History { user, .. } => format!("h\0{user}"),
            Record::Launchers { user, .. } => format!("l\0{user}"),
            Record::Session { id, .. } => format!("s\0{id}"),
            Record::Grant { id, .. } => format!("g\0{id}"),
            Record::Settings { .. } => "settings".into(),
            Record::Invite { id, .. } => format!("i\0{id}"),
            Record::Event { slot, .. } => format!("e\0{slot}"),
        }
    }
}

enum Change {
    Set(Record),
    Remove(String),
}

/// The records that turn `old` into `new`, in a crash-tolerant order:
/// accounts appear before their data and disappear after it (orphans of
/// an interrupted account deletion are discarded at the next start).
fn changes(old: &State, new: &State) -> Vec<Change> {
    let mut out = Vec::new();
    if old.security_version != new.security_version || old.setup_complete != new.setup_complete {
        out.push(Change::Set(meta(new)));
    }
    if old.settings != new.settings {
        out.push(if new.settings == HouseholdSettings::default() {
            Change::Remove("settings".into())
        } else {
            Change::Set(Record::Settings {
                settings: new.settings.clone(),
            })
        });
    }
    for (name, user) in &new.users {
        if old.users.get(name) != Some(user) {
            out.push(Change::Set(Record::User {
                name: name.clone(),
                user: user.clone(),
            }));
        }
    }
    let empty = BTreeMap::new();
    let mut accounts: Vec<&String> = old.documents.keys().chain(new.documents.keys()).collect();
    accounts.sort();
    accounts.dedup();
    for user in accounts {
        let (before, after) = (old.documents.get(user), new.documents.get(user));
        if let (Some(a), Some(b)) = (before, after) {
            if Arc::ptr_eq(a, b) {
                continue;
            }
        }
        let before = before.map_or(&empty, |d| d.as_ref());
        let after = after.map_or(&empty, |d| d.as_ref());
        for (path, doc) in after {
            if before.get(path) != Some(doc) {
                out.push(Change::Set(Record::Doc {
                    user: user.clone(),
                    path: path.clone(),
                    doc: doc.clone(),
                }));
            }
        }
        for path in before.keys().filter(|p| !after.contains_key(*p)) {
            out.push(Change::Remove(record_key('d', &[user, path])));
        }
    }
    diff_map(
        &old.history,
        &new.history,
        &mut out,
        |user, revisions| {
            (!revisions.is_empty()).then(|| Record::History {
                user: user.clone(),
                revisions: revisions.clone(),
            })
        },
        |user| record_key('h', &[user]),
    );
    diff_map(
        &old.launchers,
        &new.launchers,
        &mut out,
        |user, apps| {
            (!apps.is_empty()).then(|| Record::Launchers {
                user: user.clone(),
                apps: apps.clone(),
            })
        },
        |user| record_key('l', &[user]),
    );
    diff_map(
        &old.sessions,
        &new.sessions,
        &mut out,
        |id, session| {
            Some(Record::Session {
                id: id.clone(),
                session: session.clone(),
            })
        },
        |id| record_key('s', &[id]),
    );
    diff_map(
        &old.grants,
        &new.grants,
        &mut out,
        |id, grant| {
            Some(Record::Grant {
                id: id.clone(),
                grant: grant.clone(),
            })
        },
        |id| record_key('g', &[id]),
    );
    diff_map(
        &old.invites,
        &new.invites,
        &mut out,
        |id, invite| {
            Some(Record::Invite {
                id: id.clone(),
                invite: invite.clone(),
            })
        },
        |id| record_key('i', &[id]),
    );
    for (slot, event) in &new.events {
        if old.events.get(slot) != Some(event) {
            out.push(Change::Set(Record::Event {
                slot: *slot,
                event: event.clone(),
            }));
        }
    }
    for slot in old.events.keys().filter(|s| !new.events.contains_key(*s)) {
        out.push(Change::Remove(record_key('e', &[&slot.to_string()])));
    }
    for name in old.users.keys().filter(|n| !new.users.contains_key(*n)) {
        out.push(Change::Remove(record_key('u', &[name])));
    }
    out
}

fn diff_map<V: PartialEq>(
    old: &BTreeMap<String, V>,
    new: &BTreeMap<String, V>,
    out: &mut Vec<Change>,
    record: impl Fn(&String, &V) -> Option<Record>,
    key: impl Fn(&str) -> String,
) {
    for (id, value) in new {
        if old.get(id) != Some(value) {
            match record(id, value) {
                Some(r) => out.push(Change::Set(r)),
                None if old.contains_key(id) => out.push(Change::Remove(key(id))),
                None => (),
            }
        }
    }
    for id in old.keys().filter(|id| !new.contains_key(*id)) {
        out.push(Change::Remove(key(id)));
    }
}

fn meta(state: &State) -> Record {
    Record::Meta {
        schema: SCHEMA,
        security_version: state.security_version,
        setup_complete: state.setup_complete,
    }
}

fn persist(records: &dyn Records, old: &State, new: &State) -> io::Result<usize> {
    let changes = changes(old, new);
    // Detect key collisions before writing anything.
    for change in &changes {
        if let Change::Set(record) = change {
            if let Some(bytes) = records.get(&record.key())? {
                let existing: Record = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
                if existing.identity() != record.identity() {
                    return Err(io::Error::other(format!(
                        "record key collision at {}",
                        record.key()
                    )));
                }
            }
        }
    }
    for change in &changes {
        match change {
            Change::Set(record) => records.set(
                &record.key(),
                &serde_json::to_vec(record).map_err(io::Error::other)?,
            )?,
            Change::Remove(key) => records.remove(key)?,
        }
    }
    if !changes.is_empty() {
        records.flush()?;
    }
    Ok(changes.len())
}

/// Rebuild the index from records. Data whose account no longer exists
/// (an interrupted account deletion) is discarded, and its records removed.
fn load(records: &dyn Records) -> io::Result<Option<State>> {
    let mut state = State::default();
    let mut found_meta = false;
    let mut documents: BTreeMap<String, BTreeMap<String, Document>> = BTreeMap::new();
    for (key, bytes) in records.load()? {
        let record: Record = serde_json::from_slice(&bytes)
            .map_err(|e| io::Error::other(format!("record {key}: {e}")))?;
        if record.key() != key {
            return Err(io::Error::other(format!(
                "record {key} is stored under the wrong key"
            )));
        }
        match record {
            Record::Meta {
                schema,
                security_version,
                setup_complete,
            } => {
                if schema != SCHEMA {
                    return Err(io::Error::other("unsupported storage schema"));
                }
                found_meta = true;
                state.security_version = security_version;
                state.setup_complete = setup_complete;
            }
            Record::User { name, user } => {
                state.users.insert(name, user);
            }
            Record::Doc { user, path, doc } => {
                documents.entry(user).or_default().insert(path, doc);
            }
            Record::History { user, revisions } => {
                state.history.insert(user, revisions);
            }
            Record::Launchers { user, apps } => {
                state.launchers.insert(user, apps);
            }
            Record::Session { id, session } => {
                state.sessions.insert(id, session);
            }
            Record::Grant { id, grant } => {
                state.grants.insert(id, grant);
            }
            Record::Settings { settings } => state.settings = settings,
            Record::Invite { id, invite } => {
                state.invites.insert(id, invite);
            }
            Record::Event { slot, event } => {
                state.events.insert(slot, event);
            }
        }
    }
    if !found_meta {
        return Ok(None);
    }
    state.documents = documents
        .into_iter()
        .map(|(user, docs)| (user, Arc::new(docs)))
        .collect();
    // Orphans of an interrupted account deletion.
    let mut orphaned = state.clone();
    let users = &state.users;
    orphaned.documents.retain(|u, _| users.contains_key(u));
    orphaned.history.retain(|u, _| users.contains_key(u));
    orphaned.launchers.retain(|u, _| users.contains_key(u));
    orphaned.sessions.retain(|_, s| users.contains_key(&s.user));
    orphaned.grants.retain(|_, g| users.contains_key(&g.user));
    persist(records, &state, &orphaned)?;
    Ok(Some(orphaned))
}

fn maintain(state: &mut State, options: StoreOptions) {
    let now = crate::now();
    state.sessions.retain(|_, v| v.expires > now);
    state.grants.retain(|_, v| v.expires > now);
    state.invites.retain(|_, v| v.expires > now);
    let users = &state.users;
    state.history.retain(|user, versions| {
        let Some(account) = users.get(user) else {
            return false;
        };
        versions.retain(|v| v.archived.saturating_add(options.history_seconds) > now);
        let mut bytes: u64 = versions.iter().map(|v| v.document.length).sum();
        while versions.len() > options.history_count || bytes > account.quota {
            bytes -= versions.remove(0).document.length;
        }
        !versions.is_empty()
    });
}

pub struct Store {
    root: PathBuf,
    records: Box<dyn Records>,
    state: Mutex<State>,
    options: StoreOptions,
    // Held for the lifetime of this store; another process must not write it.
    #[cfg(not(target_os = "espidf"))]
    _lock: File,
}

impl Store {
    /// Desktop layout: `records/` and `blobs/` under `root`.
    pub fn open(root: impl AsRef<Path>) -> io::Result<Self> {
        let root = root.as_ref();
        Self::open_with(
            root,
            Box::new(DirRecords::open(root.join("records"))?),
            StoreOptions::default(),
        )
    }

    pub fn open_with(
        root: impl AsRef<Path>,
        records: Box<dyn Records>,
        options: StoreOptions,
    ) -> io::Result<Self> {
        let root = root.as_ref().to_owned();
        fs::create_dir_all(root.join("blobs"))?;
        #[cfg(not(target_os = "espidf"))]
        let lock = {
            use fs2::FileExt;
            let lock = fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(root.join("store.lock"))?;
            lock.try_lock_exclusive()?;
            lock
        };
        let state = match load(records.as_ref())? {
            Some(state) => state,
            None => {
                let state = migrate_manifest(&root)?.unwrap_or_default();
                let empty = State::unwritten();
                persist(records.as_ref(), &empty, &state)?;
                if root.join("manifest.json").exists() {
                    fs::rename(
                        root.join("manifest.json"),
                        root.join("manifest.migrated.json"),
                    )?;
                }
                state
            }
        };
        Ok(Self {
            root,
            records,
            state: Mutex::new(state),
            options,
            #[cfg(not(target_os = "espidf"))]
            _lock: lock,
        })
    }

    pub fn options(&self) -> StoreOptions {
        self.options
    }

    /// Where blobs live (for free-space queries).
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// (used, total) record slots, when the record medium is bounded.
    pub fn records_capacity(&self) -> Option<(u64, u64)> {
        self.records.capacity()
    }

    pub fn read<T>(&self, f: impl FnOnce(&State) -> T) -> T {
        let _guard = Reentry::enter();
        f(&self.state.lock().expect("store mutex poisoned"))
    }

    pub fn transaction<T>(&self, f: impl FnOnce(&mut State) -> Result<T>) -> Result<T> {
        let _guard = Reentry::enter();
        let mut current = self.state.lock().expect("store mutex poisoned");
        let mut next = current.clone();
        let result = f(&mut next)?;
        for (user, docs) in &current.documents {
            if !next.users.contains_key(user) {
                continue;
            }
            if next
                .documents
                .get(user)
                .is_some_and(|d| Arc::ptr_eq(d, docs))
            {
                continue;
            }
            for (path, old) in docs.iter() {
                if next.documents.get(user).and_then(|d| d.get(path)) != Some(old) {
                    next.history
                        .entry(user.clone())
                        .or_default()
                        .push(Revision {
                            path: path.clone(),
                            document: old.clone(),
                            archived: crate::now(),
                        });
                }
            }
        }
        maintain(&mut next, self.options);
        match persist(self.records.as_ref(), &current, &next) {
            Ok(0) => (),
            Ok(written) => {
                let _ = writeln!(
                    io::stderr(),
                    "{}",
                    serde_json::json!({"event":"store_commit","records":written,"accounts":next.users.len(),"documents":next.document_count()})
                );
            }
            Err(e) => {
                // Some records may be written: the durable copy is the truth.
                if let Ok(Some(reloaded)) = load(self.records.as_ref()) {
                    *current = reloaded;
                }
                return Err(e.into());
            }
        }
        *current = next;
        Ok(result)
    }

    pub(crate) fn blob_path(&self, id: &str) -> io::Result<PathBuf> {
        validate_blob(id)?;
        let bytes = URL_SAFE_NO_PAD
            .decode(id)
            .map_err(|_| io::Error::other("invalid blob identifier"))?;
        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        Ok(self.root.join("blobs").join(&hex[..2]).join(&hex[2..]))
    }

    /// A document's bytes. The size is checked on open; the content hash is
    /// checked as it is read, and a mismatch is reported (headers are gone
    /// by then, so the response cannot change).
    pub fn blob(&self, doc: &Document) -> io::Result<Blob> {
        let file = File::open(self.blob_path(&doc.blob)?)?;
        if file.metadata()?.len() != doc.length {
            let _ = writeln!(
                io::stderr(),
                "{}",
                serde_json::json!({"event":"blob_corrupt","blob":doc.blob,"reason":"length"})
            );
            return Err(io::Error::other("blob length mismatch"));
        }
        Ok(Blob {
            file,
            hasher: Sha256::new(),
            expected: doc.blob.clone(),
            checked: false,
        })
    }

    pub fn put_blob(&self, bytes: &[u8]) -> Result<String> {
        self.put_blob_from(&mut &bytes[..], bytes.len() as u64)
    }

    /// Stream exactly `length` bytes into a blob, hashing as they arrive.
    /// Never call while holding the store lock: this writes and syncs.
    pub fn put_blob_from(&self, reader: &mut dyn Read, length: u64) -> Result<String> {
        let dir = self.root.join("blobs");
        let temp = dir.join(format!("{}.part", &random()?[..16]));
        let written = (|| -> Result<String> {
            let mut file = File::create(&temp)?;
            let mut hasher = Sha256::new();
            let mut chunk = vec![0; 4096];
            let mut total = 0u64;
            loop {
                let n = reader
                    .read(&mut chunk)
                    .map_err(|_| Error::new(400, "incomplete request body"))?;
                if n == 0 {
                    break;
                }
                total += n as u64;
                if total > length {
                    return Err(Error::new(400, "request body longer than declared"));
                }
                hasher.update(&chunk[..n]);
                file.write_all(&chunk[..n])?;
            }
            if total != length {
                return Err(Error::new(400, "incomplete request body"));
            }
            file.sync_all()?;
            Ok(URL_SAFE_NO_PAD.encode(hasher.finalize()))
        })();
        let id = match written {
            Ok(id) => id,
            Err(e) => {
                let _ = fs::remove_file(&temp);
                return Err(e);
            }
        };
        let path = self.blob_path(&id)?;
        if path.exists() {
            // Identical bytes share a blob.
            fs::remove_file(&temp)?;
        } else {
            fs::create_dir_all(path.parent().unwrap())?;
            if let Err(e) = fs::rename(&temp, &path) {
                let _ = fs::remove_file(&temp);
                if !path.exists() {
                    return Err(e.into());
                }
            }
            #[cfg(unix)]
            File::open(path.parent().unwrap())?.sync_all()?;
        }
        Ok(id)
    }

    fn referenced(state: &State) -> std::collections::HashSet<String> {
        state
            .documents
            .values()
            .flat_map(|d| d.values().map(|v| v.blob.clone()))
            .chain(
                state
                    .history
                    .values()
                    .flatten()
                    .map(|v| v.document.blob.clone()),
            )
            .collect()
    }

    /// Full integrity check: every referenced blob exists, with the right
    /// length and hash. Returns the problems found (empty when healthy).
    pub fn verify(&self) -> io::Result<Vec<String>> {
        let blobs = self.read(Self::referenced);
        let mut problems = Vec::new();
        for id in blobs {
            match fs::read(self.blob_path(&id)?) {
                Ok(bytes) if crate::digest(&bytes) == id => (),
                Ok(_) => problems.push(format!("{id}: content does not match its hash")),
                Err(e) => problems.push(format!("{id}: {e}")),
            }
        }
        Ok(problems)
    }

    /// Create a complete snapshot in a new directory (desktop layout),
    /// without sessions or app grants, then verify it.
    pub fn backup(&self, destination: &Path) -> Result<()> {
        fs::create_dir(destination)?;
        let mut snapshot = self.read(|s| s.clone());
        // Restored backups never resurrect sessions or app access.
        snapshot.sessions.clear();
        snapshot.grants.clear();
        for id in Self::referenced(&snapshot) {
            let source = self.blob_path(&id)?;
            let bytes = fs::read(&source)?;
            let relative = source.strip_prefix(&self.root).map_err(io::Error::other)?;
            let target = destination.join(relative);
            fs::create_dir_all(target.parent().unwrap())?;
            let mut output = File::create(target)?;
            output.write_all(&bytes)?;
            output.sync_all()?;
        }
        let records = DirRecords::open(destination.join("records"))?;
        let empty = State::unwritten();
        persist(&records, &empty, &snapshot)?;
        // Verify the complete snapshot before reporting success.
        let copy = Store::open(destination)?;
        let problems = copy.verify()?;
        if !problems.is_empty() {
            return Err(io::Error::other(problems.join("; ")).into());
        }
        Ok(())
    }

    pub fn maintenance(&self) -> Result<usize> {
        self.transaction(|_| Ok(()))?;
        Ok(self.gc()?)
    }

    /// Remove unreferenced blobs and interrupted uploads. Only while no
    /// upload is in flight: offline on the desktop, before serving on a board.
    pub fn gc(&self) -> io::Result<usize> {
        let state = self.state.lock().expect("store mutex poisoned");
        let keep: std::collections::HashSet<PathBuf> = Self::referenced(&state)
            .iter()
            .map(|id| self.blob_path(id))
            .collect::<io::Result<_>>()?;
        let mut removed = 0;
        for entry in fs::read_dir(self.root.join("blobs"))? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                for file in fs::read_dir(entry.path())? {
                    let file = file?;
                    if !keep.contains(&file.path()) {
                        fs::remove_file(file.path())?;
                        removed += 1;
                    }
                }
            } else {
                // Interrupted uploads, and pre-migration leftovers.
                fs::remove_file(entry.path())?;
                removed += 1;
            }
        }
        Ok(removed)
    }
}

thread_local! {
    static IN_STORE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The store lock is not reentrant: calling `read` or `transaction` from
/// inside another one would deadlock the (single, on a board) serving task.
/// This turns that mistake into an immediate, explained panic.
struct Reentry;
impl Reentry {
    fn enter() -> Self {
        IN_STORE.with(|flag| {
            assert!(
                !flag.replace(true),
                "store used from inside a store closure: read what you need before the transaction"
            );
        });
        Reentry
    }
}
impl Drop for Reentry {
    fn drop(&mut self) {
        IN_STORE.with(|flag| flag.set(false));
    }
}

/// A blob being read; checks its hash when the end is reached.
pub struct Blob {
    file: File,
    hasher: Sha256,
    expected: String,
    checked: bool,
}
impl Read for Blob {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let n = self.file.read(out)?;
        self.hasher.update(&out[..n]);
        if n == 0 && !self.checked {
            self.checked = true;
            let actual = URL_SAFE_NO_PAD.encode(self.hasher.clone().finalize());
            if actual != self.expected {
                let _ = writeln!(
                    io::stderr(),
                    "{}",
                    serde_json::json!({"event":"blob_corrupt","blob":self.expected,"reason":"hash"})
                );
            }
        }
        Ok(n)
    }
}

/// The schema-1 desktop format: one `manifest.json` holding everything,
/// blobs named by their base64url hash directly under `blobs/`.
fn migrate_manifest(root: &Path) -> io::Result<Option<State>> {
    #[derive(Deserialize)]
    struct Legacy {
        #[serde(default)]
        security_version: u32,
        #[serde(default)]
        launchers: BTreeMap<String, BTreeMap<String, Launcher>>,
        #[serde(default)]
        setup_complete: bool,
        #[serde(default)]
        history: BTreeMap<String, Vec<Revision>>,
        schema: u32,
        users: BTreeMap<String, User>,
        documents: BTreeMap<String, BTreeMap<String, Document>>,
        sessions: BTreeMap<String, Session>,
        grants: BTreeMap<String, Grant>,
    }
    let bytes = match fs::read(root.join("manifest.json")) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let legacy: Legacy = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
    if legacy.schema != 1 {
        return Err(io::Error::other("unsupported storage schema"));
    }
    let state = State {
        settings: HouseholdSettings::default(),
        invites: BTreeMap::new(),
        events: BTreeMap::new(),
        security_version: legacy.security_version,
        setup_complete: legacy.setup_complete,
        launchers: legacy.launchers,
        history: legacy.history,
        users: legacy.users,
        documents: legacy
            .documents
            .into_iter()
            .map(|(u, d)| (u, Arc::new(d)))
            .collect(),
        sessions: legacy.sessions,
        grants: legacy.grants,
    };
    // Move each blob to its new name, checking it on the way: never start
    // from a store with missing or corrupt data.
    let ids = Store::referenced(&state);
    for id in ids {
        validate_blob(&id)?;
        let old = root.join("blobs").join(&id);
        let bytes = URL_SAFE_NO_PAD
            .decode(&id)
            .map_err(|_| io::Error::other("invalid blob identifier"))?;
        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let new = root.join("blobs").join(&hex[..2]).join(&hex[2..]);
        if new.exists() {
            continue;
        }
        let content = fs::read(&old)?;
        if crate::digest(&content) != id {
            return Err(io::Error::other("blob integrity check failed"));
        }
        fs::create_dir_all(new.parent().unwrap())?;
        fs::rename(&old, &new)?;
    }
    Ok(Some(state))
}

pub fn validate_username(name: &str) -> Result<()> {
    if name.is_empty()
        || name.len() > 32
        || !name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return Err(Error::new(
            400,
            "username must be 1–32 lowercase letters, digits or hyphens",
        ));
    }
    Ok(())
}

pub fn decode_path(raw: &str) -> Result<String> {
    // Decode one segment at a time: encoded separators must not change scope.
    let mut out = Vec::new();
    let folder = raw.ends_with('/');
    let raw = if folder { &raw[..raw.len() - 1] } else { raw };
    if raw.is_empty() && folder {
        return Err(Error::new(400, "empty path segment"));
    }
    if raw.is_empty() {
        return Ok(String::new());
    }
    for part in raw.split('/') {
        let bytes = part.as_bytes();
        for (i, &b) in bytes.iter().enumerate() {
            if b == b'%'
                && (i + 2 >= bytes.len()
                    || !bytes[i + 1].is_ascii_hexdigit()
                    || !bytes[i + 2].is_ascii_hexdigit())
            {
                return Err(Error::new(400, "invalid percent escape"));
            }
        }
        let name = percent_encoding::percent_decode_str(part)
            .decode_utf8()
            .map_err(|_| Error::new(400, "path must be UTF-8"))?;
        if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\0']) {
            return Err(Error::new(400, "invalid path segment"));
        }
        out.push(name.into_owned());
    }
    Ok(format!(
        "{}{}",
        out.join("/"),
        if folder { "/" } else { "" }
    ))
}

pub fn ancestors(path: &str) -> Vec<String> {
    let mut folders = vec![String::new()];
    for (i, c) in path.char_indices() {
        if c == '/' {
            folders.push(path[..=i].to_owned());
        }
    }
    folders
}

/// Whether writing a document at `path` would clash with an existing
/// folder of that name, or put it under an existing document.
pub fn name_conflict(docs: &BTreeMap<String, Document>, path: &str) -> bool {
    let prefix = format!("{path}/");
    docs.range(prefix.clone()..)
        .next()
        .is_some_and(|(key, _)| key.starts_with(&prefix))
        || ancestors(path)
            .iter()
            .filter(|p| !p.is_empty())
            .any(|p| docs.contains_key(p.trim_end_matches('/')))
}

/// A folder's version and items, derived from the documents below it: the
/// version is a hash of every descendant's relative path and version, so it
/// changes whenever anything below changes. Cost: the folder's descendants.
pub fn folder_listing(
    docs: Option<&BTreeMap<String, Document>>,
    user: &str,
    path: &str,
) -> (String, Vec<(String, FolderItem)>) {
    let mut own = Sha256::new();
    let mut any = false;
    let mut items: Vec<(String, FolderItem)> = Vec::new();
    let mut child: Option<(String, Sha256)> = None;
    let finish = |child: &mut Option<(String, Sha256)>, items: &mut Vec<(String, FolderItem)>| {
        if let Some((name, hasher)) = child.take() {
            items.push((
                name,
                FolderItem::Folder(URL_SAFE_NO_PAD.encode(hasher.finalize())),
            ));
        }
    };
    for (key, doc) in docs
        .into_iter()
        .flat_map(|d| d.range(path.to_owned()..))
        .take_while(|(key, _)| key.starts_with(path))
    {
        let rest = &key[path.len()..];
        any = true;
        own.update(rest.as_bytes());
        own.update([0]);
        own.update(doc.version.as_bytes());
        own.update([0]);
        match rest.split_once('/') {
            Some((name, below)) => {
                let name = format!("{name}/");
                if child.as_ref().map(|(n, _)| n) != Some(&name) {
                    finish(&mut child, &mut items);
                    child = Some((name, Sha256::new()));
                }
                let hasher = &mut child.as_mut().unwrap().1;
                hasher.update(below.as_bytes());
                hasher.update([0]);
                hasher.update(doc.version.as_bytes());
                hasher.update([0]);
            }
            None => {
                finish(&mut child, &mut items);
                items.push((rest.to_owned(), FolderItem::Document(doc.clone())));
            }
        }
    }
    finish(&mut child, &mut items);
    let tag = if any {
        URL_SAFE_NO_PAD.encode(own.finalize())
    } else {
        crate::digest(format!("empty:{user}:{path}").as_bytes())
    };
    (tag, items)
}

pub enum FolderItem {
    Folder(String),
    Document(Document),
}

fn validate_blob(name: &str) -> io::Result<()> {
    if name.len() != 43
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(io::Error::other("invalid blob identifier"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_security_log_is_a_bounded_ring_that_survives_restart() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        for i in 0..(EVENT_SLOTS + 10) {
            store
                .transaction(|s| {
                    s.log("sign-in", "alice", "alice", &format!("#{i}"));
                    Ok(())
                })
                .unwrap();
        }
        drop(store);
        let store = Store::open(dir.path()).unwrap();
        store.read(|s| {
            assert_eq!(s.events.len() as u64, EVENT_SLOTS);
            let seqs: Vec<u64> = s.events.values().map(|e| e.seq).collect();
            assert_eq!(*seqs.iter().min().unwrap(), 10, "oldest ten replaced");
            assert_eq!(*seqs.iter().max().unwrap(), EVENT_SLOTS + 9);
        });
    }

    #[test]
    #[should_panic(expected = "store used from inside a store closure")]
    fn nested_store_use_panics_instead_of_deadlocking() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let _ = store.transaction(|_| Ok(store.read(|s| s.users.len())));
    }

    #[test]
    fn record_keys_fit_nvs_and_case_insensitive_file_systems() {
        let key = record_key('d', &["alice", "notes/a"]);
        assert_eq!(key.len(), 15);
        check_key(&key).unwrap();
        assert_ne!(key, record_key('d', &["alice", "notes/b"]));
        // Parts are delimited: ("ab","c") and ("a","bc") differ.
        assert_ne!(record_key('d', &["ab", "c"]), record_key('d', &["a", "bc"]));
    }

    #[test]
    fn folder_versions_are_derived_and_change_with_any_descendant() {
        let doc = |v: &str| Document {
            blob: String::new(),
            version: v.into(),
            content_type: "text/plain".into(),
            length: 1,
            modified: 0,
        };
        let mut docs = BTreeMap::new();
        docs.insert("a/b/c".to_string(), doc("1"));
        docs.insert("a/d".to_string(), doc("2"));
        docs.insert("ab".to_string(), doc("3"));
        let (root, items) = folder_listing(Some(&docs), "u", "");
        let names: Vec<_> = items.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["a/", "ab"]);
        let (a, _) = folder_listing(Some(&docs), "u", "a/");
        // The child's version in its parent listing equals its own version.
        let FolderItem::Folder(listed) = &items[0].1 else {
            panic!()
        };
        assert_eq!(listed, &a);
        docs.insert("a/b/c".to_string(), doc("9"));
        let (root2, _) = folder_listing(Some(&docs), "u", "");
        let (a2, _) = folder_listing(Some(&docs), "u", "a/");
        let (b2, _) = folder_listing(Some(&docs), "u", "a/b/");
        assert_ne!(root, root2);
        assert_ne!(a, a2);
        assert_ne!(b2, folder_listing(Some(&BTreeMap::new()), "u", "a/b/").0);
        // A sibling outside the folder does not change it.
        docs.insert("ab".to_string(), doc("4"));
        assert_eq!(a2, folder_listing(Some(&docs), "u", "a/").0);
    }

    #[test]
    fn a_write_touches_only_changed_records() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        store
            .transaction(|s| {
                for name in ["alice", "bob"] {
                    s.users.insert(
                        name.into(),
                        User {
                            admin: false,
                            salt: "s".into(),
                            password: "p".into(),
                            mastodon_id: None,
                            quota: 1 << 20,
                        },
                    );
                }
                Ok(())
            })
            .unwrap();
        let blob = store.put_blob(b"hello").unwrap();
        let doc = Document {
            blob,
            version: "v1".into(),
            content_type: "text/plain".into(),
            length: 5,
            modified: 0,
        };
        store
            .transaction(|s| {
                s.docs_mut("alice").insert("a".into(), doc.clone());
                s.docs_mut("bob").insert("b".into(), doc.clone());
                Ok(())
            })
            .unwrap();
        let before = store.read(|s| s.clone());
        let mut after = before.clone();
        Arc::make_mut(after.documents.get_mut("alice").unwrap())
            .get_mut("a")
            .unwrap()
            .version = "v2".into();
        let changes = changes(&before, &after);
        assert_eq!(changes.len(), 1);
        assert!(Arc::ptr_eq(
            &before.documents["bob"],
            &after.documents["bob"]
        ));
        drop(store);
        let reopened = Store::open(dir.path()).unwrap();
        assert_eq!(reopened.read(|s| s.document_count()), 2);
        let mut bytes = Vec::new();
        reopened
            .blob(&doc)
            .unwrap()
            .read_to_end(&mut bytes)
            .unwrap();
        assert_eq!(bytes, b"hello");
    }

    #[test]
    fn orphans_of_an_interrupted_account_deletion_are_discarded() {
        let dir = tempfile::tempdir().unwrap();
        let records = DirRecords::open(dir.path().join("records")).unwrap();
        let mut state = State::default();
        state.docs_mut("ghost").insert(
            "x".into(),
            Document {
                blob: "b".into(),
                version: "v".into(),
                content_type: "text/plain".into(),
                length: 0,
                modified: 0,
            },
        );
        let empty = State::unwritten();
        persist(&records, &empty, &state).unwrap();
        let loaded = load(&records).unwrap().unwrap();
        assert_eq!(loaded.document_count(), 0);
        assert_eq!(records.load().unwrap().len(), 1, "only meta remains");
    }
}
