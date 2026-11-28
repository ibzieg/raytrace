//! Photon mapping after Jensen: photons traced from the lights into three
//! maps (direct, indirect, caustic) and read back with density estimates.
//!
//! - [`tracing`]: emission, Russian roulette, sorting photons into maps
//! - [`projection`]: aiming caustic photons at glass and mirrors
//! - [`kdtree`]: storage and nearest-neighbor search
//! - [`estimate`]: irradiance from the photons around a point
//! - [`precompute`]: irradiance computed once at photon positions

mod estimate;
mod kdtree;
mod precompute;
mod projection;
mod tracing;

use std::sync::Arc;

use glam::{DVec3, Vec3};

pub use estimate::Search;
use estimate::estimate;
pub use kdtree::{KdTree, Neighbor};
use precompute::Cached;
pub use precompute::IrradiancePoints;

use crate::geometry::{Hit, World};
use crate::scene::{DirectLighting, PhotonSettings, PhotonTriple};

#[derive(Clone, Copy, Debug)]
pub struct Photon {
    pub pos: DVec3,
    pub power: DVec3,
    /// Surface normal on the side the photon arrived from.
    pub normal: Vec3,
    /// Split axis when this photon is an interior kd-tree node.
    axis: u8,
}

impl Photon {
    pub fn new(pos: DVec3, power: DVec3, normal: Vec3) -> Self {
        Self { pos, power, normal, axis: 0 }
    }
}

/// Irradiance for final gathering is precomputed at every this many photons.
const GATHER_STRIDE: usize = 4;

/// Settings the final-gather irradiance depends on.
type GatherKey = (f64, u32, PhotonTriple);

/// Settings the precomputed surface irradiance depends on.
type SurfaceKey = ([Search; 3], PhotonTriple, DirectLighting);

pub struct PhotonMaps {
    pub direct: KdTree,
    pub indirect: KdTree,
    pub caustic: KdTree,
    gather_points: Cached<GatherKey, IrradiancePoints>,
    surface_points: Cached<SurfaceKey, IrradiancePoints>,
}

impl PhotonMaps {
    /// Traces photons from every light; see [`tracing::trace_all`].
    pub fn build(world: &World, settings: &PhotonSettings, seed: u64) -> Self {
        let buckets = tracing::trace_all(world, settings, seed);
        Self {
            direct: KdTree::build(buckets.direct),
            indirect: KdTree::build(buckets.indirect),
            caustic: KdTree::build(buckets.caustic),
            gather_points: Cached::default(),
            surface_points: Cached::default(),
        }
    }

    /// Irradiance at `hit` read straight from the maps: caustics, the direct
    /// map when it (not shadow rays) provides direct light, and the indirect
    /// map unless final gathering replaces it.
    pub fn irradiance(&self, hit: &Hit, settings: &PhotonSettings, indirect: bool) -> DVec3 {
        self.irradiance_at(hit.point, hit.normal, None, settings, indirect)
    }

    /// [`PhotonMaps::irradiance`] at any point, optionally counting only
    /// photons that arrived on one `side`.
    fn irradiance_at(
        &self,
        point: DVec3,
        normal: DVec3,
        side: Option<DVec3>,
        settings: &PhotonSettings,
        indirect: bool,
    ) -> DVec3 {
        let [direct_search, indirect_search, caustic_search] = searches(settings);
        let e = &settings.exposure;
        let mut total = estimate(&self.caustic, point, normal, side, caustic_search) * e.caustic;
        if indirect {
            total += estimate(&self.indirect, point, normal, side, indirect_search) * e.indirect;
        }
        if settings.direct_lighting == DirectLighting::Map {
            total += estimate(&self.direct, point, normal, side, direct_search) * e.direct;
        }
        total
    }

    /// [`PhotonMaps::irradiance`] (with the indirect map) computed once at
    /// every caustic photon, so caustics stay sharp, and every
    /// [`GATHER_STRIDE`]th photon of all maps, so it covers every lit surface.
    /// Shading then needs one nearest-point lookup instead of several density
    /// estimates. Built once per estimate settings.
    pub fn surface_points(&self, settings: &PhotonSettings) -> Arc<IrradiancePoints> {
        let key = (searches(settings), settings.exposure, settings.direct_lighting);
        self.surface_points.get_or_build(key, || {
            let maps = [&self.direct, &self.indirect, &self.caustic];
            let spread = maps.iter().flat_map(|m| m.photons()).step_by(GATHER_STRIDE);
            let sites = spread.chain(self.caustic.photons()).collect();
            let radius = settings.radius.indirect.max(settings.radius.caustic);
            IrradiancePoints::build(sites, radius, |p| {
                let n = p.normal.as_dvec3();
                self.irradiance_at(p.pos, n, Some(n), settings, true)
            })
        })
    }

