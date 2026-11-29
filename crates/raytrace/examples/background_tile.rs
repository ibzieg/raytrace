//! Generates a seamless background tile for plugin UIs: a fine surface
//! texture lit like the controls, written as a low-contrast overlay so it
//! works over any panel colour.
//!
//! ```sh
//! cargo run -p raytrace --example background_tile -- renders/machined
//! ```
//!
//! The surface is a periodic height field, shaded directly (Lambert and
//! Blinn-Phong) with the controls' key light direction rather than ray
//! traced: a mesh fine enough for sub-pixel grain over a whole tile would
//! run to millions of triangles, and a periodic function tiles exactly.
//!
//! The output is `background-tile@2x.png`: `size` × `size` canvas pixels at
//! 2x. Each pixel is white or black with alpha for how much lighter or
//! darker than average the surface is there, so drawing it over a flat
//! colour lightens and darkens that colour by at most `contrast`.
//!
//! Styles:
//! - `brushed`: long horizontal streaks, like the knobs' machined metal
//! - `powder` (the default): an even, fine grain, like powder-coated metal
//! - `perforated`: powder coat with a regular grid of small dimples

use std::path::PathBuf;

use raytrace::meshgen::{number, parse_options};
use raytrace::render::linear_to_srgb;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Style {
    Brushed,
    Powder,
    Perforated,
}

#[derive(Clone, Debug)]
struct Params {
    name: String,
    style: Style,
    /// Tile size in canvas pixels; the PNG is twice this.
    size: usize,
    /// The most a pixel lightens or darkens what's under it (alpha).
    contrast: f64,
    seed: u64,
    /// Dimple spacing for `perforated`, in canvas pixels; must divide `size`.
    pitch: usize,
}

impl Default for Params {
    fn default() -> Self {
        Self { name: "background-tile".into(), style: Style::Powder, size: 256, contrast: 0.06, seed: 1, pitch: 8 }
    }
}

impl Params {
    fn parse(args: impl Iterator<Item = String>) -> Result<(PathBuf, Self), String> {
        let mut p = Self::default();
        let dir = parse_options(args, |key, value| p.set(key, value))?;
        if p.size % p.pitch != 0 {
            return Err("--pitch must divide --size so the dimples tile".into());
        }
        Ok((dir, p))
    }

    fn set(&mut self, key: &str, value: &str) -> Result<(), String> {
        let num = || number(key, value);
        match key {
            "name" => self.name = value.to_string(),
            "style" => {
                self.style = match value {
                    "brushed" => Style::Brushed,
                    "powder" => Style::Powder,
                    "perforated" => Style::Perforated,
                    _ => return Err(format!("unknown --style {value}")),
                }
            }
            "size" => self.size = num()? as usize,
            "contrast" => self.contrast = num()?,
            "seed" => self.seed = num()? as u64,
            "pitch" => self.pitch = num()? as usize,
            _ => return Err(format!("unknown option --{key}")),
        }
        Ok(())
    }
}

