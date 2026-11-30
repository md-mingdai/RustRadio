//! Port of cuefield/transition-window-planner.js: exit x entry x recipe
//! enumeration, rejection reasons, rankWindow weights (0.34 section / 0.2
//! recipe / 0.16 avgConfidence / 0.12 overlapFit / 0.18 continuity −
//! latePenalty − routePenalty + musicalAdj), terminal rescue classes
//! (A/B/C), cadence fallback, MINIMUM_TERMINAL_OVERLAP 2.2.

use crate::boundary_evidence::{
    choose_end_crossfade_duration, evaluate_cadence_boundary, BoundaryEvidence, EndCrossfadeOptions,
};
use crate::contracts::{score_overlap_contract, LANDING_TOLERANCE_SEC};
use crate::numeric::{ceil_millisecond, clamp01, floor_millisecond, round};
use crate::recipe_planner::{plan_recipe_candidates, RecipeCandidate, RecipePlanOptions};
use crate::section_candidates::{score_candidate_pair, score_exit, score_late_exit, ScoredPair};
use crate::types::{
    Candidate, CueProfile, Evaluation, Metrics, RoutePolicy, StructureMap, TimelineAction,
    TrackMeta, Window,
};

pub const MINIMUM_TERMINAL_OVERLAP: f64 = 2.2;

/// Blank candidate for synthesizing structural placeholders.
pub trait DefaultCandidate {
    fn default_candidate() -> Self;
}
impl DefaultCandidate for Candidate {
    fn default_candidate() -> Self {
        Candidate {
            kind: String::new(),
            role: String::new(),
            source: String::new(),
            time: f64::NAN,
            confidence: 0.0,
            text: String::new(),
            resolves_to: None,
            energy_before: 0.0,
            energy_after: 0.0,
            vocal_density: 0.0,
            low_density: 0.0,
            beat_stability: 0.0,
            play_from: 0.0,
            landing_at: f64::NAN,
            landing_type: String::new(),
            evidence: None,
            exit_ratio: 0.0,
            late_penalty: 0.0,
            repeats: 0,
        }
    }
}

pub fn clamp(value: f64) -> f64 {
    clamp01(value)
}

// Neutral policy: absent, NaN, and negative values mean no penalty.
pub fn normalize_penalty(value: f64) -> f64 {
    if value == f64::INFINITY {
        return 1.0;
    }
    if !value.is_finite() || value <= 0.0 {
        return 0.0;
    }
    value.min(1.0)
}

pub fn normalize_recent_recipes(value: &[String]) -> Vec<String> {
    value
        .iter()
        .map(|recipe| recipe.trim().chars().take(80).collect::<String>())
        .filter(|recipe| !recipe.is_empty())
        .collect::<Vec<String>>()
        .into_iter()
        .rev()
        .take(2)
        .rev()
        .collect()
}

pub fn landing_kind(entry: &Candidate) -> String {
    let explicit = entry.landing_type.to_lowercase();
    if !explicit.is_empty() {
        return explicit;
    }
    let kind = if entry.kind.is_empty() { "start" } else { entry.kind.as_str() };
    match kind {
        "pre-hook" | "hook" | "chorus" => "hook".to_string(),
        "low-density-start" => "start".to_string(),
        "intro" | "drop" | "start" => kind.to_string(),
        _ => {
            if entry.source == "fallback" {
                "start".to_string()
            } else {
                kind.to_string()
            }
        }
    }
}

pub fn normalize_entry(candidate: &Candidate) -> Candidate {
    let landing_type = landing_kind(candidate);
    let landing_at = if candidate.landing_at.is_finite() {
        candidate.landing_at
    } else if let Some(resolves_to) = &candidate.resolves_to {
        resolves_to.time
    } else {
        candidate.time
    };
    // JS: toNumber(candidate.playFrom, toNumber(candidate.time, landingAt)).
    // playFrom 0 is a real value (source-zero entries), so an absent
    // playFrom (0.0) falls back to time whenever time is finite.
    let play_from = if candidate.play_from != 0.0 {
        candidate.play_from
    } else if candidate.time.is_finite() {
        candidate.time
    } else {
        landing_at
    };
    Candidate {
        time: if candidate.time.is_finite() { candidate.time } else { landing_at },
        play_from,
        landing_at,
        landing_type,
        ..candidate.clone()
    }
}

pub fn credible_hook_evidence(candidate: &Candidate) -> bool {
    let evidence = candidate.evidence.clone().unwrap_or_default();
    evidence.repeated_line_count >= 2.0
        && evidence.repeated_block_count >= 2.0
        && evidence.sustained_energy
}

pub fn landing_time(candidate: &Candidate) -> Option<f64> {
    [
        Some(candidate.landing_at),
        candidate.resolves_to.as_ref().map(|r| r.time),
        Some(candidate.time),
    ]
    .into_iter()
    .find_map(|value| value.filter(|v| v.is_finite()))
}

pub fn same_landing(first: &Candidate, second: &Candidate) -> bool {
    match (landing_time(first), landing_time(second)) {
        (Some(a), Some(b)) => (a - b).abs() < 1.5,
        _ => false,
    }
}

pub fn trusted_structure_hook_entries(structure: &StructureMap) -> Vec<Candidate> {
    if structure.structure_source != "lyric+beat" {
        return Vec::new();
    }
    let sections: Vec<&Candidate> = structure
        .sections
        .iter()
        .filter(|section| {
            let kind = section.kind.to_lowercase();
            (kind == "hook" || kind == "chorus")
                && section.confidence >= 0.65
                && credible_hook_evidence(section)
        })
        .collect();
    let entries: Vec<&Candidate> = structure
        .entry_candidates
        .iter()
        .filter(|candidate| candidate.role == "entry")
        .collect();
    let direct_hooks: Vec<&Candidate> = entries
        .iter()
        .filter(|candidate| {
            let kind = candidate.kind.to_lowercase();
            (kind == "hook" || kind == "chorus")
                && landing_kind(candidate) == "hook"
                && candidate.confidence >= 0.65
                && credible_hook_evidence(candidate)
                && sections.iter().any(|section| same_landing(candidate, section))
        })
        .copied()
        .collect();
    let pre_hooks: Vec<&Candidate> = entries
        .iter()
        .filter(|candidate| {
            candidate.kind.to_lowercase() == "pre-hook"
                && landing_kind(candidate) == "hook"
                && candidate.confidence >= 0.65
                && candidate
                    .resolves_to
                    .as_ref()
                    .map(|r| r.kind.to_lowercase() == "hook" || r.kind.to_lowercase() == "chorus")
                    .unwrap_or(false)
                && direct_hooks.iter().any(|hook| {
                    let resolves_time = candidate.resolves_to.as_ref().map(|r| r.time);
                    let resolves_matches = resolves_time
                        .map(|time| {
                            let fake = Candidate {
                                landing_at: time,
                                time,
                                ..DefaultCandidate::default_candidate()
                            };
                            same_landing(&fake, hook)
                        })
                        .unwrap_or(false);
                    resolves_matches && same_landing(candidate, hook)
                })
        })
        .copied()
        .collect();
    let mut out: Vec<Candidate> = Vec::new();
    for hook in direct_hooks {
        out.push(hook.clone());
    }
    for hook in pre_hooks {
        out.push(hook.clone());
    }
    out
}

pub fn natural_landing(candidate: &Candidate) -> bool {
    if candidate.role != "entry" || candidate.source.to_lowercase() == "lyric" {
        return false;
    }
    let kind = candidate.kind.to_lowercase();
    if ["hook", "chorus", "pre-hook", "pre-section"].contains(&kind.as_str()) {
        return false;
    }
    ["start", "intro", "drop"].contains(&landing_kind(candidate).as_str())
}

pub fn source_landings(analysis: &TrackAnalysis) -> Vec<Candidate> {
    let structure = &analysis.structure_map;
    let structure_entries: Vec<Candidate> = structure
        .entry_candidates
        .iter()
        .filter(|candidate| natural_landing(candidate))
        .cloned()
        .collect();
    let supplemental_entries: Vec<Candidate> = analysis
        .candidates
        .iter()
        .filter(|candidate| natural_landing(candidate))
        .cloned()
        .collect();
    let mut out = structure_entries;
    out.extend(trusted_structure_hook_entries(structure));
    out.extend(supplemental_entries);
    out
}

pub fn landing_options(analysis: &TrackAnalysis) -> Vec<Candidate> {
    let mut candidates: Vec<Candidate> = source_landings(analysis)
        .into_iter()
        .map(|candidate| normalize_entry(&candidate))
        .collect();
    candidates.sort_by(|a, b| {
        b.confidence.partial_cmp(&a.confidence).unwrap_or(std::cmp::Ordering::Equal)
            .then(a.time.partial_cmp(&b.time).unwrap_or(std::cmp::Ordering::Equal))
    });
    let mut unique: Vec<Candidate> = Vec::new();
    for candidate in candidates {
        let duplicate = unique.iter().any(|item| {
            item.landing_type == candidate.landing_type && (item.landing_at - candidate.landing_at).abs() < 1.5
        });
        if !duplicate {
            unique.push(candidate);
        }
    }
    unique.into_iter().take(6).collect()
}

pub fn exit_source_candidates(analysis: &TrackAnalysis) -> Vec<Candidate> {
    let structure = &analysis.structure_map;
    let source: Vec<Candidate> = if !structure.exit_candidates.is_empty() {
        structure.exit_candidates.clone()
    } else {
        analysis
            .candidates
            .iter()
            .filter(|candidate| candidate.role == "exit")
            .cloned()
            .collect()
    };
    source.into_iter().filter(|c| c.role == "exit").collect()
}

pub fn source_exits(analysis: &TrackAnalysis, protected_until: f64) -> Vec<Candidate> {
    exit_source_candidates(analysis)
        .into_iter()
        .filter(|candidate| candidate.time >= protected_until)
        .collect()
}

pub fn score_window_exit(candidate: &Candidate) -> f64 {
    let mut score = clamp(candidate.confidence);
    if candidate.kind == "release" {
        score += 0.18;
    }
    if candidate.energy_after < candidate.energy_before {
        score += 0.08;
    }
    clamp(score - normalize_penalty(candidate.late_penalty))
}

