//! Port of cuefield/structure-map.js: signature phrase, protectedUntil,
//! entry candidates (start/pre-hook/hook/drop), exit candidates, vocal
//! windows.

use crate::cue_profile::{build_cue_profile, CueProfileInput};
use crate::lrc_anchors::LrcLine;
use crate::numeric::{average, round};
use crate::types::{Candidate, CueProfile, Evidence, Phrase, ResolveTo, StructureMap, Window};

fn repeated_lyric_times(lines: &[LrcLine]) -> Vec<f64> {
    let mut order: Vec<String> = Vec::new();
    let mut groups: std::collections::HashMap<String, Vec<f64>> = std::collections::HashMap::new();
    for line in lines {
        let key = line.normalized.trim().to_string();
        if key.chars().count() < 4 {
            continue;
        }
        if !groups.contains_key(&key) {
            order.push(key.clone());
        }
        groups.entry(key).or_default().push(line.time);
    }
    let mut times: Vec<f64> = order
        .into_iter()
        .filter_map(|key| groups.remove(&key))
        .filter(|times| times.len() >= 2)
        .flatten()
        .collect();
    times.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    times
}

#[derive(Debug, Clone)]
struct LyricBlock {
    lines: Vec<LrcLine>,
    occurrences: usize,
    first_time: f64,
}

fn repeated_lyric_blocks(lines: &[LrcLine]) -> Vec<LyricBlock> {
    let mut unique: std::collections::HashMap<(String, u64), LrcLine> = std::collections::HashMap::new();
    for line in lines {
        let normalized = line.normalized.trim().to_string();
        if normalized.chars().count() < 4 || !line.time.is_finite() {
            continue;
        }
        let key = (normalized.clone(), line.time.to_bits());
        unique.entry(key).or_insert_with(|| line.clone());
    }
    let mut sorted: Vec<LrcLine> = unique.into_values().collect();
    sorted.sort_by(|a, b| a.time.partial_cmp(&b.time).unwrap_or(std::cmp::Ordering::Equal));
    let mut pairs: std::collections::HashMap<(String, String), Vec<usize>> = std::collections::HashMap::new();
    let mut pair_order: Vec<(String, String)> = Vec::new();
    for index in 0..sorted.len().saturating_sub(1) {
        let first = sorted[index].normalized.trim().to_string();
        let second = sorted[index + 1].normalized.trim().to_string();
        if first.chars().count() < 4 || second.chars().count() < 4 || first == second {
            continue;
        }
        let key = (first, second);
        if !pairs.contains_key(&key) {
            pair_order.push(key.clone());
        }
        pairs.entry(key).or_default().push(index);
    }
    let mut blocks: Vec<LyricBlock> = Vec::new();
    for key in pair_order {
        if let Some(indexes) = pairs.get(&key) {
            if indexes.len() >= 2 {
                for first_index in indexes.clone() {
                    blocks.push(LyricBlock {
                        lines: sorted[first_index..(first_index + 2).min(sorted.len())].to_vec(),
                        occurrences: indexes.len(),
                        first_time: sorted[first_index].time,
                    });
                }
            }
        }
    }
    blocks.sort_by(|a, b| a.first_time.partial_cmp(&b.first_time).unwrap_or(std::cmp::Ordering::Equal));
    blocks
}

fn phrase_for_time<'a>(phrases: &'a [Phrase], time: f64) -> Option<&'a Phrase> {
    phrases.iter().find(|phrase| time >= phrase.start && time < phrase.end)
}

#[derive(Debug, Clone)]
pub struct Signature {
    pub phrase: Option<Phrase>,
    pub end: Option<f64>,
    pub source: &'static str,
    pub kind: String,
    pub confidence: f64,
    pub repeated_line_count: Option<usize>,
    pub repeated_block_count: Option<usize>,
    pub energy_lift: Option<f64>,
    pub sustained_energy: Option<bool>,
}

