//! Remove background (`image.removeBackground`): what surrounds an image's subject made
//! transparent, on this computer, in one of two ways. A plain background goes by its colour: the
//! colours along the image's outline are the background, and it is cleared inwards from there until
//! the picture changes colour, which keeps every detail of a product; a logo or lettering in a few
//! plain colours is taken apart pixel by pixel instead ([`super::flat`]). Over any other
//! background a small neural network finds the subject ([`super::subject`]; not in the browser).

use std::collections::HashMap;

use figcraft_color::{ColorProfile, ImageFilters, PaintKind};
use figcraft_render::{Pixmap, images};
use serde_json::{Value, json};

use crate::params::{boolean, get, num, req_index, req_targets, string};
use crate::{EngineError, Result, Session, bad};

const CMD: &str = "image.removeBackground";
/// How far a colour may be from the background's by default, 0..1.
const TOLERANCE: f64 = 0.05;
/// The most colours a background has (a checkerboard, a wall over a floor, steps of a gradient).
const MAX_COLORS: usize = 6;
/// The share of the outline a colour needs to be one of the background's.
const MIN_SHARE: f64 = 0.05;
/// The share of the outline the background's colours cover together, at least.
const MIN_COVER: f64 = 0.65;
/// How far apart the background's colours may be, 0..1: a sky over a field is a picture, not a
/// background.
const SPREAD: f32 = 0.25;
/// How far around an edge pixel the colours on its two sides are looked for.
const REACH: usize = 3;

pub fn remove_background(s: &mut Session, p: &Value) -> Result<Value> {
    let ids = req_targets(CMD, s, p)?;
    let index = match get(p, "index") {
        None | Some(Value::Null) => None,
        Some(_) => Some(req_index(CMD, p, "index")?),
    };
    let tolerance = match get(p, "tolerance") {
        None | Some(Value::Null) => TOLERANCE,
        Some(_) => num(p, "tolerance").filter(|t| (0.0..=1.0).contains(t)).ok_or_else(|| bad(CMD, "tolerance: a number from 0 to 1"))?,
    };
    let given_tolerance = get(p, "tolerance").is_some_and(|v| !v.is_null());
    let holes = boolean(p, "holes");
    let method = match string(p, "method").as_deref() {
        // The options of a cut by colour ask for one.
        None | Some("auto") if holes.is_some() || given_tolerance => Method::Color,
        None | Some("auto") => Method::Auto,
        Some("color") => Method::Color,
        Some("subject") => Method::Subject,
        Some(_) => return Err(bad(CMD, "method: auto|color|subject")),
    };

    // Every image is cut out before any layer changes, so a refusal leaves them all as they were.
    let doc = s.doc()?;
    let mut cut: HashMap<String, (Vec<u8>, &str)> = HashMap::new();
    let mut targets = Vec::with_capacity(ids.len());
    for id in ids {
        let n = doc.get(id)?;
        let refuse = |why: &str| EngineError::Disabled(CMD.into(), format!("“{}” {why}", n.name));
        let fills = crate::cmd::lists::character_fills(n).unwrap_or_default();
        let at = index.or_else(|| super::top_image_fill(n));
        let Some((at, PaintKind::Image(img))) = at.and_then(|i| fills.get(i).map(|f| (i, &f.kind))) else {
            return Err(refuse("has no image fill there"));
        };
        if !cut.contains_key(&img.image) {
            let data = doc.images.get(&img.image);
            let moves = images::is_video(&img.image, data) || images::animation(&img.image, data, &ImageFilters::NONE, ColorProfile::Srgb).is_some();
            if moves {
                return Err(refuse("has a video or an animated GIF: only still images can lose their background"));
            }
            // Untagged PNGs are sRGB, so the pixels are read as sRGB whatever the file's profile.
            let pix =
                images::get(&img.image, data, &ImageFilters::NONE, ColorProfile::Srgb).ok_or_else(|| refuse("has an image that can't be read"))?;
            // Flat artwork goes by colour whatever is in the gaps it encloses, unless those are to
            // stay or a tolerance is set.
            let flat = if matches!(method, Method::Subject) || holes == Some(false) || given_tolerance { None } else { super::flat::cut_out(&pix) };
            let (out, by) = match method {
                _ if let Some(out) = flat => Ok((out, COLOR)),
                Method::Color => cut_out(&pix, tolerance, holes.unwrap_or(false)).map(|(out, _)| (out, COLOR)),
                Method::Subject => by_subject(&pix, None).map(|out| (out, SUBJECT)),
                Method::Auto => best_cut(&pix, tolerance),
            }
            .map_err(refuse)?;
            cut.insert(img.image.clone(), (figcraft_render::encode_png(&out).map_err(|e| bad(CMD, e))?, by));
        }
        targets.push((id, at, img.image.clone()));
    }

    let doc = s.doc_mut()?;
    let mut hashes = HashMap::new();
    for (old, (png, by)) in cut {
        hashes.insert(old, (crate::cmd::create::add_readable_image(doc, png).map_err(|e| bad(CMD, e))?.0, by));
    }
    let mut changed = Vec::with_capacity(targets.len());
    for (id, at, old) in targets {
        let n = doc.get_mut(id)?;
        crate::cmd::lists::take_character_fills(n);
        if let (Some(paint), Some((new, by))) = (n.fills.get_mut(at), hashes.get(&old)) {
            super::set_image(paint, new);
            // Like any paint edit, the layer leaves its paint style.
            n.styles.fill = None;
            changed.push(json!({"id": id, "index": at, "image": new, "method": by}));
        }
    }
    Ok(json!({"changed": changed}))
}

