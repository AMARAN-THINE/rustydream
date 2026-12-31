//! The `filters` of things: blur, outline, drop_shadow, colour matrix and alpha mask, on finished pixels.
//!
//! The steps, sizes and rounding are those BYOND 516.1688 was measured to use by the Fugue project
//! (github.com/toomykins/fugue, commit 5a1db95, public domain): `shell/shaders/sprite.frag`,
//! `shell/compositionplan.cpp`, `shell/blurkernel.h`. The pictures in `tests/data/shadow` are of
//! BYOND's own client and come from there too.
//!
//! Not done: motion_blur, wave, ripple, displace, radial_blur, angular_blur, rays, layer, bloom, and
//! masks that are a render_source.

use byond_protocol::datum::Filter;

/// A picture that grows as filters are applied. Rows go down, colours are multiplied by alpha.
#[derive(Clone, Debug, PartialEq)]
pub struct Pic {
    pub w: i32,
    pub h: i32,
    pub px: Vec<[u8; 4]>,
    /// Where the first pixel is now, seen from where it was at first: 0 or less.
    pub left: i32,
    pub top: i32,
}

/// Larger pictures are not filtered: a mistake on the server must not stop the client.
const MAX_SIDE: i32 = 2048;

/// Whether `apply` does something for this kind of filter.
pub fn known(f: &Filter) -> bool {
    match f.kind {
        1 | 2 | 3 => true,
        7 => mask_icon(f).is_some(),
        9 => f.matrix.is_some(),
        _ => false,
    }
}

/// The icon file of an alpha mask.
pub fn mask_icon(f: &Filter) -> Option<u32> {
    f.icon.filter(|&i| f.kind == 7 && f.render_source.is_empty() && i != 0xffff)
}

impl Pic {
    pub fn new(w: i32, h: i32, px: Vec<[u8; 4]>) -> Pic {
        assert_eq!(px.len(), (w * h) as usize);
        Pic { w, h, px, left: 0, top: 0 }
    }

    /// Clear outside the picture.
    #[inline(always)]
    fn at(&self, x: i32, y: i32) -> [u8; 4] {
        if x < 0 || y < 0 || x >= self.w || y >= self.h { [0; 4] } else { self.px[(y * self.w + x) as usize] }
    }

    /// `other` in front, its first pixel at `at` of this one's first; the picture grows to hold both.
    pub fn cover(self, other: &Pic, at: (i32, i32)) -> Pic {
        let (x0, y0) = (at.0.min(0), at.1.min(0));
        let (w, h) = (self.w.max(at.0 + other.w) - x0, self.h.max(at.1 + other.h) - y0);
        let mut out = self.map(w, h, (x0, y0), |p, x, y| p.at(x, y));
        for y in 0..other.h {
            for x in 0..other.w {
                let d = &mut out.px[((y + at.1 - y0) * w + x + at.0 - x0) as usize];
                *d = over(other.px[(y * other.w + x) as usize], *d);
            }
        }
        out
    }

    /// A new picture whose first pixel is at `from` of this one; `f` gets places in this one.
    fn map(&self, w: i32, h: i32, from: (i32, i32), f: impl Fn(&Pic, i32, i32) -> [u8; 4]) -> Pic {
        let px = (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).map(|(x, y)| f(self, x + from.0, y + from.1)).collect();
        Pic { w, h, px, left: self.left + from.0, top: self.top + from.1 }
    }

    /// Room for `pad` more pixels on every side?
    fn grows(&self, pad: i32) -> bool {
        self.w.max(self.h) + 2 * pad <= MAX_SIDE
    }

    /// Between four pixels, as Direct3D 9 does it: weights in steps of 1/256.
    fn alpha_between(&self, x: f64, y: f64) -> f64 {
        let snap = |v: f64, size: i32| ((v + 0.5) / size as f64 * 1048576.0 + 0.5).floor() / 1048576.0 * size as f64 - 0.5;
        let (x, y) = (snap(x, self.w), snap(y, self.h));
        let (bx, by) = (x.floor() as i32, y.floor() as i32);
        let w = weights(x, y);
        let a = |dx, dy| self.at(bx + dx, by + dy)[3] as f64 / 255.0;
        ((w[0] * a(0, 0) + w[1] * a(1, 0) + w[2] * a(0, 1) + w[3] * a(1, 1)) * 65535.0 + 0.5).floor() / 65535.0
    }

