//! DJ low-only beat map (`public/js/modules/03-beat/02-podcast-dj-analysis.js`).
//!
//! This is the only client DJ analysis that actually runs in the reference:
//! `analyzePodcastDjBeats` returns `buildPodcastDjLowOnlyBeatMap` before the
//! band-based code below it, so that code is dead and is not ported. The
//! pipeline filters the mix through 32 Hz HP → 178 Hz LP (linear RBJ Q), picks
//! low-band onsets, estimates a tempo from an interval histogram, scans the
//! phase, tracks 72 / 96 s section steps (±6 % around the previous step, ±14 %
//! around the global step, 30/70 blend) and emits grid events with the
//! kickRel / impact / strength curves.

use crate::beatmap::{BeatEvent, BeatMap, FLAG_CAMERA, FLAG_DJ, FLAG_GRID, FLAG_KICK_ONLY, FLAG_PRIMARY, FLAG_PULSE};
use crate::biquad::Biquad;

const FRAME_SEC: f64 = 0.010;

fn percentile_sampled(arr: &[f64], p: f64) -> f64 {
    if arr.is_empty() {
        return 0.0;
    }
    const MAX_SAMPLES: usize = 14_000;
    let stride = (arr.len() / MAX_SAMPLES).max(1);
    let mut copy: Vec<f64> = arr.iter().step_by(stride).copied().collect();
    copy.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let idx = ((copy.len() as f64 * p) as usize).min(copy.len() - 1);
    copy[idx]
}

fn band_at(arr: &[f64], i: usize) -> f64 {
    let n = arr.len();
    if n == 0 {
        return 0.0;
    }
    let at = |k: i64| arr[(k.clamp(0, n as i64 - 1)) as usize];
    (at(i as i64 - 1) + 2.0 * at(i as i64) + at(i as i64 + 1)) * 0.25
}

