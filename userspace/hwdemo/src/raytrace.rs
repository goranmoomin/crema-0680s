// SPDX-License-Identifier: GPL-2.0-only
//! A small ray tracer for the gallery: spheres on a checkered floor with
//! mirror reflections, soft shadows and fog, rendered on all cores and
//! dithered to the panel's 16 gray levels.

use std::ops::{Add, Mul, Sub};
use std::thread;

#[derive(Clone, Copy)]
struct V(f32, f32, f32);

impl Add for V {
    type Output = V;
    fn add(self, o: V) -> V {
        V(self.0 + o.0, self.1 + o.1, self.2 + o.2)
    }
}

impl Sub for V {
    type Output = V;
    fn sub(self, o: V) -> V {
        V(self.0 - o.0, self.1 - o.1, self.2 - o.2)
    }
}

impl Mul<f32> for V {
    type Output = V;
    fn mul(self, k: f32) -> V {
        V(self.0 * k, self.1 * k, self.2 * k)
    }
}

impl V {
    fn dot(self, o: V) -> f32 {
        self.0 * o.0 + self.1 * o.1 + self.2 * o.2
    }

    fn cross(self, o: V) -> V {
        V(self.1 * o.2 - self.2 * o.1, self.2 * o.0 - self.0 * o.2, self.0 * o.1 - self.1 * o.0)
    }

    fn norm(self) -> V {
        self * (1.0 / self.dot(self).sqrt())
    }
}

struct Sphere {
    c: V,
    r: f32,
    /// Diffuse brightness and mirror reflectivity.
    albedo: f32,
    mirror: f32,
}

const SPHERES: [Sphere; 5] = [
    Sphere { c: V(0.0, 1.0, 0.0), r: 1.0, albedo: 0.05, mirror: 0.9 },
    Sphere { c: V(-2.2, 0.75, 0.7), r: 0.75, albedo: 0.9, mirror: 0.05 },
    Sphere { c: V(2.0, 0.6, 0.9), r: 0.6, albedo: 0.25, mirror: 0.3 },
    Sphere { c: V(0.9, 0.35, 2.1), r: 0.35, albedo: 0.8, mirror: 0.0 },
    Sphere { c: V(-0.8, 0.3, 2.3), r: 0.3, albedo: 0.15, mirror: 0.5 },
];

enum Hit {
    Sphere(usize),
    Floor,
}

/// Nearest hit along the ray, with its distance.
fn trace(o: V, d: V) -> Option<(f32, Hit)> {
    let mut best: Option<(f32, Hit)> = None;
    for (i, s) in SPHERES.iter().enumerate() {
        let oc = o - s.c;
        let b = oc.dot(d);
        let disc = b * b - (oc.dot(oc) - s.r * s.r);
        if disc > 0.0 {
            let t = -b - disc.sqrt();
            if t > 1e-3 && best.as_ref().is_none_or(|(bt, _)| t < *bt) {
                best = Some((t, Hit::Sphere(i)));
            }
        }
    }
    if d.1 < -1e-4 {
        let t = -o.1 / d.1;
        if t > 1e-3 && best.as_ref().is_none_or(|(bt, _)| t < *bt) {
            best = Some((t, Hit::Floor));
        }
    }
    best
}

fn sky(d: V) -> f32 {
    0.55 + 0.4 * (1.0 - d.1.max(0.0)).powi(3)
}

/// Radiance along a ray, 0 black to about 1 white. `light` is jittered per
/// sample, which makes the shadows soft.
fn shade(o: V, d: V, light: V, depth: u32) -> f32 {
    let Some((t, hit)) = trace(o, d) else { return sky(d) };
    let p = o + d * t;
    let (n, albedo, mirror) = match hit {
        Hit::Sphere(i) => ((p - SPHERES[i].c).norm(), SPHERES[i].albedo, SPHERES[i].mirror),
        Hit::Floor => {
            let check = ((p.0.floor() + p.2.floor()) as i32 & 1) == 0;
            (V(0.0, 1.0, 0.0), if check { 0.85 } else { 0.2 }, 0.1)
        }
    };
    let lit = if trace(p, light).is_some() { 0.0 } else { n.dot(light).max(0.0) };
    let half = (light - d).norm();
    let spec = if lit > 0.0 { n.dot(half).max(0.0).powi(60) * mirror } else { 0.0 };
    let mut c = albedo * (0.18 + 0.82 * lit) + spec;
    if mirror > 0.0 && depth < 3 {
        let r = d - n * (2.0 * d.dot(n));
        c = c * (1.0 - mirror) + shade(p, r, light, depth + 1) * mirror;
    }
    // Fog towards the horizon
    let fog = 1.0 - (-t * 0.035).exp();
    c * (1.0 - fog) + sky(d) * fog
}

/// Render `w` x `h` gray pixels (0 black, 255 white) with the camera
/// orbiting the scene at `angle` radians. Each pixel averages 4 samples;
/// the result is Floyd-Steinberg dithered to 16 levels.
pub fn render(w: usize, h: usize, angle: f32) -> Vec<u8> {
    let target = V(0.0, 0.8, 0.8);
    let eye = V(6.0 * angle.sin(), 2.4, 6.0 * angle.cos()) + target;
    let fwd = (target - eye).norm();
    let right = fwd.cross(V(0.0, 1.0, 0.0)).norm();
    let up = right.cross(fwd);
    let scale = (0.5f32 * 40f32.to_radians()).tan() / h as f32 * 2.0;
    let light = V(-0.6, 1.0, 0.5).norm();

    let mut lum = vec![0f32; w * h];
    let threads = thread::available_parallelism().map_or(4, |n| n.get());
    let band = h.div_ceil(threads);
    thread::scope(|s| {
        for (k, rows) in lum.chunks_mut(band * w).enumerate() {
            s.spawn(move || {
                for (i, px) in rows.iter_mut().enumerate() {
                    let (x, y) = (i % w, k * band + i / w);
                    let mut sum = 0.0;
                    for (sx, sy) in [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)] {
                        let u = (x as f32 + sx - w as f32 / 2.0) * scale;
                        let v = (h as f32 / 2.0 - y as f32 - sy) * scale;
                        let d = (fwd + right * u + up * v).norm();
                        let jitter = V(sx - 0.5, 0.0, sy - 0.5) * 0.12;
                        sum += shade(eye, d, (light + jitter).norm(), 0);
                    }
                    // Linear light to the panel's roughly perceptual gray scale
                    *px = (sum / 4.0).clamp(0.0, 1.0).powf(1.0 / 2.2);
                }
            });
        }
    });

    // Floyd-Steinberg to 16 levels
    let mut out = vec![0u8; w * h];
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            let v = lum[i].clamp(0.0, 1.0);
            let q = (v * 15.0).round();
            out[i] = q as u8 * 17;
            let e = v - q / 15.0;
            if x + 1 < w {
                lum[i + 1] += e * 7.0 / 16.0;
            }
            if y + 1 < h {
                if x > 0 {
                    lum[i + w - 1] += e * 3.0 / 16.0;
                }
                lum[i + w] += e * 5.0 / 16.0;
                if x + 1 < w {
                    lum[i + w + 1] += e / 16.0;
                }
            }
        }
    }
    out
}