    /// One step of an outline: a ring `t` wide around what is there.
    fn ring(&self, t: f64, color: [f64; 4], flags: u16) -> Pic {
        let pad = t.ceil() as i32;
        if !self.grows(pad) {
            return self.clone();
        }
        let (sharp, square) = (flags & 1 != 0, flags & 2 != 0);
        let d = if square { t } else { t * std::f64::consts::FRAC_1_SQRT_2 };
        self.map(self.w + 2 * pad, self.h + 2 * pad, (-pad, -pad), |p, x, y| {
            let src = p.at(x, y);
            if src[3] == 255 {
                return src;
            }
            let own = src[3] as f64 / 255.0;
            let a: f64 = own + [(-t, 0.), (t, 0.), (0., -t), (0., t), (-d, -d), (d, -d), (-d, d), (d, d)].iter().map(|o| p.alpha_between(x as f64 + o.0, y as f64 + o.1)).sum::<f64>();
            let a = if sharp { if a >= 0.75 { 1.0 } else { 0.0 } } else { a.min(1.0) };
            let ring = (1.0 - own) * color[3] * a;
            std::array::from_fn(|i| byte(src[i] as f64 / 255.0 + if i < 3 { color[i] * ring } else { ring }))
        })
    }

    /// Wide outlines are made in steps, each wider than the last.
    fn outline(mut self, size: f64, color: [f64; 4], flags: u16) -> Pic {
        fn ladder(mut p: Pic, mut left: f64, color: [f64; 4], flags: u16) -> Pic {
            if left <= 1.0 {
                return p.ring(left.max(0.0), color, flags);
            }
            let square = flags & 2 != 0;
            let mut step = 1.0;
            for _ in 0..16 {
                if !square && 2.0 * step >= left && step > 2.0 {
                    step = left * 0.5;
                }
                p = p.ring(step, color, flags);
                left -= step;
                step *= if square { 2.0 } else { 1.75 };
                if left <= step {
                    return p.ring(left, color, flags);
                }
            }
            p
        }
        // Sharp round ones begin with a square one.
        if flags == 1 && size > 1.5 {
            let first = (size * 0.5).floor().max(1.0);
            self = ladder(self, first, color, 3);
            return ladder(self, size - first, color, flags);
        }
        ladder(self, size, color, flags)
    }

    fn blur(mut self, size: f64) -> Pic {
        for size in blur_steps(size) {
            let k = kernel(size);
            let r = k.radius;
            if !self.grows(r) {
                return self;
            }
            let line = |p: &Pic, x: i32, y: i32, (dx, dy): (i32, i32)| {
                let mut sum = p.at(x, y).map(|c| c as f64 * k.middle);
                for &(at, weight) in &k.pairs {
                    for at in [at, -at] {
                        let b = at.floor();
                        let f = ((at - b) * 256.0 + 0.5).floor() / 256.0;
                        let b = b as i32;
                        let (m, n) = (p.at(x + dx * b, y + dy * b), p.at(x + dx * (b + 1), y + dy * (b + 1)));
                        for i in 0..4 {
                            sum[i] += (m[i] as f64 + (n[i] as f64 - m[i] as f64) * f) * weight;
                        }
                    }
                }
                sum.map(|c| byte(c / 255.0))
            };
            self = self.map(self.w + 2 * r, self.h + 2 * r, (-r, -r), |p, x, y| line(p, x, y, (1, 0)));
            self = self.map(self.w, self.h, (0, 0), |p, x, y| line(p, x, y, (0, 1)));
        }
        self
    }

