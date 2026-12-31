//! DM's transforms: `[a, b, c, d, e, f]` as in matrix(), x' = a x + b y + c, y' = d x + e y + f, with
//! y upward.

pub type Affine = [f32; 6];

pub const SAME: Affine = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0];

pub fn at(m: &Affine, x: f32, y: f32) -> (f32, f32) {
    (m[0] * x + m[1] * y + m[2], m[3] * x + m[4] * y + m[5])
}

/// First `b`, then `a`.
pub fn after(a: &Affine, b: &Affine) -> Affine {
    let (c, f) = at(a, b[2], b[5]);
    [a[0] * b[0] + a[1] * b[3], a[0] * b[1] + a[1] * b[4], c, a[3] * b[0] + a[4] * b[3], a[3] * b[1] + a[4] * b[4], f]
}

/// `m` with (`x`, `y`) as the middle.
pub fn about(m: &Affine, x: f32, y: f32) -> Affine {
    after(&[1.0, 0.0, x, 0.0, 1.0, y], &after(m, &[1.0, 0.0, -x, 0.0, 1.0, -y]))
}

/// `None` for one that leaves nothing to see.
pub fn inverse(m: &Affine) -> Option<Affine> {
    let det = m[0] * m[4] - m[1] * m[3];
    if !m.iter().all(|v| v.is_finite()) || det.abs() < 1e-6 {
        return None;
    }
    let (a, b, d, e) = (m[4] / det, -m[1] / det, -m[3] / det, m[0] / det);
    Some([a, b, -(a * m[2] + b * m[5]), d, e, -(d * m[2] + e * m[5])])
}

