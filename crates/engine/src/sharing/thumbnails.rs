//! Pictures of organization files, as their cards show them: the cover set with
//! `object.setThumbnail` (Set as thumbnail), else the first page's content, as a saved file's
//! thumbnail is drawn ([`crate::cmd::file::thumbnail`]). The app keeps the server's picture of an
//! open organization file you may edit up to date ([`Session::thumbnail_due`], then
//! `project.setThumbnail`), and asks for the pictures of the files it lists (`project.thumbnails`),
//! kept here by hash ([`Session::org_thumbnail`]).

use std::sync::Arc;

use base64::Engine as _;
use figcraft_collab::message::{Access, Admin, AdminReply, ThumbnailAsk};
use serde_json::{Value, json};

use crate::cmd::CommandSpec;
use crate::orgs::as_me;
use crate::params::req_string;
use crate::{EngineError, Result, Session, bad, spec};

/// The least time between two pictures of one file sent while it changes (seconds).
pub const EVERY: f64 = 60.0;

/// A file on a server: the server's address and the file's id.
type ServerFile = (String, String);

/// What is kept about the pictures of organization files.
#[derive(Default)]
pub struct Thumbnails {
    /// By server and file: the picture's hash and its PNG, as the server last gave it.
    got: std::collections::HashMap<ServerFile, (String, Arc<Vec<u8>>)>,
    /// By server and file: the document's stamp when its picture was last sent, and when.
    sent: std::collections::HashMap<ServerFile, (Vec<u64>, f64)>,
    /// A cover was just set: the next picture goes at once.
    now: bool,
}

impl Session {
    /// The picture to send for an open organization file you may edit whose content changed since
    /// its last one, at most every [`EVERY`] seconds (at once after Set as thumbnail):
    /// `project.setThumbnail`'s parameters, or `None`. Rendering it is the work done here.
    pub fn thumbnail_due(&mut self, now: f64) -> Option<Value> {
        let force = std::mem::take(&mut self.thumbnails.now);
        let mut due = None;
        for l in self.live.iter() {
            let (Some(file), Some(uid)) = (l.org_file.as_ref(), l.doc_uid) else { continue };
            if l.client().is_none_or(|c| c.access() != Access::Edit) {
                continue;
            }
            let Some(ds) = self.docs.iter().find(|d| d.uid == uid) else { continue };
            let stamp = crate::branches::stamp(self, ds);
            let key = (file.server.clone(), file.file.clone());
            match self.thumbnails.sent.get(&key) {
                Some((sent, _)) if *sent == stamp => continue,
                Some((_, at)) if !force && now - at < EVERY => continue,
                _ => {}
            }
            due = Some((key, stamp, ds.document_itself().clone()));
            break;
        }
        let ((server, file), stamp, doc) = due?;
        self.thumbnails.sent.insert((server.clone(), file.clone()), (stamp, now));
        let png = crate::cmd::file::thumbnail(&doc)?;
        Some(json!({"server": server, "file": file, "png": base64::engine::general_purpose::STANDARD.encode(png)}))
    }

    /// The picture of organization file `file` on `server` as last asked for: its hash and PNG.
    pub fn org_thumbnail(&self, server: &str, file: &str) -> Option<(&str, Arc<Vec<u8>>)> {
        self.thumbnails.got.get(&(server.trim().to_string(), file.to_string())).map(|(h, png)| (h.as_str(), png.clone()))
    }

    /// A cover was set in the open document: its picture goes at the next [`thumbnail_due`].
    ///
    /// [`thumbnail_due`]: Self::thumbnail_due
    pub(crate) fn cover_changed(&mut self) {
        self.thumbnails.now = true;
    }
}

fn set_thumbnail(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "project.setThumbnail";
    let file = req_string(CMD, p, "file")?;
    let png = base64::engine::general_purpose::STANDARD
        .decode(req_string(CMD, p, "png")?.trim())
        .map_err(|e| bad(CMD, format!("`png` isn't base64: {e}")))?;
    let (server, _) = as_me(s, CMD, p, Admin::SetThumbnail { file: file.clone(), png })?;
    Ok(json!({"server": server, "file": file}))
}

fn thumbnails(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "project.thumbnails";
    let files: Vec<String> = p
        .get("files")
        .and_then(Value::as_array)
        .ok_or_else(|| bad(CMD, "`files` must be a list of file ids"))?
        .iter()
        .filter_map(|f| f.as_str().map(|f| f.trim().to_string()))
        .filter(|f| !f.is_empty())
        .take(figcraft_collab::message::MAX_THUMBNAILS_ASKED)
        .collect();
    let server = crate::account::server_param(CMD, s, p)?;
    let asks = files
        .iter()
        .map(|f| ThumbnailAsk {
            file: f.clone(),
            have: s.thumbnails.got.get(&(server.clone(), f.clone())).map(|(h, _)| h.clone()).unwrap_or_default(),
        })
        .collect();
    let mut q = p.clone();
    q["server"] = json!(server);
    let (server, reply) = as_me(s, CMD, &q, Admin::Thumbnails { files: asks })?;
    let AdminReply::Thumbnails(got) = reply else {
        return Err(EngineError::Other(format!("{server} doesn't keep files' pictures (update the server)")));
    };
    let mut out = Vec::with_capacity(got.len());
    for t in got {
        let key = (server.clone(), t.file.clone());
        if t.hash.is_empty() {
            s.thumbnails.got.remove(&key);
        } else if !t.png.is_empty() {
            s.thumbnails.got.insert(key, (t.hash.clone(), Arc::new(t.png)));
        }
        out.push(json!({"file": t.file, "hash": t.hash}));
    }
    Ok(json!({"server": server, "files": out}))
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        spec!(
            "project.setThumbnail",
            "Set file picture",
            "{file, png (base64: a PNG at most 512 KiB and 2048 px a side), server?} → {server, file}: keeps it as the picture the file's cards show (those who may edit it). The app sends it by itself while an organization file you may edit changes: its cover (Object ▸ Set as thumbnail), else its first page",
            false,
            set_thumbnail
        ),
        spec!(
            "project.thumbnails",
            "Files' pictures",
            "{files: [file ids], server?} → {server, files: [{file, hash (empty: none)}]}: the pictures of those you may open, asked for again only when they changed; the app shows them on the files' cards",
            false,
            thumbnails
        ),
    ]
}
