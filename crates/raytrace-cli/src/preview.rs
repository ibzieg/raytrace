//! A review sheet for exported control graphics: the PNGs in a style folder
//! composited the way the zi plugins draw them (`zi::LookAndFeel`), at
//! several values and accent colours, on the suite's two background colours.
//!
//! Knobs: the layers of the graphics spec stacked in order, the value arc
//! drawn between `ring` and `body`, rotating layers turned about the canvas
//! centre and the accent mask tinted. Sliders: a code-drawn track with its
//! accent fill and the thumb art on top. Toggles: off and on, the on
//! state's accent mask tinted. Panel frames: 9-slices at a few sizes, with a
//! couple of knobs inside. Compositing happens on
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
/// Buttons and combo boxes are 9-slice on a 24 × 24 canvas with 6 px caps;
/// the arrow is 12 × 12, 6 px from the field's right edge.
const NINE_SLICE: usize = 48;
const NINE_SLICE_CAP: usize = 12;
const ARROW: usize = 24;
const NINE_SLICE_ROW_HEIGHT: usize = 72;
const CONTROL_HEIGHT: usize = 48;
/// Buttons in each state, and combo boxes at a few widths (2x).
const BUTTON_WIDTH: usize = 176;
const COMBO_WIDTHS: [usize; 3] = [180, 240, 300];
const GAP: usize = 16;
/// Panel frames at a few sizes (2x), on the same 9-slice canvas.
const PANEL_SIZES: [(usize, usize); 3] = [(300, 144), (170, 144), (250, 144)];
const PANEL_ROW_HEIGHT: usize = 176;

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

    /// Draws a 9-slice `plane` stretched over `w` × `h` at `(x0, y0)`.
    fn draw_nine_slice(&mut self, plane: &Plane, x0: usize, y0: usize, w: usize, h: usize, tint: Option<[f32; 3]>) {
        for y in 0..h {
            let sy = nine_slice_source(y as f64 + 0.5, h, plane.h, NINE_SLICE_CAP);
            for x in 0..w {
                let sx = nine_slice_source(x as f64 + 0.5, w, plane.w, NINE_SLICE_CAP);
                let mut p = plane.sample(sx, sy);
                if let Some(t) = tint {
                    p = [t[0] * p[3], t[1] * p[3], t[2] * p[3], p[3]];
                }
                self.over(x0 + x, y0 + y, p);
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

/// Writes `preview.png` in `dir` from the knob, slider and toggle PNGs
/// found there.
pub fn write(dir: &Path) -> Result<()> {
    let graphics = Graphics::load(dir)?;
    if graphics.is_empty() {
        bail!("no knob-*@4x.png, slider-thumb@4x.png or toggle-off@4x.png in {}", dir.display());
    }
    let path = dir.join("preview.png");
    save(&compose(&graphics), &path)?;
    eprintln!("wrote {}", path.display());
    Ok(())
}

/// One knob layer at preview size.
struct KnobLayer {
    stem: &'static str,
    rotates: bool,
    mask: bool,
    plane: Plane,
}

/// The graphics found in a style folder, at preview size.
#[derive(Default)]
struct Graphics {
    knob: Vec<KnobLayer>,
    thumb: Option<Plane>,
    thumb_accent: Option<Plane>,
    toggle_off: Option<Plane>,
    toggle_on: Option<Plane>,
    toggle_accent: Option<Plane>,
    /// normal, hover, down, on; missing states fall back as the plugins do.
    buttons: [Option<Plane>; 4],
    button_accent: Option<Plane>,
    combo: Option<Plane>,
    combo_hover: Option<Plane>,
    combo_arrow: Option<Plane>,
    panel: Option<Plane>,
}

impl Graphics {
    fn load(dir: &Path) -> Result<Self> {
        let file = |stem: &str| dir.join(format!("{stem}@4x.png"));
        let mut knob = Vec::new();
        for (stem, rotates, mask) in KNOB_LAYERS {
            if let Some(plane) = Plane::load(&file(&format!("knob-{stem}")), KNOB_PX, KNOB_PX, mask)? {
                knob.push(KnobLayer { stem, rotates, mask, plane });
            }
        }
        Ok(Self {
            knob,
            thumb: Plane::load(&file("slider-thumb"), THUMB.0, THUMB.1, false)?,
            thumb_accent: Plane::load(&file("slider-thumb-accent"), THUMB.0, THUMB.1, true)?,
            toggle_off: Plane::load(&file("toggle-off"), TOGGLE, TOGGLE, false)?,
            toggle_on: Plane::load(&file("toggle-on"), TOGGLE, TOGGLE, false)?,
            toggle_accent: Plane::load(&file("toggle-on-accent"), TOGGLE, TOGGLE, true)?,
            buttons: [
                Plane::load(&file("button-normal"), NINE_SLICE, NINE_SLICE, false)?,
                Plane::load(&file("button-hover"), NINE_SLICE, NINE_SLICE, false)?,
                Plane::load(&file("button-down"), NINE_SLICE, NINE_SLICE, false)?,
                Plane::load(&file("button-on"), NINE_SLICE, NINE_SLICE, false)?,
            ],
            button_accent: Plane::load(&file("button-on-accent"), NINE_SLICE, NINE_SLICE, true)?,
            combo: Plane::load(&file("combo-background"), NINE_SLICE, NINE_SLICE, false)?,
            combo_hover: Plane::load(&file("combo-background-hover"), NINE_SLICE, NINE_SLICE, false)?,
            combo_arrow: Plane::load(&file("combo-arrow"), ARROW, ARROW, false)?,
            panel: Plane::load(&file("panel-frame"), NINE_SLICE, NINE_SLICE, false)?,
        })
    }

    fn is_empty(&self) -> bool {
        self.knob.is_empty()
            && self.thumb.is_none()
            && self.toggle_off.is_none()
            && self.buttons[0].is_none()
            && self.combo.is_none()
            && self.panel.is_none()
    }

    /// A button state's art, falling back as the plugins do: hover to
    /// normal, down and on to hover.
    fn button(&self, state: usize) -> Option<&Plane> {
        const FALLBACK: [Option<usize>; 4] = [None, Some(0), Some(1), Some(1)];
        self.buttons[state].as_ref().or_else(|| FALLBACK[state].and_then(|s| self.button(s)))
    }
}

/// The sheet: a row of cells per background for each kind of control found,
/// knobs, then sliders, toggles, buttons, combo boxes and panel frames.
fn compose(graphics: &Graphics) -> Sheet {
    let backgrounds = [GRID_BACKGROUND, GRID_FOREGROUND];
    let toggles = graphics.toggle_off.as_ref().zip(graphics.toggle_on.as_ref());
    let row_heights = [
        if graphics.knob.is_empty() { 0 } else { CELL },
        graphics.thumb.as_ref().map_or(0, |_| SLIDER_CELL_HEIGHT),
        toggles.map_or(0, |_| TOGGLE_CELL_HEIGHT),
        graphics.buttons[0].as_ref().map_or(0, |_| NINE_SLICE_ROW_HEIGHT),
        graphics.combo.as_ref().map_or(0, |_| NINE_SLICE_ROW_HEIGHT),
        graphics.panel.as_ref().map_or(0, |_| PANEL_ROW_HEIGHT),
    ];
    let w = VALUES.len() * CELL;
    let h = row_heights.iter().sum::<usize>() * backgrounds.len();
    let mut sheet = Sheet { w, h, px: vec![[0.0; 3]; w * h] };

    let mut top = 0;
    for (row, &bg) in backgrounds.iter().enumerate().filter(|_| !graphics.knob.is_empty()) {
        for (col, &(value, bipolar)) in VALUES.iter().enumerate() {
            let cell = Cell { x0: col * CELL, y0: top + row * CELL, height: CELL, bg };
            draw_knob_cell(&mut sheet, &cell, &graphics.knob, value, bipolar, accent_for(col));
        }
    }
    top += row_heights[0] * backgrounds.len();
    if let Some(thumb) = &graphics.thumb {
        for (row, &bg) in backgrounds.iter().enumerate() {
            for (col, &(value, _)) in VALUES.iter().enumerate() {
                let cell = Cell { x0: col * CELL, y0: top + row * SLIDER_CELL_HEIGHT, height: SLIDER_CELL_HEIGHT, bg };
                draw_slider_cell(&mut sheet, &cell, thumb, graphics.thumb_accent.as_ref(), value, accent_for(col));
            }
        }
    }
    top += row_heights[1] * backgrounds.len();
    if let Some((off, on)) = toggles {
        for (row, &bg) in backgrounds.iter().enumerate() {
            for (col, &lit) in TOGGLE_ON.iter().enumerate() {
                let cell = Cell { x0: col * CELL, y0: top + row * TOGGLE_CELL_HEIGHT, height: TOGGLE_CELL_HEIGHT, bg };
                if lit {
                    draw_toggle_cell(&mut sheet, &cell, on, graphics.toggle_accent.as_ref(), Some(accent_for(col)));
                } else {
                    draw_toggle_cell(&mut sheet, &cell, off, None, None);
                }
            }
        }
    }
    top += row_heights[2] * backgrounds.len();
    if graphics.buttons[0].is_some() {
        for (row, &bg) in backgrounds.iter().enumerate() {
            draw_button_row(&mut sheet, graphics, top + row * NINE_SLICE_ROW_HEIGHT, bg);
        }
    }
    top += row_heights[3] * backgrounds.len();
    if let Some(combo) = &graphics.combo {
        for (row, &bg) in backgrounds.iter().enumerate() {
            draw_combo_row(&mut sheet, graphics, combo, top + row * NINE_SLICE_ROW_HEIGHT, bg);
        }
    }
    top += row_heights[4] * backgrounds.len();
    if let Some(panel) = &graphics.panel {
        for (row, &bg) in backgrounds.iter().enumerate() {
            draw_panel_row(&mut sheet, graphics, panel, top + row * PANEL_ROW_HEIGHT, bg);
        }
    }
    sheet
}

/// Buttons in each state, normal, hover, down and on, the on one with its
/// accent tinted.
fn draw_button_row(sheet: &mut Sheet, graphics: &Graphics, y0: usize, bg: [f32; 3]) {
    sheet.fill(0, y0, sheet.w, NINE_SLICE_ROW_HEIGHT, bg);
    let y = y0 + (NINE_SLICE_ROW_HEIGHT - CONTROL_HEIGHT) / 2;
    for state in 0..4 {
        let Some(plane) = graphics.button(state) else { continue };
        let x = GAP / 2 + state * (BUTTON_WIDTH + GAP);
        sheet.draw_nine_slice(plane, x, y, BUTTON_WIDTH, CONTROL_HEIGHT, None);
        if let (3, Some(mask)) = (state, &graphics.button_accent) {
            sheet.draw_nine_slice(mask, x, y, BUTTON_WIDTH, CONTROL_HEIGHT, Some(ACCENTS[0]));
        }
    }
}

/// Combo boxes at a few widths, the middle one hovered, each with its
/// arrow 6 px (12 at 2x) from the right edge.
fn draw_combo_row(sheet: &mut Sheet, graphics: &Graphics, combo: &Plane, y0: usize, bg: [f32; 3]) {
    sheet.fill(0, y0, sheet.w, NINE_SLICE_ROW_HEIGHT, bg);
    let y = y0 + (NINE_SLICE_ROW_HEIGHT - CONTROL_HEIGHT) / 2;
    let mut x = GAP / 2;
    for (i, &width) in COMBO_WIDTHS.iter().enumerate() {
        let plane = if i == 1 { graphics.combo_hover.as_ref().unwrap_or(combo) } else { combo };
        sheet.draw_nine_slice(plane, x, y, width, CONTROL_HEIGHT, None);
        if let Some(arrow) = &graphics.combo_arrow {
            let centre = ((x + width) as f64 - (ARROW / 2 + ARROW / 2) as f64, (y + CONTROL_HEIGHT / 2) as f64);
            sheet.draw(arrow, centre.0, centre.1, 0.0, None);
        }
        x += width + GAP;
    }
}

/// Panel frames at a few sizes, each around a row of knobs at different
/// values, as they'd group controls.
fn draw_panel_row(sheet: &mut Sheet, graphics: &Graphics, panel: &Plane, y0: usize, bg: [f32; 3]) {
    sheet.fill(0, y0, sheet.w, PANEL_ROW_HEIGHT, bg);
    let y = y0 + (PANEL_ROW_HEIGHT - PANEL_SIZES[0].1) / 2;
    let mut x = GAP / 2;
    for (i, &(width, height)) in PANEL_SIZES.iter().enumerate() {
        sheet.draw_nine_slice(panel, x, y, width, height, None);
        let knobs = (width - GAP) / CELL;
        let left = x + (width - knobs * CELL) / 2;
        for k in 0..knobs {
            let (value, bipolar) = VALUES[(i + k) % VALUES.len()];
            let cell = Cell { x0: left + k * CELL, y0: y + (height - CELL) / 2, height: CELL, bg };
            draw_knob_layers(sheet, &cell, &graphics.knob, value, bipolar, accent_for(i + k));
        }
        x += width + GAP;
    }
}

/// Where destination pixel coordinate `d` (along a control `len` long)
/// comes from in a 9-slice source `src` long with caps `cap`: the caps
/// one to one, the middle stretched. Caps shrink to fit short controls.
fn nine_slice_source(d: f64, len: usize, src: usize, cap: usize) -> f64 {
    let dest_cap = cap.min(len / 2) as f64;
    let (len, src, cap) = (len as f64, src as f64, cap as f64);
    if d < dest_cap {
        d * cap / dest_cap
    } else if d >= len - dest_cap {
        src - (len - d) * cap / dest_cap
    } else {
        cap + (d - dest_cap) * (src - 2.0 * cap) / (len - 2.0 * dest_cap)
    }
}

fn accent_for(col: usize) -> [f32; 3] {
    ACCENTS[col % ACCENTS.len()]
}

/// A cell of the sheet: its top-left corner, height (all are `CELL` wide)
/// and background.
struct Cell {
    x0: usize,
    y0: usize,
    height: usize,
    bg: [f32; 3],
}

impl Cell {
    fn centre(&self) -> (f64, f64) {
        (self.x0 as f64 + CELL as f64 * 0.5, self.y0 as f64 + self.height as f64 * 0.5)
    }

    fn fill(&self, sheet: &mut Sheet) {
        sheet.fill(self.x0, self.y0, CELL, self.height, self.bg);
    }
}

/// A knob at `value`, as `drawImageKnob` draws it: the layers in order with
/// the value arc after the ring (or under everything but the shadow if
/// there's no ring, with a code-drawn empty track).
fn draw_knob_cell(sheet: &mut Sheet, cell: &Cell, layers: &[KnobLayer], value: f64, bipolar: bool, accent: [f32; 3]) {
    cell.fill(sheet);
    draw_knob_layers(sheet, cell, layers, value, bipolar, accent);
}

/// A knob centred in `cell`, over what's already there.
fn draw_knob_layers(sheet: &mut Sheet, cell: &Cell, layers: &[KnobLayer], value: f64, bipolar: bool, accent: [f32; 3]) {
    let (cx, cy) = cell.centre();
    let angle = -144.0 + 288.0 * value;
    let (from, to) = if bipolar { (angle.min(0.0), angle.max(0.0)) } else { (-144.0, angle) };
    let has_ring = layers.iter().any(|l| l.stem == "ring");
    let arc_after = if has_ring { "ring" } else { "shadow" };
    let arc = |sheet: &mut Sheet| draw_value_arc(sheet, (cx, cy), (from, to), accent, !has_ring);
    if !layers.iter().any(|l| l.stem == arc_after) {
        arc(sheet);
    }
    for layer in layers {
        let turn = if layer.rotates { angle } else { 0.0 };
        sheet.draw(&layer.plane, cx, cy, turn, layer.mask.then_some(accent));
        if layer.stem == arc_after {
            arc(sheet);
        }
    }
}

/// The value arc at radius 25.5 of the knob canvas, 3.5 wide, round capped,
/// from `sweep.0` to `sweep.1` degrees; over an empty track if `with_track`.
fn draw_value_arc(sheet: &mut Sheet, (cx, cy): (f64, f64), sweep: (f64, f64), accent: [f32; 3], with_track: bool) {
    let k = KNOB_PX as f64 / KNOB_CANVAS;
    let (radius, width) = (25.5 * k, 3.5 * k);
    let reach = radius + width;
    if with_track {
        sheet.shape(cx, cy, reach, TRACK_EMPTY, |dx, dy| arc_coverage(dx, dy, radius, width, -144.0, 144.0));
    }
    sheet.shape(cx, cy, reach, accent, |dx, dy| arc_coverage(dx, dy, radius, width, sweep.0, sweep.1));
}

/// A vertical slider at `value`, as `drawLinearSlider` draws it: a 4 px
/// track, the accent fill from the bottom up to the thumb, the thumb centred
/// on the value.
fn draw_slider_cell(
    sheet: &mut Sheet,
    cell: &Cell,
    thumb: &Plane,
    thumb_accent: Option<&Plane>,
    value: f64,
    accent: [f32; 3],
) {
    cell.fill(sheet);
    let (cx, _) = cell.centre();
    let (track_top, track_bottom) = (cell.y0 as f64 + 20.0, cell.y0 as f64 + 20.0 + TRACK_LENGTH);
    let half_width = 2.0 * SCALE;
    let pos = track_bottom - value * TRACK_LENGTH;
    let mid = (track_top + track_bottom) * 0.5;
    sheet.shape(cx, mid, TRACK_LENGTH * 0.5 + 2.0, TRACK_EMPTY, |dx, dy| {
        rounded_rect_coverage(dx, dy, half_width, TRACK_LENGTH * 0.5, 2.0 * SCALE)
    });
    let (fill_mid, fill_half) = ((pos + track_bottom) * 0.5, (track_bottom - pos) * 0.5);
    if fill_half > 0.0 {
        sheet.shape(cx, fill_mid, fill_half + 2.0, accent, |dx, dy| {
            rounded_rect_coverage(dx, dy, half_width, fill_half, (2.0 * SCALE).min(fill_half))
        });
    }
    sheet.draw(thumb, cx, pos, 0.0, None);
    if let Some(mask) = thumb_accent {
        sheet.draw(mask, cx, pos, 0.0, Some(accent));
    }
}

/// A toggle in one state, with its accent mask tinted when there is one.
fn draw_toggle_cell(sheet: &mut Sheet, cell: &Cell, plane: &Plane, mask: Option<&Plane>, accent: Option<[f32; 3]>) {
    cell.fill(sheet);
    let (cx, cy) = cell.centre();
    sheet.draw(plane, cx, cy, 0.0, None);
    if let (Some(mask), Some(accent)) = (mask, accent) {
        sheet.draw(mask, cx, cy, 0.0, Some(accent));
    }
}

fn save(sheet: &Sheet, path: &Path) -> Result<()> {
    let img = image::RgbImage::from_fn(sheet.w as u32, sheet.h as u32, |x, y| {
        let c = sheet.px[y as usize * sheet.w + x as usize];
        image::Rgb(c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8))
    });
    img.save(path).with_context(|| format!("writing {}", path.display()))?;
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

    /// An opaque white square plane.
    fn white(size: usize) -> Plane {
        Plane { w: size, h: size, px: vec![[1.0; 4]; size * size] }
    }

    #[test]
    fn sheet_has_rows_only_for_the_controls_found() {
        let toggles =
            Graphics { toggle_off: Some(white(TOGGLE)), toggle_on: Some(white(TOGGLE)), ..Graphics::default() };
        let sheet = compose(&toggles);
        assert_eq!((sheet.w, sheet.h), (VALUES.len() * CELL, 2 * TOGGLE_CELL_HEIGHT));
        // A toggle is drawn in the middle of the first cell, background around it.
        assert_eq!(sheet.px[(TOGGLE_CELL_HEIGHT / 2) * sheet.w + CELL / 2], [1.0; 3]);
        assert_eq!(sheet.px[0], GRID_BACKGROUND);
        assert_eq!(sheet.px[(TOGGLE_CELL_HEIGHT + 1) * sheet.w], GRID_FOREGROUND);
        assert!(Graphics::default().is_empty());
    }

    #[test]
    fn panel_frames_get_their_own_rows() {
        let panels = Graphics { panel: Some(white(NINE_SLICE)), ..Graphics::default() };
        assert!(!panels.is_empty());
        let sheet = compose(&panels);
        assert_eq!(sheet.h, 2 * PANEL_ROW_HEIGHT);
        // The first panel covers its area; the gap before it is background.
        let (x, y) = (GAP / 2 + PANEL_SIZES[0].0 / 2, PANEL_ROW_HEIGHT / 2);
        assert_eq!(sheet.px[y * sheet.w + x], [1.0; 3]);
        assert_eq!(sheet.px[y * sheet.w], GRID_BACKGROUND);
    }

    #[test]
    fn lit_toggles_are_tinted() {
        let toggles = Graphics {
            toggle_off: Some(white(TOGGLE)),
            toggle_on: Some(white(TOGGLE)),
            toggle_accent: Some(white(TOGGLE)),
            ..Graphics::default()
        };
        let sheet = compose(&toggles);
        let centre = |col: usize| sheet.px[(TOGGLE_CELL_HEIGHT / 2) * sheet.w + col * CELL + CELL / 2];
        // Column 0 is off (untinted), column 1 is on (tinted with its accent).
        assert_eq!(centre(0), [1.0; 3]);
        assert_eq!(centre(1), accent_for(1));
    }

    #[test]
    fn nine_slice_keeps_caps_and_stretches_the_middle() {
        // A 48 px source with 12 px caps stretched to 176.
        assert_eq!(nine_slice_source(5.0, 176, 48, 12), 5.0);
        assert_eq!(nine_slice_source(171.0, 176, 48, 12), 43.0);
        assert_eq!(nine_slice_source(88.0, 176, 48, 12), 24.0);
        // Same size: one to one.
        assert_eq!(nine_slice_source(30.0, 48, 48, 12), 30.0);
        // Shorter than two caps: the caps shrink to half each (10 px), so
        // halfway into one is halfway into the source cap.
        assert_eq!(nine_slice_source(5.0, 20, 48, 12), 6.0);
    }

    #[test]
    fn button_states_fall_back_like_the_plugins() {
        let graphics = Graphics { buttons: [Some(white(NINE_SLICE)), None, None, None], ..Graphics::default() };
        for state in 0..4 {
            assert!(graphics.button(state).is_some());
        }
        assert!(Graphics::default().button(3).is_none());
    }

    #[test]
    fn rounded_rect_covers_inside_only() {
        assert_eq!(rounded_rect_coverage(0.0, 0.0, 4.0, 10.0, 2.0), 1.0);
        assert_eq!(rounded_rect_coverage(6.0, 0.0, 4.0, 10.0, 2.0), 0.0);
        // The corner is cut by the radius.
        assert_eq!(rounded_rect_coverage(3.9, 9.9, 4.0, 10.0, 2.0), 0.0);
    }
}
