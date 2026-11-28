//! Projection maps: the directions from a light that reach glass or mirrors.

use glam::DVec3;
use rayon::prelude::*;

use crate::geometry::{Ray, World};
use crate::light::Light;
use crate::rng::Rng;

/// Cells of a projection map: equal-area bands of cos θ by slices of φ.
const ROWS: usize = 256;
const COLS: usize = 512;
/// Rays per cell side when deciding whether a cell sees a specular object.
const SAMPLES: usize = 2;

/// The directions from a light that reach glass or mirrors first, as a set of
/// equal-area cells (Jensen's projection map). Caustic photons are emitted
/// only into these, so they aren't wasted on diffuse surfaces.
pub struct ProjectionMap {
    cells: Vec<u32>,
}

impl ProjectionMap {
    /// Rays leave from scattered points on an area light, so a cell is marked
    /// if glass or a mirror is first in its direction from anywhere on it.
    pub fn new(world: &World, light: &Light) -> Self {
        let specular: Vec<bool> = (0..ROWS * COLS)
            .into_par_iter()
            .map(|cell| {
                (0..SAMPLES * SAMPLES).any(|k| {
                    let u = (k % SAMPLES) as f64 + 0.5;
                    let v = (k / SAMPLES) as f64 + 0.5;
                    let dir = cell_direction(cell, u / SAMPLES as f64, v / SAMPLES as f64);
                    let mut rng = Rng::new((cell * SAMPLES * SAMPLES + k) as u64);
                    let origin = light.sample(rng.next_f64(), rng.next_f64(), None).point;
                    world.intersect(&Ray::new(origin, dir), f64::INFINITY).is_some_and(|h| {
                        let m = &world.materials[h.material];
                        m.reflectivity + m.transmissivity > 0.0
                    })
                })
            })
            .collect();
        // Widen by a cell so objects narrower than the sampling still count.
        let cells = (0..ROWS * COLS)
            .filter(|&cell| {
                let (row, col) = ((cell / COLS) as isize, (cell % COLS) as isize);
                (-1..=1).any(|dr| {
                    let r = row + dr;
                    (0..ROWS as isize).contains(&r)
                        && (-1..=1).any(|dc| {
                            let c = (col + dc).rem_euclid(COLS as isize);
                            specular[r as usize * COLS + c as usize]
                        })
                })
            })
            .map(|cell| cell as u32)
            .collect();
        Self { cells }
    }

    pub fn is_empty(&self) -> bool {
        self.cells.is_empty()
    }

    /// Fraction of all directions the marked cells cover.
    pub fn coverage(&self) -> f64 {
        self.cells.len() as f64 / (ROWS * COLS) as f64
    }

    /// A uniformly distributed direction within the marked cells.
    pub fn sample(&self, rng: &mut Rng) -> DVec3 {
        let cell = self.cells[rng.below(self.cells.len())] as usize;
        cell_direction(cell, rng.next_f64(), rng.next_f64())
    }
}

/// The direction at (u, v) within a cell. Rows are uniform in cos θ, so every
/// cell covers the same solid angle.
fn cell_direction(cell: usize, u: f64, v: f64) -> DVec3 {
    let (row, col) = (cell / COLS, cell % COLS);
    let z = 1.0 - 2.0 * (row as f64 + u) / ROWS as f64;
    let phi = std::f64::consts::TAU * (col as f64 + v) / COLS as f64;
    let r = (1.0 - z * z).max(0.0).sqrt();
    DVec3::new(r * phi.cos(), r * phi.sin(), z)
}
