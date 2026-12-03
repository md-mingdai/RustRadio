//! Cross-source song matching, the Rust port of the original's
//! `sourceCandidateRejectReason` / `searchLooksLikeDerivative` rules
//! (`05-playback/07-search.js:794-916`). Used when a track has no stream on
//! its own provider (Qishui) or when a resolved URL fails and the app has to
//! swap sources: a same-title, same-artist studio version is required, and
//! covers / remixes / sped-up edits are rejected.

/// `simpleSearchNorm`: lowercase, drop parenthetical sections and
/// punctuation/whitespace so "Song (Live)" == "song".
pub fn normalize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut depth = 0usize;
    for ch in text.chars() {
        match ch {
            '（' | '(' | '【' | '[' => depth += 1,
            '）' | ')' | '】' | ']' => depth = depth.saturating_sub(1),
            _ if depth > 0 => {}
            c if c.is_whitespace()
                || matches!(
                    c,
                    '·' | '・' | ',' | '，' | '。' | '.' | '!' | '！' | '?' | '？' | '\''
                        | '"' | '“' | '”' | '‘' | '’' | '|' | '-' | '_' | '/'
                ) => {}
            c => out.extend(c.to_lowercase()),
        }
    }
    out
}

/// `searchLooksLikeDerivative`: cover / instrumental / remix / sped-up edits.
pub fn looks_like_derivative(text: &str) -> bool {
    const MARKERS: [&str; 31] = [
        "翻唱",
        "cover",
        "伴奏",
        "instrumental",
        "remix",
        "片段",
        "demo",
        "女声",
        "男声",
        "karaoke",
        "完整版cover",
        "抖音版",
        "dj版",
        "合唱版",
        "改编版",
        "赵露思版",
        "超燃",
        "硬曲",
        "剪辑",
        "二创",
        "氛围",
        "浴室",
        "节奏版",
        "进行曲",
        "加速版",
        "慢速版",
        "变速",
        "串烧",
        "tribute",
        "madefamousby",
        "live",
    ];
    let lower: String = text.to_lowercase().chars().filter(|c| !c.is_whitespace()).collect();
    MARKERS.iter().any(|m| lower.contains(m))
}

/// Splits an artist string the way the original does (`artistNameParts`):
/// `/`, `,`, `&`, `feat.`, `ft.` separate names; each part is normalised.
pub fn artist_parts(artist: &str) -> Vec<String> {
    let lower: String = artist.to_lowercase();
    let mut parts = Vec::new();
    let mut current = String::new();
    let chars: Vec<char> = artist.chars().collect();
    let lower_chars: Vec<char> = lower.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let rest: String = lower_chars[i..].iter().collect();
        // `feat.` / `feat` / `ft.` / `ft` are separators and are dropped.
        let feat_len = ["feat.", "feat ", "ft.", "ft "]
            .iter()
            .find_map(|m| rest.starts_with(m).then_some(m.chars().count()));
        if let Some(len) = feat_len {
            let norm = normalize(&current);
            if !norm.is_empty() {
                parts.push(norm);
            }
            current.clear();
            i += len;
            continue;
        }
        if matches!(chars[i], '/' | ',' | '&') {
            let norm = normalize(&current);
            if !norm.is_empty() {
                parts.push(norm);
            }
            current.clear();
            i += 1;
            continue;
        }
        current.push(chars[i]);
        i += 1;
    }
    let norm = normalize(&current);
    if !norm.is_empty() {
        parts.push(norm);
    }
    parts
}

/// True when the two artist lists share at least one name (either direction
/// substring, so "周杰伦" matches "周杰伦 Jay Chou").
pub fn artists_overlap(a: &[String], b: &[String]) -> bool {
    a.iter().any(|x| {
        b.iter()
            .any(|y| x.contains(y.as_str()) || y.contains(x.as_str()))
    })
}

/// The full check: does `candidate` (title, artist, album) count as the same
/// studio recording as `title`/`artist`? Returns `None` when acceptable, or
/// the original's reject reason.
pub fn reject_reason(
    title: &str,
    artist: &str,
    candidate_title: &str,
    candidate_artist: &str,
    candidate_album: &str,
) -> Option<&'static str> {
    let src_title = normalize(title);
    let cand_title = normalize(candidate_title);
    if src_title.is_empty() || cand_title.is_empty() || src_title != cand_title {
        return Some("title_mismatch");
    }
    let raw = format!("{candidate_title} {candidate_artist} {candidate_album}");
    if looks_like_derivative(&raw) {
        return Some("derivative");
    }
    let src_parts = artist_parts(artist);
    let cand_parts = artist_parts(candidate_artist);
    if src_parts.is_empty() || cand_parts.is_empty() || !artists_overlap(&src_parts, &cand_parts) {
        return Some("artist_mismatch");
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_strips_brackets_and_punctuation() {
        assert_eq!(normalize("Song (Live)"), "song");
        assert_eq!(normalize("【独家】晴天 - 周杰伦"), "晴天周杰伦");
    }

    #[test]
    fn derivative_markers() {
        assert!(looks_like_derivative("晴天 翻唱"));
        assert!(looks_like_derivative("Song (Remix)"));
        assert!(!looks_like_derivative("晴天"));
    }

    #[test]
    fn artist_parts_split() {
        let parts = artist_parts("周杰伦 / 费玉清 feat. 张三");
        assert_eq!(parts, vec!["周杰伦", "费玉清", "张三"]);
    }

    #[test]
    fn same_song_passes_covers_fail() {
        assert_eq!(reject_reason("晴天", "周杰伦", "晴天", "周杰伦", "叶惠美"), None);
        assert_eq!(
            reject_reason("晴天", "周杰伦", "晴天", "某翻唱歌手", "翻唱合集"),
            Some("derivative")
        );
        assert_eq!(
            reject_reason("晴天", "周杰伦", "晴天", "别人", "专辑"),
            Some("artist_mismatch")
        );
    }
}
