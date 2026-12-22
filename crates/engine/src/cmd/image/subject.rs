//! Finding an image's subject over any background, for Remove background: a small neural network
//! that runs on this computer ([U²-Net], its light version, bundled) marks the subject in a
//! 320-pixel copy, and the mark is then fitted to the image's own edges.
//!
//! [U²-Net]: https://github.com/xuebinqin/U-2-Net

use std::sync::OnceLock;

use figcraft_render::Pixmap;
use image::imageops::{FilterType, resize};
use image::{ImageBuffer, Luma, Rgb, RgbImage};
use rten::Model;
use rten_tensor::NdTensor;
use rten_tensor::prelude::*;

/// The network's input, square.
const SIDE: usize = 320;
/// The longest side the mark is fitted to edges at; past it the fit is stretched.
const FIT_SIDE: u32 = 1024;
/// The most pixels the network may be unsure of, as a share of those it is sure are the subject:
/// past it (measured on photos) the cut has pieces missing.
const MAX_DOUBT: f32 = 0.65;

type Map = ImageBuffer<Luma<f32>, Vec<f32>>;

fn model() -> Option<&'static Model> {
    static M: OnceLock<Option<Model>> = OnceLock::new();
    M.get_or_init(|| Model::load_static_slice(include_bytes!("../../../../../assets/models/u2netp.onnx")).ok()).as_ref()
}

/// How much of each pixel of an image is its subject, with the colours on each side of its edge.
pub struct Subject {
    /// 0 (background) to 1, at the fitted size, as are the colours.
    alpha: Map,
    front: ImageBuffer<Rgb<f32>, Vec<f32>>,
    back: ImageBuffer<Rgb<f32>, Vec<f32>>,
}

impl Subject {
    /// The subject of `pix`, or why there is none.
    pub fn find(pix: &Pixmap) -> Result<Self, &'static str> {
        let (w, h) = (pix.width(), pix.height());
        // Clear parts read as white, as most pictures with some are drawn over.
        let rgb: Vec<u8> = pix.data().chunks_exact(4).flat_map(|p| [0, 1, 2].map(|k| p[k].saturating_add(255 - p[3]))).collect();
        let full = RgbImage::from_raw(w, h, rgb).ok_or("has an image that can't be read")?;
        let long = w.max(h);
        let fit = |v: u32| if long > FIT_SIDE { (u64::from(v) * u64::from(FIT_SIDE) / u64::from(long)).max(1) as u32 } else { v };
        let small = resize(&full, fit(w), fit(h), FilterType::Triangle);
        let mark = mark(&small).ok_or("couldn't be examined")?;
        let count = |from: f32, to: f32| mark.iter().filter(|a| **a > from && **a <= to).count() as f32;
        let (sure, unsure) = (count(0.8, 1.0), count(0.2, 0.8));
        if sure < 0.005 * mark.len() as f32 || unsure > MAX_DOUBT * sure {
            return Err("has no subject that stands out clearly from its background");
        }
        let alpha = fit_to_edges(&small, &resize(&mark, small.width(), small.height(), FilterType::Triangle));
        if alpha.iter().sum::<f32>() > 0.98 * alpha.len() as f32 {
            return Err("has no background around its subject");
        }
        let radius = (small.width().max(small.height()) / 64).max(2) as usize;
        let front = spread(&small, &alpha, radius, |a| a * a);
        let back = spread(&small, &alpha, radius, |a| (1.0 - a) * (1.0 - a));
        Ok(Self { alpha, front, back })
    }

    /// The share of the image that is surely subject and `cut` (the same image, cut out some other
    /// way) made clear.
    pub fn lost_in(&self, cut: &Pixmap) -> f64 {
        let (w, h) = self.alpha.dimensions();
        let at = |v: u32, of: u32, to: u32| (u64::from(v) * u64::from(to) / u64::from(of.max(1))) as u32;
        let lost = self
            .alpha
            .enumerate_pixels()
            .filter(|(x, y, a)| a.0[0] > 0.95 && cut.pixel(at(*x, w, cut.width()), at(*y, h, cut.height())).is_some_and(|p| p.alpha() < 128));
        lost.count() as f64 / f64::from(w * h).max(1.0)
    }

    /// `pix` with everything but the subject clear, the background's colour taken out of its edge.
    pub fn cut_out(&self, pix: &Pixmap) -> Pixmap {
        let mut out = pix.clone();
        let w = pix.width() as usize;
        let scale = |to: u32, of: u32| to as f32 / of.max(1) as f32;
        let (sx, sy) = (scale(self.alpha.width(), pix.width()), scale(self.alpha.height(), pix.height()));
        for (i, p) in out.data_mut().chunks_exact_mut(4).enumerate() {
            let at = ((i % w) as f32 * sx + 0.5 * sx - 0.5, (i / w) as f32 * sy + 0.5 * sy - 0.5);
            let [a] = sample(&self.alpha, at);
            if a >= 0.996 {
                continue;
            }
            if a <= 0.004 {
                p.fill(0);
                continue;
            }
            let (front, back): ([f32; 3], [f32; 3]) = (sample(&self.front, at), sample(&self.back, at));
            let whole = f32::from(p[3]);
            let alpha = (whole * a).round();
            for k in 0..3 {
                let c = f32::from(p[k]) * 255.0 / whole.max(1.0);
                // The colour that, blended over the background by `a`, gives what the image shows.
                let own = (front[k] + a * (c - a * front[k] - (1.0 - a) * back[k])).clamp(0.0, 255.0);
                p[k] = (own * alpha / 255.0).round() as u8;
            }
            p[3] = alpha as u8;
        }
        out
    }
}

