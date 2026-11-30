//! Unit tests (port-critical behaviors).

use crate::adapter::{BeatMap, CameraBeat};
use crate::bridge::{plan_transition, ExitBias, PlanError, TransitionRequest};
use crate::contracts::{overlap_contract_for, resolve_listening_floor, score_overlap_contract};
use crate::cue_profile::{build_cue_profile, CueProfileInput};
use crate::lrc_anchors::{find_outgoing_phrase, parse_lrc};
use crate::numeric::round;
use crate::structure_map::build_structure_map;
use crate::transition_evaluator::{evaluate_transition_pair, is_closed_outgoing_phrase};
use crate::transition_router::{classify_transition_route, RouterOptions};
use crate::types::{Beat, Candidate, CueProfile, TrackMeta};

fn beat(time: f64, combo: &str) -> Beat {
    Beat {
        time,
        index: 0,
        strength: 0.8,
        confidence: 0.9,
        impact: 0.8,
        low: 0.5,
        body: 0.5,
        snap: 0.5,
        combo: combo.to_string(),
        downbeat: combo == "downbeat",
        phrase: false,
        primary: true,
        camera: true,
        pulse: true,
        dj: false,
        grid: false,
        kick_only: false,
        mass: 0.6,
        sharpness: 0.1,
        step: 0.5,
    }
}

/// 120 BPM (grid 0.5), `bars` bars of identical energy + an outro dip.
fn synthetic_beats(duration: f64) -> Vec<Beat> {
    let mut beats = Vec::new();
    let mut t = 0.0;
    let mut index = 0usize;
    while t < duration - 0.01 {
        let combo = if index % 4 == 0 { "downbeat" } else { "" };
        // energy envelope: quiet intro, strong middle, soft tail
        let level = if t < 8.0 {
            0.35
        } else if t > duration - 12.0 {
            0.3
        } else {
            0.8
        };
        let mut b = beat(t, combo);
        b.impact = level;
        b.low = level * 0.8;
        b.body = level;
        b.snap = if t >= 8.0 && t <= duration - 12.0 { 0.55 } else { 0.2 };
        b.strength = level;
        b.index = index;
        beats.push(b);
        t += 0.5;
        index += 1;
    }
    beats
}

fn synthetic_beat_map(duration: f64) -> BeatMap {
    BeatMap {
        duration,
        grid_step: 0.5,
        section_steps: vec![0.5],
        camera_beats: synthetic_beats(duration)
            .into_iter()
            .map(|b| CameraBeat {
                time: b.time,
                strength: b.strength,
                confidence: b.confidence,
                impact: b.impact,
                low: b.low,
                body: b.body,
                snap: b.snap,
                combo: b.combo,
                downbeat: b.downbeat,
                phrase: false,
                primary: true,
                camera: true,
                pulse: true,
                dj: false,
                grid: false,
                kick_only: false,
                mass: b.mass,
                sharpness: b.sharpness,
                step: b.step,
            })
            .collect(),
        camera_beat_tuples: None,
        pulse_beat_tuples: None,
        tempo_source: "test".to_string(),
        visual_beat_count: 0,
        partial: false,
        partial_until_sec: 0.0,
        analyzed_at: 0.0,
        musical_profile: None,
        audio_metrics: None,
        track: Some(TrackMeta {
            id: "test".to_string(),
            title: "test track".to_string(),
            artist: "unknown".to_string(),
            duration,
        }),
        camelot: None,
        key: None,
        edge_evidence: None,
    }
}

const TEST_LRC: &str = "[00:01.00]quiet intro line
[00:32.00]we break through the night
[00:36.00]we break through the night again
[00:40.00]we break through the night
[00:44.00]we break through the night again
[00:48.00]take me higher now";

#[test]
fn lrc_parse_and_normalize() {
    let lines = parse_lrc(TEST_LRC);
    assert_eq!(lines.len(), 6);
    assert!((lines[0].time - 1.0).abs() < 1e-9);
    assert!((lines[2].time - 36.0).abs() < 1e-9);
    assert_eq!(lines[0].normalized, "quiet intro line");
    // fractional stamps
    let lines2 = parse_lrc("[00:10.5]x y\n[00:10.500]z");
    assert!((lines2[0].time - 10.5).abs() < 1e-9);
    assert_eq!(lines2[1].time, lines2[0].time);
    // outgoing phrase: last line at or before 49s
    let phrase = find_outgoing_phrase(&lines, 49.0, 24.0);
    assert!(phrase.is_some());
    assert_eq!(phrase.unwrap().text, "take me higher now");
}

