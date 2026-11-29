//! Port of cuefield/lyric-link.js: token overlap, call-response pronouns,
//! suffix-link scoring, vocal-collision penalty.

use serde::{Deserialize, Serialize};

use crate::lrc_anchors::LrcLine;
use crate::numeric::{clamp01, round};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LyricLinkResult {
    pub score: f64,
    pub reasons: Vec<String>,
}

fn normalize(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut last_space = false;
    for ch in value.chars() {
        let keep = ch.is_ascii_lowercase()
            || ch.is_ascii_digit()
            || ch.is_ascii_uppercase()
            || ('\u{3400}'..='\u{9fff}').contains(&ch)
            || ('\u{3040}'..='\u{30ff}').contains(&ch)
            || ('\u{ac00}'..='\u{d7af}').contains(&ch);
        if keep {
            out.extend(ch.to_lowercase());
            last_space = false;
        } else if !last_space {
            out.push(' ');
            last_space = true;
        }
    }
    out.trim().to_string()
}

/// Unique normalized units (latin words + individual CJK/kana/hangul chars).
fn units(value: &str) -> Vec<String> {
    let normalized = normalize(value);
    let mut out: Vec<String> = Vec::new();
    for token in normalized.split_whitespace() {
        let is_ascii_word = token.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
        if is_ascii_word {
            out.push(token.to_string());
        } else {
            for ch in token.chars() {
                let single = ch.to_string();
                if !out.contains(&single) {
                    out.push(single);
                }
            }
        }
    }
    out
}

fn last_line_before<'a>(lines: &'a [LrcLine], before: f64) -> Option<&'a LrcLine> {
    lines
        .iter()
        .filter(|line| line.time <= before && !normalize(&line.normalized).is_empty())
        .max_by(|a, b| a.time.partial_cmp(&b.time).unwrap_or(std::cmp::Ordering::Equal))
}

fn lines_at_climax(lines: &[LrcLine], time: f64) -> Vec<LrcLine> {
    let mut sorted: Vec<&LrcLine> = lines
        .iter()
        .filter(|line| !normalize(&line.normalized).is_empty())
        .collect();
    sorted.sort_by(|a, b| a.time.partial_cmp(&b.time).unwrap_or(std::cmp::Ordering::Equal));
    let near: Vec<LrcLine> = sorted
        .iter()
        .filter(|line| line.time >= time - 0.75 && line.time <= time + 12.0)
        .take(2)
        .map(|line| (*line).clone())
        .collect();
    if !near.is_empty() {
        return near;
    }
    sorted
        .iter()
        .filter(|line| line.time >= time)
        .take(2)
        .map(|line| (*line).clone())
        .collect()
}

fn contains_pronoun(text: &str, values: &[&str]) -> bool {
    let normalized = format!(" {} ", normalize(text));
    values.iter().any(|value| {
        if value.chars().count() == 1 {
            normalized.contains(*value)
        } else {
            normalized.contains(&format!(" {value} "))
        }
    })
}

fn is_call_response(from_text: &str, to_text: &str) -> bool {
    let from_first = contains_pronoun(from_text, &["我", "i", "me", "we", "us"]);
    let from_second = contains_pronoun(from_text, &["你", "you"]);
    let to_first = contains_pronoun(to_text, &["我", "i", "me", "we", "us"]);
    let to_second = contains_pronoun(to_text, &["你", "you"]);
    (from_first && to_second) || (from_second && to_first)
}

fn final_unit(value: &str) -> String {
    let normalized = normalize(value);
    normalized
        .split_whitespace()
        .next_back()
        .unwrap_or(&normalized)
        .to_string()
}

fn suffix_linked(from_text: &str, to_text: &str) -> bool {
    let from = final_unit(from_text);
    let to = final_unit(to_text);
    if from.is_empty() || to.is_empty() || from == to {
        return false;
    }
    let max = (from.chars().count()).min(to.chars().count()).min(4);
    let max = max.max(0);
    let mut length = max;
    while length >= 2 {
        let from_tail: String = from.chars().skip(from.chars().count() - length).collect();
        let to_tail: String = to.chars().skip(to.chars().count() - length).collect();
        if from_tail == to_tail {
            return true;
        }
        length -= 1;
    }
    false
}

/// Score how well the outgoing lyric links into the incoming climax lines.
pub fn score_lyric_link(
    from_lines: &[LrcLine],
    to_lines: &[LrcLine],
    exit_time: f64,
    climax_time: f64,
    vocal_overlap_sec: f64,
) -> LyricLinkResult {
    let exit_time = if exit_time.is_finite() { exit_time } else { f64::INFINITY };
    let climax_time = if climax_time.is_finite() { climax_time } else { 0.0 };
    let Some(outgoing) = last_line_before(from_lines, exit_time) else {
        return LyricLinkResult {
            score: 0.0,
            reasons: vec!["missing-lines".to_string()],
        };
    };
    let incoming_lines = lines_at_climax(to_lines, climax_time);
    if incoming_lines.is_empty() {
        return LyricLinkResult {
            score: 0.0,
            reasons: vec!["missing-lines".to_string()],
        };
    }

    let from_text = if outgoing.normalized.is_empty() {
        outgoing.text.clone()
    } else {
        outgoing.normalized.clone()
    };
    let to_text = incoming_lines
        .iter()
        .map(|line| {
            if line.normalized.is_empty() {
                line.text.clone()
            } else {
                line.normalized.clone()
            }
        })
        .collect::<Vec<String>>()
        .join(" ");
    let from_units = units(&from_text);
    let to_units = units(&to_text);
    let overlap = from_units.iter().filter(|u| to_units.contains(u)).count();
    let overlap_ratio = overlap as f64 / (from_units.len().min(to_units.len()).max(1)) as f64;
    let mut reasons: Vec<String> = Vec::new();
    let mut score = overlap_ratio * 0.65;
    if overlap_ratio >= 0.2 {
        reasons.push("token-overlap".to_string());
    }
    if is_call_response(&from_text, &to_text) {
        score += 0.18;
        reasons.push("call-response".to_string());
    }
    if suffix_linked(&from_text, &to_text) {
        score += 0.17;
        reasons.push("suffix-link".to_string());
    }
    if vocal_overlap_sec > 1.5 {
        score -= 0.25;
        reasons.push("vocal-collision".to_string());
    }
    if reasons.is_empty() {
        reasons.push("no-link".to_string());
    }
    LyricLinkResult {
        score: round(clamp01(score)),
        reasons,
    }
}
