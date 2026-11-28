//! Generates the meshes for a rotary knob, one OBJ per layer of the plugin
//! graphics spec, so each can be rendered or masked on its own:
//!
//! - `<name>_body.obj`: a lathed body (dished top, rounded edge, side wall,
//!   skirt), rotation symmetric unless `--flutes` cuts grips into the side
//! - `<name>_pointer.obj`: a raised line hugging the body's surface
//! - `<name>_ring.obj`: the dark floor of the value ring; with
//!   `--bezel-height`, a moat with a bevelled bezel around it
//! - `<name>_accent.obj`: with `--accent-tip L`, the outer L pixels of the
//!   pointer as a separate piece, for the accent colour mask
//!
//! ```sh
//! cargo run -p raytrace --example knob -- assets/objects
//! cargo run -p raytrace --example knob -- assets/objects --name knob_fluted --flutes 24
//! ```
//!
//! Units are canvas pixels at 1x: the 64 × 64 canvas spans -32..32 in X and
//! Y, the knob sits on z = 0 facing +Z, and the pointer points along +Y
//! (12 o'clock). The spec's limits: body within radius 22, value ring band
//! at radius 24–27 left plain, pointer from about radius 6 to 21.

use std::f64::consts::{FRAC_PI_2, TAU};
use std::fmt::Write as _;
use std::path::PathBuf;

/// Knob shape; every length is in canvas pixels.
#[derive(Clone, Debug)]
struct Params {
    name: String,
    /// Radius of the main body's side wall.
    body_radius: f64,
    /// Height of the top face's rim above the base.
    height: f64,
    /// Radius of the rounded edge between the top face and the side wall.
    edge_round: f64,
    /// How far the centre of the top face sinks below its rim (concave dish).
    dish: f64,
    /// Outer radius of the skirt at the base; 0 = no skirt.
    skirt_radius: f64,
    skirt_height: f64,
    /// Grips cut into the side wall; 0 = smooth.
    flutes: usize,
    flute_depth: f64,
    pointer_inner: f64,
    pointer_outer: f64,
    pointer_width: f64,
    /// How far the pointer stands off the surface.
    pointer_raise: f64,
    /// Length of the pointer's outer end split off as the accent piece;
    /// 0 = none.
    accent_tip: f64,
    /// Value ring floor; inner = outer = 0 leaves the ring out.
    ring_inner: f64,
    ring_outer: f64,
    /// A raised bezel outside the ring, making it a moat; 0 = flat ring.
    bezel_height: f64,
    /// Where the bezel's inner wall ends and its lip ends.
    bezel_wall: f64,
    bezel_outer: f64,
    /// Concentric machining rings on the top face; 0 = smooth.
    top_rings: usize,
    top_ring_depth: f64,
    /// Segments around the axis.
    segments: usize,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            name: "knob".into(),
            body_radius: 17.0,
            height: 9.0,
            edge_round: 2.5,
            dish: 0.5,
            skirt_radius: 21.5,
            skirt_height: 2.5,
            flutes: 0,
            flute_depth: 0.8,
            pointer_inner: 6.0,
            pointer_outer: 21.0,
            pointer_width: 3.0,
            pointer_raise: 0.25,
            accent_tip: 0.0,
            ring_inner: 24.0,
            ring_outer: 27.0,
            bezel_height: 0.0,
            bezel_wall: 28.4,
            bezel_outer: 29.8,
            top_rings: 0,
            top_ring_depth: 0.1,
            segments: 256,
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
                "body-radius" => p.body_radius = num()?,
                "height" => p.height = num()?,
                "edge-round" => p.edge_round = num()?,
                "dish" => p.dish = num()?,
                "skirt-radius" => p.skirt_radius = num()?,
                "skirt-height" => p.skirt_height = num()?,
                "flutes" => p.flutes = num()? as usize,
                "flute-depth" => p.flute_depth = num()?,
                "pointer-inner" => p.pointer_inner = num()?,
                "pointer-outer" => p.pointer_outer = num()?,
                "pointer-width" => p.pointer_width = num()?,
                "pointer-raise" => p.pointer_raise = num()?,
                "accent-tip" => p.accent_tip = num()?,
                "ring-inner" => p.ring_inner = num()?,
                "ring-outer" => p.ring_outer = num()?,
                "bezel-height" => p.bezel_height = num()?,
                "bezel-wall" => p.bezel_wall = num()?,
                "bezel-outer" => p.bezel_outer = num()?,
                "top-rings" => p.top_rings = num()? as usize,
                "top-ring-depth" => p.top_ring_depth = num()?,
                "segments" => p.segments = num()? as usize,
                _ => return Err(format!("unknown option --{key}")),
            }
        }
        p.check()?;
        Ok((dir.unwrap_or_else(|| PathBuf::from(".")), p))
    }

    fn check(&self) -> Result<(), String> {
        let outer = self.body_radius.max(self.skirt_radius);
        if outer > 22.0 {
            eprintln!("warning: knob reaches radius {outer}, past the spec's 22");
        }
        if self.edge_round <= 0.0 || self.edge_round >= self.body_radius {
            return Err("--edge-round must be between 0 and the body radius".into());
        }
        let top_of_skirt = if self.has_skirt() { self.skirt_height } else { 0.0 };
        if self.height - self.edge_round <= top_of_skirt + 0.5 {
            return Err("--height leaves no side wall above the skirt".into());
        }
        if self.has_skirt() && self.skirt_height <= 0.0 {
            return Err("--skirt-height must be positive".into());
        }
        if self.segments < 16 {
            return Err("--segments must be at least 16".into());
        }
        Ok(())
    }

    fn has_skirt(&self) -> bool {
        self.skirt_radius > self.body_radius + 0.5
    }
}

