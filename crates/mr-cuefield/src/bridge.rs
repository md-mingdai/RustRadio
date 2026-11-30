//! Port of cuefield/mineradio-bridge.js: top-level `plan_transition`
//! orchestrator. Analyzes candidates -> cue profiles -> structure maps ->
//! listening floor -> chooseTransitionWindow -> the chosen result struct with
//! recipe/score/evaluation/exit/entry/protectedUntil/timeline/mixStart/
//! handoffAt/audibleOverlap/rejectionReasons/policy.
//!
//! Cadence fallback plumbing: `opts.boundaryEvidence` / `opts.tailEvidence`
//! normalization, the enableCadenceFallback base options, and the live
//! end-crossfade retry that re-plans once with cadence fallback enabled and
//! tail evidence built from cached edge evidence.
//!
//! Error codes ported: BEATMAP_CACHE_MISS / INVALID_DURATION /
//! BPM_DELTA_TOO_LARGE / TERMINAL_RESCUE_* surface as PlanError variants.

use serde::Serialize;
use sha1::{Digest, Sha1};

use crate::adapter::{normalize_beat_map, BeatMap};
pub use crate::adapter::ExitBias;
use crate::boundary_evidence::{exact_known_vocal_state, BoundaryEvidence};
use crate::contracts::{resolve_listening_floor, LANDING_TOLERANCE_SEC};
use crate::cue_profile::{build_cue_profile, CueProfileInput};
use crate::lrc_anchors::{parse_lrc, LrcLine};
use crate::numeric::{finite_or_null, round};
use crate::section_candidates::analyze_section_candidates;
use crate::structure_map::build_structure_map;
use crate::transition_window_planner::{
    choose_transition_window, landing_kind, CadenceFallback, TailEvidence, TrackAnalysis,
    WindowPlan, WindowPlanOptions,
};
use crate::types::{Candidate, RoutePolicy, TimelineAction, TrackMeta};

pub const MAX_BPM_DELTA_RATIO: f64 = 0.5;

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
    /// Cadence boundary evidence (JS: `opts.boundaryEvidence`); consumed only
    /// when `enable_cadence_fallback` is true.
    pub boundary_evidence: Vec<BoundaryEvidence>,
    /// Outgoing/incoming tail evidence (JS: `opts.tailEvidence`); consumed
    /// only when `enable_cadence_fallback` is true (the live end crossfade
    /// fallback builds its own from cached edge evidence).
    pub tail_evidence: Option<TailEvidence>,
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
            boundary_evidence: Vec::new(),
            tail_evidence: None,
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
    /// Audible end of the outgoing track (JS `chosen.effectiveSourceEnd`).
    pub effective_source_end: Option<f64>,
    /// Present only when a cadence route produced the plan (JS
    /// `chosen.cadenceFallback`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cadence_fallback: Option<CadenceFallback>,
}