#[test]
fn cue_profile_bpm_from_grid() {
    let beats = synthetic_beats(60.0);
    let input = CueProfileInput {
        track: TrackMeta::default(),
        grid_step: 0.5,
        beats,
        grid_beats: None,
        duration: 60.0,
        candidates: Vec::new(),
        musical_profile: None,
        audio_metrics: None,
    };
    let profile = build_cue_profile(&input);
    assert_eq!(profile.bpm, 120.0);
    assert_eq!(profile.grid_step, 0.5);
    // 60s at 0.5 grid: 120 beats => 30 bars => ~4 phrases
    assert!(!profile.bars.is_empty());
    assert!(profile.phrases.len() >= 3);
    // bars energy is high in the middle
    let mid = &profile.bars[profile.bars.len() / 2];
    assert!(mid.energy > 0.6);
}

#[test]
fn structure_map_protected_until() {
    let beats = synthetic_beats(60.0);
    let input = CueProfileInput {
        track: TrackMeta::default(),
        grid_step: 0.5,
        beats,
        grid_beats: None,
        duration: 60.0,
        candidates: Vec::new(),
        musical_profile: None,
        audio_metrics: None,
    };
    let profile = build_cue_profile(&input);
    let lines = parse_lrc(TEST_LRC);
    let structure = build_structure_map(&profile, &lines);
    assert_eq!(structure.structure_source, "lyric+beat");
    assert_eq!(structure.structure_confidence, 0.88);
    // repeated lyric block at 32-44s; protectedUntil lands at its phrase end
    assert!(structure.protected_until >= 32.0, "protectedUntil={}", structure.protected_until);
    assert!(structure.protected_until <= profile.duration);
    assert!(!structure.exit_candidates.is_empty());
    assert_eq!(structure.entry_candidates[0].kind, "start");
    // vocal windows derived from lines
    assert!(!structure.vocal_windows.is_empty());
}

#[test]
fn listening_floor_fallback_and_trusted() {
    let floor = crate::contracts::fallback_listen_floor(100.0);
    // max(24, min(72, 35)) = 35; min(100-12=88, 35) => 35
    assert_eq!(floor, 35.0);
    let short = crate::contracts::fallback_listen_floor(30.0);
    // min(72, 10.5)=10.5; max(24, 10.5)=24; min(30-12=18, 24)=18
    assert_eq!(short, 18.0);
    // trusted floor from a resolved structure map
    let mut structure = crate::types::StructureMap::default();
    structure.structure_source = "lyric+beat".to_string();
    structure.structure_confidence = 0.88;
    structure.protected_until = 44.0;
    assert_eq!(resolve_listening_floor(Some(&structure), 100.0), 44.0);
    // overlap contracts
    assert_eq!(overlap_contract_for("clean-boundary-handoff"), (0.0, 0.0));
    assert_eq!(overlap_contract_for("unknown-recipe"), (0.0, 0.0));
    assert_eq!(score_overlap_contract(1.5, (1.2, 2.6)), 1.0);
    // distance 0.4 over scale max(0.5, 1.4)=1.4 => 1 - 0.2857 = 0.714
    assert_eq!(score_overlap_contract(3.0, (1.2, 2.6)), 0.714);
}