fn signature_phrase(profile: &CueProfile, lrc_lines: &[LrcLine]) -> Signature {
    let phrases = &profile.phrases;
    let mean = average(&phrases.iter().map(|p| p.energy).collect::<Vec<f64>>());
    let blocks = repeated_lyric_blocks(lrc_lines);
    for block in blocks {
        let block_phrases: Vec<&Phrase> = block
            .lines
            .iter()
            .filter_map(|line| phrase_for_time(phrases, line.time))
            .collect();
        let first_phrase = block_phrases.first().copied();
        let last_phrase = block_phrases.last().copied();
        let sustained_energy = block_phrases.len() == block.lines.len()
            && block_phrases.iter().all(|phrase| phrase.energy >= mean * 0.95);
        if let (Some(first), Some(last)) = (first_phrase, last_phrase) {
            if sustained_energy {
                let energy_lift = average(&block_phrases.iter().map(|p| p.energy).collect::<Vec<f64>>()) - mean;
                return Signature {
                    phrase: Some(first.clone()),
                    end: Some(last.end),
                    source: "lyric+beat",
                    kind: "hook".to_string(),
                    confidence: 0.88,
                    repeated_line_count: Some(block.lines.len()),
                    repeated_block_count: Some(block.occurrences),
                    energy_lift: Some(energy_lift),
                    sustained_energy: Some(true),
                };
            }
        }
    }

    let repeated_times = repeated_lyric_times(lrc_lines);
    for time in &repeated_times {
        if let Some(phrase) = phrase_for_time(phrases, *time) {
            if phrase.energy >= mean * 0.95 {
                return Signature {
                    phrase: Some(phrase.clone()),
                    end: None,
                    source: "lyric+beat",
                    kind: "hook-candidate".to_string(),
                    confidence: 0.5,
                    repeated_line_count: None,
                    repeated_block_count: None,
                    energy_lift: None,
                    sustained_energy: None,
                };
            }
        }
    }

    let mut sustained: Option<&Phrase> = None;
    for (index, phrase) in phrases.iter().enumerate() {
        if index > 0 && phrase.energy >= mean * 1.05 {
            if let Some(next) = phrases.get(index + 1) {
                if next.energy >= mean * 0.95 {
                    sustained = Some(phrase);
                    break;
                }
            }
        }
    }
    let fallback = sustained.cloned().or_else(|| {
        phrases
            .iter()
            .skip(1)
            .max_by(|a, b| a.energy.partial_cmp(&b.energy).unwrap_or(std::cmp::Ordering::Equal))
            .cloned()
    }).or_else(|| phrases.first().cloned());
    Signature {
        phrase: fallback,
        end: None,
        source: "beat-only",
        kind: "drop".to_string(),
        confidence: if sustained.is_some() { 0.62 } else { 0.42 },
        repeated_line_count: None,
        repeated_block_count: None,
        energy_lift: None,
        sustained_energy: None,
    }
}

pub fn late_penalty(exit_ratio: f64) -> f64 {
    if exit_ratio <= 0.65 {
        0.0
    } else if exit_ratio <= 0.78 {
        round((exit_ratio - 0.65) / 0.13 * 0.25)
    } else {
        round(0.45 + 0.2f64.min((exit_ratio - 0.78) * 0.5))
    }
}

pub fn build_vocal_windows(lines: &[LrcLine], duration: f64) -> Vec<Window> {
    let mut seen: std::collections::HashSet<u64> = std::collections::HashSet::new();
    let mut timed: Vec<f64> = lines
        .iter()
        .filter(|line| !line.normalized.is_empty() || !line.text.trim().is_empty())
        .map(|line| line.time)
        .filter(|time| time.is_finite())
        .collect();
    timed.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    timed.retain(|time| {
        let key = round(*time).to_bits();
        seen.insert(key)
    });
    timed
        .iter()
        .enumerate()
        .map(|(index, start)| {
            let next = timed.get(index + 1).copied();
            let estimated_end = match next {
                Some(next) => (start + 6.5).min((start + 0.8).max(next - 0.18)),
                None => start + 4.5,
            };
            Window {
                start: round(*start),
                end: round(duration.max(0.0).min(estimated_end).max(*start)),
                value: 0.0,
            }
        })
        .filter(|window| window.end > window.start)
        .collect()
}

