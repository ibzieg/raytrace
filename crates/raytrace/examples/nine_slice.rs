//! Generates the meshes for the plugin graphics spec's 9-slice controls,
//! text buttons and combo boxes, and the combo box's arrow:
//!
//! - `<name>_raised.obj`: a raised button with a rounded edge
//! - `<name>_pressed.obj`: the button pushed in, a lowered face inside a lip
//! - `<name>_led.obj`: a thin LED strip on the pushed-in face, below the
//!   text, lit in the "on" state
//! - `<name>_field.obj`: the combo box's recessed field with a thin lip
//! - `<name>_arrow.obj`: a rounded chevron for the combo box's arrow, on
//!   its own 12 × 12 canvas
//! - `<name>_frame.obj`: the panel frame, a rounded rim with nothing inside
//!   it, so the window background shows through the panel
//!
//! ```sh
//! cargo run -p raytrace --example nine_slice -- assets/objects
//! ```
//!
//! Units are canvas pixels at 1x: the 24 × 24 canvas spans -12..12 in X
//! and Y, everything sits on z = 0 facing +Z. Code cuts the canvas into a
//! 3 × 3 grid with 6 px caps and stretches the edges and middle, so the
//! shapes are uniform along each edge and their corners (radius `corner`)
//! fit in the caps. Like the slider thumb, they're height fields, which is
//! all a camera looking straight down sees.

use std::path::PathBuf;

use raytrace::meshgen::{Grid, ObjWriter, number, parse_options, rounded_rect_inside, smoothstep, write_files};

const SOURCE: &str = "crates/raytrace/examples/nine_slice.rs";

#[derive(Clone, Debug)]
struct Params {
    name: String,
    /// Half the size of the footprint; the rest of the 12 is room for the
    /// shadow.
    half: f64,
    corner: f64,
    /// The raised button: height and edge rounding.
    raised_height: f64,
    raised_round: f64,
    /// Pushed in and recessed shapes: see [`Recess`].
    pressed: Recess,
    field: Recess,
    /// The LED strip: its centre's height on the canvas (negative is
    /// below the middle), half thickness, and how far its ends stay from
    /// the sides.
    led_y: f64,
    led_half: f64,
    led_inset: f64,
    /// The arrow, on its 12 × 12 canvas: half width and half height of the
    /// chevron's centre line, stroke half width.
    arrow_half_width: f64,
    arrow_half_height: f64,
    arrow_stroke: f64,
    /// The panel frame: half the size of its footprint, its corner radius,
    /// and its rim's width and height.
    frame: Frame,
    /// Grid samples per pixel.
    resolution: f64,
}

/// A rim around an empty middle: a rounded bead `width` wide and `height`
/// tall, its outer edge `half` from the centre.
#[derive(Clone, Copy, Debug)]
struct Frame {
    half: f64,
    corner: f64,
    width: f64,
    height: f64,
}

impl Frame {
    /// Distance inside the footprint's edge at `(x, y)`.
    fn inside(&self, x: f64, y: f64) -> f64 {
        rounded_rect_inside(self.half, self.half, self.corner, x, y)
    }

    /// Height at distance `d` inside the footprint's edge: a half ellipse
    /// across the rim, nothing either side of it.
    fn height(&self, d: f64) -> f64 {
        let t = (2.0 * d / self.width - 1.0).abs();
        if t >= 1.0 { 0.0 } else { self.height * (1.0 - t * t).sqrt() }
    }
}

/// A lip around a lowered face: the lip rises to `lip`, rounded over
/// `round` at the outside, flat for `top`, then slopes down over `slope` to
/// the face at `face`.
#[derive(Clone, Copy, Debug)]
struct Recess {
    lip: f64,
    face: f64,
    round: f64,
    top: f64,
    slope: f64,
}

