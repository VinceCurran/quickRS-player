//! Grey pictures, runs of marked pixels, and the resizing the reader's thresholds were set with (Pillow's: two passes
//! in 22-bit fixed point), so a page reads the same here as it did in the Python tool this came from.

/// A grey picture, row by row.
#[derive(Clone, Debug)]
pub struct Gray {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u8>,
}

impl Gray {
    pub fn new(w: usize, h: usize, v: u8) -> Gray {
        Gray {
            w,
            h,
            px: vec![v; w * h],
        }
    }

    #[inline]
    pub fn at(&self, y: usize, x: usize) -> u8 {
        self.px[y * self.w + x]
    }

    pub fn row(&self, y: usize) -> &[u8] {
        &self.px[y * self.w..(y + 1) * self.w]
    }

    pub fn row_mut(&mut self, y: usize) -> &mut [u8] {
        &mut self.px[y * self.w..(y + 1) * self.w]
    }

    /// Rows y0..y1, columns x0..x1; anything past the edges is left out.
    pub fn crop(&self, y0: i32, y1: i32, x0: i32, x1: i32) -> Gray {
        let (y0, y1) = span(y0, y1, self.h);
        let (x0, x1) = span(x0, x1, self.w);
        let mut px = Vec::with_capacity((y1 - y0) * (x1 - x0));
        for y in y0..y1 {
            px.extend_from_slice(&self.row(y)[x0..x1]);
        }
        Gray {
            w: x1 - x0,
            h: y1 - y0,
            px,
        }
    }

    pub fn inverted(&self) -> Gray {
        Gray {
            w: self.w,
            h: self.h,
            px: self.px.iter().map(|v| 255 - v).collect(),
        }
    }

    /// The grey of a colour picture (three bytes a pixel), as Pillow weighs it.
    pub fn from_rgb(w: usize, h: usize, rgb: &[u8]) -> Gray {
        let px = rgb
            .chunks_exact(3)
            .map(|p| ((p[0] as u32 * 19595 + p[1] as u32 * 38470 + p[2] as u32 * 7471 + 0x8000) >> 16) as u8)
            .collect();
        Gray { w, h, px }
    }
}

/// `a..b` inside `0..n`.
pub fn span(a: i32, b: i32, n: usize) -> (usize, usize) {
    let a = a.clamp(0, n as i32);
    (a as usize, b.clamp(a, n as i32) as usize)
}

/// Marked pixels.
#[derive(Clone, Debug)]
pub struct Mask {
    pub w: usize,
    pub h: usize,
    pub on: Vec<bool>,
}

impl Mask {
    pub fn new(w: usize, h: usize) -> Mask {
        Mask {
            w,
            h,
            on: vec![false; w * h],
        }
    }

    #[inline]
    pub fn at(&self, y: usize, x: usize) -> bool {
        self.on[y * self.w + x]
    }

    pub fn fill(&mut self, y0: i32, y1: i32, x0: i32, x1: i32, v: bool) {
        let (y0, y1) = span(y0, y1, self.h);
        let (x0, x1) = span(x0, x1, self.w);
        for y in y0..y1 {
            self.on[y * self.w + x0..y * self.w + x1].fill(v);
        }
    }

    pub fn add(&mut self, o: &Mask) {
        for (a, b) in self.on.iter_mut().zip(&o.on) {
            *a |= b;
        }
    }

    pub fn take(&mut self, o: &Mask) {
        for (a, b) in self.on.iter_mut().zip(&o.on) {
            *a &= !b;
        }
    }
}

/// A box of a picture, asked where its marked pixels are. `f(y, x)` in the picture's own coordinates.
pub struct Zone<F: Fn(usize, usize) -> bool> {
    pub y0: usize,
    pub y1: usize,
    pub x0: usize,
    pub x1: usize,
    f: F,
}

impl<F: Fn(usize, usize) -> bool> Zone<F> {
    pub fn new(size: (usize, usize), y: (i32, i32), x: (i32, i32), f: F) -> Zone<F> {
        let (y0, y1) = span(y.0, y.1, size.0);
        let (x0, x1) = span(x.0, x.1, size.1);
        Zone { y0, y1, x0, x1, f }
    }

    /// Marked pixels in each column.
    pub fn cols(&self) -> Vec<usize> {
        let mut out = vec![0; self.x1 - self.x0];
        for y in self.y0..self.y1 {
            for x in self.x0..self.x1 {
                out[x - self.x0] += (self.f)(y, x) as usize;
            }
        }
        out
    }

    /// Marked pixels in each row.
    pub fn rows(&self) -> Vec<usize> {
        (self.y0..self.y1)
            .map(|y| (self.x0..self.x1).filter(|&x| (self.f)(y, x)).count())
            .collect()
    }

    pub fn sum(&self) -> usize {
        self.rows().iter().sum()
    }

    pub fn any(&self) -> bool {
        (self.y0..self.y1).any(|y| (self.x0..self.x1).any(|x| (self.f)(y, x)))
    }

    pub fn area(&self) -> usize {
        (self.y1 - self.y0) * (self.x1 - self.x0)
    }

    /// Whether it's one small round spot: a dot beside a stem or a rest.
    pub fn dot(&self, most: usize) -> bool {
        let rows = self.rows();
        let cols = self.cols();
        let n: usize = rows.iter().sum();
        (4..=most).contains(&n)
            && rows.iter().filter(|v| **v > 0).count() <= 6
            && cols.iter().filter(|v| **v > 0).count() <= 6
    }
}