/// A point of the lathe profile: radius, height, and how much flutes cut it
/// (1 on the side wall, fading to 0 at its ends).
#[derive(Clone, Copy, Debug)]
struct ProfilePoint {
    r: f64,
    z: f64,
    flute: f64,
}

/// The body's outline from the centre of the top face outward and down to
/// the base, densely sampled so smooth shading follows the curves.
fn profile_fn(p: &Params) -> Vec<ProfilePoint> {
    let mut pts = Vec::new();
    let mut push = |r: f64, z: f64, flute: f64| pts.push(ProfilePoint { r, z, flute });
    let rim = p.body_radius - p.edge_round;
    let top = p.height;

    // Dished top: a shallow paraboloid meeting the rim tangentially enough
    // for smooth shading (the rounded edge starts flat), with optional
    // machining rings that fade out before the rim.
    let n = if p.top_rings > 0 { 48 + p.top_rings * 24 } else { 48 };
    for i in 0..=n {
        let r = rim * i as f64 / n as f64;
        let u = r / rim;
        let mut z = top - p.dish * (1.0 - u * u).powi(2);
        if p.top_rings > 0 {
            let wave = 0.5 * (1.0 - (TAU * u * p.top_rings as f64).cos());
            let fade = ((1.0 - u) / 0.1).clamp(0.0, 1.0);
            z -= p.top_ring_depth * wave * fade;
        }
        push(r, z, 0.0);
    }
    // Rounded edge: a quarter circle from the rim down onto the side wall.
    let (cr, cz) = (rim, top - p.edge_round);
    let n = 24;
    for i in 1..=n {
        let a = FRAC_PI_2 * i as f64 / n as f64;
        let fade = i as f64 / n as f64;
        push(cr + p.edge_round * a.sin(), cz + p.edge_round * a.cos(), fade * fade);
    }
    // Side wall, sampled so flutes bend smoothly along it.
    let bottom = if p.has_skirt() { p.skirt_height } else { 0.0 };
    let foot = 0.6_f64.min((cz - bottom) / 3.0);
    let n = 12;
    for i in 1..=n {
        let z = cz - (cz - bottom - foot) * i as f64 / n as f64;
        push(p.body_radius, z, 1.0);
    }
    if !p.has_skirt() {
        push(p.body_radius, 0.0, 1.0);
        return pts;
    }
    // A small fillet into the skirt's top ledge.
    let n = 8;
    for i in 1..=n {
        let a = FRAC_PI_2 * i as f64 / n as f64;
        let fade = 1.0 - i as f64 / n as f64;
        push(p.body_radius + foot * (1.0 - a.cos()), bottom + foot * (1.0 - a.sin()), fade);
    }
    // Ledge, then a rounded skirt edge down to the base.
    let round = (p.skirt_height * 0.6).min((p.skirt_radius - p.body_radius - foot) * 0.5);
    push(p.skirt_radius - round, bottom, 0.0);
    let (cr, cz) = (p.skirt_radius - round, bottom - round);
    let n = 16;
    for i in 1..=n {
        let a = FRAC_PI_2 * i as f64 / n as f64;
        push(cr + round * a.sin(), cz + round * a.cos(), 0.0);
    }
    push(p.skirt_radius, 0.0, 0.0);
    pts
}

