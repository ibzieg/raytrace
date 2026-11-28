//! How a visible point gets its light from the photon maps.

use std::sync::Arc;

use glam::{DMat4, DVec3};

use super::irradiance_cache::IrradianceCache;
use super::{Ctx, Renderer};
use crate::geometry::Hit;
use crate::photon::{IrradiancePoints, PhotonMaps};
use crate::scene::Lookup;

/// Surfaces with less diffuse reflectance than this (mostly mirror or glass)
/// read indirect light from the photon map instead of final gathering.
const MIN_GATHER_DIFFUSE: f64 = 0.1;

/// How shading reads photon light in this render.
#[derive(Clone, Copy)]
pub(super) enum PhotonLookup<'a> {
    /// Density estimates from the maps at each point.
    Density,
    /// The nearest precomputed estimate for caustics and indirect light.
    Precomputed(&'a IrradiancePoints),
    /// Caustics from the maps; indirect light by a final gather at each point,
    /// reading these precomputed points where the gather rays land.
    Gather(&'a IrradiancePoints),
    /// Like `Gather`, but interpolating gathers from the irradiance cache.
    Cached(&'a IrradiancePoints, &'a IrradianceCache),
}

/// What a render prepares before its pixels so shading can read photon light:
/// the precomputed points, and the filled irradiance cache.
pub(super) struct LookupSetup {
    surface_points: Option<Arc<IrradiancePoints>>,
    gather_points: Option<Arc<IrradiancePoints>>,
    cache: Option<IrradianceCache>,
}

impl LookupSetup {
    pub(super) fn lookup(&self) -> PhotonLookup<'_> {
        match (&self.surface_points, &self.gather_points, &self.cache) {
            (_, Some(points), Some(cache)) => PhotonLookup::Cached(points, cache),
            (_, Some(points), None) => PhotonLookup::Gather(points),
            (Some(points), None, _) => PhotonLookup::Precomputed(points),
            _ => PhotonLookup::Density,
        }
    }
}

impl Renderer<'_> {
    /// Gets the precomputed points and fills the irradiance cache if the
    /// settings call for them. None if cancelled.
    pub(super) fn prepare_lookup(
        &self,
        width: u32,
        height: u32,
        px: DVec3,
        camera_to_world: &DMat4,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> Option<LookupSetup> {
        let p = self.photon_settings;
        let Some(maps) = self.photons else {
            return Some(LookupSetup { surface_points: None, gather_points: None, cache: None });
        };
        let gather_points = (p.final_gather > 0).then(|| maps.gather_points(p));
        let surface_points =
            (p.lookup == Lookup::Precomputed && gather_points.is_none()).then(|| maps.surface_points(p));
        let cache = match &gather_points {
            Some(points) if p.irradiance_cache => {
                Some(self.fill_cache(points, width, height, px, camera_to_world, cancelled)?)
            }
            _ => None,
        };
        Some(LookupSetup { surface_points, gather_points, cache })
    }

    /// Irradiance from the photon maps at a visible point: caustics, indirect
    /// light, and the direct map if it supplies direct light. While the
    /// irradiance cache is being filled only the cache requests matter, so
    /// nothing else is computed.
    pub(super) fn photon_irradiance(&self, maps: &PhotonMaps, hit: &Hit, facing: DVec3, ctx: &mut Ctx) -> DVec3 {
        let p = self.photon_settings;
        let m = &self.world.materials[hit.material];
        let gathers = 1.0 - m.reflectivity - m.transmissivity >= MIN_GATHER_DIFFUSE;
        if ctx.requests.is_some() {
            return match ctx.lookup {
                PhotonLookup::Cached(points, cache) if gathers => {
                    self.cached_gather(hit.point, facing, points, cache, ctx)
                }
                _ => DVec3::ZERO,
            };
        }
        match ctx.lookup {
            PhotonLookup::Precomputed(points) if gathers => points.lookup(hit.point, facing),
            // Mostly mirror or glass: too little diffuse light to be worth a
            // lookup, and the inside of glass has no points facing it.
            PhotonLookup::Precomputed(_) => DVec3::ZERO,
            PhotonLookup::Gather(points) if gathers => {
                let gathered = self.final_gather(hit.point, facing, points, &mut ctx.rng).0;
                maps.irradiance(hit, p, false) + gathered
            }
            PhotonLookup::Cached(points, cache) if gathers => {
                let gathered = self.cached_gather(hit.point, facing, points, cache, ctx);
                maps.irradiance(hit, p, false) + gathered
            }
            _ => maps.irradiance(hit, p, true),
        }
    }
}