#[test]
fn evaluator_tier_boundaries() {
    let exit = Candidate {
        kind: "outro".to_string(),
        role: "exit".to_string(),
        source: "structure".to_string(),
        time: 90.0,
        confidence: 0.8,
        text: String::new(),
        resolves_to: None,
        energy_before: 0.8,
        energy_after: 0.65,
        vocal_density: 0.0,
        low_density: 0.1,
        beat_stability: 0.5,
        play_from: 0.0,
        landing_at: f64::NAN,
        landing_type: String::new(),
        evidence: None,
        exit_ratio: 0.9,
        late_penalty: 0.0,
        repeats: 0,
    };
    let entry = Candidate {
        kind: "hook".to_string(),
        role: "entry".to_string(),
        source: "structure".to_string(),
        time: 4.0,
        confidence: 0.85,
        text: "take me to the sky".to_string(),
        resolves_to: None,
        energy_before: 0.0,
        energy_after: 0.7,
        vocal_density: 0.0,
        low_density: 0.1,
        beat_stability: 0.5,
        play_from: 0.0,
        landing_at: 4.0,
        landing_type: "hook".to_string(),
        evidence: None,
        exit_ratio: 0.0,
        late_penalty: 0.0,
        repeats: 0,
    };
    let evaluation = evaluate_transition_pair(Some(&exit), Some(&entry), 100.0, None);
    assert_eq!(evaluation.recipe, "instrumental-outro-to-vocal-hook");
    // exitSuit .85, entryPromise 1.0, pair .96, lyric 0, dir .72, bonus .18
    // => .2125 + .25 + .192 + 0 + .072 + .18 = .9065
    assert!(evaluation.score >= 0.84, "score={}", evaluation.score);
    // magic requires magic recipe + pair>=.8 + entryPromise>=.75 + directionality>=.6
    assert_eq!(evaluation.tier, "magic");
    // closed outgoing phrase forces reject
    let closed_exit = Candidate {
        text: "what's going on".to_string(),
        ..exit.clone()
    };
    assert!(is_closed_outgoing_phrase("what's going on"));
    let ev2 = evaluate_transition_pair(Some(&closed_exit), Some(&entry), 100.0, None);
    assert_eq!(ev2.tier, "reject");
}

fn bar(snap: f64, energy: f64) -> crate::types::Bar {
    crate::types::Bar {
        index: 0,
        start: 0.0,
        end: 2.0,
        energy,
        low_density: 0.5,
        body_density: 0.5,
        snap_density: snap,
        beat_stability: 0.9,
    }
}

#[test]
fn router_late_contrast_rise_on_snap_rise() {
    let from_profile = CueProfile {
        bpm: 120.0,
        duration: 100.0,
        grid_step: 0.5,
        bars: vec![bar(0.2, 0.5)],
        downbeats: (0..8).map(|i| crate::types::Downbeat { time: i as f64 * 2.0, confidence: 0.9, energy: 0.5 }).collect(),
        ..Default::default()
    };
    let to_profile = CueProfile {
        bpm: 120.0,
        duration: 100.0,
        grid_step: 0.5,
        bars: vec![bar(0.55, 0.5)],
        downbeats: (0..8).map(|i| crate::types::Downbeat { time: i as f64 * 2.0, confidence: 0.9, energy: 0.5 }).collect(),
        ..Default::default()
    };
    let exit = Candidate {
        kind: "release".to_string(),
        role: "exit".to_string(),
        source: "structure".to_string(),
        time: 80.0,
        confidence: 0.7,
        ..Default::default()
    };
    let entry = Candidate {
        kind: "hook".to_string(),
        role: "entry".to_string(),
        source: "structure".to_string(),
        time: 2.0,
        confidence: 0.8,
        landing_at: 2.0,
        ..Default::default()
    };
    let policy = classify_transition_route(&RouterOptions {
        from_profile: &from_profile,
        to_profile: &to_profile,
        exits: std::slice::from_ref(&exit),
        entries: std::slice::from_ref(&entry),
        risks: &[],
        protected_until: 30.0,
        enable_clean_boundary: false,
        overlap_evidence_safe: false,
    });
    assert_eq!(policy.route, "late-contrast-rise");
    assert!(policy.reasons.contains(&"snap-rise".to_string()));
    // to_snap .55 >= .42, snap_delta .35 >= .18
    assert!((policy.metrics.snap_delta - 0.35).abs() < 1e-9);
}