impl Recess {
    /// Height at distance `d` inside the footprint's edge.
    fn height(&self, d: f64) -> f64 {
        if d < 0.0 {
            return 0.0;
        }
        let r = self.round;
        if d < r {
            return self.lip - r + (r * r - (r - d) * (r - d)).sqrt();
        }
        let t = (d - r - self.top) / self.slope;
        self.lip - (self.lip - self.face) * smoothstep(t)
    }

    /// Where the face starts, measured in from the footprint's edge.
    fn face_start(&self) -> f64 {
        self.round + self.top + self.slope
    }
}

impl Default for Params {
    fn default() -> Self {
        Self {
            name: "nine_slice".into(),
            half: 11.25,
            corner: 4.0,
            raised_height: 2.0,
            raised_round: 1.4,
            pressed: Recess { lip: 1.5, face: 0.5, round: 0.7, top: 0.5, slope: 1.1 },
            field: Recess { lip: 1.0, face: 0.2, round: 0.5, top: 0.3, slope: 0.7 },
            led_y: -8.0,
            led_half: 0.35,
            led_inset: 3.5,
            arrow_half_width: 2.8,
            arrow_half_height: 1.4,
            arrow_stroke: 0.85,
            frame: Frame { half: 10.75, corner: 4.5, width: 2.5, height: 1.8 },
            resolution: 8.0,
        }
    }
}

impl Params {
    fn parse(args: impl Iterator<Item = String>) -> Result<(PathBuf, Self), String> {
        let mut p = Self::default();
        let dir = parse_options(args, |key, value| p.set(key, value))?;
        p.check()?;
        Ok((dir, p))
    }

    fn set(&mut self, key: &str, value: &str) -> Result<(), String> {
        let num = || number(key, value);
        let p = self;
        match key {
            "name" => p.name = value.to_string(),
            "half" => p.half = num()?,
            "corner" => p.corner = num()?,
            "raised-height" => p.raised_height = num()?,
            "raised-round" => p.raised_round = num()?,
            "pressed-lip" => p.pressed.lip = num()?,
            "pressed-face" => p.pressed.face = num()?,
            "field-lip" => p.field.lip = num()?,
            "field-face" => p.field.face = num()?,
            "led-y" => p.led_y = num()?,
            "led-half" => p.led_half = num()?,
            "led-inset" => p.led_inset = num()?,
            "arrow-half-width" => p.arrow_half_width = num()?,
            "arrow-half-height" => p.arrow_half_height = num()?,
            "arrow-stroke" => p.arrow_stroke = num()?,
            "frame-half" => p.frame.half = num()?,
            "frame-corner" => p.frame.corner = num()?,
            "frame-width" => p.frame.width = num()?,
            "frame-height" => p.frame.height = num()?,
            "resolution" => p.resolution = num()?,
            _ => return Err(format!("unknown option --{key}")),
        }
        Ok(())
    }

    fn check(&self) -> Result<(), String> {
        if self.half > 12.0 || self.frame.half > 12.0 {
            return Err("--half and --frame-half must fit the 24 × 24 canvas (at most 12)".into());
        }
        // Everything that isn't uniform along an edge must stay in the 6 px
        // caps: the rounded corners, and the LED strip's ends.
        let cap_edge = 12.0 - 6.0;
        if 12.0 - self.half + self.corner > 6.0 || 12.0 - self.frame.half + self.frame.corner > 6.0 {
            return Err("the rounded corners must fit in the 6 px caps".into());
        }
        if 12.0 - self.frame.half + self.frame.width > 6.0 {
            return Err("--frame-width must keep the rim in the 6 px caps".into());
        }
        if self.half - self.led_inset < cap_edge {
            return Err("--led-inset must keep the LED's ends in the caps".into());
        }
        if self.led_y + self.led_half > -cap_edge {
            return Err("--led-y must keep the LED in the bottom cap".into());
        }
        if self.raised_round >= self.raised_height {
            return Err("--raised-round must be below --raised-height".into());
        }
        for (name, r) in [("pressed", &self.pressed), ("field", &self.field)] {
            if r.face >= r.lip {
                return Err(format!("the {name} face must be below its lip"));
            }
        }
        if -self.led_y > self.half - self.pressed.face_start() {
            return Err("--led-y must put the LED on the pushed-in face".into());
        }
        Ok(())
    }

