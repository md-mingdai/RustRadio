//! Port of cuefield/transition-router.js: route classification with exact
//! conditions (snap-rise >= 0.18, terminal policy, clean boundary gating).

use crate::numeric::{finite_or_null, round};
use crate::types::{Bar, Candidate, CueProfile, Metrics, RoutePolicy};

fn finite(value: f64) -> Option<f64> {
    finite_or_null(value)
}

fn clamp(value: f64, min: f64, max: f64) -> f64 {
    value.min(max).max(min)
}

fn first_finite(values: &[Option<f64>]) -> Option<f64> {
    values.iter().find_map(|v| *v)
}

fn bar_time(bar: &Bar) -> Option<f64> {
    first_finite(&[Some(bar.start), Some(f64::NAN)])
}

fn nearest_bar<'a>(profile: &'a CueProfile, target: f64) -> Option<&'a Bar> {
    let time = finite(target)?;
    let bars: Vec<&Bar> = profile.bars.iter().filter(|bar| bar_time(bar).is_some()).collect();
    if bars.is_empty() || !time.is_finite() {
        return None;
    }
    bars.into_iter().min_by(|a, b| {
        let da = (bar_time(a).unwrap() - time).abs();
        let db = (bar_time(b).unwrap() - time).abs();
        da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
    })
}

fn choose_exit<'a>(exits: &'a [Candidate]) -> Option<(&'a Candidate, f64)> {
    let mut best: Option<(&Candidate, f64, f64)> = None;
    for exit in exits {
        if exit.source == "fallback" {
            continue;
        }
        let Some(time) = finite(exit.time) else { continue };
        let kind = exit.kind.to_lowercase();
        let confidence = finite(exit.confidence).unwrap_or(0.0);
        let late_penalty = finite(exit.late_penalty).unwrap_or(0.0);
        let source_score = if exit.source == "fallback" { 0.0 } else { 100.0 };
        let score = source_score + if kind == "release" { 10.0 } else { 0.0 } + confidence - late_penalty;
        if best.map(|(_, _, s)| score > s).unwrap_or(true) {
            best = Some((exit, time, score));
        }
    }
    best.map(|(exit, time, _)| (exit, time))
}

fn choose_entry<'a>(entries: &'a [Candidate]) -> Option<(&'a Candidate, f64)> {
    let mut best: Option<(&Candidate, f64, f64)> = None;
    for entry in entries {
        if entry.source == "fallback" {
            continue;
        }
        let time = first_finite(&[Some(entry.landing_at), Some(entry.time)])?;
        if !time.is_finite() {
            continue;
        }
        let confidence = finite(entry.confidence).unwrap_or(0.0);
        let source_score = if entry.source == "fallback" { 0.0 } else { 100.0 };
        let score = source_score + confidence;
        if best.map(|(_, _, s)| score > s).unwrap_or(true) {
            best = Some((entry, time, score));
        }
    }
    best.map(|(entry, time, _)| (entry, time))
}

fn preferred_exit_range(base_min: f64, base_max: f64, protected_ratio: f64) -> Vec<f64> {
    let lower = base_min.max(protected_ratio);
    vec![lower, base_max.max(lower)]
}

fn terminal_policy(protected_ratio: f64, reasons: Vec<&str>, metrics: Metrics) -> RoutePolicy {
    RoutePolicy {
        route: "terminal-rescue".to_string(),
        compatibility_class: "uncertain".to_string(),
        contrast_direction: "unknown".to_string(),
        preferred_exit_range: preferred_exit_range(0.88, 0.96, protected_ratio),
        entry_policy: "start-or-downbeat".to_string(),
        overlap_class: "short".to_string(),
        recipe: "terminal-rescue".to_string(),
        reasons: reasons.into_iter().map(|s| s.to_string()).collect(),
        metrics,
    }
}

#[derive(Debug, Clone, Default)]
pub struct RouterOptions<'a> {
    pub from_profile: &'a CueProfile,
    pub to_profile: &'a CueProfile,
    pub exits: &'a [Candidate],
    pub entries: &'a [Candidate],
    pub risks: &'a [String],
    pub protected_until: f64,
    pub enable_clean_boundary: bool,
    pub overlap_evidence_safe: bool,
}

