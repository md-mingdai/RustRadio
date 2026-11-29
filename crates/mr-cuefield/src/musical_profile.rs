//! Port of cuefield/musical-profile.js (compatibility evidence subset):
//! key estimation is inherited from the analyzer; this module provides
//! `compareMusicalProfiles` and `compareLocalMusicalWindows`.

use crate::numeric::{clamp, round};
use crate::types::{MusicalProfile, MusicalWindow};
use serde::{Deserialize, Serialize};

pub const MAJOR_TEMPLATE: [f64; 12] = [6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88];
pub const MINOR_TEMPLATE: [f64; 12] = [6.33, 2.68, 3.52, 5.38, 2.6, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17];

fn cosine(first: &[f64], second: &[f64]) -> f64 {
    let mut dot = 0.0;
    let mut a = 0.0;
    let mut b = 0.0;
    let len = first.len().min(second.len());
    for index in 0..len {
        dot += first[index] * second[index];
        a += first[index] * first[index];
        b += second[index] * second[index];
    }
    if a > 0.0 && b > 0.0 {
        clamp(dot / (a * b).sqrt(), 0.0, 1.0)
    } else {
        0.0
    }
}

pub fn key_compatibility(first: Option<&crate::types::MusicalKey>, second: Option<&crate::types::MusicalKey>) -> f64 {
    let (Some(first), Some(second)) = (first, second) else {
        return 0.5;
    };
    let distance = ((first.root as i64 - second.root as i64 + 12).rem_euclid(12))
        .min((second.root as i64 - first.root as i64 + 12).rem_euclid(12)) as u32;
    if first.root == second.root && first.mode == second.mode {
        return 1.0;
    }
    let relative = (first.mode == "major" && second.mode == "minor" && second.root == (first.root + 9) % 12)
        || (first.mode == "minor" && second.mode == "major" && second.root == (first.root + 3) % 12);
    if relative {
        return 0.94;
    }
    if first.root == second.root {
        return 0.78;
    }
    match distance {
        5 => {
            if first.mode == second.mode {
                0.86
            } else {
                0.72
            }
        }
        2 => {
            if first.mode == second.mode {
                0.68
            } else {
                0.58
            }
        }
        1 => 0.42,
        6 => 0.18,
        _ => 0.5,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct MusicalComparison {
    pub score: f64,
    pub harmonic_similarity: f64,
    pub key_compatibility: f64,
    pub melody_similarity: f64,
    pub risks: Vec<String>,
}

pub fn compare_musical_profiles(first: &MusicalProfile, second: &MusicalProfile) -> MusicalComparison {
    let harmonic_similarity = cosine(&first.pitch_class_profile, &second.pitch_class_profile);
    let key_score = key_compatibility(first.key.as_ref(), second.key.as_ref());
    let melody_similarity = cosine(&first.interval_profile, &second.interval_profile);
    let score = clamp(harmonic_similarity * 0.45 + key_score * 0.35 + melody_similarity * 0.2, 0.0, 1.0);
    let mut risks = Vec::new();
    if harmonic_similarity < 0.62 && key_score < 0.5 {
        risks.push("harmonic-clash".to_string());
    }
    if melody_similarity < 0.28 {
        risks.push("melody-contour-contrast".to_string());
    }
    MusicalComparison {
        score: round(score),
        harmonic_similarity: round(harmonic_similarity),
        key_compatibility: round(key_score),
        melody_similarity: round(melody_similarity),
        risks,
    }
}

fn distance_to_window(time: f64, window: &MusicalWindow) -> f64 {
    let start = window.start;
    let duration = window.duration;
    if !time.is_finite() || !start.is_finite() || !duration.is_finite() || duration < 0.0 {
        return f64::INFINITY;
    }
    let end = start + duration;
    if time < start {
        start - time
    } else if time > end {
        time - end
    } else {
        0.0
    }
}

fn nearest_reliable_window<'a>(profile: Option<&'a MusicalProfile>, time: f64) -> Option<&'a MusicalWindow> {
    let profile = profile?;
    let mut best: Option<(&MusicalWindow, f64)> = None;
    for window in &profile.windows {
        if window.confidence < 0.55 || window.note_count < 12.0 {
            continue;
        }
        let distance = distance_to_window(time, window);
        if distance > 2.0f64.max(window.duration * 1.5) {
            continue;
        }
        let better = match best {
            None => true,
            Some((best_window, best_distance)) => {
                distance < best_distance
                    || (distance == best_distance && window.confidence > best_window.confidence)
            }
        };
        if better {
            best = Some((window, distance));
        }
    }
    best.map(|(window, _)| window)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LocalMusicalEvidence {
    pub score: f64,
    pub harmonic_similarity: f64,
    pub key_compatibility: f64,
    pub melody_similarity: f64,
    pub confidence: f64,
    pub a_window_start: f64,
    pub b_window_start: f64,
    pub a_distance: f64,
    pub b_distance: f64,
    pub risks: Vec<String>,
}

pub fn compare_local_musical_windows(
    first: Option<&MusicalProfile>,
    second: Option<&MusicalProfile>,
    first_time: f64,
    second_time: f64,
) -> Option<LocalMusicalEvidence> {
    let a = nearest_reliable_window(first, first_time)?;
    let b = nearest_reliable_window(second, second_time)?;
    let to_profile = |window: &MusicalWindow| MusicalProfile {
        source: String::new(),
        note_count: window.note_count,
        note_density: 0.0,
        pitch_class_profile: window.pitch_class_profile.clone(),
        key: None,
        interval_profile: window.interval_profile.clone(),
        melody_contour: Vec::new(),
        pitch_range: 0.0,
        confidence: window.confidence,
        windows: Vec::new(),
    };
    let comparison = compare_musical_profiles(&to_profile(a), &to_profile(b));
    Some(LocalMusicalEvidence {
        score: comparison.score,
        harmonic_similarity: comparison.harmonic_similarity,
        key_compatibility: comparison.key_compatibility,
        melody_similarity: comparison.melody_similarity,
        confidence: round(a.confidence.min(b.confidence)),
        a_window_start: round(a.start),
        b_window_start: round(b.start),
        a_distance: round(distance_to_window(first_time, a)),
        b_distance: round(distance_to_window(second_time, b)),
        risks: comparison.risks,
    })
}