/// Where the network sees the subject in `image`, 0..1, in a [`SIDE`]-pixel square.
fn mark(image: &RgbImage) -> Option<Map> {
    let model = model()?;
    let square = resize(image, SIDE as u32, SIDE as u32, FilterType::Triangle);
    // Scaled and centred as the network was trained.
    let (mean, spread) = ([0.485, 0.456, 0.406], [0.229, 0.224, 0.225]);
    let top = f32::from(square.iter().copied().max()?.max(1));
    let mut input = NdTensor::<f32, 4>::zeros([1, 3, SIDE, SIDE]);
    for (x, y, p) in square.enumerate_pixels() {
        for k in 0..3 {
            input[[0, k, y as usize, x as usize]] = (f32::from(p.0[k]) / top - mean[k]) / spread[k];
        }
    }
    let out = model.run(vec![(*model.input_ids().first()?, input.view().into())], &[*model.output_ids().first()?], None).ok()?;
    let out: NdTensor<f32, 4> = out.into_iter().next()?.try_into().ok()?;
    let values: Vec<f32> = out.iter().map(|v| if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 }).collect();
    Map::from_raw(SIDE as u32, SIDE as u32, values)
}

/// `mark` with its soft edge moved onto the edges of `image` (a guided filter: near each pixel the
/// result follows the image's lightness as closely as the mark allows).
fn fit_to_edges(image: &RgbImage, mark: &Map) -> Map {
    let (w, h) = (image.width() as usize, image.height() as usize);
    let light: Vec<f32> =
        image.pixels().map(|p| (0.299 * f32::from(p.0[0]) + 0.587 * f32::from(p.0[1]) + 0.114 * f32::from(p.0[2])) / 255.0).collect();
    let mark: &[f32] = mark.as_raw();
    let radius = (w.max(h) / 128).max(1);
    let near = |v: Vec<f32>| blur(&v, w, h, radius);
    let product = |a: &[f32], b: &[f32]| -> Vec<f32> { a.iter().zip(b).map(|(a, b)| a * b).collect() };
    let (light_mean, mark_mean) = (near(light.clone()), near(mark.to_vec()));
    let (both, squares) = (near(product(&light, mark)), near(product(&light, &light)));
    let slope: Vec<f32> =
        (0..w * h).map(|i| (both[i] - light_mean[i] * mark_mean[i]) / ((squares[i] - light_mean[i] * light_mean[i]).max(0.0) + 1e-3)).collect();
    let base: Vec<f32> = (0..w * h).map(|i| mark_mean[i] - slope[i] * light_mean[i]).collect();
    let (slope, base) = (near(slope), near(base));
    let fitted = (0..w * h).map(|i| {
        // The faint haze the network leaves on both sides goes.
        let v = ((slope[i] * light[i] + base[i] - 0.15) / 0.7).clamp(0.0, 1.0);
        v * v * (3.0 - 2.0 * v)
    });
    Map::from_vec(w as u32, h as u32, fitted.collect()).unwrap_or_else(|| Map::new(w as u32, h as u32))
}