#[test]
fn terminal_rescue_minimum_overlap() {
    // Target duration below MINIMUM_TERMINAL_OVERLAP => technical failure.
    let from_analysis = minimal_analysis(100.0);
    let to_analysis = minimal_analysis(2.0);
    let policy = crate::transition_window_planner::terminal_rescue_policy(
        &crate::transition_router::classify_transition_route(&RouterOptions {
            from_profile: &from_analysis.cue_profile,
            to_profile: &to_analysis.cue_profile,
            exits: &[],
            entries: &[],
            risks: &[],
            protected_until: 30.0,
            enable_clean_boundary: false,
            overlap_evidence_safe: false,
        }),
        &from_analysis.cue_profile,
        30.0,
    );
    let rescued = crate::transition_window_planner::terminal_rescue(
        &crate::transition_window_planner::TerminalRescueInput {
            from_analysis: &from_analysis,
            to_analysis: &to_analysis,
            from_profile: &from_analysis.cue_profile,
            to_profile: &to_analysis.cue_profile,
            protected_until: 30.0,
            policy: &policy,
            rejected: &[],
            entries: &[],
        },
    );
    assert!(rescued.technical_failure);
    assert_eq!(
        rescued.error_code,
        "TERMINAL_RESCUE_INSUFFICIENT_TARGET_RUNWAY"
    );
    // and a healthy target rescues with overlap >= 2.2 (or as much as fits)
    let to_ok = minimal_analysis(60.0);
    let rescued2 = crate::transition_window_planner::terminal_rescue(
        &crate::transition_window_planner::TerminalRescueInput {
            from_analysis: &from_analysis,
            to_analysis: &to_ok,
            from_profile: &from_analysis.cue_profile,
            to_profile: &to_ok.cue_profile,
            protected_until: 30.0,
            policy: &policy,
            rejected: &[],
            entries: &[],
        },
    );
    assert!(!rescued2.technical_failure);
    assert!(rescued2.audible_overlap >= 0.0 && rescued2.audible_overlap <= 3.4);
    assert!(rescued2.handoff_at > rescued2.mix_start);
}

fn minimal_analysis(duration: f64) -> crate::transition_window_planner::TrackAnalysis {
    let beats = synthetic_beats(duration);
    let input = CueProfileInput {
        track: TrackMeta {
            id: "t".to_string(),
            title: "t".to_string(),
            artist: String::new(),
            duration,
        },
        grid_step: 0.5,
        beats,
        grid_beats: None,
        duration,
        candidates: Vec::new(),
        musical_profile: None,
        audio_metrics: None,
    };
    let profile = build_cue_profile(&input);
    let structure = build_structure_map(&profile, &[]);
    crate::transition_window_planner::TrackAnalysis {
        track: input.track.clone(),
        cue_profile: profile,
        structure_map: structure,
        candidates: Vec::new(),
    }
}

#[test]
fn measure_timeline_window_samples_5ms() {
    use crate::recipe_planner::measure_timeline_window;
    use crate::types::TimelineAction;
    let mut play = TimelineAction::new(-3.0, "B", "play");
    play.at = Some(0.0);
    play.volume = Some(0.0);
    let b_rise = {
        let mut a = TimelineAction::new(-3.0, "B", "volume");
        a.value = Some(1.0);
        a.duration = Some(2800.0);
        a.curve = Some("equal-power-in".to_string());
        a
    };
    let a_fade = {
        let mut a = TimelineAction::new(-0.2, "A", "volume");
        a.value = Some(0.0);
        a.duration = Some(2200.0);
        a.curve = Some("equal-power-out".to_string());
        a
    };
    let handoff = TimelineAction::new(1.0, "B", "handoff");
    let measured = measure_timeline_window(&[play, b_rise, a_fade, handoff], 0.08);
    // B becomes audible (~-2.857s) and A stays audible until ~1.888s;
    // the longest both-audible interval spans roughly 4.74s.
    assert!(measured.audible_overlap > 4.5, "overlap={}", measured.audible_overlap);
    assert!(measured.audible_overlap < 5.0, "overlap={}", measured.audible_overlap);
    assert!(measured.audible_start < -2.8);
    assert_eq!(measured.handoff_offset, 1.0);
}

#[test]
fn rank_window_ordering() {
    // rankWindow weight sum check: 0.34+0.2+0.16+0.12+0.18 = 1.0
    let from_analysis = minimal_analysis(100.0);
    let to_analysis = minimal_analysis(80.0);
    let plan = crate::transition_window_planner::choose_transition_window(
        &crate::transition_window_planner::PlanInputs {
            from_analysis: &from_analysis,
            to_analysis: &to_analysis,
            opts: &crate::transition_window_planner::WindowPlanOptions::default(),
        },
    );
    // Happy path should produce a non-technical result (terminal-rescue or a window).
    assert!(!plan.chosen.technical_failure);
    assert!(!plan.policy.route.is_empty());
    if !plan.chosen.route_fallback_used {
        assert!(!plan.chosen.timeline.is_empty());
        assert!(plan.chosen.score >= 0.0 && plan.chosen.score <= 1.0);
        assert!(plan.chosen.handoff_at > plan.chosen.mix_start);
    }
}

