//! `image.removeBackground` (Object ▸ Remove background, the right-click menu): the plain
//! background around an image's subject turns clear, with no rim of it left, as one undo step; what
//! the subject encloses stays unless asked for; over a busy background the subject is found, and an
//! image without one is refused.

use base64::Engine as _;
use figcraft_color::{ColorProfile, ImageFilters, PaintKind};
use figcraft_doc::NodeId;
use serde_json::{Value, json};

use crate::Session;
use crate::params::id_of;

const SIDE: u32 = 80;

fn ex(s: &mut Session, cmd: &str, p: Value) -> Value {
    s.execute(cmd, &p).unwrap_or_else(|e| panic!("{cmd}: {e}"))
}

fn place(s: &mut Session, pixel: impl Fn(u32, u32) -> [u8; 3]) -> NodeId {
    let image = image::RgbImage::from_fn(SIDE, SIDE, |x, y| image::Rgb(pixel(x, y)));
    let mut bytes = std::io::Cursor::new(Vec::new());
    image.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
    let data = base64::engine::general_purpose::STANDARD.encode(bytes.into_inner());
    id_of(&ex(s, "file.import", json!({"data": data, "name": "art.png", "x": 0, "y": 0}))["id"]).unwrap()
}

/// A red ring, its edges blended, over a background shading from white to light grey.
fn ring(x: u32, y: u32) -> [u8; 3] {
    let r = (f64::from(x) - 40.0).hypot(f64::from(y) - 40.0);
    let cover = (25.5 - r).clamp(0.0, 1.0) * (r - 9.5).clamp(0.0, 1.0);
    let back = 255.0 - f64::from(y) * 0.5;
    [220.0, 20.0, 30.0].map(|c| (c * cover + back * (1.0 - cover)).round() as u8)
}

/// Not premultiplied.
fn pixel(s: &Session, id: NodeId, x: u32, y: u32) -> [u8; 4] {
    let doc = s.doc().unwrap();
    let PaintKind::Image(img) = &doc.node(id).unwrap().fills[0].kind else { panic!("an image fill") };
    let pix = figcraft_render::images::get(&img.image, doc.images.get(&img.image), &ImageFilters::NONE, ColorProfile::Srgb).unwrap();
    let c = pix.pixel(x, y).unwrap().demultiply();
    [c.red(), c.green(), c.blue(), c.alpha()]
}

#[test]
fn a_plain_background_turns_clear_and_leaves_no_rim() {
    let mut s = Session::new();
    let id = place(&mut s, ring);
    let steps = s.ds().unwrap().history.undo.len();
    ex(&mut s, "image.removeBackground", json!({"ids": [id]}));
    for (x, y) in [(0, 0), (79, 79), (40, 5), (40, 75)] {
        assert_eq!(pixel(&s, id, x, y)[3], 0, "background at {x}, {y}");
    }
    assert_eq!(pixel(&s, id, 40, 22), [220, 20, 30, 255], "the subject is untouched");
    assert_eq!(pixel(&s, id, 40, 40)[3], 255, "what the subject encloses stays");
    let mut soft = 0;
    for (x, y) in (0..SIDE).flat_map(|y| (0..SIDE).map(move |x| (x, y))) {
        let [_, g, _, a] = pixel(&s, id, x, y);
        let outer = (f64::from(x) - 40.0).hypot(f64::from(y) - 40.0) > 18.0;
        if outer && a > 40 {
            assert!(g < 90, "a pale rim at {x}, {y}: green {g}, alpha {a}");
        }
        soft += u32::from(outer && a > 0 && a < 255);
    }
    assert!(soft > 0, "the edge stays smooth");
    assert_eq!(s.ds().unwrap().history.undo.len(), steps + 1, "one undo step");
    ex(&mut s, "edit.undo", json!({}));
    assert_eq!(pixel(&s, id, 0, 0)[3], 255, "undo brings the background back");
}

#[test]
fn holes_clears_what_the_subject_encloses() {
    let mut s = Session::new();
    let id = place(&mut s, ring);
    ex(&mut s, "image.removeBackground", json!({"ids": [id], "holes": true}));
    assert_eq!(pixel(&s, id, 40, 40)[3], 0);
    assert_eq!(pixel(&s, id, 40, 22)[3], 255);
}

#[test]
fn a_subject_the_image_cuts_off_is_kept() {
    let mut s = Session::new();
    let id = place(&mut s, |x, y| if (15..65).contains(&x) && y > 30 { [30, 60, 160] } else { [240, 240, 240] });
    ex(&mut s, "image.removeBackground", json!({"ids": [id]}));
    assert_eq!(pixel(&s, id, 40, 79)[3], 255, "the subject reaches the bottom");
    assert_eq!(pixel(&s, id, 5, 79)[3], 0);
}

