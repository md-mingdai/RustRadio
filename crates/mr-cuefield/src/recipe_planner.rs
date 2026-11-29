//! Port of cuefield/recipe-planner.js: the 12 recipes + safety-long-blend +
//! end-of-track-crossfade helpers, gain-envelope simulation
//! (`measureTimelineWindow`, 5 ms sampling, threshold 0.08), timeline ops
//! play/stop/volume/bass/filter/spectrum/echo/duck/loop/rate/handoff/bridge,
//! and overlap contracts from planner-contracts.js.

use crate::contracts::{LANDING_TOLERANCE_SEC, overlap_contract_for};
use crate::numeric::{clamp01, round};
use crate::types::{Bar, Candidate, CueProfile, Downbeat, TimelineAction};
use serde::Serialize;

use crate::musical_profile::{compare_musical_profiles, MusicalComparison};

pub const INVALID_LANDING_ERROR: f64 = 9007199254740991.0; // Number.MAX_SAFE_INTEGER

// ---- gain envelope simulation ----

fn curve_gain(progress: f64, curve: &str) -> f64 {
    let p = clamp01(progress);
    if curve == "equal-power-in" {
        (p * std::f64::consts::FRAC_PI_2).sin()
    } else if curve == "equal-power-out" {
        1.0 - (p * std::f64::consts::FRAC_PI_2).cos()
    } else {
        p
    }
}

#[derive(Debug, Clone, Copy)]
struct Segment {
    start: f64,
    end: f64,
    gain_start: f64,
    gain_end: f64,
    curve: &'static str,
}

impl Segment {
    fn infinite(gain: f64) -> Self {
        Self {
            start: f64::NEG_INFINITY,
            end: f64::INFINITY,
            gain_start: gain,
            gain_end: gain,
            curve: "",
        }
    }
}

fn gain_at(envelope: &[Segment], time: f64) -> f64 {
    let mut segment: Option<&Segment> = None;
    for seg in envelope.iter().rev() {
        if seg.start <= time {
            segment = Some(seg);
            break;
        }
    }
    let Some(seg) = segment else { return 0.0 };
    if !(seg.end > seg.start) || time >= seg.end {
        return clamp01(seg.gain_end);
    }
    let progress = (time - seg.start) / (seg.end - seg.start);
    clamp01(seg.gain_start + (seg.gain_end - seg.gain_start) * curve_gain(progress, seg.curve))
}

fn build_gain_envelope(timeline: &[TimelineAction], deck: &str) -> Vec<Segment> {
    let base_gain = if deck == "A" { 1.0 } else { 0.0 };
    let mut envelope = vec![Segment::infinite(base_gain)];
    let mut actions: Vec<&TimelineAction> = timeline
        .iter()
        .filter(|a| a.deck == deck && (a.op == "play" || a.op == "volume"))
        .collect();
    actions.sort_by(|a, b| {
        a.t.partial_cmp(&b.t).unwrap_or(std::cmp::Ordering::Equal)
    });
    for action in actions {
        let start = action.t;
        if !start.is_finite() {
            continue;
        }
        let start_gain = gain_at(&envelope, start);
        envelope = envelope
            .into_iter()
            .filter(|segment| segment.start < start)
            .map(|segment| {
                if segment.end > start {
                    Segment {
                        end: start,
                        ..segment
                    }
                } else {
                    segment
                }
            })
            .collect();
        if action.op == "play" {
            let gain = clamp01(action.volume.unwrap_or(0.0));
            envelope.push(Segment {
                start,
                end: f64::INFINITY,
                gain_start: gain,
                gain_end: gain,
                curve: "",
            });
        } else {
            let duration = (action.duration.unwrap_or(0.0)).max(0.0) / 1000.0;
            let target = clamp01(action.value.unwrap_or(0.0));
            if duration > 0.0 {
                let end = start + duration;
                let curve = match action.curve.as_deref() {
                    Some("equal-power-in") => "equal-power-in",
                    Some("equal-power-out") => "equal-power-out",
                    _ => "",
                };
                envelope.push(Segment {
                    start,
                    end,
                    gain_start: start_gain,
                    gain_end: target,
                    curve,
                });
                envelope.push(Segment {
                    start: end,
                    end: f64::INFINITY,
                    gain_start: target,
                    gain_end: target,
                    curve: "",
                });
            } else {
                envelope.push(Segment {
                    start,
                    end: f64::INFINITY,
                    gain_start: target,
                    gain_end: target,
                    curve: "",
                });
            }
        }
    }
    envelope.sort_by(|a, b| a.start.partial_cmp(&b.start).unwrap_or(std::cmp::Ordering::Equal));
    envelope
}

#[derive(Debug, Clone, Copy)]
pub struct MeasuredWindowPlain {
    pub pre_roll_duration: f64,
    pub audible_overlap: f64,
    pub audible_start: f64,
    pub audible_end: f64,
    pub handoff_offset: f64,
}