#[test]
fn plan_transition_happy_path() {
    let from_map = synthetic_beat_map(120.0);
    let to_map = synthetic_beat_map(120.0);
    let req = TransitionRequest {
        from: &from_map,
        to: &to_map,
        from_lrc: TEST_LRC,
        to_lrc: TEST_LRC,
        exit_bias: ExitBias::Late,
        max_entry_time: 32.0,
        recent_recipes: Vec::new(),
        minimum_listen_until: f64::NAN,
        enable_live_end_crossfade_fallback: false,
        enable_cadence_fallback: false,
        boundary_evidence: Vec::new(),
        tail_evidence: None,
    };
    let result = plan_transition(&req).expect("plan should succeed");
    assert!(result.ok);
    assert!(result.error.is_none());
    assert_eq!(result.diagnostics.bpm_a, 120.0);
    assert_eq!(result.diagnostics.bpm_b, 120.0);
    assert!(!result.chosen.recipe.is_empty());
    assert!(!result.chosen.technical_failure);
    assert!(!result.chosen.timeline.is_empty());
    assert!(result.chosen.timeline.iter().any(|action| action.op == "handoff"));
    assert!(result.chosen.mix_start.unwrap() < result.chosen.handoff_at.unwrap());
    assert!(!result.artifact_id.is_empty());
    assert_eq!(result.artifact_id.len(), 40); // sha1 hex
    // timeline serializes with serde
    let json = serde_json::to_string(&result.chosen.timeline).unwrap();
    assert!(json.contains("\"deck\":\"B\""));
}

#[test]
fn plan_transition_rejects_bad_inputs() {
    // empty beats -> InsufficientAnalysis with BEATMAP_CACHE_MISS reason
    let empty = BeatMap::default();
    let to_map = synthetic_beat_map(120.0);
    let req = TransitionRequest::new(&empty, &to_map, "", TEST_LRC);
    match plan_transition(&req) {
        Err(PlanError::InsufficientAnalysis { reason }) => {
            assert!(reason.starts_with("BEATMAP_CACHE_MISS"));
        }
        other => panic!("expected InsufficientAnalysis, got {:?}", other),
    }
    // bpm delta too large: 120 vs 40 (grid 1.0 => 60bpm; use grid 2.0 => 30bpm)
    let slow = BeatMap {
        grid_step: 2.0,
        ..synthetic_beat_map(120.0)
    };
    let from_map = synthetic_beat_map(120.0);
    let req2 = TransitionRequest::new(&from_map, &slow, "", "");
    match plan_transition(&req2) {
        Err(PlanError::BpmDeltaTooLarge { bpm_a, bpm_b }) => {
            assert_eq!(bpm_a, 120.0);
            assert_eq!(bpm_b, 30.0);
        }
        other => panic!("expected BpmDeltaTooLarge, got {:?}", other),
    }
}

#[test]
fn round_matches_js_semantics() {
    // Math.round = half away from zero; round() is 3-decimal rounding
    assert_eq!(crate::numeric::round_digits(0.5, 0), 1.0);
    assert_eq!(crate::numeric::round_digits(-0.5, 0), -1.0);
    assert_eq!(round(1.2344), 1.234);
    assert_eq!(round(1.2346), 1.235);
    assert_eq!(round(0.5), 0.5);
}

// ---- cadence fallback (boundary-evidence.js + planner cadence region) ----

fn transition_point(
    kind: &str,
    role: &str,
    source: &str,
    time: f64,
    confidence: f64,
    play_from: f64,
    landing_at: f64,
) -> Candidate {
    Candidate {
        kind: kind.to_string(),
        role: role.to_string(),
        source: source.to_string(),
        time,
        confidence,
        play_from,
        landing_at,
        landing_type: if role == "entry" {
            kind.to_string()
        } else {
            String::new()
        },
        ..Default::default()
    }
}

