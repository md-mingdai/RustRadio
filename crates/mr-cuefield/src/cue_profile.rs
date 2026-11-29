//! Port of cuefield/cue-profile.js: bars / phrases / downbeats / cue points /
//! energy windows / BPM from grid step. Shadow diagnostics are kept minimal.

use serde::{Deserialize, Serialize};

use crate::numeric::{average, clamp01, finite_or, round, round_digits};
use crate::types::{
    AudioMetrics, Bar, Beat, CuePoints, CueProfile, Downbeat, GridQuality, Phrase, ProfileWindows,
    TrackMeta, Window,
};

fn normalize_beats(beats: &[Beat]) -> Vec<Beat> {
    let mut out: Vec<Beat> = beats
        .iter()
        .enumerate()
        .map(|(index, beat)| Beat {
            time: round(beat.time),
            index,
            low: beat.low,
            body: beat.body,
            snap: beat.snap,
            impact: if beat.impact.is_finite() && beat.impact != 0.0 {
                beat.impact
            } else {
                beat.strength
            },
            confidence: if beat.confidence.is_finite() && beat.confidence != 0.0 {
                beat.confidence
            } else {
                0.5
            },
            ..beat.clone()
        })
        .filter(|beat| beat.time.is_finite())
        .collect();
    out.sort_by(|a, b| a.time.partial_cmp(&b.time).unwrap_or(std::cmp::Ordering::Equal));
    // Re-index after sorting like the JS map(index => ...) would.
    for (index, beat) in out.iter_mut().enumerate() {
        beat.index = index;
    }
    out
}

fn infer_grid_step(explicit: f64, beats: &[Beat]) -> f64 {
    if explicit > 0.0 {
        return explicit;
    }
    let mut deltas = Vec::new();
    for pair in beats.windows(2) {
        let delta = pair[1].time - pair[0].time;
        if delta > 0.0 && delta < 4.0 {
            deltas.push(delta);
        }
    }
    let avg = round_digits(average(&deltas), 3);
    if avg != 0.0 {
        avg
    } else {
        0.5
    }
}

fn is_downbeat(beat: &Beat, index: usize) -> bool {
    if beat.downbeat || beat.phrase {
        return true;
    }
    if beat.combo.to_lowercase() == "downbeat" {
        return true;
    }
    index % 4 == 0
}

fn beats_in_range(beats: &[Beat], start: f64, end: f64) -> Vec<Beat> {
    beats
        .iter()
        .filter(|beat| beat.time >= start && beat.time < end)
        .cloned()
        .collect()
}

fn build_bars(beats: &[Beat], downbeats: &[Downbeat], grid_step: f64, duration: f64, stable_confidence: f64) -> Vec<Bar> {
    downbeats
        .iter()
        .enumerate()
        .map(|(index, downbeat)| {
            let next = downbeats.get(index + 1);
            let start = downbeat.time;
            let end = (next.map(|n| n.time).unwrap_or(start + grid_step * 4.0)).min(duration);
            let window = beats_in_range(beats, start, if end > start { end } else { start + grid_step * 4.0 });
            let stable_count = window.iter().filter(|beat| beat.confidence >= stable_confidence).count();
            Bar {
                index,
                start: round(start),
                end: round(if end > start { end } else { start + grid_step * 4.0 }),
                energy: round(average(&window.iter().map(|b| b.beat_energy()).collect::<Vec<f64>>())),
                low_density: round(average(&window.iter().map(|b| b.low).collect::<Vec<f64>>())),
                body_density: round(average(&window.iter().map(|b| b.body).collect::<Vec<f64>>())),
                snap_density: round(average(&window.iter().map(|b| b.snap).collect::<Vec<f64>>())),
                beat_stability: round(if window.is_empty() {
                    0.0
                } else {
                    stable_count as f64 / window.len() as f64
                }),
            }
        })
        .collect()
}

fn grid_timing_stability(beats: &[Beat], grid_step: f64) -> f64 {
    if grid_step <= 0.0 || beats.len() < 2 {
        return 0.0;
    }
    let mut stable = 0.0;
    for pair in beats.windows(2) {
        let delta_in_beats = (pair[1].time - pair[0].time) / grid_step;
        let nearest = delta_in_beats.round();
        if nearest >= 1.0 && (delta_in_beats - nearest).abs() <= 0.18 {
            stable += 1.0;
        }
    }
    round(stable / (beats.len() - 1) as f64)
}

