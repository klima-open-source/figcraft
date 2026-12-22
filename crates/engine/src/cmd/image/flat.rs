//! Flat artwork for Remove background: a logo or lettering in a few plain colours (its inks) over
//! one plain colour. Each pixel is taken apart into how much ink and how much background it
//! shows, so letters too thin to have an inside, and the gaps they enclose, come out clean.

use std::collections::BTreeMap;

use figcraft_render::Pixmap;

use super::background::{Rgb, distance, mean};

/// The most inks artwork has; past it, it is a picture.
const MAX_INKS: usize = 7;
/// Colours up to this far from the background's are the background (compression noise).
const NOISE: f32 = 0.06;
/// The share of the evenly coloured pixels that must be exactly an ink. Measured: logos, badly
/// compressed ones too, reach 1; products, whose surfaces are shaded, stay under 0.975.
const MIN_EXACT: f64 = 0.98;
/// The share of the pixels that must be a mix of the background and one ink.
const MIN_MIXED: f64 = 0.85;

/// How a pixel is made: `cover` (0..1) of ink `ink` over the background, `off` by this much.
#[derive(Clone, Copy)]
struct Mix {
    ink: Rgb,
    cover: f32,
    off: f32,
}

struct Art {
    w: usize,
    h: usize,
    rgb: Vec<Rgb>,
    back: Rgb,
}

impl Art {
    /// The most pixel `i` differs from one touching it.
    fn unevenness(&self, i: usize) -> f32 {
        let (x, y) = (i % self.w, i / self.w);
        let c = self.rgb[i];
        let rows = y.saturating_sub(1)..=(y + 1).min(self.h - 1);
        rows.flat_map(|y| (x.saturating_sub(1)..=(x + 1).min(self.w - 1)).map(move |x| y * self.w + x))
            .map(|j| distance(c, self.rgb[j]))
            .fold(0.0, f32::max)
    }

    /// Whether pixel `i` is inside an area of one colour clearly apart from the background.
    fn solid(&self, i: usize) -> bool {
        distance(self.rgb[i], self.back) > 0.12 && self.unevenness(i) < 0.05
    }

    /// The mix of the background and one of `inks` nearest to `c`.
    fn mix(&self, c: Rgb, inks: &[Rgb]) -> Mix {
        let mut best = Mix { ink: c, cover: 1.0, off: f32::MAX };
        for &ink in inks {
            let to = [0, 1, 2].map(|k| ink[k] - self.back[k]);
            let len = to.iter().map(|v| v * v).sum::<f32>().max(1.0);
            let cover = ((0..3).map(|k| (c[k] - self.back[k]) * to[k]).sum::<f32>() / len).clamp(0.0, 1.0);
            let off = distance(c, [0, 1, 2].map(|k| self.back[k] + to[k] * cover));
            // About as near: the ink that covers more of the artwork, which comes first.
            if off < best.off - 0.01 {
                best = Mix { ink, cover, off };
            }
        }
        best
    }

    /// The colours of the solid areas, the largest first; more than [`MAX_INKS`] for a picture.
    fn solid_inks(&self) -> Vec<Rgb> {
        let mut bins: BTreeMap<[u8; 3], (f32, Rgb)> = BTreeMap::new();
        for i in (0..self.rgb.len()).filter(|i| self.solid(*i)) {
            let c = self.rgb[i];
            let bin = bins.entry(c.map(|v| (v / 12.0) as u8)).or_insert((0.0, [0.0; 3]));
            bin.0 += 1.0;
            bin.1 = [0, 1, 2].map(|k| bin.1[k] + c[k]);
        }
        let mut bins: Vec<(f32, Rgb)> = bins.into_values().map(|(n, sum)| (n, sum.map(|v| v / n))).collect();
        bins.sort_by(|a, b| b.0.total_cmp(&a.0));
        let all = bins.iter().map(|b| b.0).sum::<f32>();
        let mut inks = Vec::new();
        if all < 20.0 {
            return inks;
        }
        while let Some(&(_, ink)) = bins.first() {
            let share = bins.iter().filter(|b| distance(b.1, ink) <= 0.05).map(|b| b.0).sum::<f32>();
            if share > 0.02 * all {
                inks.push(ink);
            }
            bins.retain(|b| distance(b.1, ink) > 0.05);
            if inks.len() > MAX_INKS || bins.iter().map(|b| b.0).sum::<f32>() <= 0.02 * all {
                break;
            }
        }
        inks
    }