/// A value in -1..1 for lattice point `(i, j)`.
fn lattice(i: i64, j: i64, seed: u64) -> f64 {
    let mut h = (i as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (j as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F) ^ seed;
    h ^= h >> 31;
    h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= h >> 29;
    (h >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0
}

/// Smooth value noise at `(u, v)` lattice units, repeating every `period_u`
/// × `period_v` cells.
fn periodic_noise(u: f64, v: f64, period_u: i64, period_v: i64, seed: u64) -> f64 {
    let (i, j) = (u.floor() as i64, v.floor() as i64);
    let (fu, fv) = (u - i as f64, v - j as f64);
    let fade = |t: f64| t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
    let at = |a: i64, b: i64| lattice(a.rem_euclid(period_u), b.rem_euclid(period_v), seed);
    let (su, sv) = (fade(fu), fade(fv));
    let top = at(i, j) + (at(i + 1, j) - at(i, j)) * su;
    let bottom = at(i, j + 1) + (at(i + 1, j + 1) - at(i, j + 1)) * su;
    top + (bottom - top) * sv
}

/// Octaves of `periodic_noise` over the tile, starting with `cells_u` ×
/// `cells_v` cells across it, each octave twice as fine and `gain` as
/// strong. `(x, y)` is in tile units (0..1).
fn fbm(x: f64, y: f64, cells_u: i64, cells_v: i64, octaves: u32, gain: f64, seed: u64) -> f64 {
    let (mut sum, mut amp) = (0.0, 1.0);
    for k in 0..octaves {
        let (pu, pv) = (cells_u << k, cells_v << k);
        sum += amp * periodic_noise(x * pu as f64, y * pv as f64, pu, pv, seed.wrapping_add(k as u64));
        amp *= gain;
    }
    sum
}

/// Surface height at `(x, y)` in canvas pixels; periodic over the tile.
fn height(p: &Params, x: f64, y: f64) -> f64 {
    let (tx, ty) = (x / p.size as f64, y / p.size as f64);
    let s = p.size as i64;
    match p.style {
        // Long, fine streaks along X: few cells across, many down.
        Style::Brushed => 0.6 * fbm(tx, ty, 3, s / 2, 4, 0.55, p.seed) + 0.25 * fbm(tx, ty, 12, s, 2, 0.5, p.seed + 7),
        Style::Powder => {
            0.5 * fbm(tx, ty, s / 2, s / 2, 3, 0.5, p.seed) + 0.2 * fbm(tx, ty, s / 16, s / 16, 3, 0.5, p.seed + 3)
        }
        Style::Perforated => {
            let pitch = p.pitch as f64;
            let (cx, cy) = (x.rem_euclid(pitch) - pitch * 0.5, y.rem_euclid(pitch) - pitch * 0.5);
            let r = cx.hypot(cy) / (pitch * 0.18);
            let dimple = if r < 1.0 { -(1.0 - r * r).sqrt() * 1.5 } else { 0.0 };
            dimple + 0.35 * fbm(tx, ty, s / 2, s / 2, 3, 0.5, p.seed)
        }
    }
}

/// Lit brightness of the surface at `(x, y)`: Lambert from the key light up
/// and to the left (as the controls are lit) plus a little Blinn-Phong
/// sheen, seen from straight above.
fn shade(p: &Params, x: f64, y: f64) -> f64 {
    let e = 0.125;
    // Image y runs down; the light's "up" is -y here.
    let dx = (height(p, x + e, y) - height(p, x - e, y)) / (2.0 * e);
    let dy = (height(p, x, y - e) - height(p, x, y + e)) / (2.0 * e);
    let bump = 0.35;
    let n = normalize([-dx * bump, -dy * bump, 1.0]);
    let l = normalize([-0.39, 0.58, 0.71]);
    let h = normalize([l[0], l[1], l[2] + 1.0]);
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    dot(n, l).max(0.0) + 0.4 * dot(n, h).max(0.0).powf(30.0)
}

fn normalize(v: [f64; 3]) -> [f64; 3] {
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    [v[0] / len, v[1] / len, v[2] / len]
}

/// The tile at 2x, 4 × 4 samples per pixel, as brightness relative to the
/// mean, scaled to -1..1: positive is lighter.
fn render(p: &Params) -> (usize, Vec<f64>) {
    let n = p.size * 2;
    let ss = 4;
    let mut shades: Vec<f64> = (0..n * n)
        .map(|i| {
            let (px, py) = ((i % n) as f64, (i / n) as f64);
            let mut sum = 0.0;
            for sy in 0..ss {
                for sx in 0..ss {
                    let (x, y) =
                        ((px + (sx as f64 + 0.5) / ss as f64) * 0.5, (py + (sy as f64 + 0.5) / ss as f64) * 0.5);
                    sum += shade(p, x, y);
                }
            }
            // Perceived brightness: compare in sRGB.
            linear_to_srgb((sum / (ss * ss) as f64 * 0.5).clamp(0.0, 1.0))
        })
        .collect();
    let mean = shades.iter().sum::<f64>() / shades.len() as f64;
    // Scale so 99 % of pixels fit: a few extremes (such as dimple rims)
    // would otherwise flatten everything else.
    let mut deviations: Vec<f64> = shades.iter().map(|s| (s - mean).abs()).collect();
    deviations.sort_by(f64::total_cmp);
    let spread = deviations[deviations.len() * 99 / 100].max(1e-9);
    for s in &mut shades {
        *s = ((*s - mean) / spread).clamp(-1.0, 1.0);
    }
    (n, shades)
}

/// White or black per pixel, alpha up to `contrast`.
fn overlay(p: &Params, n: usize, relative: &[f64]) -> image::RgbaImage {
    image::RgbaImage::from_fn(n as u32, n as u32, |x, y| {
        let r = relative[y as usize * n + x as usize];
        let c = if r >= 0.0 { 255 } else { 0 };
        image::Rgba([c, c, c, (r.abs() * p.contrast * 255.0).round() as u8])
    })
}

fn main() {
    let (dir, p) = match Params::parse(std::env::args().skip(1)) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(2);
        }
    };
    let (n, relative) = render(&p);
    let path = dir.join(format!("{}@2x.png", p.name));
    if let Err(e) = std::fs::create_dir_all(&dir)
        .map_err(|e| e.to_string())
        .and_then(|_| overlay(&p, n, &relative).save(&path).map_err(|e| e.to_string()))
    {
        eprintln!("error: writing {}: {e}", path.display());
        std::process::exit(1);
    }
    println!("wrote {}", path.display());
}
