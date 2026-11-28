//! A review sheet for exported control graphics: the PNGs in a style folder
//! composited the way the zi plugins draw them (`zi::LookAndFeel`), at
//! several values and accent colours, on the suite's two background colours.
//!
//! Knobs: the layers of the graphics spec stacked in order, the value arc
//! drawn between `ring` and `body`, rotating layers turned about the canvas
//! centre and the accent mask tinted. Sliders: a code-drawn track with its
//! accent fill and the thumb art on top. Toggles: off and on, the on
//! state's accent mask tinted. Compositing happens on
//! sRGB-encoded values with straight alpha, as JUCE does.

use std::path::Path;

use anyhow::{Context, Result, bail};

/// The knob layers, bottom to top: (file stem, rotates, mask). The value arc
/// goes after `ring`.
const KNOB_LAYERS: [(&str, bool, bool); 7] = [
    ("shadow", false, false),
    ("ring", false, false),
    ("body", false, false),
    ("cap", true, false),
    ("pointer", true, false),
    ("accent", true, true),
    ("highlight", false, false),
];

/// Everything is drawn at 2x. The knob canvas (64 units) shows at 54 px.
const SCALE: f64 = 2.0;
const KNOB_PX: usize = 108;
const KNOB_CANVAS: f64 = 64.0;
const CELL: usize = 128;
/// Slider thumbs are 24 × 12 at 1x; the track runs 100 px.
const THUMB: (usize, usize) = (48, 24);
const TRACK_LENGTH: f64 = 200.0;
const SLIDER_CELL_HEIGHT: usize = 240;
/// Toggles are 24 × 24 at 1x.
const TOGGLE: usize = 48;
const TOGGLE_CELL_HEIGHT: usize = 72;
/// Which toggle columns are on.
const TOGGLE_ON: [bool; 6] = [false, true, false, true, true, true];

const GRID_BACKGROUND: [f32; 3] = rgb(0x243B42);
const GRID_FOREGROUND: [f32; 3] = rgb(0x365963);
const TRACK_EMPTY: [f32; 3] = rgb(0x1B2122);
const ACCENTS: [[f32; 3]; 4] = [rgb(0xDF2086), rgb(0xDF9C20), rgb(0x20DF79), rgb(0x20A6DF)];

/// (value 0..1, bipolar) for each knob column.
const VALUES: [(f64, bool); 6] = [(0.0, false), (0.3, false), (0.5, false), (0.75, false), (1.0, false), (0.3, true)];

const fn rgb(hex: u32) -> [f32; 3] {
    [((hex >> 16) & 0xFF) as f32 / 255.0, ((hex >> 8) & 0xFF) as f32 / 255.0, (hex & 0xFF) as f32 / 255.0]
}

/// Premultiplied RGBA, row-major.
struct Plane {
    w: usize,
    h: usize,
    px: Vec<[f32; 4]>,
}

impl Plane {
    /// Loads a PNG if it exists, premultiplied and resampled to `w` × `h`.
    /// A mask keeps only its alpha (as white).
    fn load(path: &Path, w: usize, h: usize, mask: bool) -> Result<Option<Self>> {
        if !path.exists() {
            return Ok(None);
        }
        let rgba = image::open(path).with_context(|| format!("reading {}", path.display()))?.to_rgba8();
        let src: Vec<[f32; 4]> = rgba
            .pixels()
            .map(|p| {
                let a = p[3] as f32 / 255.0;
                let c = |v: u8| if mask { a } else { v as f32 / 255.0 * a };
                [c(p[0]), c(p[1]), c(p[2]), a]
            })
            .collect();
        let px = resample(&src, rgba.width() as usize, rgba.height() as usize, w, h);
        Ok(Some(Self { w, h, px }))
    }

    /// Bilinear sample at `(x, y)` in pixels; pixel centres are at +0.5.
    fn sample(&self, x: f64, y: f64) -> [f32; 4] {
        let (x, y) = (x - 0.5, y - 0.5);
        let (x0, y0) = (x.floor(), y.floor());
        let (fx, fy) = ((x - x0) as f32, (y - y0) as f32);
        let get = |i: f64, j: f64| {
            if i < 0.0 || j < 0.0 || i >= self.w as f64 || j >= self.h as f64 {
                [0.0; 4]
            } else {
                self.px[j as usize * self.w + i as usize]
            }
        };
        let (a, b, c, d) = (get(x0, y0), get(x0 + 1.0, y0), get(x0, y0 + 1.0), get(x0 + 1.0, y0 + 1.0));
        std::array::from_fn(|k| (a[k] * (1.0 - fx) + b[k] * fx) * (1.0 - fy) + (c[k] * (1.0 - fx) + d[k] * fx) * fy)
    }
}

