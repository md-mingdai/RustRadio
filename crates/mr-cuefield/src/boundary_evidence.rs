//! Port of cuefield/boundary-evidence.js (entire file):
//! `evaluateCadenceBoundary` (cadence-boundary eligibility from multi-source
//! evidence) and `chooseEndCrossfadeDuration` (foreground-safe end-of-track
//! crossfade length). The evidence record mirrors the shape produced by
//! mineradio-bridge.js `normalizeBoundaryEvidence`.

use serde::{Deserialize, Serialize};

use crate::numeric::round_epsilon;

pub const KNOWN_VOCAL_STATES: [&str; 4] = ["ended", "active", "unknown", "inactive"];

pub const BOUNDARY_SOURCE_LABELS: [&str; 6] = [
    "audio-envelope",
    "spectral-change",
    "beat-grid",
    "lyric",
    "section",
    "stem",
];

/// One cadence boundary evidence record (JS: an entry of
/// `opts.boundaryEvidence`). Numeric fields are optional so non-finite input
/// values collapse to `None`, matching the JS `finiteOrNull` compaction.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BoundaryEvidence {
    #[serde(default)]
    pub time: Option<f64>,
    #[serde(default)]
    pub audio_boundary_distance: Option<f64>,
    #[serde(default)]
    pub bar_boundary_distance: Option<f64>,
    #[serde(default)]
    pub level_before_db: Option<f64>,
    #[serde(default)]
    pub level_after_db: Option<f64>,
    #[serde(default)]
    pub level_drop_db: Option<f64>,
    #[serde(default)]
    pub spectral_change: Option<f64>,
    #[serde(default)]
    pub sustain_ratio: Option<f64>,
    #[serde(default)]
    pub silence_after_ms: Option<f64>,
    #[serde(default)]
    pub silence_after_db: Option<f64>,
    #[serde(default)]
    pub confidence: Option<f64>,
    /// One of `KNOWN_VOCAL_STATES`; anything else reads as `unknown`.
    #[serde(default)]
    pub vocal_state: String,
    /// Raw source labels; `evidenceFamilies` maps them through
    /// `source_family` (aliases included).
    #[serde(default)]
    pub sources: Vec<String>,
}

/// Result of `evaluateCadenceBoundary`.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct CadenceBoundaryEvaluation {
    pub eligible: bool,
    pub confidence: f64,
    pub reasons: Vec<String>,
}

/// JS `finiteOrNull` for an already-typed optional number.
fn finite(value: Option<f64>) -> Option<f64> {
    value.filter(|number| number.is_finite())
}

/// Map a raw source label to its evidence family (JS `sourceFamily`).
pub fn source_family(value: &str) -> &'static str {
    match value.trim().to_lowercase().as_str() {
        "lyric" | "lyrics" | "lrc" => "lyric",
        "audio-envelope" | "rms" | "level" => "audio-envelope",
        "spectral-change" | "spectrum" => "spectral-change",
        "beat-grid" | "bar" | "downbeat" => "beat-grid",
        "section" | "structure" => "section",
        "stem" | "vocal-stem" | "accompaniment-stem" => "stem",
        _ => "",
    }
}

/// Unique evidence families for a source label list (JS `evidenceFamilies`).
pub fn evidence_families(sources: &[String]) -> Vec<&'static str> {
    let mut families: Vec<&'static str> = Vec::new();
    for source in sources {
        let family = source_family(source);
        if !family.is_empty() && !families.contains(&family) {
            families.push(family);
        }
    }
    families
}

/// Normalize a vocal state string (JS `normalizedVocalState`): trim, lowercase
/// and fall back to `unknown`.
pub fn normalized_vocal_state(value: &str) -> String {
    let state = value.trim().to_lowercase();
    if KNOWN_VOCAL_STATES.contains(&state.as_str()) {
        state
    } else {
        "unknown".to_string()
    }
}

/// Exact membership check used by the bridge normalizers (JS
/// `normalizeBoundaryEvidence` / `normalizeTailEvidence`, which compare the
/// raw string without trimming or lowercasing).
pub fn exact_known_vocal_state(value: &str) -> String {
    if KNOWN_VOCAL_STATES.contains(&value) {
        value.to_string()
    } else {
        "unknown".to_string()
    }
}

