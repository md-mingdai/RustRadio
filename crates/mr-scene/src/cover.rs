//! CPU-side cover art and particle support textures.
//!
//! The original app builds these on a 2D canvas (cover art is sampled into the
//! particle grid; a 256×256 "edge/depth" texture stores depth, Sobel edge,
//! foreground mask and luminance in RGBA). We reproduce the same layout so the
//! WGSL particle shader can stay close to the original GLSL.

#[derive(Clone)]
pub struct CoverPixels {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub rev: u64,
}

impl CoverPixels {
    pub fn new(width: u32, height: u32, rgba: Vec<u8>, rev: u64) -> Self {
        Self {
            width,
            height,
            rgba,
            rev,
        }
    }
}

fn hash2(x: u32, y: u32, seed: u32) -> f32 {
    let mut h = x
        .wrapping_mul(374_761_393)
        .wrapping_add(y.wrapping_mul(668_265_263))
        .wrapping_add(seed.wrapping_mul(2_246_822_519));
    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
    ((h ^ (h >> 16)) & 0xffff) as f32 / 65535.0
}

/// Abstract demo cover used until real album art is available (and by the
/// headless screenshot scenarios). Not intended to replace provider covers.
pub fn demo_cover(size: u32) -> CoverPixels {
    let s = size.max(64);
    let mut rgba = Vec::with_capacity((s * s * 4) as usize);
    for y in 0..s {
        for x in 0..s {
            let u = x as f32 / s as f32 - 0.5;
            let v = y as f32 / s as f32 - 0.5;
            let d = (u * u + v * v).sqrt();

            let mut r = 0.055 + 0.075 * (1.0 - v);
            let mut g = 0.065 + 0.090 * (1.0 - v);
            let mut b = 0.100 + 0.120 * (1.0 - v);

            let nebula_a = (-(((u + 0.19) * (u + 0.19)) / 0.050
                + ((v - 0.13) * (v - 0.13)) / 0.075))
                .exp();
            let nebula_b = (-(((u - 0.24) * (u - 0.24)) / 0.060
                + ((v + 0.17) * (v + 0.17)) / 0.090))
                .exp();
            let nebula_c = (-(((u + 0.02) * (u + 0.02)) / 0.14
                + ((v - 0.36) * (v - 0.36)) / 0.045))
                .exp();
            r += nebula_a * 0.10 + nebula_b * 0.48 + nebula_c * 0.10;
            g += nebula_a * 0.38 + nebula_b * 0.16 + nebula_c * 0.28;
            b += nebula_a * 0.44 + nebula_b * 0.38 + nebula_c * 0.26;

            // warm rim / crescent
            let rim = (-((d - 0.315) * (d - 0.315)) / 0.0009).exp();
            let rim_mask = (0.55 + 0.45 * (u.atan2(v) * 0.5 + 0.5)).clamp(0.0, 1.0);
            r += rim * rim_mask * 0.85;
            g += rim * rim_mask * 0.72;
            b += rim * rim_mask * 0.42;

            // bright core
            let core = (-(u * u + v * v) / 0.006).exp();
            r += core * 0.72;
            g += core * 0.86;
            b += core * 0.80;

            // sparse stars
            let star = hash2(x, y, 7);
            if star > 0.9985 {
                let k = (star - 0.9985) / 0.0015;
                r += k * 0.9;
                g += k * 0.95;
                b += k * 1.0;
            }

            // vignette
            let vig = (1.0 - (d * 1.15).clamp(0.0, 1.0)).powf(1.6);
            r *= 0.35 + 0.65 * vig;
            g *= 0.35 + 0.65 * vig;
            b *= 0.35 + 0.65 * vig;

            rgba.push((r.clamp(0.0, 1.0) * 255.0) as u8);
            rgba.push((g.clamp(0.0, 1.0) * 255.0) as u8);
            rgba.push((b.clamp(0.0, 1.0) * 255.0) as u8);
            rgba.push(255);
        }
    }
    CoverPixels::new(s, s, rgba, 1)
}

/// 64×64 soft round dot used for each particle (same role as `dotTexture`).
pub fn dot_texture(size: u32) -> Vec<u8> {
    let s = size.max(8);
    let mut data = Vec::with_capacity((s * s * 4) as usize);
    for y in 0..s {
        for x in 0..s {
            let u = (x as f32 + 0.5) / s as f32 - 0.5;
            let v = (y as f32 + 0.5) / s as f32 - 0.5;
            let d = (u * u + v * v).sqrt() * 2.0;
            let a = if d >= 1.0 {
                0.0
            } else {
                // Original radial gradient stops: 0.96 / 0.78 / 0.22 / 0
                if d < 0.32 {
                    0.96
                } else if d < 0.62 {
                    0.78
                } else if d < 0.86 {
                    0.22
                } else {
                    ((1.0 - d) / 0.14).clamp(0.0, 1.0) * 0.22
                }
            };
            data.extend_from_slice(&[255, 255, 255, (a * 255.0) as u8]);
        }
    }
    data
}

