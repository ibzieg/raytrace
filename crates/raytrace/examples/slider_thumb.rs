//! Generates the meshes for a linear slider's thumb (a fader cap), for the
//! plugin graphics spec's `slider-thumb` and `slider-thumb-accent`:
//!
//! - `<name>.obj`: a rounded block with a groove across its middle and a
//!   slightly concave top
//! - `<name>_accent.obj`: a thin strip lying in the groove, for the accent
//!   colour mask (an LED line)
//!
//! ```sh
//! cargo run -p raytrace --example slider_thumb -- assets/objects
//! ```
//!
//! Units are canvas pixels at 1x: the 24 × 12 canvas spans -12..12 in X
//! and -6..6 in Y, the thumb sits on z = 0 facing +Z, and the slider runs
//! along Y. The block is a height field sampled finely, which is all a
//! camera looking straight down sees; its sides are near vertical steps.

use std::fmt::Write as _;
use std::path::PathBuf;

#[derive(Clone, Debug)]
struct Params {
    name: String,
    /// Half the footprint's width (X) and height (Y).
    half_width: f64,
    half_height: f64,
    corner: f64,
    height: f64,
    /// Radius of the rounded top edge.
    edge_round: f64,
    /// How much the top sinks in the middle across Y.
    concave: f64,
    /// Groove across the middle: depth, half width of its flat floor, half
    /// width at the top, and how far from the ends it stops.
    groove_depth: f64,
    groove_floor: f64,
    groove_width: f64,
    groove_end: f64,
    /// The accent strip's half width (in the groove floor).
    accent_width: f64,
    /// Grid samples per pixel.
    resolution: f64,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            name: "slider_thumb".into(),
            half_width: 10.5,
            half_height: 4.0,
            corner: 2.0,
            height: 3.5,
            edge_round: 1.6,
            concave: 0.6,
            groove_depth: 0.6,
            groove_floor: 0.4,
            groove_width: 1.0,
            groove_end: 2.2,
            accent_width: 0.35,
            resolution: 8.0,
        }
    }
}

impl Params {
    fn parse(args: impl Iterator<Item = String>) -> Result<(PathBuf, Self), String> {
        let mut p = Self::default();
        let mut dir = None;
        let mut args = args.peekable();
        while let Some(arg) = args.next() {
            let Some(key) = arg.strip_prefix("--") else {
                dir = Some(PathBuf::from(arg));
                continue;
            };
            let value = args.next().ok_or_else(|| format!("--{key} needs a value"))?;
            let num = || value.parse::<f64>().map_err(|e| format!("--{key} {value}: {e}"));
            match key {
                "name" => p.name = value.clone(),
                "half-width" => p.half_width = num()?,
                "half-height" => p.half_height = num()?,
                "corner" => p.corner = num()?,
                "height" => p.height = num()?,
                "edge-round" => p.edge_round = num()?,
                "concave" => p.concave = num()?,
                "groove-depth" => p.groove_depth = num()?,
                "groove-floor" => p.groove_floor = num()?,
                "groove-width" => p.groove_width = num()?,
                "groove-end" => p.groove_end = num()?,
                "accent-width" => p.accent_width = num()?,
                "resolution" => p.resolution = num()?,
                _ => return Err(format!("unknown option --{key}")),
            }
        }
        if p.half_width > 12.0 || p.half_height > 6.0 {
            eprintln!("warning: the thumb is larger than the 24 × 12 canvas");
        }
        if p.edge_round >= p.height || p.corner > p.half_height {
            return Err("--edge-round must be below --height and --corner within --half-height".into());
        }
        if p.groove_floor >= p.groove_width {
            return Err("--groove-floor must be narrower than --groove-width".into());
        }
        Ok((dir.unwrap_or_else(|| PathBuf::from(".")), p))
    }
}

