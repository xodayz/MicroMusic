//! Imagen elegida para una playlist: se recorta al cuadrado y se comprime hasta caber en
//! el límite de Spotify (256 KB, contando que viaja en base64).

use anyhow::{Context, Result};
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, ImageDecoder, ImageReader, RgbImage};
use std::path::Path;

const MAX_BASE64: usize = 250_000;
const EXTENSIONS: [&str; 4] = ["jpg", "jpeg", "png", "webp"];

#[derive(Clone)]
pub struct Picture {
    pub jpeg: Vec<u8>,
    pub preview: egui::ColorImage,
}

/// Abre el selector de archivos de Windows. `None` si se cancela. Bloquea: va en un hilo.
pub fn choose() -> Option<Result<Picture>> {
    let file = rfd::FileDialog::new().set_title("Elige una imagen").add_filter("Imágenes", &EXTENSIONS).pick_file()?;
    Some(load(&file))
}

pub fn load(path: &Path) -> Result<Picture> {
    let msg = "No se pudo abrir esa imagen. Prueba con un JPG, PNG o WebP.";
    let mut decoder = ImageReader::open(path).context(msg)?.with_guessed_format().context(msg)?.into_decoder().context(msg)?;
    // Las fotos del móvil suelen venir giradas con una marca.
    let turn = decoder.orientation().context(msg)?;
    let mut img = DynamicImage::from_decoder(decoder).context(msg)?;
    img.apply_orientation(turn);
    let side = img.width().min(img.height()).clamp(1, 640);
    let img = flatten(&img.resize_to_fill(side, side, FilterType::Triangle));
    let small = image::imageops::resize(&img, 256, 256, FilterType::Triangle);
    Ok(Picture { jpeg: compress(&img)?, preview: egui::ColorImage::from_rgb([256, 256], small.as_raw()) })
}

/// JPG no tiene transparencia: lo transparente queda blanco.
fn flatten(img: &DynamicImage) -> RgbImage {
    let rgba = img.to_rgba8();
    RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let p = rgba.get_pixel(x, y).0;
        let a = p[3] as u32;
        image::Rgb([0, 1, 2].map(|i| ((p[i] as u32 * a + 255 * (255 - a)) / 255) as u8))
    })
}

fn compress(img: &RgbImage) -> Result<Vec<u8>> {
    for side in [640, 480, 300] {
        let small = if side < img.width() { image::imageops::resize(img, side, side, FilterType::Triangle) } else { img.clone() };
        for quality in [90, 80, 65] {
            let mut out = Vec::new();
            JpegEncoder::new_with_quality(&mut out, quality).encode_image(&small)?;
            if out.len().div_ceil(3) * 4 <= MAX_BASE64 {
                return Ok(out);
            }
        }
    }
    anyhow::bail!("Esa imagen pesa demasiado.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worst_case_fits_and_is_square() {
        // Ruido puro: lo que peor se comprime.
        let mut s = 1u32;
        let noise = image::RgbaImage::from_fn(900, 700, |_, _| {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            image::Rgba(s.to_le_bytes())
        });
        let path = std::env::temp_dir().join(format!("micromusic-{}.png", std::process::id()));
        noise.save(&path).unwrap();
        let p = load(&path);
        let _ = std::fs::remove_file(&path);
        let p = p.unwrap();
        assert!(p.jpeg.len().div_ceil(3) * 4 <= MAX_BASE64);
        let back = image::load_from_memory(&p.jpeg).unwrap();
        assert_eq!(back.width(), back.height());
        assert_eq!(p.preview.size, [256, 256]);
    }

    #[test]
    fn transparent_becomes_white_and_junk_is_rejected() {
        let clear = DynamicImage::ImageRgba8(image::RgbaImage::new(2, 2));
        assert_eq!(flatten(&clear).get_pixel(0, 0).0, [255, 255, 255]);
        assert!(load(Path::new("Cargo.toml")).is_err());
    }
}