/// Radius scale at angle `theta` for a point with flute weight `w`: rounded
/// scallops, `flute_depth` deep at their centres.
fn flute_scale(p: &Params, theta: f64, w: f64, r: f64) -> f64 {
    if p.flutes == 0 || w == 0.0 {
        return 1.0;
    }
    let phase = (theta * p.flutes as f64).cos(); // 1 at the centre of a ridge
    let groove = ((1.0 - phase) * 0.5).powf(1.5);
    1.0 - w * p.flute_depth * groove / r
}

/// OBJ text being assembled, with 1-based vertex numbering.
struct Obj {
    text: String,
    vertices: usize,
}

impl Obj {
    fn new(header: &str, mtllib: &str, material: &str) -> Self {
        let mut text = String::new();
        writeln!(text, "# {header}, generated by crates/raytrace/examples/knob.rs").unwrap();
        writeln!(text, "mtllib {mtllib}\nusemtl {material}").unwrap();
        Self { text, vertices: 0 }
    }

    fn usemtl(&mut self, material: &str) {
        writeln!(self.text, "usemtl {material}").unwrap();
    }

    /// Lathes `profile` ((r, z) pairs, running outward) around Z into an
    /// open surface facing up and out.
    fn lathe(&mut self, profile: &[(f64, f64)], segments: usize) {
        let rings: Vec<Vec<usize>> = profile
            .iter()
            .map(|&(r, z)| {
                (0..segments)
                    .map(|j| {
                        let a = TAU * j as f64 / segments as f64;
                        self.vertex(r * a.cos(), r * a.sin(), z)
                    })
                    .collect()
            })
            .collect();
        for w in rings.windows(2) {
            for j in 0..segments {
                let k = (j + 1) % segments;
                self.quad(w[0][j], w[1][j], w[1][k], w[0][k]);
            }
        }
    }

    fn vertex(&mut self, x: f64, y: f64, z: f64) -> usize {
        writeln!(self.text, "v {x:.5} {y:.5} {z:.5}").unwrap();
        self.vertices += 1;
        self.vertices
    }

    fn tri(&mut self, a: usize, b: usize, c: usize) {
        writeln!(self.text, "f {a} {b} {c}").unwrap();
    }

    /// Quad a-b-c-d, counter-clockwise seen from its front.
    fn quad(&mut self, a: usize, b: usize, c: usize, d: usize) {
        self.tri(a, b, c);
        self.tri(a, c, d);
    }
}

/// Lathes `profile` around Z. Profile points run outward and downward, so
/// with angle increasing counter-clockwise (seen from +Z) the faces below
/// face outward.
fn body(p: &Params, profile: &[ProfilePoint], mtllib: &str) -> String {
    let mut obj = Obj::new("Knob body", mtllib, &format!("{}_body", p.name));
    let seg = p.segments;
    let theta = |j: usize| TAU * j as f64 / seg as f64;
    let centre = obj.vertex(0.0, 0.0, profile[0].z);
    // rings[i][j]: profile point i (i >= 1) at angle j.
    let rings: Vec<Vec<usize>> = profile[1..]
        .iter()
        .map(|pt| {
            (0..seg)
                .map(|j| {
                    let r = pt.r * flute_scale(p, theta(j), pt.flute, pt.r);
                    obj.vertex(r * theta(j).cos(), r * theta(j).sin(), pt.z)
                })
                .collect()
        })
        .collect();
    for j in 0..seg {
        let k = (j + 1) % seg;
        obj.tri(centre, rings[0][j], rings[0][k]);
    }
    for w in rings.windows(2) {
        let (inner, outer) = (&w[0], &w[1]);
        for j in 0..seg {
            let k = (j + 1) % seg;
            obj.quad(inner[j], outer[j], outer[k], inner[k]);
        }
    }
    // Close the base so the body is a solid.
    let last = rings.last().unwrap();
    let base = obj.vertex(0.0, 0.0, 0.0);
    for j in 0..seg {
        let k = (j + 1) % seg;
        obj.tri(base, last[k], last[j]);
    }
    obj.text
}

/// The profile at radius `r` along its arc length: (height, outward normal
/// as (dr, dz)). `r` can be past the top's rim, where the profile is looked
/// up by arc length instead.
struct ProfilePath {
    /// (arc length, r, z, normal r, normal z)
    samples: Vec<(f64, f64, f64, f64, f64)>,
}

