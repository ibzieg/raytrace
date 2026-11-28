//! Whitted-style ray tracing with optional photon-map shading.
//!
//! - [`image`]: the rendered image and display mapping
//! - [`lighting`]: direct light from point and area lights
//! - [`photon_light`]: how shading reads the photon maps
//! - [`gather`]: final gathering and the irradiance cache

mod gather;
mod image;
mod irradiance_cache;
mod lighting;
mod photon_light;

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use glam::{DMat4, DVec3};
use rayon::prelude::*;

pub use image::{Display, Image, linear_to_srgb, srgb_to_linear};
use photon_light::PhotonLookup;

use crate::geometry::{Hit, Ray, World};
use crate::optics::{reflect, refract};
use crate::photon::PhotonMaps;
use crate::rng::Rng;
use crate::sampling::r2;
use crate::scene::{DirectLighting, PhotonSettings, RenderSettings, Scene, Window};

/// How camera rays treat an object when a scene is rendered one layer at a
/// time, so the layers can be composited (and moved) separately.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CameraRole {
    /// Seen as usual.
    Visible,
    /// Blocks the view but leaves the pixel transparent: another layer
    /// supplies it.
    Holdout,
    /// Camera rays pass through it. It still casts shadows and shows in
    /// reflections.
    Hidden,
}

/// Which objects one layer render shows.
#[derive(Clone, Debug)]
pub struct LayerView {
    /// One role per scene object.
    pub roles: Vec<CameraRole>,
    /// Write visible objects as plain white (a mask for tinting) instead of
    /// shading them.
    pub mask: bool,
}

/// Per-sample state threaded through [`Renderer::trace`].
struct Ctx<'a> {
    rng: Rng,
    lookup: PhotonLookup<'a>,
    /// While filling the irradiance cache: points (and facing normals) that
    /// no record covers yet. Only indirect light is computed in this mode.
    requests: Option<Vec<(DVec3, DVec3)>>,
}

pub struct Renderer<'a> {
    pub world: &'a World,
    pub settings: &'a RenderSettings,
    pub photons: Option<&'a PhotonMaps>,
    /// How the photon maps are read.
    pub photon_settings: &'a PhotonSettings,
    /// World-to-camera matrix.
    pub view: DMat4,
    pub window: Window,
    pub near: f64,
    pub far: f64,
    /// Renders one progressive pass instead of a whole image: pass `k` takes
    /// a single sample per pixel at its own spot in the pixel and with its
    /// own random numbers, so averaging passes 0..n antialiases and smooths
    /// the image. None renders `settings.samples` per pixel as usual.
    pub pass: Option<u32>,
    /// Renders a single layer: objects not visible in it are held out or
    /// hidden from the camera. Use with a transparent background.
    pub layer: Option<&'a LayerView>,
}

impl<'a> Renderer<'a> {
    pub fn new(scene: &'a Scene, world: &'a World, photons: Option<&'a PhotonMaps>) -> Self {
        let cam = &scene.file.camera;
        Self {
            world,
            settings: &scene.file.render,
            photons,
            photon_settings: &scene.file.photon,
            view: scene.view,
            window: cam.window,
            near: cam.near,
            far: cam.far,
            pass: None,
            layer: None,
        }
    }

    /// Renders all rows in parallel. `progress(rows_done, rows_total)` is
    /// called from worker threads as rows finish.
    pub fn render(&self, width: u32, height: u32, progress: &(dyn Fn(usize, usize) + Sync)) -> Image {
        let done = AtomicUsize::new(0);
        self.render_with(width, height, None, &|_, _| {
            progress(done.fetch_add(1, Ordering::Relaxed) + 1, height as usize)
        })
        .expect("render without a cancel flag always completes")
    }