/// Port of classifyTransitionRoute.
pub fn classify_transition_route(opts: &RouterOptions) -> RoutePolicy {
    let from_profile = opts.from_profile;
    let to_profile = opts.to_profile;
    let exits = opts.exits;
    let entries = opts.entries;
    let risks = opts.risks;
    let directionality_mismatch = if risks.iter().any(|r| r == "directionality mismatch") { 1.0 } else { 0.0 };
    let style_bridge_mismatch = risks.iter().any(|r| r == "style bridge mismatch");
    let duration_a = finite(from_profile.duration);
    let duration_b = finite(to_profile.duration);
    let bpm_a = finite(from_profile.bpm);
    let bpm_b = finite(to_profile.bpm);
    let tempo_known = match (bpm_a, bpm_b) {
        (Some(a), Some(b)) if a > 0.0 && b > 0.0 => 1.0,
        _ => 0.0,
    };
    let tempo_delta = if tempo_known == 1.0 {
        (bpm_a.unwrap() - bpm_b.unwrap()).abs() / bpm_a.unwrap().max(bpm_b.unwrap())
    } else {
        1.0
    };
    let protected_ratio = clamp(
        finite(opts.protected_until).unwrap_or(0.0) / (finite(duration_a).unwrap_or(0.0)).max(1.0),
        0.0,
        1.0,
    );
    let base_metrics = Metrics {
        from_snap: f64::NAN,
        to_snap: f64::NAN,
        snap_delta: f64::NAN,
        energy_delta: f64::NAN,
        tempo_delta,
        tempo_known,
        directionality_mismatch,
    };

    if duration_a.map(|d| d <= 0.0).unwrap_or(true) || duration_b.map(|d| d <= 0.0).unwrap_or(true) {
        return terminal_policy(protected_ratio, vec!["invalid-duration"], base_metrics);
    }
    if tempo_known == 0.0 {
        return terminal_policy(protected_ratio, vec!["invalid-bpm"], base_metrics);
    }

    let exit = choose_exit(exits);
    let entry = choose_entry(entries);
    let (Some((exit, exit_time)), Some((entry, _entry_time))) = (exit, entry) else {
        return terminal_policy(protected_ratio, vec!["missing-structure"], base_metrics);
    };

    let from_bar = nearest_bar(from_profile, exit_time);
    let to_bar_time = if entry.landing_at.is_finite() && entry.landing_at != 0.0 {
        entry.landing_at
    } else {
        entry.time
    };
    let to_bar = nearest_bar(to_profile, to_bar_time);
    let from_snap = first_finite(&[
        from_bar.and_then(|b| finite(b.snap_density)),
        from_bar.and_then(|b| finite(b.snap_density)),
    ]);
    let to_snap = first_finite(&[
        to_bar.and_then(|b| finite(b.snap_density)),
        to_bar.and_then(|b| finite(b.snap_density)),
    ]);
    let from_energy = from_bar.and_then(|b| finite(b.energy));
    let to_energy = to_bar.and_then(|b| finite(b.energy));
    let (Some(from_bar), Some(to_bar), Some(from_snap), Some(to_snap), Some(from_energy), Some(to_energy)) =
        (from_bar, to_bar, from_snap, to_snap, from_energy, to_energy)
    else {
        return terminal_policy(protected_ratio, vec!["missing-analysis"], base_metrics);
    };

    let snap_delta = to_snap - from_snap;
    let energy_delta = to_energy - from_energy;
    let metrics = Metrics {
        from_snap,
        to_snap,
        snap_delta,
        energy_delta,
        tempo_delta,
        tempo_known,
        directionality_mismatch,
    };
    let reasons: Vec<String> = if directionality_mismatch == 1.0 {
        vec!["directionality-mismatch".to_string()]
    } else {
        Vec::new()
    };
    if style_bridge_mismatch && tempo_delta >= 0.18 {
        let mut all = reasons.clone();
        all.push("style-bridge-mismatch".to_string());
        return terminal_policy(protected_ratio, all.iter().map(|s| s.as_str()).collect(), metrics);
    }

    let urgent_rise = to_snap >= 0.42 && snap_delta >= 0.18;
    let urgent_release = from_snap >= 0.42 && snap_delta <= -0.18;
    let secondary_rise = energy_delta >= 0.25
        && tempo_delta >= 0.08
        && (directionality_mismatch == 1.0 || snap_delta > 0.0);
    let secondary_release = energy_delta <= -0.25
        && tempo_delta >= 0.08
        && (directionality_mismatch == 1.0 || snap_delta < 0.0);

    if urgent_rise || secondary_rise {
        let mut all = reasons.clone();
        all.push(if urgent_rise { "snap-rise".to_string() } else { "energy-tempo-rise".to_string() });
        all.truncate(4);
        return RoutePolicy {
            route: "late-contrast-rise".to_string(),
            compatibility_class: "contrast".to_string(),
            contrast_direction: "rising".to_string(),
            preferred_exit_range: preferred_exit_range(0.75, 0.9, protected_ratio),
            entry_policy: "filtered-runway".to_string(),
            overlap_class: "short".to_string(),
            recipe: "late-contrast-rise".to_string(),
            reasons: all,
            metrics,
        };
    }

    if urgent_release || secondary_release {
        let mut all = reasons.clone();
        all.push(if urgent_release { "snap-release".to_string() } else { "energy-tempo-release".to_string() });
        all.truncate(4);
        return RoutePolicy {
            route: "late-contrast-release".to_string(),
            compatibility_class: "contrast".to_string(),
            contrast_direction: "falling".to_string(),
            preferred_exit_range: preferred_exit_range(0.72, 0.9, protected_ratio),
            entry_policy: "quiet-runway".to_string(),
            overlap_class: "short-or-medium".to_string(),
            recipe: "late-contrast-release".to_string(),
            reasons: all,
            metrics,
        };
    }

    if opts.enable_clean_boundary && !opts.overlap_evidence_safe {
        let mut all = reasons.clone();
        all.push("overlap-evidence-absent".to_string());
        all.truncate(4);
        return RoutePolicy {
            route: "clean-boundary-handoff".to_string(),
            compatibility_class: "conservative".to_string(),
            contrast_direction: "balanced".to_string(),
            preferred_exit_range: preferred_exit_range(0.32, 0.78, protected_ratio),
            entry_policy: "natural-boundary".to_string(),
            overlap_class: "none".to_string(),
            recipe: "clean-boundary-handoff".to_string(),
            reasons: all,
            metrics,
        };
    }

    RoutePolicy {
        route: "structure-mix".to_string(),
        compatibility_class: "compatible".to_string(),
        contrast_direction: "balanced".to_string(),
        preferred_exit_range: preferred_exit_range(0.32, 0.78, protected_ratio),
        entry_policy: "best-supported".to_string(),
        overlap_class: "adaptive".to_string(),
        recipe: "structure-window".to_string(),
        reasons,
        metrics,
    }
}

pub fn round3(value: f64) -> f64 {
    round(value)
}