impl ProfilePath {
    fn new(profile: &[ProfilePoint]) -> Self {
        let mut samples = Vec::with_capacity(profile.len());
        let mut s = 0.0;
        for (i, pt) in profile.iter().enumerate() {
            if i > 0 {
                let q = profile[i - 1];
                s += (pt.r - q.r).hypot(pt.z - q.z);
            }
            // Tangent from the neighbours; the outward normal turns it -90°.
            let a = profile[i.saturating_sub(1)];
            let b = profile[(i + 1).min(profile.len() - 1)];
            let (tr, tz) = (b.r - a.r, b.z - a.z);
            let len = tr.hypot(tz);
            samples.push((s, pt.r, pt.z, -tz / len, tr / len));
        }
        Self { samples }
    }

    /// Arc length where the profile first reaches radius `r`.
    fn arc_at_radius(&self, r: f64) -> f64 {
        let w = self.samples.windows(2).find(|w| w[1].1 >= r).unwrap_or(&self.samples[self.samples.len() - 2..]);
        let t = ((r - w[0].1) / (w[1].1 - w[0].1)).clamp(0.0, 1.0);
        w[0].0 + t * (w[1].0 - w[0].0)
    }

    /// (r, z, normal r, normal z) at arc length `s`.
    fn at(&self, s: f64) -> (f64, f64, f64, f64) {
        let w = self.samples.windows(2).find(|w| w[1].0 >= s).unwrap_or(&self.samples[self.samples.len() - 2..]);
        let t = ((s - w[0].0) / (w[1].0 - w[0].0)).clamp(0.0, 1.0);
        let lerp = |a: f64, b: f64| a + t * (b - a);
        let (nr, nz) = (lerp(w[0].3, w[1].3), lerp(w[0].4, w[1].4));
        let len = nr.hypot(nz);
        (lerp(w[0].1, w[1].1), lerp(w[0].2, w[1].2), nr / len, nz / len)
    }
}

/// The pointer and the accent tip: one raised strip along +Y, following the
/// body's surface from `pointer_inner` to `pointer_outer` (measured on the
/// canvas, so the part over the side wall and skirt is included), split
/// `accent_tip` from its outer end.
fn pointer_and_accent(p: &Params, profile: &[ProfilePoint], mtllib: &str) -> (String, Option<String>) {
    let path = ProfilePath::new(profile);
    let (s0, s1) = (path.arc_at_radius(p.pointer_inner), path.arc_at_radius(p.pointer_outer));
    if p.accent_tip <= 0.0 {
        return (strip(p, &path, s0, s1, "Knob pointer", mtllib, "pointer"), None);
    }
    let split = path.arc_at_radius(p.pointer_outer - p.accent_tip).max(s0);
    (
        strip(p, &path, s0, split, "Knob pointer", mtllib, "pointer"),
        Some(strip(p, &path, split, s1, "Knob pointer accent tip", mtllib, "accent")),
    )
}

/// A raised strip along +Y over the profile from arc length `s0` to `s1`.
fn strip(p: &Params, path: &ProfilePath, s0: f64, s1: f64, header: &str, mtllib: &str, part: &str) -> String {
    let mut obj = Obj::new(header, mtllib, &format!("{}_{part}", p.name));
    let along = ((s1 - s0) * 6.0).ceil().max(4.0) as usize;
    let across = 6;
    let half = p.pointer_width * 0.5;
    // Vertices of the strip at offset `off` from the surface (top: +raise,
    // the buried bottom edge of the side walls: -raise).
    let strip = |off: f64, obj: &mut Obj| -> Vec<Vec<usize>> {
        (0..=along)
            .map(|i| {
                let (r, z, nr, nz) = path.at(s0 + (s1 - s0) * i as f64 / along as f64);
                (0..=across)
                    .map(|k| {
                        let x = -half + p.pointer_width * k as f64 / across as f64;
                        let rr = r + off * nr;
                        // Keep the distance from the axis, so the strip
                        // lies on the round body across its width.
                        let y = (rr * rr - x * x).max(0.0).sqrt();
                        obj.vertex(x, y, z + off * nz)
                    })
                    .collect()
            })
            .collect()
    };
    let top = strip(p.pointer_raise, &mut obj);
    let low = strip(-p.pointer_raise, &mut obj);
    for i in 0..along {
        for k in 0..across {
            obj.quad(top[i][k], top[i][k + 1], top[i + 1][k + 1], top[i + 1][k]);
        }
    }
    // Side walls (-X and +X), and the end caps.
    for i in 0..along {
        obj.quad(top[i][0], top[i + 1][0], low[i + 1][0], low[i][0]);
        obj.quad(top[i][across], low[i][across], low[i + 1][across], top[i + 1][across]);
    }
    for k in 0..across {
        obj.quad(top[0][k], low[0][k], low[0][k + 1], top[0][k + 1]);
        obj.quad(top[along][k], top[along][k + 1], low[along][k + 1], low[along][k]);
    }
    obj.text
}