    /// The mean of the `share` of `pixels` farthest from the background: what a blend with it
    /// leans to.
    fn farthest(&self, mut pixels: Vec<Rgb>, share: f64) -> Option<Rgb> {
        pixels.sort_by(|a, b| distance(*b, self.back).total_cmp(&distance(*a, self.back)));
        let n = (pixels.len() as f64 * share).ceil() as usize;
        mean(pixels.into_iter().take(n))
    }
}

/// `pix` with its background clear if it is flat artwork, gaps the artwork encloses included.
pub fn cut_out(pix: &Pixmap) -> Option<Pixmap> {
    if pix.pixels().iter().any(|p| p.alpha() < 255) {
        return None;
    }
    let rgb: Vec<Rgb> = pix.pixels().iter().map(|p| [p.red(), p.green(), p.blue()].map(f32::from)).collect();
    let (w, h) = (pix.width() as usize, pix.height() as usize);
    let across = (0..w).flat_map(|x| [x, (h - 1) * w + x]);
    let outline: Vec<Rgb> = across.chain((0..h).flat_map(|y| [y * w, y * w + w - 1])).map(|i| rgb[i]).collect();
    let back = [0, 1, 2].map(|k| {
        let mut v: Vec<f32> = outline.iter().map(|c| c[k]).collect();
        v.sort_by(f32::total_cmp);
        v[v.len() / 2]
    });
    if outline.iter().filter(|c| distance(**c, back) <= 0.04).count() * 20 < outline.len() * 19 {
        return None;
    }
    let art = Art { w, h, rgb, back };
    let shown: Vec<usize> = (0..art.rgb.len()).filter(|i| distance(art.rgb[*i], back) > NOISE).collect();
    if shown.is_empty() {
        return None;
    }

    let mut inks = art.solid_inks();
    if inks.is_empty() {
        // Lettering too thin to have solid areas.
        inks.push(art.farthest(shown.iter().map(|i| art.rgb[*i]).collect(), 0.03)?);
    }
    // Inks that only thin parts have: what no mix of the others gives.
    for _ in 0..3 {
        if inks.len() > MAX_INKS {
            return None;
        }
        let left = shown.iter().map(|i| art.rgb[*i]).filter(|c| distance(*c, back) > 0.25 && art.mix(*c, &inks).off > 0.06);
        let left: Vec<Rgb> = left.collect();
        if left.len() < 12 || left.len() * 100 < shown.len() {
            break;
        }
        inks.push(art.farthest(left, 0.1)?);
    }

    let (mut even, mut exact) = (0usize, 0usize);
    for (i, c) in art.rgb.iter().enumerate() {
        if distance(*c, back) > 0.045 && art.unevenness(i) < 0.015 {
            even += 1;
            exact += usize::from(inks.iter().any(|ink| distance(*ink, *c) <= 0.035));
        }
    }
    let mixed = shown.iter().filter(|i| art.mix(art.rgb[**i], &inks).off <= 0.1).count();
    // A few even pixels are chance.
    let shaded = even * 100 > shown.len() * 8 && (exact as f64) < MIN_EXACT * even as f64;
    if inks.len() > MAX_INKS || shaded || (mixed as f64) < MIN_MIXED * shown.len() as f64 {
        return None;
    }

    let mut out = Pixmap::new(pix.width(), pix.height())?;
    let data = out.data_mut();
    for i in shown {
        let c = art.rgb[i];
        let mix = art.mix(c, &inks);
        // Solid areas, and what is no mix at all (where two inks meet), stay as they are. The ends
        // of the range take up compression noise.
        let (color, alpha) = if mix.off > 0.15 || art.solid(i) { (c, 1.0) } else { (mix.ink, ((mix.cover - 0.06) / 0.88).clamp(0.0, 1.0)) };
        if let Some([r, g, b, a]) = data.get_mut(i * 4..i * 4 + 4) {
            let whole = (alpha * 255.0).round();
            for (v, c) in [r, g, b].into_iter().zip(color) {
                *v = (c * whole / 255.0).round().clamp(0.0, whole) as u8;
            }
            *a = whole as u8;
        }
    }
    Some(out)
}
