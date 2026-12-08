//! Disk persistence for the shell.
//!
//! The Electron original kept settings, listening stats and the window
//! geometry in `localStorage`; the native rewrite mirrors them as one JSON
//! document in the per-user config directory (`settings.json`, next to the
//! NetEase cookie file). Reads tolerate a missing or corrupt file (defaults
//! win); writes are atomic (`settings.json.tmp` + rename) so a crash never
//! truncates the file, and they are debounced by the caller so a slider drag
//! does not fsync once per frame.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::FxSettings;

/// Schema version of `settings.json`. Incremented when fields are renamed or
/// change meaning; unknown/old versions fall back to defaults on load.
pub const VERSION: u32 = 1;

/// Everything the shell remembers between runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PersistedState {
    pub version: u32,
    pub volume: f32,
    pub selected_preset: u32,
    pub lyric_timing_offset: f32,
    pub immersive: bool,
    pub desktop_lyrics: bool,
    /// Cuefield automix toggle.
    pub cuefield: bool,
    /// The visual guide was completed or skipped once.
    pub guide_seen: bool,
    /// FX console scene knobs.
    pub fx: FxSettings,
    /// Local calendar day (`YYYY-MM-DD`) the listening stats belong to.
    pub listen_today: String,
    /// Seconds listened on `listen_today`.
    pub listen_secs: u32,
    /// Songs started on `listen_today`.
    pub listen_count: u32,
    pub listen_last_artist: Option<String>,
    /// Client-area geometry of the main window.
    pub window: Option<WindowRect>,
    /// Last session's queue and playback position, restored on launch so the
    /// player continues where the user left it (original resume snapshot).
    pub queue: Vec<mr_providers::Track>,
    pub active: usize,
    /// Position of the active track in seconds at the last flush.
    pub position: f64,
    /// Play mode: 0 loop, 1 shuffle, 2 single.
    pub play_mode: u8,
    /// NetEase song ids under红心 (persisted so the heart survives restarts;
    /// each toggle is also pushed to `/api/song/like`).
    #[serde(default)]
    pub liked_ids: Vec<String>,
    /// `mineradio-playback-quality-v1`: per-provider quality keys in Source
    /// order (NE, QQ, KG, QS).
    #[serde(default = "default_quality_prefs")]
    pub quality_prefs: Vec<String>,
    /// `mineradio-audio-fade-v1`: fade-in / fade-out seconds.
    pub fade_in_secs: f32,
    pub fade_out_secs: f32,
    /// `mineradio-playlist-panel-pinned-v1`.
    pub playlist_pinned: bool,
    /// `mineradio-fx-fab-auto-hide`.
    pub fx_fab_auto_hide: bool,
    /// `mineradio-user-capsule-auto-hide-v1`.
    pub capsule_auto_hide: bool,
    /// `mineradio-account-provider-order-v1`: display order of the login
    /// node graph's provider rows (indices into the 4 providers).
    #[serde(default = "default_provider_order")]
    pub provider_order: Vec<u8>,
    /// RustRadio settings (independent of the MR compat layer).
    #[serde(default = "default_true")]
    pub restore_last: bool,
    #[serde(default = "default_true")]
    pub close_to_tray: bool,
    #[serde(default = "default_true")]
    pub pointer_auto_hide: bool,
    /// Browser login backend: 0 followed system, 1 embedded, 2 custom path.
    #[serde(default)]
    pub browser_mode: u8,
    #[serde(default)]
    pub browser_path: String,
    /// The user asked not to be prompted about the embedded Chromium again.
    #[serde(default)]
    pub browser_download_declined: bool,
}

fn default_true() -> bool {
    true
}

fn default_provider_order() -> Vec<u8> {
    vec![0, 1, 2, 3]
}

fn default_quality_prefs() -> Vec<String> {
    vec![
        "hires".to_string(),
        "lossless".to_string(),
        "lossless".to_string(),
        "standard".to_string(),
    ]
}

impl Default for PersistedState {
    fn default() -> Self {
        Self {
            version: VERSION,
            volume: 0.72,
            selected_preset: 0,
            lyric_timing_offset: 0.0,
            immersive: false,
            desktop_lyrics: false,
            cuefield: false,
            guide_seen: false,
            fx: FxSettings::default(),
            listen_today: String::new(),
            listen_secs: 0,
            listen_count: 0,
            listen_last_artist: None,
            window: None,
            queue: Vec::new(),
            active: 0,
            position: 0.0,
            play_mode: 0,
            liked_ids: Vec::new(),
            quality_prefs: default_quality_prefs(),
            fade_in_secs: 0.45,
            fade_out_secs: 0.40,
            playlist_pinned: false,
            fx_fab_auto_hide: false,
            capsule_auto_hide: false,
            provider_order: default_provider_order(),
            restore_last: true,
            close_to_tray: true,
            pointer_auto_hide: true,
            browser_mode: 0,
            browser_path: String::new(),
            browser_download_declined: false,
        }
    }
}