/// The part `t` (0 to 1) of the way. Rotations turn, they do not shrink on the way.
pub fn between(a: &Affine, b: &Affine, t: f32) -> Affine {
    let mix = |a: f32, b: f32| a + (b - a) * t;
    // Rotated clockwise by an angle after stretching in x and y.
    let parts = |m: &Affine| {
        let (sx, sy) = (m[0].hypot(m[3]), m[1].hypot(m[4]));
        let straight = (m[0] * m[1] + m[3] * m[4]).abs() < 1e-3 * (sx * sy).max(1e-6);
        (straight && m[0] * m[4] - m[1] * m[3] > 0.0).then(|| ((-m[3]).atan2(m[0]), sx, sy))
    };
    match (parts(a), parts(b)) {
        (Some(p), Some(q)) => {
            let turn = (q.0 - p.0 + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
            let (s, c) = (p.0 + turn * t).sin_cos();
            let (sx, sy) = (mix(p.1, q.1), mix(p.2, q.2));
            [c * sx, s * sy, mix(a[2], b[2]), -s * sx, c * sy, mix(a[5], b[5])]
        }
        _ => std::array::from_fn(|i| mix(a[i], b[i])),
    }
}

/// A picture on the canvas; `at` is its top left corner.
pub struct Bent {
    pub px: Vec<[u8; 4]>,
    pub size: (u32, u32),
    pub at: (i32, i32),
}

/// Draw the rectangle `size` of a sheet, whose bottom left corner is at the game pixel `place`, as `m`
/// has it, on a canvas of `canvas` pixels with `scale` of them to a game pixel. Only what is on it.
pub fn bend(px: &[[u8; 4]], stride: usize, size: (u32, u32), place: (i32, i32), m: &Affine, canvas: (u32, u32), scale: f32) -> Option<Bent> {
    let back = inverse(m)?;
    let (x0, y0) = (place.0 as f32, place.1 as f32);
    let (x1, y1) = (x0 + size.0 as f32, y0 + size.1 as f32);
    let corners = [(x0, y0), (x1, y0), (x0, y1), (x1, y1)].map(|(x, y)| {
        let (x, y) = at(m, x, y);
        (x * scale, canvas.1 as f32 - y * scale)
    });
    let range = |of: fn(&(f32, f32)) -> f32, end: u32| {
        let (a, b) = corners.iter().map(of).fold((f32::MAX, f32::MIN), |r, v| (r.0.min(v), r.1.max(v)));
        ((a.floor().max(0.0)) as i32, (b.ceil().min(end as f32)) as i32)
    };
    let (xs, ys) = (range(|c| c.0, canvas.0), range(|c| c.1, canvas.1));
    if xs.0 >= xs.1 || ys.0 >= ys.1 {
        return None;
    }
    let mut out = Vec::with_capacity(((xs.1 - xs.0) * (ys.1 - ys.0)) as usize);
    for y in ys.0..ys.1 {
        let up = (canvas.1 as f32 - y as f32 - 0.5) / scale;
        for x in xs.0..xs.1 {
            let (u, v) = at(&back, (x as f32 + 0.5) / scale, up);
            // A hair inside, or the edge of a straight picture falls between two pixels.
            let (u, v) = ((u - x0 + 1e-3).floor(), (v - y0 + 1e-3).floor());
            let inside = u >= 0.0 && v >= 0.0 && u < size.0 as f32 && v < size.1 as f32;
            let from = inside.then(|| (size.1 - 1 - v as u32) as usize * stride + u as usize);
            out.push(from.and_then(|i| px.get(i)).copied().unwrap_or_default());
        }
    }
    Some(Bent { px: out, size: ((xs.1 - xs.0) as u32, (ys.1 - ys.0) as u32), at: (xs.0, ys.0) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: &Affine, b: &Affine) -> bool {
        a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-3)
    }

    /// turn(matrix(), 90), as the server sent it.
    const QUARTER: Affine = [0.0, 1.0, 0.0, -1.0, 0.0, 0.0];

    #[test]
    fn matrices() {
        assert_eq!(at(&QUARTER, 0.0, 1.0), (1.0, 0.0), "clockwise: up goes right");
        assert_eq!(at(&about(&QUARTER, 16.0, 16.0), 16.0, 16.0), (16.0, 16.0));
        let m = [2.0, 0.5, 3.0, -1.0, 1.5, 4.0];
        assert!(near(&after(&m, &inverse(&m).unwrap()), &SAME));
        assert_eq!(inverse(&[0.0; 6]), None);
        let half = between(&SAME, &QUARTER, 0.5);
        let r = std::f32::consts::FRAC_1_SQRT_2;
        assert!(near(&half, &[r, r, 0.0, -r, r, 0.0]), "{half:?}");
        assert!(near(&between(&SAME, &[3.0, 0.0, 8.0, 0.0, 3.0, 0.0], 0.5), &[2.0, 0.0, 4.0, 0.0, 2.0, 0.0]));
        // Mirrored: straight there
        assert!(near(&between(&SAME, &[-1.0, 0.0, 0.0, 0.0, 1.0, 0.0], 0.5), &[0.0, 0.0, 0.0, 0.0, 1.0, 0.0]));
    }

    /// A 2x2 picture: a b above c d.
    #[test]
    fn pictures() {
        let p = [1u8, 2, 3, 4].map(|n| [n; 4]);
        let show = |m: Affine| {
            let b = bend(&p, 2, (2, 2), (4, 4), &about(&m, 5.0, 5.0), (16, 16), 1.0).unwrap();
            (b.px.iter().map(|p| p[0]).collect::<Vec<_>>(), b.size, b.at)
        };
        assert_eq!(show(SAME), (vec![1, 2, 3, 4], (2, 2), (4, 10)));
        assert_eq!(show(QUARTER), (vec![3, 1, 4, 2], (2, 2), (4, 10)));
        assert_eq!(show([2.0, 0.0, 0.0, 0.0, 2.0, 0.0]), (vec![1, 1, 2, 2, 1, 1, 2, 2, 3, 3, 4, 4, 3, 3, 4, 4], (4, 4), (3, 9)));
        assert!(bend(&p, 2, (2, 2), (40, 4), &SAME, (16, 16), 1.0).is_none(), "off the canvas");
    }
}
