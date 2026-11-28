//! Emitting photons from the lights and following them through the scene.

use glam::DVec3;
use rayon::prelude::*;

use super::Photon;
use super::projection::ProjectionMap;
use crate::geometry::{Ray, World};
use crate::light::Light;
use crate::optics::{reflect, refract};
use crate::rng::Rng;
use crate::sampling::cosine_hemisphere;
use crate::scene::PhotonSettings;

/// Stored photons, sorted by the path that brought them.
#[derive(Default)]
pub struct Buckets {
    /// Straight from a light.
    pub direct: Vec<Photon>,
    /// After at least one diffuse bounce.
    pub indirect: Vec<Photon>,
    /// Through glass or mirrors only.
    pub caustic: Vec<Photon>,
}

impl Buckets {
    fn merge(mut self, mut o: Self) -> Self {
        self.direct.append(&mut o.direct);
        self.indirect.append(&mut o.indirect);
        self.caustic.append(&mut o.caustic);
        self
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Direct,
    Indirect,
    Caustic,
}

/// Which photons a tracing pass keeps.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Pass {
    /// Every photon.
    All,
    /// Direct and indirect only; a separate pass supplies the caustics.
    Global,
    /// Caustic paths only, from photons aimed at specular objects.
    Caustic,
}

/// Emits `photons_per_light` photons uniformly from each light. A light
/// emits `light_power` times its diffuse color in total. With
/// `caustic_photons`, a second pass aims that many more per light at glass and
/// mirrors through projection maps and supplies the caustics.
pub fn trace_all(world: &World, settings: &PhotonSettings, seed: u64) -> Buckets {
    let targeted = settings.caustic_photons > 0;
    let per_light = settings.photons_per_light.max(1) as usize;
    let total = per_light * world.lights.len();
    let global_pass = if targeted { Pass::Global } else { Pass::All };

    let mut buckets = (0..total)
        .into_par_iter()
        .fold(Buckets::default, |mut out, i| {
            let light = &world.lights[i / per_light];
            let power = light.diffuse * (settings.light_power / per_light as f64);
            let mut rng = Rng::new(seed.wrapping_mul(0x1000_0000_01B3) ^ i as u64);
            let ray = emit(light, &mut rng);
            trace_photon(world, settings, global_pass, ray, power, &mut rng, &mut out);
            out
        })
        .reduce(Buckets::default, Buckets::merge);

    if targeted {
        buckets.caustic = trace_caustics(world, settings, seed);
    }
    buckets
}

/// A photon's first ray: from a point light in any direction, or from
/// anywhere on an area light's surface like a matte emitter.
fn emit(light: &Light, rng: &mut Rng) -> Ray {
    if light.is_point() {
        return Ray::new(light.position, rng.unit_vector());
    }
    let s = light.sample(rng.next_f64(), rng.next_f64(), None);
    let normal = s.normal.unwrap_or(DVec3::Z);
    Ray::new(s.point, cosine_hemisphere(normal, rng.next_f64(), rng.next_f64()))
}

/// The targeted caustic pass: photons only in directions that reach glass or
/// mirrors.
fn trace_caustics(world: &World, settings: &PhotonSettings, seed: u64) -> Vec<Photon> {
    let per_light = settings.caustic_photons as usize;
    let maps: Vec<ProjectionMap> = world.lights.iter().map(|l| ProjectionMap::new(world, l)).collect();
    let caustics = (0..per_light * world.lights.len())
        .into_par_iter()
        .fold(Buckets::default, |mut out, i| {
            let (light, map) = (&world.lights[i / per_light], &maps[i / per_light]);
            if map.is_empty() {
                return out;
            }
            let mut rng = Rng::new(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ i as u64);
            let origin = light.sample(rng.next_f64(), rng.next_f64(), None);
            let dir = map.sample(&mut rng);
            // Directions are drawn evenly over the covered cells, so weight by
            // how strongly the light emits that way: for a point light, just
            // the covered share of its power.
            let emission = light.emission(&origin, dir) * 4.0 * std::f64::consts::PI;
            if emission <= 0.0 {
                return out;
            }
            let power = light.diffuse * (settings.light_power * map.coverage() * emission / per_light as f64);
            trace_photon(world, settings, Pass::Caustic, Ray::new(origin.point, dir), power, &mut rng, &mut out);
            out
        })
        .reduce(Buckets::default, Buckets::merge);
    caustics.caustic
}

/// Follows one photon, storing it at every surface with a diffuse part, and
/// choosing what happens next by Russian roulette: diffuse bounce, mirror
/// reflection, refraction or absorption, in proportion to the material's
/// reflectances. A diffuse bounce rescales the power by reflectance over
/// probability, so the expected power is right while color can shift.
fn trace_photon(
    world: &World,
    settings: &PhotonSettings,
    pass: Pass,
    mut ray: Ray,
    mut power: DVec3,
    rng: &mut Rng,
    out: &mut Buckets,
) {
    let mut kind = Kind::Direct;
    let mut internal = false;
    for _ in 0..=settings.max_depth {
        let Some(hit) = world.intersect(&ray, f64::INFINITY) else { return };
        let m = &world.materials[hit.material];
        if internal {
            // Inside glass: carry on to the far surface (or reflect inside).
            let (refracted, now_internal) = refract(&ray, &hit, true, m.effective_ior());
            (ray, internal) = (refracted, now_internal);
            continue;
        }

        let facing = hit.facing(ray.dir);
        let diffuse_part = (1.0 - m.reflectivity - m.transmissivity).max(0.0);
        if diffuse_part > 0.0 {
            let photon = Photon::new(hit.point, power, facing.as_vec3());
            match (kind, pass) {
                (Kind::Direct, Pass::All | Pass::Global) => out.direct.push(photon),
                (Kind::Indirect, Pass::All | Pass::Global) => out.indirect.push(photon),
                (Kind::Caustic, Pass::All | Pass::Caustic) => out.caustic.push(photon),
                _ => {}
            }
        }

        let diffuse = m.kd * diffuse_part;
        let p_diffuse = diffuse.element_sum() / 3.0;
        let xi = rng.next_f64();
        if xi < p_diffuse {
            if pass == Pass::Caustic {
                // Past a diffuse bounce the path is no longer a caustic.
                return;
            }
            power *= diffuse / p_diffuse;
            ray = Ray::new(hit.point, cosine_hemisphere(facing, rng.next_f64(), rng.next_f64()));
            kind = Kind::Indirect;
        } else if xi < p_diffuse + m.reflectivity {
            ray = reflect(&ray, &hit);
            kind = after_specular(kind);
        } else if xi < p_diffuse + m.reflectivity + m.transmissivity {
            (ray, internal) = refract(&ray, &hit, false, m.effective_ior());
            kind = after_specular(kind);
        } else {
            return;
        }
    }
}

/// Light that has bounced diffusely stays indirect after glass or mirrors;
/// only light → specular → diffuse paths are caustics.
fn after_specular(kind: Kind) -> Kind {
    if kind == Kind::Indirect { Kind::Indirect } else { Kind::Caustic }
}