#[test]
fn what_it_cannot_cut_out_is_refused_and_changes_nothing() {
    let mut s = Session::new();
    let good = place(&mut s, ring);
    let busy = place(&mut s, |x, y| [(x * 97 + y * 31) as u8, (x * 57 + y * 113) as u8, (x * 23 + y * 71) as u8]);
    let flat = place(&mut s, |_, _| [200, 200, 200]);
    let landscape = place(&mut s, |_, y| if y < 40 { [110, 150, 200] } else { [170, 80, 40] });
    let rect = id_of(&ex(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10}))["id"]).unwrap();
    for p in [
        json!({"ids": [good, busy]}),
        json!({"ids": [landscape]}),
        json!({"ids": [flat]}),
        json!({"ids": [good, rect]}),
        json!({"ids": [good], "tolerance": 2}),
    ] {
        assert!(s.execute("image.removeBackground", &p).is_err(), "{p}");
    }
    assert_eq!(pixel(&s, good, 0, 0)[3], 255, "nothing changed");
    ex(&mut s, "image.removeBackground", json!({"ids": [good]}));
    let again = s.execute("image.removeBackground", &json!({"ids": [good]})).unwrap_err().to_string();
    assert!(again.contains("transparent"), "{again}");
}

/// A busy picture of leaves, more or less.
fn leaves(x: u32, y: u32) -> [u8; 3] {
    let wave = |a: f64, b: f64| ((f64::from(x) * a + f64::from(y) * b).sin() * 35.0) as i32;
    [60 + wave(0.9, 0.4), 110 + wave(0.3, 1.1) + wave(1.3, -0.7), 50 + wave(0.5, 0.8)].map(|v| v.clamp(0, 255) as u8)
}

#[test]
fn a_subject_over_a_busy_background_is_found() {
    let mut s = Session::new();
    let id = place(&mut s, |x, y| if (f64::from(x) - 40.0).hypot(f64::from(y) - 40.0) < 22.0 { [235, 60, 40] } else { leaves(x, y) });
    let r = ex(&mut s, "image.removeBackground", json!({"ids": [id]}));
    assert_eq!(r["changed"][0]["method"], "subject");
    assert!(pixel(&s, id, 40, 40)[3] > 240, "the subject stays");
    for (x, y) in [(2, 2), (77, 2), (2, 77), (77, 77)] {
        assert!(pixel(&s, id, x, y)[3] < 15, "background at {x}, {y}");
    }
}

/// White line work on orange: a ring thinner than two pixels, and a solid bar.
fn logo(x: u32, y: u32) -> [u8; 3] {
    let r = (f64::from(x) - 40.0).hypot(f64::from(y) - 30.0);
    let line = (0.8 - (r - 12.0).abs() + 0.5).clamp(0.0, 1.0);
    let bar = f64::from(u8::from((20..60).contains(&x) && (55..65).contains(&y)));
    let cover = line.max(bar);
    [255.0, 105.0, 0.0].map(|c| (255.0 * cover + c * (1.0 - cover)).round() as u8)
}

#[test]
fn a_logo_loses_its_background_inside_letters_and_around_thin_lines() {
    let mut s = Session::new();
    let id = place(&mut s, logo);
    ex(&mut s, "image.removeBackground", json!({"ids": [id]}));
    assert_eq!(pixel(&s, id, 40, 30)[3], 0, "inside the ring");
    assert_eq!(pixel(&s, id, 2, 2)[3], 0);
    assert_eq!(pixel(&s, id, 40, 60), [255, 255, 255, 255]);
    let mut line = 0;
    for (x, y) in (0..50).flat_map(|y| (0..SIDE).map(move |x| (x, y))) {
        let [_, _, b, a] = pixel(&s, id, x, y);
        // A nearly clear pixel's colour is rounded too far to tell.
        assert!(a < 40 || b > 235, "orange left at {x}, {y}: blue {b}, alpha {a}");
        line += u32::from(a > 200);
    }
    assert!(line > 30, "the thin line is kept");

    let kept = place(&mut s, logo);
    ex(&mut s, "image.removeBackground", json!({"ids": [kept], "holes": false}));
    assert_eq!(pixel(&s, kept, 40, 30)[3], 255, "asked to keep what is enclosed");
}

#[test]
fn a_shaded_product_is_not_taken_for_a_logo() {
    let mut s = Session::new();
    // A pale ball on white: every shade of it is also a mix of its darkest one and the white.
    let id = place(&mut s, |x, y| {
        let r = (f64::from(x) - 40.0).hypot(f64::from(y) - 40.0);
        [if r < 28.0 { (120.0 + (28.0 - r) * 3.0) as u8 } else { 255 }; 3]
    });
    ex(&mut s, "image.removeBackground", json!({"ids": [id]}));
    assert_eq!(pixel(&s, id, 2, 2)[3], 0);
    for x in 18..62 {
        assert_eq!(pixel(&s, id, x, 40)[3], 255, "see-through at {x}");
    }
}
