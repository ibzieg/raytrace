//! Rendered images and how they map to display values.

use std::path::Path;

use anyhow::Result;
use glam::DVec3;

/// Linear RGB, rows stored top to bottom.
#[derive(Clone, Debug)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    /// Premultiplied by `alpha` when there is one.
    pub pixels: Vec<DVec3>,
    /// Coverage per pixel, for renders with a transparent background.
    pub alpha: Option<Vec<f64>>,
}

impl Image {
    /// 8-bit output with the original's mapping: clamp to [0, 1], no gamma.
    pub fn to_rgb8(&self) -> image::RgbImage {
        self.to_rgb8_with(Display::default())
    }

    pub fn to_rgb8_with(&self, display: Display) -> image::RgbImage {
        image::RgbImage::from_fn(self.width, self.height, |x, y| {
            image::Rgb(display.map(self.pixels[(y * self.width + x) as usize]))
        })
    }

    pub fn save_png(&self, path: &Path) -> Result<()> {
        self.save_png_with(path, Display::default())
    }

    /// 8-bit RGBA with straight (not premultiplied) alpha, as image editors
    /// and JUCE expect. Opaque images get alpha 255 everywhere.
    pub fn to_rgba8_with(&self, display: Display) -> image::RgbaImage {
        image::RgbaImage::from_fn(self.width, self.height, |x, y| {
            let i = (y * self.width + x) as usize;
            let a = self.alpha.as_ref().map_or(1.0, |alpha| alpha[i]);
            if a <= 0.0 {
                return image::Rgba([0; 4]);
            }
            let [r, g, b] = display.map(self.pixels[i] / a);
            image::Rgba([r, g, b, (a.clamp(0.0, 1.0) * 255.0).round() as u8])
        })
    }

    /// Writes RGBA when the image has coverage, RGB otherwise.
    pub fn save_png_with(&self, path: &Path, display: Display) -> Result<()> {
        match self.alpha {
            Some(_) => self.to_rgba8_with(display).save(path)?,
            None => self.to_rgb8_with(display).save(path)?,
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgba_unpremultiplies_partial_coverage() {
        let image = Image {
            width: 3,
            height: 1,
            pixels: vec![DVec3::ZERO, DVec3::splat(0.25), DVec3::splat(0.5)],
            alpha: Some(vec![0.0, 0.5, 1.0]),
        };
        let rgba = image.to_rgba8_with(Display::default());
        assert_eq!(rgba.get_pixel(0, 0).0, [0, 0, 0, 0]);
        assert_eq!(rgba.get_pixel(1, 0).0, [128, 128, 128, 128]);
        assert_eq!(rgba.get_pixel(2, 0).0, [128, 128, 128, 255]);
    }

    #[test]
    fn srgb_round_trips_palette_hex() {
        let display = Display { srgb: true, ..Display::default() };
        // sliderTrackEmpty, #1B2122
        let linear = DVec3::from_array([0x1B, 0x21, 0x22].map(|v| srgb_to_linear(v as f64 / 255.0)));
        assert_eq!(display.map(linear), [0x1B, 0x21, 0x22]);
    }
}

/// Maps linear radiance to 8-bit display values.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Display {
    /// Exposure in stops: values are scaled by 2^exposure.
    pub exposure: f64,
    /// 1.0 reproduces the original renderer's look; 2.2 approximates sRGB.
    pub gamma: f64,
    /// Use the exact sRGB curve instead of `gamma`, so colors given as
    /// linear sRGB come out as their hex values.
    pub srgb: bool,
}

impl Default for Display {
    fn default() -> Self {
        Self { exposure: 0.0, gamma: 1.0, srgb: false }
    }
}

impl Display {
    pub fn map(&self, c: DVec3) -> [u8; 3] {
        let c = (c * self.exposure.exp2()).clamp(DVec3::ZERO, DVec3::ONE);
        let c = if self.srgb {
            DVec3::from_array(c.to_array().map(linear_to_srgb))
        } else if self.gamma == 1.0 {
            c
        } else {
            c.powf(1.0 / self.gamma)
        };
        (c * 255.0).round().to_array().map(|v| v as u8)
    }
}

/// The sRGB transfer function, for a value in [0, 1].
pub fn linear_to_srgb(v: f64) -> f64 {
    if v <= 0.0031308 { 12.92 * v } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

/// Inverse of [`linear_to_srgb`].
pub fn srgb_to_linear(v: f64) -> f64 {
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}
