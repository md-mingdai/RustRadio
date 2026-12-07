//! Splash wordmark — port of `10-shell/03-splash.js` and `index.css:1323-1676`.
//!
//! The reference renders a two-span wordmark over the splash WebGL field:
//! `Mine` is opaque `#f8f8f2` with solid ±2px chromatic fringes, `radio` is a
//! `background-clip:text` gradient whose end stops are translucent, so the
//! diagonal beams of `splash.wgsl` show through the glyphs. There is no stripe
//! ornament on the type itself.
//!
//! egui has no `background-clip:text`, so the `radio` gradient is painted as
//! 2px vertical slices of the same text (one glyph at a time); the CSS
//! `skewX`/`scaleX` intro transforms are approximated per letter (glyph
//! outlines are not sheared in egui, only their positions).

use egui::text::LayoutJob;
use egui::{Align2, Color32, FontFamily, FontId, Pos2, Rect, Vec2};

const EASE_X1: f32 = 0.22;
const EASE_Y1: f32 = 1.0;
const EASE_X2: f32 = 0.36;
const EASE_Y2: f32 = 1.0;

fn bez(u: f32, a: f32, b: f32) -> f32 {
    let mu = 1.0 - u;
    3.0 * mu * mu * u * a + 3.0 * mu * u * u * b + u * u * u
}