/// Area-weighted (box) resampling to `ow` × `oh`.
fn resample(src: &[[f32; 4]], w: usize, h: usize, ow: usize, oh: usize) -> Vec<[f32; 4]> {
    // For each output index, the source indices and weights it averages.
    let weights = |n: usize, size: usize| -> Vec<Vec<(usize, f32)>> {
        let k = n as f64 / size as f64;
        (0..size)
            .map(|i| {
                let (a, b) = (i as f64 * k, (i + 1) as f64 * k);
                (a.floor() as usize..(b.ceil() as usize).min(n))
                    .map(|s| (s, ((b.min(s as f64 + 1.0) - a.max(s as f64)) / k) as f32))
                    .filter(|&(_, w)| w > 0.0)
                    .collect()
            })
            .collect()
    };
    let (wx, wy) = (weights(w, ow), weights(h, oh));
    let blend = |taps: &[(usize, f32)], at: &dyn Fn(usize) -> [f32; 4]| {
        let mut acc = [0.0; 4];
        for &(s, wgt) in taps {
            let p = at(s);
            for k in 0..4 {
                acc[k] += p[k] * wgt;
            }
        }
        acc
    };
    let mut rows = vec![[0.0f32; 4]; ow * h];
    for y in 0..h {
        for (x, taps) in wx.iter().enumerate() {
            rows[y * ow + x] = blend(taps, &|s| src[y * w + s]);
        }
    }
    let mut out = vec![[0.0f32; 4]; ow * oh];
    for (y, taps) in wy.iter().enumerate() {
        for x in 0..ow {
            out[y * ow + x] = blend(taps, &|s| rows[s * ow + x]);
        }
    }
    out
}

/// The sheet being drawn: sRGB-encoded RGB.
struct Sheet {
    w: usize,
    h: usize,
    px: Vec<[f32; 3]>,
}

impl Sheet {
    fn over(&mut self, x: usize, y: usize, src: [f32; 4]) {
        if x < self.w && y < self.h {
            let dst = &mut self.px[y * self.w + x];
            for k in 0..3 {
                dst[k] = src[k] + dst[k] * (1.0 - src[3]);
            }
        }
    }

    fn fill(&mut self, x0: usize, y0: usize, w: usize, h: usize, c: [f32; 3]) {
        for y in y0..y0 + h {
            for x in x0..x0 + w {
                self.over(x, y, [c[0], c[1], c[2], 1.0]);
            }
        }
    }

    /// Draws `plane` with its centre at `(cx, cy)`, turned `angle` degrees
    /// clockwise, tinted (as a mask) when `tint` is set.
    fn draw(&mut self, plane: &Plane, cx: f64, cy: f64, angle: f64, tint: Option<[f32; 3]>) {
        let (sin, cos) = angle.to_radians().sin_cos();
        let reach = (plane.w.max(plane.h) as f64 * 0.75).ceil();
        let (x0, y0) = ((cx - reach).max(0.0) as usize, (cy - reach).max(0.0) as usize);
        for y in y0..(cy + reach) as usize {
            for x in x0..(cx + reach) as usize {
                let (dx, dy) = (x as f64 + 0.5 - cx, y as f64 + 0.5 - cy);
                // Where this pixel came from before the turn.
                let (sx, sy) = (dx * cos + dy * sin, -dx * sin + dy * cos);
                let mut p = plane.sample(sx + plane.w as f64 * 0.5, sy + plane.h as f64 * 0.5);
                if let Some(t) = tint {
                    p = [t[0] * p[3], t[1] * p[3], t[2] * p[3], p[3]];
                }
                self.over(x, y, p);
            }
        }
    }

    /// Covers pixels by `coverage(dx, dy)` measured from `(cx, cy)`, within
    /// `reach` of it.
    fn shape(&mut self, cx: f64, cy: f64, reach: f64, c: [f32; 3], coverage: impl Fn(f64, f64) -> f32) {
        let (x0, y0) = ((cx - reach).max(0.0) as usize, (cy - reach).max(0.0) as usize);
        for y in y0..(cy + reach).ceil() as usize {
            for x in x0..(cx + reach).ceil() as usize {
                let a = coverage(x as f64 + 0.5 - cx, y as f64 + 0.5 - cy);
                if a > 0.0 {
                    self.over(x, y, [c[0] * a, c[1] * a, c[2] * a, a]);
                }
            }
        }
    }
}