/// Client-area rectangle of the main window, in logical points.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WindowRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// Per-user config directory (`%APPDATA%/RustRadio`, macOS Application
/// Support, or `$XDG_CONFIG_HOME/RustRadio`). Mirrors the resolver in
/// `mr-providers` so cookies and settings share one folder.
pub fn config_dir() -> Option<PathBuf> {
    if cfg!(windows) {
        std::env::var("APPDATA")
            .ok()
            .map(|p| PathBuf::from(p).join("RustRadio"))
    } else if cfg!(target_os = "macos") {
        std::env::var("HOME")
            .ok()
            .map(|p| PathBuf::from(p).join("Library/Application Support/RustRadio"))
    } else {
        let base = std::env::var("XDG_CONFIG_HOME")
            .ok()
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var("HOME")
                    .ok()
                    .map(|p| PathBuf::from(p).join(".config"))
            })?;
        Some(base.join("RustRadio"))
    }
}

fn settings_path() -> Option<PathBuf> {
    config_dir().map(|dir| dir.join("settings.json"))
}

/// Today's local calendar day (`YYYY-MM-DD`).
pub fn today() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

/// Loads the persisted state. Missing file -> defaults; unreadable or
/// malformed file -> defaults with a warning (never blocks startup).
pub fn load() -> PersistedState {
    let Some(path) = settings_path() else {
        return PersistedState::default();
    };
    match std::fs::read_to_string(&path) {
        Ok(text) => match serde_json::from_str::<PersistedState>(&text) {
            Ok(mut state) => {
                // Older / newer schema: keep every field that parsed (the
                // stores are individually versioned in the original), only
                // stamp the current version.
                if state.version != VERSION {
                    tracing::warn!(
                        from = state.version,
                        to = VERSION,
                        "settings schema differs; keeping parsed fields"
                    );
                    state.version = VERSION;
                }
                tracing::info!(path = %path.display(), "settings loaded");
                state
            }
            Err(err) => {
                tracing::warn!(?err, path = %path.display(), "settings parse failed; using defaults");
                PersistedState::default()
            }
        },
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => PersistedState::default(),
        Err(err) => {
            tracing::warn!(?err, path = %path.display(), "settings read failed; using defaults");
            PersistedState::default()
        }
    }
}

/// Atomically writes `state` to `settings.json`.
pub fn save(state: &PersistedState) {
    let Some(path) = settings_path() else {
        return;
    };
    let Some(dir) = path.parent() else {
        return;
    };
    if let Err(err) = std::fs::create_dir_all(dir) {
        tracing::warn!(?err, path = %dir.display(), "settings dir create failed");
        return;
    }
    let tmp = path.with_extension("json.tmp");
    let encoded = match serde_json::to_vec_pretty(state) {
        Ok(bytes) => bytes,
        Err(err) => {
            tracing::warn!(?err, "settings encode failed");
            return;
        }
    };
    if let Err(err) = std::fs::write(&tmp, &encoded) {
        tracing::warn!(?err, path = %tmp.display(), "settings write failed");
        return;
    }
    if let Err(err) = std::fs::rename(&tmp, &path) {
        tracing::warn!(?err, path = %path.display(), "settings rename failed");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_roundtrip() {
        let state = PersistedState::default();
        let text = serde_json::to_string(&state).unwrap();
        let mut back: PersistedState = serde_json::from_str(&text).unwrap();
        back.version = VERSION;
        assert_eq!(back.volume, state.volume);
    }

    #[test]
    fn missing_fields_default() {
        let back: PersistedState = serde_json::from_str("{\"volume\":0.5}").unwrap();
        assert_eq!(back.volume, 0.5);
        assert_eq!(back.selected_preset, 0);
        // Missing fields fall back to the Default impl (current schema).
        assert_eq!(back.version, VERSION);
    }

    #[test]
    fn today_is_iso_date() {
        let day = today();
        assert_eq!(day.len(), 10);
        assert_eq!(day.as_bytes()[4], b'-');
    }
}