    /// `x` and `y` go right and down.
    fn shadow(self, size: f64, color: [f64; 4], (x, y): (f64, f64), grow: f64) -> Pic {
        // Room for the picture and for its moved copy.
        let (x0, y0) = (x.min(0.0).floor() as i32, y.min(0.0).floor() as i32);
        let (w, h) = (self.w + x.max(0.0).ceil() as i32 - x0, self.h + y.max(0.0).ceil() as i32 - y0);
        if w.max(h) > MAX_SIDE {
            return self;
        }
        let dye = |a: f64| -> [u8; 4] {
            let a = a * color[3];
            std::array::from_fn(|i| byte(if i < 3 { color[i] * a * a } else { a }))
        };
        let moved = |p: &Pic, px: i32, py: i32| -> [f64; 4] {
            let (sx, sy) = (px as f64 - x, py as f64 - y);
            if sx < -0.5 || sy < -0.5 || sx >= p.w as f64 - 0.5 || sy >= p.h as f64 - 0.5 {
                return [0.0; 4];
            }
            let (sx, sy) = (sx.clamp(0.0, p.w as f64 - 1.0), sy.clamp(0.0, p.h as f64 - 1.0));
            let (bx, by, w) = (sx.floor() as i32, sy.floor() as i32, weights(sx, sy));
            let c = |dx: i32, dy: i32| p.at((bx + dx).min(p.w - 1), (by + dy).min(p.h - 1));
            let four = [c(0, 0), c(1, 0), c(0, 1), c(1, 1)];
            std::array::from_fn(|i| ((0..4).map(|k| w[k] * four[k][i] as f64 / 255.0).sum::<f64>() * 65535.0 + 0.5).floor() / 65535.0)
        };
        let mut s = if grow > 0.0 {
            let seed = self.map(w, h, (x0, y0), |p, x, y| moved(p, x, y).map(byte));
            let mut s = seed.outline(grow, [1.0; 4], 0);
            s.px.iter_mut().for_each(|p| *p = dye(p[3] as f64 / 255.0));
            s
        } else {
            self.map(w, h, (x0, y0), |p, x, y| dye(moved(p, x, y)[3]))
        };
        if size >= 0.001 {
            s = s.blur(size);
        }
        let at = (self.left - s.left, self.top - s.top);
        s.cover(&self, at)
    }

    /// Only what the mask covers stays; 1 = MASK_INVERSE, 2 = MASK_SWAP. The mask is centred, `x` and `y` right and down.
    fn mask(self, mask: &Pic, (x, y): (i32, i32), flags: u16) -> Pic {
        let (dx, dy) = ((self.w - mask.w) / 2 + x, (self.h - mask.h) / 2 + y);
        self.map(self.w, self.h, (0, 0), |p, x, y| {
            let (own, over) = (p.at(x, y), mask.at(x - dx, y - dy));
            let (shown, by) = if flags & 2 != 0 { (over, own[3]) } else { (own, over[3]) };
            let by = if flags & 1 != 0 { 255 - by } else { by } as u32;
            shown.map(|c| ((c as u32 * by + 127) / 255) as u8)
        })
    }

    fn recolored(mut self, m: &[f32; 20]) -> Pic {
        for p in &mut self.px {
            let a = p[3] as u32;
            let plain = if a == 0 { [0; 4] } else { [p[0], p[1], p[2], 255].map(|c| (c as u32 * 255 / a).min(255) as u8) };
            let c = crate::live::recolor([plain[0], plain[1], plain[2], p[3]], m);
            *p = [c[0], c[1], c[2], 255].map(|v| (v as u32 * c[3] as u32 / 255) as u8);
        }
        self
    }

    /// All `filters` in order. `icon` gives the picture of a mask's icon file.
    pub fn apply(mut self, filters: &[Filter], icon: impl Fn(u32) -> Option<Pic>) -> Pic {
        for f in filters {
            let color = f.color.unwrap_or(if f.kind == 3 { [0; 4] } else { [0, 0, 0, 255] }).map(|c| c as f64 / 255.0);
            let number = |v: f32| if v.is_finite() { (v as f64).clamp(-512.0, 512.0) } else { 0.0 };
            let (size, x, y) = (number(f.size.unwrap_or(0.0)), number(f.x), -number(f.y));
            self = match f.kind {
                1 => self.blur(size),
                2 => self.outline(size, color, f.flags),
                3 if size >= 0.0 => self.shadow(size, color, (x, y), number(f.offset.unwrap_or(0.0))),
                7 => match mask_icon(f).and_then(&icon) {
                    Some(m) => self.mask(&m, (x.round() as i32, y.round() as i32), f.flags),
                    None => self,
                },
                9 => match &f.matrix {
                    Some(m) => self.recolored(m),
                    None => self,
                },
                _ => self,
            };
        }
        self
    }
}

