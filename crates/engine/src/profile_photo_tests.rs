//! `account.setPhoto`: a picture of any shape becomes the middle square at 128 × 128; bytes that
//! aren't an image are refused and leave the picture as it was; `clear` takes it away.

use base64::Engine as _;
use serde_json::json;

use crate::Session;
use crate::sharing::account::PHOTO_SIDE;

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// A wide PNG: red on the left third, blue in the middle, green on the right.
fn wide_png() -> Vec<u8> {
    let img = image::RgbaImage::from_fn(300, 100, |x, _| match x {
        0..100 => image::Rgba([255, 0, 0, 255]),
        100..200 => image::Rgba([0, 0, 255, 255]),
        _ => image::Rgba([0, 255, 0, 255]),
    });
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

#[test]
fn a_picture_becomes_its_middle_square_and_clear_takes_it_away() {
    let mut s = Session::empty();
    let r = s.execute("account.setPhoto", &json!({"data": b64(&wide_png())})).unwrap();
    assert_eq!(r["photo"], true);
    let png = base64::engine::general_purpose::STANDARD.decode(&s.prefs.profile_photo).unwrap();
    let kept = image::load_from_memory(&png).unwrap().to_rgba8();
    assert_eq!((kept.width(), kept.height()), (PHOTO_SIDE, PHOTO_SIDE), "square");
    let middle = kept.get_pixel(PHOTO_SIDE / 2, PHOTO_SIDE / 2);
    assert!(middle[2] > 200 && middle[0] < 50, "the middle of the picture, not its left edge: {middle:?}");

    let before = s.prefs.profile_photo.clone();
    assert!(s.execute("account.setPhoto", &json!({"data": b64(b"not a picture")})).is_err());
    assert_eq!(s.prefs.profile_photo, before, "a refused file leaves the picture");

    s.execute("account.setPhoto", &json!({"clear": true})).unwrap();
    assert!(s.prefs.profile_photo.is_empty());
}
