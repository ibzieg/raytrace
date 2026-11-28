//! `raytrace layers`: renders a scene's `[layers]` one at a time as
//! transparent PNGs, for UI graphics that code stacks and turns.

use std::path::Path;

use anyhow::{Context, Result, bail};
use glam::{DMat4, DVec3};
use raytrace::material::Material;
use raytrace::mesh::{Mesh, MeshTriangle};
use raytrace::scene::{GlowDef, LayersDef, ObjectDef, ShadowDef, Window};
use raytrace::{CameraRole, Display, Image, LayerView, Renderer, Scene, World};

/// One rendered layer, ready to save.
pub struct Layer {
    pub name: String,
    pub image: Image,
    /// Extra stops of exposure when saving (variants).
    pub exposure: f64,
}

/// Renders every layer of `scene`: one per distinct object `layer`, with
/// glows and merged shadows applied, then the separate shadows and the
/// variants.
pub fn render(scene: &Scene, def: &LayersDef) -> Result<Vec<Layer>> {
    let names = layer_names(&scene.file.objects);
    check(def, &names)?;
    let (w, h) = scene.image_size();
    let is_rotating = |o: &ObjectDef| o.layer.as_ref().is_some_and(|l| def.rotating.contains(l));
    let mut layers = Vec::new();

    for name in &names {
        let rotates = def.rotating.contains(name);
        let mask = def.masks.contains(name);
        let also = def.also.get(name).map_or(&[][..], Vec::as_slice);
        // Fixed layers don't see the rotating objects at all.
        let sub = subscene(scene, |o| rotates || !is_rotating(o));
        let roles = sub
            .file
            .objects
            .iter()
            .map(|o| match &o.layer {
                Some(l) if l == name || also.contains(l) => CameraRole::Visible,
                Some(_) => CameraRole::Holdout,
                None => CameraRole::Hidden,
            })
            .collect();
        eprintln!("layer {name}{}{}", if rotates { " (rotates)" } else { "" }, if mask { " (mask)" } else { "" });
        let mut image = render_view(&sub, &LayerView { roles, mask }, w, h);
        for glow in def.glows.iter().filter(|g| &g.layer == name) {
            add_glow(&mut image, glow, scene.file.camera.window);
        }
        layers.push(Layer { name: name.clone(), image, exposure: 0.0 });
    }

    for shadow in &def.shadows {
        let receivers = if shadow.receivers.is_empty() { "the ground".into() } else { shadow.receivers.join(", ") };
        let target = shadow.into.as_ref().map_or(shadow.name.clone(), |l| format!("into {l}"));
        eprintln!("shadow {target}: {} on {receivers}", shadow.casters.join(", "));
        let image = render_shadow(scene, shadow, w, h);
        match &shadow.into {
            Some(into) => {
                let layer = layers.iter_mut().find(|l| &l.name == into).expect("checked");
                merge_under(&mut layer.image, &image);
            }
            None => layers.push(Layer { name: shadow.name.clone(), image, exposure: 0.0 }),
        }
    }

    for v in &def.variants {
        let src = layers.iter().find(|l| l.name == v.from).expect("checked");
        layers.push(Layer { name: v.name.clone(), image: src.image.clone(), exposure: v.exposure });
    }
    Ok(layers)
}

/// Checks that every layer `def` names has objects.
fn check(def: &LayersDef, names: &[String]) -> Result<()> {
    if names.is_empty() {
        bail!("no object has a `layer`");
    }
    let known = |what: &str, name: &String| {
        if names.contains(name) { Ok(()) } else { bail!("{what} names layer `{name}`, but no object is in it") }
    };
    for name in def.rotating.iter().chain(&def.masks) {
        known("[layers]", name)?;
    }
    for (name, also) in &def.also {
        for n in std::iter::once(name).chain(also) {
            known("[layers.also]", n)?;
        }
    }
    for s in &def.shadows {
        for n in s.casters.iter().chain(&s.receivers).chain(&s.into) {
            known("[[layers.shadow]]", n)?;
        }
        if s.casters.is_empty() {
            bail!("a [[layers.shadow]] has no casters");
        }
    }
    for g in &def.glows {
        known("[[layers.glow]]", &g.layer)?;
        if !def.masks.contains(&g.layer) {
            bail!("glow layer `{}` must be a mask", g.layer);
        }
    }
    for v in &def.variants {
        known(&format!("variant {}", v.name), &v.from)?;
    }
    Ok(())
}

