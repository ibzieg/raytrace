//! Irradiance computed once at chosen photon positions, so later lookups need
//! only the nearest point (Christensen, "Faster Photon Map Global
//! Illumination").

use std::sync::{Arc, Mutex};

use glam::DVec3;
use rayon::prelude::*;

use super::Photon;
use super::kdtree::{KdTree, with_neighbors};

/// A point only serves surfaces whose normal is within about 25° of its own.
const MIN_NORMAL_COS: f32 = 0.9;

/// Irradiance stored at points on surfaces, each with the normal of the side
/// it was computed for, and how far lookups reach.
pub struct IrradiancePoints {
    tree: KdTree,
    radius: f64,
}

impl IrradiancePoints {
    /// Computes `irradiance(photon)` at each of `sites`, in parallel, for
    /// lookups reaching `radius`.
    pub fn build(sites: Vec<&Photon>, radius: f64, irradiance: impl Fn(&Photon) -> DVec3 + Sync) -> Self {
        let points = sites.into_par_iter().map(|p| Photon { power: irradiance(p), ..*p }).collect();
        Self { tree: KdTree::build(points), radius }
    }

    pub fn len(&self) -> usize {
        self.tree.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tree.is_empty()
    }

    /// The irradiance of the nearest point within the lookup radius facing
    /// about the same way as `facing`, or zero if there is none.
    pub fn lookup(&self, point: DVec3, facing: DVec3) -> DVec3 {
        with_neighbors(|heap| {
            let facing = facing.as_vec3();
            self.tree.nearest(point, 1, self.radius, |p| p.normal.dot(facing) > MIN_NORMAL_COS, heap);
            heap.peek().map_or(DVec3::ZERO, |n| self.tree.photons()[n.index as usize].power)
        })
    }
}

/// A value built on first use and rebuilt whenever its key (the settings it
/// depends on) changes. Shared across threads and renders.
pub struct Cached<K, V> {
    slot: Mutex<Option<(K, Arc<V>)>>,
}

impl<K, V> Default for Cached<K, V> {
    fn default() -> Self {
        Self { slot: Mutex::new(None) }
    }
}

impl<K: PartialEq, V> Cached<K, V> {
    pub fn get_or_build(&self, key: K, build: impl FnOnce() -> V) -> Arc<V> {
        let mut slot = self.slot.lock().unwrap();
        if let Some((k, value)) = &*slot
            && *k == key
        {
            return value.clone();
        }
        let value = Arc::new(build());
        *slot = Some((key, value.clone()));
        value
    }
}