/// How the background is told from the subject.
#[derive(Clone, Copy)]
enum Method {
    Auto,
    Color,
    Subject,
}

/// The methods' names in results.
const COLOR: &str = "color";
const SUBJECT: &str = "subject";
/// Why an image already cut out is refused: no other method is tried on it.
const CLEAR: &str = "already has a transparent background";
/// The share of the image, surely subject, that a cut by colour may clear before the subject is
/// used instead (a white product on white).
#[cfg(not(target_arch = "wasm32"))]
const MAX_LOST: f64 = 0.04;

/// `pix` cut out by colour when its background is plain and that spares the subject, else by its
/// subject; with the method used.
fn best_cut(pix: &Pixmap, tolerance: f64) -> std::result::Result<(Pixmap, &'static str), &'static str> {
    match cut_out(pix, tolerance, false) {
        Ok((cut, true)) => Ok(by_subject(pix, Some(&cut)).map_or((cut, COLOR), |out| (out, SUBJECT))),
        Err(CLEAR) => Err(CLEAR),
        _ => by_subject(pix, None).map(|out| (out, SUBJECT)),
    }
}

/// `pix` with all but its subject clear; given a cut to better (`over`), only if that one clears
/// some of the subject.
#[cfg(not(target_arch = "wasm32"))]
fn by_subject(pix: &Pixmap, over: Option<&Pixmap>) -> std::result::Result<Pixmap, &'static str> {
    let subject = super::subject::Subject::find(pix)?;
    if over.is_some_and(|cut| subject.lost_in(cut) <= MAX_LOST) {
        return Err("is cut out well by colour");
    }
    Ok(subject.cut_out(pix))
}

/// The browser build leaves the network out, for its size.
#[cfg(target_arch = "wasm32")]
fn by_subject(_: &Pixmap, _: Option<&Pixmap>) -> std::result::Result<Pixmap, &'static str> {
    Err("needs the desktop app: in the browser only a plain background can be removed")
}

pub(super) type Rgb = [f32; 3];

/// How far apart two colours are, 0..1 (black to white).
pub(super) fn distance(a: Rgb, b: Rgb) -> f32 {
    (a.iter().zip(b).map(|(a, b)| (a - b) * (a - b)).sum::<f32>() / 3.0).sqrt() / 255.0
}

/// The mean of `colors`; none of them, none.
pub(super) fn mean(colors: impl Iterator<Item = Rgb>) -> Option<Rgb> {
    let (mut sum, mut n) = ([0.0; 3], 0.0);
    for c in colors {
        sum = [sum[0] + c[0], sum[1] + c[1], sum[2] + c[2]];
        n += 1.0;
    }
    (n > 0.0).then(|| sum.map(|v| v / n))
}

/// An image's pixels: colours (not premultiplied) and which are already clear.
struct Pixels {
    w: usize,
    h: usize,
    rgb: Vec<[u8; 3]>,
    clear: Vec<bool>,
}

impl Pixels {
    fn color(&self, i: usize) -> Rgb {
        self.rgb.get(i).copied().unwrap_or_default().map(f32::from)
    }

    /// The pixels touching pixel `i` by a side.
    fn beside(&self, i: usize) -> impl Iterator<Item = usize> + use<> {
        let (w, x, y) = (self.w, i % self.w, i / self.w);
        [(x > 0).then(|| i - 1), (x + 1 < w).then_some(i + 1), (y > 0).then(|| i - w), (y + 1 < self.h).then_some(i + w)].into_iter().flatten()
    }