/// The drop_shadow of a whole plane, which is as large as the screen: the same picture as
/// [`Pic::apply`], to a step or two of colour, but fast enough for every frame.
pub struct PlaneShadow {
    /// How many rows and columns it can come from.
    pub reach: i32,
    color: [u8; 3],
    /// Alpha of the shadow, and how the rows weigh in it (32768 is all).
    alpha: u16,
    weights: Vec<i16>,
    at: (i32, i32),
    grow: bool,
}

impl PlaneShadow {
    /// `None` for what it can not do: other filters, inner shadows, larger ones.
    pub fn new(f: &Filter, tile: u32) -> Option<PlaneShadow> {
        let (size, c) = (f.size? as f64, f.color?);
        let grow = f.offset.unwrap_or(0.0);
        if f.kind != 3 || !(0.0..=6.0).contains(&size) || !(0.0..=1.0).contains(&grow) || f.x.abs().max(f.y.abs()) > 16.0 || tile != 32 || c[3] == 0 {
            return None;
        }
        // The samples of the kernel lie between two pixels so that these weights come out.
        let mut weights = vec![i16::MAX];
        if size >= 0.001 {
            let k = kernel(size);
            let mut w = vec![0.0; k.radius as usize + 1];
            w[0] = k.middle;
            for (at, weight) in k.pairs {
                let (b, part) = (at.floor() as usize, at.fract());
                w[b] += weight * (1.0 - part);
                if let Some(next) = w.get_mut(b + 1) {
                    *next += weight * part;
                }
            }
            weights = w.iter().map(|w| (w * 32768.0).round().min(32767.0) as i16).collect();
        }
        let at = (f.x.round() as i32, -f.y.round() as i32);
        let grow = grow > 0.0;
        Some(PlaneShadow { reach: weights.len() as i32 - 1 + grow as i32 + at.0.abs().max(at.1.abs()), color: [c[0], c[1], c[2]], alpha: c[3] as u16, weights, at, grow })
    }

    /// For the graphics chip.
    pub fn told(&self) -> ss13_draw::Shadow<'_> {
        ss13_draw::Shadow { color: self.color, alpha: self.alpha as u8, weights: &self.weights, at: self.at, grow: self.grow }
    }

    /// The shadow of `px`, rows of `w`, without the first and last `reach` rows. Only the rows
    /// `first..last` of `px` are on the screen; nothing outside it throws a shadow.
    pub fn cast(&self, px: &[[u8; 4]], w: usize, first: usize, last: usize) -> Vec<[u8; 4]> {
        let (rows, reach) = (px.len() / w, self.reach as usize);
        // Clear columns on both sides, so that no step looks outside.
        let side = reach + 1;
        let wide = w + 2 * side;
        let mut a = vec![0u16; wide * rows];
        for y in first..last.min(rows) {
            let from = y as i32 + self.at.1;
            if (0..rows as i32).contains(&from) {
                let to = ((from as usize * wide + side) as i32 + self.at.0) as usize;
                a[to..to + w].iter_mut().zip(&px[y * w..(y + 1) * w]).for_each(|(a, p)| *a = p[3] as u16);
            }
        }
        if a.iter().all(|&a| a == 0) {
            return vec![[0; 4]; w * (rows - 2 * reach)];
        }
        let part = |v: u16| (v + 128 + (v >> 8)) >> 8; // of 255
        if self.grow {
            // One step of `ring`: 1.34 of a pixel, 1.41 of those beside it, half of the corners.
            let mut out = vec![0u16; a.len()];
            for y in 1..rows - 1 {
                let n = wide - 2;
                let near = |dx: usize, dy: usize| &a[(y + dy - 1) * wide + dx..][..n];
                let (u0, u1, u2, o0, o1, o2, d0, d1, d2) = (near(0, 0), near(1, 0), near(2, 0), near(0, 1), near(1, 1), near(2, 1), near(0, 2), near(1, 2), near(2, 2));
                let to = &mut out[y * wide + 1..][..n];
                for i in 0..n {
                    let sum = ((o1[i] * 21 + (o0[i] + o2[i] + u1[i] + d1[i]) * 23 + (u0[i] + u2[i] + d0[i] + d2[i]) * 8) >> 4).min(255);
                    to[i] = o1[i] + part((255 - o1[i]) * sum);
                }
            }
            a = out;
        }
        // 64ths, for the sums.
        a.iter_mut().for_each(|a| *a = part(*a * self.alpha) << 6);
        let mut out = Vec::with_capacity(w * (rows - 2 * reach));
        let mut sum = vec![0u16; wide];
        let mut line = vec![0u16; w];
        let [r, g, b] = self.color.map(|c| part(c as u16 * self.alpha));
        // Down, for the rows that are wanted; then along each.
        for y in reach..rows - reach {
            weigh(&mut sum, &a, y * wide, wide, &self.weights);
            weigh(&mut line, &sum, side, 1, &self.weights);
            out.extend(line.iter().map(|&l| {
                let v = ((l + 32) >> 6).min(255);
                [part(r * v) as u8, part(g * v) as u8, part(b * v) as u8, v as u8]
            }));
        }
        out
    }
}

