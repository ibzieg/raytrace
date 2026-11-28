//! Generates the meshes for an LED push-button toggle, for the plugin
//! graphics spec's `toggle-off`, `toggle-on` and `toggle-on-accent`:
//!
//! - `<name>_bezel.obj`: a dark floor in a moat with a bevelled bezel, like
//!   the knob's value ring
//! - `<name>_cap.obj`: the button, a short lathed cap with rounded edges
//! - `<name>_lens.obj`: a domed LED lens set into the top of the cap
//!
//! ```sh
//! cargo run -p raytrace --example toggle -- assets/objects
//! ```
//!
//! Units are canvas pixels at 1x: the 24 × 24 canvas spans -12..12 in X and
//! Y, and the button sits on z = 0 facing +Z. The spec keeps the visible
//! part within about 16 × 16, so the bezel ends at radius 8; the rest is room
//! for the glow and shadow. Scenes press the button by moving the cap and
//! lens down, and light the LED by giving the lens a glowing material.

use std::f64::consts::FRAC_PI_2;
use std::path::PathBuf;

use raytrace::meshgen::{ObjWriter, number, parse_options, smoothstep, write_files};

const SOURCE: &str = "crates/raytrace/examples/toggle.rs";

#[derive(Clone, Debug)]
struct Params {
    name: String,
    cap_radius: f64,
    cap_height: f64,
    cap_round: f64,
    lens_radius: f64,
    /// How far the lens's dome rises above the cap's top.
    lens_dome: f64,
    /// The bezel: floor from `floor_inner`, wall from `wall_start` to
    /// `wall_end` rising `bezel_height`, lip, and outer edge at `outer`.
    floor_inner: f64,
    wall_start: f64,
    wall_end: f64,
    outer: f64,
    bezel_height: f64,
    segments: usize,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            name: "toggle".into(),
            cap_radius: 5.0,
            cap_height: 3.2,
            cap_round: 1.2,
            lens_radius: 2.4,
            lens_dome: 0.35,
            floor_inner: 3.0,
            wall_start: 5.9,
            wall_end: 6.7,
            outer: 8.0,
            bezel_height: 2.0,
            segments: 192,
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
            "cap-radius" => p.cap_radius = num()?,
            "cap-height" => p.cap_height = num()?,
            "cap-round" => p.cap_round = num()?,
            "lens-radius" => p.lens_radius = num()?,
            "lens-dome" => p.lens_dome = num()?,
            "floor-inner" => p.floor_inner = num()?,
            "wall-start" => p.wall_start = num()?,
            "wall-end" => p.wall_end = num()?,
            "outer" => p.outer = num()?,
            "bezel-height" => p.bezel_height = num()?,
            "segments" => p.segments = num()? as usize,
            _ => return Err(format!("unknown option --{key}")),
        }
        Ok(())
    }

    fn check(&self) -> Result<(), String> {
        if self.outer > 8.5 {
            eprintln!("warning: the bezel reaches radius {}, past the spec's 16 × 16 visible area", self.outer);
        }
        if self.cap_radius >= self.wall_start {
            return Err("--cap-radius must be inside --wall-start".into());
        }
        if self.lens_radius >= self.cap_radius - self.cap_round {
            return Err("--lens-radius must fit inside the cap's flat top".into());
        }
        if !(self.floor_inner < self.wall_start && self.wall_start < self.wall_end && self.wall_end < self.outer) {
            return Err("the bezel needs floor-inner < wall-start < wall-end < outer".into());
        }
        Ok(())
    }
}

/// Floor, then the moat's wall rising to a rounded lip and falling back.
fn bezel(p: &Params, mtllib: &str) -> String {
    let mut obj = ObjWriter::new("Toggle bezel", SOURCE, mtllib, &format!("{}_floor", p.name));
    obj.lathe(&[(p.floor_inner, 0.0), (p.wall_start, 0.0)], p.segments);
    obj.usemtl(&format!("{}_bezel", p.name));
    let h = p.bezel_height;
    let lip_end = p.wall_end + (p.outer - p.wall_end) * 0.4;
    let n = 20;
    let mut profile = Vec::new();
    for i in 0..=n {
        let t = i as f64 / n as f64;
        profile.push((p.wall_start + (p.wall_end - p.wall_start) * t, h * smoothstep(t)));
    }
    profile.push((lip_end, h));
    for i in 1..=n {
        let t = i as f64 / n as f64;
        profile.push((lip_end + (p.outer - lip_end) * t, h * (1.0 - smoothstep(t))));
    }
    obj.lathe(&profile, p.segments);
    obj.finish()
}

/// The cap: a flat top around the lens, a rounded edge and a side wall down
/// to the floor (and a little below, so pressing it in leaves no gap).
fn cap(p: &Params, mtllib: &str) -> String {
    let mut obj = ObjWriter::new("Toggle cap", SOURCE, mtllib, &format!("{}_cap", p.name));
    let rim = p.cap_radius - p.cap_round;
    let top = p.cap_height;
    let mut profile = vec![(p.lens_radius - 0.2, top), (rim, top)];
    let n = 16;
    for i in 1..=n {
        let a = FRAC_PI_2 * i as f64 / n as f64;
        profile.push((rim + p.cap_round * a.sin(), top - p.cap_round + p.cap_round * a.cos()));
    }
    profile.push((p.cap_radius, -1.0));
    obj.lathe(&profile, p.segments);
    obj.finish()
}

/// A shallow dome over the lens, meeting the cap's top at its rim.
fn lens(p: &Params, mtllib: &str) -> String {
    let mut obj = ObjWriter::new("Toggle LED lens", SOURCE, mtllib, &format!("{}_lens", p.name));
    let n = 24;
    let profile: Vec<(f64, f64)> = (0..=n)
        .map(|i| {
            let u = i as f64 / n as f64;
            (p.lens_radius * u, p.cap_height + p.lens_dome * (1.0 - u * u).sqrt())
        })
        .collect();
    obj.lathe(&profile, p.segments);
    obj.finish()
}

/// The knob's palette, as linear sRGB. The lens is dark smoked glass when
/// off; the "on" scene replaces `<name>_lens` with a glowing material.
fn mtl(p: &Params) -> String {
    let n = &p.name;
    format!(
        "# Toggle materials, generated by crates/raytrace/examples/toggle.rs
newmtl {n}_cap
Ka 0.0065 0.008 0.009
Kd 0.036 0.046 0.051
Ks 0.45 0.48 0.5
Ns 40
Ir 0.06

newmtl {n}_lens
Ka 0.006 0.008 0.009
Kd 0.03 0.04 0.045
Ks 0.9 0.9 0.9
Ns 90
Ir 0.1

newmtl {n}_floor
Ka 0.002 0.002 0.003
Kd 0.005 0.006 0.007
Ks 0.05 0.05 0.05
Ns 10
Ir 0.0

newmtl {n}_bezel
Ka 0.008 0.0095 0.0105
Kd 0.056 0.068 0.074
Ks 0.3 0.32 0.34
Ns 30
Ir 0.04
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
        (format!("{}_bezel.obj", p.name), bezel(&p, &mtllib)),
        (format!("{}_cap.obj", p.name), cap(&p, &mtllib)),
        (format!("{}_lens.obj", p.name), lens(&p, &mtllib)),
    ];
    if let Err(e) = write_files(&dir, &files) {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}