pub fn active_vocal_window<'a>(windows: &'a [Window], time: f64) -> Option<&'a Window> {
    windows.iter().find(|window| {
        window.start + LANDING_TOLERANCE_SEC < time && window.end > time
    })
}

pub fn complete_clean_exit(candidate: &Candidate, vocal_windows: &[Window], duration: f64) -> Candidate {
    let time = candidate.time;
    let Some(active) = active_vocal_window(vocal_windows, time) else {
        return candidate.clone();
    };
    let completed_at = round(active.end);
    Candidate {
        kind: "vocal-end-boundary".to_string(),
        time: completed_at,
        exit_ratio: if duration > 0.0 { round(completed_at / duration) } else { 0.0 },
        ..candidate.clone()
    }
}

pub fn restore_clean_entry(candidate: &Candidate, vocal_windows: &[Window]) -> Candidate {
    let play_from = if candidate.play_from != 0.0 {
        candidate.play_from
    } else {
        candidate.time
    };
    match active_vocal_window(vocal_windows, play_from) {
        Some(active) => Candidate {
            play_from: round(active.start),
            ..candidate.clone()
        },
        None => candidate.clone(),
    }
}

pub fn exits_for_policy(exits: &[Candidate], duration: f64, policy: &RoutePolicy) -> Vec<Candidate> {
    let range = &policy.preferred_exit_range;
    if range.len() < 2 || !range[0].is_finite() || !range[1].is_finite() {
        return exits.to_vec();
    }
    let (min_ratio, max_ratio) = (range[0], range[1]);
    let in_range: Vec<Candidate> = exits
        .iter()
        .filter(|candidate| {
            let ratio = candidate.time / duration.max(1.0);
            ratio >= min_ratio && ratio <= max_ratio
        })
        .cloned()
        .collect();
    if !in_range.is_empty() || policy.route == "structure-mix" {
        return if in_range.is_empty() { exits.to_vec() } else { in_range };
    }
    Vec::new()
}

pub fn exit_options(analysis: &TrackAnalysis, protected_until: f64, policy: &RoutePolicy) -> Vec<Candidate> {
    let duration = analysis.cue_profile.duration;
    let vocal_windows = &analysis.structure_map.vocal_windows;
    let exits = exits_for_policy(&source_exits(analysis, protected_until), duration, policy);
    let completed: Vec<Candidate> = if policy.route == "clean-boundary-handoff" {
        exits
            .iter()
            .map(|candidate| complete_clean_exit(candidate, vocal_windows, duration))
            .collect()
    } else {
        exits
    };
    let mut sorted = completed;
    sorted.sort_by(|a, b| {
        score_window_exit(b)
            .partial_cmp(&score_window_exit(a))
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.time.partial_cmp(&b.time).unwrap_or(std::cmp::Ordering::Equal))
    });
    sorted.into_iter().take(8).collect()
}

pub fn trusted_grid(from: &CueProfile, to: &CueProfile, beat_grid_trusted: Option<bool>) -> bool {
    if let Some(trusted) = beat_grid_trusted {
        return trusted;
    }
    from.grid_step > 0.0
        && to.grid_step > 0.0
        && from.downbeats.len() >= 4
        && to.downbeats.len() >= 4
}

pub fn nearby_bar(profile: &CueProfile, time: f64) -> crate::types::Bar {
    profile
        .bars
        .iter()
        .min_by(|a, b| {
            (a.start - time).abs().partial_cmp(&(b.start - time).abs()).unwrap_or(std::cmp::Ordering::Equal)
        })
        .cloned()
        .unwrap_or(crate::types::Bar {
            index: 0,
            start: 0.0,
            end: 0.0,
            energy: 0.0,
            low_density: 0.0,
            body_density: 0.0,
            snap_density: 0.0,
            beat_stability: 0.0,
        })
}

pub fn groove_continuity(
    from: &CueProfile,
    to: &CueProfile,
    exit: &Candidate,
    entry: &Candidate,
    beat_grid_trusted: Option<bool>,
) -> f64 {
    if !trusted_grid(from, to, beat_grid_trusted) {
        return 0.35;
    }
    let a = nearby_bar(from, exit.time);
    let b = nearby_bar(to, entry.landing_at);
    let differences = [
        (a.beat_stability - b.beat_stability).abs(),
        (a.snap_density - b.snap_density).abs(),
        (a.body_density - b.body_density).abs(),
    ];
    round(clamp(1.0 - differences.iter().sum::<f64>() / differences.len() as f64))
}

pub fn recipe_section_entry(entry: &Candidate) -> Candidate {
    Candidate {
        time: entry.landing_at,
        resolves_to: if landing_kind(entry) == "hook" && entry.play_from < entry.landing_at {
            Some(crate::types::ResolveTo {
                kind: "hook".to_string(),
                time: entry.landing_at,
            })
        } else {
            entry.resolves_to.clone()
        },
        ..entry.clone()
    }
}

pub fn is_anchored_landing(landing_kind_value: &str) -> bool {
    ["hook", "intro", "drop"].contains(&landing_kind_value)
}

pub fn transition_start_offset(
    window_transition_start: Option<f64>,
    audible_start: Option<f64>,
) -> Option<f64> {
    match window_transition_start {
        Some(explicit) if explicit.is_finite() => Some(explicit),
        _ => audible_start,
    }
}

pub struct RejectionInput<'a> {
    pub protected_until: f64,
    pub source_duration: f64,
    pub exit: &'a Candidate,
    pub entry: &'a Candidate,
    pub recipe_candidate: &'a RecipeCandidate,
    pub relative_tempo_delta: f64,
    pub vocal_windows: &'a [Window],
    pub incoming_vocal_windows: &'a [Window],
    pub musical_evidence_score: Option<f64>,
    pub local_musical_evidence: Option<&'a crate::musical_profile::LocalMusicalEvidence>,
}

/// Port of rejectionReasons.
pub fn rejection_reasons(input: &RejectionInput) -> Vec<String> {
    let mut reasons = Vec::new();
    let window = &input.recipe_candidate.window;
    let mix_start = input.exit.time
        + transition_start_offset(window.transition_start, window.audible_start).unwrap_or(0.0);
    let handoff_at = input.exit.time + window.handoff_offset.unwrap_or(0.0);
    let clean_tail = window.a_only_tail_duration.filter(|v| v.is_finite());
    let outgoing_audible_end =
        if input.recipe_candidate.recipe == "clean-boundary-handoff" && clean_tail.is_some() {
            mix_start + clean_tail.unwrap()
        } else {
            handoff_at
        };
    let anchored = is_anchored_landing(&landing_kind(input.entry));
    if mix_start < input.protected_until {
        reasons.push("mix start precedes protected section".to_string());
    }
    if input
        .vocal_windows
        .iter()
        .any(|vocal| vocal.end > mix_start && vocal.start < outgoing_audible_end)
    {
        reasons.push("outgoing vocal phrase incomplete".to_string());
    }
    if input.recipe_candidate.recipe == "clean-boundary-handoff" {
        let entry_start = if input.entry.play_from != 0.0 {
            input.entry.play_from
        } else {
            input.entry.time
        };
        if input.incoming_vocal_windows.iter().any(|vocal| {
            vocal.start + LANDING_TOLERANCE_SEC < entry_start && vocal.end > entry_start
        }) {
            reasons.push("incoming vocal phrase already active".to_string());
        }
    }
    if let Some(score) = input.musical_evidence_score {
        if score < 0.45 {
            let exit_kind = input.exit.kind.to_lowercase();
            if !["release", "outro", "natural-tail"].contains(&exit_kind.as_str()) {
                reasons.push("musical mismatch needs release exit".to_string());
            } else if input.exit.time / input.source_duration.max(1.0) < 0.72 {
                reasons.push("musical mismatch needs late release".to_string());
            } else if window.audible_overlap > 3.5 {
                reasons.push("musical mismatch needs short overlap".to_string());
            }
        }
    }
    if let Some(local) = input.local_musical_evidence {
        let clash = local.confidence >= 0.55 && (local.score < 0.42 || local.harmonic_similarity < 0.4);
        if clash {
            if input.recipe_candidate.recipe == "harmonic-double-drop" {
                reasons.push("local musical clash forbids harmonic double drop".to_string());
            } else if window.audible_overlap > 3.5 {
                reasons.push("local musical clash needs short overlap".to_string());
            }
        }
    }
    if anchored && window.runway_available == false {
        reasons.push("landing has no runway".to_string());
    }
    if anchored && !window.landing_error.is_finite() {
        reasons.push("landing diagnostic unavailable".to_string());
    } else if anchored && window.landing_error.abs() > LANDING_TOLERANCE_SEC {
        reasons.push("landing error exceeds .05".to_string());
    }
    if landing_kind(input.entry) == "hook"
        && input.entry.play_from == input.entry.landing_at
        && input.relative_tempo_delta > 0.15
    {
        reasons.push("direct hook has no compatible runway".to_string());
    }
    if input.exit.time + window.handoff_offset.unwrap_or(0.0) > input.source_duration + 0.000_001 {
        reasons.push("handoff exceeds source duration".to_string());
    }
    if input.recipe_candidate.timeline.is_empty() {
        reasons.push("missing executable timeline".to_string());
    }
    reasons
}

pub fn range_distance_penalty(exit_ratio: f64, policy: &RoutePolicy) -> f64 {
    let range = &policy.preferred_exit_range;
    if range.len() < 2 {
        return 0.0;
    }
    let (min_ratio, max_ratio) = (range[0], range[1]);
    if !min_ratio.is_finite() || !max_ratio.is_finite() || min_ratio > max_ratio {
        return 0.0;
    }
    let distance = if exit_ratio < min_ratio {
        min_ratio - exit_ratio
    } else if exit_ratio > max_ratio {
        exit_ratio - max_ratio
    } else {
        0.0
    };
    clamp(distance / (max_ratio - min_ratio).max(0.04))
}