/// Port of measureTimelineWindow: sample both decks' gain envelopes at 5 ms
/// with threshold 0.08 and measure the longest audible-both interval.
pub fn measure_timeline_window(timeline: &[TimelineAction], threshold: f64) -> MeasuredWindowPlain {
    let play = timeline.iter().find(|a| a.deck == "B" && a.op == "play");
    let handoff = timeline.iter().filter(|a| a.op == "handoff").next_back();
    let play_at = play.map(|p| p.t).unwrap_or(0.0);
    let handoff_at = handoff.map(|h| h.t).unwrap_or(play_at);
    let mut starts = vec![play_at, handoff_at];
    let mut ends = vec![play_at, handoff_at];
    for action in timeline {
        let start = action.t;
        if !start.is_finite() {
            continue;
        }
        starts.push(start);
        let duration = (action.duration.unwrap_or(0.0)).max(0.0) / 1000.0;
        if duration > 0.0 {
            ends.push(start + duration);
        }
    }
    let start_time = starts.iter().copied().fold(f64::INFINITY, f64::min);
    let end_time = ends.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let sample_step = 0.005;
    let envelope_a = build_gain_envelope(timeline, "A");
    let envelope_b = build_gain_envelope(timeline, "B");
    let mut intervals: Vec<(f64, f64)> = Vec::new();
    let mut active_start: Option<f64> = None;
    let mut time = start_time;
    while time < end_time {
        let start = round(time);
        let end = end_time.min(start + sample_step);
        let midpoint = start + (end - start) / 2.0;
        let audible =
            gain_at(&envelope_a, midpoint) >= threshold && gain_at(&envelope_b, midpoint) >= threshold;
        if audible && active_start.is_none() {
            active_start = Some(start);
        }
        if !audible && active_start.is_some() {
            intervals.push((active_start.unwrap(), start));
            active_start = None;
        }
        time += sample_step;
    }
    if let Some(active) = active_start {
        intervals.push((active, end_time));
    }
    intervals.sort_by(|a, b| {
        let la = a.1 - a.0;
        let lb = b.1 - b.0;
        lb.partial_cmp(&la)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal))
    });
    let longest = intervals.first().copied();
    let (audible_start, audible_end) = match longest {
        Some((s, e)) => (s, e),
        None => (handoff_at, handoff_at),
    };
    MeasuredWindowPlain {
        pre_roll_duration: round((audible_start - play_at).max(0.0)),
        audible_overlap: round((audible_end - audible_start).max(0.0)),
        audible_start: round(audible_start),
        audible_end: round(audible_end),
        handoff_offset: handoff.map(|h| h.t).unwrap_or(0.0),
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct RecipeWindow {
    pub pre_roll_duration: f64,
    pub audible_overlap: f64,
    pub audible_start: Option<f64>,
    pub audible_end: Option<f64>,
    pub handoff_offset: Option<f64>,
    pub overlap_contract: (f64, f64),
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transition_start: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub landing_mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub natural_entry: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub natural_entry_audible_at: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variant: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub a_only_tail_duration: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub breath_duration: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actual_two_deck_overlap: Option<f64>,
    pub runway_available: bool,
    pub landing_error: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct RecipeAnchors {
    pub a_exit: f64,
    pub b_start: f64,
    pub b_anchor: f64,
    pub bar_length: f64,
    pub a_downbeat_offset: Option<f64>,
    pub b_downbeat_offset: Option<f64>,
    pub downbeat_offset: Option<f64>,
    // merged assessment fields
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bpm_a: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bpm_b: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub overlap_class: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub overlap_duration: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RecipeCandidate {
    pub recipe: String,
    pub score: f64,
    pub confidence: f64,
    pub reason: Vec<String>,
    pub risks: Vec<String>,
    pub anchors: RecipeAnchors,
    pub timeline: Vec<TimelineAction>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback_timeline: Option<Vec<TimelineAction>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback_recipe: Option<String>,
    pub window: RecipeWindow,
    pub variant: Option<String>,
    pub eligible: bool,
    pub eligibility_reason: String,
    pub selection_score: f64,
}

#[derive(Debug, Clone, Default)]
pub struct CommonScores {
    pub a_energy: f64,
    pub b_energy: f64,
    pub a_bass: f64,
    pub b_bass: f64,
    pub beat_score: f64,
    pub energy_score: f64,
    pub bass_score: f64,
    pub bpm_score: f64,
    pub outro_completeness: f64,
    pub b_intro_aggression: f64,
    pub style_texture_distance: f64,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct TempoAssessment {
    pub bpm_a: f64,
    pub bpm_b: f64,
    pub normalized_bpm_b: f64,
    pub tempo_scale: f64,
    pub tempo_family_delta: f64,
    pub passive_tempo_delta: f64,
    pub relative_tempo_delta: f64,
    pub target_playback_rate: f64,
    pub tempo_lock_available: bool,
}

pub fn tempo_family_assessment(first_bpm: f64, second_bpm: f64) -> TempoAssessment {
    let bpm_a = first_bpm.max(0.0);
    let bpm_b = second_bpm.max(0.0);
    if !(bpm_a > 0.0) || !(bpm_b > 0.0) {
        return TempoAssessment {
            bpm_a,
            bpm_b,
            normalized_bpm_b: bpm_b,
            tempo_scale: 1.0,
            tempo_family_delta: 1.0,
            passive_tempo_delta: 1.0,
            relative_tempo_delta: 1.0,
            target_playback_rate: 1.0,
            tempo_lock_available: false,
        };
    }
    let mut matches: Vec<(f64, f64, f64)> = [1.0, 0.5, 2.0]
        .iter()
        .map(|&scale| {
            let normalized_bpm_b = bpm_b * scale;
            let delta = (bpm_a - normalized_bpm_b).abs() / bpm_a.max(normalized_bpm_b);
            (scale, normalized_bpm_b, delta)
        })
        .collect();
    matches.sort_by(|a, b| {
        a.2.partial_cmp(&b.2)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(
                (1.0 - a.0).abs()
                    .partial_cmp(&(1.0 - b.0).abs())
                    .unwrap_or(std::cmp::Ordering::Equal),
            )
    });
    let (scale, normalized_bpm_b, delta) = matches[0];
    let requested_rate = bpm_a / normalized_bpm_b.max(1.0);
    let tempo_lock_available = requested_rate >= 0.94 && requested_rate <= 1.06;
    let target_playback_rate = if tempo_lock_available { round(requested_rate) } else { 1.0 };
    let direct_tempo_delta = (bpm_a - bpm_b).abs() / bpm_a.max(bpm_b);
    let passive_tempo_delta = if scale == 1.0 || (target_playback_rate - 1.0).abs() <= 0.001 {
        delta
    } else {
        direct_tempo_delta
    };
    TempoAssessment {
        bpm_a,
        bpm_b,
        normalized_bpm_b: round(normalized_bpm_b),
        tempo_scale: scale,
        tempo_family_delta: round(delta),
        passive_tempo_delta: round(passive_tempo_delta),
        relative_tempo_delta: round(passive_tempo_delta),
        target_playback_rate,
        tempo_lock_available,
    }
}

// ---- diagnostics helpers ----

fn density_at(windows: &[crate::types::Window], time: f64) -> f64 {
    if let Some(found) = windows.iter().find(|w| time >= w.start && time < w.end) {
        return clamp01(found.value);
    }
    let nearest = windows
        .iter()
        .min_by(|a, b| {
            (a.start - time).abs().partial_cmp(&(b.start - time).abs()).unwrap_or(std::cmp::Ordering::Equal)
        });
    nearest.map(|w| clamp01(w.value)).unwrap_or(0.0)
}

fn bars_in_range(bars: &[Bar], start: f64, end: f64) -> Vec<Bar> {
    bars.iter()
        .filter(|bar| bar.end > start && bar.start < end)
        .cloned()
        .collect()
}

fn texture_at(bars: &[Bar], start: f64, end: f64) -> (f64, f64, f64, f64) {
    let bars = bars_in_range(bars, start, end);
    let avg = |f: fn(&Bar) -> f64| clamp01(average(&bars.iter().map(f).collect::<Vec<f64>>()));
    (avg(|b| b.energy), avg(|b| b.low_density), avg(|b| b.body_density), avg(|b| b.snap_density))
}

fn average(values: &[f64]) -> f64 {
    let valid: Vec<f64> = values.iter().copied().filter(|v| v.is_finite()).collect();
    if valid.is_empty() {
        return 0.0;
    }
    valid.iter().sum::<f64>() / valid.len() as f64
}

fn nearest_candidate<'a>(profile: &'a CueProfile, role: &str, time: f64) -> Option<&'a Candidate> {
    profile
        .candidates
        .iter()
        .filter(|c| c.role == role && c.time.is_finite())
        .min_by(|a, b| {
            (a.time - time).abs().partial_cmp(&(b.time - time).abs()).unwrap_or(std::cmp::Ordering::Equal)
        })
}

fn nearest_downbeat_offset(downbeats: &[Downbeat], time: f64) -> Option<f64> {
    if downbeats.is_empty() {
        return None;
    }
    let offsets: Vec<f64> = downbeats.iter().map(|d| (d.time - time).abs()).collect();
    Some(round(offsets.iter().copied().fold(f64::INFINITY, f64::min)))
}

fn bar_length(profile: &CueProfile) -> f64 {
    if let Some(first) = profile.bars.iter().find(|bar| bar.end > bar.start) {
        return round(first.end - first.start);
    }
    let grid_step = if profile.grid_step > 0.0 { profile.grid_step } else { 0.5 };
    1.0f64.max(grid_step * 4.0)
}

#[derive(Debug, Clone, Default)]
pub struct Anchors {
    pub a_exit: f64,
    pub b_start: f64,
    pub b_anchor: f64,
    pub bar_length: f64,
    pub a_downbeat_offset: Option<f64>,
    pub b_downbeat_offset: Option<f64>,
    pub downbeat_offset: Option<f64>,
}

pub fn pick_anchors(
    from_profile: &CueProfile,
    to_profile: &CueProfile,
    exit_time: Option<f64>,
    section_entry: Option<&Candidate>,
) -> Anchors {
    let from_cue = &from_profile.cue_points;
    let to_cue = &to_profile.cue_points;
    let a_exit = round(exit_time.unwrap_or_else(|| {
        from_cue.outro_start.max((from_profile.duration - 16.0).max(0.0))
    }));
    let b_intro = round(to_cue.intro_start);
    let b_anchor = round(match section_entry {
        Some(entry) => entry
            .resolves_to
            .as_ref()
            .map(|r| r.time)
            .unwrap_or(entry.time),
        None => to_cue.first_strong_downbeat.max(b_intro),
    });
    let b_start = b_intro.min(b_anchor).max(0.0);
    let bar = bar_length(from_profile);
    let a_downbeat_offset = nearest_downbeat_offset(&from_profile.downbeats, a_exit);
    let b_downbeat_offset = nearest_downbeat_offset(&to_profile.downbeats, b_anchor);
    let downbeat_offset = match (a_downbeat_offset, b_downbeat_offset) {
        (Some(a), Some(b)) => Some(a.max(b)),
        _ => None,
    };
    Anchors {
        a_exit,
        b_start: round(b_start),
        b_anchor,
        bar_length: bar,
        a_downbeat_offset,
        b_downbeat_offset,
        downbeat_offset,
    }
}

pub fn common_scores(from_profile: &CueProfile, to_profile: &CueProfile, anchors: &Anchors) -> CommonScores {
    let a_energy = density_at(&from_profile.windows.energy, anchors.a_exit);
    let b_energy = density_at(&to_profile.windows.energy, anchors.b_anchor);
    let a_bass = density_at(&from_profile.windows.bass, anchors.a_exit);
    let b_bass = density_at(&to_profile.windows.bass, anchors.b_start);
    let tempo = tempo_family_assessment(from_profile.bpm, to_profile.bpm);
    let bpm_diff = if tempo.passive_tempo_delta == tempo.tempo_family_delta {
        (tempo.bpm_a - tempo.normalized_bpm_b).abs()
    } else {
        (tempo.bpm_a - tempo.bpm_b).abs()
    };
    let beat_score = match anchors.downbeat_offset {
        Some(offset) => 1.0 - 1.0f64.min(offset / (anchors.bar_length / 2.0).max(0.001)),
        None => 0.5,
    };
    let energy_score = 1.0 - 1.0f64.min((a_energy - b_energy).abs() / 0.65);
    let bass_score = 1.0 - 1.0f64.min((a_bass + b_bass - 0.88).max(0.0) / 0.7);
    let bpm_score = 1.0 - 1.0f64.min(bpm_diff / 18.0);
    let (outro_energy, outro_low, outro_body, outro_snap) =
        texture_at(&from_profile.bars, anchors.a_exit, from_profile.duration.max(anchors.a_exit) + 0.001);
    let (intro_energy, intro_low, intro_body, intro_snap) = texture_at(&to_profile.bars, anchors.b_start, anchors.b_start + 12.0);
    let exit_candidate_confidence = nearest_candidate(from_profile, "exit", anchors.a_exit)
        .map(|c| clamp01(c.confidence))
        .unwrap_or(0.0);
    let outro_length_score = clamp01((from_profile.duration - anchors.a_exit) / 16.0);
    let outro_completeness = clamp01(outro_length_score * 0.45 + exit_candidate_confidence * 0.35 + (1.0 - outro_energy) * 0.2);
    let b_intro_aggression = clamp01(intro_energy * 0.55 + intro_low * 0.25 + intro_snap * 0.2);
    let style_texture_distance = clamp01(
        average(&[
            (outro_energy - intro_energy).abs(),
            (outro_low - intro_low).abs(),
            (outro_body - intro_body).abs(),
            (outro_snap - intro_snap).abs(),
        ]) / 0.7,
    );
    CommonScores {
        a_energy,
        b_energy,
        a_bass,
        b_bass,
        beat_score,
        energy_score,
        bass_score,
        bpm_score,
        outro_completeness,
        b_intro_aggression,
        style_texture_distance,
    }
}

// ---- safety assessment ----

#[derive(Debug, Clone, Serialize, Default)]
pub struct SafetyAssessment {
    pub entry_source: String,
    pub entry_confidence: f64,
    pub entry_trusted: bool,
    pub exit_type: String,
    pub exit_source: String,
    pub exit_confidence: f64,
    pub exit_trusted: bool,
    pub source_runway: f64,
    pub bpm_a: f64,
    pub bpm_b: f64,
    pub relative_tempo_delta: f64,
    pub normalized_bpm_b: f64,
    pub tempo_scale: f64,
    pub tempo_family_delta: f64,
    pub passive_tempo_delta: f64,
    pub target_playback_rate: f64,
    pub tempo_lock_available: bool,
    pub beat_grid_trusted: bool,
    pub overlap_class: String,
    pub overlap_duration: f64,
    pub musical_evidence: bool,
    pub musical_compatibility: f64,
    pub harmonic_similarity: f64,
    pub key_compatibility: f64,
    pub melody_similarity: f64,
    pub musical_risks: Vec<String>,
}

pub fn musical_assessment(
    from_profile: &CueProfile,
    to_profile: &CueProfile,
) -> (bool, MusicalComparison) {
    let (Some(first), Some(second)) = (&from_profile.musical_profile, &to_profile.musical_profile) else {
        return (false, MusicalComparison::default());
    };
    let reliable = |p: &crate::types::MusicalProfile| {
        p.confidence >= 0.55 && p.note_count >= 12.0
    };
    if reliable(first) && reliable(second) {
        (true, compare_musical_profiles(first, second))
    } else {
        (false, MusicalComparison::default())
    }
}

pub struct SafetyAssessmentInput<'a> {
    pub from_profile: &'a CueProfile,
    pub to_profile: &'a CueProfile,
    pub exit: Option<&'a Candidate>,
    pub entry: Option<&'a Candidate>,
    pub route: &'a str,
}

pub fn safety_assessment(input: &SafetyAssessmentInput) -> SafetyAssessment {
    let from_profile = input.from_profile;
    let to_profile = input.to_profile;
    let entry = input.entry;
    let exit = input.exit;
    let exit_candidate = exit
        .map(|e| nearest_candidate(from_profile, "exit", e.time))
        .unwrap_or(None);
    let entry_source = entry
        .map(|e| if e.source.is_empty() { "fallback".to_string() } else { e.source.clone() })
        .unwrap_or_else(|| "fallback".to_string());
    let entry_confidence = clamp01(entry.map(|e| e.confidence).unwrap_or(0.0));
    let entry_trusted = entry_source != "fallback" && entry_confidence >= 0.6;
    let exit_type = exit
        .map(|e| e.kind.clone())
        .filter(|k| !k.is_empty())
        .or_else(|| exit_candidate.map(|c| c.kind.clone()))
        .unwrap_or_default();
    let exit_source = exit
        .map(|e| e.source.clone())
        .filter(|s| !s.is_empty())
        .or_else(|| exit_candidate.map(|c| c.source.clone()))
        .unwrap_or_default();
    let exit_confidence = clamp01(exit
        .and_then(|e| if e.confidence != 0.0 { Some(e.confidence) } else { None })
        .or(exit_candidate.map(|c| c.confidence))
        .unwrap_or(0.0));
    let exit_trusted = exit_confidence >= 0.72;
    let source_duration = from_profile.duration.max(0.0);
    let source_runway = (source_duration
        - exit.map(|e| e.time).unwrap_or_else(|| exit_candidate.map(|c| c.time).unwrap_or(0.0)))
    .max(0.0);
    let tempo = tempo_family_assessment(from_profile.bpm, to_profile.bpm);
    let from_gq = &from_profile.grid_quality;
    let to_gq = &to_profile.grid_quality;
    let from_downbeat_confidence = if from_gq.downbeat_confidence != 0.0 {
        from_gq.downbeat_confidence
    } else {
        average(&from_profile.downbeats.iter().map(|d| d.confidence).collect::<Vec<f64>>())
    };
    let to_downbeat_confidence = if to_gq.downbeat_confidence != 0.0 {
        to_gq.downbeat_confidence
    } else {
        average(&to_profile.downbeats.iter().map(|d| d.confidence).collect::<Vec<f64>>())
    };
    let from_bar_stability = if from_gq.beat_stability != 0.0 {
        from_gq.beat_stability
    } else {
        average(&from_profile.bars.iter().map(|b| b.beat_stability).collect::<Vec<f64>>())
    };
    let to_bar_stability = if to_gq.beat_stability != 0.0 {
        to_gq.beat_stability
    } else {
        average(&to_profile.bars.iter().map(|b| b.beat_stability).collect::<Vec<f64>>())
    };
    let beat_grid_trusted = from_profile.grid_step > 0.0
        && to_profile.grid_step > 0.0
        && from_gq.downbeat_count >= 4
        && to_gq.downbeat_count >= 4
        && from_downbeat_confidence >= 0.65
        && to_downbeat_confidence >= 0.65
        && from_bar_stability >= 0.35
        && to_bar_stability >= 0.35
        && from_gq.timing_stability >= 0.85
        && to_gq.timing_stability >= 0.85;
    let mut overlap_class = "short".to_string();
    if entry_trusted && beat_grid_trusted && tempo.relative_tempo_delta <= 0.08 {
        overlap_class = "long".to_string();
    } else if entry_trusted && tempo.relative_tempo_delta <= 0.15 {
        overlap_class = "medium".to_string();
    }
    if input.route == "late-contrast-rise" || input.route == "terminal-rescue" {
        overlap_class = "short".to_string();
    } else if input.route == "late-contrast-release" && overlap_class == "long" {
        overlap_class = "medium".to_string();
    }
    let overlap_duration = match overlap_class.as_str() {
        "long" => 10.5,
        "medium" => 5.6,
        _ => 3.4,
    };
    let (musical_evidence, comparison) = musical_assessment(from_profile, to_profile);
    SafetyAssessment {
        entry_source,
        entry_confidence: round(entry_confidence),
        entry_trusted,
        exit_type,
        exit_source,
        exit_confidence: round(exit_confidence),
        exit_trusted,
        source_runway: round(source_runway),
        bpm_a: round(tempo.bpm_a),
        bpm_b: round(tempo.bpm_b),
        relative_tempo_delta: tempo.relative_tempo_delta,
        normalized_bpm_b: tempo.normalized_bpm_b,
        tempo_scale: tempo.tempo_scale,
        tempo_family_delta: tempo.tempo_family_delta,
        passive_tempo_delta: tempo.passive_tempo_delta,
        target_playback_rate: tempo.target_playback_rate,
        tempo_lock_available: tempo.tempo_lock_available,
        beat_grid_trusted,
        overlap_class,
        overlap_duration,
        musical_evidence,
        musical_compatibility: round(comparison.score),
        harmonic_similarity: round(comparison.harmonic_similarity),
        key_compatibility: round(comparison.key_compatibility),
        melody_similarity: round(comparison.melody_similarity),
        musical_risks: comparison.risks,
    }
}

// ---- landing diagnostics ----

#[derive(Debug, Clone, Copy)]
pub struct LandingDiagnostics {
    pub runway_available: bool,
    pub landing_error: f64,
}

pub fn landing_diagnostics(timeline: &[TimelineAction], anchors: &Anchors, b_impact_offset: Option<f64>) -> LandingDiagnostics {
    let handoff = timeline.iter().filter(|a| a.op == "handoff").next_back();
    let play = timeline
        .iter()
        .filter(|a| {
            a.deck == "B"
                && a.op == "play"
                && handoff.map(|h| a.t <= h.t).unwrap_or(true)
        })
        .next_back();
    let requested_landing = anchors.b_anchor;
    let landing_offset = b_impact_offset.unwrap_or_else(|| handoff.map(|h| h.t).unwrap_or(f64::NAN));
    let rate = timeline
        .iter()
        .filter(|a| {
            a.deck == "B" && a.op == "rate" && a.t <= play.map(|p| p.t).unwrap_or(f64::NEG_INFINITY)
        })
        .next_back()
        .and_then(|a| a.value)
        .unwrap_or(1.0);
    let actual_landing = if landing_offset.is_finite() {
        play.map(|p| p.at.unwrap_or(f64::NAN) + (landing_offset - p.t) * rate)
            .unwrap_or(f64::NAN)
    } else {
        match (play, handoff) {
            (Some(p), Some(h)) => p.at.unwrap_or(f64::NAN) + (h.t - p.t),
            _ => f64::NAN,
        }
    };
    if !requested_landing.is_finite() || !actual_landing.is_finite() {
        return LandingDiagnostics {
            runway_available: false,
            landing_error: INVALID_LANDING_ERROR,
        };
    }
    let landing_error = round(actual_landing - requested_landing);
    LandingDiagnostics {
        runway_available: play.map(|p| p.at.unwrap_or(f64::NAN)).unwrap_or(f64::NAN) >= 0.0
            && landing_error.abs() <= LANDING_TOLERANCE_SEC,
        landing_error,
    }
}

pub fn natural_entry_diagnostics(timeline: &[TimelineAction], natural_entry: f64, audible_at: f64) -> LandingDiagnostics {
    let play = timeline
        .iter()
        .filter(|a| a.deck == "B" && a.op == "play" && a.t <= audible_at)
        .next_back();
    let rate = timeline
        .iter()
        .filter(|a| {
            a.deck == "B" && a.op == "rate" && a.t <= play.map(|p| p.t).unwrap_or(f64::NEG_INFINITY)
        })
        .next_back()
        .and_then(|a| a.value)
        .unwrap_or(1.0);
    let actual = play
        .filter(|_| audible_at.is_finite())
        .map(|p| p.at.unwrap_or(f64::NAN) + (audible_at - p.t) * rate);
    if !natural_entry.is_finite() || actual.map(|a| !a.is_finite()).unwrap_or(true) {
        return LandingDiagnostics {
            runway_available: false,
            landing_error: INVALID_LANDING_ERROR,
        };
    }
    let landing_error = round(actual.unwrap() - natural_entry);
    LandingDiagnostics {
        runway_available: play.map(|p| p.at.unwrap_or(f64::NAN)).unwrap_or(f64::NAN) >= 0.0
            && landing_error.abs() <= LANDING_TOLERANCE_SEC,
        landing_error,
    }
}

// ---- timeline builders ----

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

fn duck_action(t: f64, bpm: f64, depth: f64, pulses: f64, beats: f64, attack: f64, hold: f64, release: f64) -> TimelineAction {
    let mut a = TimelineAction::new(t, "A", "duck");
    a.bpm = Some(bpm);
    a.depth = Some(depth);
    a.pulses = Some(pulses);
    a.beats = Some(beats);
    a.attack = Some(attack);
    a.hold = Some(hold);
    a.release = Some(release);
    a
}

fn handoff_action(t: f64) -> TimelineAction {
    TimelineAction::new(t, "B", "handoff")
}

/// Port of buildSafetyTimelineForAnchors.
#[derive(Debug, Clone)]
pub struct SafetyExecution {
    pub lead: f64,
    pub b_start: f64,
    pub runway_available: bool,
    pub landing_error: f64,
    pub timeline: Vec<TimelineAction>,
}

pub fn build_safety_timeline_for_anchors(b_landing_at: f64, overlap_class: &str, overlap_duration: f64) -> SafetyExecution {
    let duration = if overlap_duration != 0.0 && overlap_duration.is_finite() {
        overlap_duration
    } else {
        match overlap_class {
            "long" => 10.5,
            "medium" => 5.6,
            _ => 3.4,
        }
    };
    let handoff_at = if overlap_class == "long" { 1.0 } else { 0.6 };
    let play_at = round(handoff_at - duration);
    let requested_landing = b_landing_at;
    let b_start = (requested_landing - duration).max(0.0);
    let b_start = round(b_start);
    let actual_landing = round(b_start + (handoff_at - play_at));
    let landing_error = round(actual_landing - requested_landing);
    let runway_available = landing_error.abs() <= LANDING_TOLERANCE_SEC;
    let timeline = if overlap_class == "short" {
        vec![
            play_action(play_at, b_start),
            bass_action(play_at, "B", 0.15, 0.0),
            volume_action(play_at, "B", 1.0, round(duration) * 1000.0, "equal-power-in"),
            bass_action(-1.6, "A", 0.5, 700.0),
            volume_action(play_at, "A", 0.0, round(duration) * 1000.0, "equal-power-out"),
            bass_action(-0.8, "B", 0.85, 700.0),
            bass_action(0.0, "B", 1.0, 300.0),
            handoff_action(handoff_at),
        ]
    } else if overlap_class == "medium" {
        vec![
            play_action(play_at, b_start),
            bass_action(play_at, "B", 0.12, 0.0),
            filter_action(play_at, "B", "highpass", 850.0, 0.0),
            volume_action(play_at + 0.2, "B", 1.0, round(duration - 0.2) * 1000.0, "equal-power-in"),
            bass_action(-1.8, "A", 0.3, 1000.0),
            filter_action(-1.2, "B", "none", 0.0, 1000.0),
            volume_action(play_at + 0.2, "A", 0.0, round(duration - 0.2) * 1000.0, "equal-power-out"),
            bass_action(-0.8, "B", 1.0, 900.0),
            handoff_action(handoff_at),
        ]
    } else {
        vec![
            play_action(play_at, b_start),
            bass_action(play_at, "B", 0.08, 0.0),
            filter_action(play_at, "B", "highpass", 1100.0, 0.0),
            volume_action(play_at + 1.0, "B", 1.0, round(duration - 1.0) * 1000.0, "equal-power-in"),
            filter_action(-2.0, "A", "highpass", 160.0, 1600.0),
            bass_action(-1.8, "A", 0.24, 1200.0),
            filter_action(-1.2, "B", "none", 0.0, 1100.0),
            volume_action(play_at + 1.0, "A", 0.0, round(duration - 1.0) * 1000.0, "equal-power-out"),
            bass_action(-0.8, "B", 1.0, 900.0),
            handoff_action(handoff_at),
        ]
    };
    SafetyExecution {
        lead: round(-play_at),
        b_start,
        runway_available,
        landing_error,
        timeline,
    }
}

// ---- recipe constructors ----

fn clean_boundary_timing(exit_kind: &str) -> (&'static str, f64, f64) {
    match exit_kind {
        "natural-tail" => ("a-tail-release", 0.6, 0.0),
        "release" | "outro" => ("a-tail-release", 0.45, 0.0),
        "post-hook-boundary" => ("short-breath", 0.08, 0.18),
        _ => ("dry-downbeat", 0.08, 0.0),
    }
}

#[allow(clippy::too_many_arguments)]
fn base_candidate(
    recipe: &str,
    score: f64,
    confidence: f64,
    reason: Vec<&str>,
    risks: Vec<&str>,
    anchors: Anchors,
    timeline: Vec<TimelineAction>,
    window_meta: RecipeWindowOverrides,
    b_impact_offset: Option<f64>,
) -> RecipeCandidate {
    let landing = if window_meta.landing_mode.as_deref() == Some("natural-entry") {
        natural_entry_diagnostics(&timeline, window_meta.natural_entry.unwrap_or(0.0), window_meta.natural_entry_audible_at.unwrap_or(f64::NAN))
    } else {
        landing_diagnostics(&timeline, &anchors, b_impact_offset)
    };
    let measured = measure_timeline_window(&timeline, 0.08);
    let (audible_start, pre_roll) = match window_meta.audible_start_override {
        Some(start) => (start, 0.0),
        None => (measured.audible_start, measured.pre_roll_duration),
    };
    RecipeCandidate {
        recipe: recipe.to_string(),
        score: round(score),
        confidence: round(confidence),
        reason: reason.into_iter().map(|s| s.to_string()).collect(),
        risks: risks.into_iter().map(|s| s.to_string()).collect(),
        anchors: RecipeAnchors {
            a_exit: anchors.a_exit,
            b_start: anchors.b_start,
            b_anchor: anchors.b_anchor,
            bar_length: anchors.bar_length,
            a_downbeat_offset: anchors.a_downbeat_offset,
            b_downbeat_offset: anchors.b_downbeat_offset,
            downbeat_offset: anchors.downbeat_offset,
            bpm_a: None,
            bpm_b: None,
            overlap_class: None,
            overlap_duration: None,
        },
        timeline,
        fallback_timeline: None,
        fallback_recipe: None,
        window: RecipeWindow {
            pre_roll_duration: pre_roll,
            audible_overlap: measured.audible_overlap,
            audible_start: Some(audible_start),
            audible_end: Some(measured.audible_end),
            handoff_offset: Some(measured.handoff_offset),
            overlap_contract: overlap_contract_for(recipe),
            transition_start: window_meta.transition_start,
            landing_mode: window_meta.landing_mode,
            natural_entry: window_meta.natural_entry,
            natural_entry_audible_at: window_meta.natural_entry_audible_at,
            variant: window_meta.variant.clone(),
            a_only_tail_duration: window_meta.a_only_tail_duration,
            breath_duration: window_meta.breath_duration,
            actual_two_deck_overlap: window_meta.actual_two_deck_overlap,
            runway_available: landing.runway_available,
            landing_error: landing.landing_error,
        },
        variant: window_meta.variant,
        eligible: false,
        eligibility_reason: String::new(),
        selection_score: 0.0,
    }
}

#[derive(Debug, Clone, Default)]
pub struct RecipeWindowOverrides {
    pub transition_start: Option<f64>,
    pub landing_mode: Option<String>,
    pub natural_entry: Option<f64>,
    pub natural_entry_audible_at: Option<f64>,
    pub variant: Option<String>,
    pub a_only_tail_duration: Option<f64>,
    pub breath_duration: Option<f64>,
    pub actual_two_deck_overlap: Option<f64>,
    pub audible_start_override: Option<f64>,
}

pub struct RecipeContext<'a> {
    pub anchors: &'a Anchors,
    pub scores: &'a CommonScores,
    pub assessment: &'a SafetyAssessment,
    pub section_exit: Option<&'a Candidate>,
    pub section_entry: Option<&'a Candidate>,
    pub route: &'a str,
    pub recent_recipes: &'a [String],
    pub section_tier: &'a str,
    pub section_risks: &'a [String],
    pub source_duration: f64,
    pub severe_overlap_risk: bool,
}