/// Writes each layer as `<prefix><name><suffix>.png` in `dir`.
pub fn save(layers: &[Layer], def: &LayersDef, display: Display, dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    for layer in layers {
        let path = dir.join(format!("{}{}{}.png", def.prefix, layer.name, def.suffix));
        let display = Display { exposure: display.exposure + layer.exposure, ..display };
        layer.image.save_png_with(&path, display)?;
        eprintln!("wrote {}", path.display());
    }
    Ok(())
}

/// Layer names in the order objects first use them.
fn layer_names(objects: &[ObjectDef]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for l in objects.iter().filter_map(|o| o.layer.as_ref()) {
        if !names.contains(l) {
            names.push(l.clone());
        }
    }
    names
}

/// A copy of `scene` with only the objects `keep` accepts.
fn subscene(scene: &Scene, keep: impl Fn(&ObjectDef) -> bool) -> Scene {
    let mut file = scene.file.clone();
    let mut objects = Vec::new();
    file.objects.clear();
    for (def, object) in scene.file.objects.iter().zip(&scene.objects) {
        if keep(def) {
            file.objects.push(def.clone());
            objects.push(object.clone());
        }
    }
    file.render.transparent = true;
    file.photon.enabled = false;
    Scene { file, view: scene.view, objects }
}

fn render_view(scene: &Scene, view: &LayerView, w: u32, h: u32) -> Image {
    let world = World::from_scene(scene);
    let mut renderer = Renderer::new(scene, &world, None);
    renderer.layer = Some(view);
    renderer.render(w, h, &|_, _| {})
}

/// Shadow catcher: the receivers lit with the casters present (but hidden
/// from the camera) over the receivers lit without them. What the casters
/// block becomes the alpha of a black image.
fn render_shadow(scene: &Scene, def: &ShadowDef, w: u32, h: u32) -> Image {
    let in_any = |o: &ObjectDef, names: &[String]| o.layer.as_ref().is_some_and(|l| names.contains(l));
    let pass = |with_casters: bool| {
        let mut sub = subscene(scene, |o| in_any(o, &def.receivers) || (with_casters && in_any(o, &def.casters)));
        if !def.lights.is_empty() {
            sub.file.lights = def.lights.clone();
        }
        if def.receivers.is_empty() {
            sub.file.objects.push(ObjectDef { layer: Some("<ground>".into()), ..ObjectDef::new("<ground>") });
            sub.objects.push((ground_mesh(scene, def.ground.into()), DMat4::IDENTITY));
        }
        let roles = sub
            .file
            .objects
            .iter()
            .map(|o| if in_any(o, &def.casters) { CameraRole::Hidden } else { CameraRole::Visible })
            .collect();
        render_view(&sub, &LayerView { roles, mask: false }, w, h)
    };
    let shadowed = pass(true);
    let lit = pass(false);

    let window = scene.file.camera.window;
    let centre = ((window.left + window.right) * 0.5, (window.bottom + window.top) * 0.5);
    let px = ((window.right - window.left) / w as f64, (window.top - window.bottom) / h as f64);
    let luminance = |c: DVec3| c.dot(DVec3::new(0.2126, 0.7152, 0.0722));
    let alpha = (0..(w * h) as usize)
        .map(|i| {
            let coverage = lit.alpha.as_ref().map_or(1.0, |a| a[i]);
            let open = luminance(lit.pixels[i]);
            let blocked = if open > 1e-9 { 1.0 - luminance(shadowed.pixels[i]) / open } else { 0.0 };
            let (x, y) = (
                window.left + ((i % w as usize) as f64 + 0.5) * px.0,
                window.top - ((i / w as usize) as f64 + 0.5) * px.1,
            );
            let radial =
                def.radius.map_or(1.0, |r| smoothstep((r - (x - centre.0).hypot(y - centre.1)) / def.fade.max(1e-9)));
            let edge = if def.edge_fade > 0.0 {
                let d = (x - window.left).min(window.right - x).min(y - window.bottom).min(window.top - y);
                smoothstep(d / def.edge_fade)
            } else {
                1.0
            };
            blocked.clamp(0.0, 1.0) * coverage * def.opacity * radial * edge
        })
        .collect();
    Image { width: w, height: h, pixels: vec![DVec3::ZERO; (w * h) as usize], alpha: Some(alpha) }
}

/// Puts a black `shadow` (alpha only) under `layer`.
fn merge_under(layer: &mut Image, shadow: &Image) {
    let (Some(alpha), Some(shade)) = (layer.alpha.as_mut(), shadow.alpha.as_ref()) else { return };
    for (a, s) in alpha.iter_mut().zip(shade) {
        *a += (1.0 - *a) * s;
    }
}

