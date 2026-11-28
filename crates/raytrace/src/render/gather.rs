//! Final gathering, and Ward's irradiance cache to make it affordable.

use glam::{DMat4, DVec3};
use rayon::prelude::*;

use super::irradiance_cache::{IrradianceCache, Record};
use super::{Ctx, PhotonLookup, Renderer};
use crate::geometry::Ray;
use crate::photon::IrradiancePoints;
use crate::rng::Rng;
use crate::sampling::cosine_hemisphere;

/// Irradiance cache record radii, as fractions of the scene's extent.
const CACHE_MAX_RADIUS: f64 = 0.1;
const CACHE_MIN_RADIUS: f64 = 0.005;

/// The cache is filled in passes over every Nth pixel, starting here and
/// halving down to every pixel.
const CACHE_FIRST_STEP: usize = 32;

impl Renderer<'_> {
    /// Builds the irradiance cache in passes over ever finer pixel grids.
    /// Each pass traces pixel centers against the cache so far, then
    /// computes gathers for the points it didn't cover, in parallel, and adds
    /// them in pixel order, so the result doesn't depend on thread timing.
    /// None if cancelled.
    pub(super) fn fill_cache(
        &self,
        points: &IrradiancePoints,
        width: u32,
        height: u32,
        px: DVec3,
        camera_to_world: &DMat4,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Option<IrradianceCache> {
        let accuracy = self.photon_settings.cache_accuracy;
        let extent = self.world.extent();
        let (min_radius, max_radius) = (extent * CACHE_MIN_RADIUS, extent * CACHE_MAX_RADIUS);
        // Fallback lookups use twice the accuracy, so cells must reach that far.
        let mut cache = IrradianceCache::new(2.0 * accuracy * max_radius);
        let eye = camera_to_world.transform_point3(DVec3::ZERO);

        let mut step = CACHE_FIRST_STEP;
        loop {
            let requests: Vec<(DVec3, DVec3)> = (0..height as usize)
                .into_par_iter()
                .step_by(step)
                .flat_map_iter(|y| {
                    let mut ctx =
                        Ctx { rng: Rng::new(0), lookup: PhotonLookup::Cached(points, &cache), requests: Some(vec![]) };
                    if !cancelled() {
                        for x in (0..width as usize).step_by(step) {
                            // A random spot in the pixel rather than its center:
                            // in symmetric views, centers can land exactly on
                            // the edge between two walls, where gather rays
                            // slip through the neighboring wall.
                            let mut rng = Rng::new(((y as u64) << 32) | x as u64);
                            let target = DVec3::new(
                                self.window.left + (x as f64 + rng.next_f64()) * px.x,
                                self.window.bottom + (y as f64 + rng.next_f64()) * px.y,
                                -self.near,
                            );
                            self.trace(&Ray::new(eye, camera_to_world.transform_vector3(target)), 0, false, &mut ctx);
                        }
                    }
                    ctx.requests.unwrap_or_default()
                })
                .collect();
            if cancelled() {
                return None;
            }
            let records: Vec<Record> = requests
                .into_par_iter()
                .map(|(pos, normal)| {
                    let seed = pos.x.to_bits() ^ pos.y.to_bits().rotate_left(21) ^ pos.z.to_bits().rotate_left(42);
                    let (irradiance, distance) = self.final_gather(pos, normal, points, &mut Rng::new(seed));
                    Record { pos, normal, irradiance, radius: distance.clamp(min_radius, max_radius) }
                })
                .collect();
            cache.extend(records);
            if step == 1 {
                return Some(cache);
            }
            step /= 2;
        }
    }

    /// Indirect irradiance from the cache. While filling it, uncovered points
    /// are queued and read as zero; afterward they fall back to a looser
    /// match, then to a fresh gather.
    pub(super) fn cached_gather(
        &self,
        point: DVec3,
        n: DVec3,
        points: &IrradiancePoints,
        cache: &IrradianceCache,
        ctx: &mut Ctx,
    ) -> DVec3 {
        let accuracy = self.photon_settings.cache_accuracy;
        if let Some(e) = cache.lookup(point, n, accuracy) {
            return e;
        }
        if let Some(requests) = &mut ctx.requests {
            requests.push((point, n));
            return DVec3::ZERO;
        }
        cache.lookup(point, n, 2.0 * accuracy).unwrap_or_else(|| self.final_gather(point, n, points, &mut ctx.rng).0)
    }

    /// Indirect irradiance at `point` (with facing normal `n`) from
    /// cosine-distributed rays over its hemisphere, each reading the
    /// precomputed irradiance where it lands, and the harmonic mean distance
    /// of what they hit. Uses as many stratified samples as fit in a square
    /// grid, then random ones.
    pub(super) fn final_gather(
        &self,
        point: DVec3,
        n: DVec3,
        points: &IrradiancePoints,
        rng: &mut Rng,
    ) -> (DVec3, f64) {
        let p = self.photon_settings;
        let count = p.final_gather as usize;
        let side = (count as f64).sqrt() as usize;
        let mut sum = DVec3::ZERO;
        let mut inverse_distances = 0.0;
        for i in 0..count {
            let (u1, u2) = if i < side * side {
                ((i % side) as f64 + rng.next_f64(), (i / side) as f64 + rng.next_f64())
            } else {
                (rng.next_f64() * side as f64, rng.next_f64() * side as f64)
            };
            let dir = cosine_hemisphere(n, u1 / side as f64, u2 / side as f64);
            let Some(h) = self.world.intersect(&Ray::new(point, dir), f64::INFINITY) else { continue };
            inverse_distances += 1.0 / h.t;
            let m = &self.world.materials[h.material];
            let diffuse_part = 1.0 - m.reflectivity - m.transmissivity;
            sum += points.lookup(h.point, h.facing(dir)) * m.kd * diffuse_part;
        }
        // With cosine-weighted directions, the cosine and the hemisphere's π
        // cancel, leaving the plain average.
        (sum / count as f64, count as f64 / inverse_distances)
    }
}
