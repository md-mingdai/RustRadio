//! Port of cuefield/planner-contracts.js: overlap ranges per recipe,
//! landing tolerance, listening-floor resolution.

use crate::numeric::{clamp, finite_or_null, round_epsilon};
use crate::types::StructureMap;

pub const LANDING_TOLERANCE_SEC: f64 = 0.05;

pub const CLEAN_BOUNDARY_HANDOFF: (f64, f64) = (0.0, 0.0);
pub const END_OF_TRACK_CROSSFADE: (f64, f64) = (0.1, 3.0);
pub const QUICK_SAFE_FADE: (f64, f64) = (1.2, 2.6);
pub const SAFETY_LONG_BLEND: (f64, f64) = (3.0, 8.0);
pub const FILTERED_PICKUP: (f64, f64) = (2.5, 4.5);
pub const BASS_EQ_HANDOFF: (f64, f64) = (2.5, 4.5);
pub const INTRO_OUTRO_LONG_BLEND: (f64, f64) = (5.0, 9.0);
pub const ECHO_OUT: (f64, f64) = (1.5, 3.5);
pub const SPECTRAL_EMERGENCE: (f64, f64) = (5.0, 7.5);
pub const HARMONIC_DOUBLE_DROP: (f64, f64) = (1.0, 2.5);
pub const TEASE_ROLL_DOUBLE_DROP: (f64, f64) = (0.8, 1.6);
pub const SOURCE_LOOP_ROLL: (f64, f64) = (1.5, 3.5);
pub const HOOK_TEASER: (f64, f64) = (2.0, 4.0);

pub fn overlap_contract_for(recipe: &str) -> (f64, f64) {
    match recipe {
        "clean-boundary-handoff" => CLEAN_BOUNDARY_HANDOFF,
        "end-of-track-crossfade" => END_OF_TRACK_CROSSFADE,
        "quick-safe-fade" => QUICK_SAFE_FADE,
        "safety-long-blend" => SAFETY_LONG_BLEND,
        "filtered-pickup" => FILTERED_PICKUP,
        "bass-eq-handoff" => BASS_EQ_HANDOFF,
        "intro-outro-long-blend" => INTRO_OUTRO_LONG_BLEND,
        "echo-out" => ECHO_OUT,
        "spectral-emergence" => SPECTRAL_EMERGENCE,
        "harmonic-double-drop" => HARMONIC_DOUBLE_DROP,
        "tease-roll-double-drop" => TEASE_ROLL_DOUBLE_DROP,
        "source-loop-roll" => SOURCE_LOOP_ROLL,
        "hook-teaser" => HOOK_TEASER,
        _ => CLEAN_BOUNDARY_HANDOFF,
    }
}

pub fn fallback_listen_floor(duration_sec: f64) -> f64 {
    let duration = duration_sec.max(0.0);
    if duration <= 0.0 {
        return 0.0;
    }
    // round(max(0, min(duration-12, max(24, min(72, duration*0.35)))))
    let preferred = 72.0f64.min(duration * 0.35).max(24.0);
    round_epsilon(preferred.min(duration - 12.0).max(0.0))
}

pub fn resolve_listening_floor(structure_map: Option<&StructureMap>, duration_sec: f64) -> f64 {
    let duration = duration_sec.max(0.0);
    let Some(map) = structure_map else {
        return fallback_listen_floor(duration);
    };
    let protected_until = map.protected_until;
    let confidence = if map.structure_confidence.is_finite() {
        map.structure_confidence
    } else {
        f64::NAN
    };
    let trusted_source = map.structure_source == "lyric+beat" || map.structure_source == "beat-only";
    let trusted = trusted_source
        && confidence >= 0.6
        && protected_until.is_finite()
        && protected_until >= 0.0
        && protected_until <= duration;
    if trusted {
        round_epsilon(protected_until)
    } else {
        fallback_listen_floor(duration)
    }
}

/// 1 inside [min,max]; falls off linearly outside scaled by the range width.
pub fn score_overlap_contract(overlap_sec: f64, contract: (f64, f64)) -> f64 {
    let overlap = overlap_sec;
    let (min, max) = contract;
    if !overlap.is_finite() || !min.is_finite() || !max.is_finite() || min < 0.0 || max < min {
        return 0.0;
    }
    if overlap >= min && overlap <= max {
        return 1.0;
    }
    let distance = if overlap < min { min - overlap } else { overlap - max };
    let scale = (max - min).max(0.5);
    round_epsilon(clamp(1.0 - distance / scale, 0.0, 1.0))
}

pub fn finite(value: f64) -> Option<f64> {
    finite_or_null(value)
}

#[cfg(test)]
mod contract_tests {
    use super::*;

    #[test]
    fn clean_boundary_contract_is_zero() {
        assert_eq!(overlap_contract_for("clean-boundary-handoff"), (0.0, 0.0));
    }

    #[test]
    fn score_overlap_contract_matches_js() {
        let c = (0.0, 0.0);
        assert_eq!(score_overlap_contract(0.0, c), 1.0);
        assert_eq!(score_overlap_contract(0.5, c), 0.0);
        let c2 = (2.0, 3.0);
        assert_eq!(score_overlap_contract(2.5, c2), 1.0);
        // distance 1.0 over scale 1.0 -> 0
        assert_eq!(score_overlap_contract(1.0, c2), 0.0);
    }
}