/// Build the 256×256 RGBA edge texture: R=depth, G=Sobel edge, B=foreground
/// mask, A=luminance. Mirrors `buildCoverEdgeTexture` in the original.
pub fn edge_texture(cover: &CoverPixels, size: u32) -> Vec<u8> {
    let s = size.max(32);
    let mut lum = vec![0.0f32; (s * s) as usize];
    for y in 0..s {
        for x in 0..s {
            let sx = (x as f32 + 0.5) / s as f32 * cover.width as f32;
            let sy = (y as f32 + 0.5) / s as f32 * cover.height as f32;
            let px = (sx as u32).min(cover.width - 1);
            let py = (sy as u32).min(cover.height - 1);
            let i = ((py * cover.width + px) * 4) as usize;
            let r = cover.rgba[i] as f32 / 255.0;
            let g = cover.rgba[i + 1] as f32 / 255.0;
            let b = cover.rgba[i + 2] as f32 / 255.0;
            lum[(y * s + x) as usize] = r * 0.299 + g * 0.587 + b * 0.114;
        }
    }

    // Box blur, radius 4 (two separable passes).
    let blur = box_blur(&lum, s, 4);

    // Sobel edge on the blurred luminance, scaled by 1.4.
    let mut out = Vec::with_capacity((s * s * 4) as usize);
    for y in 0..s {
        for x in 0..s {
            let at = |xx: i32, yy: i32| -> f32 {
                let xx = xx.clamp(0, s as i32 - 1) as u32;
                let yy = yy.clamp(0, s as i32 - 1) as u32;
                blur[(yy * s + xx) as usize]
            };
            let gx = -at(x as i32 - 1, y as i32 - 1) - 2.0 * at(x as i32 - 1, y as i32)
                - at(x as i32 - 1, y as i32 + 1)
                + at(x as i32 + 1, y as i32 - 1)
                + 2.0 * at(x as i32 + 1, y as i32)
                + at(x as i32 + 1, y as i32 + 1);
            let gy = -at(x as i32 - 1, y as i32 - 1) - 2.0 * at(x as i32, y as i32 - 1)
                - at(x as i32 + 1, y as i32 - 1)
                + at(x as i32 - 1, y as i32 + 1)
                + 2.0 * at(x as i32, y as i32 + 1)
                + at(x as i32 + 1, y as i32 + 1);
            let edge = ((gx * gx + gy * gy).sqrt() * 1.4).clamp(0.0, 1.0);

            let u = (x as f32 + 0.5) / s as f32 - 0.5;
            let v = (y as f32 + 0.5) / s as f32 - 0.5;
            let r = (u * u + v * v).sqrt() * 2.0;
            let center_bias = 1.0 - (r * 0.75).min(1.0);
            let depth = (blur[(y * s + x) as usize] * 0.45 + center_bias * 0.55).min(1.0);
            let fg = (depth * 0.6 + edge * 0.5).min(1.0);
            let l = lum[(y * s + x) as usize];

            out.push((depth.clamp(0.0, 1.0) * 255.0) as u8);
            out.push((edge * 255.0) as u8);
            out.push((fg * 255.0) as u8);
            out.push((l.clamp(0.0, 1.0) * 255.0) as u8);
        }
    }
    out
}

fn box_blur(src: &[f32], size: u32, radius: i32) -> Vec<f32> {
    let s = size as i32;
    let mut tmp = vec![0.0f32; src.len()];
    let mut out = vec![0.0f32; src.len()];
    let r = radius.max(0);
    let inv = 1.0 / (r * 2 + 1) as f32;
    for y in 0..s {
        for x in 0..s {
            let mut acc = 0.0;
            for k in -r..=r {
                let xx = (x + k).clamp(0, s - 1);
                acc += src[(y * s + xx) as usize];
            }
            tmp[(y * s + x) as usize] = acc * inv;
        }
    }
    for y in 0..s {
        for x in 0..s {
            let mut acc = 0.0;
            for k in -r..=r {
                let yy = (y + k).clamp(0, s - 1);
                acc += tmp[(yy * s + x) as usize];
            }
            out[(y * s + x) as usize] = acc * inv;
        }
    }
    out
}