fn median(values: &mut [f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let mid = values.len() / 2;
    if values.len() % 2 == 0 {
        (values[mid - 1] + values[mid]) * 0.5
    } else {
        values[mid]
    }
}

fn clamp01(v: f64) -> f64 {
    v.clamp(0.0, 1.0)
}

#[derive(Clone, Debug)]
struct Candidate {
    time: f64,
    power: f64,
    low_tone: f64,
    hit_tone: f64,
}

/// `estimateStep` (`02-podcast-dj-analysis.js:226-257`).
fn estimate_step(list: &[(f64, f64)]) -> f64 {
    let bin = 0.006;
    let min_step = 0.31;
    let max_step = 0.86;
    let mut hist = vec![0.0f64; (3.0 / bin) as usize];
    let mut any = false;
    for ai in 0..list.len().saturating_sub(1) {
        for bi in ai + 1..(ai + 9).min(list.len()) {
            let raw_gap = list[bi].0 - list[ai].0;
            if raw_gap > 2.55 {
                break;
            }
            if raw_gap < 0.24 {
                continue;
            }
            for div in 1..=6 {
                let g = raw_gap / div as f64;
                if g < min_step {
                    break;
                }
                if g > max_step {
                    continue;
                }
                let weight = (list[ai].1 * list[bi].1).max(0.001).sqrt()
                    / (((bi - ai) as f64) * div as f64).sqrt();
                let key = (g / bin).round() as usize;
                if let Some(slot) = hist.get_mut(key) {
                    *slot += weight;
                    any = true;
                }
            }
        }
    }
    if !any {
        let mut gaps: Vec<f64> = Vec::new();
        for ai in 0..list.len().saturating_sub(1) {
            for bi in ai + 1..(ai + 9).min(list.len()) {
                let raw = list[bi].0 - list[ai].0;
                if raw > 2.55 {
                    break;
                }
                if (0.31..=0.86).contains(&raw) {
                    gaps.push(raw);
                }
            }
        }
        return median(&mut gaps);
    }
    let mut best_key = 0usize;
    let mut best = f64::NEG_INFINITY;
    for k in 1..hist.len().saturating_sub(1) {
        let score = hist[k] + 0.72 * (hist[k - 1] + hist[k + 1]);
        if score > best {
            best = score;
            best_key = k;
        }
    }
    best_key as f64 * bin
}

fn score_phase(anchor: f64, step: f64, candidates: &[Candidate], duration: f64, p30: f64) -> f64 {
    let mut start = anchor;
    while start - step > 0.05 {
        start -= step;
    }
    let end = duration.min(180.0);
    let win = (step * 0.18).clamp(0.055, 0.125);
    let mut total = 0.0;
    let mut count = 0usize;
    let mut gt = start;
    while gt < end {
        let best = candidates
            .iter()
            .filter(|c| (c.time - gt).abs() <= win)
            .map(|c| c.power * (1.0 - (c.time - gt).abs() / win * 0.44))
            .fold(f64::NEG_INFINITY, f64::max);
        total += if best.is_finite() { best } else { -p30 * 0.08 };
        count += 1;
        gt += step;
    }
    if count == 0 { 0.0 } else { total / count as f64 }
}

/// Builds the DJ low-only map.
pub fn analyze_dj(mono: &[f32], sample_rate: u32) -> BeatMap {
    if mono.is_empty() || sample_rate == 0 {
        return BeatMap::default();
    }
    let sr = sample_rate as f64;
    let duration = mono.len() as f64 / sr;
    let hop_sec = if duration > 4200.0 { 0.0125 } else { 0.010 };
    let hop = ((sr * hop_sec).floor() as usize).max(256);
    let n_frames = (mono.len() / hop).max(1);
    let mut hp = Biquad::high_pass(sr, 32.0, 0.72);
    let mut lp = Biquad::low_pass(sr, 178.0, 0.82);
    let mut low_energy = Vec::with_capacity(n_frames);
    let mut hit_energy = Vec::with_capacity(n_frames);
    for f in 0..n_frames {
        let start = f * hop;
        let end = (start + hop).min(mono.len());
        let mut sum = 0.0;
        let mut peak = 0.0f64;
        for &s in &mono[start..end] {
            let y = lp.tick(hp.tick(s as f64));
            sum += y * y;
            peak = peak.max(y.abs());
        }
        let count = (end - start).max(1);
        low_energy.push((sum / count as f64).sqrt());
        hit_energy.push(peak);
    }
    let low_floor = percentile_sampled(&low_energy, 0.22).max(0.0004);
    let low_mid = percentile_sampled(&low_energy, 0.58).max(low_floor + 0.0002);
    let low_ref = percentile_sampled(&low_energy, 0.86).max(low_mid + 0.0002);
    let low_ceil = percentile_sampled(&low_energy, 0.96).max(low_ref + 0.0004);
    let hit_ref = percentile_sampled(&hit_energy, 0.86).max(0.0004);

    // Onset envelope.
    let mut onset = vec![0.0f64; n_frames];
    for i in 4..n_frames {
        let prev = low_energy[i - 1] * 0.62 + low_energy[i - 2] * 0.28 + low_energy[i - 3] * 0.10;
        let low_rise = (low_energy[i] - prev).max(0.0);
        let wide_rise = ((low_energy[i] + low_energy[i - 1]) * 0.5
            - (low_energy[i - 3] + low_energy[i - 4]) * 0.5)
            .max(0.0);
        let peak_rise = (hit_energy[i] - hit_energy[i - 2] * 0.84).max(0.0);
        onset[i] = low_rise * 1.72 + wide_rise * 0.86 + peak_rise * 0.10;
    }

    // Rolling peak picking.
    let win_n = ((0.82 / hop_sec).round() as usize).max(52);
    let min_frame_gap = ((0.215 / hop_sec).round() as usize).max(18);
    let mut candidates: Vec<Candidate> = Vec::new();
    let mut last_frame: Option<usize> = None;
    if n_frames > win_n + 10 {
        for f in win_n + 4..n_frames.saturating_sub(5) {
            let win = &onset[f - win_n..f];
            let mean = win.iter().sum::<f64>() / win_n as f64;
            let mean_sq = win.iter().map(|v| v * v).sum::<f64>() / win_n as f64;
            let std = (mean_sq - mean * mean).max(0.0).sqrt();
            let th = mean + std * 1.66 + low_ref * 0.0038;
            if !(onset[f] > th && onset[f] >= onset[f - 1] && onset[f] > onset[f + 1]) {
                continue;
            }
            // Refine over f-2 .. f+3.
            let mut peak_f = f;
            let mut peak_score = f64::NEG_INFINITY;
            for pf in f.saturating_sub(2)..=(f + 3).min(n_frames - 1) {
                let v = onset[pf] + low_energy[pf] * 0.10;
                if v > peak_score {
                    peak_score = v;
                    peak_f = pf;
                }
            }
            let low_tone = (band_at(&low_energy, peak_f) / low_ref).min(2.6);
            let hit_tone = (band_at(&hit_energy, peak_f) / hit_ref).min(2.6);
            let low_rel =
                clamp01((band_at(&low_energy, peak_f) - low_floor) / (low_ceil - low_floor).max(0.0001));
            let score = (onset[f] - th) / (std + mean * 0.38 + low_ref * 0.012).max(0.0006);
            if score <= 0.16 || !(low_tone > 0.32 || low_rel > 0.22 || hit_tone > 0.52) {
                continue;
            }
            let power = score * 0.56
                + clamp01((low_tone - 0.22) / 1.42).powf(0.82) * 0.34
                + hit_tone.min(1.5) * 0.08
                + low_rel * 0.10;
            let candidate = Candidate {
                time: peak_f as f64 * hop_sec,
                power,
                low_tone,
                hit_tone,
            };
            if let Some(last) = last_frame {
                if peak_f - last < min_frame_gap {
                    if let Some(prev) = candidates.last_mut() {
                        if power > prev.power {
                            *prev = candidate;
                            last_frame = Some(peak_f);
                        }
                    }
                    continue;
                }
            }
            candidates.push(candidate);
            last_frame = Some(peak_f);
        }
    }
    if candidates.len() < 4 {
        return BeatMap {
            duration,
            tempo_source: "podcast-dj-low-empty".to_string(),
            analysis_profile: "dj".to_string(),
            ..Default::default()
        };
    }

    // Power percentiles + strong set.
    let powers: Vec<f64> = candidates.iter().map(|c| c.power).collect();
    let p30 = percentile_sampled(&powers, 0.30);
    let p50 = percentile_sampled(&powers, 0.50);
    let p90_raw = percentile_sampled(&powers, 0.90).max(p50 + 0.001);
    let p96 = percentile_sampled(&powers, 0.96).max(p90_raw + 0.001);
    let mut strong: Vec<(f64, f64)> = candidates
        .iter()
        .filter(|c| c.power >= p50 && c.low_tone > 0.34)
        .map(|c| (c.time, c.power))
        .collect();
    if strong.len() < 16 {
        strong = candidates.iter().map(|c| (c.time, c.power)).collect();
    }
    let all: Vec<(f64, f64)> = candidates.iter().map(|c| (c.time, c.power)).collect();
    let mut global_step = estimate_step(&strong);
    if global_step == 0.0 {
        global_step = estimate_step(&all);
    }
    if global_step == 0.0 {
        global_step = 0.50;
    }
    global_step = global_step.clamp(0.32, 0.86);

    // Phase scan over strong candidates before 180 s.
    let phase_source: Vec<(f64, f64)> = strong
        .iter()
        .filter(|(t, _)| *t < duration.min(180.0))
        .take(72)
        .copied()
        .collect();
    let mut best_anchor = phase_source.first().map(|(t, _)| *t).unwrap_or(0.0);
    let mut best_score = f64::NEG_INFINITY;
    for (anchor, _) in &phase_source {
        let s = score_phase(*anchor, global_step, &candidates, duration, p30);
        if s > best_score {
            best_score = s;
            best_anchor = *anchor;
        }
    }
    let half_step = global_step * 0.5;
    if half_step >= 0.31 && score_phase(best_anchor, half_step, &candidates, duration, p30) > best_score * 1.04 {
        global_step = half_step;
    }
    while best_anchor - global_step > 0.05 {
        best_anchor -= global_step;
    }

    // Section steps (72 / 96 s).
    let section_len = if duration > 3600.0 { 96.0 } else { 72.0 };
    let section_count = ((duration / section_len).ceil() as usize).max(1);
    let mut section_steps: Vec<f64> = Vec::with_capacity(section_count);
    let mut prev_step = global_step;
    for s in 0..section_count {
        let t0 = s as f64 * section_len;
        let t1 = (t0 + section_len).min(duration);
        let local_strong: Vec<(f64, f64)> = strong
            .iter()
            .filter(|(t, _)| *t >= t0 && *t < t1)
            .copied()
            .collect();
        let mut local = estimate_step(&local_strong);
        if local == 0.0 {
            local = prev_step;
        }
        local = local.clamp(prev_step * 0.94, prev_step * 1.06);
        local = local.clamp(global_step * 0.86, global_step * 1.14);
        let blended = if s == 0 {
            local
        } else {
            local * 0.30 + prev_step * 0.70
        };
        section_steps.push(blended);
        prev_step = blended;
    }
    let step_at = |t: f64| -> f64 {
        let idx = ((t / section_len) as usize).min(section_steps.len().saturating_sub(1));
        section_steps.get(idx).copied().unwrap_or(global_step)
    };

    // Grid events.
    let mut beats: Vec<BeatEvent> = Vec::new();
    let mut grid_t = best_anchor;
    let mut grid_index = 0usize;
    while grid_t < duration - 0.04 {
        let step = step_at(grid_t);
        let win = (step * 0.20).clamp(0.060, 0.135);
        let best = candidates
            .iter()
            .filter(|c| (c.time - grid_t).abs() <= win)
            .map(|c| (c, c.power * (1.0 - (c.time - grid_t).abs() / win * 0.42)))
            .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
        let frame = ((grid_t / hop_sec).round().max(0.0) as usize).min(n_frames - 1);
        let grid_low_tone = (band_at(&low_energy, frame) / low_ref).min(2.6);
        let grid_hit_tone = (band_at(&hit_energy, frame) / hit_ref).min(2.6);
        let low_tone = best
            .map(|(c, _)| (grid_low_tone * 0.62).max(c.low_tone))
            .unwrap_or(grid_low_tone);
        let hit_tone = best
            .map(|(c, _)| (grid_hit_tone * 0.62).max(c.hit_tone))
            .unwrap_or(grid_hit_tone);
        let dist_penalty = best
            .map(|(c, _)| 1.0 - ((c.time - grid_t).abs() / win).min(1.0) * 0.26)
            .unwrap_or(0.54);
        let base_power = best
            .map(|(c, _)| c.power * dist_penalty)
            .unwrap_or(grid_low_tone * 0.25 + grid_hit_tone * 0.06);
        let power_rel = clamp01((base_power - p30 * 0.78) / (p96 - p30 * 0.78).max(0.001));
        let low_rel2 =
            clamp01((band_at(&low_energy, frame) - low_floor) / (low_ceil - low_floor).max(0.0001));
        let kick_rel = clamp01(
            power_rel * 0.74 + low_rel2 * 0.22 + clamp01((hit_tone - 0.26) / 1.70) * 0.04,
        );
        let soft_grid = (best.is_none() && low_rel2 < 0.20) || kick_rel < 0.16;
        let slot = grid_index % 4;
        let mut combo_idx = (slot + 1) as u8;
        if kick_rel > 0.84 && slot != 0 {
            combo_idx = 5; // accent
        }
        let visual_rel = if kick_rel > 0.76 {
            0.76 + (kick_rel - 0.76) * 0.52
        } else {
            kick_rel
        };
        let down_lift = if combo_idx == 1 {
            if visual_rel > 0.18 {
                0.016 + visual_rel * 0.036
            } else {
                visual_rel * 0.028
            }
        } else {
            0.0
        };
        let section_gate = clamp01((kick_rel - 0.10) / 0.58);
        let mut impact = (0.022 + visual_rel.powf(1.62) * 0.86 + down_lift).clamp(0.020, 0.88);
        let mut strength =
            (0.13 + visual_rel.powf(1.12) * 0.68 + down_lift * 0.70).clamp(0.12, 0.93);
        if soft_grid {
            let scale = if combo_idx == 1 { 0.48 } else { 0.30 };
            impact *= scale;
            strength *= 0.58 + section_gate * 0.22;
        }
        let timing_pull = best
            .map(|_| 0.24 + clamp01((kick_rel - 0.25) / 0.65) * 0.46)
            .unwrap_or(0.0);
        let source_time = best
            .map(|(c, _)| grid_t * (1.0 - timing_pull) + c.time * timing_pull)
            .unwrap_or(grid_t);
        let camera_active = impact >= 0.13
            || (combo_idx == 1 && kick_rel >= 0.14)
            || (best.is_some() && kick_rel >= 0.18);
        let low_mix = (0.52 + visual_rel * 0.32 + low_tone * 0.035
            - if combo_idx == 5 { 0.10 } else { 0.0 })
            .clamp(0.42, 0.90);
        let body_mix = (0.060
            + visual_rel * 0.12
            + if combo_idx == 2 { 0.18 } else { 0.0 }
            + if combo_idx == 3 { 0.24 } else { 0.0 })
            .clamp(0.035, 0.54);
        let snap_mix = (0.026
            + if combo_idx == 5 { 0.40 } else { 0.0 }
            + if combo_idx == 4 { 0.08 } else { 0.0 }
            + visual_rel * 0.038)
            .clamp(0.015, 0.62);
        let confidence = (0.46 + kick_rel * 0.43 + if best.is_some() { 0.08 } else { -0.03 })
            .clamp(0.44, 0.99);
        let pulse = impact > 0.16 || (combo_idx == 1 && kick_rel >= 0.18);
        let mass = (low_mix * 0.72 + visual_rel.powf(1.22) * 0.24).clamp(0.36, 0.94);
        let sharpness = (snap_mix * 1.18).clamp(0.03, 0.28);
        let mut flags = FLAG_PRIMARY | FLAG_DJ | FLAG_GRID | FLAG_KICK_ONLY;
        if camera_active {
            flags |= FLAG_CAMERA;
        }
        if pulse {
            flags |= FLAG_PULSE;
        }
        beats.push(BeatEvent {
            time: source_time,
            strength,
            confidence,
            impact,
            low: low_mix,
            body: body_mix,
            snap: snap_mix,
            combo_idx,
            flags,
            mass,
            sharpness,
            step,
            groove: 0.0,
        });
        grid_t += step;
        grid_index += 1;
    }

    let mut visual = 0usize;
    let pulse_beats: Vec<BeatEvent> = beats
        .iter()
        .filter_map(|b| {
            let active = b.primary() && b.camera() && b.pulse();
            if active {
                visual += 1;
            }
            if b.pulse() && (b.impact >= 0.16 || b.combo_idx == 1) {
                Some(*b)
            } else {
                None
            }
        })
        .collect();
    BeatMap {
        kicks: candidates.iter().map(|c| c.time).collect(),
        beats: beats.clone(),
        pulse_beats,
        camera_beats: beats,
        grid_step: global_step,
        section_steps,
        tempo_source: "podcast-dj-low-offline".to_string(),
        analysis_profile: "dj".to_string(),
        duration,
        visual_beat_count: visual,
    }
}