/// CSS `cubic-bezier(.22,1,.36,1)` progress for a linear time `t`.
fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    for _ in 0..18 {
        let mid = (lo + hi) * 0.5;
        if bez(mid, EASE_X1, EASE_X2) < t {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    bez((lo + hi) * 0.5, EASE_Y1, EASE_Y2)
}

struct Key {
    t: f32,
    v: f32,
}

/// Piecewise keyframe: each segment gets the same easing curve, like a CSS
/// animation with one timing function.
fn sample(keys: &[Key], t: f32) -> f32 {
    if keys.is_empty() {
        return 0.0;
    }
    if t <= keys[0].t {
        return keys[0].v;
    }
    for w in keys.windows(2) {
        if t <= w[1].t {
            let span = (w[1].t - w[0].t).max(1e-4);
            let e = ease((t - w[0].t) / span);
            return w[0].v + (w[1].v - w[0].v) * e;
        }
    }
    keys[keys.len() - 1].v
}

fn keys(pairs: &[(f32, f32)]) -> Vec<Key> {
    pairs.iter().map(|&(t, v)| Key { t, v }).collect()
}

/// The `radio` gradient after `background-position` `p` (0..1), sampled at
/// element-local `u` (0..1); `background-size: 300%` means
/// `g = (2p + u) / 3`.
fn radio_color(u: f32, p: f32) -> Color32 {
    let g = (2.0 * p + u).clamp(0.0, 1.0) / 3.0;
    let stops: [(f32, [f32; 4]); 5] = [
        (0.00, [255.0, 255.0, 255.0, 0.06]),
        (0.26, [255.0, 255.0, 255.0, 1.00]),
        (0.48, [244.0, 210.0, 138.0, 0.98]),
        (0.68, [122.0, 215.0, 194.0, 0.90]),
        (1.00, [255.0, 255.0, 255.0, 0.82]),
    ];
    let (mut a, mut b) = (stops[0], stops[0]);
    for w in stops.windows(2) {
        if g <= w[1].0 {
            a = w[0];
            b = w[1];
            break;
        }
        a = w[0];
        b = w[1];
    }
    let span = (b.0 - a.0).max(1e-4);
    let k = ((g - a.0) / span).clamp(0.0, 1.0);
    let mix = |i: usize| a.1[i] + (b.1[i] - a.1[i]) * k;
    Color32::from_rgba_unmultiplied(
        mix(0) as u8,
        mix(1) as u8,
        mix(2) as u8,
        (mix(3) * 255.0) as u8,
    )
}

fn letter_width(painter: &egui::Painter, ch: &str, font: &FontId) -> f32 {
    painter
        .layout_no_wrap(ch.to_owned(), font.clone(), Color32::WHITE)
        .size()
        .x
}

/// Draws one letter at a baseline-anchored position, clipped to `clip`, tinted
/// by `color`.
fn draw_letter(
    painter: &egui::Painter,
    ch: &str,
    font: &FontId,
    x: f32,
    baseline: f32,
    color: Color32,
    clip: Rect,
) {
    if color.a() == 0 {
        return;
    }
    let clipped = painter.with_clip_rect(clip.intersect(painter.clip_rect()));
    clipped.text(
        Pos2::new(x, baseline - 1.161 * font.size),
        Align2::LEFT_TOP,
        ch,
        font.clone(),
        color,
    );
}

/// Solid-colour word (used for `Mine` and the chromatic underlays).
#[allow(clippy::too_many_arguments)]
fn draw_solid_word(
    painter: &egui::Painter,
    letters: &[&str],
    font: &FontId,
    center_x: f32,
    baseline: f32,
    tracking: f32,
    scale_x: f32,
    skew: f32,
    color: Color32,
    clip: Rect,
    shear_y: f32,
) {
    let widths: Vec<f32> = letters.iter().map(|l| letter_width(painter, l, font)).collect();
    let total: f32 = widths.iter().sum::<f32>() + tracking * (letters.len().saturating_sub(1)) as f32;
    let mut x = center_x - total * 0.5;
    let tan = skew.tan();
    for (i, (l, w)) in letters.iter().zip(&widths).enumerate() {
        let sx = center_x + (x - center_x) * scale_x;
        let dx = (shear_y - baseline) * tan;
        draw_letter(painter, l, font, sx + dx, baseline, color, clip);
        x += *w + tracking;
        let _ = i;
    }
}

/// Draws the `radio` span: `rad` + custom `i` + solid `o`, with the CSS
/// `background-clip:text` gradient sliced every 2 px across the whole word.
#[allow(clippy::too_many_arguments)]
fn draw_radio(
    p: &egui::Painter,
    font: &FontId,
    s: f32,
    center_x: f32,
    baseline: f32,
    tracking: f32,
    scale_x: f32,
    skew: f32,
    bg_pos: f32,
    opacity: f32,
    clip: Rect,
    shear_y: f32,
    dot_op: f32,
    dot_dy: f32,
    dot_s: f32,
) {
    if opacity <= 0.01 {
        return;
    }
    let w = |ch: &str| letter_width(p, ch, font);
    let (wr, wa, wd, wo) = (w("r"), w("a"), w("d"), w("o"));
    let i_slot = 0.24 * s + 2.0 * 0.022 * s;
    let total = wr + wa + wd + wo + 4.0 * tracking + i_slot;
    let left = center_x - total * 0.5;
    let tan = skew.tan();
    let shear = |x: f32| center_x + (x - center_x) * scale_x + (shear_y - baseline) * tan;

    let mut x = left;
    for (ch, cw) in [("r", wr), ("a", wa), ("d", wd)] {
        let sx = shear(x);
        let sw = cw * scale_x;
        let u0 = (x - left) / total;
        let u1 = (x + cw - left) / total;
        let slices = (sw / 2.0).ceil().max(1.0) as usize;
        for k in 0..slices {
            let t0 = k as f32 / slices as f32;
            let t1 = (k + 1) as f32 / slices as f32;
            let u = u0 + (u1 - u0) * (t0 + t1) * 0.5;
            let col = with_alpha(radio_color(u, bg_pos), opacity);
            let band = Rect::from_min_max(
                Pos2::new(sx + sw * t0, clip.top()),
                Pos2::new(sx + sw * t1 + 0.5, clip.bottom()),
            );
            draw_letter(p, ch, font, sx, baseline, col, band.intersect(clip));
        }
        x += cw + tracking;
    }
    // Custom "i": capsule bar + separate dot (`index.css:1381-1418`).
    let slot_cx = shear(x + i_slot * 0.5);
    let bar_w = 0.108 * s;
    let bar_h = 0.565 * s;
    let band_clip = clip.intersect(p.clip_rect());
    let cp = p.with_clip_rect(band_clip);
    for i in 0..10 {
        let t0 = i as f32 / 10.0;
        let t1 = (i + 1) as f32 / 10.0;
        let c = lerp_rgb([248, 237, 209], [216, 189, 120], (t0 + t1) * 0.5);
        cp.rect_filled(
            Rect::from_min_max(
                Pos2::new(slot_cx - bar_w * 0.5, baseline - bar_h + bar_h * t0),
                Pos2::new(slot_cx + bar_w * 0.5, baseline - bar_h + bar_h * t1 + 0.5),
            ),
            egui::CornerRadius::same((0.06 * s) as u8),
            with_alpha(c, opacity),
        );
    }
    cp.circle_filled(
        Pos2::new(slot_cx, baseline - bar_h * 0.5),
        bar_w * 0.75,
        Color32::from_rgba_unmultiplied(244, 210, 138, (12.0 * opacity) as u8),
    );
    if dot_op > 0.01 {
        let c = Pos2::new(slot_cx, baseline - 0.739 * s + dot_dy);
        let r = 0.071 * s * dot_s;
        cp.circle_filled(c, r, Color32::from_rgba_unmultiplied(255, 255, 255, (255.0 * dot_op * opacity) as u8));
        // CSS shadows are `0 0 16px` / `0 0 36px` gold, not fractions of the
        // font size — keep them in points so the dot stays a dot.
        for (dr, a) in [(10.0f32, 44.0), (22.0, 16.0)] {
            cp.circle_filled(c, r + dr, Color32::from_rgba_unmultiplied(244, 210, 138, (a * dot_op * opacity) as u8));
        }
    }
    // Solid "o" (CSS `-webkit-text-fill-color: #d8c486`).
    x += i_slot + tracking;
    let sx = shear(x);
    let u = (x - left) / total;
    let _ = u;
    draw_letter(
        p,
        "o",
        font,
        sx,
        baseline,
        with_alpha(Color32::from_rgb(216, 196, 134), opacity),
        clip,
    );
}

fn with_alpha(c: Color32, mul: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), (c.a() as f32 * mul) as u8)
}

