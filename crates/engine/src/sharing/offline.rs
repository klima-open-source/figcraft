//! Offline copies of organization files (online first, see `docs/online-first.md`).
//!
//! A file in an organization's project lives on the server: it is opened by joining its live
//! session (`project.open`), and every change goes to the server, which keeps it. So that a lost
//! connection, or a server that can't be reached when you open the file, doesn't stop the work,
//! the app keeps a copy of each organization file it has open in [`Lives::offline_dir`]
//! (the app's config folder), refreshed while the file changes ([`Session::keep_offline_copies`]):
//!
//! - `copy.figcraft`: the file as it is in your tab (with what you did that the server doesn't
//!   have yet);
//! - `confirmed.figcraft`: the server's state the copy was last in step with;
//! - `meta.json`: the server, the file, the way in to it and who you were in it (the join link
//!   carries the file's token, as the preferences carry your sign-in: the folder is yours alone).
//!
//! When `project.open` can't reach the server and a copy is kept, the copy opens in a tab as a
//! session that lost its connection: you edit it, the tab says it isn't connected, and joining
//! again (`collab.reconnect`, the banner's Try again) puts what you did on top of the server's
//! file the way two people's edits merge. What can't go in (the same thing changed both ways, or
//! layers made as a client the server no longer knows) leaves the server's file as it is and
//! opens your whole version beside it, so nothing is lost.
//!
//! [`Lives::offline_dir`]: crate::live::Lives::offline_dir

use std::path::{Path, PathBuf};

use figcraft_collab::Replica;
use figcraft_collab::message::Access;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::file_access;
use crate::live::{Resume, Role, SessionInfo, display_name};
use crate::{DocState, Session};

/// An organization file: the server it is on (as Preferences names it) and its id there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OrgFile {
    pub server: String,
    pub file: String,
}

/// What `meta.json` holds.
#[derive(Serialize, Deserialize)]
struct Meta {
    server: String,
    file: String,
    name: String,
    /// The join link (it carries the file's token).
    link: String,
    access: Access,
    resume: Resume,
    /// When the copy was written (seconds since 1970).
    saved: u64,
}

const META: &str = "meta.json";
const COPY: &str = "copy.figcraft";
const CONFIRMED: &str = "confirmed.figcraft";

/// The folder of `file`'s copy under `root`: a stable name from the server and the file's id
/// (FNV-1a, enough to tell files apart; `meta.json` says which file it is).
fn folder(root: &Path, file: &OrgFile) -> PathBuf {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in file.server.bytes().chain([0]).chain(file.file.bytes()) {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    root.join(format!("{h:016x}"))
}

/// The longest `meta.json` read back.
const MAX_META: u64 = 64 * 1024;

/// The app's own folder of copies, whatever folders automation may be confined to.
fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    file_access::app_owned(|| file_access::write(path, bytes)).map_err(|e| e.to_string())
}

fn read(path: &Path, max: u64) -> Option<Vec<u8>> {
    file_access::app_owned(|| file_access::read_capped(path, max)).ok()
}

impl Session {
    /// Refresh the offline copy of every organization file open in a session whose tab changed
    /// since its copy was written (the app calls this every few seconds). Returns how many copies
    /// were written. A copy that can't be written is logged and tried again next time.
    pub fn keep_offline_copies(&mut self) -> usize {
        self.note_org_file_names();
        let Some(root) = self.live.offline_dir.clone() else { return 0 };
        let mut jobs = Vec::new();
        for l in self.live.iter() {
            let (Some(file), Some(uid)) = (l.org_file.as_ref(), l.doc_uid) else { continue };
            let Some(ds) = self.docs.iter().find(|d| d.uid == uid) else { continue };
            let Some((confirmed, resume)) = l.offline_state() else { continue };
            let Some(info) = l.info.as_ref() else { continue };
            let stamp = crate::branches::stamp(self, ds);
            if self.live.offline_written.get(&l.id) == Some(&stamp) {
                continue;
            }
            let meta = Meta {
                server: file.server.clone(),
                file: file.file.clone(),
                name: ds.document_itself().name.clone(),
                link: info.link.clone(),
                access: info.access,
                resume,
                saved: crate::cmd::comment::now_secs(),
            };
            jobs.push((l.id, stamp, folder(&root, file), meta, ds.document_itself().clone(), confirmed.document().clone()));
        }
        let mut written = 0;
        for (id, stamp, dir, meta, doc, confirmed) in jobs {
            let done = (|| -> Result<(), String> {
                file_access::app_owned(|| file_access::create_dir_all(&dir)).map_err(|e| e.to_string())?;
                let copy = figcraft_format::save_bytes(&doc, None).map_err(|e| e.to_string())?;
                let base = figcraft_format::save_bytes(&confirmed, None).map_err(|e| e.to_string())?;
                write(&dir.join(COPY), &copy)?;
                write(&dir.join(CONFIRMED), &base)?;
                // Last: a folder whose meta is there has both documents of that moment or later.
                write(&dir.join(META), &serde_json::to_vec(&meta).map_err(|e| e.to_string())?)
            })();
            match done {
                Ok(()) => {
                    self.live.offline_written.insert(id, stamp);
                    written += 1;
                }
                Err(e) => log::warn!("offline copy of a file couldn't be written: {e}"),
            }
        }
        written
    }

    /// Open the offline copy of `file` (its server couldn't be reached: `why`) in a tab of its
    /// own, as a session that lost its connection. `None` when no copy is kept for it.
    pub(crate) fn open_offline_copy(&mut self, file: &OrgFile, why: &str) -> Option<Value> {
        let dir = folder(self.live.offline_dir.as_ref()?, file);
        let meta: Meta = serde_json::from_slice(&read(&dir.join(META), MAX_META)?).ok()?;
        if meta.server != file.server || meta.file != file.file {
            return None;
        }
        let load = |name: &str| read(&dir.join(name), figcraft_format::MAX_MEMBER).and_then(|b| figcraft_format::load_bytes(&b).ok()).map(|(d, _)| d);
        let (mut copy, confirmed) = (load(COPY)?, load(CONFIRMED)?);
        // What you make in the copy is in the id space of the client you were in the file.
        copy.set_client_id(meta.resume.client_id);
        let ds = DocState::new(copy, None);
        let uid = ds.uid;
        self.active = self.docs.len();
        self.docs.push(ds);
        let info = SessionInfo {
            role: Role::Guest,
            me: meta.resume.client_id,
            name: display_name(&self.prefs),
            color: String::new(),
            file_name: meta.name.clone(),
            pages: Vec::new(),
            link: meta.link.clone(),
            url: String::new(),
            address: String::new(),
            network: false,
            access: meta.access,
            view: None,
            comment: None,
        };
        let since = crate::live::utc_date(meta.saved);
        let reason = format!("working offline on the copy kept on this computer (in step with the server on {since}); try again to sync it ({why})");
        let id = self.live.open_offline(uid, info, Replica::new(confirmed), meta.resume, file.clone(), reason);
        self.message = Some(format!("{} couldn't be reached: its offline copy is open. Your changes sync when you reconnect", file.server));
        Some(json!({"session": id, "offline": true, "file": file.file, "server": file.server, "name": meta.name, "saved": meta.saved}))
    }
}