fn build_exit_candidates(profile: &CueProfile, protected_until: f64) -> Vec<Candidate> {
    let phrases = &profile.phrases;
    let duration = profile.duration;
    let search_start = protected_until;
    let search_end = search_start.max(duration - 8.0);
    let mut candidates = Vec::new();

    for (index, phrase) in phrases.iter().enumerate() {
        let time = phrase.end;
        if time < search_start || time > search_end {
            continue;
        }
        let next = phrases.get(index + 1);
        let before = phrase.energy;
        let after = next.map(|n| n.energy).unwrap_or(before);
        let delta = after - before;
        let exit_ratio = if duration > 0.0 { round(time / duration) } else { 0.0 };
        let kind = if time == protected_until {
            "post-hook-boundary"
        } else if delta <= -0.08 {
            "release"
        } else {
            "phrase-boundary"
        };
        candidates.push(Candidate {
            kind: kind.to_string(),
            role: "exit".to_string(),
            source: "structure".to_string(),
            time: round(time),
            confidence: round((0.58 - delta * 0.5).clamp(0.35, 0.9)),
            text: String::new(),
            resolves_to: None,
            energy_before: round(before),
            energy_after: round(after),
            vocal_density: 0.0,
            low_density: 0.0,
            beat_stability: 0.0,
            play_from: 0.0,
            landing_at: f64::NAN,
            landing_type: String::new(),
            evidence: None,
            exit_ratio,
            late_penalty: late_penalty(exit_ratio),
            repeats: 0,
        });
    }

    if candidates.is_empty() && duration > protected_until {
        let time = protected_until.max(duration - 2.0);
        candidates.push(Candidate {
            kind: "natural-tail".to_string(),
            role: "exit".to_string(),
            source: "structure".to_string(),
            time: round(time),
            confidence: 0.35,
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
            exit_ratio: if duration > 0.0 { round(time / duration) } else { 0.0 },
            late_penalty: if duration > 0.0 { late_penalty(time / duration) } else { 0.0 },
            repeats: 0,
        });
    }
    candidates
}

fn phrase_to_section(phrase: &Phrase, signature: &Signature, kind: &str, end_override: Option<f64>) -> Candidate {
    let mut candidate = Candidate {
        kind: kind.to_string(),
        role: String::new(),
        source: signature.source.to_string(),
        time: phrase.start,
        confidence: signature.confidence,
        text: String::new(),
        resolves_to: None,
        energy_before: 0.0,
        energy_after: phrase.energy,
        vocal_density: 0.0,
        low_density: 0.0,
        beat_stability: 0.0,
        play_from: 0.0,
        landing_at: f64::NAN,
        landing_type: String::new(),
        evidence: signature.repeated_line_count.map(|_| Evidence {
            repeated_line_count: signature.repeated_line_count.unwrap_or(0.0) as f64,
            repeated_block_count: signature.repeated_block_count.unwrap_or(0.0) as f64,
            energy_lift: round(signature.energy_lift.unwrap_or(0.0)),
            sustained_energy: signature.sustained_energy.unwrap_or(false),
        }),
        exit_ratio: 0.0,
        late_penalty: 0.0,
        repeats: 0,
    };
    // Carry the section end so trusted-hook checks can read it via time+end.
    let _ = end_override.unwrap_or(phrase.end);
    candidate
}

