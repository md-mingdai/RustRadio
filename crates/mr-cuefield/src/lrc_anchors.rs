//! Port of cuefield/lrc-anchors.js: LRC parsing, normalization and
//! repeated-group / section-entry / hook-entry / outgoing-phrase finders.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LrcLine {
    pub time: f64,
    pub text: String,
    pub normalized: String,
}

fn clean_text(text: &str) -> String {
    text.split_whitespace().collect::<Vec<&str>>().join(" ")
}

/// Lowercase, strip everything that is not a letter or number (unicode
/// aware), collapse whitespace. Mirrors the JS `normalizeText`.
pub fn normalize_text(text: &str) -> String {
    let lower = clean_text(text).to_lowercase();
    let mut out = String::with_capacity(lower.len());
    let mut last_space = false;
    for ch in lower.chars() {
        if ch.is_alphanumeric() {
            out.push(ch);
            last_space = false;
        } else if !last_space {
            out.push(' ');
            last_space = true;
        }
    }
    clean_text(&out)
}

fn to_seconds(mm: &str, ss: &str, frac: Option<&str>) -> f64 {
    let mm: f64 = mm.parse().unwrap_or(0.0);
    let ss: f64 = ss.parse().unwrap_or(0.0);
    let frac_val = match frac {
        Some(f) => {
            let digits = f.chars().count().max(1) as i32;
            let value: f64 = f.parse().unwrap_or(0.0);
            value / 10f64.powi(digits)
        }
        None => 0.0,
    };
    mm * 60.0 + ss + frac_val
}

/// Parse LRC text into time-sorted lines. Mirrors the JS regex:
/// `^\[(\d{1,2}):(\d{2})(?:[.:](\d{1,3}))?\]\s*(.*)$`
pub fn parse_lrc(text: &str) -> Vec<LrcLine> {
    let mut lines = Vec::new();
    for raw in text.split('\n') {
        if let Some(parsed) = parse_lrc_line(raw) {
            lines.push(parsed);
        }
    }
    lines.sort_by(|a, b| a.time.partial_cmp(&b.time).unwrap_or(std::cmp::Ordering::Equal));
    lines
}

fn parse_lrc_line(raw: &str) -> Option<LrcLine> {
    let bytes = raw.as_bytes();
    // must start with '['
    if bytes.first() != Some(&b'[') {
        return None;
    }
    let rest = &raw[1..];
    let close = rest.find(']')?;
    let stamp = &rest[..close];
    let lyric_raw = &rest[close + 1..];

    // stamp: (\d{1,2}):(\d{2})(?:[.:](\d{1,3}))?
    let (mm_ss, frac) = match stamp.find(['.', ':']) {
        Some(idx) if idx > 0 => {
            let (a, b) = stamp.split_at(idx);
            (&stamp[..idx], Some(&b[1..]))
        }
        _ => (stamp, None),
    };
    let colon = mm_ss.find(':')?;
    let mm = &mm_ss[..colon];
    let ss = &mm_ss[colon + 1..];
    if mm.is_empty() || mm.len() > 2 || !mm.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    if ss.len() != 2 || !ss.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    if let Some(f) = frac {
        if f.is_empty() || f.len() > 3 || !f.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
    }
    let lyric = clean_text(lyric_raw);
    if lyric.is_empty() {
        return None;
    }
    Some(LrcLine {
        time: to_seconds(mm, ss, frac),
        text: lyric.clone(),
        normalized: normalize_text(&lyric),
    })
}

