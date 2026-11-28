//! Reading irradiance from a photon map: density estimation over a disc.

use glam::DVec3;

use super::Photon;
use super::kdtree::{KdTree, with_neighbors};

/// How far a photon sits off the surface plane and still counts, as a fraction
/// of the search radius. Flattens the search sphere into a disc so photons on
/// nearby perpendicular surfaces don't bleed in.
const SEARCH_COMPRESSION: f64 = 0.22;

/// The cone filter's weights (1 - d²/r²) average 1/2 over the disc, so
/// estimates are scaled back up by this.
const CONE_NORMALIZATION: f64 = 2.0;

/// How a map is read: the `count` nearest photons within `radius`, or every
/// photon within it if `count` is 0.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Search {
    pub radius: f64,
    pub count: u32,
}

/// Irradiance at `point` on a surface with `normal`, estimated from the
/// photons around it with a cone (linear in d²) filter over a compressed disc.
/// With `side`, only photons that arrived on that side of the surface count.
pub fn estimate(map: &KdTree, point: DVec3, normal: DVec3, side: Option<DVec3>, search: Search) -> DVec3 {
    if map.is_empty() {
        return DVec3::ZERO;
    }
    let Search { radius, count } = search;
    let slab = radius * SEARCH_COMPRESSION;
    let side = side.map(|s| s.as_vec3());
    let on_disc = |p: &Photon| (p.pos - point).dot(normal).abs() < slab && side.is_none_or(|s| p.normal.dot(s) > 0.0);
    let mut sum = DVec3::ZERO;
    let r2 = if count == 0 {
        let r2 = radius * radius;
        map.for_each_within(point, radius, |p, d2| {
            if on_disc(p) {
                sum += p.power * (1.0 - d2 / r2);
            }
        });
        r2
    } else {
        with_neighbors(|heap| {
            let r2 = map.nearest(point, count as usize, radius, on_disc, heap);
            for n in heap.iter() {
                sum += map.photons()[n.index as usize].power * (1.0 - n.d2 / r2);
            }
            r2
        })
    };
    sum * (CONE_NORMALIZATION / (std::f64::consts::PI * r2))
}