pub fn entry_policy_penalty(entry: &Candidate, policy: &RoutePolicy) -> f64 {
    if policy.route != "late-contrast-rise" {
        return 0.0;
    }
    if landing_kind(entry) == "hook" && entry.kind.to_lowercase() != "pre-hook" {
        0.18
    } else {
        0.0
    }
}

pub fn recipe_candidate_allowed_by_route(candidate: &RecipeCandidate, policy: &RoutePolicy) -> bool {
    if candidate.eligible == false {
        return false;
    }
    let route = policy.route.as_str();
    let overlap = candidate.window.audible_overlap;
    match route {
        "clean-boundary-handoff" => candidate.recipe == "clean-boundary-handoff",
        "late-contrast-rise" => {
            ["filtered-pickup", "echo-out", "quick-safe-fade", "safety-long-blend"]
                .contains(&candidate.recipe.as_str())
                && overlap <= 3.5
        }
        "late-contrast-release" => overlap <= 6.0,
        _ => true,
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct RankedWindow {
    pub exit: Candidate,
    pub entry: Candidate,
    pub section_choice: Option<SectionChoiceSummary>,
    pub recipe_candidate: RecipeCandidateSummary,
    pub timeline: Vec<TimelineAction>,
    pub mix_start: f64,
    pub handoff_at: f64,
    pub audible_overlap: f64,
    pub pre_roll_duration: f64,
    pub exit_ratio: f64,
    pub energy_continuity: f64,
    pub groove_continuity: f64,
    pub tempo_compatibility: f64,
    pub overlap_fit: f64,
    pub local_musical_evidence: Option<crate::musical_profile::LocalMusicalEvidence>,
    pub score: f64,
    pub rejection_reasons: Vec<String>,
    pub route_fallback_used: bool,
    pub policy: Option<RoutePolicy>,
    pub evaluation: Option<Evaluation>,
    pub cadence_fallback: Option<CadenceFallback>,
    pub rescue_class: String,
    pub rescue_reason: String,
    pub effective_source_end: f64,
    pub technical_failure: bool,
    pub error_code: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SectionChoiceSummary {
    pub exit: Candidate,
    pub entry: Candidate,
    pub recipe: String,
    pub score: f64,
    pub evaluation: Option<Evaluation>,
    pub base_score: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct RecipeCandidateSummary {
    pub recipe: String,
    pub score: f64,
    pub variant: Option<String>,
    pub rescue_class: Option<String>,
    pub rescue_reason: Option<String>,
    pub timeline: Vec<TimelineAction>,
    pub window_overlap: f64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct CadenceFallback {
    pub mode: String,
    pub confidence: f64,
    pub reasons: Vec<String>,
    pub crossfade_duration: f64,
    pub audible_end: Option<f64>,
    pub container_end: f64,
    pub b_source_at: f64,
    /// JS `bPreRollDuration`; only the end-of-track mode sets it.
    pub b_pre_roll_duration: Option<f64>,
}

/// One rejected cadence exit in the fallback diagnostics (JS
/// `cadenceRejected` entries: `{ time, reasons }`).
#[derive(Debug, Clone, Default, Serialize)]
pub struct CadenceRejection {
    pub time: f64,
    pub reasons: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Diagnostics {
    pub protected_until: f64,
    pub source_exit_count: usize,
    pub source_landing_count: usize,
    pub considered_exit_count: usize,
    pub considered_landing_count: usize,
    pub recipe_candidates_considered: usize,
    pub musical_evidence: bool,
    pub musical_compatibility: Option<f64>,
    pub overlap_evidence: bool,
    pub overlap_evidence_reasons: Vec<String>,
    /// Cadence exits that failed `evaluateCadenceBoundary` (JS
    /// `diagnostics.cadenceRejected`).
    pub cadence_rejected: Vec<CadenceRejection>,
    /// Mode of the selected cadence fallback (JS
    /// `diagnostics.cadenceFallbackMode`).
    pub cadence_fallback_mode: Option<String>,
}

/// Tail evidence for the cadence / end-of-track fallbacks (JS
/// `opts.tailEvidence`, produced by mineradio-bridge.js
/// `buildLiveTailEvidence` from cached edge evidence and normalized by
/// `normalizeTailEvidence`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TailEvidence {
    pub audible_end: Option<f64>,
    pub container_end: Option<f64>,
    pub to_audible_start: Option<f64>,
    pub requested_duration: Option<f64>,
    pub from_vocal_state: String,
    pub to_vocal_state: String,
    pub confidence: Option<f64>,
}

pub struct WindowPlan {
    pub chosen: RankedWindow,
    pub candidates: Vec<RankedWindow>,
    pub rejected: Vec<RankedWindow>,
    pub diagnostics: Diagnostics,
    pub policy: RoutePolicy,
}

pub struct RankInput<'a> {
    pub exit: &'a Candidate,
    pub entry: &'a Candidate,
    pub section_choice: &'a ScoredPair,
    pub recipe_candidate: &'a RecipeCandidate,
    pub beat_grid_trusted: Option<bool>,
    pub from_profile: &'a CueProfile,
    pub to_profile: &'a CueProfile,
    pub policy: &'a RoutePolicy,
    pub energy_score: f64,
    pub bpm_score: f64,
    pub bass_score: f64,
    pub musical_evidence: Option<&'a crate::musical_profile::MusicalComparison>,
    pub local_musical_evidence: Option<&'a crate::musical_profile::LocalMusicalEvidence>,
}

/// Port of rankWindow with the exact weights.
pub fn rank_window(input: &RankInput) -> RankedWindow {
    let energy_continuity = clamp(input.energy_score);
    let tempo_compatibility = clamp(input.bpm_score);
    let groove = groove_continuity(
        input.from_profile,
        input.to_profile,
        input.exit,
        input.entry,
        input.beat_grid_trusted,
    );
    let continuity = clamp((energy_continuity + groove + tempo_compatibility + clamp(input.bass_score)) / 4.0);
    let supplied_exit_ratio = clamp(input.exit.exit_ratio);
    let exit_ratio = if supplied_exit_ratio != 0.0 {
        supplied_exit_ratio
    } else {
        clamp(input.exit.time / input.from_profile.duration.max(1.0))
    };
    let late_penalty = normalize_penalty(input.exit.late_penalty).max(if input.policy.route == "structure-mix" && exit_ratio > 0.78 {
        0.45
    } else {
        0.0
    });
    let route_penalty = range_distance_penalty(exit_ratio, input.policy) + entry_policy_penalty(input.entry, input.policy);
    let musical_adjustment = input
        .musical_evidence
        .map(|evidence| (evidence.score - 0.5) * 0.12)
        .unwrap_or(0.0);
    let local_musical_adjustment = input
        .local_musical_evidence
        .map(|evidence| ((evidence.score - 0.5) * 0.16).clamp(-0.08, 0.08))
        .unwrap_or(0.0);
    let raw_recipe_selection_score = input.recipe_candidate.selection_score;
    let recipe_selection_score = raw_recipe_selection_score.clamp(
        0.0,
        if input.recipe_candidate.recipe == "tease-roll-double-drop" { 1.7 } else { 1.0 },
    );
    let overlap_fit = score_overlap_contract(
        input.recipe_candidate.window.audible_overlap,
        input.recipe_candidate.window.overlap_contract,
    );
    let score = clamp(
        clamp(input.section_choice.score) * 0.34
            + recipe_selection_score * 0.2
            + ((clamp(input.exit.confidence) + clamp(input.entry.confidence)) / 2.0) * 0.16
            + overlap_fit * 0.12
            + continuity * 0.18
            - late_penalty
            - route_penalty
            + musical_adjustment
            + local_musical_adjustment,
    );
    let transition_offset =
        transition_start_offset(input.recipe_candidate.window.transition_start, input.recipe_candidate.window.audible_start)
            .unwrap_or(0.0);
    RankedWindow {
        exit: input.exit.clone(),
        entry: input.entry.clone(),
        section_choice: Some(SectionChoiceSummary {
            exit: input.section_choice.exit.clone(),
            entry: input.section_choice.entry.clone(),
            recipe: input.section_choice.recipe.clone(),
            score: input.section_choice.score,
            evaluation: Some(input.section_choice.evaluation.clone()),
            base_score: input.section_choice.base_score,
        }),
        recipe_candidate: RecipeCandidateSummary {
            recipe: input.recipe_candidate.recipe.clone(),
            score: input.recipe_candidate.score,
            variant: input.recipe_candidate.variant.clone(),
            rescue_class: None,
            rescue_reason: None,
            timeline: input.recipe_candidate.timeline.clone(),
            window_overlap: input.recipe_candidate.window.audible_overlap,
        },
        timeline: input.recipe_candidate.timeline.clone(),
        mix_start: round(input.exit.time + transition_offset),
        handoff_at: round(input.exit.time + input.recipe_candidate.window.handoff_offset.unwrap_or(0.0)),
        audible_overlap: input.recipe_candidate.window.audible_overlap,
        pre_roll_duration: input.recipe_candidate.window.pre_roll_duration,
        exit_ratio: round(clamp(exit_ratio)),
        energy_continuity: round(energy_continuity),
        groove_continuity: groove,
        tempo_compatibility: round(tempo_compatibility),
        overlap_fit: round(overlap_fit),
        local_musical_evidence: input.local_musical_evidence.cloned(),
        score: round(score),
        rejection_reasons: Vec::new(),
        route_fallback_used: false,
        policy: None,
        evaluation: None,
        cadence_fallback: None,
        rescue_class: String::new(),
        rescue_reason: String::new(),
        effective_source_end: f64::NAN,
        technical_failure: false,
        error_code: String::new(),
    }
}

// ---- terminal rescue ----

pub fn effective_source_end(profile: &CueProfile) -> f64 {
    let duration = profile.duration.max(0.0);
    let mut energy: Vec<&Window> = profile
        .windows
        .energy
        .iter()
        .filter(|window| window.end > window.start && window.value.is_finite())
        .collect();
    energy.sort_by(|a, b| a.start.partial_cmp(&b.start).unwrap_or(std::cmp::Ordering::Equal));
    if energy.is_empty() || energy.last().unwrap().end < duration - 0.25 {
        return duration;
    }
    let mut last_audible_index = energy.len() as i64 - 1;
    while last_audible_index >= 0 && energy[last_audible_index as usize].value <= 0.001 {
        last_audible_index -= 1;
    }
    if last_audible_index < 0 || last_audible_index as usize == energy.len() - 1 {
        return duration;
    }
    let trailing_start = energy[(last_audible_index + 1) as usize].start;
    if duration - trailing_start >= MINIMUM_TERMINAL_OVERLAP {
        floor_millisecond(trailing_start)
    } else {
        duration
    }
}

pub fn terminal_start_after_vocal(windows: &[Window], requested: f64, duration: f64) -> f64 {
    let mut candidate = requested;
    let mut sorted: Vec<&Window> = windows.iter().collect();
    sorted.sort_by(|a, b| a.start.partial_cmp(&b.start).unwrap_or(std::cmp::Ordering::Equal));
    for window in sorted {
        let start = window.start;
        let end = window.end;
        if start.is_finite() && end.is_finite() && end > candidate && start < candidate + 0.6 {
            candidate = end + 0.12;
        }
    }
    if duration - candidate >= MINIMUM_TERMINAL_OVERLAP {
        ceil_millisecond(candidate)
    } else {
        ceil_millisecond(requested)
    }
}

pub fn terminal_rescue_mode(windows: &[Window], mix_start: f64, overlap_duration: f64, policy: &RoutePolicy) -> (char, &'static str, &'static str) {
    let vocal_conflict = windows.iter().any(|window| {
        window.end > mix_start + 0.05 && window.start < mix_start + overlap_duration
    });
    if vocal_conflict {
        return ('A', "vocal-release", "outgoing-vocal-conflict");
    }
    let energy_contrast_reasons = [
        "snap-rise",
        "snap-release",
        "energy-tempo-rise",
        "energy-tempo-release",
        "style-bridge-mismatch",
    ];
    if policy.reasons.iter().any(|reason| energy_contrast_reasons.contains(&reason.as_str())) {
        return ('B', "staged-energy-bridge", "energy-contrast");
    }
    ('C', "limited-window-crossfade", "limited-transition-window")
}

pub fn terminal_rescue_timeline(
    rescue_class: char,
    b_start: f64,
    landing_offset: f64,
    overlap_duration: f64,
    a_fade_at: f64,
) -> (Vec<TimelineAction>, f64, f64, f64) {
    let handoff = TimelineAction::new(overlap_duration, "B", "handoff");
    let play = play_action(0.0, b_start);
    if rescue_class == 'A' {
        let b_rise_at = 0.0;
        let b_rise_duration = (0.8f64.max(landing_offset) * 1000.0).round();
        let a_fade_duration = b_rise_duration;
        let timeline = vec![
            play,
            volume_action(a_fade_at, "A", 0.0, a_fade_duration, "equal-power-out"),
            volume_action(b_rise_at, "B", 1.0, b_rise_duration, "equal-power-in"),
            handoff,
        ];
        return (timeline, a_fade_duration, b_rise_at, b_rise_duration);
    }
    if rescue_class == 'B' {
        let a_fade_duration = (overlap_duration * 1000.0).round();
        let b_rise_at = round(0.35f64.min(landing_offset * 0.14));
        let b_rise_duration = (0.8f64.max(landing_offset - b_rise_at) * 1000.0).round();
        let stage_at = round(0.35f64.min(landing_offset * 0.16));
        let final_at = round((stage_at + 0.9).max(overlap_duration * 0.5));
        let stage_duration = (0.2f64.max(final_at - stage_at) * 1000.0).round();
        let final_duration = (0.2f64.max(overlap_duration - final_at) * 1000.0).round();
        let timeline = vec![
            play,
            bass_action(0.0, "B", 0.25, 0.0),
            filter_action(0.0, "B", "highpass", 900.0, 0.0),
            bass_action(0.0, "A", 0.82, (overlap_duration * 1000.0).round()),
            volume_action(a_fade_at, "A", 0.0, a_fade_duration, "equal-power-out"),
            volume_action(b_rise_at, "B", 1.0, b_rise_duration, "equal-power-in"),
            filter_action(stage_at, "B", "highpass", 450.0, stage_duration),
            bass_action(stage_at, "B", 0.55, stage_duration),
            filter_action(final_at, "B", "none", 0.0, final_duration),
            bass_action(final_at, "B", 1.0, final_duration),
            handoff,
        ];
        return (timeline, a_fade_duration, b_rise_at, b_rise_duration);
    }
    let a_fade_duration = (0.2f64.max(overlap_duration - a_fade_at) * 1000.0).round();
    let b_rise_at = 0.0;
    let b_rise_duration = (landing_offset * 1000.0).round();
    let timeline = vec![
        play,
        volume_action(a_fade_at, "A", 0.0, a_fade_duration, "equal-power-out"),
        volume_action(b_rise_at, "B", 1.0, b_rise_duration, "equal-power-in"),
        handoff,
    ];
    (timeline, a_fade_duration, b_rise_at, b_rise_duration)
}

fn play_action(t: f64, at: f64) -> TimelineAction {
    let mut a = TimelineAction::new(t, "B", "play");
    a.at = Some(at);
    a.volume = Some(0.0);
    a
}

fn volume_action(t: f64, deck: &str, value: f64, duration_ms: f64, curve: &str) -> TimelineAction {
    let mut a = TimelineAction::new(t, deck, "volume");
    a.value = Some(value);
    a.duration = Some(duration_ms);
    if !curve.is_empty() {
        a.curve = Some(curve.to_string());
    }
    a
}

fn bass_action(t: f64, deck: &str, value: f64, duration_ms: f64) -> TimelineAction {
    let mut a = TimelineAction::new(t, deck, "bass");
    a.value = Some(value);
    a.duration = Some(duration_ms);
    a
}

fn filter_action(t: f64, deck: &str, filter_type: &str, value: f64, duration_ms: f64) -> TimelineAction {
    let mut a = TimelineAction::new(t, deck, "filter");
    a.filter_type = Some(filter_type.to_string());
    a.value = Some(value);
    a.duration = Some(duration_ms);
    a
}

pub fn technical_failure(error_code: &str, rejected: &[RankedWindow]) -> RankedWindow {
    let entry = Candidate {
        kind: "start".to_string(),
        role: "entry".to_string(),
        source: "fallback".to_string(),
        time: 0.0,
        confidence: 0.35,
        play_from: 0.0,
        landing_at: 0.0,
        landing_type: "start".to_string(),
        ..DefaultCandidate::default_candidate()
    };
    let mut reasons = vec![
        "no valid complete transition window".to_string(),
    ];
    if !rejected.is_empty() {
        reasons.push("structural windows rejected".to_string());
    }
    RankedWindow {
        exit: Candidate { role: "exit".to_string(), source: "fallback".to_string(), ..DefaultCandidate::default_candidate() },
        entry,
        section_choice: None,
        recipe_candidate: RecipeCandidateSummary {
            recipe: "technical-failure".to_string(),
            score: 0.0,
            variant: None,
            rescue_class: None,
            rescue_reason: None,
            timeline: Vec::new(),
            window_overlap: f64::NAN,
        },
        timeline: Vec::new(),
        mix_start: f64::NAN,
        handoff_at: f64::NAN,
        audible_overlap: f64::NAN,
        pre_roll_duration: f64::NAN,
        exit_ratio: f64::NAN,
        energy_continuity: f64::NAN,
        groove_continuity: f64::NAN,
        tempo_compatibility: f64::NAN,
        overlap_fit: f64::NAN,
        local_musical_evidence: None,
        score: 0.0,
        rejection_reasons: reasons,
        route_fallback_used: false,
        policy: None,
        evaluation: None,
        cadence_fallback: None,
        rescue_class: String::new(),
        rescue_reason: String::new(),
        effective_source_end: f64::NAN,
        technical_failure: true,
        error_code: error_code.to_string(),
    }
}

pub struct TerminalRescueInput<'a> {
    pub from_analysis: &'a TrackAnalysis,
    pub to_analysis: &'a TrackAnalysis,
    pub from_profile: &'a CueProfile,
    pub to_profile: &'a CueProfile,
    pub protected_until: f64,
    pub policy: &'a RoutePolicy,
    pub rejected: &'a [RankedWindow],
    pub entries: &'a [Candidate],
}

/// Port of terminalRescue (classes A/B/C, MINIMUM_TERMINAL_OVERLAP 2.2).
pub fn terminal_rescue(input: &TerminalRescueInput) -> RankedWindow {
    let duration = input.from_profile.duration.max(0.0);
    let source_end = effective_source_end(input.from_profile);
    let target_duration = input.to_profile.duration.max(0.0);
    let protected_boundary = input.protected_until;
    if !(duration > 0.0) {
        return technical_failure("TERMINAL_RESCUE_INVALID_DURATION", input.rejected);
    }
    if !(target_duration > 0.0) {
        return technical_failure("TERMINAL_RESCUE_INVALID_TARGET_DURATION", input.rejected);
    }
    if target_duration < MINIMUM_TERMINAL_OVERLAP - 0.000_001 {
        return technical_failure("TERMINAL_RESCUE_INSUFFICIENT_TARGET_RUNWAY", input.rejected);
    }
    if source_end - protected_boundary < MINIMUM_TERMINAL_OVERLAP - 0.000_001 {
        return technical_failure("TERMINAL_RESCUE_INSUFFICIENT_POST_PROTECTION_RUNWAY", input.rejected);
    }
    let range = &input.policy.preferred_exit_range;
    let (min_ratio, max_ratio) = (
        range.first().copied().unwrap_or(0.88),
        range.get(1).copied().unwrap_or(0.96),
    );
    let mut range_exits: Vec<Candidate> = source_exits(input.from_analysis, protected_boundary)
        .into_iter()
        .filter(|candidate| {
            let time = candidate.time;
            let ratio = time / duration.max(1.0);
            time.is_finite()
                && ratio >= min_ratio
                && ratio <= max_ratio
                && source_end - time >= MINIMUM_TERMINAL_OVERLAP - 0.000_001
        })
        .collect();
    range_exits.sort_by(|a, b| b.time.partial_cmp(&a.time).unwrap_or(std::cmp::Ordering::Equal));
    let selected_exit = range_exits.first().cloned();
    let preferred_start = match &selected_exit {
        Some(exit) => exit.time,
        None => protected_boundary.max((source_end - 3.6).min(duration * 0.92)),
    };
    let requested_mix_start = match &selected_exit {
        Some(exit) => ceil_millisecond(protected_boundary.max(exit.time)),
        None => ceil_millisecond(protected_boundary.max((source_end - MINIMUM_TERMINAL_OVERLAP).min(preferred_start))),
    };
    let safe_mix_start = terminal_start_after_vocal(
        &input.from_analysis.structure_map.vocal_windows,
        requested_mix_start,
        duration,
    );
    let safe_overlap_duration =
        floor_millisecond(3.4f64.min(source_end - safe_mix_start).min(target_duration).max(0.0));
    let (rescue_class, variant, reason) = terminal_rescue_mode(
        &input.from_analysis.structure_map.vocal_windows,
        safe_mix_start,
        safe_overlap_duration,
        input.policy,
    );
    let vocal_bed_lead = round((safe_mix_start - requested_mix_start).max(0.0));
    let use_vocal_bed = rescue_class == 'C'
        && vocal_bed_lead >= 0.5
        && source_end - requested_mix_start >= 4.6
        && target_duration >= 4.6;
    let mix_start = if use_vocal_bed { requested_mix_start } else { safe_mix_start };
    let overlap_duration = floor_millisecond(
        (if use_vocal_bed { 5.8f64 } else { 3.4f64 })
            .min(source_end - mix_start)
            .min(target_duration)
            .max(0.0),
    );
    let a_fade_at = if use_vocal_bed { vocal_bed_lead } else { 0.0 };
    let landing_offset = round((overlap_duration - 0.35).min(overlap_duration * 0.72).max(1.65));
    let fallback_intro_trim = if rescue_class == 'C' && !use_vocal_bed {
        class_c_intro_trim(input.to_analysis, input.to_profile, overlap_duration)
    } else {
        0.0
    };
    let trusted_entry = input.entries.iter().find(|candidate| {
        ["hook", "drop"].contains(&landing_kind(candidate).as_str())
            && candidate.confidence >= 0.6
            && candidate.landing_at >= landing_offset
            && candidate.landing_at + overlap_duration - landing_offset <= target_duration
    });
    let requested_landing = trusted_entry
        .map(|entry| entry.landing_at)
        .unwrap_or(landing_offset + fallback_intro_trim);
    let b_start = round((requested_landing - landing_offset).max(0.0));
    let actual_landing = round(b_start + landing_offset);
    let (timeline, a_fade_duration, b_rise_at, b_rise_duration) =
        terminal_rescue_timeline(rescue_class, b_start, landing_offset, overlap_duration, a_fade_at);
    let audible_start = b_rise_at + (b_rise_duration / 1000.0) * (0.08f64.asin() / (std::f64::consts::PI / 2.0));
    let audible_end = a_fade_at + (a_fade_duration / 1000.0) * (0.08f64.acos() / (std::f64::consts::PI / 2.0));
    let audible_overlap = round((audible_end - audible_start).max(0.0));
    let exit = match &selected_exit {
        Some(exit) => Candidate {
            time: mix_start,
            ..exit.clone()
        },
        None => Candidate {
            kind: "terminal-boundary".to_string(),
            role: "exit".to_string(),
            source: "fallback".to_string(),
            time: mix_start,
            ..DefaultCandidate::default_candidate()
        },
    };
    let entry = match trusted_entry {
        Some(entry) => Candidate {
            play_from: b_start,
            landing_at: requested_landing,
            ..entry.clone()
        },
        None => Candidate {
            kind: "start".to_string(),
            role: "entry".to_string(),
            source: "fallback".to_string(),
            time: 0.0,
            play_from: b_start,
            landing_at: actual_landing,
            landing_type: "start".to_string(),
            confidence: 0.35,
            ..DefaultCandidate::default_candidate()
        },
    };
    let local_musical = crate::musical_profile::compare_local_musical_windows(
        input.from_analysis.cue_profile.musical_profile.as_ref(),
        input.to_analysis.cue_profile.musical_profile.as_ref(),
        exit.time,
        entry.play_from.max(0.0).is_finite().then_some(entry.play_from).unwrap_or(entry.landing_at),
    );
    let mut rejection_reasons = vec!["no valid complete transition window".to_string()];
    if !input.rejected.is_empty() {
        rejection_reasons.push("structural windows rejected".to_string());
    }
    RankedWindow {
        exit,
        entry,
        section_choice: None,
        recipe_candidate: RecipeCandidateSummary {
            recipe: "terminal-rescue".to_string(),
            score: 0.0,
            variant: Some(variant.to_string()),
            rescue_class: Some(rescue_class.to_string()),
            rescue_reason: Some(reason.to_string()),
            timeline: timeline.clone(),
            window_overlap: audible_overlap,
        },
        timeline,
        rescue_class: rescue_class.to_string(),
        rescue_reason: reason.to_string(),
        effective_source_end: source_end,
        mix_start,
        handoff_at: round(mix_start + overlap_duration),
        audible_overlap,
        pre_roll_duration: round(audible_start),
        exit_ratio: round(mix_start / duration.max(1.0)),
        energy_continuity: 0.35,
        groove_continuity: 0.35,
        tempo_compatibility: 0.0,
        overlap_fit: 0.0,
        local_musical_evidence: local_musical,
        score: 0.0,
        rejection_reasons,
        route_fallback_used: true,
        policy: Some(input.policy.clone()),
        evaluation: None,
        cadence_fallback: None,
        technical_failure: false,
        error_code: String::new(),
    }
}

pub fn class_c_intro_trim(to_analysis: &TrackAnalysis, to_profile: &CueProfile, overlap_duration: f64) -> f64 {
    let mut bars: Vec<&crate::types::Bar> = to_profile
        .bars
        .iter()
        .filter(|bar| bar.start.is_finite() && bar.end.is_finite())
        .collect();
    bars.sort_by(|a, b| a.start.partial_cmp(&b.start).unwrap_or(std::cmp::Ordering::Equal));
    let current = bars.iter().find(|bar| bar.start <= overlap_duration && bar.end > overlap_duration);
    let next = bars.iter().find(|bar| bar.start > overlap_duration && bar.start <= overlap_duration + 1.5);
    let (Some(current), Some(next)) = (current, next) else { return 0.0 };
    let vocals = &to_analysis.structure_map.vocal_windows;
    let first_vocal_start = vocals.iter().map(|w| w.start).min_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let Some(first_vocal_start) = first_vocal_start else { return 0.0 };
    if first_vocal_start < next.start + 0.5 {
        return 0.0;
    }
    let energy_safe = next.energy >= current.energy * 0.98;
    let body_lift = next.body_density >= (current.body_density + 0.04).max(current.body_density * 1.5);
    let snap_lift = next.snap_density >= (current.snap_density + 0.02).max(current.snap_density * 1.5);
    if energy_safe && (body_lift || snap_lift) {
        round(next.start - overlap_duration)
    } else {
        0.0
    }
}

// ---- cadence fallback ----

fn evidence_for_time<'a>(records: &'a [BoundaryEvidence], time: f64) -> Option<&'a BoundaryEvidence> {
    records.iter().find(|record| {
        record
            .time
            .filter(|record_time| record_time.is_finite())
            .map(|record_time| (record_time - time).abs() <= LANDING_TOLERANCE_SEC)
            .unwrap_or(false)
    })
}

fn overlaps_window(windows: &[Window], start: f64, end: f64) -> bool {
    windows.iter().any(|window| window.end > start && window.start < end)
}

/// Port of cadencePolicy: the clean-boundary policy awarded to a verified
/// cadence exit.
pub fn cadence_policy(protected_until: f64, duration: f64) -> RoutePolicy {
    RoutePolicy {
        route: "clean-boundary-handoff".to_string(),
        compatibility_class: "conservative".to_string(),
        contrast_direction: "unknown".to_string(),
        preferred_exit_range: vec![clamp(protected_until / duration.max(1.0)), 1.0],
        entry_policy: "natural-entry".to_string(),
        overlap_class: "none".to_string(),
        recipe: "clean-boundary-handoff".to_string(),
        reasons: vec!["cadence-evidence-verified".to_string()],
        metrics: Metrics::default(),
    }
}

/// Port of strictFallbackPolicy: the conservative end-of-track policy used
/// when no cadence boundary or trusted outro/intro pair is available.
pub fn strict_fallback_policy(reasons: &[String]) -> RoutePolicy {
    let mut unique: Vec<String> = Vec::new();
    for reason in reasons {
        if !unique.contains(reason) {
            unique.push(reason.clone());
        }
    }
    unique.truncate(4);
    RoutePolicy {
        route: "cadence-fallback".to_string(),
        compatibility_class: "conservative".to_string(),
        contrast_direction: "unknown".to_string(),
        preferred_exit_range: vec![0.8, 1.0],
        entry_policy: "source-zero".to_string(),
        overlap_class: "short".to_string(),
        recipe: "end-of-track-crossfade".to_string(),
        reasons: unique,
        metrics: Metrics::default(),
    }
}

/// Global musical compatibility between the two analyses (JS
/// `musicalEvidenceFor`).
pub fn musical_evidence_for(
    from_analysis: &TrackAnalysis,
    to_analysis: &TrackAnalysis,
) -> Option<crate::musical_profile::MusicalComparison> {
    let reliable = |profile: &crate::types::MusicalProfile| {
        profile.confidence >= 0.55 && profile.note_count >= 12.0
    };
    match (
        &from_analysis.cue_profile.musical_profile,
        &to_analysis.cue_profile.musical_profile,
    ) {
        (Some(first), Some(second)) if reliable(first) && reliable(second) => {
            Some(crate::musical_profile::compare_musical_profiles(first, second))
        }
        _ => None,
    }
}

/// Local musical evidence around the exit/landing window (JS
/// `localMusicalEvidenceFor`).
pub fn local_musical_evidence_for(
    from_analysis: &TrackAnalysis,
    to_analysis: &TrackAnalysis,
    exit: &Candidate,
    entry: &Candidate,
) -> Option<crate::musical_profile::LocalMusicalEvidence> {
    crate::musical_profile::compare_local_musical_windows(
        from_analysis.cue_profile.musical_profile.as_ref(),
        to_analysis.cue_profile.musical_profile.as_ref(),
        exit.time,
        if entry.play_from.is_finite() { entry.play_from } else { entry.landing_at },
    )
}

/// One exit x cadence-evidence decision (JS `decisions` entries).
#[derive(Debug, Clone)]
pub struct CadenceDecision {
    pub exit: Candidate,
    pub result: crate::boundary_evidence::CadenceBoundaryEvaluation,
}

/// Port of cadenceCompleteResult: pick the earliest eligible cadence exit and
/// plan a clean-boundary-handoff around it.
#[allow(clippy::too_many_arguments)]
pub fn cadence_complete_result(
    from_analysis: &TrackAnalysis,
    to_analysis: &TrackAnalysis,
    from_profile: &CueProfile,
    to_profile: &CueProfile,
    protected_until: f64,
    exits: &[Candidate],
    entries: &[Candidate],
    decisions: &[CadenceDecision],
    recent_recipes: &[String],
) -> Option<(RankedWindow, RoutePolicy)> {
    let mut accepted: Vec<&CadenceDecision> = decisions
        .iter()
        .filter(|decision| decision.result.eligible)
        .collect();
    accepted.sort_by(|a, b| {
        a.exit.time
            .partial_cmp(&b.exit.time)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let entry = entries.iter().find(|candidate| {
        ["start", "intro", "drop"].contains(&landing_kind(candidate).as_str())
            && candidate.confidence >= 0.65
    })?;
    if accepted.is_empty() {
        return None;
    }
    for decision in accepted {
        let exit = Candidate {
            kind: "cadence-boundary".to_string(),
            confidence: if decision.exit.confidence.is_finite() {
                decision.exit.confidence.min(decision.result.confidence)
            } else {
                decision.result.confidence
            },
            ..decision.exit.clone()
        };
        let policy = cadence_policy(protected_until, from_profile.duration);
        let scored = score_candidate_pair(
            &exit,
            entry,
            from_profile.duration,
            &from_analysis.track,
            &to_analysis.track,
            score_window_exit,
            exits,
        );
        let mut section_choice = scored.clone();
        section_choice.score = clamp(scored.score);
        section_choice.entry = recipe_section_entry(entry);
        let recipe_plan = plan_recipe_candidates(
            from_profile,
            to_profile,
            &RecipePlanOptions {
                exit_time: Some(exit.time),
                section_exit: Some(&section_choice.exit),
                section_entry: Some(&section_choice.entry),
                section_tier: &section_choice.evaluation.tier,
                section_risks: &section_choice.evaluation.risks,
                route: &policy.route,
                recent_recipes,
            },
        );
        let Some(recipe_candidate) = recipe_plan
            .candidates
            .iter()
            .find(|candidate| candidate.recipe == "clean-boundary-handoff" && candidate.eligible)
        else {
            continue;
        };
        let local_musical = local_musical_evidence_for(from_analysis, to_analysis, &exit, entry);
        let musical = musical_evidence_for(from_analysis, to_analysis);
        let mut chosen = rank_window(&RankInput {
            exit: &exit,
            entry,
            section_choice: &section_choice,
            recipe_candidate,
            beat_grid_trusted: Some(recipe_plan.diagnostics.beat_grid_trusted),
            from_profile,
            to_profile,
            policy: &policy,
            energy_score: recipe_plan.diagnostics.energy_score,
            bpm_score: recipe_plan.diagnostics.bpm_score,
            bass_score: recipe_plan.diagnostics.bass_score,
            musical_evidence: musical.as_ref(),
            local_musical_evidence: local_musical.as_ref(),
        });
        chosen.cadence_fallback = Some(CadenceFallback {
            mode: "cadence-complete".to_string(),
            confidence: decision.result.confidence,
            reasons: Vec::new(),
            crossfade_duration: 0.0,
            audible_end: None,
            container_end: crate::numeric::finite_or(from_profile.duration, 0.0),
            b_source_at: crate::numeric::finite_or(entry.play_from, crate::numeric::finite_or(entry.time, entry.landing_at)),
            b_pre_roll_duration: None,
        });
        chosen.route_fallback_used = false;
        chosen.policy = Some(policy.clone());
        return Some((chosen, policy));
    }
    None
}

/// Port of trustedFullOutroIntro: late outro exit blended with a full trusted
/// intro when the measured audible end leaves room for it.
#[allow(clippy::too_many_arguments)]
pub fn trusted_full_outro_intro(
    from_analysis: &TrackAnalysis,
    to_analysis: &TrackAnalysis,
    from_profile: &CueProfile,
    to_profile: &CueProfile,
    protected_until: f64,
    exits: &[Candidate],
    entries: &[Candidate],
    cadence_reasons: &[String],
    tail_evidence: Option<&TailEvidence>,
) -> Option<(RankedWindow, RoutePolicy)> {
    let source_duration = from_profile.duration.max(0.0);
    let target_duration = to_profile.duration.max(0.0);
    let measured_end = tail_evidence
        .and_then(|evidence| evidence.audible_end)
        .unwrap_or(f64::NAN);
    let audible_end = if measured_end.is_finite() {
        measured_end.max(0.0).min(source_duration)
    } else {
        source_duration
    };
    let outgoing = exits
        .iter()
        .filter(|candidate| {
            ["outro", "natural-tail"].contains(&candidate.kind.to_lowercase().as_str())
                && candidate.confidence >= 0.65
                && candidate.time >= protected_until
        })
        .min_by(|a, b| a.time.partial_cmp(&b.time).unwrap_or(std::cmp::Ordering::Equal))?
        .clone();
    let incoming = entries
        .iter()
        .find(|candidate| {
            let play_from = if candidate.play_from.is_finite() {
                candidate.play_from
            } else {
                candidate.time
            };
            let landing_at = if candidate.landing_at.is_finite() {
                candidate.landing_at
            } else {
                candidate.time
            };
            candidate.kind.to_lowercase() == "intro"
                && candidate.confidence >= 0.65
                && play_from.abs() <= 0.001
                && landing_at >= 0.8
                && landing_at <= 6.0
                && landing_at <= target_duration
        })?
        .clone();
    let intro_duration = if incoming.landing_at.is_finite() {
        incoming.landing_at
    } else {
        incoming.time
    };
    let mix_start = round(audible_end - intro_duration);
    if mix_start < outgoing.time || mix_start < protected_until {
        return None;
    }
    if overlaps_window(&from_analysis.structure_map.vocal_windows, mix_start, audible_end)
        || overlaps_window(&to_analysis.structure_map.vocal_windows, 0.0, intro_duration)
    {
        return None;
    }
    let fade_ms = (intro_duration * 1000.0).round();
    let timeline = vec![
        play_action(0.0, 0.0),
        volume_action(0.0, "A", 0.0, fade_ms, "equal-power-out"),
        volume_action(0.0, "B", 1.0, fade_ms, "equal-power-in"),
        TimelineAction::new(intro_duration, "B", "handoff"),
    ];
    let mut policy = strict_fallback_policy(cadence_reasons);
    policy.entry_policy = "full-intro".to_string();
    policy.overlap_class = "medium".to_string();
    policy.recipe = "intro-outro-long-blend".to_string();
    let rejection_reasons: Vec<String> = cadence_reasons.iter().take(4).cloned().collect();
    let entry = Candidate {
        play_from: 0.0,
        ..incoming.clone()
    };
    let chosen = RankedWindow {
        exit: Candidate {
            time: mix_start,
            ..outgoing.clone()
        },
        entry,
        section_choice: None,
        recipe_candidate: RecipeCandidateSummary {
            recipe: "intro-outro-long-blend".to_string(),
            score: 0.0,
            variant: None,
            rescue_class: None,
            rescue_reason: None,
            timeline: timeline.clone(),
            window_overlap: intro_duration,
        },
        timeline,
        mix_start,
        handoff_at: audible_end,
        audible_overlap: intro_duration,
        pre_roll_duration: 0.0,
        exit_ratio: round(mix_start / source_duration.max(1.0)),
        energy_continuity: 0.5,
        groove_continuity: 0.5,
        tempo_compatibility: 0.5,
        overlap_fit: 0.0,
        local_musical_evidence: None,
        score: 0.0,
        rejection_reasons: rejection_reasons.clone(),
        route_fallback_used: true,
        policy: Some(policy.clone()),
        evaluation: None,
        cadence_fallback: Some(CadenceFallback {
            mode: "full-outro-intro".to_string(),
            confidence: outgoing.confidence.min(incoming.confidence),
            reasons: rejection_reasons,
            crossfade_duration: intro_duration,
            audible_end: Some(audible_end),
            container_end: source_duration,
            b_source_at: 0.0,
            b_pre_roll_duration: None,
        }),
        rescue_class: String::new(),
        rescue_reason: String::new(),
        effective_source_end: audible_end,
        technical_failure: false,
        error_code: String::new(),
    };
    Some((chosen, policy))
}

/// Port of endOfTrackCrossfade: the conservative source-zero fallback with a
/// foreground-safe crossfade at the end of the outgoing track.
pub fn end_of_track_crossfade(
    from_profile: &CueProfile,
    to_profile: &CueProfile,
    _protected_until: f64,
    cadence_reasons: &[String],
    tail_evidence: Option<&TailEvidence>,
) -> (RankedWindow, RoutePolicy) {
    let source_duration = from_profile.duration.max(0.0);
    let target_duration = to_profile.duration.max(0.0);
    let measured_end = tail_evidence
        .and_then(|evidence| evidence.audible_end)
        .unwrap_or(f64::NAN);
    let audible_end = if measured_end.is_finite() {
        measured_end.max(0.0).min(source_duration)
    } else {
        source_duration
    };
    let fade_sec = choose_end_crossfade_duration(&EndCrossfadeOptions {
        from_available: Some(audible_end),
        to_duration: Some(target_duration),
        requested_duration: tail_evidence.and_then(|evidence| evidence.requested_duration),
        from_vocal_state: tail_evidence
            .map(|evidence| evidence.from_vocal_state.clone())
            .unwrap_or_default(),
        to_vocal_state: tail_evidence
            .map(|evidence| evidence.to_vocal_state.clone())
            .unwrap_or_default(),
    });
    let b_pre_roll_duration = round(
        tail_evidence
            .and_then(|evidence| evidence.to_audible_start)
            .unwrap_or(0.0)
            .max(0.0)
            .min(5.0)
            .min(target_duration),
    );
    let mix_start = round((audible_end - fade_sec).max(0.0));
    let fade_ms = (fade_sec * 1000.0).round();
    let b_play_at = if b_pre_roll_duration > 0.0 { -b_pre_roll_duration } else { 0.0 };
    let timeline = vec![
        play_action(b_play_at, 0.0),
        volume_action(0.0, "A", 0.0, fade_ms, "equal-power-out"),
        volume_action(0.0, "B", 1.0, fade_ms, "equal-power-in"),
        TimelineAction::new(fade_sec, "B", "handoff"),
    ];
    let mut reasons: Vec<String> = Vec::new();
    for reason in cadence_reasons
        .iter()
        .cloned()
        .chain(std::iter::once("outro-or-intro-untrusted".to_string()))
    {
        if !reasons.contains(&reason) {
            reasons.push(reason);
        }
    }
    reasons.truncate(4);
    let policy = strict_fallback_policy(&reasons);
    let exit = Candidate {
        kind: "terminal-boundary".to_string(),
        role: "exit".to_string(),
        source: "fallback".to_string(),
        time: mix_start,
        confidence: 1.0,
        ..DefaultCandidate::default_candidate()
    };
    let entry = Candidate {
        kind: "start".to_string(),
        role: "entry".to_string(),
        source: "fallback".to_string(),
        time: 0.0,
        play_from: 0.0,
        landing_at: 0.0,
        landing_type: "start".to_string(),
        confidence: 1.0,
        ..DefaultCandidate::default_candidate()
    };
    let chosen = RankedWindow {
        exit,
        entry,
        section_choice: None,
        recipe_candidate: RecipeCandidateSummary {
            recipe: "end-of-track-crossfade".to_string(),
            score: 0.0,
            variant: None,
            rescue_class: None,
            rescue_reason: None,
            timeline: timeline.clone(),
            window_overlap: fade_sec,
        },
        timeline,
        mix_start,
        handoff_at: audible_end,
        audible_overlap: fade_sec,
        pre_roll_duration: b_pre_roll_duration,
        exit_ratio: round(mix_start / source_duration.max(1.0)),
        energy_continuity: 0.5,
        groove_continuity: 0.5,
        tempo_compatibility: 0.5,
        overlap_fit: 0.0,
        local_musical_evidence: None,
        score: 0.0,
        rejection_reasons: reasons.clone(),
        route_fallback_used: true,
        policy: Some(policy.clone()),
        evaluation: None,
        cadence_fallback: Some(CadenceFallback {
            mode: "end-of-track-crossfade".to_string(),
            confidence: 1.0,
            reasons,
            crossfade_duration: fade_sec,
            audible_end: Some(audible_end),
            container_end: source_duration,
            b_source_at: 0.0,
            b_pre_roll_duration: Some(b_pre_roll_duration),
        }),
        rescue_class: String::new(),
        rescue_reason: String::new(),
        effective_source_end: audible_end,
        technical_failure: false,
        error_code: String::new(),
    };
    (chosen, policy)
}

/// Port of chooseCadenceFallbackWindow: verify cadence evidence per exit,
/// then try cadence-complete -> trusted full outro/intro -> end-of-track
/// crossfade.
#[allow(clippy::too_many_arguments)]
pub fn choose_cadence_fallback_window(
    from_analysis: &TrackAnalysis,
    to_analysis: &TrackAnalysis,
    opts: &WindowPlanOptions<'_, '_>,
    from_profile: &CueProfile,
    to_profile: &CueProfile,
    protected_until: f64,
    source_exit_options: &[Candidate],
    entries: &[Candidate],
    recent_recipes: &[String],
) -> WindowPlan {
    let decisions: Vec<CadenceDecision> = source_exit_options
        .iter()
        .map(|exit| {
            let evidence = evidence_for_time(opts.boundary_evidence, exit.time);
            let timed_vocal_section = overlaps_window(
                &from_analysis.structure_map.vocal_windows,
                exit.time - LANDING_TOLERANCE_SEC,
                exit.time + LANDING_TOLERANCE_SEC,
            );
            CadenceDecision {
                exit: exit.clone(),
                result: match evidence {
                    Some(evidence) => evaluate_cadence_boundary(evidence, timed_vocal_section),
                    None => evaluate_cadence_boundary(&BoundaryEvidence::default(), timed_vocal_section),
                },
            }
        })
        .collect();
    let cadence_rejected: Vec<CadenceRejection> = decisions
        .iter()
        .filter(|decision| !decision.result.eligible)
        .map(|decision| CadenceRejection {
            time: decision.exit.time,
            reasons: decision.result.reasons.iter().take(4).cloned().collect(),
        })
        .collect();
    let mut cadence_reasons: Vec<String> = Vec::new();
    for rejection in &cadence_rejected {
        for reason in &rejection.reasons {
            if !cadence_reasons.contains(reason) {
                cadence_reasons.push(reason.clone());
            }
        }
    }
    cadence_reasons.truncate(4);
    let (chosen, policy) = cadence_complete_result(
        from_analysis,
        to_analysis,
        from_profile,
        to_profile,
        protected_until,
        source_exit_options,
        entries,
        &decisions,
        recent_recipes,
    )
    .or_else(|| {
        trusted_full_outro_intro(
            from_analysis,
            to_analysis,
            from_profile,
            to_profile,
            protected_until,
            source_exit_options,
            entries,
            &cadence_reasons,
            opts.tail_evidence,
        )
    })
    .unwrap_or_else(|| {
        end_of_track_crossfade(from_profile, to_profile, protected_until, &cadence_reasons, opts.tail_evidence)
    });
    let cadence_fallback_mode = chosen
        .cadence_fallback
        .as_ref()
        .map(|fallback| fallback.mode.clone());
    WindowPlan {
        chosen,
        candidates: Vec::new(),
        rejected: Vec::new(),
        diagnostics: Diagnostics {
            protected_until,
            source_exit_count: exit_source_candidates(from_analysis).len(),
            source_landing_count: source_landings(to_analysis).len(),
            considered_exit_count: source_exit_options.len(),
            considered_landing_count: entries.len(),
            cadence_rejected,
            cadence_fallback_mode,
            ..Diagnostics::default()
        },
        policy,
    }
}

// ---- top-level window planning ----

/// The per-track analysis bundle the planner consumes.
#[derive(Debug, Clone, Default)]
pub struct TrackAnalysis {
    pub track: TrackMeta,
    pub cue_profile: CueProfile,
    pub structure_map: StructureMap,
    pub candidates: Vec<Candidate>,
}

pub fn terminal_rescue_policy(policy: &RoutePolicy, from_profile: &CueProfile, protected_until: f64) -> RoutePolicy {
    let duration = from_profile.duration.max(1.0);
    let protected_ratio = clamp(protected_until / duration);
    let mut reasons = policy.reasons.clone();
    if !reasons.iter().any(|r| r == "no-valid-window") {
        reasons.push("no-valid-window".to_string());
    }
    reasons.truncate(4);
    RoutePolicy {
        route: "terminal-rescue".to_string(),
        compatibility_class: "uncertain".to_string(),
        contrast_direction: "unknown".to_string(),
        preferred_exit_range: vec![0.88f64.max(protected_ratio), 0.96f64.max(protected_ratio)],
        entry_policy: "start-or-downbeat".to_string(),
        overlap_class: "short".to_string(),
        recipe: "terminal-rescue".to_string(),
        reasons,
        metrics: policy.metrics,
    }
}

pub struct WindowPlanOptions<'a, 'evidence> {
    pub recent_recipes: &'a [String],
    pub enable_clean_boundary: bool,
    pub enable_cadence_fallback: bool,
    /// Boundary evidence records consumed by the cadence fallback
    /// (JS: `opts.boundaryEvidence`).
    pub boundary_evidence: &'evidence [BoundaryEvidence],
    /// Tail evidence for cadence / end-of-track fallbacks
    /// (JS: `opts.tailEvidence`).
    pub tail_evidence: Option<&'evidence TailEvidence>,
    /// BPM delta guard from the bridge (PlanError semantics).
    pub max_bpm_delta_ratio: f64,
}

impl<'a, 'evidence> Default for WindowPlanOptions<'a, 'evidence> {
    fn default() -> Self {
        Self {
            recent_recipes: &[],
            enable_clean_boundary: false,
            enable_cadence_fallback: false,
            boundary_evidence: &[],
            tail_evidence: None,
            max_bpm_delta_ratio: 1.0,
        }
    }
}

pub struct PlanInputs<'a> {
    pub from_analysis: &'a TrackAnalysis,
    pub to_analysis: &'a TrackAnalysis,
    pub opts: &'a WindowPlanOptions<'a, 'a>,
}

/// Port of chooseTransitionWindow. When cadence fallback is disabled this
/// enumerates exits x entries x recipes, ranks and rejects; when the plan is
/// empty it falls back to terminal rescue.
pub fn choose_transition_window(inputs: &PlanInputs) -> WindowPlan {
    let from_analysis = inputs.from_analysis;
    let to_analysis = inputs.to_analysis;
    let opts = inputs.opts;
    let from_profile = &from_analysis.cue_profile;
    let to_profile = &to_analysis.cue_profile;
    let recent_recipes = normalize_recent_recipes(opts.recent_recipes);
    let protected_until = from_analysis.structure_map.protected_until;
    let source_exit_options = source_exits(from_analysis, protected_until);
    let entries = landing_options(to_analysis);

    // Cadence dispatch (JS: opts.enableCadenceFallback === true routes here
    // before any route classification happens).
    if opts.enable_cadence_fallback {
        return choose_cadence_fallback_window(
            from_analysis,
            to_analysis,
            opts,
            from_profile,
            to_profile,
            protected_until,
            &source_exit_options,
            &entries,
            &recent_recipes,
        );
    }

    // Tempo guard (bridge-level BPM_DELTA_TOO_LARGE semantics).
    if opts.max_bpm_delta_ratio < 1.0 && from_profile.bpm > 0.0 && to_profile.bpm > 0.0 {
        let delta = (from_profile.bpm - to_profile.bpm).abs() / from_profile.bpm.max(to_profile.bpm);
        if delta > opts.max_bpm_delta_ratio {
            let policy = terminal_rescue_policy(
                &crate::transition_router::classify_transition_route(&crate::transition_router::RouterOptions {
                    from_profile,
                    to_profile,
                    exits: &source_exit_options,
                    entries: &entries,
                    risks: &[],
                    protected_until,
                    enable_clean_boundary: false,
                    overlap_evidence_safe: false,
                }),
                from_profile,
                protected_until,
            );
            let chosen = terminal_rescue(&TerminalRescueInput {
                from_analysis,
                to_analysis,
                from_profile,
                to_profile,
                protected_until,
                policy: &policy,
                rejected: &[],
                entries: &entries,
            });
            return WindowPlan {
                chosen,
                candidates: Vec::new(),
                rejected: Vec::new(),
                diagnostics: Diagnostics {
                    protected_until,
                    source_exit_count: exit_source_candidates(from_analysis).len(),
                    source_landing_count: source_landings(to_analysis).len(),
                    considered_exit_count: 0,
                    considered_landing_count: entries.len(),
                    recipe_candidates_considered: 0,
                    musical_evidence: false,
                    musical_compatibility: None,
                    overlap_evidence: false,
                    overlap_evidence_reasons: vec!["bpm-delta".to_string()],
                    cadence_rejected: Vec::new(),
                    cadence_fallback_mode: None,
                },
                policy,
            };
        }
    }

    let representative_risks = representative_relationship_risks(from_analysis, to_analysis, &source_exit_options, &entries);
    let policy = crate::transition_router::classify_transition_route(&crate::transition_router::RouterOptions {
        from_profile,
        to_profile,
        exits: &source_exit_options,
        entries: &entries,
        risks: &representative_risks,
        protected_until,
        enable_clean_boundary: opts.enable_clean_boundary,
        overlap_evidence_safe: false,
    });
    let exits = exit_options(from_analysis, protected_until, &policy);
    let planned_entries: Vec<Candidate> = if policy.route == "clean-boundary-handoff" {
        entries
            .iter()
            .map(|candidate| restore_clean_entry(candidate, &to_analysis.structure_map.vocal_windows))
            .collect()
    } else {
        entries.clone()
    };
    let beat_grid_trusted = trusted_grid(from_profile, to_profile, None);
    let musical_evidence = musical_evidence_for(from_analysis, to_analysis);

    if policy.route == "terminal-rescue" {
        let chosen = terminal_rescue(&TerminalRescueInput {
            from_analysis,
            to_analysis,
            from_profile,
            to_profile,
            protected_until,
            policy: &policy,
            rejected: &[],
            entries: &planned_entries,
        });
        return WindowPlan {
            chosen,
            candidates: Vec::new(),
            rejected: Vec::new(),
            diagnostics: Diagnostics {
                protected_until,
                source_exit_count: exit_source_candidates(from_analysis).len(),
                source_landing_count: source_landings(to_analysis).len(),
                considered_exit_count: exits.len(),
                considered_landing_count: planned_entries.len(),
                recipe_candidates_considered: 0,
                musical_evidence: musical_evidence.is_some(),
                musical_compatibility: musical_evidence.map(|e| e.score),
                overlap_evidence: false,
                overlap_evidence_reasons: Vec::new(),
                cadence_rejected: Vec::new(),
                cadence_fallback_mode: None,
            },
            policy,
        };
    }

    let mut candidate_windows: Vec<RankedWindow> = Vec::new();
    let mut rejected: Vec<RankedWindow> = Vec::new();
    let mut recipe_candidates_considered = 0usize;

    for exit in &exits {
        for entry in &planned_entries {
            let scored = score_candidate_pair(
                exit,
                entry,
                from_profile.duration,
                &from_analysis.track,
                &to_analysis.track,
                score_window_exit,
                &exits,
            );
            let local_musical = crate::musical_profile::compare_local_musical_windows(
                from_profile.musical_profile.as_ref(),
                to_profile.musical_profile.as_ref(),
                exit.time,
                if entry.play_from.is_finite() { entry.play_from } else { entry.landing_at },
            );
            let recipe_entry = recipe_section_entry(entry);
            let recipe_plan = plan_recipe_candidates(
                from_profile,
                to_profile,
                &RecipePlanOptions {
                    exit_time: Some(exit.time),
                    section_exit: Some(&scored.exit),
                    section_entry: Some(&recipe_entry),
                    section_tier: &scored.evaluation.tier,
                    section_risks: &scored.evaluation.risks,
                    route: &policy.route,
                    recent_recipes: &recent_recipes,
                },
            );
            let _ = &recipe_entry;
            for candidate in &recipe_plan.candidates {
                if !recipe_candidate_allowed_by_route(candidate, &policy) {
                    continue;
                }
                recipe_candidates_considered += 1;
                let reasons = rejection_reasons(&RejectionInput {
                    protected_until,
                    source_duration: from_profile.duration,
                    exit,
                    entry,
                    recipe_candidate: candidate,
                    relative_tempo_delta: recipe_plan.diagnostics.relative_tempo_delta,
                    vocal_windows: &from_analysis.structure_map.vocal_windows,
                    incoming_vocal_windows: &to_analysis.structure_map.vocal_windows,
                    musical_evidence_score: musical_evidence.as_ref().map(|e| e.score),
                    local_musical_evidence: local_musical.as_ref(),
                });
                let ranked = rank_window(&RankInput {
                    exit,
                    entry,
                    section_choice: &scored,
                    recipe_candidate: candidate,
                    beat_grid_trusted: Some(recipe_plan.diagnostics.beat_grid_trusted),
                    from_profile,
                    to_profile,
                    policy: &policy,
                    energy_score: recipe_plan.diagnostics.energy_score,
                    bpm_score: recipe_plan.diagnostics.bpm_score,
                    bass_score: recipe_plan.diagnostics.bass_score,
                    musical_evidence: musical_evidence.as_ref(),
                    local_musical_evidence: local_musical.as_ref(),
                });
                if !reasons.is_empty() {
                    let mut rejected_window = ranked;
                    rejected_window.rejection_reasons = reasons;
                    rejected.push(rejected_window);
                } else {
                    candidate_windows.push(ranked);
                }
            }
        }
    }

    candidate_windows.sort_by(|a, b| {
        b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal)
            .then(a.exit.time.partial_cmp(&b.exit.time).unwrap_or(std::cmp::Ordering::Equal))
            .then(a.entry.landing_at.partial_cmp(&b.entry.landing_at).unwrap_or(std::cmp::Ordering::Equal))
    });
    let selected_policy = if !candidate_windows.is_empty() {
        policy.clone()
    } else {
        terminal_rescue_policy(&policy, from_profile, protected_until)
    };
    let chosen = if let Some(first) = candidate_windows.first() {
        let mut chosen = first.clone();
        chosen.policy = Some(selected_policy.clone());
        chosen
    } else {
        let mut chosen = terminal_rescue(&TerminalRescueInput {
            from_analysis,
            to_analysis,
            from_profile,
            to_profile,
            protected_until,
            policy: &selected_policy,
            rejected: &rejected,
            entries: &planned_entries,
        });
        chosen.policy = Some(selected_policy.clone());
        chosen
    };
    WindowPlan {
        chosen,
        candidates: candidate_windows.into_iter().skip(1).collect(),
        rejected,
        diagnostics: Diagnostics {
            protected_until,
            source_exit_count: exit_source_candidates(from_analysis).len(),
            source_landing_count: source_landings(to_analysis).len(),
            considered_exit_count: exits.len(),
            considered_landing_count: planned_entries.len(),
            recipe_candidates_considered,
            musical_evidence: musical_evidence.is_some(),
            musical_compatibility: musical_evidence.map(|e| e.score),
            overlap_evidence: false,
            overlap_evidence_reasons: Vec::new(),
            cadence_rejected: Vec::new(),
            cadence_fallback_mode: None,
        },
        policy: selected_policy,
    }
}

pub fn representative_relationship_risks(
    from_analysis: &TrackAnalysis,
    to_analysis: &TrackAnalysis,
    exits: &[Candidate],
    entries: &[Candidate],
) -> Vec<String> {
    let exit = exits
        .iter()
        .max_by(|a, b| {
            score_window_exit(b)
                .partial_cmp(&score_window_exit(a))
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a.time.partial_cmp(&b.time).unwrap_or(std::cmp::Ordering::Equal))
        });
    let entry = entries.first();
    let (Some(exit), Some(entry)) = (exit, entry) else { return Vec::new() };
    let scored = score_candidate_pair(
        exit,
        entry,
        from_analysis.cue_profile.duration,
        &from_analysis.track,
        &to_analysis.track,
        score_window_exit,
        exits,
    );
    let mut risks: Vec<String> = Vec::new();
    for risk in scored.evaluation.risks {
        if !risks.contains(&risk) {
            risks.push(risk);
        }
    }
    risks.truncate(4);
    risks
}

/// Exit bias applied by the bridge when ordering exit options.
pub fn exit_bias_score(bias: crate::adapter::ExitBias, candidate: &Candidate, duration: f64) -> f64 {
    match bias {
        crate::adapter::ExitBias::Late => score_late_exit(candidate, duration),
        crate::adapter::ExitBias::Neutral => score_exit(candidate),
    }
}

use serde::Serialize;
