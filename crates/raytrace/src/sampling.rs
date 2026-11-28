//! Mapping uniform random numbers to directions.

use std::f64::consts::TAU;

use glam::DVec3;

/// A direction in the hemisphere around unit vector `n` for (u, v) in
/// [0, 1)², with density proportional to the cosine to `n`: how light leaves
/// a matte surface, and the best way to gather light arriving at one.
pub fn cosine_hemisphere(n: DVec3, u: f64, v: f64) -> DVec3 {
    let (t, b) = n.any_orthonormal_pair();
    let r = u.sqrt();
    let (sin, cos) = (TAU * v).sin_cos();
    t * (r * cos) + b * (r * sin) + n * (1.0 - u).sqrt()
}

/// The `k`th point of the R2 sequence in [0, 1)² (Roberts, "The Unreasonable
/// Effectiveness of Quasirandom Sequences"): any run of consecutive points
/// covers the square evenly, so a few of them average well.
pub fn r2(k: u32) -> (f64, f64) {
    // 1/g and 1/g² for g the plastic number, the real root of x³ = x + 1.
    const A1: f64 = 0.754_877_666_246_692_8;
    const A2: f64 = 0.569_840_290_998_053_3;
    let k = k as f64;
    ((0.5 + A1 * k).fract(), (0.5 + A2 * k).fract())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sixteen consecutive points land one in each cell of a 4×4 grid or
    /// close to it: no cell gets more than two.
    #[test]
    fn r2_points_spread_evenly() {
        let mut cells = [0; 16];
        for k in 0..16 {
            let (u, v) = r2(k);
            assert!((0.0..1.0).contains(&u) && (0.0..1.0).contains(&v));
            cells[(u * 4.0) as usize + 4 * (v * 4.0) as usize] += 1;
        }
        assert!(cells.iter().all(|&c| c <= 2), "{cells:?}");
    }

    /// Cosine-weighted directions stay in the hemisphere and average to
    /// cos θ = 2/3.
    #[test]
    fn cosine_hemisphere_has_the_right_mean_cosine() {
        let n = DVec3::new(1.0, 2.0, -0.5).normalize();
        let steps = 100;
        let mut sum = 0.0;
        for i in 0..steps {
            for j in 0..steps {
                let d = cosine_hemisphere(n, (i as f64 + 0.5) / steps as f64, (j as f64 + 0.5) / steps as f64);
                assert!((d.length() - 1.0).abs() < 1e-12 && d.dot(n) >= 0.0);
                sum += d.dot(n);
            }
        }
        let mean = sum / (steps * steps) as f64;
        assert!((mean - 2.0 / 3.0).abs() < 1e-3, "{mean}");
    }
}