/// `[start, end)` of each run of true.
pub fn runs(v: impl IntoIterator<Item = bool>) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut from = None;
    let mut n = 0;
    for (i, on) in v.into_iter().enumerate() {
        n = i + 1;
        match (on, from) {
            (true, None) => from = Some(i),
            (false, Some(a)) => {
                out.push((a, i));
                from = None;
            }
            _ => {}
        }
    }
    if let Some(a) = from {
        out.push((a, n));
    }
    out
}

pub fn runs_of(v: &[usize]) -> Vec<(usize, usize)> {
    runs(v.iter().map(|c| *c > 0))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum How {
    Box,
    Bilinear,
    Lanczos,
}

impl How {
    fn support(self) -> f64 {
        match self {
            How::Box => 0.5,
            How::Bilinear => 1.0,
            How::Lanczos => 3.0,
        }
    }

    fn weight(self, x: f64) -> f64 {
        let sinc = |x: f64| {
            if x == 0.0 {
                1.0
            } else {
                let x = x * std::f64::consts::PI;
                x.sin() / x
            }
        };
        match self {
            How::Box => {
                if x > -0.5 && x <= 0.5 {
                    1.0
                } else {
                    0.0
                }
            }
            How::Bilinear => (1.0 - x.abs()).max(0.0),
            How::Lanczos => {
                if (-3.0..3.0).contains(&x) {
                    sinc(x) * sinc(x / 3.0)
                } else {
                    0.0
                }
            }
        }
    }
}

const BITS: u32 = 22;

/// For each pixel out: the first pixel in, and the weights from there on.
fn weights(from: usize, to: usize, how: How) -> Vec<(usize, Vec<i64>)> {
    let scale = from as f64 / to as f64;
    let wide = scale.max(1.0);
    let support = how.support() * wide;
    (0..to)
        .map(|i| {
            let centre = (i as f64 + 0.5) * scale;
            let a = ((centre - support + 0.5) as i64).max(0) as usize;
            let b = ((centre + support + 0.5) as i64).min(from as i64) as usize;
            let mut k: Vec<f64> = (a..b)
                .map(|x| how.weight((x as f64 - centre + 0.5) / wide))
                .collect();
            let sum: f64 = k.iter().sum();
            if sum != 0.0 {
                k.iter_mut().for_each(|v| *v /= sum);
            }
            let one = (1i64 << BITS) as f64;
            let k = k
                .iter()
                .map(|v| (v * one + if *v < 0.0 { -0.5 } else { 0.5 }) as i64)
                .collect();
            (a, k)
        })
        .collect()
}

pub fn resize(g: &Gray, w: usize, h: usize, how: How) -> Gray {
    let half = 1i64 << (BITS - 1);
    let clip = |v: i64| (v >> BITS).clamp(0, 255) as u8;
    let across = if w == g.w {
        g.clone()
    } else {
        let k = weights(g.w, w, how);
        let mut out = Gray::new(w, g.h, 0);
        for y in 0..g.h {
            let src = g.row(y);
            for (o, (a, k)) in out.row_mut(y).iter_mut().zip(&k) {
                *o = clip(half + k.iter().zip(&src[*a..]).map(|(k, v)| k * *v as i64).sum::<i64>());
            }
        }
        out
    };
    if h == g.h {
        return across;
    }
    let k = weights(g.h, h, how);
    let mut out = Gray::new(w, h, 0);
    let mut sum = vec![0i64; w];
    for (y, (a, k)) in k.iter().enumerate() {
        sum.fill(half);
        for (j, k) in k.iter().enumerate() {
            for (s, v) in sum.iter_mut().zip(across.row(a + j)) {
                *s += k * *v as i64;
            }
        }
        for (o, s) in out.row_mut(y).iter_mut().zip(&sum) {
            *o = clip(*s);
        }
    }
    out
}

/// A picture with its mean taken off, at length one, so two of them multiply to how alike they are.
pub fn unit(px: &[u8]) -> Vec<f32> {
    let mean = px.iter().map(|v| *v as f64).sum::<f64>() / px.len().max(1) as f64;
    let len = px.iter().map(|v| (*v as f64 - mean).powi(2)).sum::<f64>().sqrt();
    let len = if len == 0.0 { 1.0 } else { len };
    px.iter().map(|v| ((*v as f64 - mean) / len) as f32).collect()
}

pub fn alike(a: &[f32], b: &[f32]) -> f32 {
    // (in lanes, so it's quick: this is most of the reader's time)
    let mut sum = [0.0f32; 8];
    let (ca, cb) = (a.chunks_exact(8), b.chunks_exact(8));
    let rest: f32 = ca
        .remainder()
        .iter()
        .zip(cb.remainder())
        .map(|(x, y)| x * y)
        .sum();
    for (x, y) in ca.zip(cb) {
        for i in 0..8 {
            sum[i] += x[i] * y[i];
        }
    }
    sum.iter().sum::<f32>() + rest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_are_found() {
        assert_eq!(runs([false, true, true, false, true]), [(1, 3), (4, 5)]);
        assert_eq!(runs([]), []);
    }

    #[test]
    fn a_picture_is_resized_as_pillow_does() {
        // Image.fromarray(np.arange(48).reshape(6, 8) * 5).resize((5, 3), ...)
        let g = Gray {
            w: 8,
            h: 6,
            px: (0..48).map(|v| v * 5).collect(),
        };
        let r = |how| resize(&g, 5, 3, how).px;
        assert_eq!(
            r(How::Lanczos),
            [
                21, 28, 37, 45, 52, 102, 109, 118, 126, 133, 183, 190, 199, 207, 214
            ]
        );
        assert_eq!(
            r(How::Bilinear),
            [
                31, 39, 47, 54, 62, 102, 110, 118, 125, 133, 173, 181, 189, 196, 204
            ]
        );
    }
}