    fn inside(&self, x: f64, y: f64) -> f64 {
        rounded_rect_inside(self.half, self.half, self.corner, x, y)
    }

    fn touches(&self, corners: [(f64, f64); 4]) -> bool {
        corners.iter().any(|&(x, y)| self.inside(x, y) >= 0.0)
    }

    fn grid(&self) -> Grid {
        Grid::centred(self.half, self.half, 1.0 / self.resolution)
    }
}

/// Height of the raised button at distance `d` inside its edge: a flat top
/// with a quarter-round edge down to a short wall.
fn raised_height(p: &Params, d: f64) -> f64 {
    if d < 0.0 {
        return 0.0;
    }
    let e = p.raised_round;
    let edge = if d < e { (e * e - (e - d) * (e - d)).sqrt() - e } else { 0.0 };
    p.raised_height + edge
}

fn raised(p: &Params, mtllib: &str) -> String {
    let mut obj = ObjWriter::new("Raised button", SOURCE, mtllib, &format!("{}_face", p.name));
    let field = obj.height_field(&p.grid(), |x, y| raised_height(p, p.inside(x, y)));
    field.faces(&mut obj, |c| p.touches(c));
    obj.finish()
}

fn pressed(p: &Params, mtllib: &str) -> String {
    let mut obj = ObjWriter::new("Pushed-in button", SOURCE, mtllib, &format!("{}_pressed", p.name));
    let field = obj.height_field(&p.grid(), |x, y| p.pressed.height(p.inside(x, y)));
    field.faces(&mut obj, |c| p.touches(c));
    obj.finish()
}

/// The combo box's field: the lip in the lip material, the face (where the
/// text goes) in the dark field material.
fn field(p: &Params, mtllib: &str) -> String {
    let mut obj = ObjWriter::new("Combo box field", SOURCE, mtllib, &format!("{}_lip", p.name));
    let field = obj.height_field(&p.grid(), |x, y| p.field.height(p.inside(x, y)));
    let face_start = p.field.round + p.field.top + p.field.slope * 0.5;
    let centre_depth = |c: [(f64, f64); 4]| p.inside((c[0].0 + c[3].0) * 0.5, (c[0].1 + c[3].1) * 0.5);
    field.faces(&mut obj, |c| p.touches(c) && centre_depth(c) < face_start);
    obj.usemtl(&format!("{}_field", p.name));
    field.faces(&mut obj, |c| p.touches(c) && centre_depth(c) >= face_start);
    obj.finish()
}

/// A flat strip with rounded ends, just above the pushed-in face.
fn led(p: &Params, mtllib: &str) -> String {
    let mut obj = ObjWriter::new("Button LED", SOURCE, mtllib, &format!("{}_led", p.name));
    let half_length = p.half - p.led_inset;
    let mut grid = Grid::centred(half_length, p.led_half, 1.0 / (2.0 * p.resolution));
    grid.y0 += p.led_y;
    let inside = |x: f64, y: f64| rounded_rect_inside(half_length, p.led_half, p.led_half, x, y - p.led_y);
    let z = p.pressed.face + 0.03;
    let field = obj.height_field(&grid, |_, _| z);
    field.faces(&mut obj, |c| c.iter().all(|&(x, y)| inside(x, y) >= -0.02));
    obj.finish()
}

/// The panel frame's rim. Only faces on the rim are written; the middle and
/// the outside are left empty (transparent).
fn frame(p: &Params, mtllib: &str) -> String {
    let f = p.frame;
    let mut obj = ObjWriter::new("Panel frame", SOURCE, mtllib, &format!("{}_frame", p.name));
    let grid = Grid::centred(f.half, f.half, 1.0 / p.resolution);
    let field = obj.height_field(&grid, |x, y| f.height(f.inside(x, y)));
    field.faces(&mut obj, |c| c.iter().any(|&(x, y)| f.height(f.inside(x, y)) > 0.0));
    obj.finish()
}