fn build_phrases(bars: &[Bar], duration: f64) -> Vec<Phrase> {
    let mut phrases = Vec::new();
    let mut i = 0;
    while i < bars.len() {
        let start = &bars[i];
        let end_index = (i + 8).min(bars.len()) - 1;
        let end = &bars[end_index];
        phrases.push(Phrase {
            index: phrases.len(),
            start: start.start,
            end: if end_index != i { end.end } else { duration },
            bars: if end_index != i {
                (end.index - start.index + 1) as f64
            } else {
                1.0
            },
            energy: round(average(&bars[i..(i + 8).min(bars.len())].iter().map(|b| b.energy).collect::<Vec<f64>>())),
        });
        i += 8;
    }
    phrases
}

fn build_windows(beats: &[Beat], duration: f64, size: f64) -> ProfileWindows {
    let mut energy = Vec::new();
    let mut bass = Vec::new();
    let mut vocal = Vec::new();
    let mut start = 0.0;
    while start < duration {
        let end = duration.min(start + size);
        let window = beats_in_range(beats, start, end);
        energy.push(Window {
            start: round(start),
            end: round(end),
            value: round(average(&window.iter().map(|b| b.beat_energy()).collect::<Vec<f64>>())),
        });
        bass.push(Window {
            start: round(start),
            end: round(end),
            value: round(average(&window.iter().map(|b| b.low).collect::<Vec<f64>>())),
        });
        vocal.push(Window {
            start: round(start),
            end: round(end),
            value: 0.0,
        });
        start += size;
    }
    ProfileWindows { energy, bass, vocal }
}

fn best_candidate<'a>(
    candidates: &'a [crate::types::Candidate],
    predicate: impl Fn(&crate::types::Candidate) -> bool,
) -> Option<&'a crate::types::Candidate> {
    candidates
        .iter()
        .filter(|c| c.time.is_finite() && predicate(c))
        .min_by(|a, b| {
            b.confidence
                .partial_cmp(&a.confidence)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a.time.partial_cmp(&b.time).unwrap_or(std::cmp::Ordering::Equal))
        })
}

fn build_cue_points(
    candidates: &[crate::types::Candidate],
    downbeats: &[Downbeat],
    bars: &[Bar],
    duration: f64,
) -> CuePoints {
    let intro = best_candidate(candidates, |c| {
        c.role == "entry" && (c.kind == "intro" || c.time <= 24.0)
    })
    .or_else(|| best_candidate(candidates, |c| c.role == "entry"));
    let outro = best_candidate(candidates, |c| {
        c.role == "exit" && (c.kind == "outro" || c.kind == "release")
    })
    .or_else(|| best_candidate(candidates, |c| c.role == "exit"));
    let average_energy = average(&bars.iter().map(|bar| bar.energy).collect::<Vec<f64>>());
    let first_strong = bars
        .iter()
        .find(|bar| bar.energy >= average_energy * 0.95)
        .or_else(|| bars.first());
    let last_exit = candidates
        .iter()
        .filter(|c| c.role == "exit")
        .max_by(|a, b| a.time.partial_cmp(&b.time).unwrap_or(std::cmp::Ordering::Equal));

    CuePoints {
        intro_start: round(intro.map(|c| c.time).unwrap_or_else(|| downbeats.first().map(|d| d.time).unwrap_or(0.0))),
        intro_end: round(first_strong
            .map(|bar| bar.start.max(intro.map(|c| c.time).unwrap_or(0.0)))
            .unwrap_or_else(|| 16.0f64.min(duration))),
        first_strong_downbeat: round(first_strong
            .map(|bar| bar.start)
            .unwrap_or_else(|| downbeats.first().map(|d| d.time).unwrap_or(0.0))),
        outro_start: round(outro.map(|c| c.time).unwrap_or_else(|| (duration - 16.0).max(0.0))),
        outro_end: round(duration),
        last_safe_phrase_end: round(last_exit.map(|c| c.time).unwrap_or_else(|| (duration - 8.0).max(0.0))),
    }
}

