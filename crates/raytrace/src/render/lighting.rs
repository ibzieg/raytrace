//! Direct light: point and area lights, shadows, and lights seen directly.

use glam::DVec3;

use super::Renderer;
use crate::geometry::{Hit, Ray};
use crate::light::Light;
use crate::rng::Rng;

impl Renderer<'_> {
    /// Phong shading. Returns (ambient + diffuse, specular).
    pub(super) fn shade(&self, ray: &Ray, hit: &Hit, rng: &mut Rng) -> (DVec3, DVec3) {
        // A light at its brightest (straight ahead of a panel) gives its colors.
        let (diffuse, specular) = self.direct(ray, hit, rng, |light, _, emission| {
            let scale = emission / light.peak_emission();
            (light.diffuse * scale, light.specular * scale)
        });
        // Ambient is the material's Ka alone; light ambient terms were unused.
        (self.world.materials[hit.material].ka + diffuse, specular)
    }

    /// Phong lighting from each light's emitted power, falling off with the
    /// square of the distance: the irradiance its photons would estimate. The
    /// light's specular color tints highlights the same way. No ambient term:
    /// the indirect map or final gather provides that light.
    pub(super) fn direct_from_photon_power(&self, ray: &Ray, hit: &Hit, rng: &mut Rng) -> (DVec3, DVec3) {
        let p = self.photon_settings;
        let scale = p.light_power * p.exposure.direct;
        self.direct(ray, hit, rng, |light, dist, emission| {
            let falloff = scale * emission / (dist * dist);
            (light.diffuse * falloff, light.specular * falloff)
        })
    }

    /// Diffuse and specular light from each visible light, where
    /// `intensity(light, distance, emission)` gives its diffuse and specular
    /// colors for a sample emitting `emission` (per unit power and steradian)
    /// toward the shading point. Area lights are sampled on a jittered grid of
    /// `shadow_rays`² points.
    fn direct(
        &self,
        ray: &Ray,
        hit: &Hit,
        rng: &mut Rng,
        intensity: impl Fn(&Light, f64, f64) -> (DVec3, DVec3),
    ) -> (DVec3, DVec3) {
        let m = &self.world.materials[hit.material];
        let n = hit.normal;
        let v = -ray.dir;
        let mut diffuse = DVec3::ZERO;
        let mut specular = DVec3::ZERO;
        let phong = |l: DVec3| {
            let ln = l.dot(n).max(0.0);
            let r = crate::optics::reflect_dir(-l, n);
            let rv = if m.shininess > 0.0 { r.dot(v).max(0.0).powf(m.shininess) } else { 0.0 };
            (ln, rv)
        };

        for light in &self.world.lights {
            if !light.is_point() {
                let side = self.settings.shadow_rays.max(1) as usize;
                let (mut d, mut s) = (DVec3::ZERO, DVec3::ZERO);
                for i in 0..side * side {
                    let u = ((i % side) as f64 + rng.next_f64()) / side as f64;
                    let w = ((i / side) as f64 + rng.next_f64()) / side as f64;
                    let sample = light.sample(u, w, Some(hit.point));
                    let to_light = sample.point - hit.point;
                    let dist = to_light.length();
                    let l = to_light / dist;
                    let emission = light.emission(&sample, -l);
                    if emission <= 0.0 || (self.settings.shadows && self.occluded(hit.point, l, dist)) {
                        continue;
                    }
                    let (ln, rv) = phong(l);
                    let (light_diffuse, light_specular) = intensity(light, dist, emission);
                    d += m.kd * light_diffuse * ln;
                    s += m.ks * light_specular * rv;
                }
                let count = (side * side) as f64;
                diffuse += d / count;
                specular += s / count;
                continue;
            }

            let to_light = light.position - hit.point;
            let dist = to_light.length();
            let l = to_light / dist;

            let visibility = if !self.settings.shadows || !self.occluded(hit.point, l, dist) {
                1.0
            } else if self.settings.soft_shadows {
                self.penumbra(hit, light.position)
            } else {
                continue;
            };

            let (ln, rv) = phong(l);
            let (light_diffuse, light_specular) = intensity(light, dist, light.peak_emission());
            diffuse += m.kd * light_diffuse * ln * visibility;
            specular += m.ks * light_specular * rv * visibility;
        }
        (diffuse, specular)
    }

    /// The nearest area light `ray` sees before `t_max`.
    pub(super) fn light_hit(&self, ray: &Ray, t_max: f64) -> Option<&Light> {
        let mut nearest = (t_max, None);
        for light in &self.world.lights {
            if let Some(t) = light.intersect(ray, nearest.0) {
                nearest = (t, Some(light));
            }
        }
        nearest.1
    }

    /// What the camera sees on an area light's surface. With photon mapping
    /// that is its power per area (π times its radiance, the scale shading
    /// uses); otherwise its color at full brightness.
    pub(super) fn emitted(&self, light: &Light) -> DVec3 {
        match self.photons {
            Some(_) => {
                let p = self.photon_settings;
                light.diffuse * (p.light_power * p.exposure.direct / light.area())
            }
            None => light.diffuse / light.diffuse.max_element().max(1e-9),
        }
    }

    pub(super) fn occluded(&self, from: DVec3, dir: DVec3, dist: f64) -> bool {
        self.world.intersect(&Ray { origin: from, dir }, dist).is_some()
    }

    /// Fraction of the light visible from a disc of sample points around the
    /// hit point in its tangent plane. Only called when the center is in
    /// shadow, so it softens the inside edge of shadows.
    fn penumbra(&self, hit: &Hit, light: DVec3) -> f64 {
        let dim = self.settings.shadow_rays.max(1);
        let spread = self.settings.shadow_jitter;
        let (t, b) = hit.normal.any_orthonormal_pair();
        let mut visible = 0;
        for i in 0..dim {
            for j in 0..dim {
                // The original used j/dim radians (under 60°), likely meant to
                // be a full turn.
                let angle = std::f64::consts::TAU * j as f64 / dim as f64;
                let radius = spread * i as f64;
                let p = hit.point + t * (radius * angle.sin()) + b * (radius * angle.cos());
                let to_light = light - p;
                let dist = to_light.length();
                if !self.occluded(p, to_light / dist, dist) {
                    visible += 1;
                }
            }
        }
        visible as f64 / (dim * dim) as f64
    }
}