/// Each `to[x]` is `src[at + x]` and those `step`, 2 `step`... before and after it, weighed. No
/// number in `src` is over 16383, so that two of them fit in an i16.
fn weigh(to: &mut [u16], src: &[u16], at: usize, step: usize, weights: &[i16]) {
    let reach = (weights.len() - 1) * step;
    assert!(at >= reach && at + to.len() + reach <= src.len());
    #[cfg_attr(not(target_arch = "x86_64"), allow(unused_mut))]
    let mut done = 0;
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::*;
        #[target_feature(enable = "avx2")]
        unsafe fn many(to: &mut [u16], src: *const u16, step: usize, weights: &[i16]) -> usize {
            let mut x = 0;
            while x + 32 <= to.len() {
                let get = |at: *const u16| (_mm256_loadu_si256(at.cast()), _mm256_loadu_si256(at.add(16).cast()));
                let k = _mm256_set1_epi16(weights[0]);
                let (a, b) = get(src.add(x));
                let (mut a, mut b) = (_mm256_mulhrs_epi16(a, k), _mm256_mulhrs_epi16(b, k));
                for (i, &k) in weights.iter().enumerate().skip(1) {
                    let k = _mm256_set1_epi16(k);
                    let ((u, v), (p, q)) = (get(src.add(x).sub(i * step)), get(src.add(x + i * step)));
                    a = _mm256_add_epi16(a, _mm256_mulhrs_epi16(_mm256_add_epi16(u, p), k));
                    b = _mm256_add_epi16(b, _mm256_mulhrs_epi16(_mm256_add_epi16(v, q), k));
                }
                _mm256_storeu_si256(to.as_mut_ptr().add(x).cast(), a);
                _mm256_storeu_si256(to.as_mut_ptr().add(x + 16).cast(), b);
                x += 32;
            }
            x
        }
        if is_x86_feature_detected!("avx2") {
            // SAFETY: the processor has it, and the assert above covers every place that is read.
            done = unsafe { many(to, src.as_ptr().add(at), step, weights) };
        }
    }
    let times = |v: u16, k: i16| ((v as i32 * k as i32 + 16384) >> 15) as u16;
    for (x, t) in to.iter_mut().enumerate().skip(done) {
        let here = at + x;
        *t = times(src[here], weights[0]) + weights.iter().enumerate().skip(1).map(|(i, &k)| times(src[here - i * step] + src[here + i * step], k)).sum::<u16>();
    }
}

/// What `mask` covers is taken out of `px`.
pub fn cut(px: &mut [[u8; 4]], mask: &[[u8; 4]]) {
    for (p, m) in px.iter_mut().zip(mask) {
        let stays = 255 - m[3] as u32;
        *p = p.map(|c| ((c as u32 * stays + 127) / 255) as u8);
    }
}

/// How much each of four neighbours counts.
fn weights(x: f64, y: f64) -> [f64; 4] {
    let part = |v: f64| ((v - v.floor()) * 256.0 + 0.5).floor() / 256.0;
    let (x, y) = (part(x), part(y));
    let xy = (x * y * 256.0 + 0.5).floor() / 256.0;
    [1.0 - x - y + xy, x - xy, y - xy, xy]
}