    /// Like [`Renderer::render`], but calls `on_row(row, pixels)` with each
    /// finished row (top-down index, any order) and stops early once `cancel`
    /// is set, returning None.
    pub fn render_with(
        &self,
        width: u32,
        height: u32,
        cancel: Option<&AtomicBool>,
        on_row: &(dyn Fn(usize, &[DVec3]) + Sync),
    ) -> Option<Image> {
        let w = width as usize;
        let mut pixels = vec![DVec3::ZERO; w * height as usize];
        let mut coverage = vec![1.0; if self.settings.transparent { pixels.len() } else { 0 }];
        let px = DVec3::new(
            (self.window.right - self.window.left) / width as f64,
            (self.window.top - self.window.bottom) / height as f64,
            0.0,
        );
        let camera_to_world = self.view.inverse();
        let cancelled = || cancel.is_some_and(|c| c.load(Ordering::Relaxed));
        let setup = self.prepare_lookup(width, height, px, &camera_to_world, &cancelled)?;
        let lookup = setup.lookup();

        // Zero without a pass, so ordinary renders keep their random numbers.
        let pass_seed = self.pass.map_or(0, |k| (k as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let render_row = |row: usize, out: &mut [DVec3], mut alpha: Option<&mut [f64]>| {
            if cancelled() {
                return;
            }
            // Image rows run top-down; camera y runs bottom-up.
            let y = height as usize - 1 - row;
            for (x, pixel) in out.iter_mut().enumerate() {
                let seed = ((y as u64) << 32 | x as u64) ^ pass_seed;
                let mut ctx = Ctx { rng: Rng::new(seed), lookup, requests: None };
                let corner =
                    DVec3::new(self.window.left + x as f64 * px.x, self.window.bottom + y as f64 * px.y, -self.near);
                let (color, a) = self.pixel(corner, px, &camera_to_world, &mut ctx);
                *pixel = color;
                if let Some(alpha) = alpha.as_deref_mut() {
                    alpha[x] = a;
                }
            }
            on_row(row, out);
        };
        if coverage.is_empty() {
            pixels.par_chunks_mut(w).enumerate().for_each(|(row, out)| render_row(row, out, None));
        } else {
            pixels
                .par_chunks_mut(w)
                .zip(coverage.par_chunks_mut(w))
                .enumerate()
                .for_each(|(row, (out, alpha))| render_row(row, out, Some(alpha)));
        }

        let alpha = (!coverage.is_empty()).then_some(coverage);
        (!cancelled()).then_some(Image { width, height, pixels, alpha })
    }

    /// Color and coverage of one pixel. `corner` and `px` are in camera
    /// space. With a transparent background the color is premultiplied:
    /// samples that miss everything add nothing to it or to the coverage.
    fn pixel(&self, corner: DVec3, px: DVec3, camera_to_world: &DMat4, ctx: &mut Ctx) -> (DVec3, f64) {
        let eye = camera_to_world.transform_point3(DVec3::ZERO);
        let primary = |p: DVec3| Ray::new(eye, camera_to_world.transform_vector3(p));
        if let Some(k) = self.pass {
            let (u, v) = r2(k);
            return self.trace_camera(&primary(corner + px * DVec3::new(u, v, 0.0)), ctx);
        }
        let n = self.settings.samples.max(1) as usize;
        if n == 1 {
            return self.trace_camera(&primary(corner + px * 0.5), ctx);
        }
        // N-rooks: one sample per row and per column of an n×n sub-grid.
        let mut cols: Vec<usize> = (0..n).collect();
        for i in (1..n).rev() {
            cols.swap(i, ctx.rng.below(i + 1));
        }
        let (mut sum, mut covered) = (DVec3::ZERO, 0.0);
        for (i, &j) in cols.iter().enumerate() {
            let (u, v) = (ctx.rng.next_f64(), ctx.rng.next_f64());
            let offset = DVec3::new((i as f64 + u) / n as f64, (j as f64 + v) / n as f64, 0.0);
            let (color, a) = self.trace_camera(&primary(corner + px * offset), ctx);
            sum += color;
            covered += a;
        }
        (sum / n as f64, covered / n as f64)
    }

    /// A camera ray's color and whether it covers the pixel: with a
    /// transparent background, rays that hit neither an object nor a light
    /// are left out (black, coverage 0). Reflected and refracted rays still
    /// see the background color.
    fn trace_camera(&self, ray: &Ray, ctx: &mut Ctx) -> (DVec3, f64) {
        let mut ray = *ray;
        let mut hit = self.world.intersect(&ray, f64::INFINITY);
        if let Some(layer) = self.layer {
            // Step through hidden objects; a ray can cross a few surfaces of
            // each, but never this many.
            for _ in 0..64 {
                let Some(h) = hit else { break };
                match layer.roles[self.world.material_object[h.material]] {
                    CameraRole::Hidden => {
                        ray.origin = h.point;
                        hit = self.world.intersect(&ray, f64::INFINITY);
                    }
                    CameraRole::Holdout => return (DVec3::ZERO, 0.0),
                    CameraRole::Visible if layer.mask => return (DVec3::ONE, 1.0),
                    CameraRole::Visible => break,
                }
            }
            if layer.mask && hit.is_none() {
                return (DVec3::ZERO, 0.0);
            }
        }
        if self.settings.transparent && hit.is_none() && self.light_hit(&ray, f64::INFINITY).is_none() {
            return (DVec3::ZERO, 0.0);
        }
        (self.trace_from(&ray, hit, 0, false, ctx), 1.0)
    }

    /// Color seen along `ray`; the background when nothing is hit.
    fn trace(&self, ray: &Ray, depth: u32, internal: bool, ctx: &mut Ctx) -> DVec3 {
        let hit = self.world.intersect(ray, f64::INFINITY);
        self.trace_from(ray, hit, depth, internal, ctx)
    }

    /// [`Renderer::trace`] with the ray's first hit already found.
    fn trace_from(&self, ray: &Ray, hit: Option<Hit>, depth: u32, internal: bool, ctx: &mut Ctx) -> DVec3 {
        if let Some(light) = self.light_hit(ray, hit.as_ref().map_or(f64::INFINITY, |h| h.t)) {
            return self.emitted(light);
        }
        let Some(hit) = hit else {
            return self.background(ray);
        };
        let m = &self.world.materials[hit.material];

        let (base, specular) = match self.photons {
            Some(maps) => {
                let estimate = self.photon_irradiance(maps, &hit, hit.facing(ray.dir), ctx) * m.kd;
                if ctx.requests.is_some() {
                    // Filling the irradiance cache: only the gathers matter.
                    self.trace_specular(ray, &hit, depth, internal, ctx);
                    return DVec3::ZERO;
                }
                match self.photon_settings.direct_lighting {
                    DirectLighting::Rays => {
                        let (diffuse, specular) = self.direct_from_photon_power(ray, &hit, &mut ctx.rng);
                        (estimate + diffuse, specular)
                    }
                    DirectLighting::Map => (estimate, DVec3::ZERO),
                }
            }
            None => self.shade(ray, &hit, &mut ctx.rng),
        };

        let [(reflect_color, reflect_factor), (refract_color, refract_factor)] =
            self.trace_specular(ray, &hit, depth, internal, ctx);
        // Specular highlights go on top, unscaled.
        base * (1.0 - reflect_factor - refract_factor)
            + refract_color * refract_factor
            + reflect_color * reflect_factor
            + specular
    }

    /// Reflected and refracted light at `hit`, each with the weight it takes
    /// from the surface's own color.
    fn trace_specular(&self, ray: &Ray, hit: &Hit, depth: u32, internal: bool, ctx: &mut Ctx) -> [(DVec3, f64); 2] {
        let s = self.settings;
        let m = &self.world.materials[hit.material];
        let mut reflected = (DVec3::ZERO, 0.0);
        // No reflections from inside an object, as in the original.
        if s.reflections && !internal && depth < s.max_depth && m.reflectivity > 0.0 {
            reflected = (self.trace(&reflect(ray, hit), depth + 1, false, ctx), m.reflectivity);
        }
        let mut refracted = (DVec3::ZERO, 0.0);
        if s.refractions && depth < s.max_depth && m.transmissivity > 0.0 {
            let (ray, now_internal) = refract(ray, hit, internal, m.effective_ior());
            refracted = (self.trace(&ray, depth + 1, now_internal, ctx), m.transmissivity);
        }
        [reflected, refracted]
    }

    fn background(&self, ray: &Ray) -> DVec3 {
        let clear = DVec3::from(self.settings.background);
        if !self.settings.checker_background {
            return clear;
        }
        // Checkerboard on the camera's far plane.
        let ray = Ray { origin: self.view.transform_point3(ray.origin), dir: self.view.transform_vector3(ray.dir) };
        if ray.dir.z >= 0.0 {
            return clear;
        }
        const CHECKER_SIZE: f64 = 125.0;
        let t = (-self.far - ray.origin.z) / ray.dir.z;
        let p = ray.at(t);
        let cx = (p.x.abs() / CHECKER_SIZE + 0.5) as i64;
        let cy = (p.y.abs() / CHECKER_SIZE + 0.5) as i64;
        if cx % 2 == cy % 2 { clear } else { DVec3::ONE - clear }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::material::Material;
    use crate::mesh::{Mesh, MeshTriangle};
    use crate::scene::{ObjectDef, SceneFile};

    /// A square facing the camera at height `z`, covering the whole view.
    fn square(z: f64, kd: f64) -> Mesh {
        let n = DVec3::Z;
        let tri = |verts| MeshTriangle { verts, normals: [n; 3], material: 0 };
        Mesh {
            positions: [(-5.0, -5.0), (5.0, -5.0), (5.0, 5.0), (-5.0, 5.0)].map(|(x, y)| DVec3::new(x, y, z)).to_vec(),
            triangles: vec![tri([0, 1, 2]), tri([0, 2, 3])],
            materials: vec![Material {
                ka: DVec3::splat(kd),
                kd: DVec3::ZERO,
                ks: DVec3::ZERO,
                reflectivity: 0.0,
                ..Material::default()
            }],
            is_sphere: false,
            unresolved_materials: vec![],
            warnings: vec![],
        }
    }

    /// One pixel of two stacked squares (front lit 0.75, back 0.25) seen
    /// with the given roles.
    fn render_roles(front: CameraRole, back: CameraRole, mask: bool) -> (DVec3, f64) {
        let mut file: SceneFile = toml::from_str(
            r#"
            [camera]
            eye = [0, 0, 10]
            target = [0, 0, 0]
            near = 1
            far = 100
            window = { left = -0.1, right = 0.1, bottom = -0.1, top = 0.1 }
            [render]
            samples = 4
            shadows = false
            transparent = true
            "#,
        )
        .unwrap();
        file.objects = vec![ObjectDef::new("front"), ObjectDef::new("back")];
        let view = file.camera.view_matrix().unwrap();
        let scene = Scene {
            file,
            view,
            objects: vec![(square(1.0, 0.75), DMat4::IDENTITY), (square(0.0, 0.25), DMat4::IDENTITY)],
        };
        let world = World::from_scene(&scene);
        let layer = LayerView { roles: vec![front, back], mask };
        let mut renderer = Renderer::new(&scene, &world, None);
        renderer.layer = Some(&layer);
        let image = renderer.render(1, 1, &|_, _| {});
        (image.pixels[0], image.alpha.unwrap()[0])
    }

    #[test]
    fn layer_roles_pick_what_the_camera_sees() {
        use CameraRole::*;
        assert_eq!(render_roles(Visible, Holdout, false), (DVec3::splat(0.75), 1.0));
        assert_eq!(render_roles(Holdout, Visible, false), (DVec3::ZERO, 0.0));
        assert_eq!(render_roles(Hidden, Visible, false), (DVec3::splat(0.25), 1.0));
        assert_eq!(render_roles(Hidden, Hidden, false), (DVec3::ZERO, 0.0));
        assert_eq!(render_roles(Hidden, Visible, true), (DVec3::ONE, 1.0));
    }
}