fn normalize_audio_metrics(value: Option<&AudioMetrics>) -> AudioMetrics {
    let metric = |input: Option<f64>| -> Option<f64> {
        match input {
            Some(number) if number >= -80.0 && number <= 6.0 => Some(round(number)),
            _ => None,
        }
    };
    let source = value.copied().unwrap_or_default();
    AudioMetrics {
        short_term_lufs: metric(source.short_term_lufs),
        true_peak_dbtp: metric(source.true_peak_dbtp),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct CueProfileInput {
    pub track: TrackMeta,
    /// gridStep explicit override (0 when unknown).
    pub grid_step: f64,
    pub beats: Vec<Beat>,
    /// Optional separate grid beats (fallback: main beats).
    #[serde(default)]
    pub grid_beats: Option<Vec<Beat>>,
    /// map.duration (used when larger than track.duration).
    #[serde(default)]
    pub duration: f64,
    #[serde(default)]
    pub candidates: Vec<crate::types::Candidate>,
    #[serde(default)]
    pub musical_profile: Option<crate::types::MusicalProfile>,
    #[serde(default)]
    pub audio_metrics: Option<AudioMetrics>,
}

/// Port of buildCueProfile. Shadow diagnostics are reduced to tempo/downbeat
/// stability summaries stored in grid_quality (used by the router only).
pub fn build_cue_profile(input: &CueProfileInput) -> CueProfile {
    let beats = normalize_beats(&input.beats);
    let grid_step = infer_grid_step(input.grid_step, &beats);
    let last_beat = beats.last().map(|b| b.time).unwrap_or(0.0);
    let duration = round(
        input
            .duration
            .max(input.track.duration)
            .max(if beats.is_empty() { 0.0 } else { last_beat + grid_step }),
    );
    let downbeats: Vec<Downbeat> = beats
        .iter()
        .enumerate()
        .filter(|(index, beat)| is_downbeat(beat, *index))
        .map(|(_, beat)| Downbeat {
            time: beat.time,
            confidence: beat.confidence,
            energy: round(beat.beat_energy()),
        })
        .collect();
    let bars = build_bars(&beats, &downbeats, grid_step, duration, 0.75);
    let grid_beats_source: Vec<Beat> = match &input.grid_beats {
        Some(g) if !g.is_empty() => normalize_beats(g),
        _ => beats.clone(),
    };
    let grid_downbeats: Vec<Downbeat> = grid_beats_source
        .iter()
        .enumerate()
        .filter(|(index, beat)| is_downbeat(beat, *index))
        .map(|(_, beat)| Downbeat {
            time: beat.time,
            confidence: beat.confidence,
            energy: round(beat.beat_energy()),
        })
        .collect();
    let grid_bars = build_bars(&grid_beats_source, &grid_downbeats, grid_step, duration, 0.7);

    let grid_quality = GridQuality {
        downbeat_count: grid_downbeats.len(),
        downbeat_confidence: round(average(&grid_downbeats.iter().map(|d| d.confidence).collect::<Vec<f64>>())),
        beat_stability: round(average(&grid_bars.iter().map(|b| b.beat_stability).collect::<Vec<f64>>())),
        timing_stability: grid_timing_stability(&grid_beats_source, grid_step),
    };

    let phrases = build_phrases(&bars, duration);
    let cue_points = build_cue_points(&input.candidates, &downbeats, &bars, duration);
    let windows = build_windows(&beats, duration, 8.0);

    CueProfile {
        track: input.track.clone(),
        duration,
        bpm: if grid_step > 0.0 { round_digits(60.0 / grid_step, 2) } else { 0.0 },
        grid_step,
        beats,
        downbeats,
        bars,
        grid_quality,
        phrases,
        cue_points,
        windows,
        candidates: input.candidates.clone(),
        musical_profile: input.musical_profile.clone(),
        audio_metrics: normalize_audio_metrics(input.audio_metrics.as_ref()),
    }
}

/// Helper matching JS `toNumber(value, fallback)` for optional fields.
pub fn to_number(value: Option<f64>, fallback: f64) -> f64 {
    finite_or(value.unwrap_or(f64::NAN), fallback)
}

#[cfg(test)]
mod cue_tests {
    use super::*;

    #[test]
    fn bpm_from_grid_step() {
        let beat = |t: f64| Beat {
            time: t,
            index: 0,
            strength: 0.8,
            confidence: 0.9,
            impact: 0.8,
            low: 0.5,
            body: 0.5,
            snap: 0.5,
            combo: String::new(),
            downbeat: false,
            phrase: false,
            primary: true,
            camera: true,
            pulse: true,
            dj: false,
            grid: false,
            kick_only: false,
            mass: 0.0,
            sharpness: 0.0,
            step: 0.5,
        };
        let beats: Vec<Beat> = (0..64).map(|i| beat(i as f64 * 0.5)).collect();
        let input = CueProfileInput {
            track: TrackMeta::default(),
            grid_step: 0.5,
            beats,
            grid_beats: None,
            duration: 32.0,
            candidates: Vec::new(),
            musical_profile: None,
            audio_metrics: None,
        };
        let profile = build_cue_profile(&input);
        assert_eq!(profile.bpm, 120.0);
        assert!(!profile.bars.is_empty());
    }
}