/// 0..1 as the graphics card stores it.
#[inline(always)]
fn byte(v: f64) -> u8 {
    ((v.clamp(0.0, 1.0) * 4096.0).floor() * (255.0 / 4096.0) - 0.5).ceil() as u8
}

fn over(src: [u8; 4], dst: [u8; 4]) -> [u8; 4] {
    let clear = 255 - src[3] as u32;
    std::array::from_fn(|i| (src[i] as u32 + (dst[i] as u32 * clear + 127) / 255).min(255) as u8)
}

/// Large blurs are made of several.
fn blur_steps(size: f64) -> Vec<f64> {
    let mut out = vec![];
    let mut size = size.min(100.0);
    while size > 6.0 {
        if size > 72f64.sqrt() {
            out.push(size);
            size *= 0.5;
        } else {
            out.push((size * size - 36.0).sqrt());
            size = 6.0;
        }
    }
    if size > 0.0 {
        out.push(size);
    }
    out
}

pub struct Kernel {
    pub middle: f64,
    /// Distance of a sample between two pixels, and its weight; the same on both sides.
    pub pairs: Vec<(f64, f64)>,
    pub radius: i32,
}

/// A bell curve, cut off where it hardly matters.
pub fn kernel(size: f64) -> Kernel {
    let sigma = size.min(6.0);
    let scale = if size > 6.0 { size / 7.0 } else { 1.0 };
    let top = 1.0 / (sigma * (2.0 * std::f64::consts::PI).sqrt());
    let mut w = vec![top];
    for i in 1..19 {
        let v = top * (-((i * i) as f64) / (2.0 * sigma * sigma)).exp();
        if i % 2 == 1 && v < 0.001 {
            break;
        }
        w.push(v);
    }
    let total = top + 2.0 * w[1..].iter().sum::<f64>();
    let pairs: Vec<_> = (1..w.len()).step_by(2).map(|i| (w[i], w.get(i + 1).copied().unwrap_or(0.0), i)).map(|(a, b, i)| ((i as f64 + b / (a + b)) * scale, (a + b) / total)).collect();
    Kernel { middle: top / total, radius: pairs.last().map_or(0, |p| p.0.ceil() as i32), pairs }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filter(kind: u8) -> Filter {
        Filter { kind, size: None, color: None, x: 0.0, y: 0.0, offset: None, flags: 0, density: None, icon: None, render_source: String::new(), matrix: None, threshold: None, factor: None, blend_mode: 0, transform: None }
    }

    /// BYOND's client drew these: a red square on a plane with filters, a yellow one in front.
    #[test]
    fn shadows_like_byond() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/shadow/");
        let mut worst = vec![];
        for line in std::fs::read_to_string(format!("{dir}cases.txt")).unwrap().lines() {
            let mut words = line.split(' ');
            let mut next = || words.next().unwrap();
            let (name, golden, alpha, tint, edge) = (next(), next(), next().parse::<u32>().unwrap(), next().parse::<u32>().unwrap(), next() == "edge");
            let filters: Vec<Filter> = words.map(|w| {
                let v: Vec<&str> = w.split(',').collect();
                let n = |i: usize| v[i].parse::<f32>().unwrap();
                let c = u32::from_str_radix(v[2], 16).unwrap().to_be_bytes();
                Filter { size: Some(n(1)), color: Some(c), x: n(3), y: n(4), offset: Some(n(5)), ..filter(n(0) as u8) }
            }).collect();
            let square = |rgb: [u32; 3]| {
                let c = [rgb[0], rgb[1], rgb[2], 255].map(|c| ((c * alpha * 2 + 255) / 510) as u8);
                Pic::new(16, 16, vec![c; 256])
            };
            // The whole plane is the picture that is filtered, as large as the screen.
            let place = |p: &Pic, at| Pic::new(224, 224, vec![[0; 4]; 224 * 224]).cover(p, at);
            let at = if edge { (-4, -4) } else { (96, 96) };
            let mut plane = place(&square([240, 30, 30]), at);
            if edge {
                plane = plane.map(224, 224, (4, 4), |p, x, y| p.at(x, y));
                (plane.left, plane.top) = (0, 0);
            }
            let mut done = plane.apply(&filters, |_| None);
            done.px.iter_mut().for_each(|p| (0..3).for_each(|i| p[i] = ((p[i] as u32 * tint * 2 + 255) / 510) as u8));
            let yellow = place(&square([230, 210, 30]), (128, 96));
            let real = byond_icons::Icon::read(std::io::Cursor::new(std::fs::read(format!("{dir}{golden}")).unwrap())).unwrap();
            let (mut wrong, mut most) = (0, 0);
            for (i, want) in real.pixels().chunks_exact(4).enumerate() {
                let (x, y) = (i as i32 % 224, i as i32 / 224);
                let got = over(yellow.at(x, y), over(done.at(x - done.left, y - done.top), [35, 35, 35, 255]));
                let off = (0..3).map(|k| got[k].abs_diff(want[k])).max().unwrap();
                wrong += (off > 1) as u32;
                most = most.max(off);
            }
            eprintln!("{name}: {wrong} pixels off, at most {most}");
            if wrong > 0 {
                worst.push(format!("{name}: {wrong} pixels, {most}"));
            }
        }
        assert!(worst.is_empty(), "{worst:#?}");
    }

    /// The fast shadow of a plane against the exact one, whole and in strips.
    #[test]
    fn plane_shadow_is_the_same() {
        let (w, h) = (90, 70);
        let mut px = vec![[0u8; 4]; w * h];
        for (x0, y0, x1, y1, a) in [(0, 0, 20, 9, 255), (30, 20, 50, 41, 255), (55, 30, 57, 60, 130), (80, 60, 90, 70, 255)] {
            for y in y0..y1 {
                px[y * w + x0..y * w + x1].fill([a / 2, a / 3, 0, a]);
            }
        }
        for (size, offset) in [(4.0, 1.0), (4.0, 0.0), (0.0, 1.0), (1.0, 0.0)] {
            let f = Filter { size: Some(size), color: Some([4, 8, 16, 150]), x: 2.0, y: -2.0, offset: Some(offset), ..filter(3) };
            let exact = Pic::new(w as i32, h as i32, px.clone()).apply(&[f.clone()], |_| None);
            let s = PlaneShadow::new(&f, 32).unwrap();
            let r = s.reach as usize;
            for (top, rows) in [(0, h), (0, 25), (25, 45)] {
                let mut part = vec![[0u8; 4]; w * (rows + 2 * r)];
                for y in 0..rows + 2 * r {
                    if let Some(from) = (y + top).checked_sub(r).filter(|y| *y < h) {
                        part[y * w..(y + 1) * w].copy_from_slice(&px[from * w..(from + 1) * w]);
                    }
                }
                let got = s.cast(&part, w, r.saturating_sub(top), h + r - top);
                assert_eq!(got.len(), w * rows);
                for (i, g) in got.iter().enumerate() {
                    let (x, y) = (i % w, i / w + top);
                    let got = over(px[y * w + x], *g);
                    let want = exact.at(x as i32 - exact.left, y as i32 - exact.top);
                    let off = (0..4).map(|k| got[k].abs_diff(want[k])).max().unwrap();
                    assert!(off <= 3, "size {size} offset {offset} at {x},{y}: {got:?}, exactly {want:?}");
                }
            }
        }
    }

    #[test]
    fn outline_goes_around() {
        let dot = || Pic::new(1, 1, vec![[255; 4]]);
        let red = Filter { size: Some(1.0), color: Some([255, 0, 0, 255]), flags: 2, ..filter(2) };
        let p = dot().apply(&[red], |_| None);
        assert_eq!((p.w, p.h, p.left, p.top), (3, 3, -1, -1));
        assert_eq!((p.at(1, 1), p.at(0, 0), p.at(1, 0)), ([255; 4], [255, 0, 0, 255], [255, 0, 0, 255]));
        let half = Pic::new(1, 1, vec![[0, 0, 0, 128]]);
        let mask = |flags| dot().apply(&[Filter { icon: Some(5), flags, ..filter(7) }], |_| Some(half.clone())).at(0, 0);
        assert_eq!((mask(0), mask(1)), ([128; 4], [127; 4]));
    }
}