/// Distance from `(x, y)` to the chevron's centre line, which points down:
/// from the upper left to the bottom middle to the upper right.
fn chevron_distance(p: &Params, x: f64, y: f64) -> f64 {
    let (w, h) = (p.arrow_half_width, p.arrow_half_height);
    let to_segment = |(ax, ay): (f64, f64), (bx, by): (f64, f64)| {
        let (dx, dy) = (bx - ax, by - ay);
        let t = (((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
        (x - ax - t * dx).hypot(y - ay - t * dy)
    };
    to_segment((-w, h), (0.0, -h)).min(to_segment((0.0, -h), (w, h)))
}

/// The arrow as a round tube along the chevron.
fn arrow(p: &Params, mtllib: &str) -> String {
    let mut obj = ObjWriter::new("Combo box arrow", SOURCE, mtllib, &format!("{}_arrow", p.name));
    let s = p.arrow_stroke;
    let grid = Grid::centred(p.arrow_half_width + s, p.arrow_half_height + s, 1.0 / (2.0 * p.resolution));
    let height = |x: f64, y: f64| {
        let d = chevron_distance(p, x, y);
        if d < s { (s * s - d * d).sqrt() } else { 0.0 }
    };
    let field = obj.height_field(&grid, height);
    field.faces(&mut obj, |c| c.iter().any(|&(x, y)| chevron_distance(p, x, y) <= s));
    obj.finish()
}

/// The knob's palette, as linear sRGB: the button the knob body's dark
/// grey, darker pushed in; the combo field near black (so white text reads
/// and it looks recessed) inside a bezel-grey lip; the LED and the arrow
/// the pointer's light grey, the LED glowing.
fn mtl(p: &Params) -> String {
    let n = &p.name;
    format!(
        "# 9-slice control materials, generated by {SOURCE}
newmtl {n}_face
Ka 0.0065 0.008 0.009
Kd 0.036 0.046 0.051
Ks 0.55 0.58 0.6
Ns 40
Ir 0.06

newmtl {n}_pressed
Ka 0.005 0.006 0.007
Kd 0.024 0.031 0.034
Ks 0.3 0.32 0.34
Ns 40
Ir 0.04

newmtl {n}_led
Ka 0.8 0.82 0.85
Kd 0.2 0.2 0.2
Ks 0.5 0.5 0.5
Ns 60
Ir 0.0

newmtl {n}_lip
Ka 0.008 0.0095 0.0105
Kd 0.056 0.068 0.074
Ks 0.3 0.32 0.34
Ns 30
Ir 0.04

newmtl {n}_field
Ka 0.003 0.004 0.0045
Kd 0.009 0.012 0.013
Ks 0.1 0.1 0.1
Ns 20
Ir 0.0

newmtl {n}_frame
Ka 0.008 0.0095 0.0105
Kd 0.056 0.068 0.074
Ks 0.45 0.48 0.5
Ns 40
Ir 0.04

newmtl {n}_arrow
Ka 0.03 0.035 0.04
Kd 0.54 0.63 0.67
Ks 0.5 0.5 0.5
Ns 60
Ir 0.0
"
    )
}

fn main() {
    let (dir, p) = match Params::parse(std::env::args().skip(1)) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(2);
        }
    };
    let mtllib = format!("{}.mtl", p.name);
    let files = [
        (mtllib.clone(), mtl(&p)),
        (format!("{}_raised.obj", p.name), raised(&p, &mtllib)),
        (format!("{}_pressed.obj", p.name), pressed(&p, &mtllib)),
        (format!("{}_led.obj", p.name), led(&p, &mtllib)),
        (format!("{}_field.obj", p.name), field(&p, &mtllib)),
        (format!("{}_arrow.obj", p.name), arrow(&p, &mtllib)),
        (format!("{}_frame.obj", p.name), frame(&p, &mtllib)),
    ];
    if let Err(e) = write_files(&dir, &files) {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}