fn make_clean_boundary_handoff(ctx: &RecipeContext) -> RecipeCandidate {
    let entry_play_from = ctx
        .section_entry
        .map(|e| if e.play_from != 0.0 { e.play_from } else { e.time })
        .unwrap_or(0.0);
    let exit_kind = ctx.section_exit.map(|e| e.kind.as_str()).unwrap_or("");
    let (variant, tail_sec, breath_sec) = clean_boundary_timing(exit_kind);
    let audible_at = round(tail_sec + breath_sec);
    let natural_entry = entry_play_from.max(0.0);
    let pre_roll = 0.25f64.min(audible_at).min(natural_entry);
    let play_at = round(audible_at - pre_roll);
    let source_at = round(natural_entry - pre_roll);
    let handoff_at = round(audible_at + 0.12);
    let timeline = vec![
        play_action(play_at, source_at),
        volume_action(0.0, "A", 0.0, (tail_sec * 1000.0).round(), "equal-power-out"),
        volume_action(audible_at, "B", 1.0, 120.0, "equal-power-in"),
        handoff_action(handoff_at),
    ];
    let score = 0.68 + ctx.scores.beat_score * 0.12 + ctx.scores.energy_score * 0.08;
    let mut anchors = ctx.anchors.clone();
    anchors.b_start = source_at;
    anchors.b_anchor = natural_entry;
    let mut candidate = base_candidate(
        "clean-boundary-handoff",
        score,
        0.88,
        vec!["A completes before B begins at its natural source boundary"],
        vec![],
        anchors,
        timeline,
        RecipeWindowOverrides {
            transition_start: Some(0.0),
            landing_mode: Some("natural-entry".to_string()),
            natural_entry: Some(natural_entry),
            natural_entry_audible_at: Some(audible_at),
            variant: Some(variant.to_string()),
            a_only_tail_duration: Some(tail_sec),
            breath_duration: Some(breath_sec),
            actual_two_deck_overlap: Some(0.0),
            audible_start_override: None,
        },
        None,
    );
    candidate.variant = Some(variant.to_string());
    candidate
}