fn smoothstep(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Distance inside the rounded-rectangle footprint (negative outside).
fn inside(p: &Params, x: f64, y: f64) -> f64 {
    let (qx, qy) = (x.abs() - p.half_width + p.corner, y.abs() - p.half_height + p.corner);
    -(qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - p.corner)
}

/// How deep the groove is at `(x, y)`, as a fraction of its depth.
fn groove(p: &Params, x: f64, y: f64) -> f64 {
    let across = 1.0 - smoothstep((y.abs() - p.groove_floor) / (p.groove_width - p.groove_floor));
    let along = smoothstep((p.half_width - p.groove_end - x.abs()) / 0.6);
    across * along
}

/// Height of the cap's surface; 0 outside the footprint.
fn height(p: &Params, x: f64, y: f64) -> f64 {
    let d = inside(p, x, y);
    if d < 0.0 {
        return 0.0;
    }
    let e = p.edge_round;
    let edge = if d < e { (e * e - (e - d) * (e - d)).sqrt() - e } else { 0.0 };
    let v = (y / p.half_height).clamp(-1.0, 1.0);
    let dish = p.concave * (1.0 - v * v) * smoothstep(d / (2.0 * e));
    p.height + edge - dish - p.groove_depth * groove(p, x, y)
}

struct Obj {
    text: String,
    vertices: usize,
}

impl Obj {
    fn new(header: &str, mtllib: &str, material: &str) -> Self {
        let mut text = String::new();
        writeln!(text, "# {header}, generated by crates/raytrace/examples/slider_thumb.rs").unwrap();
        writeln!(text, "mtllib {mtllib}\nusemtl {material}").unwrap();
        Self { text, vertices: 0 }
    }

    fn vertex(&mut self, x: f64, y: f64, z: f64) -> usize {
        writeln!(self.text, "v {x:.4} {y:.4} {z:.4}").unwrap();
        self.vertices += 1;
        self.vertices
    }

    /// Quad a-b-c-d, counter-clockwise seen from its front.
    fn quad(&mut self, a: usize, b: usize, c: usize, d: usize) {
        writeln!(self.text, "f {a} {b} {c}\nf {a} {c} {d}").unwrap();
    }
}

/// The cap as a height field over a grid covering its footprint, keeping
/// only cells that touch it.
fn thumb(p: &Params, mtllib: &str) -> String {
    let mut obj = Obj::new("Slider thumb", mtllib, &p.name);
    let step = 1.0 / p.resolution;
    let (nx, ny) =
        ((2.0 * (p.half_width + step) / step).ceil() as usize, (2.0 * (p.half_height + step) / step).ceil() as usize);
    let (x0, y0) = (-(nx as f64) * step * 0.5, -(ny as f64) * step * 0.5);
    let mut ids = vec![0usize; (nx + 1) * (ny + 1)];
    for j in 0..=ny {
        for i in 0..=nx {
            let (x, y) = (x0 + i as f64 * step, y0 + j as f64 * step);
            ids[j * (nx + 1) + i] = obj.vertex(x, y, height(p, x, y));
        }
    }
    let id = |i: usize, j: usize| ids[j * (nx + 1) + i];
    for j in 0..ny {
        for i in 0..nx {
            let touches = [(i, j), (i + 1, j), (i, j + 1), (i + 1, j + 1)]
                .iter()
                .any(|&(a, b)| inside(p, x0 + a as f64 * step, y0 + b as f64 * step) >= 0.0);
            if touches {
                obj.quad(id(i, j), id(i + 1, j), id(i + 1, j + 1), id(i, j + 1));
            }
        }
    }
    obj.text
}

/// A flat strip just above the groove's floor.
fn accent(p: &Params, mtllib: &str) -> String {
    let mut obj = Obj::new("Slider thumb accent line", mtllib, &format!("{}_accent", p.name));
    let half = p.half_width - p.groove_end - 0.3;
    let z = height(p, 0.0, 0.0) + 0.02;
    let n = 32;
    let row = |obj: &mut Obj, y: f64| -> Vec<usize> {
        (0..=n).map(|i| obj.vertex(-half + 2.0 * half * i as f64 / n as f64, y, z)).collect()
    };
    let (a, b) = (row(&mut obj, -p.accent_width), row(&mut obj, p.accent_width));
    for i in 0..n {
        obj.quad(a[i], a[i + 1], b[i + 1], b[i]);
    }
    obj.text
}

/// The knob's materials: the body's dark chrome for the cap, and a glowing
/// tip material for the accent line (see the knob example).
fn mtl(p: &Params) -> String {
    let n = &p.name;
    format!(
        "# Slider thumb materials, generated by crates/raytrace/examples/slider_thumb.rs
newmtl {n}
Ka 0.006 0.007 0.008
Kd 0.02 0.026 0.028
Ks 0.7 0.72 0.75
Ns 28
Ir 0.06

newmtl {n}_accent
Ka 0.8 0.82 0.85
Kd 0.2 0.2 0.2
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
        (format!("{}.obj", p.name), thumb(&p, &mtllib)),
        (format!("{}_accent.obj", p.name), accent(&p, &mtllib)),
    ];
    for (name, text) in files {
        let path = dir.join(&name);
        if let Err(e) = std::fs::write(&path, text) {
            eprintln!("error: writing {}: {e}", path.display());
            std::process::exit(1);
        }
        println!("wrote {}", path.display());
    }
}