    /// The pixels at most [`REACH`] across and down from pixel `i`.
    fn around(&self, i: usize) -> impl Iterator<Item = usize> + use<> {
        let (w, x, y) = (self.w, i % self.w, i / self.w);
        let (x0, x1) = (x.saturating_sub(REACH), (x + REACH).min(w - 1));
        (y.saturating_sub(REACH)..=(y + REACH).min(self.h - 1)).flat_map(move |y| (x0..=x1).map(move |x| y * w + x))
    }

    /// The outline's pixels, each with the side it is on.
    fn outline(&self) -> Vec<(usize, usize)> {
        let (w, h) = (self.w, self.h);
        let across = (0..w).flat_map(|x| [(x, 0), ((h - 1) * w + x, 1)]);
        across.chain((0..h).flat_map(|y| [(y * w, 2), (y * w + w - 1, 3)])).collect()
    }
}

/// The background's colours: those the outline shows most, on two sides or more (a subject the
/// image cuts off usually meets one side only).
fn background_colors(px: &Pixels, outline: &[(usize, usize)], tolerance: f32) -> std::result::Result<Vec<Rgb>, &'static str> {
    struct Group {
        sum: Rgb,
        n: f32,
        sides: [usize; 4],
    }
    let mut groups: Vec<Group> = Vec::new();
    let mut seen = 0usize;
    for &(i, side) in outline.iter().filter(|(i, _)| !px.clear.get(*i).copied().unwrap_or(true)) {
        seen += 1;
        let c = px.color(i);
        let near = groups.iter().position(|g| distance(g.sum.map(|v| v / g.n), c) <= tolerance);
        // An outline of this many colours is a busy one: its rarest don't count anyway.
        if near.is_none() && groups.len() >= 256 {
            continue;
        }
        let at = near.unwrap_or(groups.len());
        if near.is_none() {
            groups.push(Group { sum: [0.0; 3], n: 0.0, sides: [0; 4] });
        }
        let Some(g) = groups.get_mut(at) else { continue };
        g.sum = [g.sum[0] + c[0], g.sum[1] + c[1], g.sum[2] + c[2]];
        g.n += 1.0;
        if let Some(n) = g.sides.get_mut(side) {
            *n += 1;
        }
    }
    if seen * 2 < outline.len() {
        return Err(CLEAR);
    }
    groups.sort_by(|a, b| b.n.total_cmp(&a.n));
    groups.retain(|g| f64::from(g.n) >= MIN_SHARE * seen as f64 && g.sides.iter().filter(|n| **n > 1).count() >= 2);
    if let Some(main) = groups.first().map(|g| g.sum.map(|v| v / g.n)) {
        groups.retain(|g| distance(g.sum.map(|v| v / g.n), main) <= SPREAD);
    }
    groups.truncate(MAX_COLORS);
    if f64::from(groups.iter().map(|g| g.n).sum::<f32>()) < MIN_COVER * seen as f64 {
        return Err("has a background with too many colours: only a plain background can be removed");
    }
    Ok(groups.into_iter().map(|g| g.sum.map(|v| v / g.n)).collect())
}

/// `pix` with its background clear and whether that cut is tidy ([`tidy`]), or why it has none to
/// remove.
fn cut_out(pix: &Pixmap, tolerance: f64, holes: bool) -> std::result::Result<(Pixmap, bool), &'static str> {
    let tolerance = tolerance as f32;
    let colors = pix.pixels().iter().map(|p| p.demultiply());
    let px = Pixels {
        w: pix.width() as usize,
        h: pix.height() as usize,
        rgb: colors.map(|c| [c.red(), c.green(), c.blue()]).collect(),
        clear: pix.pixels().iter().map(|p| p.alpha() < 8).collect(),
    };
    let outline = px.outline();
    let palette = background_colors(&px, &outline, tolerance)?;
    let off = |c: Rgb| palette.iter().map(|b| distance(*b, c)).fold(f32::MAX, f32::min);

    // Clear inwards from the outline. Each pixel carries the background's colour as it was there,
    // following a gradient or a soft shadow slowly, but never far from the outline's colours.
    let mut gone = px.clear.clone();
    let already = gone.iter().filter(|g| **g).count();
    let mut queue: Vec<(usize, Rgb)> = Vec::new();
    for (i, _) in outline {
        let c = px.color(i);
        let Some(g) = gone.get_mut(i) else { continue };
        if px.clear.get(i) == Some(&true) || (!*g && off(c) <= tolerance) {
            *g = true;
            queue.push((i, c));
        }
    }
    while let Some((i, here)) = queue.pop() {
        for j in px.beside(i) {
            let Some(g) = gone.get_mut(j).filter(|g| !**g) else { continue };
            let c = px.color(j);
            let from = off(c);
            if from <= tolerance || (distance(here, c) <= tolerance * 0.5 && from <= tolerance * 2.0) {
                *g = true;
                let next = [0, 1, 2].map(|k| here[k] + (c[k] - here[k]) * 0.1);
                queue.push((j, next));
            }
        }
    }
    if holes {
        for (i, g) in gone.iter_mut().enumerate() {
            *g |= off(px.color(i)) <= tolerance;
        }
    }
    let removed = gone.iter().filter(|g| **g).count() - already;
    if removed == 0 {
        return Err("has no plain background to remove");
    }
    // A subject of a few stray pixels is none.
    if (gone.len() - removed - already) * 1000 < gone.len() {
        return Err("has a subject too close in colour to its background: try a lower tolerance");
    }
    Ok((soften(pix, &px, &gone), tidy(&px, &gone, |c| off(c) >= 3.0 * tolerance)))
}