fn make_long_blend(ctx: &RecipeContext) -> RecipeCandidate {
    let lead = 8.0;
    let handoff_at = 2.6;
    let b_start = (ctx.anchors.b_anchor - (handoff_at - (-lead))).max(0.0);
    let score = 0.28
        + ctx.scores.beat_score * 0.28
        + ctx.scores.energy_score * 0.18
        + ctx.scores.bass_score * 0.18
        + ctx.scores.bpm_score * 0.08;
    let mut risks = Vec::new();
    if ctx.scores.bass_score < 0.45 {
        risks.push("bass overlap needs eq");
    }
    let mut anchors = ctx.anchors.clone();
    anchors.b_start = crate::numeric::round(b_start);
    base_candidate(
        "intro-outro-long-blend",
        score,
        (score + 0.04).min(0.9),
        vec!["A outro supports longer bed", "B intro can enter before anchor"],
        risks,
        anchors,
        vec![
            play_action(-lead, crate::numeric::round(b_start)),
            volume_action(-lead, "B", 0.58, 5200.0, ""),
            filter_action(-4.5, "B", "highpass", 650.0, 2600.0),
            volume_action(-2.4, "A", 0.0, 4800.0, "equal-power-out"),
            bass_action(-2.0, "A", 0.72, 3000.0),
            bass_action(-1.2, "B", 0.82, 1400.0),
            filter_action(0.0, "B", "none", 0.0, 900.0),
            handoff_action(handoff_at),
        ],
        RecipeWindowOverrides::default(),
        None,
    )
}

fn make_filtered_pickup(ctx: &RecipeContext) -> RecipeCandidate {
    let short_route = ctx.route == "late-contrast-rise";
    let lead = if short_route { 2.8 } else { 4.0 };
    let handoff_at = if short_route { 0.6 } else { 2.2 };
    let b_start = (ctx.anchors.b_anchor - (handoff_at - (-lead))).max(0.0);
    let score = 0.34
        + ctx.scores.beat_score * 0.3
        + ctx.scores.energy_score * 0.18
        + ctx.scores.bass_score * 0.12
        + ctx.scores.bpm_score * 0.06;
    let mut risks = Vec::new();
    if ctx.scores.energy_score < 0.35 {
        risks.push("noticeable energy change");
    }
    let mut anchors = ctx.anchors.clone();
    anchors.b_start = crate::numeric::round(b_start);
    let timeline = if short_route {
        vec![
            play_action(-lead, crate::numeric::round(b_start)),
            filter_action(-lead, "B", "highpass", 900.0, 1300.0),
            volume_action(-2.6, "B", 1.0, 2500.0, "equal-power-in"),
            bass_action(-1.7, "A", 0.35, 900.0),
            duck_action(-1.5, ctx.assessment.bpm_a, 0.32, 4.0, 1.0, 18.0, 65.0, 130.0),
            volume_action(-0.7, "A", 0.0, 1000.0, "equal-power-out"),
            bass_action(-0.6, "B", 0.8, 700.0),
            filter_action(-0.5, "B", "none", 0.0, 800.0),
            handoff_action(handoff_at),
        ]
    } else {
        vec![
            play_action(-lead, crate::numeric::round(b_start)),
            filter_action(-lead, "B", "highpass", 900.0, 1800.0),
            volume_action(-3.6, "B", 0.72, 2600.0, ""),
            bass_action(-2.2, "A", 0.35, 1300.0),
            duck_action(-2.0, ctx.assessment.bpm_a, 0.26, 4.0, 1.0, 18.0, 65.0, 140.0),
            bass_action(-0.4, "B", 0.8, 900.0),
            filter_action(0.0, "B", "none", 0.0, 900.0),
            volume_action(1.1, "A", 0.0, 1000.0, ""),
            handoff_action(handoff_at),
        ]
    };
    base_candidate(
        "filtered-pickup",
        score,
        (score + 0.05).min(0.92),
        vec!["B pickup is filtered before downbeat", "A low end clears before handoff"],
        risks,
        anchors,
        timeline,
        RecipeWindowOverrides::default(),
        None,
    )
}