/// Paints the whole splash content. `elapsed` is seconds since the splash
/// mounted; `full` is the scene rect.
pub fn draw(ui: &mut egui::Ui, full: Rect, elapsed: f32) {
    let base = ui.painter().clone();
    let p = &base;

    let s = (full.width() * 0.088).clamp(52.0, 112.0);
    let h = (full.width() * 0.12).clamp(70.0, 136.0);
    let col_h = h + 16.0 + 2.0 + 16.0 + 12.0 + 16.0 + 8.0 + 13.2;
    let wm_cy = full.center().y + 4.0 - (col_h - h) * 0.5;
    let baseline = wm_cy + 0.433 * s;
    let box_cy = baseline - 0.433 * s;
    let box_h = 0.92 * s;
    let shear_y = baseline - 0.36 * s;

    let font = FontId::new(s, FontFamily::Name("splash_black".into()));
    let mine_off = (full.width() * 0.108).clamp(66.0, 130.0);
    let radio_off = (full.width() * 0.114).clamp(70.0, 136.0);
    let cx = full.center().x;

    // ---- timelines -------------------------------------------------------
    let mine_op = sample(&keys(&[(0.0, 0.0), (0.728, 0.92), (1.352, 1.0)]), elapsed);
    let mine_cx = sample(
        &keys(&[
            (0.0, cx - 10.0),
            (0.728, cx - 4.0),
            (1.352, cx),
            (3.484, cx - mine_off),
        ]),
        elapsed,
    );
    let mine_dy = sample(
        &keys(&[(0.0, -0.42 * box_h), (0.728, -0.50 * box_h), (1.352, 0.0)]),
        elapsed,
    );
    let mine_clip_top = sample(&keys(&[(0.0, 0.48), (0.728, 0.40), (1.352, 0.0)]), elapsed);
    let mine_clip_bot = sample(&keys(&[(0.0, 0.49), (0.728, 0.42), (1.352, 0.0)]), elapsed);
    let mine_skew = sample(&keys(&[(0.0, -10.0), (0.728, -4.0), (1.352, 0.0)]), elapsed).to_radians();
    let mine_scale = sample(&keys(&[(0.0, 1.08), (0.728, 1.04), (1.352, 1.0)]), elapsed);
    let mine_track = sample(
        &keys(&[(0.0, 0.055), (0.728, 0.014), (1.352, -0.040), (3.484, -0.055)]),
        elapsed,
    ) * s;

    let radio_op = sample(
        &keys(&[(0.0, 0.0), (1.664, 0.0), (2.496, 0.88), (3.432, 1.0)]),
        elapsed,
    );
    let radio_cx = sample(
        &keys(&[
            (0.0, cx + 142.0f32.min(radio_off + 6.0)),
            (1.664, cx + 142.0f32.min(radio_off + 6.0)),
            (2.496, cx + (radio_off + 2.0)),
            (3.432, cx + radio_off),
        ]),
        elapsed,
    );
    let radio_clip_top = sample(&keys(&[(0.0, 0.52), (1.664, 0.52), (2.496, 0.34), (3.432, 0.0)]), elapsed);
    let radio_clip_bot = sample(&keys(&[(0.0, 0.44), (1.664, 0.44), (2.496, 0.32), (3.432, 0.0)]), elapsed);
    let radio_skew = sample(&keys(&[(0.0, 9.0), (2.496, 3.0), (3.432, 0.0)]), elapsed).to_radians();
    let radio_scale = sample(&keys(&[(0.0, 1.06), (2.496, 1.02), (3.432, 1.0)]), elapsed);
    let bg_pos = sample(&keys(&[(0.0, 0.0), (2.496, 0.52), (3.432, 0.76), (5.2, 1.0)]), elapsed);
    let radio_track = -0.018 * s;

    cliph(p, box_cy, box_h, mine_clip_top, mine_clip_bot, |clip| {
        let clip = clip.translate(Vec2::new(0.0, mine_dy));
        // Chromatic solid fringes (±2 px), then the opaque word.
        let pink = Color32::from_rgba_unmultiplied(255, 83, 103, (0.24 * 255.0) as u8);
        let mint = Color32::from_rgba_unmultiplied(122, 215, 194, (0.18 * 255.0) as u8);
        for (dx, col) in [(-2.0, pink), (2.0, mint)] {
            draw_solid_word(
                p,
                &["M", "i", "n", "e"],
                &font,
                mine_cx + dx,
                baseline,
                mine_track,
                mine_scale,
                mine_skew,
                with_alpha(col, mine_op),
                clip,
                shear_y,
            );
        }
        draw_solid_word(
            p,
            &["M", "i", "n", "e"],
            &font,
            mine_cx,
            baseline,
            mine_track,
            mine_scale,
            mine_skew,
            with_alpha(Color32::from_rgb(248, 248, 242), mine_op),
            clip,
            shear_y,
        );
    });

    cliph(p, box_cy, box_h, radio_clip_top, radio_clip_bot, |clip| {
        let pink = Color32::from_rgba_unmultiplied(255, 83, 103, (0.16 * 255.0) as u8);
        let mint = Color32::from_rgba_unmultiplied(122, 215, 194, (0.22 * 255.0) as u8);
        for (dx, col) in [(-2.0, pink), (2.0, mint)] {
            draw_solid_word(
                p,
                &["r", "a", "d"],
                &font,
                radio_cx + dx,
                baseline,
                radio_track,
                radio_scale,
                radio_skew,
                with_alpha(col, radio_op),
                clip,
                shear_y,
            );
        }
        let dot_op = sample(
            &keys(&[(0.0, 0.0), (2.016, 0.0), (2.52, 1.0), (2.856, 0.92), (3.192, 1.0), (4.2, 1.0)]),
            elapsed,
        );
        let dot_dy = sample(
            &keys(&[(0.0, 0.22), (1.0, 0.22), (2.016, 0.22), (2.52, -0.018), (2.856, 0.010), (3.192, 0.0)]),
            elapsed,
        ) * s;
        let dot_s = sample(
            &keys(&[(0.0, 0.34), (2.016, 0.34), (2.52, 1.12), (2.856, 0.94), (3.192, 1.0)]),
            elapsed,
        );
        draw_radio(
            p, &font, s, radio_cx, baseline, radio_track, radio_scale, radio_skew, bg_pos,
            radio_op, clip, shear_y, dot_op, dot_dy, dot_s,
        );
    });

    // ---- signal line, sub, enter ----------------------------------------
    let wm_bottom = wm_cy + h * 0.5;
    let line_y = wm_bottom + 17.0;
    let line_op = sample(
        &keys(&[(0.0, 0.0), (1.176, 0.0), (1.848, 0.98), (2.688, 0.70), (3.192, 1.0), (4.2, 0.30)]),
        elapsed,
    );
    let line_scale = sample(
        &keys(&[(0.0, 0.10), (1.176, 0.10), (1.848, 1.05), (2.688, 0.82), (3.192, 1.14), (4.2, 0.64)]),
        elapsed,
    );
    let line_w = (full.width() * 0.54).min(460.0) * line_scale;
    if line_op > 0.01 && line_w > 0.5 {
        let segs = 32;
        let x0 = full.center().x - line_w * 0.5;
        for i in 0..segs {
            let t0 = i as f32 / segs as f32;
            let t1 = (i + 1) as f32 / segs as f32;
            let c = line_color((t0 + t1) * 0.5, line_op);
            p.rect_filled(
                Rect::from_min_max(
                    Pos2::new(x0 + line_w * t0, line_y - 1.0),
                    Pos2::new(x0 + line_w * t1 + 0.5, line_y + 1.0),
                ),
                0,
                c,
            );
        }
        // Travelling blip.
        let blip_op = sample(
            &keys(&[(0.0, 0.0), (1.764, 0.0), (2.604, 0.94), (3.192, 1.0), (4.2, 0.16)]),
            elapsed,
        );
        let blip_x = sample(
            &keys(&[(0.0, 0.18), (1.764, 0.18), (2.604, 0.50), (3.192, 0.50), (4.2, 0.82)]),
            elapsed,
        );
        let blip_s = sample(
            &keys(&[(0.0, 0.24), (1.764, 0.24), (2.604, 1.0), (3.192, 1.45), (4.2, 0.46)]),
            elapsed,
        );
        if blip_op > 0.01 {
            let c = Pos2::new(x0 + line_w * blip_x, line_y);
            p.circle_filled(c, 4.0 * blip_s, Color32::from_rgba_unmultiplied(255, 255, 255, (209.0 * blip_op) as u8));
            p.circle_filled(c, 9.0 * blip_s, Color32::from_rgba_unmultiplied(244, 210, 138, (46.0 * blip_op) as u8));
        }
    }

    let sub_op = sample(
        &keys(&[(0.0, 0.0), (1.596, 0.0), (2.352, 0.58), (4.2, 0.42)]),
        elapsed,
    );
    if sub_op > 0.01 {
        let sub_dy = sample(&keys(&[(0.0, 7.0), (1.596, 7.0), (2.352, 0.0)]), elapsed);
        let sub_y = line_y + 1.0 + 22.0 + sub_dy;
        draw_tracked_center(
            p,
            full.center().x,
            sub_y,
            "PRIVATE VISUAL RADIO",
            10.0,
            2.2,
            Color32::from_rgba_unmultiplied(255, 255, 255, (0.34 * 0.42 * 255.0 * sub_op / 0.42) as u8),
        );
    }

    let enter_t = ((elapsed - 1.5) / 0.62).clamp(0.0, 1.0);
    if enter_t > 0.0 {
        let pulse = if enter_t >= 1.0 {
            let phase = ((elapsed - 2.12) / 1.8).rem_euclid(1.0);
            let tri = 1.0 - (2.0 * phase - 1.0).abs();
            0.46 + 0.32 * tri
        } else {
            0.78
        };
        let dy = 10.0 * (1.0 - ease(enter_t));
        // Flex column: sub centre = line bottom + 22; the enter block is the
        // next flex item (gap 16) plus its own margin-top 8.
        let enter_y = line_y + 1.0 + 22.0 + 6.0 + 16.0 + 8.0 + 13.2 * 0.5 + dy;
        let col = Color32::from_rgba_unmultiplied(255, 255, 255, (0.62 * 255.0 * pulse / 0.78) as u8);
        // Warm/cool glows from `splash-enter-pulse`.
        p.text(
            Pos2::new(full.center().x, enter_y),
            Align2::CENTER_CENTER,
            "点击进入",
            FontId::new(11.0, FontFamily::Proportional),
            Color32::from_rgba_unmultiplied(244, 210, 138, (30.0 * pulse) as u8),
        );
        p.text(
            Pos2::new(full.center().x, enter_y),
            Align2::CENTER_CENTER,
            "点击进入",
            FontId::new(11.0, FontFamily::Proportional),
            Color32::from_rgba_unmultiplied(122, 215, 194, (24.0 * pulse) as u8),
        );
        draw_tracked_center(p, full.center().x, enter_y, "点击进入", 11.0, 2.64, col);
    }
}

