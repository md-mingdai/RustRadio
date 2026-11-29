//! Port of cuefield/transition-evaluator.js: 5 dimensions + recipeBonus,
//! tier thresholds 0.55 / 0.7 / 0.84, magic recipe gating.

use crate::numeric::{clamp01, round};
use crate::types::{Candidate, Dimensions, Evaluation, TrackMeta};

const STOPWORDS: [&str; 18] = [
    "a", "an", "and", "are", "i", "i'm", "in", "is", "it", "me", "my", "of", "on", "the", "to",
    "we", "you", "you're",
];

pub fn text_of(candidate: &Candidate) -> String {
    candidate.text.trim().to_string()
}

pub fn normalized_text(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut last_space = false;
    for ch in value.to_lowercase().chars() {
        let keep = ch.is_alphanumeric() || ch == '\'' || ch == ' ';
        if keep {
            out.push(ch);
            last_space = false;
        } else if !last_space {
            out.push(' ');
            last_space = true;
        }
    }
    out.trim().to_string()
}

fn tokens(value: &str) -> Vec<String> {
    normalized_text(value)
        .split_whitespace()
        .map(|s| s.to_string())
        .collect()
}

fn content_tokens(value: &str) -> Vec<String> {
    tokens(value)
        .into_iter()
        .filter(|token| token.chars().count() > 2 && !STOPWORDS.contains(&token.as_str()))
        .collect()
}

fn includes_any(value: &str, patterns: &[&str]) -> bool {
    let text = normalized_text(value);
    patterns.iter().any(|pattern| text.contains(pattern))
}

pub fn is_closed_outgoing_phrase(value: &str) -> bool {
    let text = normalized_text(value);
    if text.is_empty() {
        return false;
    }
    includes_any(
        &text,
        &[
            "what's going on",
            "whats going on",
            "what is going on",
            "boss bitch",
        ],
    )
}

pub fn score_exit_suitability(exit: Option<&Candidate>) -> f64 {
    let Some(exit) = exit else { return 0.0 };
    let text = text_of(exit);
    let mut score = if exit.kind == "outro" { 0.74 } else { 0.64 };
    if exit.kind == "release" {
        score += 0.08;
    }
    if text.is_empty() {
        score += 0.04;
    }
    if exit.energy_after < exit.energy_before {
        score += 0.07;
    }
    if is_closed_outgoing_phrase(&text) {
        score = score.min(0.36);
    }
    round(clamp01(score))
}

pub fn score_entry_promise(entry: Option<&Candidate>) -> f64 {
    let Some(entry) = entry else { return 0.0 };
    let mut score = if entry.confidence != 0.0 { entry.confidence } else { 0.5 };
    if entry.kind == "pre-section" {
        score += 0.16;
    }
    if entry.kind == "chorus" || entry.kind == "hook" {
        score += 0.12;
    }
    if entry
        .resolves_to
        .as_ref()
        .map(|r| r.kind == "chorus" || r.kind == "hook")
        .unwrap_or(false)
    {
        score += 0.12;
    }
    if !text_of(entry).is_empty() {
        score += 0.04;
    }
    round(clamp01(score))
}

pub fn score_pair_compatibility(exit: Option<&Candidate>, entry: Option<&Candidate>) -> f64 {
    let (Some(exit), Some(entry)) = (exit, entry) else { return 0.35 };
    let exit_low = if exit.low_density != 0.0 {
        Some(exit.low_density)
    } else if exit.energy_after.is_finite() {
        Some(exit.energy_after)
    } else {
        None
    };
    let entry_low = if entry.low_density != 0.0 {
        Some(entry.low_density)
    } else if entry.energy_after.is_finite() {
        Some(entry.energy_after)
    } else {
        None
    };
    let low_diff = match (exit_low, entry_low) {
        (Some(a), Some(b)) => (a - b).abs(),
        _ => 0.18,
    };
    let energy_diff = if exit.energy_after.is_finite() && entry.energy_after.is_finite() {
        (exit.energy_after - entry.energy_after).abs()
    } else {
        low_diff
    };
    round(clamp01(1.0 - low_diff * 1.4 - energy_diff * 0.8))
}