fn make_bass_handoff(ctx: &RecipeContext) -> RecipeCandidate {
    let lead = 5.2;
    let handoff_at = 1.8;
    let b_start = (ctx.anchors.b_anchor - (handoff_at - (-lead))).max(0.0);
    let score = 0.3
        + ctx.scores.beat_score * 0.28
        + ctx.scores.bass_score * 0.24
        + ctx.scores.energy_score * 0.12
        + ctx.scores.bpm_score * 0.06;
    let mut risks = Vec::new();
    if ctx.scores.a_bass > 0.65 && ctx.scores.b_bass > 0.55 {
        risks.push("requires bass swap");
    }
    let mut anchors = ctx.anchors.clone();
    anchors.b_start = crate::numeric::round(b_start);
    base_candidate(
        "bass-eq-handoff",
        score,
        (score + 0.03).min(0.88),
        vec!["bass is exchanged instead of stacked", "handoff lands near downbeat"],
        risks,
        anchors,
        vec![
            play_action(-lead, crate::numeric::round(b_start)),
            bass_action(-lead, "B", 0.15, 0.0),
            volume_action(-4.8, "B", 0.68, 2600.0, ""),
            bass_action(-2.6, "A", 0.18, 1800.0),
            duck_action(-2.2, ctx.assessment.bpm_a, 0.3, 4.0, 1.0, 16.0, 70.0, 145.0),
            bass_action(-1.0, "B", 0.92, 1100.0),
            volume_action(0.3, "A", 0.0, 1200.0, ""),
            handoff_action(handoff_at),
        ],
        RecipeWindowOverrides::default(),
        None,
    )
}

fn make_spectral_emergence(ctx: &RecipeContext) -> RecipeCandidate {
    let play_at = -7.2;
    let handoff_at = 1.0;
    let rate = ctx.assessment.target_playback_rate;
    let b_start = (ctx.anchors.b_anchor - (handoff_at - play_at) * rate).max(0.0);
    let score = 0.44
        + ctx.scores.beat_score * 0.12
        + ctx.scores.energy_score * 0.08
        + ctx.scores.bass_score * 0.08
        + ctx.scores.outro_completeness * 0.08
        + ctx.assessment.musical_compatibility * 0.14
        - ctx.scores.style_texture_distance * 0.05;
    let mut anchors = ctx.anchors.clone();
    anchors.b_start = crate::numeric::round(b_start);
    let mut candidate = base_candidate(
        "spectral-emergence",
        score,
        (score + 0.06).min(0.94),
        vec!["B groove emerges before its melody", "three spectrum stages preserve body before the full reveal"],
        vec![],
        anchors,
        vec![
            {
                let mut a = TimelineAction::new(play_at, "B", "rate");
                a.value = Some(rate);
                a.duration = Some(0.0);
                a
            },
            play_action(play_at, crate::numeric::round(b_start)),
            {
                let mut a = TimelineAction::new(play_at, "B", "spectrum");
                a.low = Some(0.82);
                a.mid = Some(0.18);
                a.high = Some(0.12);
                a.duration = Some(0.0);
                a
            },
            volume_action(play_at + 0.2, "B", 0.58, 2400.0, "equal-power-in"),
            {
                let mut a = TimelineAction::new(-4.8, "B", "spectrum");
                a.low = Some(0.86);
                a.mid = Some(0.58);
                a.high = Some(0.42);
                a.duration = Some(1900.0);
                a
            },
            volume_action(-3.2, "B", 0.82, 1800.0, "equal-power-in"),
            bass_action(-2.2, "A", 0.18, 1400.0),
            duck_action(-2.0, ctx.assessment.bpm_a, 0.26, 4.0, 1.0, 18.0, 65.0, 140.0),
            {
                let mut a = TimelineAction::new(-0.8, "B", "spectrum");
                a.low = Some(1.0);
                a.mid = Some(1.0);
                a.high = Some(1.0);
                a.duration = Some(900.0);
                a
            },
            volume_action(-1.8, "A", 0.0, 2800.0, "equal-power-out"),
            {
                let mut a = TimelineAction::new(handoff_at, "B", "rate");
                a.value = Some(1.0);
                a.duration = Some(2400.0);
                a
            },
            handoff_action(handoff_at),
        ],
        RecipeWindowOverrides::default(),
        None,
    );
    let fallback = build_safety_timeline_for_anchors(ctx.anchors.b_anchor, "short", 3.4);
    candidate.fallback_timeline = Some(fallback.timeline);
    candidate
}

fn make_quick_fade(ctx: &RecipeContext) -> RecipeCandidate {
    let lead = 2.6;
    let handoff_at = 1.0;
    let b_start = (ctx.anchors.b_anchor - (handoff_at - (-lead))).max(0.0);
    let score = 0.24 + ctx.scores.beat_score * 0.32 + ctx.scores.energy_score * 0.16 + ctx.scores.bpm_score * 0.1;
    let mut anchors = ctx.anchors.clone();
    anchors.b_start = crate::numeric::round(b_start);
    base_candidate(
        "quick-safe-fade",
        score,
        score.min(0.78),
        vec!["fallback when longer overlap is risky"],
        vec!["short transition"],
        anchors,
        vec![
            play_action(-lead, crate::numeric::round(b_start)),
            volume_action(-lead, "B", 0.76, 1800.0, ""),
            volume_action(-0.6, "A", 0.2, 800.0, ""),
            volume_action(0.3, "A", 0.0, 600.0, ""),
            handoff_action(handoff_at),
        ],
        RecipeWindowOverrides::default(),
        None,
    )
}

fn echo_out_action(bpm: f64, enabled: bool, tail_ms: f64) -> TimelineAction {
    let mut a = TimelineAction::new(if enabled { -2.0 } else { 0.7 }, "A", "echo");
    a.enabled = Some(enabled);
    a.bpm = Some(bpm);
    a.delay_beats = Some(0.5);
    a.feedback = Some(0.56);
    a.wet = Some(0.34);
    a.duration = Some(if enabled { 180.0 } else { 160.0 });
    if tail_ms > 0.0 {
        a.tail_ms = Some(tail_ms);
    }
    a
}

fn make_echo_out(ctx: &RecipeContext) -> RecipeCandidate {
    let play_at = -2.8;
    let handoff_at = 1.8;
    let b_start = (ctx.anchors.b_anchor - (handoff_at - play_at)).max(0.0);
    let score = 0.4
        + ctx.scores.beat_score * 0.16
        + ctx.scores.energy_score * 0.08
        + ctx.scores.outro_completeness * 0.12
        + (1.0 - ctx.scores.style_texture_distance) * 0.04;
    let mut anchors = ctx.anchors.clone();
    anchors.b_start = crate::numeric::round(b_start);
    let mut candidate = base_candidate(
        "echo-out",
        score,
        (score + 0.08).min(0.9),
        vec!["A echo tail masks the dry cut", "B enters on a protected short runway"],
        vec![],
        anchors,
        vec![
            play_action(play_at, crate::numeric::round(b_start)),
            bass_action(play_at, "B", 0.15, 0.0),
            volume_action(-1.4, "B", 1.0, 1600.0, "equal-power-in"),
            echo_out_action(ctx.assessment.bpm_a, true, 0.0),
            bass_action(-1.4, "A", 0.45, 600.0),
            volume_action(-1.2, "A", 0.32, 1400.0, "equal-power-out"),
            bass_action(-0.4, "B", 1.0, 800.0),
            volume_action(0.2, "A", 0.0, 1400.0, "equal-power-out"),
            echo_out_action(ctx.assessment.bpm_a, false, 1200.0),
            handoff_action(handoff_at),
        ],
        RecipeWindowOverrides::default(),
        None,
    );
    let fallback = build_safety_timeline_for_anchors(ctx.anchors.b_anchor, "short", 3.4);
    candidate.fallback_timeline = Some(fallback.timeline);
    candidate
}

fn make_source_loop_roll(ctx: &RecipeContext) -> RecipeCandidate {
    let play_at = -3.2;
    let handoff_at = 0.8;
    let b_start = (ctx.anchors.b_anchor - (handoff_at - play_at)).max(0.0);
    let loop_start = (ctx.anchors.a_exit - 4.0).max(0.0);
    let score = 0.36 + ctx.scores.beat_score * 0.18 + ctx.scores.energy_score * 0.12 + ctx.scores.bpm_score * 0.08;
    let mut anchors = ctx.anchors.clone();
    anchors.b_start = crate::numeric::round(b_start);
    let loop_action = |t: f64, beats: f64, enabled: bool| {
        let mut a = TimelineAction::new(t, "A", "loop");
        a.enabled = Some(enabled);
        a.start_at = Some(crate::numeric::round(loop_start));
        a.bpm = Some(ctx.assessment.bpm_a);
        a.loop_beats = Some(beats);
        a.slip = Some(true);
        a
    };
    let mut candidate = base_candidate(
        "source-loop-roll",
        score,
        (score + 0.08).min(0.86),
        vec!["A source phrase tightens over three stages", "slip release preserves the original song position"],
        vec!["requires stable source looping"],
        anchors,
        vec![
            loop_action(-4.0, 4.0, true),
            play_action(play_at, crate::numeric::round(b_start)),
            bass_action(play_at, "B", 0.12, 0.0),
            volume_action(-3.0, "B", 0.72, 2400.0, "equal-power-in"),
            loop_action(-2.4, 2.0, true),
            loop_action(-1.2, 1.0, true),
            duck_action(-1.0, ctx.assessment.bpm_a, 0.36, 4.0, 0.5, 12.0, 55.0, 100.0),
            loop_action(-0.6, 0.0, false),
            volume_action(-0.5, "A", 0.0, 700.0, "equal-power-out"),
            bass_action(-0.4, "B", 1.0, 700.0),
            handoff_action(handoff_at),
        ],
        RecipeWindowOverrides {
            audible_start_override: Some(-4.0),
            ..Default::default()
        },
        None,
    );
    let fallback = build_safety_timeline_for_anchors(ctx.anchors.b_anchor, "short", 3.4);
    candidate.fallback_timeline = Some(fallback.timeline);
    candidate
}