/// Whether the cut that clears the pixels `gone` follows something's outline. In a photo whose
/// background only looked plain it wanders: the edge is long, and much of it runs where the colours
/// drift instead of changing (`apart`: a colour is clearly not the background's).
fn tidy(px: &Pixels, gone: &[bool], apart: impl Fn(Rgb) -> bool) -> bool {
    let is_gone = |i: usize| gone.get(i).copied().unwrap_or(false);
    let edge: Vec<usize> = (0..gone.len()).filter(|i| !is_gone(*i) && px.beside(*i).any(is_gone)).collect();
    if (edge.len() as f64) < 6.0 * (gone.len() as f64).sqrt() {
        return true;
    }
    let weak = edge.iter().filter(|i| !px.around(**i).any(|j| apart(px.color(j)))).count();
    weak * 10 <= edge.len() * 3
}

/// `pix` without the pixels `gone`, the two next to them as clear as the background shows through
/// them, with its colour taken out, so no rim of it is left around the subject.
fn soften(pix: &Pixmap, px: &Pixels, gone: &[bool]) -> Pixmap {
    let is_gone = |i: usize| gone.get(i).copied().unwrap_or(false);
    let mut edge = vec![false; gone.len()];
    let mut ring: Vec<usize> = (0..gone.len()).filter(|i| !is_gone(*i) && px.beside(*i).any(is_gone)).collect();
    for last in [false, true] {
        for i in &ring {
            if let Some(e) = edge.get_mut(*i) {
                *e = true;
            }
        }
        if !last {
            let next = ring.iter().flat_map(|i| px.beside(*i)).filter(|i| !is_gone(*i) && edge.get(*i) == Some(&false));
            ring = next.collect();
        }
    }
    let mut out = pix.clone();
    for (i, p) in out.data_mut().chunks_exact_mut(4).enumerate() {
        if is_gone(i) {
            p.fill(0);
            continue;
        }
        if edge.get(i) != Some(&true) {
            continue;
        }
        let c = px.color(i);
        // Only what was drawn as background tells its colour; a part already clear has none.
        let Some(back) = mean(px.around(i).filter(|j| is_gone(*j) && px.clear.get(*j) == Some(&false)).map(|j| px.color(j))) else { continue };
        let kept = || px.around(i).filter(|j| !is_gone(*j));
        // The subject's colour: past the edge, or in a line too thin to have an inside, its pixel
        // least like the background.
        let inside = mean(kept().filter(|j| edge.get(*j) == Some(&false)).map(|j| px.color(j)));
        let Some(front) = inside.or_else(|| kept().map(|j| px.color(j)).max_by(|a, b| distance(*a, back).total_cmp(&distance(*b, back)))) else {
            continue;
        };
        let d = [0, 1, 2].map(|k| front[k] - back[k]);
        let len = d.iter().map(|v| v * v).sum::<f32>();
        if len < 1.0 {
            continue;
        }
        let cover = ((0..3).map(|k| (c[k] - back[k]) * d[k]).sum::<f32>() / len).clamp(0.0, 1.0);
        // A colour off the line between the two is a detail of the subject, not a blend.
        let blend = [0, 1, 2].map(|k| back[k] + d[k] * cover);
        if cover >= 0.98 || distance(blend, c) > 0.1 {
            continue;
        }
        // The pixels are premultiplied: what is left of each channel is the subject's part of it.
        let [r, g, b, a] = p else { continue };
        let whole = f32::from(*a);
        let alpha = (whole * cover).round();
        for (k, v) in [r, g, b].into_iter().enumerate() {
            *v = ((c[k] - back[k] * (1.0 - cover)) * whole / 255.0).round().clamp(0.0, alpha) as u8;
        }
        *a = alpha as u8;
    }
    out
}
