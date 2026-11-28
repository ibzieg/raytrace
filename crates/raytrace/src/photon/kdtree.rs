//! A balanced kd-tree over photons, with radius and k-nearest searches.

use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::BinaryHeap;

use glam::DVec3;

use super::Photon;

/// A photon found by [`KdTree::nearest`]: its index into
/// [`KdTree::photons`] and squared distance. Ordered by distance.
#[derive(Clone, Copy, Debug)]
pub struct Neighbor {
    pub d2: f64,
    pub index: u32,
}

impl PartialEq for Neighbor {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Neighbor {}

impl PartialOrd for Neighbor {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Neighbor {
    fn cmp(&self, other: &Self) -> Ordering {
        self.d2.total_cmp(&other.d2)
    }
}

thread_local! {
    static NEIGHBORS: RefCell<BinaryHeap<Neighbor>> = RefCell::default();
}

/// Runs `f` with this thread's reusable neighbor heap, so searches don't
/// allocate.
pub fn with_neighbors<R>(f: impl FnOnce(&mut BinaryHeap<Neighbor>) -> R) -> R {
    NEIGHBORS.with_borrow_mut(f)
}

/// Pending subtrees during a search: deeper than any balanced tree that fits
/// in memory.
const STACK_DEPTH: usize = 64;

/// Balanced kd-tree stored implicitly: for any range `lo..hi`, the node is at
/// the midpoint and its subtrees are the two halves on either side.
#[derive(Default)]
pub struct KdTree {
    photons: Vec<Photon>,
}

impl KdTree {
    pub fn build(mut photons: Vec<Photon>) -> Self {
        build_range(&mut photons);
        Self { photons }
    }

    pub fn len(&self) -> usize {
        self.photons.len()
    }

    pub fn is_empty(&self) -> bool {
        self.photons.is_empty()
    }

    /// All photons, in kd-tree order.
    pub fn photons(&self) -> &[Photon] {
        &self.photons
    }

    /// Calls `f(photon, squared_distance)` for every photon within `radius`
    /// of `point`.
    pub fn for_each_within(&self, point: DVec3, radius: f64, mut f: impl FnMut(&Photon, f64)) {
        let r2 = radius * radius;
        let mut stack = [(0, 0); STACK_DEPTH];
        stack[0] = (0, self.photons.len());
        let mut top = 1;
        while top > 0 {
            top -= 1;
            let (lo, hi) = stack[top];
            if lo >= hi {
                continue;
            }
            let mid = (lo + hi) / 2;
            let p = &self.photons[mid];
            let d2 = p.pos.distance_squared(point);
            if d2 < r2 {
                f(p, d2);
            }
            let delta = point[p.axis as usize] - p.pos[p.axis as usize];
            let (near, far) = if delta < 0.0 { ((lo, mid), (mid + 1, hi)) } else { ((mid + 1, hi), (lo, mid)) };
            if delta * delta < r2 {
                stack[top] = far;
                top += 1;
            }
            stack[top] = near;
            top += 1;
        }
    }

