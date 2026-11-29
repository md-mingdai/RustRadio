//! Port of cuefield/mineradio-bridge.js: top-level `plan_transition`
//! orchestrator. Analyzes candidates -> cue profiles -> structure maps ->
//! listening floor -> chooseTransitionWindow -> the chosen result struct with
//! recipe/score/evaluation/exit/entry/protectedUntil/timeline/mixStart/
//! handoffAt/audibleOverlap/rejectionReasons/policy.
//!
//! Error codes ported: BEATMAP_CACHE_MISS / INVALID_DURATION /
//! BPM_DELTA_TOO_LARGE / TERMINAL_RESCUE_* surface as PlanError variants.

use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};

use crate::adapter::{normalize_beat_map, BeatMap};
use crate::contracts::{resolve_listening_floor, LANDING_TOLERANCE_SEC};
use crate::cue_profile::{build_cue_profile, CueProfileInput};
use crate::lrc_anchors::{parse_lrc, LrcLine};
use crate::numeric::{finite_or_null, round};
use crate::section_candidates::analyze_section_candidates;
use crate::structure_map::build_structure_map;
use crate::transition_window_planner::{
    choose_transition_window, landing_kind, WindowPlanOptions, TrackAnalysis,
};
use crate::types::{Candidate, RoutePolicy, TimelineAction, TrackMeta};

pub const MAX_BPM_DELTA_RATIO: f64 = 0.5;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum ExitBias {
    Late,
    Neutral,
}

impl Default for ExitBias {
    fn default() -> Self {
        ExitBias::Late
    }
}

// re-export for TransitionRequest signature parity with crate::adapter
pub use crate::adapter::ExitBias as RequestExitBias;

#[derive(Debug, Clone)]
pub struct TransitionRequest<'a> {
    pub from: &'a BeatMap,
    pub to: &'a BeatMap,
    pub from_lrc: &'a str,
    pub to_lrc: &'a str,
    pub exit_bias: ExitBias,
    pub max_entry_time: f64,
    pub recent_recipes: Vec<String>,
    pub minimum_listen_until: f64,
    pub enable_live_end_crossfade_fallback: bool,
    pub enable_cadence_fallback: bool,
}