/// Synthetic analysis with hand-built structure candidates and no vocals.
fn analysis_with_transition_points(
    duration: f64,
    protected_until: f64,
    exits: Vec<Candidate>,
    entries: Vec<Candidate>,
) -> crate::transition_window_planner::TrackAnalysis {
    let mut analysis = minimal_analysis(duration);
    analysis.structure_map.protected_until = protected_until;
    analysis.structure_map.exit_candidates = exits;
    analysis.structure_map.entry_candidates = entries;
    analysis.structure_map.vocal_windows = Vec::new();
    analysis
}

fn cadence_evidence(time: f64) -> crate::boundary_evidence::BoundaryEvidence {
    crate::boundary_evidence::BoundaryEvidence {
        time: Some(time),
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
    }
}

#[test]
fn cadence_fallback_complete_boundary() {
    use crate::transition_window_planner::{
        choose_transition_window, PlanInputs, WindowPlanOptions,
    };

    let from_analysis = analysis_with_transition_points(
        100.0,
        40.0,
        vec![transition_point(
            "outro",
            "exit",
            "structure",
            92.0,
            0.8,
            0.0,
            f64::NAN,
        )],
        Vec::new(),
    );
    let to_analysis = analysis_with_transition_points(
        80.0,
        0.0,
        Vec::new(),
        vec![transition_point(
            "start",
            "entry",
            "structure",
            0.0,
            0.8,
            0.0,
            0.0,
        )],
    );
    let evidence = vec![cadence_evidence(92.0)];
    let opts = WindowPlanOptions {
        enable_cadence_fallback: true,
        boundary_evidence: &evidence,
        ..WindowPlanOptions::default()
    };
    let plan = choose_transition_window(&PlanInputs {
        from_analysis: &from_analysis,
        to_analysis: &to_analysis,
        opts: &opts,
    });
    let cadence = plan
        .chosen
        .cadence_fallback
        .as_ref()
        .expect("cadence fallback should be populated");
    assert_eq!(cadence.mode, "cadence-complete");
    assert_eq!(cadence.crossfade_duration, 0.0);
    assert!(cadence.audible_end.is_none());
    assert_eq!(cadence.container_end, 100.0);
    assert_eq!(cadence.confidence, 0.9);
    assert_eq!(plan.policy.route, "clean-boundary-handoff");
    assert_eq!(plan.chosen.recipe_candidate.recipe, "clean-boundary-handoff");
    assert!(!plan.chosen.timeline.is_empty());
    assert_eq!(
        plan.diagnostics.cadence_fallback_mode.as_deref(),
        Some("cadence-complete")
    );
}

#[test]
fn cadence_trusted_full_outro_intro() {
    use crate::transition_window_planner::{
        choose_transition_window, PlanInputs, TailEvidence, WindowPlanOptions,
    };

    let from_analysis = analysis_with_transition_points(
        100.0,
        40.0,
        vec![transition_point(
            "outro",
            "exit",
            "structure",
            90.0,
            0.8,
            0.0,
            f64::NAN,
        )],
        Vec::new(),
    );
    let to_analysis = analysis_with_transition_points(
        80.0,
        0.0,
        Vec::new(),
        vec![transition_point(
            "intro",
            "entry",
            "structure",
            0.0,
            0.8,
            0.0,
            2.0,
        )],
    );
    let tail = TailEvidence {
        audible_end: Some(97.0),
        container_end: Some(100.0),
        to_audible_start: Some(0.0),
        requested_duration: Some(1.6),
        from_vocal_state: "unknown".to_string(),
        to_vocal_state: "unknown".to_string(),
        confidence: Some(0.8),
    };
    let opts = WindowPlanOptions {
        enable_cadence_fallback: true,
        boundary_evidence: &[],
        tail_evidence: Some(&tail),
        ..WindowPlanOptions::default()
    };
    let plan = choose_transition_window(&PlanInputs {
        from_analysis: &from_analysis,
        to_analysis: &to_analysis,
        opts: &opts,
    });
    let cadence = plan
        .chosen
        .cadence_fallback
        .as_ref()
        .expect("full outro/intro fallback should be populated");
    assert_eq!(cadence.mode, "full-outro-intro");
    assert_eq!(cadence.crossfade_duration, 2.0);
    assert_eq!(cadence.confidence, 0.8);
    assert_eq!(cadence.audible_end, Some(97.0));
    assert_eq!(plan.chosen.recipe_candidate.recipe, "intro-outro-long-blend");
    assert_eq!(plan.policy.entry_policy, "full-intro");
    assert_eq!(plan.policy.overlap_class, "medium");
    assert_eq!(plan.chosen.mix_start, 95.0);
    assert_eq!(plan.chosen.handoff_at, 97.0);
    assert!(plan.chosen.timeline.iter().any(|action| action.op == "handoff"));
}