    /// Total irradiance from all three maps at every [`GATHER_STRIDE`]th
    /// photon, for final gather rays to look up where they land. Built once
    /// per estimate settings.
    ///
    /// Every map is read with the indirect radius and count, treating them as
    /// one global map: caustics' tight estimates would turn stray caustic
    /// photons into bright specks that gather rays pick up as noise.
    pub fn gather_points(&self, settings: &PhotonSettings) -> Arc<IrradiancePoints> {
        let search = Search { radius: settings.radius.indirect, count: settings.gather.indirect };
        let e = settings.exposure;
        self.gather_points.get_or_build((search.radius, search.count, e), || {
            let maps = [&self.direct, &self.indirect, &self.caustic];
            let sites = maps.iter().flat_map(|m| m.photons()).step_by(GATHER_STRIDE).collect();
            IrradiancePoints::build(sites, search.radius, |p| {
                let n = p.normal.as_dvec3();
                let side = Some(n);
                estimate(&self.direct, p.pos, n, side, search) * e.direct
                    + estimate(&self.indirect, p.pos, n, side, search) * e.indirect
                    + estimate(&self.caustic, p.pos, n, side, search) * e.caustic
            })
        })
    }
}

/// How the direct, indirect and caustic maps are each searched.
fn searches(settings: &PhotonSettings) -> [Search; 3] {
    let (r, k) = (&settings.radius, &settings.gather);
    [
        Search { radius: r.direct, count: k.direct },
        Search { radius: r.indirect, count: k.indirect },
        Search { radius: r.caustic, count: k.caustic },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::Sphere;
    use crate::light::Light;
    use crate::material::Material;
    use crate::rng::Rng;

    /// A point light at the center of a sphere of radius `R` whose walls have
    /// diffuse reflectance `kd`.
    const R: f64 = 5.0;
    const LIGHT_POWER: f64 = 100.0;

    fn light_in_sphere(kd: f64) -> (World, PhotonSettings) {
        let mut world = World::empty();
        world.materials.push(Material {
            kd: DVec3::splat(kd),
            reflectivity: 0.0,
            transmissivity: 0.0,
            ..Material::default()
        });
        world.spheres.push(Sphere { center: DVec3::ZERO, radius: R, material: 0 });
        world.lights.push(Light::point(DVec3::ZERO, DVec3::ONE, DVec3::ONE));
        let settings = PhotonSettings {
            enabled: true,
            photons_per_light: 200_000,
            max_depth: 60,
            light_power: LIGHT_POWER,
            ..PhotonSettings::default()
        };
        (world, settings)
    }

    /// Average estimate over points spread around the sphere.
    fn mean_estimate(map: &KdTree) -> f64 {
        let mut rng = Rng::new(3);
        let n = 40;
        let total: f64 = (0..n)
            .map(|_| {
                let normal = rng.unit_vector();
                estimate(map, normal * R, normal, None, Search { radius: 1.5, count: 400 }).x
            })
            .sum();
        total / n as f64
    }

    #[test]
    fn direct_estimate_matches_inverse_square_irradiance() {
        let (world, settings) = light_in_sphere(0.0);
        let maps = PhotonMaps::build(&world, &settings, 1);
        let expected = LIGHT_POWER / (4.0 * std::f64::consts::PI * R * R);
        let got = mean_estimate(&maps.direct);
        assert!((got / expected - 1.0).abs() < 0.03, "direct {got} vs {expected}");
        assert!(maps.indirect.is_empty(), "black walls absorb everything");
    }

    /// A small panel facing down sends Φ cos θ / π per steradian, so straight
    /// below it at distance R the irradiance is Φ / (π R²).
    #[test]
    fn panel_light_photons_follow_its_cosine_lobe() {
        let (mut world, settings) = light_in_sphere(0.0);
        world.lights[0].shape =
            crate::light::LightShape::Rect { half_u: DVec3::X * 0.1, half_v: DVec3::Z * 0.1, normal: DVec3::NEG_Y };
        let maps = PhotonMaps::build(&world, &settings, 1);
        let mut rng = Rng::new(5);
        let n = 20;
        let got = (0..n)
            .map(|_| {
                // Points near the bottom, where the panel faces.
                let normal = (DVec3::NEG_Y + rng.unit_vector() * 0.05).normalize();
                estimate(&maps.direct, normal * R, normal, None, Search { radius: 1.5, count: 400 }).x
                    / (normal.dot(DVec3::NEG_Y) * normal.dot(DVec3::NEG_Y))
            })
            .sum::<f64>()
            / n as f64;
        let expected = LIGHT_POWER / (std::f64::consts::PI * R * R);
        assert!((got / expected - 1.0).abs() < 0.03, "panel {got} vs {expected}");
        assert!(maps.direct.photons().iter().all(|p| p.pos.y < 0.1), "a panel facing down lights nothing above it");
    }

    /// A clear glass ball beside the light: every photon that reaches it ends
    /// as a caustic on the black walls, so the caustic map's total power is the
    /// light's power times the share of directions the ball covers, whether
    /// caustics come from the main photons or a targeted pass.
    #[test]
    fn targeted_caustics_carry_the_same_power() {
        let (mut world, settings) = light_in_sphere(0.0);
        world.materials.push(Material { transmissivity: 1.0, reflectivity: 0.0, ..Material::default() });
        let (distance, radius) = (2.0, 0.8);
        world.spheres.push(Sphere { center: DVec3::new(distance, 0.0, 0.0), radius, material: 1 });
        let cos_half_angle = (1.0 - (radius / distance).powi(2)).sqrt();
        let expected = LIGHT_POWER * (1.0 - cos_half_angle) / 2.0;
        let total = |maps: &PhotonMaps| maps.caustic.photons().iter().map(|p| p.power.x).sum::<f64>();

        let untargeted = PhotonMaps::build(&world, &PhotonSettings { caustic_photons: 0, ..settings.clone() }, 1);
        let targeted = PhotonMaps::build(&world, &PhotonSettings { caustic_photons: 50_000, ..settings }, 1);
        for (name, maps) in [("untargeted", &untargeted), ("targeted", &targeted)] {
            let got = total(maps);
            assert!((got / expected - 1.0).abs() < 0.03, "{name} caustic power {got} vs {expected}");
        }
        // The targeted pass spends its photons on the ball, not the walls.
        assert!(targeted.caustic.len() > 4 * untargeted.caustic.len());
    }

    /// Precomputed surface points stand in for the density estimates they
    /// were made from: inside the gray sphere, looking up the nearest one
    /// gives the same indirect light.
    #[test]
    fn surface_points_match_density_estimates() {
        let (world, settings) = light_in_sphere(0.5);
        let search = PhotonTriple { direct: 1.5, indirect: 1.5, caustic: 1.5 };
        let settings = PhotonSettings {
            radius: search,
            gather: crate::scene::GatherCounts { direct: 400, indirect: 400, caustic: 400 },
            ..settings
        };
        let maps = PhotonMaps::build(&world, &settings, 1);
        let points = maps.surface_points(&settings);
        let mut rng = Rng::new(9);
        let n = 40;
        let (mut looked_up, mut estimated) = (0.0, 0.0);
        for _ in 0..n {
            let outward = rng.unit_vector();
            let hit = Hit { t: 0.0, point: outward * R, normal: outward, material: 0 };
            // Seen from inside the sphere, the surface faces the center.
            looked_up += points.lookup(hit.point, -outward).x;
            estimated += maps.irradiance(&hit, &settings, true).x;
        }
        assert!((looked_up / estimated - 1.0).abs() < 0.03, "precomputed {looked_up} vs density {estimated}");
        assert!(points.len() >= maps.caustic.len(), "every caustic photon is a site");
    }

    /// Inside a closed diffuse sphere every bounce spreads evenly, so the
    /// indirect irradiance is E0 (ρ + ρ² + …) = E0 ρ / (1 - ρ).
    #[test]
    fn roulette_conserves_energy_over_bounces() {
        let rho = 0.5;
        let (world, settings) = light_in_sphere(rho);
        let maps = PhotonMaps::build(&world, &settings, 1);
        let e0 = LIGHT_POWER / (4.0 * std::f64::consts::PI * R * R);
        let expected = e0 * rho / (1.0 - rho);
        let got = mean_estimate(&maps.indirect);
        assert!((got / expected - 1.0).abs() < 0.04, "indirect {got} vs {expected}");
    }
}
