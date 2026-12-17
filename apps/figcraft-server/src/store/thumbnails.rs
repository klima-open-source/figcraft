//! Files' pictures: what their cards show in the app (their cover, or their first frame). Someone
//! who may edit a file keeps one ([`Admin::SetThumbnail`]); whoever may open it asks for it
//! ([`Admin::Thumbnails`]) and gets it back only when it changed. It is kept beside the file as
//! `thumbnail.png`, its hash in the file's meta.
//!
//! [`Admin::SetThumbnail`]: figcraft_collab::message::Admin::SetThumbnail
//! [`Admin::Thumbnails`]: figcraft_collab::message::Admin::Thumbnails

use figcraft_collab::message::{
    Access, Account, AdminReply, FileThumbnail, MAX_THUMBNAIL_BYTES, MAX_THUMBNAIL_SIDE, MAX_THUMBNAILS_ASKED, ThumbnailAsk,
};
use figcraft_collab_net::hub::Handled;
use sha2::{Digest, Sha256};

use super::Store;

/// The picture's name in a file's folder.
const THUMBNAIL: &str = "thumbnail.png";

/// The most picture bytes one answer carries: the rest come back without theirs (asked again).
const MAX_ANSWER_BYTES: usize = 24 << 20;

fn failed(reason: impl Into<String>) -> Handled {
    AdminReply::Failed { reason: reason.into() }.into()
}

/// The width and height a PNG says it has, if `png` starts as one.
fn png_size(png: &[u8]) -> Option<(u32, u32)> {
    const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
    if png.get(..8)? != SIGNATURE || png.get(12..16)? != b"IHDR" {
        return None;
    }
    let word = |at: usize| png.get(at..at + 4).and_then(|b| <[u8; 4]>::try_from(b).ok()).map(u32::from_be_bytes);
    Some((word(16)?, word(20)?))
}

impl Store {
    /// `who` keeps `png` as `file`'s picture.
    pub(super) fn set_thumbnail(&mut self, who: &Account, file: &str, png: &[u8]) -> Handled {
        if self.access_to(who, file) != Some(Access::Edit) {
            return failed("only those who may edit the file set its picture");
        }
        if png.len() > MAX_THUMBNAIL_BYTES {
            return failed(format!("a file's picture takes at most {} KiB", MAX_THUMBNAIL_BYTES >> 10));
        }
        match png_size(png) {
            Some((w, h)) if (1..=MAX_THUMBNAIL_SIDE).contains(&w) && (1..=MAX_THUMBNAIL_SIDE).contains(&h) => {}
            Some(_) => return failed(format!("a file's picture is at most {MAX_THUMBNAIL_SIDE} pixels a side")),
            None => return failed("a file's picture is a PNG"),
        }
        let hash: String = Sha256::digest(png).iter().take(16).map(|b| format!("{b:02x}")).collect();
        if self.files.get(file).and_then(|e| e.meta.thumbnail.as_deref()) == Some(hash.as_str()) {
            return AdminReply::Done.into();
        }
        if let Err(e) = crate::disk::write_atomic(&self.dir(file).join(THUMBNAIL), png) {
            log::warn!("file {file}: its picture couldn't be kept: {e}");
            return failed("the server couldn't keep the picture");
        }
        match self.change_meta(file, |m| {
            m.thumbnail = Some(hash);
            Ok(())
        }) {
            Ok(()) => AdminReply::Done.into(),
            Err(e) => failed(e),
        }
    }

    /// The pictures of the files `who` may open among `asks`.
    pub(super) fn thumbnails(&self, who: &Account, asks: &[ThumbnailAsk]) -> Handled {
        if asks.len() > MAX_THUMBNAILS_ASKED {
            return failed(format!("ask for at most {MAX_THUMBNAILS_ASKED} files' pictures at once"));
        }
        let mut budget = MAX_ANSWER_BYTES;
        let mut out = Vec::with_capacity(asks.len());
        for ask in asks {
            if self.access_to(who, &ask.file).is_none() {
                continue;
            }
            let hash = self.files.get(&ask.file).and_then(|e| e.meta.thumbnail.clone()).unwrap_or_default();
            let mut png = Vec::new();
            if !hash.is_empty() && hash != ask.have {
                match std::fs::read(self.dir(&ask.file).join(THUMBNAIL)) {
                    Ok(bytes) if bytes.len() <= budget && bytes.len() <= MAX_THUMBNAIL_BYTES => {
                        budget -= bytes.len();
                        png = bytes;
                    }
                    // Past what one answer carries: without its bytes, so it is asked for again.
                    Ok(_) => {
                        out.push(FileThumbnail { file: ask.file.clone(), hash: ask.have.clone(), png });
                        continue;
                    }
                    Err(e) => {
                        log::warn!("file {}: its picture couldn't be read: {e}", ask.file);
                        continue;
                    }
                }
            }
            out.push(FileThumbnail { file: ask.file.clone(), hash, png });
        }
        AdminReply::Thumbnails(out).into()
    }
}