/// Live end-crossfade retry diagnostics (JS `diagnostics.liveEndCrossfade`).
#[derive(Debug, Clone, Serialize)]
pub struct LiveEndCrossfadeDiagnostics {
    /// 'preserved-current-plan' | 'end-of-track-crossfade' | '' on failure.
    pub mode: String,
    pub duration: Option<f64>,
    pub pre_roll_duration: Option<f64>,
    pub evidence_confidence: Option<f64>,
    pub failure_code: String,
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
    /// Cadence fallback summary (JS `diagnostics.cadenceFallback`; null when
    /// no cadence route ran).
    pub cadence_fallback: Option<CadenceFallback>,
    /// Present only when the live end-crossfade fallback ran (JS
    /// `diagnostics.liveEndCrossfade`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live_end_crossfade: Option<LiveEndCrossfadeDiagnostics>,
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

/// JS `finiteOrNull` on an already-typed optional number.
fn finite_opt(value: Option<f64>) -> Option<f64> {
    value.filter(|number| number.is_finite())
}

/// Port of mineradio-bridge.js normalizeBoundaryEvidence: compact numeric
/// fields, exact vocal-state membership, canonical source labels.
fn normalize_boundary_evidence(value: &[BoundaryEvidence]) -> Vec<BoundaryEvidence> {
    value
        .iter()
        .take(16)
        .map(|item| BoundaryEvidence {
            time: finite_opt(item.time),
            audio_boundary_distance: finite_opt(item.audio_boundary_distance),
            bar_boundary_distance: finite_opt(item.bar_boundary_distance),
            level_before_db: finite_opt(item.level_before_db),
            level_after_db: finite_opt(item.level_after_db),
            level_drop_db: finite_opt(item.level_drop_db),
            spectral_change: finite_opt(item.spectral_change),
            sustain_ratio: finite_opt(item.sustain_ratio),
            silence_after_ms: finite_opt(item.silence_after_ms),
            silence_after_db: finite_opt(item.silence_after_db),
            confidence: finite_opt(item.confidence),
            vocal_state: exact_known_vocal_state(&item.vocal_state),
            sources: {
                let mut labels: Vec<String> = Vec::new();
                for source in &item.sources {
                    let label = source.trim().to_lowercase();
                    if crate::boundary_evidence::BOUNDARY_SOURCE_LABELS.contains(&label.as_str())
                        && !labels.contains(&label)
                    {
                        labels.push(label);
                    }
                }
                labels.truncate(5);
                labels
            },
        })
        .collect()
}

/// Port of mineradio-bridge.js normalizeTailEvidence.
fn normalize_tail_evidence(value: &TailEvidence) -> TailEvidence {
    TailEvidence {
        audible_end: finite_opt(value.audible_end),
        container_end: finite_opt(value.container_end),
        to_audible_start: finite_opt(value.to_audible_start),
        requested_duration: finite_opt(value.requested_duration),
        from_vocal_state: exact_known_vocal_state(&value.from_vocal_state),
        to_vocal_state: exact_known_vocal_state(&value.to_vocal_state),
        confidence: finite_opt(value.confidence),
    }
}

/// Validated edge evidence of one cached map (JS cachedEdgeEvidence).
struct CachedEdgeEvidence {
    audible_start: f64,
    audible_end: f64,
    container_end: f64,
    confidence: f64,
}

fn cached_edge_evidence(map: &BeatMap) -> Option<CachedEdgeEvidence> {
    let source = map.edge_evidence.as_ref()?;
    let duration = finite_or_null(map.duration)?;
    let audible_start = finite_opt(source.audible_start)?;
    let audible_end = finite_opt(source.audible_end)?;
    let container_end = finite_opt(source.container_end)?;
    let confidence = finite_opt(source.confidence)?;
    if duration <= 0.0
        || audible_start < 0.0
        || audible_start > 5.05
        || audible_end < audible_start
        || container_end <= 0.0
        || audible_end > container_end + 0.05
        || (container_end - duration).abs() > 0.5
        || confidence < 0.5
        || confidence > 1.0
    {
        return None;
    }
    Some(CachedEdgeEvidence {
        audible_start,
        audible_end: audible_end.min(container_end).min(duration),
        container_end: container_end.min(duration),
        confidence,
    })
}

/// Port of mineradio-bridge.js buildLiveTailEvidence (exported in JS): tail
/// evidence built from the measured audible edges of both cached beat maps.
pub fn build_live_tail_evidence(from_map: &BeatMap, to_map: &BeatMap) -> Option<TailEvidence> {
    let from = cached_edge_evidence(from_map)?;
    let to = cached_edge_evidence(to_map)?;
    Some(TailEvidence {
        audible_end: Some(from.audible_end),
        container_end: Some(from.container_end),
        to_audible_start: Some(to.audible_start),
        requested_duration: Some(1.6),
        from_vocal_state: "unknown".to_string(),
        to_vocal_state: "unknown".to_string(),
        confidence: Some(round(from.confidence.min(to.confidence))),
    })
}

/// Port of mineradio-bridge.js trustedExecutableWindowPlan.
fn trusted_executable_window_plan(plan: &WindowPlan) -> bool {
    let chosen = &plan.chosen;
    let recipe = chosen.recipe_candidate.recipe.as_str();
    let tier = chosen
        .section_choice
        .as_ref()
        .and_then(|section| section.evaluation.as_ref())
        .map(|evaluation| evaluation.tier.as_str())
        .unwrap_or("");
    let trusted_tier = ["magic", "usable", "usable_but_not_magic"].contains(&tier);
    !chosen.technical_failure
        && !recipe.is_empty()
        && recipe != "technical-failure"
        && recipe != "honest-start-fallback"
        && trusted_tier
        && chosen.timeline.iter().any(|action| action.op == "handoff")
}

/// Port of mineradio-bridge.js validLiveEndCrossfadeWindow.
fn valid_live_end_crossfade_window(plan: &WindowPlan) -> bool {
    let chosen = &plan.chosen;
    let play: Vec<&TimelineAction> = chosen
        .timeline
        .iter()
        .filter(|action| action.deck == "B" && action.op == "play")
        .collect();
    let duration = chosen
        .cadence_fallback
        .as_ref()
        .and_then(|fallback| finite_or_null(fallback.crossfade_duration));
    !chosen.technical_failure
        && chosen.recipe_candidate.recipe == "end-of-track-crossfade"
        && play.len() == 1
        && play[0].at.and_then(finite_or_null) == Some(0.0)
        && duration.map(|value| value > 0.0).unwrap_or(false)
        && finite_or_null(chosen.mix_start).is_some()
        && finite_or_null(chosen.handoff_at).is_some()
        && chosen.handoff_at > chosen.mix_start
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

    // Cadence fallback inputs (JS: baseWindowOptions carries the evidence
    // payloads only when enableCadenceFallback is true).
    let cadence_fallback_enabled = req.enable_cadence_fallback;
    let boundary_evidence = if cadence_fallback_enabled {
        normalize_boundary_evidence(&req.boundary_evidence)
    } else {
        Vec::new()
    };
    let tail_evidence = if cadence_fallback_enabled {
        req.tail_evidence.as_ref().map(normalize_tail_evidence)
    } else {
        None
    };
    let opts = WindowPlanOptions {
        recent_recipes: &req.recent_recipes,
        enable_clean_boundary: false,
        enable_cadence_fallback: cadence_fallback_enabled,
        boundary_evidence: &boundary_evidence,
        tail_evidence: tail_evidence.as_ref(),
        max_bpm_delta_ratio: MAX_BPM_DELTA_RATIO,
    };
    let mut to_filtered = to.clone();
    to_filtered
        .structure_map
        .entry_candidates
        .retain(|candidate| candidate.time <= max_entry_time + LANDING_TOLERANCE_SEC);
    let mut window_plan = choose_transition_window(&crate::transition_window_planner::PlanInputs {
        from_analysis: &from,
        to_analysis: &to_filtered,
        opts: &opts,
    });

    // Live end crossfade fallback (JS: skipped when cadence fallback is
    // already enabled): keep a trusted executable plan, otherwise re-plan once
    // with enableCadenceFallback: true and tail evidence from the cached edge
    // evidence, adopting the result only when it is a valid end-of-track
    // crossfade window.
    let mut live_end_crossfade: Option<LiveEndCrossfadeDiagnostics> = None;
    if req.enable_live_end_crossfade_fallback && !cadence_fallback_enabled {
        if trusted_executable_window_plan(&window_plan) {
            live_end_crossfade = Some(LiveEndCrossfadeDiagnostics {
                mode: "preserved-current-plan".to_string(),
                duration: None,
                pre_roll_duration: None,
                evidence_confidence: None,
                failure_code: String::new(),
            });
        } else if let Some(tail) = build_live_tail_evidence(req.from, req.to) {
            let fallback_opts = WindowPlanOptions {
                recent_recipes: &req.recent_recipes,
                enable_clean_boundary: false,
                enable_cadence_fallback: true,
                boundary_evidence: &[],
                tail_evidence: Some(&tail),
                max_bpm_delta_ratio: MAX_BPM_DELTA_RATIO,
            };
            let fallback_plan =
                choose_transition_window(&crate::transition_window_planner::PlanInputs {
                    from_analysis: &from,
                    to_analysis: &to_filtered,
                    opts: &fallback_opts,
                });
            if valid_live_end_crossfade_window(&fallback_plan) {
                live_end_crossfade = Some(LiveEndCrossfadeDiagnostics {
                    mode: "end-of-track-crossfade".to_string(),
                    duration: fallback_plan
                        .chosen
                        .cadence_fallback
                        .as_ref()
                        .and_then(|fallback| finite_or_null(fallback.crossfade_duration)),
                    pre_roll_duration: finite_or_null(fallback_plan.chosen.pre_roll_duration),
                    evidence_confidence: tail.confidence.and_then(finite_or_null),
                    failure_code: String::new(),
                });
                window_plan = fallback_plan;
            } else {
                live_end_crossfade = Some(LiveEndCrossfadeDiagnostics {
                    mode: String::new(),
                    duration: None,
                    pre_roll_duration: None,
                    evidence_confidence: tail.confidence.and_then(finite_or_null),
                    failure_code: "UNEXPECTED_FALLBACK_RECIPE".to_string(),
                });
            }
        } else {
            live_end_crossfade = Some(LiveEndCrossfadeDiagnostics {
                mode: String::new(),
                duration: None,
                pre_roll_duration: None,
                evidence_confidence: None,
                failure_code: "EDGE_EVIDENCE_UNAVAILABLE".to_string(),
            });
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
        effective_source_end: finite_or_null(selected.effective_source_end),
        cadence_fallback: selected.cadence_fallback.clone(),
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
            cadence_fallback: selected.cadence_fallback.clone(),
            live_end_crossfade,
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
                    ..crate::transition_window_planner::DefaultCandidate::default_candidate()
                })
            }
        }
        None => "start".to_string(),
    }
}
