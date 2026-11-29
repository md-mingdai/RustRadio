//! Port of cuefield/section-candidates.js (analysis candidates and pair
//! scoring used by the window planner).

use crate::numeric::{round};
use crate::types::{Beat, Candidate, ResolveTo};

use crate::transition_evaluator::{evaluate_transition_pair, infer_style_compatibility, is_closed_outgoing_phrase};

fn beat_energy(beat: &Beat) -> f64 {
    beat.low.max(beat.body).max(beat.snap).max(beat.impact).max(beat.strength)
}

fn average(values: &[f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    values.iter().sum::<f64>() / values.len() as f64
}

fn window_beats(beats: &[Beat], start: f64, duration: f64) -> Vec<Beat> {
    beats
        .iter()
        .filter(|beat| beat.time >= start && beat.time < start + duration)
        .cloned()
        .collect()
}

#[derive(Debug, Clone, Copy, Default)]
pub struct WindowStats {
    pub energy: f64,
    pub low_density: f64,
    pub beat_stability: f64,
}

fn window_stats(beats: &[Beat], start: f64, duration: f64) -> WindowStats {
    let window = window_beats(beats, start, duration);
    WindowStats {
        energy: round(average(&window.iter().map(|b| beat_energy(b)).collect::<Vec<f64>>())),
        low_density: round(average(&window.iter().map(|b| b.low).collect::<Vec<f64>>())),
        beat_stability: round(if window.is_empty() {
            0.0
        } else {
            window.iter().filter(|b| b.confidence.max(0.8) >= 0.75).count() as f64 / window.len() as f64
        }),
    }
}

fn candidate_metric(beats: &[Beat], time: f64) -> (f64, f64, f64, f64) {
    let before = window_stats(beats, (time - 8.0).max(0.0), 8.0);
    let after = window_stats(beats, time, 8.0);
    (before.energy, after.energy, after.low_density, after.beat_stability)
}

fn add_energy_candidates(candidates: &mut Vec<Candidate>, beats: &[Beat], duration: f64) {
    if beats.is_empty() {
        return;
    }
    let step = beats[0].step.max(0.5);
    let scan_step = (step * 8.0).max(4.0);
    let mut windows: Vec<(f64, f64)> = Vec::new();
    let mut time = 0.0;
    while time < duration - 8.0 {
        windows.push((round(time), window_stats(beats, time, 8.0).energy));
        time += scan_step;
    }
    if windows.is_empty() {
        return;
    }

    // early rise detection
    let early_limit = 24.0f64.min(duration - 8.0);
    let early: Vec<(usize, f64, f64)> = windows
        .iter()
        .enumerate()
        .filter(|(_, (t, _))| *t <= early_limit)
        .map(|(i, (t, e))| (i, *t, *e))
        .collect();
    let mut rise: Option<(f64, f64)> = None;
    for (position, (index, t, energy)) in early.iter().enumerate() {
        if *index == 0 && position == 0 {
            continue;
        }
        let prior = early[..position].iter().map(|(_, _, e)| *e).fold(f64::INFINITY, f64::min);
        let stats = window_stats(beats, *t, 8.0);
        let next = early.get(position + 1);
        let ok = prior.is_finite()
            && energy - prior >= 0.12
            && stats.beat_stability >= 0.35
            && next.map(|(_, _, e)| *e >= energy - 0.04).unwrap_or(true);
        if ok {
            rise = Some((*t, *energy));
            break;
        }
    }
    if let Some((rise_time, rise_energy)) = rise {
        let low_window = early
            .iter()
            .filter(|(_, t, _)| *t < rise_time)
            .min_by(|a, b| {
                (a.2 - b.2)
                    .partial_cmp(&0.0)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then(a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
            });
        if let Some((_, low_time, low_energy)) = low_window {
            let contrast = rise_energy - low_energy;
            let (energy_before, energy_after, low_density, beat_stability) = candidate_metric(beats, *low_time);
            candidates.push(Candidate {
                kind: "intro".to_string(),
                role: "entry".to_string(),
                source: "energy".to_string(),
                time: *low_time,
                confidence: round((0.58 + contrast * 0.4).min(0.9)),
                text: String::new(),
                resolves_to: Some(ResolveTo {
                    kind: "strong-entry".to_string(),
                    time: round(rise_time + 4.0),
                }),
                energy_before,
                energy_after,
                vocal_density: 0.0,
                low_density,
                beat_stability,
                play_from: 0.0,
                landing_at: f64::NAN,
                landing_type: String::new(),
                evidence: None,
                exit_ratio: 0.0,
                late_penalty: 0.0,
                repeats: 0,
            });
        }
    }

    // peak
    let peak = windows
        .iter()
        .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
        .copied();
    if let Some((peak_time, peak_energy)) = peak {
        let (energy_before, energy_after, low_density, beat_stability) = candidate_metric(beats, peak_time);
        candidates.push(Candidate {
            kind: "peak".to_string(),
            role: "avoid-exit".to_string(),
            source: String::new(),
            time: peak_time,
            confidence: round((0.55 + peak_energy * 0.4).min(0.95)),
            text: String::new(),
            resolves_to: None,
            energy_before,
            energy_after,
            vocal_density: 0.0,
            low_density,
            beat_stability,
            play_from: 0.0,
            landing_at: f64::NAN,
            landing_type: String::new(),
            evidence: None,
            exit_ratio: 0.0,
            late_penalty: 0.0,
            repeats: 0,
        });
        // release
        let release = windows
            .iter()
            .filter(|(t, energy)| *t > peak_time + 8.0 && *energy <= peak_energy * 0.82)
            .min_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        if let Some((release_time, release_energy)) = release {
            let (energy_before, energy_after, low_density, beat_stability) = candidate_metric(beats, *release_time);
            candidates.push(Candidate {
                kind: "release".to_string(),
                role: "exit".to_string(),
                source: String::new(),
                time: *release_time,
                confidence: round((0.5 + (peak_energy - release_energy).max(0.0) * 0.6).min(0.92)),
                text: String::new(),
                resolves_to: None,
                energy_before,
                energy_after,
                vocal_density: 0.0,
                low_density,
                beat_stability,
                play_from: 0.0,
                landing_at: f64::NAN,
                landing_type: String::new(),
                evidence: None,
                exit_ratio: 0.0,
                late_penalty: 0.0,
                repeats: 0,
            });
        }
    }

    // outro tail
    let tail_start = (duration - 16.0).max(0.0);
    let (energy_before, energy_after, low_density, beat_stability) = candidate_metric(beats, tail_start);
    candidates.push(Candidate {
        kind: "outro".to_string(),
        role: "exit".to_string(),
        source: String::new(),
        time: round(tail_start),
        confidence: 0.58,
        text: String::new(),
        resolves_to: None,
        energy_before,
        energy_after,
        vocal_density: 0.0,
        low_density,
        beat_stability,
        play_from: 0.0,
        landing_at: f64::NAN,
        landing_type: String::new(),
        evidence: None,
        exit_ratio: 0.0,
        late_penalty: 0.0,
        repeats: 0,
    });
}

fn repeated_lyric_groups(lines: &[crate::lrc_anchors::LrcLine]) -> Vec<Vec<crate::lrc_anchors::LrcLine>> {
    let mut order: Vec<String> = Vec::new();
    let mut groups: std::collections::HashMap<String, Vec<crate::lrc_anchors::LrcLine>> = std::collections::HashMap::new();
    for line in lines {
        if line.normalized.is_empty() || line.normalized.chars().count() < 4 {
            continue;
        }
        if !groups.contains_key(&line.normalized) {
            order.push(line.normalized.clone());
        }
        groups.entry(line.normalized.clone()).or_default().push(line.clone());
    }
    order
        .into_iter()
        .filter_map(|key| groups.remove(&key))
        .filter(|group| group.len() >= 2)
        .collect()
}

fn add_lyric_candidates(candidates: &mut Vec<Candidate>, lines: &[crate::lrc_anchors::LrcLine], beats: &[Beat]) {
    for group in repeated_lyric_groups(lines) {
        for line in &group {
            let (energy_before, energy_after, low_density, beat_stability) = candidate_metric(beats, line.time);
            let kind = if energy_after >= energy_before { "chorus" } else { "hook" };
            candidates.push(Candidate {
                kind: kind.to_string(),
                role: "entry".to_string(),
                source: "lyric".to_string(),
                time: round(line.time),
                confidence: round(
                    (0.56 + group.len() as f64 * 0.08 + (energy_after - energy_before).max(0.0) * 0.5).min(0.95),
                ),
                text: line.text.clone(),
                resolves_to: None,
                energy_before,
                energy_after,
                vocal_density: 0.0,
                low_density,
                beat_stability,
                play_from: 0.0,
                landing_at: f64::NAN,
                landing_type: String::new(),
                evidence: None,
                exit_ratio: 0.0,
                late_penalty: 0.0,
                repeats: group.len(),
            });

            let before = lines
                .iter()
                .filter(|item| item.time < line.time && item.time >= line.time - 10.0)
                .next_back();
            if let Some(before) = before {
                let (eb, ea, ld, bs) = candidate_metric(beats, before.time);
                candidates.push(Candidate {
                    kind: "pre-section".to_string(),
                    role: "entry".to_string(),
                    source: "lyric".to_string(),
                    time: round(before.time),
                    confidence: round((0.5 + group.len() as f64 * 0.07).min(0.9)),
                    text: before.text.clone(),
                    resolves_to: Some(ResolveTo {
                        kind: kind.to_string(),
                        time: round(line.time),
                    }),
                    energy_before: eb,
                    energy_after: ea,
                    vocal_density: 0.0,
                    low_density: ld,
                    beat_stability: bs,
                    play_from: 0.0,
                    landing_at: f64::NAN,
                    landing_type: String::new(),
                    evidence: None,
                    exit_ratio: 0.0,
                    late_penalty: 0.0,
                    repeats: 0,
                });
            }
        }
    }

    if let Some(last_lyric) = lines.last() {
        let (eb, ea, ld, bs) = candidate_metric(beats, last_lyric.time);
        candidates.push(Candidate {
            kind: "outro".to_string(),
            role: "exit".to_string(),
            source: "lyric".to_string(),
            time: round(last_lyric.time),
            confidence: 0.62,
            text: last_lyric.text.clone(),
            resolves_to: None,
            energy_before: eb,
            energy_after: ea,
            vocal_density: 0.0,
            low_density: ld,
            beat_stability: bs,
            play_from: 0.0,
            landing_at: f64::NAN,
            landing_type: String::new(),
            evidence: None,
            exit_ratio: 0.0,
            late_penalty: 0.0,
            repeats: 0,
        });
    }
}

fn unique_candidates(candidates: Vec<Candidate>) -> Vec<Candidate> {
    let mut sorted = candidates;
    sorted.sort_by(|a, b| {
        let role_order = |role: &str| match role {
            "exit" => 0,
            "entry" => 1,
            "avoid-exit" => 2,
            _ => 5,
        };
        role_order(&a.role)
            .cmp(&role_order(&b.role))
            .then(b.confidence.partial_cmp(&a.confidence).unwrap_or(std::cmp::Ordering::Equal))
            .then(a.time.partial_cmp(&b.time).unwrap_or(std::cmp::Ordering::Equal))
    });
    let mut out: Vec<Candidate> = Vec::new();
    for candidate in sorted {
        let duplicate = out.iter().any(|item| {
            item.kind == candidate.kind && (item.time - candidate.time).abs() < 1.5
        });
        if !duplicate {
            out.push(candidate);
        }
    }
    out
}

#[derive(Debug, Clone)]
pub struct SectionAnalysis {
    pub duration: f64,
    pub candidates: Vec<Candidate>,
}

/// Port of analyzeSectionCandidates: energy scan + lyric candidates.
pub fn analyze_section_candidates(
    track: &crate::types::TrackMeta,
    map_beats: &[Beat],
    lrc_lines: &[crate::lrc_anchors::LrcLine],
    map_duration: f64,
) -> SectionAnalysis {
    let mut beats = map_beats.to_vec();
    beats.sort_by(|a, b| a.time.partial_cmp(&b.time).unwrap_or(std::cmp::Ordering::Equal));
    let last = beats.last().map(|b| b.time).unwrap_or(0.0);
    let duration = round(track.duration.max(map_duration).max(last));
    let mut candidates = Vec::new();
    add_energy_candidates(&mut candidates, &beats, duration);
    add_lyric_candidates(&mut candidates, lrc_lines, &beats);
    SectionAnalysis {
        duration,
        candidates: unique_candidates(candidates),
    }
}

pub fn score_exit(candidate: &Candidate) -> f64 {
    if candidate.role != "exit" {
        return 0.0;
    }
    let mut score = candidate.confidence;
    if candidate.kind == "release" {
        score += 0.18;
    }
    if candidate.kind == "outro" {
        score += 0.12;
    }
    if candidate.energy_after < candidate.energy_before {
        score += 0.08;
    }
    score
}

pub fn score_late_exit(candidate: &Candidate, duration: f64) -> f64 {
    if candidate.role != "exit" {
        return 0.0;
    }
    let late_ratio = if duration > 0.0 {
        (candidate.time / duration).max(0.0).min(1.0)
    } else {
        0.0
    };
    let mut score = score_exit(candidate) + late_ratio * 0.42;
    if candidate.kind == "outro" {
        score += 0.26;
    }
    score
}

pub fn score_entry(candidate: &Candidate) -> f64 {
    if candidate.role != "entry" {
        return 0.0;
    }
    let mut score = candidate.confidence;
    if candidate.kind == "pre-section" {
        score += 0.2;
    }
    if candidate.kind == "chorus" || candidate.kind == "hook" {
        score += 0.1;
    }
    if candidate
        .resolves_to
        .as_ref()
        .map(|r| r.kind == "chorus" || r.kind == "hook")
        .unwrap_or(false)
    {
        score += 0.08;
    }
    score
}

fn has_nearby_closed_outgoing_phrase(exit: &Candidate, exits: &[Candidate]) -> bool {
    if !exit.text.is_empty() {
        return false;
    }
    exits.iter().any(|candidate| {
        !candidate.text.is_empty()
            && (candidate.time - exit.time).abs() <= 8.0
            && is_closed_outgoing_phrase(&candidate.text)
    })
}

#[derive(Debug, Clone)]
pub struct ScoredPair {
    pub exit: Candidate,
    pub entry: Candidate,
    pub recipe: String,
    pub score: f64,
    pub evaluation: crate::types::Evaluation,
    pub base_score: f64,
}

/// Port of scoreCandidatePair: half candidate scores + half evaluator score.
pub fn score_candidate_pair(
    exit: &Candidate,
    entry: &Candidate,
    from_duration: f64,
    from_track: &crate::types::TrackMeta,
    to_track: &crate::types::TrackMeta,
    exit_score: impl Fn(&Candidate) -> f64,
    exits: &[Candidate],
) -> ScoredPair {
    let base_score = exit_score(exit) * 0.5 + score_entry(entry) * 0.5;
    let mut evaluation = evaluate_transition_pair(
        Some(exit),
        Some(entry),
        from_duration,
        infer_style_compatibility(from_track, to_track),
    );
    let near_closed_phrase = has_nearby_closed_outgoing_phrase(exit, exits);
    let mut pair_score = base_score * 0.7 + evaluation.score * 0.3;
    if evaluation.recipe == "lyric-handoff" {
        pair_score += 0.22;
    } else if evaluation.recipe == "instrumental-outro-to-vocal-hook" {
        pair_score += 0.07;
    }
    if evaluation.risks.iter().any(|r| r == "closed outgoing phrase") {
        pair_score = pair_score.min(0.74);
    }
    if near_closed_phrase {
        pair_score = pair_score.min(0.74);
        let mut risks = evaluation.risks.clone();
        if !risks.iter().any(|r| r == "near closed outgoing phrase") {
            risks.push("near closed outgoing phrase".to_string());
        }
        evaluation.risks = risks;
    }
    let recipe = if !evaluation.recipe.is_empty() {
        evaluation.recipe.clone()
    } else if entry.kind == "pre-section" {
        "outro-to-chorus".to_string()
    } else {
        "section-jump".to_string()
    };
    ScoredPair {
        exit: exit.clone(),
        entry: entry.clone(),
        recipe,
        score: round(pair_score.min(0.99)),
        evaluation,
        base_score,
    }
}