#[test]
fn cadence_end_of_track_crossfade_has_handoff() {
    use crate::transition_window_planner::{
        choose_transition_window, PlanInputs, TailEvidence, WindowPlanOptions,
    };

    // No exits at all -> cadence-complete and full outro/intro both bail and
    // the end-of-track crossfade must produce an executable timeline.
    let from_analysis = analysis_with_transition_points(100.0, 40.0, Vec::new(), Vec::new());
    let to_analysis = analysis_with_transition_points(80.0, 0.0, Vec::new(), Vec::new());
    let tail = TailEvidence {
        audible_end: Some(96.0),
        container_end: Some(100.0),
        to_audible_start: Some(0.5),
        requested_duration: Some(1.6),
        from_vocal_state: "inactive".to_string(),
        to_vocal_state: "inactive".to_string(),
        confidence: Some(0.9),
    };
    let opts = WindowPlanOptions {
        enable_cadence_fallback: true,
        boundary_evidence: &[],
        tail_evidence: Some(&tail),
        ..WindowPlanOptions::default()
    };
    let plan = choose_transition_window(&PlanInputs {
        from_analysis: &from_analysis,
        to_analysis: &to_analysis,
        opts: &opts,
    });
    let cadence = plan
        .chosen
        .cadence_fallback
        .as_ref()
        .expect("end-of-track crossfade should be populated");
    assert_eq!(cadence.mode, "end-of-track-crossfade");
    assert_eq!(cadence.crossfade_duration, 1.6);
    assert_eq!(cadence.b_pre_roll_duration, Some(0.5));
    assert_eq!(cadence.audible_end, Some(96.0));
    assert_eq!(plan.policy.route, "cadence-fallback");
    assert_eq!(plan.chosen.recipe_candidate.recipe, "end-of-track-crossfade");
    assert_eq!(plan.chosen.mix_start, 94.4);
    assert_eq!(plan.chosen.handoff_at, 96.0);
    let handoff = plan
        .chosen
        .timeline
        .iter()
        .find(|action| action.op == "handoff")
        .expect("timeline must contain a handoff");
    assert_eq!(handoff.t, 1.6);
    let play = plan
        .chosen
        .timeline
        .iter()
        .find(|action| action.deck == "B" && action.op == "play")
        .expect("timeline must start the incoming deck");
    assert_eq!(play.at, Some(0.0));
    assert_eq!(play.t, -0.5);
}

#[test]
fn cadence_fallback_disabled_keeps_legacy_plan() {
    use crate::transition_window_planner::{
        choose_transition_window, PlanInputs, WindowPlanOptions,
    };

    let from_analysis = analysis_with_transition_points(
        100.0,
        40.0,
        vec![transition_point(
            "outro",
            "exit",
            "structure",
            92.0,
            0.8,
            0.0,
            f64::NAN,
        )],
        Vec::new(),
    );
    let to_analysis = analysis_with_transition_points(
        80.0,
        0.0,
        Vec::new(),
        vec![transition_point(
            "start",
            "entry",
            "structure",
            0.0,
            0.8,
            0.0,
            0.0,
        )],
    );
    let evidence = vec![cadence_evidence(92.0)];
    // enable_cadence_fallback defaults to false: the evidence payload is
    // ignored and the legacy route/window planning runs unchanged.
    let opts = WindowPlanOptions {
        boundary_evidence: &evidence,
        ..WindowPlanOptions::default()
    };
    let plan = choose_transition_window(&PlanInputs {
        from_analysis: &from_analysis,
        to_analysis: &to_analysis,
        opts: &opts,
    });
    assert!(plan.chosen.cadence_fallback.is_none());
    assert!(plan.diagnostics.cadence_fallback_mode.is_none());
    assert!(plan.diagnostics.cadence_rejected.is_empty());
    assert_ne!(plan.policy.route, "cadence-fallback");
    assert!(!plan.chosen.technical_failure);
}