/// Port of evaluateCadenceBoundary. `timed_vocal_section` is the JS
/// `context.timedVocalSection` flag (a vocal window overlaps the boundary).
pub fn evaluate_cadence_boundary(
    evidence: &BoundaryEvidence,
    timed_vocal_section: bool,
) -> CadenceBoundaryEvaluation {
    let mut reasons: Vec<String> = Vec::new();
    let confidence = finite(evidence.confidence);
    let audio_distance = finite(evidence.audio_boundary_distance);
    let bar_distance = finite(evidence.bar_boundary_distance);
    let before = finite(evidence.level_before_db);
    let after = finite(evidence.level_after_db);
    let spectral_change = finite(evidence.spectral_change);
    let silence_after_ms = finite(evidence.silence_after_ms);
    let silence_after_db = finite(evidence.silence_after_db);
    let vocal_state = normalized_vocal_state(&evidence.vocal_state);
    let families = evidence_families(&evidence.sources);
    let support_families: Vec<&str> = families
        .iter()
        .copied()
        .filter(|family| *family != "lyric")
        .collect();
    let has_audio = families
        .iter()
        .any(|family| matches!(*family, "audio-envelope" | "spectral-change" | "stem"));
    let has_bar = families.contains(&"beat-grid");

    if !has_audio || audio_distance.map(|distance| distance > 0.1).unwrap_or(true) {
        reasons.push("audio-boundary-missing".to_string());
    }
    if !has_bar || bar_distance.map(|distance| distance > 0.1).unwrap_or(true) {
        reasons.push("bar-boundary-missing".to_string());
    }
    if support_families.len() < 2 {
        reasons.push("evidence-consensus-missing".to_string());
    }
    if confidence.map(|value| value < 0.72).unwrap_or(true) {
        reasons.push("boundary-confidence-low".to_string());
    }
    if vocal_state == "active" {
        reasons.push("vocal-active".to_string());
    }
    if vocal_state == "unknown" && timed_vocal_section {
        let measured_silence = silence_after_ms.map(|value| value >= 120.0).unwrap_or(false)
            && silence_after_db.map(|value| value <= -45.0).unwrap_or(false);
        if !measured_silence {
            reasons.push("vocal-state-unknown".to_string());
        }
    }

    let level_drop = match (before, after) {
        (Some(before), Some(after)) => Some(before - after),
        _ => None,
    };
    let strong_section_change =
        spectral_change.map(|change| change >= 0.65).unwrap_or(false) && families.contains(&"section");
    if level_drop
        .map(|drop| drop < 3.0 && !strong_section_change)
        .unwrap_or(true)
    {
        reasons.push("post-boundary-energy-continues".to_string());
    }

    let mut unique: Vec<String> = Vec::new();
    for reason in reasons {
        if !unique.contains(&reason) {
            unique.push(reason);
        }
    }
    unique.truncate(8);
    let eligible = unique.is_empty();
    CadenceBoundaryEvaluation {
        eligible,
        confidence: confidence
            .map(|value| round_epsilon(value.max(0.0).min(1.0)))
            .unwrap_or(0.0),
        reasons: unique,
    }
}

/// Options for `chooseEndCrossfadeDuration`.
#[derive(Debug, Clone, Default)]
pub struct EndCrossfadeOptions {
    pub from_available: Option<f64>,
    pub to_duration: Option<f64>,
    pub requested_duration: Option<f64>,
    pub from_vocal_state: String,
    pub to_vocal_state: String,
}

/// Port of chooseEndCrossfadeDuration: longer crossfade only when both sides
/// are vocally inactive, clamped by available source/target material.
pub fn choose_end_crossfade_duration(options: &EndCrossfadeOptions) -> f64 {
    let from_available = finite(options.from_available).unwrap_or(0.0).max(0.0);
    let to_duration = finite(options.to_duration).unwrap_or(0.0).max(0.0);
    let from_vocal_state = normalized_vocal_state(&options.from_vocal_state);
    let to_vocal_state = normalized_vocal_state(&options.to_vocal_state);
    let foreground_safe = from_vocal_state == "inactive" && to_vocal_state == "inactive";
    let requested = finite(options.requested_duration);
    let target = if foreground_safe {
        0.8f64.max(3.0f64.min(requested.unwrap_or(2.0)))
    } else {
        0.8f64.max(1.6f64.min(requested.unwrap_or(0.8)))
    };
    round_epsilon(target.min(from_available).min(to_duration))
}

#[cfg(test)]
mod boundary_evidence_tests {
    use super::*;

    #[test]
    fn cadence_boundary_requires_consensus() {
        let evidence = BoundaryEvidence {
            time: Some(40.0),
            audio_boundary_distance: Some(0.02),
            bar_boundary_distance: Some(0.03),
            level_before_db: Some(-10.0),
            level_after_db: Some(-50.0),
            confidence: Some(0.9),
            vocal_state: "ended".to_string(),
            sources: vec![
                "audio-envelope".to_string(),
                "beat-grid".to_string(),
                "section".to_string(),
            ],
            ..Default::default()
        };
        let result = evaluate_cadence_boundary(&evidence, false);
        assert!(result.eligible);
        assert!(result.reasons.is_empty());
        assert_eq!(result.confidence, 0.9);
        // lyric sources do not count toward consensus
        let weak = BoundaryEvidence {
            sources: vec!["audio-envelope".to_string(), "lyric".to_string()],
            ..evidence
        };
        let weak_result = evaluate_cadence_boundary(&weak, false);
        assert!(!weak_result.eligible);
        assert!(weak_result.reasons.contains(&"evidence-consensus-missing".to_string()));
        assert!(weak_result.reasons.contains(&"bar-boundary-missing".to_string()));
    }

    #[test]
    fn end_crossfade_duration_prefers_foreground_safe() {
        let safe = choose_end_crossfade_duration(&EndCrossfadeOptions {
            from_available: Some(20.0),
            to_duration: Some(30.0),
            requested_duration: Some(2.5),
            from_vocal_state: "inactive".to_string(),
            to_vocal_state: "inactive".to_string(),
        });
        assert_eq!(safe, 2.5);
        let cautious = choose_end_crossfade_duration(&EndCrossfadeOptions {
            from_available: Some(20.0),
            to_duration: Some(30.0),
            requested_duration: Some(2.5),
            from_vocal_state: "active".to_string(),
            to_vocal_state: "inactive".to_string(),
        });
        assert_eq!(cautious, 1.6);
        let clamped = choose_end_crossfade_duration(&EndCrossfadeOptions {
            from_available: Some(1.0),
            to_duration: Some(0.5),
            requested_duration: None,
            from_vocal_state: String::new(),
            to_vocal_state: String::new(),
        });
        assert_eq!(clamped, 0.5);
    }
}