/// The value ring's dark floor at z = 0 and, with a bezel, the moat's wall
/// rising to a rounded lip and falling back outside it. The floor reaches in
/// under the knob's skirt so the knob's shadow has somewhere to fall.
fn ring(p: &Params, mtllib: &str) -> String {
    let mut obj = Obj::new("Value ring", mtllib, &format!("{}_ring", p.name));
    let smooth = |t: f64| {
        let t = t.clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    if p.bezel_height <= 0.0 {
        obj.lathe(&[(p.ring_inner, 0.0), (p.ring_outer, 0.0)], p.segments);
        return obj.text;
    }
    let inner = p.ring_inner.min(p.skirt_radius.max(p.body_radius) - 2.0);
    obj.lathe(&[(inner, 0.0), (p.ring_outer, 0.0)], p.segments);
    obj.usemtl(&format!("{}_bezel", p.name));
    let h = p.bezel_height;
    let lip_end = p.bezel_wall + (p.bezel_outer - p.bezel_wall) * 0.45;
    let n = 24;
    let mut profile = Vec::new();
    // Wall: concave at the floor, convex at the top.
    for i in 0..=n {
        let t = i as f64 / n as f64;
        profile.push((p.ring_outer + (p.bezel_wall - p.ring_outer) * t, h * smooth(t)));
    }
    profile.push((lip_end, h));
    // Outer edge rolling back down to the panel.
    for i in 1..=n {
        let t = i as f64 / n as f64;
        profile.push((lip_end + (p.bezel_outer - lip_end) * t, h * (1.0 - smooth(t))));
    }
    obj.lathe(&profile, p.segments);
    obj.text
}

/// Neutral chrome from the spec's palette: `sliderTrackEmpty` (#1B2122)
/// for the body, `sliderThumb` (#C2D1D6) for the pointer, as linear sRGB.
/// The accent tip glows (a high ambient term) so a translucent accent mask
/// over it reads as a lit LED. Scene materials override these.
fn mtl(p: &Params) -> String {
    let n = &p.name;
    format!(
        "# Knob materials, generated by crates/raytrace/examples/knob.rs
newmtl {n}_body
Ka 0.004 0.005 0.006
Kd 0.011 0.015 0.016
Ks 0.35 0.38 0.40
Ns 40
Ir 0.06

newmtl {n}_pointer
Ka 0.03 0.035 0.04
Kd 0.54 0.63 0.67
Ks 0.5 0.5 0.5
Ns 60
Ir 0.0

newmtl {n}_accent
Ka 0.8 0.82 0.85
Kd 0.2 0.2 0.2
Ks 0.5 0.5 0.5
Ns 60
Ir 0.0

newmtl {n}_ring
Ka 0.002 0.002 0.003
Kd 0.005 0.006 0.007
Ks 0.05 0.05 0.05
Ns 10
Ir 0.0

newmtl {n}_bezel
Ka 0.006 0.007 0.008
Kd 0.035 0.045 0.05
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
    let profile = profile_fn(&p);
    let mtllib = format!("{}.mtl", p.name);
    let mut files = vec![(mtllib.clone(), mtl(&p)), (format!("{}_body.obj", p.name), body(&p, &profile, &mtllib))];
    // The pointer lies over the top face without the machining rings, so it
    // stays straight instead of rippling with them.
    let smooth = profile_fn(&Params { top_rings: 0, ..p.clone() });
    let (pointer, accent) = pointer_and_accent(&p, &smooth, &mtllib);
    files.push((format!("{}_pointer.obj", p.name), pointer));
    if let Some(accent) = accent {
        files.push((format!("{}_accent.obj", p.name), accent));
    }
    if p.ring_outer > p.ring_inner {
        files.push((format!("{}_ring.obj", p.name), ring(&p, &mtllib)));
    }
    for (name, text) in files {
        let path = dir.join(&name);
        if let Err(e) = std::fs::write(&path, text) {
            eprintln!("error: writing {}: {e}", path.display());
            std::process::exit(1);
        }
        println!("wrote {}", path.display());
    }
}