impl<'a> TransitionRequest<'a> {
    pub fn new(from: &'a BeatMap, to: &'a BeatMap, from_lrc: &'a str, to_lrc: &'a str) -> Self {
        Self {
            from,
            to,
            from_lrc,
            to_lrc,
            exit_bias: ExitBias::Late,
            max_entry_time: 32.0,
            recent_recipes: Vec::new(),
            minimum_listen_until: f64::NAN,
            enable_live_end_crossfade_fallback: false,
            enable_cadence_fallback: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub enum PlanError {
    /// JS error code BEATMAP_CACHE_MISS:<key> — no analyzable beats.
    InsufficientAnalysis { reason: String },
    /// INVALID_DURATION
    InvalidDuration { side: &'static str },
    /// BPM_DELTA_TOO_LARGE
    BpmDeltaTooLarge { bpm_a: f64, bpm_b: f64 },
}

#[derive(Debug, Clone, Serialize)]
pub struct PlanResult {
    pub ok: bool,
    pub error: Option<String>,
    pub from: AnalysisSummary,
    pub to: AnalysisSummary,
    pub chosen: ChosenPlan,
    pub artifact_id: String,
    pub diagnostics: PlanDiagnostics,
}

#[derive(Debug, Clone, Serialize)]
pub struct AnalysisSummary {
    pub track: TrackMeta,
    pub structure_source: String,
    pub structure_confidence: f64,
    pub protected_until: f64,
    pub exit_candidate_count: usize,
    pub entry_candidate_count: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct ChosenPlan {
    pub recipe: String,
    pub score: f64,
    pub evaluation: Option<crate::types::Evaluation>,
    pub exit: Option<TransitionPoint>,
    pub entry: Option<TransitionPoint>,
    pub protected_until: f64,
    pub transition_recipe: String,
    pub timeline: Vec<TimelineAction>,
    pub mix_start: Option<f64>,
    pub handoff_at: Option<f64>,
    pub audible_overlap: Option<f64>,
    pub pre_roll_duration: Option<f64>,
    pub exit_ratio: Option<f64>,
    pub energy_continuity: Option<f64>,
    pub groove_continuity: Option<f64>,
    pub tempo_compatibility: Option<f64>,
    pub rejection_reasons: Vec<String>,
    pub policy: Option<RoutePolicy>,
    pub rescue_class: String,
    pub rescue_reason: String,
    pub route_fallback_used: bool,
    pub technical_failure: bool,
    pub error_code: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct TransitionPoint {
    pub kind: String,
    pub role: String,
    pub source: String,
    pub time: Option<f64>,
    pub confidence: Option<f64>,
    pub play_from: Option<f64>,
    pub landing_at: Option<f64>,
    pub landing_type: String,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct PlanDiagnostics {
    pub route: String,
    pub preferred_exit_range: Vec<f64>,
    pub route_reasons: Vec<String>,
    pub bpm_a: f64,
    pub bpm_b: f64,
    pub structure_source: String,
    pub lyric_link_score: Option<f64>,
    pub lyric_link_reasons: Vec<String>,
    pub source_exit_count: usize,
    pub source_landing_count: usize,
    pub considered_exit_count: usize,
    pub considered_landing_count: usize,
    pub recipe_candidates_considered: usize,
    pub rejected_windows: usize,
    pub candidate_windows: usize,
}

fn compact_transition_point(candidate: Option<&Candidate>) -> Option<TransitionPoint> {
    candidate.map(|candidate| TransitionPoint {
        kind: candidate.kind.clone(),
        role: candidate.role.clone(),
        source: candidate.source.clone(),
        time: finite_or_null(candidate.time),
        confidence: finite_or_null(candidate.confidence),
        play_from: finite_or_null(candidate.play_from),
        landing_at: finite_or_null(candidate.landing_at),
        landing_type: candidate.landing_type.clone(),
    })
}

fn analysis_summary(analysis: &TrackAnalysis) -> AnalysisSummary {
    AnalysisSummary {
        track: analysis.track.clone(),
        structure_source: analysis.structure_map.structure_source.clone(),
        structure_confidence: analysis.structure_map.structure_confidence,
        protected_until: analysis.structure_map.protected_until,
        exit_candidate_count: analysis.structure_map.exit_candidates.len(),
        entry_candidate_count: analysis.structure_map.entry_candidates.len(),
    }
}

/// Analyze one side: packed beat map + LRC -> TrackAnalysis.
fn analyze_track(beat_map: &BeatMap, lrc_text: &str, fallback_key: &str) -> Result<TrackAnalysis, PlanError> {
    let mut map = beat_map.clone();
    map.expand_tuples();
    if map.camera_beats.is_empty() {
        return Err(PlanError::InsufficientAnalysis {
            reason: format!("BEATMAP_CACHE_MISS:{}", fallback_key),
        });
    }
    let track = map.track.clone().unwrap_or(TrackMeta {
        id: fallback_key.to_string(),
        title: fallback_key.to_string(),
        artist: String::new(),
        duration: map.duration,
    });
    let normalized = normalize_beat_map(&track, &map);
    let lrc_lines: Vec<LrcLine> = if lrc_text.is_empty() {
        Vec::new()
    } else {
        parse_lrc(lrc_text)
    };
    let section = analyze_section_candidates(&normalized.track, &normalized.beats, &lrc_lines, map.duration);
    let profile_input = CueProfileInput {
        track: normalized.track.clone(),
        grid_step: normalized.grid_step,
        beats: normalized.beats.clone(),
        grid_beats: Some(normalized.grid_beats.clone()),
        duration: normalized.track.duration.max(map.duration),
        candidates: section.candidates.clone(),
        musical_profile: normalized.musical_profile.clone(),
        audio_metrics: normalized.audio_metrics.clone(),
    };
    let base_profile = build_cue_profile(&profile_input);
    let structure_map = build_structure_map(&base_profile, &lrc_lines);
    let mut candidates = section.candidates.clone();
    candidates.extend(structure_map.exit_candidates.clone());
    candidates.extend(structure_map.entry_candidates.clone());
    let cue_profile = build_cue_profile(&CueProfileInput {
        candidates: candidates.clone(),
        ..profile_input
    });
    Ok(TrackAnalysis {
        track: normalized.track.clone(),
        cue_profile,
        structure_map,
        candidates,
    })
}

fn trusted_climax_time(analysis: &TrackAnalysis) -> Option<f64> {
    analysis
        .structure_map
        .sections
        .iter()
        .chain(analysis.structure_map.entry_candidates.iter())
        .find(|candidate| {
            let kind = candidate.kind.to_lowercase();
            (kind == "hook" || kind == "drop") && candidate.confidence >= 0.72 && candidate.time.is_finite()
        })
        .map(|candidate| candidate.time)
}

/// Top-level planner (port of planCuefieldTransitionFromCache).
pub fn plan_transition(req: &TransitionRequest) -> Result<PlanResult, PlanError> {
    let from = analyze_track(req.from, req.from_lrc, "from")?;
    let to = analyze_track(req.to, req.to_lrc, "to")?;

    let from_duration = from.cue_profile.duration;
    if !(from_duration > 0.0) {
        return Err(PlanError::InvalidDuration { side: "from" });
    }
    if !(to.cue_profile.duration > 0.0) {
        return Err(PlanError::InvalidDuration { side: "to" });
    }

    // BPM delta guard: 2x / half-time family mismatch rejects the plan.
    let bpm_a = from.cue_profile.bpm;
    let bpm_b = to.cue_profile.bpm;
    if bpm_a > 0.0 && bpm_b > 0.0 {
        let delta = (bpm_a - bpm_b).abs() / bpm_a.max(bpm_b);
        if delta > MAX_BPM_DELTA_RATIO {
            return Err(PlanError::BpmDeltaTooLarge { bpm_a: round(bpm_a), bpm_b: round(bpm_b) });
        }
    }

    // Listening floor.
    let structural_floor = resolve_listening_floor(Some(&from.structure_map), from_duration);
    let requested_listen_floor = finite_or_null(req.minimum_listen_until);
    let listen_floor = match requested_listen_floor {
        None => structural_floor,
        Some(requested) => structural_floor.max(from_duration.min(requested.max(0.0))),
    };
    let mut from_protected = from.structure_map.clone();
    from_protected.protected_until = listen_floor;
    let from = TrackAnalysis {
        track: from.track.clone(),
        cue_profile: from.cue_profile.clone(),
        structure_map: from_protected,
        candidates: from.candidates.clone(),
    };

    // Entry-time cap from max_entry_time (entries beyond it are dropped).
    let max_entry_time = req.max_entry_time.max(8.0).min(32.0);

    let opts = WindowPlanOptions {
        recent_recipes: &req.recent_recipes,
        enable_clean_boundary: false,
        enable_cadence_fallback: req.enable_cadence_fallback,
        max_bpm_delta_ratio: MAX_BPM_DELTA_RATIO,
    };
    let mut to_filtered = to.clone();
    let before = to_filtered.structure_map.entry_candidates.len();
    to_filtered
        .structure_map
        .entry_candidates
        .retain(|candidate| candidate.time <= max_entry_time + LANDING_TOLERANCE_SEC);
    let _ = before;

    let mut window_plan = choose_transition_window(&crate::transition_window_planner::PlanInputs {
        from_analysis: &from,
        to_analysis: &to_filtered,
        opts: &opts,
    });

    // Live end crossfade fallback: when no trusted executable plan exists and
    // cadence fallback is disabled, retry through terminal rescue.
    if req.enable_live_end_crossfade_fallback && !req.enable_cadence_fallback {
        let trusted_tier = window_plan
            .chosen
            .section_choice
            .as_ref()
            .map(|section| {
                ["magic", "usable", "usable_but_not_magic"].contains(&section.evaluation.as_ref().map(|e| e.tier.as_str()).unwrap_or(""))
            })
            .unwrap_or(false);
        let has_handoff = window_plan.chosen.timeline.iter().any(|action| action.op == "handoff");
        if !window_plan.chosen.technical_failure && (!trusted_tier || !has_handoff) {
            // fall through to terminal rescue policy re-plan
            let rescue_policy = crate::transition_window_planner::terminal_rescue_policy(
                &window_plan.policy,
                &from.cue_profile,
                listen_floor,
            );
            let rescued = crate::transition_window_planner::terminal_rescue(
                &crate::transition_window_planner::TerminalRescueInput {
                    from_analysis: &from,
                    to_analysis: &to_filtered,
                    from_profile: &from.cue_profile,
                    to_profile: &to_filtered.cue_profile,
                    protected_until: listen_floor,
                    policy: &rescue_policy,
                    rejected: &window_plan.rejected,
                    entries: &crate::transition_window_planner::landing_options(&to_filtered),
                },
            );
            if !rescued.technical_failure {
                window_plan.chosen = rescued;
                window_plan.policy = rescue_policy;
            }
        }
    }

    let selected = &window_plan.chosen;
    let policy = window_plan.policy.clone();
    let chosen_score = selected
        .section_choice
        .as_ref()
        .map(|section| section.score)
        .unwrap_or(selected.score);
    let evaluation = selected.section_choice.as_ref().and_then(|section| section.evaluation.clone());
    let technical_failure = selected.technical_failure;
    let recipe = selected.recipe_candidate.recipe.clone();
    let recipe_for_name = if technical_failure {
        "honest-start-fallback".to_string()
    } else {
        selected.section_choice.as_ref().map(|s| s.recipe.clone()).unwrap_or_else(|| recipe.clone())
    };

    let chosen = ChosenPlan {
        recipe: recipe_for_name.clone(),
        score: chosen_score,
        evaluation: evaluation.clone(),
        exit: compact_transition_point(Some(&selected.exit)),
        entry: compact_transition_point(Some(&selected.entry)),
        protected_until: listen_floor,
        transition_recipe: recipe.clone(),
        timeline: selected.timeline.clone(),
        mix_start: finite_or_null(selected.mix_start),
        handoff_at: finite_or_null(selected.handoff_at),
        audible_overlap: finite_or_null(selected.audible_overlap),
        pre_roll_duration: finite_or_null(selected.pre_roll_duration),
        exit_ratio: finite_or_null(selected.exit_ratio),
        energy_continuity: finite_or_null(selected.energy_continuity),
        groove_continuity: finite_or_null(selected.groove_continuity),
        tempo_compatibility: finite_or_null(selected.tempo_compatibility),
        rejection_reasons: selected.rejection_reasons.clone(),
        policy: Some(policy.clone()),
        rescue_class: selected.rescue_class.clone(),
        rescue_reason: selected.rescue_reason.clone(),
        route_fallback_used: selected.route_fallback_used,
        technical_failure,
        error_code: selected.error_code.clone(),
    };

    // Lyric link diagnostics.
    let to_lrc_lines = if req.to_lrc.is_empty() { Vec::new() } else { parse_lrc(req.to_lrc) };
    let from_lrc_lines = if req.from_lrc.is_empty() { Vec::new() } else { parse_lrc(req.from_lrc) };
    let climax = trusted_climax_time(&to_filtered).unwrap_or(0.0);
    let exit_time = chosen.exit.as_ref().and_then(|e| e.time).unwrap_or(0.0);
    let lyric_link = crate::lyric_link::score_lyric_link(&from_lrc_lines, &to_lrc_lines, exit_time, climax, 0.0);

    // Artifact id: sha1 of a stable serialization of the chosen plan.
    let artifact_id = {
        let mut hasher = Sha1::new();
        hasher.update(serde_json::to_vec(&chosen).unwrap_or_default());
        hex::encode(hasher.finalize())
    };

    let structure_source = if from.structure_map.structure_source == "lyric+beat"
        && to_filtered.structure_map.structure_source == "lyric+beat"
    {
        "lyric+beat"
    } else {
        "beat-only"
    };

    Ok(PlanResult {
        ok: !technical_failure,
        error: if technical_failure {
            Some(if chosen.error_code.is_empty() {
                "CUEFIELD_TECHNICAL_FAILURE".to_string()
            } else {
                chosen.error_code.clone()
            })
        } else {
            None
        },
        from: analysis_summary(&from),
        to: analysis_summary(&to_filtered),
        chosen,
        artifact_id,
        diagnostics: PlanDiagnostics {
            route: policy.route.clone(),
            preferred_exit_range: policy.preferred_exit_range.clone(),
            route_reasons: policy.reasons.clone(),
            bpm_a: round(bpm_a),
            bpm_b: round(bpm_b),
            structure_source: structure_source.to_string(),
            lyric_link_score: Some(lyric_link.score),
            lyric_link_reasons: lyric_link.reasons.iter().take(4).cloned().collect(),
            source_exit_count: window_plan.diagnostics.source_exit_count,
            source_landing_count: window_plan.diagnostics.source_landing_count,
            considered_exit_count: window_plan.diagnostics.considered_exit_count,
            considered_landing_count: window_plan.diagnostics.considered_landing_count,
            recipe_candidates_considered: window_plan.diagnostics.recipe_candidates_considered,
            rejected_windows: window_plan.rejected.len(),
            candidate_windows: window_plan.candidates.len(),
        },
    })
}

/// Public helper so callers can inspect the landing kind of the chosen entry.
pub fn chosen_entry_landing_kind(result: &PlanResult) -> String {
    match &result.chosen.entry {
        Some(point) => {
            if !point.landing_type.is_empty() {
                point.landing_type.clone()
            } else {
                landing_kind(&Candidate {
                    kind: point.kind.clone(),
                    source: point.source.clone(),
                    landing_type: point.landing_type.clone(),
                    ..Default::default()
                })
            }
        }
        None => "start".to_string(),
    }
}
