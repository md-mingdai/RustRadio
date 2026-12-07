//! LRC parsing and local lyric sidecar loading.

use std::path::Path;

#[derive(Clone, Debug)]
pub struct LyricLine {
    pub time: f64,
    pub text: String,
    /// Time-aligned translation (`tlyric`), drawn on its own plane under
    /// the line (MR: 0.65 scale, 0.86 opacity, 0.48 world below).
    pub translation: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Lyrics {
    pub lines: Vec<LyricLine>,
}

impl Lyrics {
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub fn index_at(&self, time: f64) -> usize {
        if self.lines.is_empty() {
            return 0;
        }
        let mut idx = 0;
        for (i, line) in self.lines.iter().enumerate() {
            if line.time <= time + 0.001 {
                idx = i;
            } else {
                break;
            }
        }
        idx
    }
}

fn parse_timestamp(tag: &str) -> Option<f64> {
    let mut parts = tag.split(':');
    let mm: f64 = parts.next()?.trim().parse().ok()?;
    let rest = parts.next()?;
    let (ss, frac) = if let Some((s, f)) = rest.split_once('.') {
        (s, f)
    } else if let Some((s, f)) = rest.split_once(':') {
        (s, f)
    } else {
        (rest, "")
    };
    let ss: f64 = ss.trim().parse().ok()?;
    let frac: f64 = if frac.is_empty() {
        0.0
    } else {
        let v: f64 = frac.trim().parse().ok()?;
        v / 10f64.powi(frac.trim().len() as i32)
    };
    Some(mm * 60.0 + ss + frac)
}

/// Parses the common LRC dialect: one or more `[mm:ss.xx]` tags per line,
/// optional metadata tags (`[ar:...]` etc.) which are ignored.
pub fn parse_lrc(text: &str) -> Lyrics {
    let mut lines = Vec::new();
    for raw in text.lines() {
        let mut rest = raw.trim();
        if rest.is_empty() {
            continue;
        }
        let mut times = Vec::new();
        loop {
            let Some(start) = rest.find('[') else { break };
            if start != 0 {
                break;
            }
            let Some(end) = rest.find(']') else { break };
            let tag = &rest[1..end];
            if let Some(t) = parse_timestamp(tag) {
                times.push(t);
                rest = rest[end + 1..].trim_start();
            } else {
                // Metadata tag like [ar:...], [ti:...].
                rest = rest[end + 1..].trim_start();
            }
        }
        let text = rest.trim();
        if text.is_empty() || times.is_empty() {
            continue;
        }
        for t in times {
            lines.push(LyricLine {
                time: t,
                text: text.to_string(),
                translation: None,
            });
        }
    }
    lines.sort_by(|a, b| a.time.partial_cmp(&b.time).unwrap_or(std::cmp::Ordering::Equal));
    lines.dedup_by(|a, b| (a.time - b.time).abs() < 0.001 && a.text == b.text);
    Lyrics { lines }
}

/// Parses the primary LRC plus its `tlyric` companion. Translations are
/// matched to their line by timestamp (within 50 ms); when the two sheets
/// line up one-to-one, the line index is used as a fallback.
pub fn parse_lrc_pair(lrc: &str, translation: Option<&str>) -> Lyrics {
    let mut lyrics = parse_lrc(lrc);
    let Some(trans) = translation else {
        return lyrics;
    };
    let tr = parse_lrc(trans);
    if tr.is_empty() || lyrics.is_empty() {
        return lyrics;
    }
    let index_match = tr.lines.len() == lyrics.lines.len();
    for (i, line) in lyrics.lines.iter_mut().enumerate() {
        let by_time = tr
            .lines
            .iter()
            .find(|t| (t.time - line.time).abs() < 0.05)
            .map(|t| t.text.clone());
        line.translation = by_time
            .or_else(|| index_match.then(|| tr.lines[i].text.clone()))
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty());
    }
    lyrics
}

pub fn load_sidecar(audio_path: &Path) -> Option<Lyrics> {
    let lrc_path = audio_path.with_extension("lrc");
    let text = std::fs::read_to_string(&lrc_path).ok()?;
    let lyrics = parse_lrc(&text);
    if lyrics.is_empty() {
        None
    } else {
        Some(lyrics)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_multi_timestamp_lrc() {
        let text = "[ar:Mineradio]\n[00:01.50][00:03.00]第一句\n[00:05.25]第二句\n";
        let l = parse_lrc(text);
        assert_eq!(l.lines.len(), 3);
        assert!((l.lines[0].time - 1.5).abs() < 1e-6);
        assert!((l.lines[1].time - 3.0).abs() < 1e-6);
        assert!((l.lines[2].time - 5.25).abs() < 1e-6);
        assert_eq!(l.lines[2].text, "第二句");
    }

    #[test]
    fn index_tracks_playback_time() {
        let l = parse_lrc("[00:00.00]a\n[00:10.00]b\n[00:20.00]c\n");
        assert_eq!(l.index_at(0.0), 0);
        assert_eq!(l.index_at(9.9), 0);
        assert_eq!(l.index_at(10.0), 1);
        assert_eq!(l.index_at(25.0), 2);
    }
}