    /// Finds the `k` photons nearest `point` within `max_radius` that pass
    /// `accept`, leaving them in `heap` (farthest on top). Returns the squared
    /// radius they cover: the farthest one's distance once `k` are found,
    /// otherwise `max_radius` squared.
    pub fn nearest(
        &self,
        point: DVec3,
        k: usize,
        max_radius: f64,
        mut accept: impl FnMut(&Photon) -> bool,
        heap: &mut BinaryHeap<Neighbor>,
    ) -> f64 {
        heap.clear();
        let mut r2 = max_radius * max_radius;
        if k == 0 {
            return r2;
        }
        // Each entry carries the squared distance to its splitting plane, so
        // far subtrees are skipped if the radius has shrunk by the time they
        // are popped.
        let mut stack = [(0, 0, 0.0); STACK_DEPTH];
        stack[0] = (0, self.photons.len(), 0.0);
        let mut top = 1;
        while top > 0 {
            top -= 1;
            let (lo, hi, plane_d2) = stack[top];
            if lo >= hi || plane_d2 >= r2 {
                continue;
            }
            let mid = (lo + hi) / 2;
            let p = &self.photons[mid];
            let d2 = p.pos.distance_squared(point);
            if d2 < r2 && accept(p) {
                if heap.len() == k {
                    heap.pop();
                }
                heap.push(Neighbor { d2, index: mid as u32 });
                if heap.len() == k {
                    r2 = heap.peek().map_or(r2, |n| n.d2);
                }
            }
            let delta = point[p.axis as usize] - p.pos[p.axis as usize];
            let (near, far) = if delta < 0.0 { ((lo, mid), (mid + 1, hi)) } else { ((mid + 1, hi), (lo, mid)) };
            stack[top] = (far.0, far.1, delta * delta);
            stack[top + 1] = (near.0, near.1, 0.0);
            top += 2;
        }
        r2
    }
}

fn build_range(photons: &mut [Photon]) {
    if photons.len() <= 1 {
        return;
    }
    let (min, max) =
        photons.iter().fold((DVec3::INFINITY, DVec3::NEG_INFINITY), |(lo, hi), p| (lo.min(p.pos), hi.max(p.pos)));
    let extent = max - min;
    let axis = if extent.x >= extent.y && extent.x >= extent.z {
        0
    } else if extent.y >= extent.z {
        1
    } else {
        2
    };
    let mid = photons.len() / 2;
    photons.select_nth_unstable_by(mid, |a, b| a.pos[axis].total_cmp(&b.pos[axis]));
    photons[mid].axis = axis as u8;
    let (left, rest) = photons.split_at_mut(mid);
    rayon::join(|| build_range(left), || build_range(&mut rest[1..]));
}

#[cfg(test)]
mod tests {
    use glam::Vec3;

    use super::*;
    use crate::rng::Rng;

    fn random_photons(seed: u64) -> Vec<Photon> {
        let mut rng = Rng::new(seed);
        (0..5000)
            .map(|_| {
                let pos = DVec3::new(rng.next_f64(), rng.next_f64(), rng.next_f64()) * 10.0;
                Photon::new(pos, DVec3::ONE, Vec3::Z)
            })
            .collect()
    }

    #[test]
    fn radius_search_matches_brute_force() {
        let photons = random_photons(7);
        let tree = KdTree::build(photons.clone());
        let mut rng = Rng::new(8);
        for _ in 0..50 {
            let q = DVec3::new(rng.next_f64(), rng.next_f64(), rng.next_f64()) * 10.0;
            let radius = 0.2 + rng.next_f64();
            let expected = photons.iter().filter(|p| p.pos.distance_squared(q) < radius * radius).count();
            let mut got = 0;
            tree.for_each_within(q, radius, |_, _| got += 1);
            assert_eq!(expected, got);
        }
    }

    #[test]
    fn nearest_matches_brute_force() {
        let photons = random_photons(11);
        let tree = KdTree::build(photons.clone());
        let mut rng = Rng::new(12);
        let mut heap = BinaryHeap::new();
        for k in [1, 7, 50] {
            for _ in 0..30 {
                let q = DVec3::new(rng.next_f64(), rng.next_f64(), rng.next_f64()) * 10.0;
                let max_radius = 0.3 + rng.next_f64() * 2.0;
                let mut expected: Vec<f64> = photons
                    .iter()
                    .map(|p| p.pos.distance_squared(q))
                    .filter(|&d2| d2 < max_radius * max_radius)
                    .collect();
                expected.sort_by(f64::total_cmp);
                expected.truncate(k);

                let r2 = tree.nearest(q, k, max_radius, |_| true, &mut heap);
                let mut got: Vec<f64> = heap.iter().map(|n| n.d2).collect();
                got.sort_by(f64::total_cmp);
                assert_eq!(expected, got);
                let expected_r2 = if expected.len() == k { expected[k - 1] } else { max_radius * max_radius };
                assert_eq!(r2, expected_r2);
            }
        }
    }
}