pub fn score_lyric_handoff(exit: Option<&Candidate>, entry: Option<&Candidate>) -> f64 {
    let (Some(exit), Some(entry)) = (exit, entry) else { return 0.0 };
    let exit_text = text_of(exit);
    let entry_text = text_of(entry);
    if exit_text.is_empty() || entry_text.is_empty() {
        return 0.0;
    }
    let exit_content: std::collections::HashSet<String> = content_tokens(&exit_text).into_iter().collect();
    let entry_content: std::collections::HashSet<String> = content_tokens(&entry_text).into_iter().collect();
    let shared = exit_content.intersection(&entry_content).count();
    let mut score = if shared > 0 {
        (0.48 + shared as f64 * 0.16).min(0.78)
    } else {
        0.0
    };
    let directional_exit = includes_any(&exit_text, &["break through", "through", "help me", "rise", "above", "away", "out"]);
    let pickup_entry = includes_any(&entry_text, &["take me to", "take me", "to the", "into", "come with", "go to"]);
    if directional_exit && pickup_entry {
        score = score.max(0.84);
    }
    round(clamp01(score))
}

pub fn score_directionality(exit: Option<&Candidate>, entry: Option<&Candidate>) -> f64 {
    let (Some(exit), Some(entry)) = (exit, entry) else { return 0.5 };
    let delta = entry.energy_after - exit.energy_after;
    if delta > 0.18 {
        0.46
    } else if delta > 0.04 {
        0.72
    } else if delta < -0.16 {
        0.42
    } else {
        0.68
    }
}

pub fn score_style_compatibility(value: Option<f64>) -> Option<f64> {
    value.map(|v| round(clamp01(v)))
}

struct StyleProfile {
    families: &'static [&'static str],
    moods: &'static [&'static str],
}

const STYLE_PROFILES: [(&str, StyleProfile); 13] = [
    ("avicii", StyleProfile { families: &["electronic", "dance"], moods: &["uplifting", "anthemic"] }),
    ("bingo players", StyleProfile { families: &["electronic", "dance"], moods: &["uplifting"] }),
    ("odesza", StyleProfile { families: &["electronic", "cinematic"], moods: &["uplifting", "warm"] }),
    ("apashe", StyleProfile { families: &["electronic", "cinematic"], moods: &["dark", "theatrical"] }),
    ("acdc|highway to hell", StyleProfile { families: &["rock"], moods: &["raw", "anthemic"] }),
    ("nirvana", StyleProfile { families: &["rock"], moods: &["grunge", "dark"] }),
    ("marilyn manson|sweet dreams", StyleProfile { families: &["rock"], moods: &["gothic", "dark"] }),
    ("glass animals|heat waves", StyleProfile { families: &["alt-pop", "electronic"], moods: &["warm", "melodic"] }),
    ("flume|never be like you", StyleProfile { families: &["electronic", "alt-pop"], moods: &["warm", "future"] }),
    ("lorde", StyleProfile { families: &["alt-pop"], moods: &["melancholic"] }),
    ("snakehips", StyleProfile { families: &["electronic", "pop"], moods: &["warm"] }),
    ("2hollis", StyleProfile { families: &["electronic", "hyperpop"], moods: &["bright"] }),
    ("doja|cardi|lizzo|lil wayne|drake|kanye|connor price", StyleProfile { families: &["rap"], moods: &["rhythmic"] }),
];

fn profile_for_title(title: &str) -> Option<&'static StyleProfile> {
    let text = normalized_text(title);
    STYLE_PROFILES
        .iter()
        .find(|(patterns, _)| patterns.split('|').any(|pattern| text.contains(pattern)))
        .map(|(_, profile)| profile)
}

fn has_tag(profile: &StyleProfile, tag: &str) -> bool {
    profile.families.contains(&tag) || profile.moods.contains(&tag)
}

fn title_of_analysis(track: &TrackMeta) -> String {
    let mut parts = Vec::new();
    if !track.artist.is_empty() {
        parts.push(track.artist.clone());
    }
    if !track.title.is_empty() {
        parts.push(track.title.clone());
    }
    parts.join(" ")
}

pub fn infer_style_compatibility(from_track: &TrackMeta, to_track: &TrackMeta) -> Option<f64> {
    let from = profile_for_title(&title_of_analysis(from_track));
    let to = profile_for_title(&title_of_analysis(to_track));
    let (Some(from), Some(to)) = (from, to) else { return None };

    let family_overlap = from.families.iter().filter(|f| to.families.contains(f)).count();
    let mood_overlap = from.moods.iter().filter(|m| to.moods.contains(m)).count();
    let mut score = 0.5;
    score += if family_overlap > 0 {
        (family_overlap as f64 * 0.16).min(0.3)
    } else {
        -0.04
    };
    score += if mood_overlap > 0 {
        (mood_overlap as f64 * 0.12).min(0.18)
    } else {
        0.0
    };

    let uplifting_into_dark = has_tag(from, "uplifting") && (has_tag(to, "dark") || has_tag(to, "gothic"));
    let raw_rock_jump = has_tag(from, "electronic") && has_tag(to, "rock") && family_overlap == 0;
    let gothic_jump = has_tag(to, "gothic") && mood_overlap == 0;
    if uplifting_into_dark {
        score -= 0.18;
    }
    if raw_rock_jump {
        score -= 0.08;
    }
    if gothic_jump {
        score -= 0.06;
    }
    Some(round(clamp01(score)))
}