/// The colour of `image` around each pixel, counting each neighbour by `weight` of its alpha.
fn spread(image: &RgbImage, alpha: &Map, radius: usize, weight: impl Fn(f32) -> f32) -> ImageBuffer<Rgb<f32>, Vec<f32>> {
    let (w, h) = (image.width() as usize, image.height() as usize);
    // A trace of every pixel keeps places with none of the wanted ones at the image's own colour.
    let weights: Vec<f32> = alpha.iter().map(|a| weight(*a) + 1e-4).collect();
    let total = blur(&weights, w, h, radius);
    let channels = [0, 1, 2].map(|k| {
        let v: Vec<f32> = image.pixels().zip(&weights).map(|(p, w)| f32::from(p.0[k]) * w).collect();
        blur(&v, w, h, radius)
    });
    ImageBuffer::from_fn(w as u32, h as u32, |x, y| {
        let i = y as usize * w + x as usize;
        Rgb([0, 1, 2].map(|k| channels[k][i] / total[i].max(1e-6)))
    })
}

/// The mean of the values up to `r` away across and down, of those inside the `w` × `h` map.
fn blur(v: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    let line = |get: &dyn Fn(usize) -> f32, n: usize, put: &mut dyn FnMut(usize, f32)| {
        let mut sum: f64 = (0..r.min(n)).map(|i| f64::from(get(i))).sum();
        for i in 0..n {
            if i + r < n {
                sum += f64::from(get(i + r));
            }
            if i > r {
                sum -= f64::from(get(i - r - 1));
            }
            put(i, (sum / ((i + r).min(n - 1) - i.saturating_sub(r) + 1) as f64) as f32);
        }
    };
    let (mut across, mut out) = (vec![0.0; w * h], vec![0.0; w * h]);
    for y in 0..h {
        line(&|x| v[y * w + x], w, &mut |x, m| across[y * w + x] = m);
    }
    for x in 0..w {
        line(&|y| across[y * w + x], h, &mut |y, m| out[y * w + x] = m);
    }
    out
}

/// `map` between its pixels at (x, y), held at its borders.
fn sample<P: image::Pixel<Subpixel = f32>, const N: usize>(map: &ImageBuffer<P, Vec<f32>>, (x, y): (f32, f32)) -> [f32; N] {
    let (x, y) = (x.clamp(0.0, (map.width() - 1) as f32), y.clamp(0.0, (map.height() - 1) as f32));
    let (x0, y0) = (x as u32, y as u32);
    let (x1, y1) = ((x0 + 1).min(map.width() - 1), (y0 + 1).min(map.height() - 1));
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let at = |x, y| map.get_pixel(x, y).channels();
    let (a, b, c, d) = (at(x0, y0), at(x1, y0), at(x0, y1), at(x1, y1));
    std::array::from_fn(|k| (a[k] * (1.0 - fx) + b[k] * fx) * (1.0 - fy) + (c[k] * (1.0 - fx) + d[k] * fx) * fy)
}