fn make_hook_teaser(ctx: &RecipeContext) -> RecipeCandidate {
    let final_play_at = -3.2;
    let handoff_at = 0.8;
    let b_start = (ctx.anchors.b_anchor - (handoff_at - final_play_at)).max(0.0);
    let teaser_at = ctx.anchors.b_anchor.max(0.0);
    let score = 0.38
        + ctx.scores.beat_score * 0.12
        + ctx.scores.energy_score * 0.08
        + ctx.assessment.musical_compatibility * 0.14;
    let mut anchors = ctx.anchors.clone();
    anchors.b_start = crate::numeric::round(b_start);
    let mut candidate = base_candidate(
        "hook-teaser",
        score,
        (score + 0.08).min(0.88),
        vec!["B hook is previewed before its phrase-aligned landing", "the teaser clears before the final entry"],
        vec!["requires a trusted isolated hook"],
        anchors,
        vec![
            play_action(-7.0, teaser_at),
            filter_action(-6.8, "B", "highpass", 1200.0, 0.0),
            volume_action(-7.0, "B", 0.32, 260.0, ""),
            volume_action(-5.8, "B", 0.0, 320.0, ""),
            {
                let mut a = TimelineAction::new(-5.4, "B", "stop");
                a
            },
            play_action(final_play_at, crate::numeric::round(b_start)),
            bass_action(final_play_at, "B", 0.12, 0.0),
            volume_action(-3.0, "B", 0.78, 2400.0, "equal-power-in"),
            duck_action(-1.8, ctx.assessment.bpm_a, 0.28, 4.0, 1.0, 18.0, 60.0, 130.0),
            bass_action(-0.7, "A", 0.2, 600.0),
            filter_action(-0.5, "B", "none", 0.0, 600.0),
            bass_action(-0.4, "B", 1.0, 700.0),
            volume_action(-0.3, "A", 0.0, 700.0, "equal-power-out"),
            handoff_action(handoff_at),
        ],
        RecipeWindowOverrides {
            audible_start_override: Some(-7.0),
            ..Default::default()
        },
        None,
    );
    let fallback = build_safety_timeline_for_anchors(ctx.anchors.b_anchor, "short", 3.4);
    candidate.fallback_timeline = Some(fallback.timeline);
    candidate
}

fn make_harmonic_double_drop(ctx: &RecipeContext) -> RecipeCandidate {
    let play_at = -1.6;
    let handoff_at = 0.6;
    let b_start = (ctx.anchors.b_anchor - (handoff_at - play_at)).max(0.0);
    let score = 0.42
        + ctx.scores.beat_score * 0.12
        + ctx.scores.energy_score * 0.1
        + ctx.assessment.musical_compatibility * 0.18;
    let mut anchors = ctx.anchors.clone();
    anchors.b_start = crate::numeric::round(b_start);
    let mut candidate = base_candidate(
        "harmonic-double-drop",
        score,
        (score + 0.08).min(0.94),
        vec!["A and B land together on a tightly matched hook", "kick ducking protects the double drop"],
        vec!["high impact recipe"],
        anchors,
        vec![
            play_action(play_at, crate::numeric::round(b_start)),
            bass_action(play_at, "B", 0.08, 0.0),
            volume_action(-1.3, "B", 0.82, 900.0, "equal-power-in"),
            duck_action(-0.8, ctx.assessment.bpm_a, 0.42, 4.0, 0.5, 10.0, 55.0, 95.0),
            bass_action(-0.45, "A", 0.18, 320.0),
            bass_action(-0.2, "B", 1.0, 320.0),
            volume_action(0.0, "A", 0.0, 420.0, "equal-power-out"),
            handoff_action(handoff_at),
        ],
        RecipeWindowOverrides::default(),
        None,
    );
    let fallback = build_safety_timeline_for_anchors(ctx.anchors.b_anchor, "short", 3.4);
    candidate.fallback_timeline = Some(fallback.timeline);
    candidate
}

fn make_tease_roll_double_drop(ctx: &RecipeContext) -> RecipeCandidate {
    let teaser_at = -7.2;
    let final_play_at = -1.6;
    let handoff_at = 0.6;
    let four_beat_duration = 240.0 / ctx.assessment.bpm_a.max(1.0);
    let loop_start = (ctx.anchors.a_exit - four_beat_duration).max(0.0);
    let b_start = (ctx.anchors.b_anchor - (0.0 - final_play_at)).max(0.0);
    let score = 0.44
        + ctx.scores.beat_score * 0.14
        + ctx.scores.energy_score * 0.1
        + ctx.assessment.musical_compatibility * 0.16;
    let mut anchors = ctx.anchors.clone();
    anchors.b_start = crate::numeric::round(b_start);
    let loop_action = |t: f64, beats: f64, enabled: bool| {
        let mut a = TimelineAction::new(t, "A", "loop");
        a.enabled = Some(enabled);
        a.start_at = Some(crate::numeric::round(loop_start));
        a.bpm = Some(ctx.assessment.bpm_a);
        a.loop_beats = Some(beats);
        a.slip = Some(true);
        a
    };
    let mut candidate = base_candidate(
        "tease-roll-double-drop",
        score,
        (score + 0.08).min(0.96),
        vec!["B hook teaser previews the impact", "A source roll tightens into a protected double drop"],
        vec!["high impact recipe"],
        anchors,
        vec![
            play_action(teaser_at, ctx.anchors.b_anchor),
            filter_action(teaser_at, "B", "highpass", 1200.0, 0.0),
            bass_action(teaser_at, "B", 0.1, 0.0),
            volume_action(-7.0, "B", 0.32, 220.0, ""),
            volume_action(-6.1, "B", 0.0, 180.0, ""),
            TimelineAction::new(-5.8, "B", "stop"),
            loop_action(-4.0, 4.0, true),
            loop_action(-2.0, 2.0, true),
            play_action(final_play_at, crate::numeric::round(b_start)),
            filter_action(final_play_at, "B", "none", 0.0, 0.0),
            bass_action(final_play_at, "B", 0.08, 0.0),
            loop_action(-1.0, 1.0, true),
            loop_action(-0.5, 0.5, true),
            loop_action(-0.14, 0.0, false),
            volume_action(-0.14, "A", 0.08, 0.0, ""),
            volume_action(0.0, "A", 0.0, 0.0, ""),
            filter_action(0.0, "B", "none", 0.0, 0.0),
            volume_action(0.0, "B", 1.0, 0.0, ""),
            bass_action(0.0, "B", 1.0, 0.0),
            handoff_action(handoff_at),
        ],
        RecipeWindowOverrides {
            audible_start_override: Some(teaser_at),
            ..Default::default()
        },
        Some(0.0), // bImpactOffset
    );
    let bass_handoff = make_bass_handoff(ctx);
    candidate.fallback_timeline = Some(bass_handoff.timeline.clone());
    candidate.fallback_recipe = Some("bass-eq-handoff".to_string());
    candidate
}