fn recipe_for(
    lyric_handoff: f64,
    has_exit_text: bool,
    has_entry_text: bool,
    exit_is_outro: bool,
    exit_late_enough: bool,
    entry_promise: f64,
    entry: Option<&Candidate>,
) -> String {
    if lyric_handoff >= 0.75 {
        return "lyric-handoff".to_string();
    }
    if !has_exit_text
        && has_entry_text
        && exit_is_outro
        && exit_late_enough
        && entry_promise >= 0.75
    {
        return "instrumental-outro-to-vocal-hook".to_string();
    }
    if entry.map(|e| e.kind == "pre-section").unwrap_or(false) {
        return "outro-to-chorus".to_string();
    }
    "section-jump".to_string()
}

fn classify_tier(score: f64, recipe: &str, dimensions: &Dimensions, risks: &[String]) -> String {
    if risks.iter().any(|r| r == "closed outgoing phrase") {
        return "reject".to_string();
    }
    if score < 0.55 {
        return "reject".to_string();
    }
    if score < 0.7 {
        return "weak".to_string();
    }
    if risks.iter().any(|r| r == "style bridge mismatch") {
        return "usable_but_not_magic".to_string();
    }
    let magic_recipe = recipe == "lyric-handoff" || recipe == "instrumental-outro-to-vocal-hook";
    if magic_recipe
        && dimensions.pair_compatibility >= 0.8
        && dimensions.entry_promise >= 0.75
        && dimensions.directionality >= 0.6
    {
        return "magic".to_string();
    }
    if score < 0.84 {
        return "usable_but_not_magic".to_string();
    }
    "usable".to_string()
}

pub fn evaluate_transition_pair(
    exit: Option<&Candidate>,
    entry: Option<&Candidate>,
    from_duration: f64,
    style_compatibility: Option<f64>,
) -> Evaluation {
    let dimensions = Dimensions {
        pair_compatibility: score_pair_compatibility(exit, entry),
        exit_suitability: score_exit_suitability(exit),
        entry_promise: score_entry_promise(entry),
        lyric_handoff: score_lyric_handoff(exit, entry),
        directionality: score_directionality(exit, entry),
        style_compatibility: score_style_compatibility(style_compatibility),
    };
    let exit_is_outro = exit
        .map(|e| e.kind == "outro" || e.kind == "release")
        .unwrap_or(false);
    let exit_late_enough = from_duration == 0.0
        || exit.map(|e| e.time / from_duration >= 0.89).unwrap_or(false);
    let recipe = recipe_for(
        dimensions.lyric_handoff,
        exit.map(|e| !text_of(e).is_empty()).unwrap_or(false),
        entry.map(|e| !text_of(e).is_empty()).unwrap_or(false),
        exit_is_outro,
        exit_late_enough,
        dimensions.entry_promise,
        entry,
    );
    let mut reasons: Vec<String> = Vec::new();
    let mut risks: Vec<String> = Vec::new();
    if dimensions.lyric_handoff >= 0.75 {
        reasons.push("lyric handoff".to_string());
    }
    if recipe == "instrumental-outro-to-vocal-hook" {
        reasons.push("instrumental outro to vocal hook".to_string());
    }
    if dimensions.pair_compatibility >= 0.8 {
        reasons.push("stable energy handoff".to_string());
    }
    if exit
        .map(|e| is_closed_outgoing_phrase(&text_of(e)))
        .unwrap_or(false)
    {
        risks.push("closed outgoing phrase".to_string());
    }
    if dimensions.directionality < 0.5 {
        risks.push("directionality mismatch".to_string());
    }
    if dimensions
        .style_compatibility
        .map(|s| s < 0.62)
        .unwrap_or(false)
    {
        risks.push("style bridge mismatch".to_string());
    }

    let recipe_bonus = if recipe == "lyric-handoff" {
        0.1
    } else if recipe == "instrumental-outro-to-vocal-hook" {
        0.18
    } else {
        0.0
    };
    let score = round(clamp01(
        dimensions.exit_suitability * 0.25
            + dimensions.entry_promise * 0.25
            + dimensions.pair_compatibility * 0.2
            + dimensions.lyric_handoff * 0.2
            + dimensions.directionality * 0.1
            + recipe_bonus,
    ));
    let tier = classify_tier(score, &recipe, &dimensions, &risks);
    Evaluation {
        recipe,
        score,
        tier,
        dimensions,
        reasons,
        risks,
    }
}