/// Coverage of a round-capped arc of `radius` and `width` from angle `a0` to
/// `a1` (degrees clockwise from 12 o'clock) at offset `(dx, dy)` from the
/// centre, y down.
fn arc_coverage(dx: f64, dy: f64, radius: f64, width: f64, a0: f64, a1: f64) -> f32 {
    if a1 - a0 < 1e-6 {
        return 0.0;
    }
    let theta = dx.atan2(-dy).to_degrees();
    let d = if (a0..=a1).contains(&theta) {
        (dx.hypot(dy) - radius).abs()
    } else {
        let end = |a: f64| {
            let a = a.to_radians();
            (dx - radius * a.sin()).hypot(dy + radius * a.cos())
        };
        end(a0).min(end(a1))
    };
    (width * 0.5 - d + 0.5).clamp(0.0, 1.0) as f32
}

/// Coverage of a rounded rectangle with half sizes `(hw, hh)` and corner
/// radius `r`, centred on the origin.
fn rounded_rect_coverage(dx: f64, dy: f64, hw: f64, hh: f64, r: f64) -> f32 {
    let (qx, qy) = (dx.abs() - hw + r, dy.abs() - hh + r);
    let outside = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r;
    (0.5 - outside).clamp(0.0, 1.0) as f32
}

/// Writes `preview.png` in `dir` from the knob and slider PNGs found there.
pub fn write(dir: &Path) -> Result<()> {
    let file = |stem: &str| dir.join(format!("{stem}@4x.png"));
    let mut knob = Vec::new();
    for (stem, rotates, mask) in KNOB_LAYERS {
        if let Some(plane) = Plane::load(&file(&format!("knob-{stem}")), KNOB_PX, KNOB_PX, mask)? {
            knob.push((stem, rotates, mask, plane));
        }
    }
    let thumb = Plane::load(&file("slider-thumb"), THUMB.0, THUMB.1, false)?;
    let thumb_accent = Plane::load(&file("slider-thumb-accent"), THUMB.0, THUMB.1, true)?;
    let toggle_off = Plane::load(&file("toggle-off"), TOGGLE, TOGGLE, false)?;
    let toggle_on = Plane::load(&file("toggle-on"), TOGGLE, TOGGLE, false)?;
    let toggle_accent = Plane::load(&file("toggle-on-accent"), TOGGLE, TOGGLE, true)?;
    if knob.is_empty() && thumb.is_none() && toggle_off.is_none() {
        bail!("no knob-*@4x.png, slider-thumb@4x.png or toggle-off@4x.png in {}", dir.display());
    }

    let backgrounds = [GRID_BACKGROUND, GRID_FOREGROUND];
    let knob_rows = if knob.is_empty() { 0 } else { backgrounds.len() };
    let slider_rows = if thumb.is_some() { backgrounds.len() } else { 0 };
    let w = VALUES.len() * CELL;
    let toggle_rows = if toggle_off.is_some() && toggle_on.is_some() { backgrounds.len() } else { 0 };
    let h = knob_rows * CELL + slider_rows * SLIDER_CELL_HEIGHT + toggle_rows * TOGGLE_CELL_HEIGHT;
    let mut sheet = Sheet { w, h, px: vec![[0.0; 3]; w * h] };

    let has_ring = knob.iter().any(|(stem, ..)| *stem == "ring");
    let arc_after = if has_ring { "ring" } else { "shadow" };
    let k = KNOB_PX as f64 / KNOB_CANVAS;
    let (arc_radius, arc_width) = (25.5 * k, 3.5 * k);

    for (row, &bg) in backgrounds.iter().enumerate().take(knob_rows) {
        for (col, &(value, bipolar)) in VALUES.iter().enumerate() {
            let (x0, y0) = (col * CELL, row * CELL);
            sheet.fill(x0, y0, CELL, CELL, bg);
            let accent = ACCENTS[col % ACCENTS.len()];
            let angle = -144.0 + 288.0 * value;
            let (from, to) = if bipolar { (angle.min(0.0), angle.max(0.0)) } else { (-144.0, angle) };
            let (cx, cy) = (x0 as f64 + CELL as f64 * 0.5, y0 as f64 + CELL as f64 * 0.5);
            let reach = arc_radius + arc_width;
            let draw_arc = |sheet: &mut Sheet| {
                if !has_ring {
                    sheet.shape(cx, cy, reach, TRACK_EMPTY, |dx, dy| {
                        arc_coverage(dx, dy, arc_radius, arc_width, -144.0, 144.0)
                    });
                }
                sheet.shape(cx, cy, reach, accent, |dx, dy| arc_coverage(dx, dy, arc_radius, arc_width, from, to));
            };
            if !knob.iter().any(|(stem, ..)| *stem == arc_after) {
                draw_arc(&mut sheet);
            }
            for (stem, rotates, mask, plane) in &knob {
                let turn = if *rotates { angle } else { 0.0 };
                sheet.draw(plane, cx, cy, turn, mask.then_some(accent));
                if *stem == arc_after {
                    draw_arc(&mut sheet);
                }
            }
        }
    }

    // Sliders as zi::LookAndFeel::drawLinearSlider draws them: a 4 px track,
    // the accent fill from the bottom up to the thumb, the thumb centred on
    // the value.
    if let Some(thumb) = &thumb {
        let top = knob_rows * CELL;
        for (row, &bg) in backgrounds.iter().enumerate() {
            for (col, &(value, _)) in VALUES.iter().enumerate() {
                let (x0, y0) = (col * CELL, top + row * SLIDER_CELL_HEIGHT);
                sheet.fill(x0, y0, CELL, SLIDER_CELL_HEIGHT, bg);
                let accent = ACCENTS[col % ACCENTS.len()];
                let cx = x0 as f64 + CELL as f64 * 0.5;
                let (track_top, track_bottom) = (y0 as f64 + 20.0, y0 as f64 + 20.0 + TRACK_LENGTH);
                let half_width = 2.0 * SCALE;
                let pos = track_bottom - value * TRACK_LENGTH;
                let mid = (track_top + track_bottom) * 0.5;
                sheet.shape(cx, mid, TRACK_LENGTH * 0.5 + 2.0, TRACK_EMPTY, |dx, dy| {
                    rounded_rect_coverage(dx, dy, half_width, TRACK_LENGTH * 0.5, 2.0 * SCALE)
                });
                let fill_mid = (pos + track_bottom) * 0.5;
                let fill_half = (track_bottom - pos) * 0.5;
                if fill_half > 0.0 {
                    sheet.shape(cx, fill_mid, fill_half + 2.0, accent, |dx, dy| {
                        rounded_rect_coverage(dx, dy, half_width, fill_half, (2.0 * SCALE).min(fill_half))
                    });
                }
                sheet.draw(thumb, cx, pos, 0.0, None);
                if let Some(mask) = &thumb_accent {
                    sheet.draw(mask, cx, pos, 0.0, Some(accent));
                }
            }
        }
    }

    // Toggles, alternating off and on, the lit ones tinted.
    if let (Some(off), Some(on)) = (&toggle_off, &toggle_on) {
        let top = knob_rows * CELL + slider_rows * SLIDER_CELL_HEIGHT;
        for (row, &bg) in backgrounds.iter().enumerate() {
            for (col, &lit) in TOGGLE_ON.iter().enumerate() {
                let (x0, y0) = (col * CELL, top + row * TOGGLE_CELL_HEIGHT);
                sheet.fill(x0, y0, CELL, TOGGLE_CELL_HEIGHT, bg);
                let (cx, cy) = (x0 as f64 + CELL as f64 * 0.5, y0 as f64 + TOGGLE_CELL_HEIGHT as f64 * 0.5);
                if !lit {
                    sheet.draw(off, cx, cy, 0.0, None);
                    continue;
                }
                sheet.draw(on, cx, cy, 0.0, None);
                if let Some(mask) = &toggle_accent {
                    sheet.draw(mask, cx, cy, 0.0, Some(ACCENTS[col % ACCENTS.len()]));
                }
            }
        }
    }

    let path = dir.join("preview.png");
    let img = image::RgbImage::from_fn(w as u32, h as u32, |x, y| {
        let c = sheet.px[y as usize * w + x as usize];
        image::Rgb(c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8))
    });
    img.save(&path)?;
    eprintln!("wrote {}", path.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resample_keeps_flat_color_and_alpha() {
        let src = vec![[0.25, 0.5, 0.75, 0.5]; 96 * 48];
        for p in resample(&src, 96, 48, 37, 19) {
            for (got, want) in p.iter().zip([0.25, 0.5, 0.75, 0.5]) {
                assert!((got - want).abs() < 1e-5, "{p:?}");
            }
        }
    }

    #[test]
    fn arc_covers_its_sweep_only() {
        // Straight up is the middle of a full sweep; straight down is the gap.
        assert_eq!(arc_coverage(0.0, -25.5, 25.5, 3.5, -144.0, 144.0), 1.0);
        assert_eq!(arc_coverage(0.0, 25.5, 25.5, 3.5, -144.0, 144.0), 0.0);
        // Clockwise: +90° is 3 o'clock.
        assert_eq!(arc_coverage(25.5, 0.0, 25.5, 3.5, 0.0, 100.0), 1.0);
        assert_eq!(arc_coverage(-25.5, 0.0, 25.5, 3.5, 0.0, 100.0), 0.0);
    }

    #[test]
    fn rounded_rect_covers_inside_only() {
        assert_eq!(rounded_rect_coverage(0.0, 0.0, 4.0, 10.0, 2.0), 1.0);
        assert_eq!(rounded_rect_coverage(6.0, 0.0, 4.0, 10.0, 2.0), 0.0);
        // The corner is cut by the radius.
        assert_eq!(rounded_rect_coverage(3.9, 9.9, 4.0, 10.0, 2.0), 0.0);
    }
}
