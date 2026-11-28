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

    for (index, name) in names.iter().enumerate() {
        let rotates = def.rotating.contains(name);
        let mask = def.masks.contains(name);
        let also = def.also.get(name).map_or(&[][..], Vec::as_slice);
        // Fixed layers don't see the rotating objects at all.
        let sub = subscene(scene, |o| rotates || !is_rotating(o));
        let roles = sub.file.objects.iter().map(|o| camera_role(o.layer.as_deref(), index, &names, also)).collect();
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

/// How the layer at `index` (in stacking order, bottom first) sees an object
/// in `layer`. Layers below it are held out: they're drawn underneath. Layers
/// above it are hidden from the camera, so this layer is complete under them
/// and drawing the layers in order gives back the whole render. (Holding out
/// the layers above instead would leave this layer's pixels along their
/// edges partly transparent, and drawing the upper layer over them would
/// let the background show through in a seam.) Objects in no layer are
/// hidden but still cast shadows.
fn camera_role(layer: Option<&str>, index: usize, names: &[String], also: &[String]) -> CameraRole {
    let Some(layer) = layer else { return CameraRole::Hidden };
    if layer == names[index] || also.iter().any(|a| a == layer) {
        return CameraRole::Visible;
    }
    match names.iter().position(|n| n == layer) {
        Some(i) if i < index => CameraRole::Holdout,
        _ => CameraRole::Hidden,
    }
}

/// Checks that every layer `def` names has objects, and that the options
/// combine into something that renders as intended.
fn check(def: &LayersDef, names: &[String]) -> Result<()> {
    if names.is_empty() {
        bail!("no object has a `layer`");
    }
    for name in def.rotating.iter().chain(&def.masks) {
        require_layer(names, "[layers]", name)?;
    }
    for (name, also) in &def.also {
        for n in std::iter::once(name).chain(also) {
            require_layer(names, "[layers.also]", n)?;
        }
        // Fixed layers are rendered without the rotating objects.
        if !def.rotating.contains(name)
            && let Some(rotating) = also.iter().find(|n| def.rotating.contains(n))
        {
            bail!("[layers.also] can't show rotating layer `{rotating}` in fixed layer `{name}`");
        }
    }
    for s in &def.shadows {
        for n in s.casters.iter().chain(&s.receivers).chain(&s.into) {
            require_layer(names, "[[layers.shadow]]", n)?;
        }
        if s.casters.is_empty() {
            bail!("a [[layers.shadow]] has no casters");
        }
        // Code tints a mask's coverage, so a shadow in it would be tinted too.
        if let Some(into) = s.into.as_ref().filter(|l| def.masks.contains(l)) {
            bail!("a [[layers.shadow]] can't merge into mask layer `{into}`");
        }
    }
    for g in &def.glows {
        require_layer(names, "[[layers.glow]]", &g.layer)?;
        if !def.masks.contains(&g.layer) {
            bail!("glow layer `{}` must be a mask", g.layer);
        }
    }
    for v in &def.variants {
        require_layer(names, &format!("variant {}", v.name), &v.from)?;
    }
    Ok(())
}

fn require_layer(names: &[String], what: &str, name: &str) -> Result<()> {
    if names.iter().any(|n| n == name) { Ok(()) } else { bail!("{what} names layer `{name}`, but no object is in it") }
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
    use raytrace::SceneFile;
    use raytrace::scene::ShadowDef;

    /// A matte square facing +Z at height `z`, `half` wide each way.
    fn square(z: f64, half: f64, kd: f64) -> Mesh {
        let tri = |verts| MeshTriangle { verts, normals: [DVec3::Z; 3], material: 0 };
        Mesh {
            positions: [(-half, -half), (half, -half), (half, half), (-half, half)]
                .map(|(x, y)| DVec3::new(x, y, z))
                .to_vec(),
            triangles: vec![tri([0, 1, 2]), tri([0, 2, 3])],
            materials: vec![Material {
                ka: DVec3::splat(0.05),
                kd: DVec3::splat(kd),
                ks: DVec3::ZERO,
                reflectivity: 0.0,
                ..Material::default()
            }],
            is_sphere: false,
            unresolved_materials: vec![],
            warnings: vec![],
        }
    }

    /// A small card ("front") above a larger one ("back"), lit by a point
    /// light so the front card shadows the back one.
    fn two_cards() -> Scene {
        let mut file: SceneFile = toml::from_str(
            r#"
            [camera]
            eye = [0, 0, 100]
            target = [0, 0, 0]
            near = 100
            far = 200
            window = { left = -4, right = 4, bottom = -4, top = 4 }
            [[light]]
            position = [-3, 3, 10]
            [render]
            height = 32
            samples = 4
            transparent = true
            "#,
        )
        .unwrap();
        file.objects = vec![
            ObjectDef { layer: Some("back".into()), ..ObjectDef::new("back") },
            ObjectDef { layer: Some("front".into()), ..ObjectDef::new("front") },
        ];
        let view = file.camera.view_matrix().unwrap();
        let objects = vec![(square(0.0, 3.0, 0.8), DMat4::IDENTITY), (square(1.0, 1.5, 0.5), DMat4::IDENTITY)];
        Scene { file, view, objects }
    }

    #[test]
    fn fixed_layers_stack_up_to_the_whole_render() {
        let scene = two_cards();
        let layers = render(&scene, &LayersDef::default()).unwrap();
        let (back, front) = (&layers[0].image, &layers[1].image);
        let whole = Renderer::new(&scene, &World::from_scene(&scene), None).render(32, 32, &|_, _| {});

        for i in 0..whole.pixels.len() {
            // Premultiplied: front over back.
            let fa = front.alpha.as_ref().unwrap()[i];
            let colour = front.pixels[i] + back.pixels[i] * (1.0 - fa);
            let alpha = fa + back.alpha.as_ref().unwrap()[i] * (1.0 - fa);
            // Exact where the front card fully covers the pixel or misses it.
            // Along its edge the back layer averages all the pixel's samples,
            // including those under the card, so compositing is close but not
            // exact. Holding the front card out of the back layer instead
            // would be off by the front's coverage there: a visible seam.
            let tolerance = if fa == 0.0 || fa == 1.0 { 1e-9 } else { 0.01 };
            assert!(colour.abs_diff_eq(whole.pixels[i], tolerance), "pixel {i}: {colour} vs {}", whole.pixels[i]);
            assert!((alpha - whole.alpha.as_ref().unwrap()[i]).abs() < 1e-9);
        }
        // The front card's shadow is in the back layer.
        let lum = |i: usize| back.pixels[i].x;
        assert!((0..back.pixels.len()).any(|i| back.alpha.as_ref().unwrap()[i] == 1.0 && lum(i) < 0.1));
    }

    #[test]
    fn layers_hold_out_what_is_below_and_hide_what_is_above() {
        let names = ["ring", "body", "pointer"].map(String::from);
        let role = |layer, index| camera_role(layer, index, &names, &[]);
        assert_eq!(role(Some("body"), 1), CameraRole::Visible);
        assert_eq!(role(Some("ring"), 1), CameraRole::Holdout);
        assert_eq!(role(Some("pointer"), 1), CameraRole::Hidden);
        assert_eq!(role(None, 1), CameraRole::Hidden);
        assert_eq!(camera_role(Some("pointer"), 1, &names, &["pointer".into()]), CameraRole::Visible);
    }

    #[test]
    fn a_rotating_layer_is_left_out_of_fixed_ones() {
        let scene = two_cards();
        let def = LayersDef { rotating: vec!["front".into()], ..LayersDef::default() };
        let layers = render(&scene, &def).unwrap();
        let back = &layers[0].image;
        // Without the front card there's no shadow, and no hole where it was.
        let alpha = back.alpha.as_ref().unwrap();
        let centre = 16 * 32 + 16;
        assert_eq!(alpha[centre], 1.0);
        assert!(back.pixels[centre].x > 0.3);
    }

    #[test]
    fn a_shadow_merges_under_its_layer() {
        let scene = two_cards();
        let def = LayersDef {
            shadows: vec![ShadowDef {
                casters: vec!["front".into()],
                receivers: vec!["back".into()],
                into: Some("front".into()),
                ..ShadowDef::default()
            }],
            ..LayersDef::default()
        };
        let layers = render(&scene, &def).unwrap();
        assert_eq!(layers.len(), 2);
        let alpha = layers[1].image.alpha.as_ref().unwrap();
        // The front layer now also covers some of the back card, in shadow.
        let plain = render(&scene, &LayersDef::default()).unwrap();
        let plain_alpha = plain[1].image.alpha.as_ref().unwrap();
        assert!(alpha.iter().zip(plain_alpha).any(|(a, p)| *p == 0.0 && *a > 0.5));
    }

    #[test]
    fn check_rejects_layers_that_would_render_wrongly() {
        let names = ["body", "pointer", "accent"].map(String::from);
        let def = |f: &dyn Fn(&mut LayersDef)| {
            let mut d =
                LayersDef { rotating: vec!["pointer".into()], masks: vec!["accent".into()], ..LayersDef::default() };
            f(&mut d);
            check(&d, &names)
        };
        assert!(def(&|_| {}).is_ok());
        assert!(def(&|d| d.rotating.push("nothing".into())).is_err());
        // A fixed layer can't show a rotating one.
        assert!(
            def(&|d| {
                d.also.insert("body".into(), vec!["pointer".into()]);
            })
            .is_err()
        );
        assert!(
            def(&|d| {
                d.also.insert("pointer".into(), vec!["accent".into()]);
            })
            .is_ok()
        );
        // A shadow can't merge into a mask.
        let shadow =
            |into: &str| ShadowDef { casters: vec!["pointer".into()], into: Some(into.into()), ..ShadowDef::default() };
        assert!(def(&|d| d.shadows.push(shadow("accent"))).is_err());
        assert!(def(&|d| d.shadows.push(shadow("pointer"))).is_ok());
        // A glow needs a mask.
        assert!(def(&|d| d.glows.push(GlowDef { layer: "pointer".into(), ..GlowDef::default() })).is_err());
    }

    /// A disc of radius 8 with anti-aliased coverage, on a 41 × 41 image of
    /// one window unit per pixel.
    fn disc() -> (Image, Window) {
        let (w, h) = (41, 41);
        let alpha: Vec<f64> = (0..w * h)
            .map(|i| {
                let (x, y) = ((i % w) as f64 - 20.0, (i / w) as f64 - 20.0);
                (8.5 - x.hypot(y)).clamp(0.0, 1.0)
            })
            .collect();
        let pixels = alpha.iter().map(|&a| DVec3::splat(a)).collect();
        let window = Window { left: -20.5, right: 20.5, bottom: -20.5, top: 20.5 };
        (Image { width: w as u32, height: h as u32, pixels, alpha: Some(alpha) }, window)
    }

    #[test]
    fn glow_has_a_translucent_core_and_a_halo_from_the_edge() {
        let (mut image, window) = disc();
        let glow = GlowDef { layer: "accent".into(), radius: 2.0, strength: 0.5, core: 0.8, hot: 0.0 };
        add_glow(&mut image, &glow, window);
        let alpha = image.alpha.as_ref().unwrap();
        let at = |x: usize, y: usize| alpha[y * 41 + x];
        assert!((at(20, 20) - 0.8).abs() < 1e-9, "core {}", at(20, 20));
        // The halo starts at `strength` on the edge (radius 8.5) and falls off:
        // a pixel further out (radius 9) has a little over half of it.
        assert!(at(29, 20) > 0.25 && at(29, 20) < 0.5, "halo {}", at(29, 20));
        assert!(at(29, 20) > at(32, 20) && at(32, 20) > at(36, 20));
        assert!(at(0, 0) < 0.01);
        // The mask stays white, premultiplied.
        assert_eq!(image.pixels[29 + 20 * 41], DVec3::splat(at(29, 20)));
    }

    #[test]
    fn a_hot_glow_fades_toward_the_middle() {
        let (mut image, window) = disc();
        let glow = GlowDef { layer: "accent".into(), radius: 2.0, strength: 0.5, core: 0.8, hot: 0.5 };
        add_glow(&mut image, &glow, window);
        let alpha = image.alpha.as_ref().unwrap();
        // Full fade in the middle, full core alpha toward the edge.
        assert!((alpha[20 * 41 + 20] - 0.4).abs() < 1e-6, "middle {}", alpha[20 * 41 + 20]);
        assert!(alpha[20 * 41 + 27] > 0.6);
    }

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