/// Turns a white mask into a glowing one: a translucent core with a blurred
/// halo around it. The halo is scaled so it starts at `strength` at the
/// mask's edge, whatever the mask's shape; `hot` fades the core toward its
/// middle, so what's under it (a white-hot surface) shows through more.
fn add_glow(image: &mut Image, glow: &GlowDef, window: Window) {
    let Some(alpha) = image.alpha.as_mut() else { return };
    let (w, h) = (image.width as usize, image.height as usize);
    let sigma = glow.radius * w as f64 / (window.right - window.left);
    let blurred = gaussian_blur(alpha, w, h, sigma);
    let peak = blurred.iter().copied().fold(0.0, f64::max);
    // The blur's value along the mask's edge (partly covered pixels).
    let edge: Vec<f64> =
        alpha.iter().zip(&blurred).filter(|(a, _)| **a > 0.05 && **a < 0.95).map(|(_, b)| *b).collect();
    let edge = if edge.is_empty() { peak } else { edge.iter().sum::<f64>() / edge.len() as f64 };
    if edge <= 0.0 {
        return;
    }
    for ((a, b), px) in alpha.iter_mut().zip(&blurred).zip(&mut image.pixels) {
        let halo = (glow.strength * b / edge).min(glow.strength);
        let depth = if peak > edge { ((b - edge) / (peak - edge)).clamp(0.0, 1.0) } else { 0.0 };
        let core = glow.core * (1.0 - glow.hot * depth);
        *a = core * *a + (1.0 - *a) * halo;
        // White, premultiplied.
        *px = DVec3::splat(*a);
    }
}

fn gaussian_blur(src: &[f64], w: usize, h: usize, sigma: f64) -> Vec<f64> {
    let r = (sigma * 3.0).ceil() as isize;
    let kernel: Vec<f64> = (-r..=r).map(|i| (-(i * i) as f64 / (2.0 * sigma * sigma)).exp()).collect();
    let total: f64 = kernel.iter().sum();
    let pass = |src: &[f64], step: usize, stride: usize, n: usize, lines: usize| {
        let mut out = vec![0.0; src.len()];
        for line in 0..lines {
            for i in 0..n {
                let mut acc = 0.0;
                for (k, wgt) in kernel.iter().enumerate() {
                    let j = i as isize + k as isize - r;
                    if (0..n as isize).contains(&j) {
                        acc += src[line * stride + j as usize * step] * wgt;
                    }
                }
                out[line * stride + i * step] = acc / total;
            }
        }
        out
    };
    let rows = pass(src, 1, w, w, h);
    pass(&rows, w, 1, h, w)
}

fn smoothstep(t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// A large matte white square through `point`, facing the camera.
fn ground_mesh(scene: &Scene, point: DVec3) -> Mesh {
    let eye = scene.view.inverse().transform_point3(DVec3::ZERO);
    let n = (eye - point).normalize();
    let (u, v) = n.any_orthonormal_pair();
    let window = scene.file.camera.window;
    let size = 100.0 * (window.right - window.left).abs().max((window.top - window.bottom).abs());
    let (u, v) = (u * size, v * size);
    let positions = vec![point - u - v, point + u - v, point + u + v, point - u + v];
    let tri = |verts| MeshTriangle { verts, normals: [n; 3], material: 0 };
    Mesh {
        positions,
        triangles: vec![tri([0, 1, 2]), tri([0, 2, 3])],
        materials: vec![Material {
            name: "shadow_ground".into(),
            ka: DVec3::ZERO,
            kd: DVec3::ONE,
            ks: DVec3::ZERO,
            shininess: 1.0,
            reflectivity: 0.0,
            transmissivity: 0.0,
            ior: 0.0,
        }],
        is_sphere: false,
        unresolved_materials: Vec::new(),
        warnings: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blur_keeps_total_and_spreads() {
        let mut src = vec![0.0; 21 * 21];
        src[10 * 21 + 10] = 1.0;
        let out = gaussian_blur(&src, 21, 21, 2.0);
        assert!((out.iter().sum::<f64>() - 1.0).abs() < 1e-6);
        assert!(out[10 * 21 + 13] > 0.0 && out[10 * 21 + 10] < 1.0);
    }

    #[test]
    fn shadow_merges_under_a_layer() {
        let mut layer = Image { width: 3, height: 1, pixels: vec![DVec3::ZERO; 3], alpha: Some(vec![1.0, 0.5, 0.0]) };
        let shadow = Image { width: 3, height: 1, pixels: vec![DVec3::ZERO; 3], alpha: Some(vec![0.5; 3]) };
        merge_under(&mut layer, &shadow);
        assert_eq!(layer.alpha.unwrap(), vec![1.0, 0.75, 0.5]);
    }
}