#[allow(clippy::too_many_arguments)]
fn cliph(
    _p: &egui::Painter,
    box_cy: f32,
    box_h: f32,
    top_frac: f32,
    bot_frac: f32,
    f: impl FnOnce(Rect),
) {
    let top = box_cy - box_h * 0.5 + box_h * top_frac;
    let bottom = box_cy + box_h * 0.5 - box_h * bot_frac;
    f(Rect::from_min_max(
        Pos2::new(-1.0e4, top),
        Pos2::new(1.0e4, bottom),
    ))
}

fn line_color(t: f32, op: f32) -> Color32 {
    let stops: [(f32, [f32; 4]); 6] = [
        (0.00, [0.0, 0.0, 0.0, 0.0]),
        (0.18, [122.0, 215.0, 194.0, 0.22]),
        (0.42, [255.0, 255.0, 255.0, 0.78]),
        (0.62, [244.0, 210.0, 138.0, 0.66]),
        (0.86, [255.0, 83.0, 103.0, 0.22]),
        (1.00, [0.0, 0.0, 0.0, 0.0]),
    ];
    let (mut a, mut b) = (stops[0], stops[0]);
    for w in stops.windows(2) {
        if t <= w[1].0 {
            a = w[0];
            b = w[1];
            break;
        }
        a = w[0];
        b = w[1];
    }
    let k = ((t - a.0) / (b.0 - a.0).max(1e-4)).clamp(0.0, 1.0);
    let mix = |i: usize| a.1[i] + (b.1[i] - a.1[i]) * k;
    Color32::from_rgba_unmultiplied(mix(0) as u8, mix(1) as u8, mix(2) as u8, (mix(3) * 255.0 * op) as u8)
}

fn draw_tracked_center(
    p: &egui::Painter,
    cx: f32,
    cy: f32,
    text: &str,
    size: f32,
    tracking: f32,
    color: Color32,
) {
    let job = LayoutJob::single_section(
        text.to_owned(),
        egui::TextFormat {
            font_id: FontId::new(size, FontFamily::Proportional),
            color,
            extra_letter_spacing: tracking,
            line_height: None,
            ..Default::default()
        },
    );
    let galley = p.layout_job(job);
    let pos = Pos2::new(cx - galley.size().x * 0.5, cy - galley.size().y * 0.5);
    p.galley(pos, galley, color);
}

/// The `i` of "radio" is a custom capsule bar plus a separate glowing dot
/// (`index.css:1381-1418`); its slot is `0.24em + 2*0.022em` wide.

fn lerp_rgb(a: [u8; 3], b: [u8; 3], t: f32) -> Color32 {
    let m = |i: usize| (a[i] as f32 + (b[i] as f32 - a[i] as f32) * t) as u8;
    Color32::from_rgb(m(0), m(1), m(2))
}
