//! The red frame a card's or a look's picture shows around what is about to be acted on.
use image::{Rgba, RgbaImage};

pub(crate) const RED: [u8; 4] = [230, 30, 30, 255];

pub(crate) fn png(img: &RgbaImage) -> Vec<u8> {
    let mut out = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .expect("a PNG in memory");
    out
}

/// A 2 px red frame at (x, y, width, height).
pub(crate) fn outline(img: &mut RgbaImage, (x, y, w, h): (u32, u32, u32, u32)) {
    let (iw, ih) = img.dimensions();
    for px in x..(x + w).min(iw) {
        for py in y..(y + h).min(ih) {
            if px < x + 2 || py < y + 2 || px + 2 >= x + w || py + 2 >= y + h {
                img.put_pixel(px, py, Rgba(RED));
            }
        }
    }
}