fn make_safety_long_blend(ctx: &RecipeContext) -> RecipeCandidate {
    let execution = build_safety_timeline_for_anchors(ctx.anchors.b_anchor, &ctx.assessment.overlap_class, ctx.assessment.overlap_duration);
    let score = 0.48
        + ctx.scores.bpm_score * 0.08
        + ctx.scores.beat_score * 0.05
        + ctx.scores.outro_completeness * 0.08
        - ctx.scores.b_intro_aggression * 0.04
        - ctx.scores.style_texture_distance * 0.03;
    let mut risks = vec!["safety fallback"];
    if ctx.section_tier == "reject" {
        risks.push("masked rejected pair");
    }
    if ctx.scores.bass_score < 0.5 {
        risks.push("bass protected");
    }
    if ctx.scores.b_intro_aggression > 0.68 {
        risks.push("intro aggression masked");
    }
    if ctx.scores.style_texture_distance > 0.45 {
        risks.push("texture distance masked");
    }
    if !execution.runway_available {
        risks.push("insufficient B runway");
    }
    let mut anchors = ctx.anchors.clone();
    anchors.b_start = execution.b_start;
    let mut candidate = base_candidate(
        "safety-long-blend",
        score,
        0.72,
        vec![
            "universal conservative blend for weak or rejected pairs",
            "B enters from intro or low-density start instead of hook",
            "low end is delayed to avoid bass collision",
        ],
        risks,
        anchors,
        execution.timeline,
        RecipeWindowOverrides::default(),
        None,
    );
    candidate.window.runway_available = execution.runway_available;
    candidate.window.landing_error = execution.landing_error;
    candidate
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Eligibility {
    pub eligible: bool,
    pub reason: &'static str,
    pub preference: f64,
}

pub fn recipe_eligibility(candidate: &RecipeCandidate, ctx: &RecipeContext) -> Eligibility {
    let assessment = ctx.assessment;
    if !candidate.window.runway_available {
        return Eligibility { eligible: false, reason: "insufficient B runway", preference: 0.0 };
    }
    let route = ctx.route;
    if route == "clean-boundary-handoff" && candidate.recipe != "clean-boundary-handoff" {
        return Eligibility { eligible: false, reason: "clean route forbids foreground overlap", preference: 0.0 };
    }
    if candidate.recipe == "clean-boundary-handoff" {
        if route != "clean-boundary-handoff" {
            return Eligibility { eligible: false, reason: "clean route is not selected", preference: 0.0 };
        }
        let clean_structure_boundary = assessment.exit_source == "structure"
            && assessment.exit_confidence >= 0.55
            && [
                "cadence-boundary",
                "post-hook-boundary",
                "phrase-boundary",
                "vocal-end-boundary",
                "release",
                "outro",
                "natural-tail",
            ]
            .contains(&assessment.exit_type.to_lowercase().as_str());
        if !assessment.entry_trusted || !(assessment.exit_trusted || clean_structure_boundary) {
            return Eligibility { eligible: false, reason: "entry or exit evidence is not trusted", preference: 0.0 };
        }
        return Eligibility { eligible: true, reason: "", preference: 0.5 };
    }
    if candidate.recipe == "safety-long-blend" {
        return Eligibility { eligible: false, reason: "fallback only", preference: 0.0 };
    }
    if candidate.recipe == "intro-outro-long-blend" {
        if !route.is_empty() && route != "structure-mix" {
            return Eligibility { eligible: false, reason: "route requires shorter overlap", preference: 0.0 };
        }
        if !assessment.entry_trusted {
            return Eligibility { eligible: false, reason: "entry evidence is not trusted", preference: 0.0 };
        }
        if !assessment.beat_grid_trusted {
            return Eligibility { eligible: false, reason: "beat grid is not trusted", preference: 0.0 };
        }
        if assessment.relative_tempo_delta > 0.08 {
            return Eligibility { eligible: false, reason: "tempo delta exceeds long blend limit", preference: 0.0 };
        }
        if assessment.overlap_class != "long" {
            return Eligibility { eligible: false, reason: "long overlap is not available", preference: 0.0 };
        }
        return Eligibility { eligible: true, reason: "", preference: 0.12 };
    }
    if candidate.recipe == "bass-eq-handoff" {
        if route == "late-contrast-rise" || route == "terminal-rescue" {
            return Eligibility { eligible: false, reason: "route requires a short protected handoff", preference: 0.0 };
        }
        if !assessment.entry_trusted {
            return Eligibility { eligible: false, reason: "entry evidence is not trusted", preference: 0.0 };
        }
        if !assessment.beat_grid_trusted {
            return Eligibility { eligible: false, reason: "beat grid is not trusted", preference: 0.0 };
        }
        if assessment.relative_tempo_delta > 0.12 {
            return Eligibility { eligible: false, reason: "tempo delta exceeds bass handoff limit", preference: 0.0 };
        }
        if assessment.overlap_class == "short" {
            return Eligibility { eligible: false, reason: "bass handoff needs medium runway", preference: 0.0 };
        }
        return Eligibility {
            eligible: true,
            reason: "",
            preference: if route == "late-contrast-release" { 0.28 } else { 0.18 },
        };
    }
    if candidate.recipe == "spectral-emergence" {
        if route != "structure-mix" {
            return Eligibility { eligible: false, reason: "route does not support a staged spectrum reveal", preference: 0.0 };
        }
        if !assessment.entry_trusted || !assessment.exit_trusted {
            return Eligibility { eligible: false, reason: "entry or exit evidence is not trusted", preference: 0.0 };
        }
        if !["release", "phrase-boundary", "outro", "natural-tail"].contains(&assessment.exit_type.as_str()) {
            return Eligibility { eligible: false, reason: "exit is not a spectrum-safe release", preference: 0.0 };
        }
        if !assessment.beat_grid_trusted
            || assessment.tempo_family_delta > 0.06
            || !assessment.tempo_lock_available
        {
            return Eligibility { eligible: false, reason: "beat or tempo evidence is unsafe", preference: 0.0 };
        }
        if !assessment.musical_evidence
            || assessment.musical_compatibility < 0.68
            || assessment.key_compatibility < 0.58
        {
            return Eligibility { eligible: false, reason: "musical commonality is not strong enough", preference: 0.0 };
        }
        if ctx.scores.a_bass > 0.5 || ctx.scores.b_bass < 0.25 {
            return Eligibility { eligible: false, reason: "low-first reveal would cause weak or stacked bass", preference: 0.0 };
        }
        if ctx.severe_overlap_risk {
            return Eligibility { eligible: false, reason: "vocal or style overlap is unsafe", preference: 0.0 };
        }
        return Eligibility { eligible: true, reason: "", preference: 0.4 };
    }
    if candidate.recipe == "filtered-pickup" {
        if !assessment.entry_trusted {
            return Eligibility { eligible: false, reason: "entry evidence is not trusted", preference: 0.0 };
        }
        if route == "terminal-rescue" || route == "late-contrast-release" {
            return Eligibility { eligible: false, reason: "route does not support an energy pickup", preference: 0.0 };
        }
        if !assessment.beat_grid_trusted {
            return Eligibility { eligible: false, reason: "beat grid is not trusted", preference: 0.0 };
        }
        if assessment.relative_tempo_delta > 0.1 {
            return Eligibility { eligible: false, reason: "tempo delta exceeds filtered pickup limit", preference: 0.0 };
        }
        let rising = route == "late-contrast-rise"
            || ctx.scores.b_energy > ctx.scores.a_energy + 0.08
            || ctx.scores.b_intro_aggression >= 0.58;
        if !rising {
            return Eligibility { eligible: false, reason: "no controlled energy rise", preference: 0.0 };
        }
        return Eligibility {
            eligible: true,
            reason: "",
            preference: if route == "late-contrast-rise" { 0.35 } else { 0.08 },
        };
    }
    if candidate.recipe == "echo-out" {
        let late_route = route == "late-contrast-rise" || route == "late-contrast-release" || route == "terminal-rescue";
        if !late_route && !ctx.severe_overlap_risk {
            return Eligibility { eligible: false, reason: "echo is reserved for difficult transitions", preference: 0.0 };
        }
        return Eligibility {
            eligible: true,
            reason: "",
            preference: if ctx.severe_overlap_risk {
                0.7
            } else if route == "late-contrast-release" {
                0.22
            } else {
                0.08
            },
        };
    }
    if candidate.recipe == "source-loop-roll" {
        if route != "structure-mix" && route != "late-contrast-release" {
            return Eligibility { eligible: false, reason: "route does not support a loop roll", preference: 0.0 };
        }
        if !assessment.entry_trusted || !assessment.exit_trusted {
            return Eligibility { eligible: false, reason: "entry or exit evidence is not trusted", preference: 0.0 };
        }
        if !["release", "phrase-boundary", "outro", "natural-tail"].contains(&assessment.exit_type.as_str()) {
            return Eligibility { eligible: false, reason: "exit is not a loop-safe phrase", preference: 0.0 };
        }
        if !assessment.beat_grid_trusted {
            return Eligibility { eligible: false, reason: "beat grid is not trusted", preference: 0.0 };
        }
        if assessment.relative_tempo_delta > 0.08 {
            return Eligibility { eligible: false, reason: "tempo delta exceeds loop roll limit", preference: 0.0 };
        }
        if assessment.source_runway < 2.0 {
            return Eligibility { eligible: false, reason: "source runway is too short for loop release", preference: 0.0 };
        }
        if ctx.severe_overlap_risk {
            return Eligibility { eligible: false, reason: "vocal or style overlap is unsafe", preference: 0.0 };
        }
        return Eligibility { eligible: true, reason: "", preference: 0.16 };
    }
    if candidate.recipe == "hook-teaser" {
        if route != "structure-mix" {
            return Eligibility { eligible: false, reason: "route does not support a hook teaser", preference: 0.0 };
        }
        let entry_type = ctx.section_entry.map(|e| e.kind.clone()).unwrap_or_default();
        if !assessment.entry_trusted || !["hook", "chorus", "drop"].contains(&entry_type.as_str()) {
            return Eligibility { eligible: false, reason: "landing is not a trusted climax", preference: 0.0 };
        }
        if !assessment.musical_evidence
            || assessment.musical_compatibility < 0.72
            || assessment.melody_similarity < 0.55
        {
            return Eligibility { eligible: false, reason: "musical evidence is not compatible enough", preference: 0.0 };
        }
        if !assessment.beat_grid_trusted || assessment.relative_tempo_delta > 0.1 {
            return Eligibility { eligible: false, reason: "beat or tempo evidence is unsafe", preference: 0.0 };
        }
        if ctx.severe_overlap_risk {
            return Eligibility { eligible: false, reason: "vocal or style overlap is unsafe", preference: 0.0 };
        }
        return Eligibility { eligible: true, reason: "", preference: 0.18 };
    }
    if candidate.recipe == "harmonic-double-drop" {
        if route != "structure-mix" || ctx.section_tier != "magic" {
            return Eligibility { eligible: false, reason: "double drop requires a magic structure route", preference: 0.0 };
        }
        let entry_type = ctx.section_entry.map(|e| e.kind.clone()).unwrap_or_default();
        if !assessment.entry_trusted || !["hook", "chorus", "drop"].contains(&entry_type.as_str()) {
            return Eligibility { eligible: false, reason: "landing is not a trusted climax", preference: 0.0 };
        }
        if !assessment.musical_evidence
            || assessment.musical_compatibility < 0.78
            || assessment.key_compatibility < 0.72
        {
            return Eligibility { eligible: false, reason: "harmonic match is not tight enough", preference: 0.0 };
        }
        if !assessment.beat_grid_trusted || assessment.relative_tempo_delta > 0.06 || ctx.scores.energy_score < 0.7 {
            return Eligibility { eligible: false, reason: "beat, tempo, or energy match is unsafe", preference: 0.0 };
        }
        if ctx.severe_overlap_risk {
            return Eligibility { eligible: false, reason: "vocal or style overlap is unsafe", preference: 0.0 };
        }
        return Eligibility { eligible: true, reason: "", preference: 0.42 };
    }
    if candidate.recipe == "tease-roll-double-drop" {
        if ctx.recent_recipes.iter().any(|r| r == &candidate.recipe) {
            return Eligibility { eligible: false, reason: "impact recipe cooldown", preference: 0.0 };
        }
        if route != "structure-mix" {
            return Eligibility { eligible: false, reason: "route does not support the impact recipe", preference: 0.0 };
        }
        if ctx.section_risks.iter().any(|r| r == "directionality mismatch") {
            return Eligibility { eligible: false, reason: "outgoing phrase direction is not loop-safe", preference: 0.0 };
        }
        let entry_type = ctx.section_entry.map(|e| e.kind.clone()).unwrap_or_default();
        if assessment.entry_source == "fallback"
            || assessment.entry_confidence < 0.78
            || !["hook", "chorus", "drop"].contains(&entry_type.as_str())
        {
            return Eligibility { eligible: false, reason: "landing is not a trusted climax", preference: 0.0 };
        }
        if !assessment.exit_trusted {
            return Eligibility { eligible: false, reason: "entry or exit evidence is not trusted", preference: 0.0 };
        }
        if !["release", "phrase-boundary", "outro", "natural-tail"].contains(&assessment.exit_type.as_str()) {
            return Eligibility { eligible: false, reason: "exit is not a loop-safe phrase", preference: 0.0 };
        }
        if !assessment.beat_grid_trusted || assessment.relative_tempo_delta > 0.06 {
            return Eligibility { eligible: false, reason: "beat or tempo evidence is unsafe", preference: 0.0 };
        }
        let musical_clash = assessment
            .musical_risks
            .iter()
            .any(|risk| risk == "harmonic-clash" || risk == "melody-contour-contrast");
        if !assessment.musical_evidence || assessment.musical_compatibility < 0.72 || musical_clash {
            return Eligibility { eligible: false, reason: "musical evidence is not compatible enough", preference: 0.0 };
        }
        let four_beat_duration = 240.0 / assessment.bpm_a.max(1.0);
        let source_exit = ctx.anchors.a_exit;
        let source_start = source_exit - four_beat_duration;
        if !source_start.is_finite() || source_start < 0.0 || source_exit > ctx.source_duration {
            return Eligibility { eligible: false, reason: "source runway is too short for four beats", preference: 0.0 };
        }
        if ctx.severe_overlap_risk {
            return Eligibility { eligible: false, reason: "vocal or style overlap is unsafe", preference: 0.0 };
        }
        return Eligibility { eligible: true, reason: "", preference: 0.56 };
    }
    if candidate.recipe == "quick-safe-fade" {
        return Eligibility { eligible: true, reason: "", preference: 0.04 };
    }
    Eligibility { eligible: false, reason: "unsupported recipe", preference: 0.0 }
}

#[derive(Debug, Clone)]
pub struct RecipePlanOptions<'a> {
    pub exit_time: Option<f64>,
    pub section_exit: Option<&'a Candidate>,
    pub section_entry: Option<&'a Candidate>,
    pub section_tier: &'a str,
    pub section_risks: &'a [String],
    pub route: &'a str,
    pub recent_recipes: &'a [String],
}