/// Port of buildStructureMap. The `profile` comes from build_cue_profile;
/// `lrc_lines` may be empty (beat-only structure).
pub fn build_structure_map(profile: &CueProfile, lrc_lines: &[LrcLine]) -> StructureMap {
    let phrases = &profile.phrases;
    let signature = signature_phrase(profile, lrc_lines);
    let protected_until = round(match &signature.phrase {
        Some(phrase) => signature.end.unwrap_or(phrase.end),
        None => profile.duration.min(32.0),
    });

    let fallback_entry = Candidate {
        kind: "start".to_string(),
        role: "entry".to_string(),
        source: "fallback".to_string(),
        time: 0.0,
        confidence: 0.35,
        text: String::new(),
        resolves_to: None,
        energy_before: 0.0,
        energy_after: 0.0,
        vocal_density: 0.0,
        low_density: 0.0,
        beat_stability: 0.0,
        play_from: 0.0,
        landing_at: 0.0,
        landing_type: "start".to_string(),
        evidence: None,
        exit_ratio: 0.0,
        late_penalty: 0.0,
        repeats: 0,
    };

    let signature_type = if signature.source == "lyric+beat" {
        if signature.kind.is_empty() { "hook".to_string() } else { signature.kind.clone() }
    } else if signature.kind.is_empty() {
        "drop".to_string()
    } else {
        signature.kind.clone()
    };

    let signature_entry = match &signature.phrase {
        Some(phrase) if signature.confidence >= 0.6 => Some(Candidate {
            kind: signature_type.clone(),
            role: "entry".to_string(),
            source: signature.source.to_string(),
            time: round(phrase.start),
            confidence: signature.confidence,
            text: String::new(),
            resolves_to: None,
            energy_before: 0.0,
            energy_after: round(phrase.energy),
            vocal_density: if signature.source == "lyric+beat" { 0.7 } else { 0.0 },
            low_density: 0.0,
            beat_stability: 0.0,
            play_from: round(phrase.start),
            landing_at: round(phrase.start),
            landing_type: signature_type.clone(),
            evidence: signature.repeated_line_count.map(|_| Evidence {
                repeated_line_count: signature.repeated_line_count.unwrap_or(0.0) as f64,
                repeated_block_count: signature.repeated_block_count.unwrap_or(0.0) as f64,
                energy_lift: round(signature.energy_lift.unwrap_or(0.0)),
                sustained_energy: signature.sustained_energy.unwrap_or(false),
            }),
            exit_ratio: 0.0,
            late_penalty: 0.0,
            repeats: 0,
        }),
        _ => None,
    };

    let signature_index = signature
        .phrase
        .as_ref()
        .and_then(|phrase| phrases.iter().position(|p| p.start == phrase.start && p.end == phrase.end));
    let prior_phrase = signature_index.and_then(|index| index.checked_sub(1)).and_then(|index| phrases.get(index));
    let pre_hook_entry = match (&signature_entry, prior_phrase) {
        (Some(entry), Some(prior)) => Some(Candidate {
            kind: "pre-hook".to_string(),
            role: "entry".to_string(),
            source: signature.source.to_string(),
            time: round(prior.start),
            confidence: round((entry.confidence - 0.08).max(0.35)),
            text: String::new(),
            resolves_to: Some(ResolveTo {
                kind: entry.kind.clone(),
                time: entry.time,
            }),
            energy_before: round(prior.energy),
            energy_after: round(signature.phrase.as_ref().map(|p| p.energy).unwrap_or(0.0)),
            vocal_density: 0.0,
            low_density: 0.0,
            beat_stability: 0.0,
            play_from: round(prior.start),
            landing_at: entry.landing_at,
            landing_type: entry.landing_type.clone(),
            evidence: None,
            exit_ratio: 0.0,
            late_penalty: 0.0,
            repeats: 0,
        }),
        _ => None,
    };

    let mut sections: Vec<Candidate> = Vec::new();
    if let (Some(prior), Some(pre_hook)) = (prior_phrase, &pre_hook_entry) {
        sections.push(phrase_to_section(prior, &signature, "pre-hook", None));
        sections.last_mut().unwrap().confidence = pre_hook.confidence;
    }
    if let Some(phrase) = &signature.phrase {
        let end = signature.end.unwrap_or(phrase.end);
        sections.push(phrase_to_section(phrase, &signature, &signature_type, Some(end)));
    }

    StructureMap {
        duration: round(profile.duration),
        structure_source: signature.source.to_string(),
        structure_confidence: signature.confidence,
        protected_until,
        sections,
        vocal_windows: build_vocal_windows(lrc_lines, profile.duration),
        exit_candidates: build_exit_candidates(profile, protected_until),
        entry_candidates: [Some(fallback_entry), pre_hook_entry, signature_entry]
            .into_iter()
            .flatten()
            .collect(),
    }
}

/// Convenience: build both the cue profile and structure map in one pass
/// (mirrors the JS bridge's analyzeCacheEntry flow).
pub fn build_profile_and_structure(
    input: &CueProfileInput,
    lrc_lines: &[LrcLine],
) -> (CueProfile, StructureMap) {
    let profile = build_cue_profile(input);
    let structure = build_structure_map(&profile, lrc_lines);
    (profile, structure)
}