/// Groups of identical normalized lines repeated >= 2 times, in original
/// encounter order of groups (Map insertion order in JS).
pub fn repeated_groups(lines: &[LrcLine]) -> Vec<Vec<LrcLine>> {
    let mut order: Vec<String> = Vec::new();
    let mut groups: std::collections::HashMap<String, Vec<LrcLine>> = std::collections::HashMap::new();
    for line in lines {
        if line.normalized.is_empty() || line.normalized.chars().count() < 4 {
            continue;
        }
        if !groups.contains_key(&line.normalized) {
            order.push(line.normalized.clone());
        }
        groups.entry(line.normalized.clone()).or_default().push(line.clone());
    }
    order
        .into_iter()
        .filter_map(|key| groups.remove(&key))
        .filter(|group| group.len() >= 2)
        .collect()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SectionEntryCandidate {
    pub kind: String,
    pub section_type: String,
    pub time: f64,
    pub text: String,
    pub repeats: usize,
    pub score: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolves_to: Option<ResolveTo>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct ResolveTo {
    pub time: f64,
    pub text: String,
    pub section_type: String,
}

fn find_section_entries_inner(lines: &[LrcLine], prefer_after: f64) -> Vec<SectionEntryCandidate> {
    let repeated: Vec<SectionEntryCandidate> = repeated_groups(lines)
        .iter()
        .flat_map(|group| {
            group.iter().map(move |line| SectionEntryCandidate {
                kind: "section-entry".to_string(),
                section_type: "repeated-vocal".to_string(),
                time: line.time,
                text: line.text.clone(),
                repeats: group.len(),
                score: group.len() as f64 * 10.0
                    + if line.time >= prefer_after { 3.0 } else { 0.0 }
                    + (line.normalized.split(' ').count() as f64).min(4.0),
                resolves_to: None,
            })
        })
        .filter(|candidate| candidate.time >= prefer_after)
        .collect();

    let pre_sections: Vec<SectionEntryCandidate> = repeated
        .iter()
        .filter_map(|candidate| {
            let before: Vec<&LrcLine> = lines
                .iter()
                .filter(|line| line.time < candidate.time && line.time >= candidate.time - 16.0)
                .collect();
            let anchor = before.last()?;
            Some(SectionEntryCandidate {
                kind: "section-entry".to_string(),
                section_type: "pre-section".to_string(),
                time: anchor.time,
                text: anchor.text.clone(),
                repeats: candidate.repeats,
                score: candidate.score - 1.0,
                resolves_to: Some(ResolveTo {
                    time: candidate.time,
                    text: candidate.text.clone(),
                    section_type: candidate.section_type.clone(),
                }),
            })
        })
        .collect();

    let mut candidates = repeated;
    candidates.extend(pre_sections);
    if !candidates.is_empty() {
        candidates.sort_by(|a, b| {
            b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal)
                .then(a.time.partial_cmp(&b.time).unwrap_or(std::cmp::Ordering::Equal))
        });
        return candidates;
    }

    let fallback = lines
        .iter()
        .find(|line| line.time >= prefer_after)
        .or_else(|| lines.first());
    match fallback {
        Some(line) => vec![SectionEntryCandidate {
            kind: "section-candidate".to_string(),
            section_type: "timed-entry".to_string(),
            time: line.time,
            text: line.text.clone(),
            repeats: 1,
            score: 0.0,
            resolves_to: None,
        }],
        None => Vec::new(),
    }
}

pub fn find_section_entry(lines: &[LrcLine], prefer_after: f64) -> Option<SectionEntryCandidate> {
    find_section_entries_inner(lines, prefer_after).into_iter().next()
}

pub fn find_section_entries(lines: &[LrcLine], prefer_after: f64) -> Vec<SectionEntryCandidate> {
    find_section_entries_inner(lines, prefer_after)
}

/// Hook entry: same as the top section entry but with kind remapped.
pub fn find_hook_entry(lines: &[LrcLine], prefer_after: f64) -> Option<SectionEntryCandidate> {
    let mut entry = find_section_entry(lines, prefer_after)?;
    entry.kind = if entry.kind == "section-entry" {
        "hook".to_string()
    } else {
        "hook-candidate".to_string()
    };
    Some(entry)
}

/// Last line within `[before - max_lookback, before]`, else the last line at
/// or before `before`.
pub fn find_outgoing_phrase(lines: &[LrcLine], before: f64, max_lookback: f64) -> Option<LrcLine> {
    let before = if before.is_finite() { before } else { f64::INFINITY };
    let mut chosen: Option<&LrcLine> = None;
    for line in lines {
        if line.time <= before && line.time >= before - max_lookback {
            chosen = Some(line);
        }
    }
    if chosen.is_none() {
        for line in lines {
            if line.time <= before {
                chosen = Some(line);
            }
        }
    }
    chosen.cloned()
}