impl<'a> Default for RecipePlanOptions<'a> {
    fn default() -> Self {
        Self {
            exit_time: None,
            section_exit: None,
            section_entry: None,
            section_tier: "",
            section_risks: &[],
            route: "",
            recent_recipes: &[],
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct RecipePlan {
    pub chosen: RecipeCandidate,
    pub candidates: Vec<RecipeCandidate>,
    pub diagnostics: RecipeDiagnostics,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct RecipeDiagnostics {
    pub a_energy: f64,
    pub b_energy: f64,
    pub a_bass: f64,
    pub b_bass: f64,
    pub beat_score: f64,
    pub a_downbeat_offset: Option<f64>,
    pub b_downbeat_offset: Option<f64>,
    pub downbeat_offset: Option<f64>,
    pub energy_score: f64,
    pub bass_score: f64,
    pub bpm_score: f64,
    pub outro_completeness: f64,
    pub b_intro_aggression: f64,
    pub style_texture_distance: f64,
    pub entry_source: String,
    pub entry_confidence: f64,
    pub entry_trusted: bool,
    pub exit_type: String,
    pub exit_confidence: f64,
    pub exit_trusted: bool,
    pub source_runway: f64,
    pub bpm_a: f64,
    pub bpm_b: f64,
    pub relative_tempo_delta: f64,
    pub normalized_bpm_b: f64,
    pub tempo_scale: f64,
    pub tempo_family_delta: f64,
    pub passive_tempo_delta: f64,
    pub target_playback_rate: f64,
    pub tempo_lock_available: bool,
    pub beat_grid_trusted: bool,
    pub musical_evidence: bool,
    pub musical_compatibility: f64,
    pub harmonic_similarity: f64,
    pub key_compatibility: f64,
    pub melody_similarity: f64,
    pub overlap_class: String,
    pub overlap_duration: f64,
    pub runway_available: bool,
    pub landing_error: f64,
    pub eligible_recipes: Vec<String>,
    pub rejected_recipes: Vec<(String, String)>,
}

/// Port of planRecipeCandidates.
pub fn plan_recipe_candidates(
    from_profile: &CueProfile,
    to_profile: &CueProfile,
    opts: &RecipePlanOptions,
) -> RecipePlan {
    let anchors = pick_anchors(from_profile, to_profile, opts.exit_time, opts.section_entry);
    let scores = common_scores(from_profile, to_profile, &anchors);
    let route = opts.route;
    let assessment = safety_assessment(&SafetyAssessmentInput {
        from_profile,
        to_profile,
        exit: opts.section_exit,
        entry: opts.section_entry,
        route,
    });
    let severe_overlap_risk = opts.section_risks.iter().any(|risk| {
        risk == "style bridge mismatch" || risk == "vocal collision" || risk == "vocal overlap"
    });
    let ctx = RecipeContext {
        anchors: &anchors,
        scores: &scores,
        assessment: &assessment,
        section_exit: opts.section_exit,
        section_entry: opts.section_entry,
        route,
        recent_recipes: opts.recent_recipes,
        section_tier: opts.section_tier,
        section_risks: opts.section_risks,
        source_duration: from_profile.duration.max(0.0),
        severe_overlap_risk,
    };
    let safety = make_safety_long_blend(&ctx);
    let mut candidates: Vec<RecipeCandidate> = vec![
        safety.clone(),
    ];
    if route == "clean-boundary-handoff" {
        candidates.push(make_clean_boundary_handoff(&ctx));
    }
    candidates.push(make_long_blend(&ctx));
    candidates.push(make_filtered_pickup(&ctx));
    candidates.push(make_bass_handoff(&ctx));
    candidates.push(make_spectral_emergence(&ctx));
    candidates.push(make_quick_fade(&ctx));
    candidates.push(make_echo_out(&ctx));
    candidates.push(make_source_loop_roll(&ctx));
    candidates.push(make_hook_teaser(&ctx));
    candidates.push(make_harmonic_double_drop(&ctx));
    candidates.push(make_tease_roll_double_drop(&ctx));
    for candidate in &mut candidates {
        candidate.anchors.bpm_a = Some(round(assessment.bpm_a));
        candidate.anchors.bpm_b = Some(round(assessment.bpm_b));
        candidate.anchors.overlap_class = Some(assessment.overlap_class.clone());
        candidate.anchors.overlap_duration = Some(assessment.overlap_duration);
    }
    candidates.sort_by(|a, b| {
        b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal)
            .then(b.confidence.partial_cmp(&a.confidence).unwrap_or(std::cmp::Ordering::Equal))
    });
    let mut evaluated: Vec<RecipeCandidate> = Vec::with_capacity(candidates.len());
    for mut candidate in candidates {
        let eligibility = recipe_eligibility(&candidate, &ctx);
        candidate.eligible = eligibility.eligible;
        candidate.eligibility_reason = eligibility.reason.to_string();
        candidate.selection_score = round(candidate.score + eligibility.preference);
        evaluated.push(candidate);
    }
    let eligible: Vec<&RecipeCandidate> = evaluated
        .iter()
        .filter(|c| c.eligible)
        .collect();
    let mut eligible_sorted: Vec<&RecipeCandidate> = eligible;
    eligible_sorted.sort_by(|a, b| {
        b.selection_score.partial_cmp(&a.selection_score).unwrap_or(std::cmp::Ordering::Equal)
            .then(b.confidence.partial_cmp(&a.confidence).unwrap_or(std::cmp::Ordering::Equal))
    });
    let safety_candidate = evaluated
        .iter()
        .find(|c| c.recipe == "safety-long-blend")
        .cloned()
        .unwrap_or(safety);
    let needs_safety_fallback = opts.section_tier == "weak"
        || opts.section_tier == "reject"
        || opts.section_risks.iter().any(|r| r == "directionality mismatch")
        || opts.section_risks.iter().any(|r| r == "style bridge mismatch");
    let preserve_unrouted_safety = route.is_empty() && (needs_safety_fallback || !assessment.entry_trusted);
    let chosen = if preserve_unrouted_safety {
        safety_candidate.clone()
    } else {
        eligible_sorted
            .first()
            .map(|c| (*c).clone())
            .unwrap_or_else(|| safety_candidate.clone())
    };
    let chosen_overlap = chosen_overlap_diagnostics(&chosen, &safety_candidate);
    let diagnostics = RecipeDiagnostics {
        a_energy: round(scores.a_energy),
        b_energy: round(scores.b_energy),
        a_bass: round(scores.a_bass),
        b_bass: round(scores.b_bass),
        beat_score: round(scores.beat_score),
        a_downbeat_offset: safety_candidate.anchors.a_downbeat_offset.filter(|v| v.is_finite()).map(|v| round(v)),
        b_downbeat_offset: safety_candidate.anchors.b_downbeat_offset.filter(|v| v.is_finite()).map(|v| round(v)),
        downbeat_offset: safety_candidate.anchors.downbeat_offset.filter(|v| v.is_finite()).map(|v| round(v)),
        energy_score: round(scores.energy_score),
        bass_score: round(scores.bass_score),
        bpm_score: round(scores.bpm_score),
        outro_completeness: round(scores.outro_completeness),
        b_intro_aggression: round(scores.b_intro_aggression),
        style_texture_distance: round(scores.style_texture_distance),
        entry_source: assessment.entry_source.clone(),
        entry_confidence: assessment.entry_confidence,
        entry_trusted: assessment.entry_trusted,
        exit_type: assessment.exit_type.clone(),
        exit_confidence: assessment.exit_confidence,
        exit_trusted: assessment.exit_trusted,
        source_runway: assessment.source_runway,
        bpm_a: round(assessment.bpm_a),
        bpm_b: round(assessment.bpm_b),
        relative_tempo_delta: assessment.relative_tempo_delta,
        normalized_bpm_b: assessment.normalized_bpm_b,
        tempo_scale: assessment.tempo_scale,
        tempo_family_delta: assessment.tempo_family_delta,
        passive_tempo_delta: assessment.passive_tempo_delta,
        target_playback_rate: assessment.target_playback_rate,
        tempo_lock_available: assessment.tempo_lock_available,
        beat_grid_trusted: assessment.beat_grid_trusted,
        musical_evidence: assessment.musical_evidence,
        musical_compatibility: round(assessment.musical_compatibility),
        harmonic_similarity: round(assessment.harmonic_similarity),
        key_compatibility: round(assessment.key_compatibility),
        melody_similarity: round(assessment.melody_similarity),
        overlap_class: chosen_overlap.0,
        overlap_duration: chosen_overlap.1,
        runway_available: chosen.window.runway_available,
        landing_error: chosen.window.landing_error,
        eligible_recipes: eligible_sorted.iter().map(|c| c.recipe.clone()).collect(),
        rejected_recipes: evaluated
            .iter()
            .filter(|c| !c.eligible)
            .map(|c| (c.recipe.clone(), c.eligibility_reason.clone()))
            .collect(),
    };
    RecipePlan {
        chosen,
        candidates: evaluated,
        diagnostics,
    }
}

fn chosen_overlap_diagnostics(chosen: &RecipeCandidate, fallback: &RecipeCandidate) -> (String, f64) {    let timeline = &chosen.timeline;
    let handoff = timeline.iter().filter(|a| a.op == "handoff").next_back();
    let play = timeline
        .iter()
        .filter(|a| {
            a.deck == "B" && a.op == "play" && handoff.map(|h| a.t <= h.t).unwrap_or(true)
        })
        .next_back();
    let duration = match (play, handoff) {
        (Some(p), Some(h)) => round(h.t - p.t),
        _ => 0.0,
    };
    if !(duration > 0.0) {
        return (
            fallback.anchors.overlap_class.clone().unwrap_or_else(|| "short".to_string()),
            fallback.anchors.overlap_duration.unwrap_or(3.4),
        );
    }
    let class = if duration <= 4.0 {
        "short"
    } else if duration <= 7.0 {
        "medium"
    } else {
        "long"
    };
    (class.to_string(), duration)
}
