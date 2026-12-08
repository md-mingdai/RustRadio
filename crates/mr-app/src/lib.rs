use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use egui::{Align2, Color32, FontId, Pos2, Rect, Sense, Stroke};
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use lofty::file::TaggedFileExt;
use lofty::probe::Probe;
use lofty::tag::Accessor;
use mr_scene::camera::OrbitCamera;
use mr_audio::beat_tracker::{SonicCameraSample, SonicFrame, SonicMonitor};
use mr_audio::beatmap::{BeatEvent as MapBeat, BeatMap};
use mr_scene::beat_camera::BeatInput;
use mr_scene::{AudioLevels, CoverPixels, SceneCallback, SceneFrame, SceneMode};

mod anim;
mod cuefield;
mod lyrics;
pub mod persist;
pub mod shelf;
mod splash;
mod ui;
mod update;
pub use ui::{FxSettings, UiState};
use lyrics::Lyrics;

/// Small helper for the CI smoke example (counts parsed LRC lines).
pub fn parse_lrc_public(text: &str) -> usize {
    lyrics::parse_lrc(text).lines.len()
}

/// UI/state root shared by the windowed app and the headless screenshot tool.
pub struct AppCore {
    start_time: Option<f64>,
    main_start: Option<f64>,
    entered: bool,
    forced_main: bool,
    cover: Option<Arc<CoverPixels>>,
    camera: OrbitCamera,
    // Orbit camera, port of the original user-orbit + cinema-offset rig:
    // `user_*` are the drag targets, `orbit_*` are the smoothed camera values
    // (per-frame lerp 0.10 / 0.07), and the drag inertia keeps the orbit
    // spinning after release with a 0.90^(dt*60) decay.
    user_theta: f32,
    user_phi: f32,
    user_radius: f32,
    orbit_theta: f32,
    orbit_phi: f32,
    orbit_radius: f32,
    /// Particle-cloud spin velocity (rad/s), port of `particleSpin`
    /// (inertia decay 0.90^(dt*60), dead zone 0.01, clamp ±6.2).
    drag_vx: f32,
    drag_vy: f32,
    /// Accumulated drag spin target (original `gestureRotation`); the visible
    /// rotation lerps toward it at 0.055/frame (original `particles.rotation`).
    spin_target: (f32, f32),
    particle_rot: (f32, f32),
    /// A drag is in progress (suppresses idle cinema drift like the original).
    orbit_rotating: bool,
    /// Double-click recenter animation toward the baseline.
    orbit_recentering: bool,
    recenter_started: f64,
    /// Original `orbit.centerLocked`: set by double-click recenter, cleared by
    /// the next drag. While locked, the particle spin target is forced to 0.
    center_locked: bool,
    /// Accumulated cinema clock (original `cinemaT`).
    cinema_t: f32,
    baseline_theta: f32,
    baseline_phi: f32,
    baseline_radius: f32,
    audio: Option<mr_audio::AudioEngine>,
    lyrics: Option<Lyrics>,
    /// Revision counter bumping whenever the lyric sheet changes (the 3D
    /// stage rebuilds its textures only when this changes).
    lyric_rev: u64,
    /// Pre-built stage rows shared with the scene each frame.
    lyric_rows: Arc<Vec<mr_scene::LyricRow>>,
    /// Raw LRC of the current track (cuefield lyric-link evidence).
    current_lrc: String,
    /// Bytes of the current track, kept for cuefield offline analysis.
    current_bytes: Option<Arc<Vec<u8>>>,
    /// Wall-clock second the next queue entry's audio was requested for
    /// prefetch (original `scheduleCuefieldAutoMixPrepare`, 4.2 s after the
    /// switch); `None` when nothing is scheduled.
    prefetch_at: Option<f64>,
    /// The prefetched next track, waiting for the planner to consume it.
    prefetched: Option<mr_providers::Track>,
    /// Cuefield automix runtime (background planning + timeline execution).
    cuefield: cuefield::CuefieldRuntime,
    /// The queue mirrors `provider_tracks` (daily mix), so an active-index
    /// change should ask the provider to play that track.
    queue_from_provider: bool,
    /// Provider tracks for every queue row (daily mix, playlist or restored
    /// session), so next/prev can resolve any row.
    queue_provider: Vec<mr_providers::Track>,
    /// Provider tracks of the playlist opened in the shelf detail panel.
    shelf_tracks_provider: Vec<mr_providers::Track>,
    /// Glass surfaces collected by the last shell pass; the next frame hands
    /// them to the scene callback (which paints before the UI).
    glass_panels: Vec<mr_scene::GlassPanel>,
    /// Seconds to seek to once the next loaded track decodes (session restore).
    resume_at: Option<f64>,
    /// Restore in flight: the first audio load should not auto-play.
    restoring: bool,
    /// Provider id of the track the last `play` request targeted. Audio
    /// events for any other id are stale (a rapid double switch) and get
    /// dropped instead of clobbering the newer track.
    pending_track: Option<String>,
    /// Cover URLs already requested from the provider (dedupe; the UI asks
    /// again every frame for every visible card).
    cover_requested: std::collections::HashSet<String>,
    /// The engine was paused by a progress-bar drag and should resume on
    /// release (original `progressDragState.resumeAfterSeek`).
    seek_resume: bool,
    /// The shell auto-hid the cursor (2.5s idle); the scene must drop the
    /// pointer dent while it is hidden.
    pointer_hidden: bool,
    /// The end-of-track advance already fired for the current track.
    end_handled: bool,
    /// Wall clock at which the first-run visual guide may auto-open.
    guide_auto_at: Option<f64>,
    /// Tracks behind the search overlay (kept apart from the queue so a
    /// background daily refresh cannot desync the rows).
    search_provider_tracks: Vec<mr_providers::Track>,
    provider: Option<mr_providers::ProviderHandle>,
    provider_tracks: Vec<mr_providers::Track>,
    current_provider: Option<mr_providers::Track>,
    cover_rev: u64,
    local_paths: Vec<Option<PathBuf>>,
    last_active: usize,
    beat_cam: mr_scene::BeatCamera,
    /// Live sonic monitor (realtime beat detection).
    sonic: SonicMonitor,
    sonic_rate: f64,
    /// Offline beat map for the current track + its scheduling cursors.
    beat_map: Option<BeatMap>,
    beat_map_for: Option<String>,
    beat_map_rx: std::sync::mpsc::Receiver<(String, BeatMap)>,
    beat_map_tx: std::sync::mpsc::Sender<(String, BeatMap)>,
    beat_cam_cursor: usize,
    beat_pulse_cursor: usize,
    scheduled_pulse: f32,
    beat_track_scale: f32,
    beat_live_cycle: u32,
    sonic_low_avg: f32,
    sonic_energy_avg: f32,
    enter_time: Option<f64>,
    cover_changed_at: Option<f64>,
    preset_burst: f32,
    listen_frame_secs: f32,
    /// Seconds of the *current* track listened (session eligibility).
    listen_track_secs: f64,
    /// Playhead of the current track when the last frame sampled it.
    listen_track_progress: f64,
    last_frame_dt: f32,
    last_preset: u32,
    pub(crate) desktop_lyrics: Arc<AtomicBool>,
    hotkeys: Option<GlobalHotKeyManager>,
    hotkey_ids: HotkeyIds,
    /// In-flight background update check; polled once per frame.
    update_rx: Option<std::sync::mpsc::Receiver<Option<String>>>,
    /// The in-flight check was requested by the user (shows status toasts).
    update_check_manual: bool,
    /// Latest release version when it is newer than this build.
    update_latest: Option<String>,
    /// "发现新版本" notice held back while the splash is still on screen.
    update_pending_toast: Option<String>,
    /// Last settings snapshot known to be on disk; `maybe_persist` skips the
    /// write when the fresh snapshot compares equal.
    persisted: persist::PersistedState,
    /// Wall clock of the last settings flush (debounce).
    last_persist_at: f64,
    /// Latest main-window client rect, fed by the eframe shell each frame.
    window_rect: Option<persist::WindowRect>,
    /// Image bytes waiting in the cover-crop modal.
    pending_cover: Option<Vec<u8>>,
    /// egui context captured when the crop modal opened (for `apply_cover`).
    pending_ctx: Option<egui::Context>,
    pub ui: UiState,
}

impl Default for AppCore {
    fn default() -> Self {
        Self::new()
    }
}

impl AppCore {
    pub fn new() -> Self {
        let hotkeys = install_hotkeys();
        // Restore the previous session from `settings.json` (volume, preset,
        // lyric offset, display modes, listening stats, window rect).
        let (beat_map_tx, beat_map_rx) = std::sync::mpsc::channel();
        let saved = persist::load();
        let mut ui = UiState::new();
        ui.volume = saved.volume.clamp(0.0, 1.0);
        ui.selected_preset = saved.selected_preset.min(12);
        ui.lyric_timing_offset = saved.lyric_timing_offset.clamp(-10.0, 10.0);
        ui.immersive = saved.immersive;
        ui.desktop_lyrics = saved.desktop_lyrics;
        ui.cuefield = saved.cuefield;
        ui.guide_seen = saved.guide_seen;
        ui.fx = saved.fx.clone();
        ui.play_mode = saved.play_mode.min(2);
        if saved.quality_prefs.len() == 4 {
            // Keys are &'static str in the UI state, so map the stored
            // strings back onto the known vocabulary.
            const KNOWN: [&str; 5] = ["jymaster", "hires", "lossless", "exhigh", "standard"];
            for (i, q) in saved.quality_prefs.iter().enumerate() {
                if let Some(k) = KNOWN.iter().find(|k| **k == q.as_str()) {
                    ui.quality_prefs[i] = k;
                }
            }
        }
        ui.fade_in_secs = saved.fade_in_secs.clamp(0.0, 3.0);
        ui.fade_out_secs = saved.fade_out_secs.clamp(0.0, 3.0);
        ui.playlist_pinned = saved.playlist_pinned;
        ui.fx_fab_auto_hide = saved.fx_fab_auto_hide;
        ui.capsule_auto_hide = saved.capsule_auto_hide;
        if saved.listen_today == persist::today() {
            ui.listen_today_secs = saved.listen_secs;
            ui.listen_today_count = saved.listen_count;
            ui.listen_last_artist = saved.listen_last_artist.clone();
        }
        // A stored NetEase cookie means the user is still signed in across
        // restarts (the provider loads it lazily when it needs it).
        ui.login_ok = mr_providers::has_stored_cookie();
        // Restore every platform's session badge from its cookie file.
        ui.liked_ids = saved.liked_ids.iter().cloned().collect();
        ui.liked = ui
            .active_track_id
            .as_ref()
            .map(|id| ui.liked_ids.contains(id))
            .unwrap_or(false);
        ui.login_connected_providers = mr_providers::stored_logins();
        ui.login_connected = ui.login_connected_providers.iter().any(|v| *v);
        // RustRadio settings (restore behaviour + browser backend).
        ui.restore_last = saved.restore_last;
        ui.close_to_tray = saved.close_to_tray;
        ui.pointer_auto_hide = saved.pointer_auto_hide;
        ui.browser_mode = saved.browser_mode.min(2);
        ui.browser_path_saved = saved.browser_path.clone();
        ui.browser_path_input = saved.browser_path.clone();
        // `mineradio-account-provider-order-v1`: restore a valid permutation
        // of the four provider rows, falling back to the default order.
        if saved.provider_order.len() == 4 {
            let mut seen = [false; 4];
            let mut ok = true;
            for &v in &saved.provider_order {
                let v = v as usize;
                if v >= 4 || seen[v] {
                    ok = false;
                    break;
                }
                seen[v] = true;
            }
            if ok {
                for (slot, &v) in saved.provider_order.iter().enumerate() {
                    ui.login_order[slot] = v as usize;
                }
            }
        }
        // Restore the previous session's queue so the next/prev and the
        // panels work immediately; playback resumes (paused, at the saved
        // position) once the shell enters the main stage.
        let mut queue_provider = if ui.restore_last { saved.queue.clone() } else { Vec::new() };
        let mut ui = ui;
        if !queue_provider.is_empty() {
            ui.queue = queue_provider
                .iter()
                .map(|t| ui::DemoTrack {
                    title: t.title.clone(),
                    artist: if t.artist.is_empty() {
                        "网易云音乐".to_string()
                    } else {
                        t.artist.clone()
                    },
                    album: t.album.clone(),
                    duration: t.duration_secs.max(1),
                    hue: (t.id.bytes().fold(0u32, |a, b| {
                        a.wrapping_mul(31).wrapping_add(b as u32)
                    }) % 360) as f32
                        / 360.0,
                    source: t.source.tag(),
                    cover_url: t.cover_url.clone(),
                })
                .collect();
            ui.active = saved.active.min(queue_provider.len() - 1);
        }
        let restored_position = saved.position;
        let has_restored = !queue_provider.is_empty();
        Self {
            start_time: None,
            main_start: None,
            entered: false,
            forced_main: false,
            cover: Some(Arc::new(mr_scene::cover::demo_cover(512))),
            camera: OrbitCamera::default(),
            user_theta: 0.0,
            user_phi: 0.08,
            user_radius: 6.6,
            orbit_theta: 0.0,
            orbit_phi: 0.08,
            orbit_radius: 6.6,
            drag_vx: 0.0,
            drag_vy: 0.0,
            spin_target: (0.0, 0.0),
            particle_rot: (0.0, 0.0),
            orbit_rotating: false,
            orbit_recentering: false,
            recenter_started: 0.0,
            center_locked: false,
            cinema_t: 0.0,
            baseline_theta: 0.0,
            baseline_phi: 0.08,
            baseline_radius: 6.6,
            audio: mr_audio::AudioEngine::new().ok(),
            lyrics: None,
            lyric_rev: 0,
            lyric_rows: Arc::new(Vec::new()),
            current_lrc: String::new(),
            current_bytes: None,
            prefetch_at: None,
            prefetched: None,
            cuefield: cuefield::CuefieldRuntime::default(),
            queue_from_provider: has_restored,
            queue_provider: std::mem::take(&mut queue_provider),
            shelf_tracks_provider: Vec::new(),
            glass_panels: Vec::new(),
            resume_at: if has_restored {
                Some(restored_position)
            } else {
                None
            },
            restoring: has_restored,
            pending_track: None,
            cover_requested: std::collections::HashSet::new(),
            seek_resume: false,
            pointer_hidden: false,
            end_handled: false,
            guide_auto_at: None,
            search_provider_tracks: Vec::new(),
            provider: Some(mr_providers::ProviderHandle::spawn(None)),
            provider_tracks: Vec::new(),
            current_provider: None,
            cover_rev: 1,
            local_paths: vec![None; 5],
            // Seeded to the restored row so the splash does not immediately
            // resolve a provider play before the main stage opens.
            last_active: ui.active,
            beat_cam: mr_scene::BeatCamera::default(),
            sonic: mr_audio::beat_tracker::SonicMonitor::new(48_000),
            sonic_rate: 48_000.0,
            beat_map: None,
            beat_map_for: None,
            beat_map_rx,
            beat_map_tx,
            beat_cam_cursor: 0,
            beat_pulse_cursor: 0,
            scheduled_pulse: 0.0,
            beat_track_scale: 1.0,
            beat_live_cycle: 0,
            sonic_low_avg: 0.0,
            sonic_energy_avg: 0.0,
            enter_time: None,
            cover_changed_at: None,
            preset_burst: 0.0,
            listen_frame_secs: 0.0,
            listen_track_secs: 0.0,
            listen_track_progress: 0.0,
            last_frame_dt: 0.0,
            last_preset: 0,
            desktop_lyrics: Arc::new(AtomicBool::new(false)),
            hotkeys: hotkeys.0,
            hotkey_ids: hotkeys.1,
            update_rx: None,
            update_check_manual: false,
            update_latest: None,
            update_pending_toast: None,
            persisted: saved,
            last_persist_at: 0.0,
            window_rect: None,
            pending_cover: None,
            pending_ctx: None,
            ui,
        }
    }

    /// Quality key for a track's provider (`mineradio-playback-quality-v1`
    /// defaults: NE hires / QQ lossless / KG lossless / QS standard).
    fn quality_for(&self, track: &mr_providers::Track) -> &'static str {
        match track.source {
            mr_providers::Source::Qq => self.ui.quality_prefs[1],
            mr_providers::Source::Kugou => self.ui.quality_prefs[2],
            mr_providers::Source::Qishui => self.ui.quality_prefs[3],
            mr_providers::Source::Netease => self.ui.quality_prefs[0],
        }
    }

    /// Points the player-bar cover at the current track: the provider's
    /// embedded cover when it arrived, else the disk-cached URL art, else the
    /// demo placeholder.
    fn refresh_cover_for_current(&mut self, ctx: &egui::Context) {
        let url = self
            .queue_provider
            .get(self.ui.active)
            .and_then(|t| t.cover_url.clone());
        let Some(url) = url else {
            return;
        };
        // `apply_cover` paints both the bar thumb and the particle scene; use
        // it so a restored track shows its real art everywhere.
        if let Some(bytes) = mr_providers::cached_cover(&url) {
            self.apply_cover(ctx, &bytes);
        }
    }

    /// Loads any cover already present in the disk cache for the current
    /// queue (startup path; no network).
    pub fn preload_cached_covers(&mut self, ctx: &egui::Context) {
        let urls: Vec<String> = self
            .ui
            .queue
            .iter()
            .filter_map(|t| t.cover_url.clone())
            .collect();
        for url in urls {
            if self.ui.covers.contains_key(&url) {
                continue;
            }
            let Some(bytes) = mr_providers::cached_cover(&url) else {
                continue;
            };
            if let Ok(img) = image::load_from_memory(&bytes) {
                let rgba = img.to_rgba8();
                let size = [rgba.width() as usize, rgba.height() as usize];
                let color = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
                let tex = ctx.load_texture("mineradio-cover", color, egui::TextureOptions::LINEAR);
                self.ui.covers.insert(url.clone(), tex.clone());
                self.ui.shelf.covers.insert(url.clone(), tex);
                if let Ok(thumb) = image::load_from_memory(&bytes) {
                    let thumb = thumb.thumbnail(128, 128).to_rgba8();
                    self.ui.shelf.cover_pixels.insert(
                        url.clone(),
                        (thumb.width(), thumb.height(), thumb.into_raw()),
                    );
                }
                self.cover_requested.insert(url);
            }
        }
    }

    /// Seeds the deterministic demo queue (headless screenshots only).
    pub fn seed_demo_queue(&mut self) {
        self.ui.queue = ui::demo_tracks();
        self.ui.active = self.ui.active.min(self.ui.queue.len().saturating_sub(1));
        self.last_active = self.ui.active;
    }

    /// Used by the headless screenshot tool to skip the splash.
    pub fn force_main(&mut self) {
        self.forced_main = true;
        self.entered = true;
    }

    /// Snapshot of everything persisted to `settings.json`.
    fn persist_snapshot(&self) -> persist::PersistedState {
        persist::PersistedState {
            version: persist::VERSION,
            volume: self.ui.volume,
            selected_preset: self.ui.selected_preset,
            lyric_timing_offset: self.ui.lyric_timing_offset,
            immersive: self.ui.immersive,
            desktop_lyrics: self.ui.desktop_lyrics,
            cuefield: self.ui.cuefield,
            guide_seen: self.ui.guide_seen,
            fx: self.ui.fx.clone(),
            listen_today: persist::today(),
            listen_secs: self.ui.listen_today_secs,
            listen_count: self.ui.listen_today_count,
            listen_last_artist: self.ui.listen_last_artist.clone(),
            window: self.window_rect.or(self.persisted.window),
            queue: self.queue_provider.clone(),
            active: self.ui.active,
            position: self
                .audio
                .as_ref()
                .filter(|e| e.has_track())
                .map(|e| e.position())
                .unwrap_or(self.persisted.position),
            play_mode: self.ui.play_mode,
            liked_ids: self.ui.liked_ids.iter().cloned().collect(),
            quality_prefs: self
                .ui
                .quality_prefs
                .iter()
                .map(|q| q.to_string())
                .collect(),
            fade_in_secs: self.ui.fade_in_secs,
            fade_out_secs: self.ui.fade_out_secs,
            playlist_pinned: self.ui.playlist_pinned,
            fx_fab_auto_hide: self.ui.fx_fab_auto_hide,
            capsule_auto_hide: self.ui.capsule_auto_hide,
            provider_order: self.ui.login_order.iter().map(|&v| v as u8).collect(),
            restore_last: self.ui.restore_last,
            close_to_tray: self.ui.close_to_tray,
            pointer_auto_hide: self.ui.pointer_auto_hide,
            browser_mode: self.ui.browser_mode,
            browser_path: if self.ui.browser_path_saved.is_empty() {
                self.persisted.browser_path.clone()
            } else {
                self.ui.browser_path_saved.clone()
            },
            browser_download_declined: self.persisted.browser_download_declined
                || self.ui.browser_prompt_never,
        }
    }

    /// Debounced settings flush: writes at most once every 2 seconds, and
    /// only when something actually changed. The eframe shell calls this once
    /// per frame; the headless screenshot tool never does.
    pub fn maybe_persist(&mut self, now: f64) {
        if now - self.last_persist_at < 2.0 {
            return;
        }
        self.last_persist_at = now;
        let snapshot = self.persist_snapshot();
        if snapshot != self.persisted {
            persist::save(&snapshot);
            self.persisted = snapshot;
        }
    }

    /// Immediate flush (exit and tray-quit paths).
    pub fn persist_now(&mut self) {
        let snapshot = self.persist_snapshot();
        persist::save(&snapshot);
        self.persisted = snapshot;
    }

    /// One-shot startup refresh: fetch the account profile when a cookie is
    /// stored and pull the daily recommendations so the home cards and the
    /// queue start out with real data (and the network path is exercised
    /// immediately).
    pub fn startup_refresh(&mut self) {
        let Some(p) = &self.provider else {
            return;
        };
        if self.ui.login_ok {
            p.account();
        }
        p.accounts();
        self.ui.daily_loading = true;
        self.ui.daily_quiet = true;
        p.daily();
    }

    /// Records the main-window client rect for persistence.
    pub fn note_window_rect(&mut self, rect: persist::WindowRect) {
        self.window_rect = Some(rect);
    }

    /// Replaces the lyric sheet, bumps the 3D-stage revision and rebuilds the
    /// cached stage rows for the next frame.
    fn set_lyrics(&mut self, lyrics: Option<Lyrics>) {
        self.lyrics = lyrics;
        self.lyric_rev = self.lyric_rev.wrapping_add(1);
        self.lyric_rows = Arc::new(self.build_lyric_rows());
    }

    fn build_lyric_rows(&self) -> Vec<mr_scene::LyricRow> {
        let Some(l) = self.lyrics.as_ref() else {
            return Vec::new();
        };
        let mut rows = Vec::with_capacity(l.lines.len());
        for (i, line) in l.lines.iter().enumerate() {
            let end = l
                .lines
                .get(i + 1)
                .map(|next| next.time)
                .unwrap_or(line.time + 4.0);
            rows.push(mr_scene::LyricRow {
                text: line.text.clone(),
                translation: line.translation.clone(),
                start: line.time,
                end,
                words: Vec::new(),
            });
        }
        rows
    }

    /// Spawns the offline cinematic analysis for one track (decode + the
    /// 4-band / music-tempo map or the DJ map). The result comes back through
    /// `beat_map_rx` and is installed only when its track is still active.
    fn spawn_beat_analysis(&mut self, track: &mr_providers::Track) {
        let Some(bytes) = self.current_bytes.clone() else {
            return;
        };
        if self.beat_map_for.as_deref() == Some(track.id.as_str()) && self.beat_map.is_some() {
            return;
        }
        self.beat_map = None;
        self.beat_map_for = None;
        self.beat_cam_cursor = 0;
        self.beat_pulse_cursor = 0;
        self.scheduled_pulse = 0.0;
        let tx = self.beat_map_tx.clone();
        let key = track.id.clone();
        let title = track.title.clone();
        let artist = track.artist.clone();
        // DJ maps are used when the cuefield DJ analyzer is active; the
        // shared UiState carries no DJ flag yet, so the MR profile is default.
        let dj = false;
        std::thread::Builder::new()
            .name("mr-beat-analysis".to_string())
            .spawn(move || {
                let Ok((samples, rate)) = mr_audio::decode_bytes((*bytes).clone()) else {
                    return;
                };
                let frames = samples.len() / 2;
                if frames == 0 {
                    return;
                }
                let mut mono = Vec::with_capacity(frames);
                for i in 0..frames {
                    mono.push((samples[2 * i] + samples[2 * i + 1]) * 0.5);
                }
                let map = if dj {
                    mr_audio::dj_map::analyze_dj(&mono, rate)
                } else {
                    let profile = mr_audio::beatmap::AnalysisProfile::detect(&title, &artist);
                    mr_audio::beatmap::analyze(&mono, rate, profile)
                };
                let _ = tx.send((key, map));
            })
            .ok();
    }

    /// Installs a freshly analysed map and seeds the cinema profile scale
    /// from its density/impact statistics (`applyCinemaProfileFromBeatMap`).
    fn install_beat_map(&mut self, key: String, map: BeatMap) {
        let n = map.camera_beats.len();
        let duration = map.duration.max(1.0);
        let density = n as f64 / duration.max(20.0);
        let mut impact_sum = 0.0;
        let mut low_sum = 0.0;
        let mut primary = 0usize;
        for b in &map.camera_beats {
            impact_sum += b.impact;
            low_sum += b.low;
            if b.primary() {
                primary += 1;
            }
        }
        let count = n.max(1) as f64;
        let avg_impact = impact_sum / count;
        let avg_low = low_sum / count;
        let primary_ratio = primary as f64 / count;
        let target = 0.44
            + ((avg_impact - 0.20) / 0.55).clamp(0.0, 1.0) * 0.38
            + ((avg_low - 0.24) / 0.48).clamp(0.0, 1.0) * 0.18
            + ((density - 0.45) / 1.65).clamp(0.0, 1.0) * 0.20
            + primary_ratio.clamp(0.0, 1.0) * 0.08;
        let target = target.clamp(0.28, 1.12) as f32;
        let k = if target < self.beat_track_scale { 0.55 } else { 0.22 };
        self.beat_track_scale += (target - self.beat_track_scale) * k;
        self.beat_map = Some(map);
        self.beat_map_for = Some(key);
        self.beat_cam_cursor = 0;
        self.beat_pulse_cursor = 0;
        self.scheduled_pulse = 0.0;
        self.beat_live_cycle = 0;
    }

    /// `triggerScheduledBeat` pulse for one map event.
    fn map_pulse(&self, b: &MapBeat) -> f32 {
        let strength = b.strength.clamp(0.0, 1.0) as f32;
        let impact = b.impact.clamp(0.0, 1.0) as f32;
        if impact < 0.18 && strength < 0.52 {
            return 0.0;
        }
        let body = b.body.clamp(0.0, 1.0) as f32;
        let combo_lift = match b.combo_idx {
            1 => 0.08,
            3 => 0.04,
            _ => 0.0,
        };
        let dyn_scale = self.beat_cam.camera_dynamics_scale(0.88 + impact * 0.16);
        if b.dj() {
            let pulse = (0.12 + strength * 0.50 + impact * 0.28 + combo_lift * 0.70)
                * dyn_scale.clamp(0.78, 1.18);
            pulse.min(0.92)
        } else {
            let pulse = (0.14 + strength * 0.46 + impact * 0.18 + body * 0.08 + combo_lift)
                * dyn_scale;
            pulse.min(0.78)
        }
    }

    /// `tickBeatMap`: schedules map beats inside the 75 ms lookahead and fires
    /// pulse events at the audio clock; the realtime detector keeps priority
    /// unless the music-tempo grid is locked.
    fn tick_beat_map(
        &mut self,
        now: f64,
        dt: f32,
        sample: &SonicCameraSample,
        frame: &SonicFrame,
    ) {
        let dts = (dt as f64).clamp(1.0 / 240.0, 0.1);
        self.scheduled_pulse *= 0.32f64.powf(dts) as f32;
        let lookahead = 0.075;
        let grid_locked = self
            .beat_map
            .as_ref()
            .map(|m| m.tempo_source == "music-tempo" && m.camera_beats.len() >= 4)
            .unwrap_or(false);
        let fresh_window = (self.sonic.tempo_gap().max(0.40) * 1.18).max(0.50);
        let realtime_lock = now - self.sonic.last_hit_at() < fresh_window;
        let map_wins = grid_locked || !realtime_lock;
        if let Some(map) = &self.beat_map {
            while self.beat_cam_cursor < map.camera_beats.len() {
                let b = map.camera_beats[self.beat_cam_cursor];
                if b.time > now + lookahead {
                    break;
                }
                if map_wins && b.time > now - 0.25 {
                    let input = beat_input_of(&b);
                    if b.dj() {
                        let _ = self.beat_cam.schedule_dj_map_beat(
                            &input,
                            self.beat_track_scale,
                            self.sonic_low_avg,
                            self.sonic_energy_avg,
                        );
                    } else {
                        let _ = self.beat_cam.schedule_map_beat(&input, self.beat_track_scale);
                    }
                }
                self.beat_cam_cursor += 1;
            }
            while self.beat_pulse_cursor < map.pulse_beats.len()
                && map.pulse_beats[self.beat_pulse_cursor].time <= now
            {
                let b = map.pulse_beats[self.beat_pulse_cursor];
                if map_wins {
                    self.scheduled_pulse = self.scheduled_pulse.max(self.map_pulse(&b));
                }
                self.beat_pulse_cursor += 1;
            }
        }
        // Realtime path: schedule straight from the sonic monitor while the
        // grid is not locked (or no map is available).
        let live_ok = !grid_locked || self.beat_map.is_none();
        if live_ok && frame.triggered {
            let slot = self.beat_live_cycle % 4;
            let mut combo = (slot + 1) as u8;
            if sample.strength > 0.84 && slot != 0 {
                combo = 5;
            }
            let input = BeatInput {
                time: now,
                strength: sample.strength,
                confidence: sample.score,
                impact: sample.score,
                low: sample.low_presence,
                body: frame.body,
                snap: frame.snap,
                mass: sample.low_dominance.min(1.0),
                sharpness: frame.sharpness,
                combo,
                primary: true,
                dj: false,
                step: 0.0,
            };
            if self
                .beat_cam
                .schedule_live_beat(&input, now, self.beat_track_scale, false, false)
            {
                self.beat_live_cycle += 1;
            }
        }
    }

    /// Builds the per-frame 3D stage payload (cheap: rows are shared through
    /// an Arc and textures only rebuild when `rev` changes).
    fn lyric_payload(&self, audio: AudioLevels, time: f32) -> Option<Arc<mr_scene::LyricPayload>> {
        if self.ui.home || self.lyric_rows.is_empty() {
            return None;
        }
        let opacity = self.ui.lyric_stage_mix.value().clamp(0.0, 1.0);
        if opacity <= 0.001 {
            return None;
        }
        let now = self
            .audio
            .as_ref()
            .map(|engine| engine.position() + self.ui.lyric_timing_offset as f64)
            .unwrap_or(self.ui.lyric_timing_offset as f64);
        Some(Arc::new(mr_scene::LyricPayload {
            rows: self.lyric_rows.clone(),
            rev: self.lyric_rev,
            now,
            beat_energy: audio.beat,
            opacity,
            particle_rot: [self.particle_rot.0, self.particle_rot.1],
            time,
            energy: audio.energy,
            beat_cam: [
                self.beat_cam.punch,
                self.beat_cam.radius_kick,
                self.beat_cam.theta_kick,
                self.beat_cam.phi_kick,
                self.beat_cam.roll_kick,
            ],
            downbeat: self.beat_cam.downbeat,
        }))
    }

    /// Parses and installs a lyric sheet (used by the headless screenshot
    /// scenario and available to future import paths).
    pub fn load_lyrics_text(&mut self, lrc: &str) {
        self.set_lyrics(Some(lyrics::parse_lrc(lrc)));
    }

    /// Applies the UI bookkeeping for a track that is now playing.
    fn adopt_track_ui(&mut self, track: &mr_providers::Track, duration: f64) {
        let demo = ui::DemoTrack {
            title: track.title.clone(),
            artist: if track.artist.is_empty() {
                "网易云音乐".to_string()
            } else {
                track.artist.clone()
            },
            album: track.album.clone(),
            duration: duration.max(1.0) as u32,
            hue: (track.id.bytes().fold(0u32, |a, b| {
                a.wrapping_mul(31).wrapping_add(b as u32)
            }) % 360) as f32
                / 360.0,
            source: track.source.tag(),
            cover_url: track.cover_url.clone(),
        };
        self.end_handled = false;
        // The heart targets the provider id now on the bar, seeded from the
        // persisted like set.
        self.ui.active_track_id = Some(track.id.clone());
        self.ui.liked = self.ui.liked_ids.contains(&track.id);
        // The switch transaction is complete: the bar may show the new
        // metadata and the resolution notice can go.
        self.pending_track = None;
        self.ui.track_loading = false;
        self.ui.switch_ghost = None;
        self.ui.clear_op_toast();
        // A new track starts: the previous track's trial notice no longer
        // applies (the Audio event re-arms it when this one is preview-only).
        self.ui.trial_track = None;
        if self.ui.queue.is_empty() {
            self.ui.queue.push(demo);
            self.ui.active = 0;
        } else {
            let idx = self.ui.active.min(self.ui.queue.len() - 1);
            if self.queue_from_provider {
                if let Some(slot) = self.provider_tracks.get_mut(idx) {
                    *slot = track.clone();
                }
            }
            self.ui.queue[idx] = demo;
        }
        self.ui.playing = true;
        self.ui.home = false;
        self.ui.progress = 0.0;
        self.ui.lyrics_active = false;
        self.set_lyrics(None);
        self.ui.listen_today_count += 1;
        // Schedule the Cuefield pre-planning of the next queue entry, 4.2 s
        // after the switch (original `scheduleCuefieldAutoMixPrepare`).
        self.prefetch_at = Some(self.ui.now() + 4.2);
    }

    /// Fires the scheduled prefetch of the next queue entry.
    fn tick_prefetch(&mut self) {
        let Some(at) = self.prefetch_at else {
            return;
        };
        if self.ui.now() < at {
            return;
        }
        self.prefetch_at = None;
        if !self.ui.cuefield || self.ui.queue.len() < 2 || !self.ui.playing {
            return;
        }
        let next = (self.ui.active + 1) % self.ui.queue.len();
        if let Some(track) = self.queue_provider.get(next).cloned() {
            if let Some(p) = &self.provider {
                {
                    let quality = self.quality_for(&track);
                    p.prefetch(track, quality);
                }
            }
        }
    }

    /// Starts the background cuefield planning for a cross-track switch.
    /// Planned-transition entry point. The switch no longer waits for it (the
    /// source is installed immediately), so nothing calls it today; kept for
    /// the optional crossfade path.
    #[allow(dead_code)]
    fn begin_cuefield(
        &mut self,
        track: mr_providers::Track,
        bytes: Vec<u8>,
        cover: Option<Vec<u8>>,
    ) {
        let (Some(from_bytes), Some(from_track)) =
            (self.current_bytes.clone(), self.current_provider.clone())
        else {
            return;
        };
        let incoming_bytes = Arc::new(bytes);
        self.cuefield.incoming = Some(cuefield::IncomingAudio {
            track: track.clone(),
            bytes: incoming_bytes.clone(),
            cover,
        });
        let from_side = cuefield::PlanSide {
            track: from_track,
            bytes: from_bytes,
            lrc: self.current_lrc.clone(),
        };
        let to_side = cuefield::PlanSide {
            track,
            bytes: incoming_bytes,
            lrc: String::new(),
        };
        self.cuefield.rx = Some(cuefield::spawn_plan(from_side, to_side));
        self.ui.op_toast("正在分析混音…");
    }

    /// Polls the planner worker and advances the armed timeline.
    fn poll_cuefield(&mut self, now: f64, ctx: &egui::Context) {
        if let Some(rx) = &self.cuefield.rx {
            match rx.try_recv() {
                Ok(Ok(plan)) => {
                    self.cuefield.rx = None;
                    self.start_cuefield_execution(plan, now, ctx);
                }
                Ok(Err(err)) => {
                    self.cuefield.rx = None;
                    self.ui.clear_op_toast();
                    self.ui.toast(format!("Cuefield 不可用（{err}），直接切换"));
                    self.fallback_direct_load(ctx);
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.cuefield.rx = None;
                    self.ui.clear_op_toast();
                    self.ui.toast("Cuefield 规划线程中断，直接切换");
                    self.fallback_direct_load(ctx);
                }
            }
        }

        if let Some(mut exec) = self.cuefield.executor.take() {
            let Some(engine) = self.audio.as_ref() else {
                self.cuefield.reset();
                return;
            };
            let report = exec.tick(now, &mut cuefield::EngineDeckControl { engine });
            if report.handoff_fired && !self.cuefield.handoff_seen {
                self.cuefield.handoff_seen = true;
                self.on_cuefield_handoff(ctx);
            }
            if report.done {
                self.cuefield.reset();
            } else {
                self.cuefield.executor = Some(exec);
            }
        }
    }

    /// UI/state swap at the moment the promoted deck takes over.
    fn on_cuefield_handoff(&mut self, ctx: &egui::Context) {
        let Some(incoming) = self.cuefield.incoming.take() else {
            return;
        };
        let duration = self
            .audio
            .as_ref()
            .map(|engine| engine.duration())
            .unwrap_or(0.0);
        self.adopt_track_ui(&incoming.track, duration);
        self.current_provider = Some(incoming.track.clone());
        self.current_bytes = Some(incoming.bytes.clone());
        self.spawn_beat_analysis(&incoming.track);
        self.current_lrc.clear();
        if let Some(p) = &self.provider {
            p.lyric_track(&incoming.track);
        }
        if let Some(cover) = &incoming.cover {
            self.apply_cover(ctx, cover);
        }
        self.ui
            .toast(format!("Cuefield 已切换到：{}", incoming.track.title));
    }

    /// Arms the executor for a successful plan; falls back on any failure.
    fn start_cuefield_execution(
        &mut self,
        plan: mr_cuefield::PlanResult,
        now: f64,
        ctx: &egui::Context,
    ) {
        let Some(incoming_bytes) = self
            .cuefield
            .incoming
            .as_ref()
            .map(|incoming| incoming.bytes.clone())
        else {
            return;
        };
        if !plan.ok || plan.chosen.timeline.is_empty() || plan.chosen.technical_failure {
            let reason = plan
                .error
                .clone()
                .unwrap_or_else(|| "没有可执行的过渡时间线".to_string());
            self.ui
                .toast(format!("Cuefield 退化为直接切换（{reason}）"));
            self.fallback_direct_load(ctx);
            return;
        }
        let Some(engine) = self.audio.as_ref() else {
            self.fallback_direct_load(ctx);
            return;
        };
        let label = self
            .cuefield
            .incoming
            .as_ref()
            .map(|incoming| incoming.track.title.clone())
            .unwrap_or_default();
        let loaded = engine.load_into(mr_audio::DeckId::B, (*incoming_bytes).clone(), &label);
        if let Err(err) = loaded {
            self.ui.toast(format!("Cuefield 载入下一曲失败：{err}"));
            self.fallback_direct_load(ctx);
            return;
        }
        // The timeline's t=0 is the outgoing track's exit point. Anchor the
        // executor so timeline time 0 lands when deck A actually reaches the
        // exit: origin = now + (exit_time - current deck A position). Actions
        // before t=0 (negative pre-roll) then fire while A is still playing.
        let exit_time = plan
            .chosen
            .exit
            .as_ref()
            .and_then(|e| e.time)
            .filter(|t| t.is_finite() && *t > 0.0)
            .unwrap_or_else(|| {
                let dur = engine.duration();
                (engine.position() + 2.0).min(dur.max(2.0))
            });
        let current = engine.deck_position(mr_audio::DeckId::A);
        let origin = now + (exit_time - current).max(0.0);
        let origin_t = 0.0;
        self.cuefield.executor =
            Some(mr_cuefield::TimelineExecutor::new(&plan.chosen.timeline, origin, origin_t));
        self.cuefield.handoff_seen = false;
        self.ui.toast(format!("Cuefield 混音：{}", plan.chosen.recipe));
    }

    /// Loads the held incoming track directly (planning failed or disabled).
    fn fallback_direct_load(&mut self, ctx: &egui::Context) {
        let Some(incoming) = self.cuefield.incoming.take() else {
            return;
        };
        self.cuefield.rx = None;
        self.cuefield.executor = None;
        self.cuefield.handoff_seen = false;
        let Some(engine) = self.audio.as_mut() else {
            self.ui.toast("没有可用的音频输出设备");
            return;
        };
        match engine.load_bytes((*incoming.bytes).clone()) {
            Ok(duration) => {
                self.current_bytes = Some(incoming.bytes.clone());
                self.spawn_beat_analysis(&incoming.track);
                self.current_lrc.clear();
                self.adopt_track_ui(&incoming.track, duration);
                self.current_provider = Some(incoming.track.clone());
                if let Some(p) = &self.provider {
                    p.lyric_track(&incoming.track);
                }
                self.ui.toast(format!("正在播放：{}", incoming.track.title));
                if let Some(cover) = &incoming.cover {
                    self.apply_cover(ctx, cover);
                }
            }
            Err(err) => self.ui.toast(format!("无法解码音频：{err}")),
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        self.last_frame_dt = ui.input(|i| i.stable_dt).clamp(0.0, 0.25);
        // eframe 0.37 hands `App::ui` a root Ui; the app must open its own
        // panel. A transparent, margin-less CentralPanel gives both the
        // windowed app and the headless screenshot the full-window Ui.
        egui::CentralPanel::default()
            .frame(
                egui::Frame::default()
                    .fill(Color32::TRANSPARENT)
                    .inner_margin(egui::Margin::ZERO),
            )
            .show(ui, |ui| self.draw(ui));

        if ui.input(|i| i.key_pressed(egui::Key::L) && i.modifiers.alt) {
            self.toggle_desktop_lyrics();
        }
        self.draw_desktop_lyrics(ui.ctx());
    }

    fn draw_desktop_lyrics(&self, ctx: &egui::Context) {
        if !self.desktop_lyrics.load(Ordering::Relaxed) {
            return;
        }
        let mut lines = self.ui.lyrics.clone();
        if lines.is_empty() {
            if let Some(l) = &self.lyrics {
                lines = l.lines.iter().map(|line| line.text.clone()).collect();
            }
        }
        if lines.is_empty() {
            lines.push("Mineradio · 桌面歌词".to_string());
        }
        let mut idx = self.ui.lyric_index.min(lines.len() - 1);
        let mut progress = 0.35f32;
        if let (Some(engine), Some(lyrics)) = (self.audio.as_ref(), self.lyrics.as_ref()) {
            if engine.has_track() && !lyrics.is_empty() {
                let pos = engine.position();
                idx = lyrics.index_at(pos).min(lines.len() - 1);
                let t0 = lyrics.lines[idx].time;
                let t1 = lyrics
                    .lines
                    .get(idx + 1)
                    .map(|l| l.time)
                    .unwrap_or(t0 + 4.0);
                progress = (((pos - t0) / (t1 - t0).max(0.2)) as f32).clamp(0.0, 1.0);
            }
        }
        let current = lines.get(idx).cloned().unwrap_or_default();
        let next = lines.get(idx + 1).cloned();
        let flag = self.desktop_lyrics.clone();
        ctx.show_viewport_deferred(
            egui::ViewportId::from_hash_of("mineradio-desktop-lyrics"),
            egui::ViewportBuilder::default()
                .with_title("Mineradio 桌面歌词")
                .with_decorations(false)
                .with_transparent(true)
                .with_active(true)
                .with_always_on_top()
                .with_resizable(true)
                .with_inner_size([900.0, 190.0])
                .with_min_inner_size([420.0, 90.0]),
            move |ui, _class| {
                if ui.input(|i| i.viewport().close_requested()) {
                    flag.store(false, Ordering::Relaxed);
                }
                // The overlay has no decorations: drag anywhere to move it,
                // right-click to close (original click-through toggle is on
                // the capsule's 桌 button).
                let drag = ui.interact(
                    ui.max_rect(),
                    egui::Id::new("mineradio-desktop-lyrics-drag"),
                    Sense::click_and_drag(),
                );
                if drag.drag_started() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
                }
                if drag.secondary_clicked() {
                    flag.store(false, Ordering::Relaxed);
                }
                egui::CentralPanel::default()
                    .frame(
                        egui::Frame::default()
                            .fill(Color32::from_rgba_unmultiplied(4, 6, 9, 40))
                            .inner_margin(egui::Margin::ZERO),
                    )
                    .show(ui, |ui| {
                        let full = ui.max_rect();
                        let painter = ui.painter();
                        let center = full.center();
                        // Line-change entrance (original desktop `lyr-in`
                        // 820ms: rise 32px, scale .78 -> 1) + a slow bob.
                        let now = ui.input(|i| i.time);
                        let key = egui::Id::new(("desktop-lyric-line", &current));
                        let t_in = ui.ctx().animate_bool_with_time_and_easing(
                            key,
                            true,
                            0.82,
                            anim::ease_out_cubic,
                        );
                        let enter = 0.78 + 0.22 * t_in;
                        let bob_y = (now as f32 * 0.9).sin() * 3.0;
                        let dy = 32.0 * (1.0 - t_in) + bob_y;
                        let font = FontId::proportional(44.0 * enter);
                        let pos = Pos2::new(center.x, center.y - 6.0 + dy);
                        // shadow / glow
                        for (dx, dy, a) in [(-1.2, 1.6, 140), (1.2, 1.6, 120), (0.0, 2.4, 150)] {
                            painter.text(
                                pos + egui::vec2(dx, dy),
                                Align2::CENTER_CENTER,
                                &current,
                                font.clone(),
                                Color32::from_rgba_unmultiplied(0, 0, 0, a),
                            );
                        }
                        painter.text(
                            pos,
                            Align2::CENTER_CENTER,
                            &current,
                            font.clone(),
                            Color32::from_rgba_unmultiplied(255, 255, 255, (245.0 * t_in) as u8),
                        );
                        // karaoke sweep, clipped to the text width
                        let text_rect = painter.text(
                            pos,
                            Align2::CENTER_CENTER,
                            &current,
                            font.clone(),
                            Color32::TRANSPARENT,
                        );
                        if progress > 0.001 {
                            let clip = Rect::from_min_max(
                                text_rect.min,
                                Pos2::new(
                                    text_rect.left() + text_rect.width() * progress,
                                    text_rect.bottom() + 8.0,
                                ),
                            );
                            let clipped = painter.with_clip_rect(clip);
                            clipped.text(
                                pos,
                                Align2::CENTER_CENTER,
                                &current,
                                font.clone(),
                                Color32::from_rgb(255, 240, 184),
                            );
                        }
                        if let Some(next) = &next {
                            painter.text(
                                Pos2::new(center.x, center.y + 40.0),
                                Align2::CENTER_CENTER,
                                next,
                                FontId::proportional(18.0),
                                Color32::from_rgba_unmultiplied(255, 255, 255, 90),
                            );
                        }
                        let drag = ui.interact(
                            full,
                            egui::Id::new("mineradio-desktop-lyrics-drag"),
                            Sense::drag(),
                        );
                        if drag.drag_started() {
                            ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
                        }
                    });
            },
        );
    }

    fn draw(&mut self, ui: &mut egui::Ui) {
        let now = ui.input(|i| i.time);
        let start = *self.start_time.get_or_insert(now);
        let elapsed = (now - start) as f32;
        let full = ui.max_rect();

        self.poll_provider(ui.ctx());
        self.poll_update_check();
        self.poll_cuefield(now, ui.ctx());
        self.tick_prefetch();

        if self.entered {
            let main_start = *self.main_start.get_or_insert(now);
            let t = (now - main_start) as f32;

            let drag = ui.interact(
                full,
                egui::Id::new("mineradio-scene-drag"),
                Sense::click_and_drag(),
            );
            // Drag rig, port of the original pointer-cover-particles handler:
            // dragging does NOT move the orbit camera directly. It spins the
            // particle cloud (`gestureRotation` += d*0.0032/0.0034), captures
            // the angular velocity (delta/dt * 0.46, clamped ±6.2 rad/s) and
            // releases it into an inertia glide (0.90^(dt*60) decay, dead zone
            // 0.01). The orbit camera follows the accumulated target through a
            // per-frame lerp (0.10 / 0.07), which is what reads as the damped,
            // weighty feel.
            // Original `isPointerOverUi`: drags that begin over a panel never
            // spin the scene.
            let over_ui = self.ui.pointer_over_ui;
            let dt_drag = self.last_frame_dt.clamp(1.0 / 120.0, 0.08);
            if drag.drag_started() {
                self.drag_vx = 0.0;
                self.drag_vy = 0.0;
                self.orbit_rotating = !over_ui;
                self.orbit_recentering = false;
                self.center_locked = false;
            }
            if drag.dragged() && self.orbit_rotating {
                self.orbit_recentering = false;
                self.center_locked = false;
                let d = drag.drag_delta();
                let rx = d.y * 0.0032;
                let ry = d.x * 0.0034;
                self.spin_target.0 += rx;
                self.spin_target.1 += ry;
                self.drag_vx = (rx / dt_drag * 0.46).clamp(-6.2, 6.2);
                self.drag_vy = (ry / dt_drag * 0.46).clamp(-6.2, 6.2);
            }
            if drag.drag_stopped() {
                self.orbit_rotating = false;
            }
            if drag.double_clicked() && !over_ui {
                // Recenter (original `recenterCamera`): locks the view at the
                // baseline and returns with a distance-scaled exponential ease.
                self.orbit_recentering = true;
                self.recenter_started = now;
                self.center_locked = true;
                self.drag_vx = 0.0;
                self.drag_vy = 0.0;
                self.spin_target = (0.0, 0.0);
                self.beat_cam.damp_impulse(0.32);
                self.ui.toast("视角回正");
            }
            // egui's positive scroll means "up"; browser `deltaY` (the
            // original's input) is positive when scrolling down, so the sign
            // is flipped to keep wheel-down = zoom out.
            // The wheel only zooms the scene when the pointer is over the
            // canvas (original `isPointerOverUi` guard); scrolling the shelf,
            // panels or search results must not touch the camera.
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll.abs() > 0.01 && !over_ui {
                self.user_radius = (self.user_radius - scroll * 0.005).clamp(2.4, 14.0);
                self.orbit_recentering = false;
                self.center_locked = false;
            }
            // First-run visual guide (1.4 s after entering, signed-in and
            // idle only, mirroring `maybeRunStartupVisualGuide`).
            if let Some(at) = self.guide_auto_at {
                if now >= at {
                    self.guide_auto_at = None;
                    if !self.ui.guide_seen
                        && self.ui.guide_step.is_none()
                        && self.ui.login_ok
                        && !self.ui.playing
                    {
                        self.ui.guide_step = Some(0);
                    }
                }
            }
            let ctx = ui.ctx().clone();
            self.handle_dropped_files(ui, &ctx);
            self.sync_ui_from_audio();
            self.sync_lyrics_ui();

            let preset = self.ui.selected_preset.min(12);
            if preset != self.last_preset {
                self.last_preset = preset;
                self.preset_burst = 1.0;
                // Original `applyPresetOrbitBaseline`: the baseline snaps, and
                // the orbit camera's own per-frame lerp performs the glide.
                if let Some((theta, phi, radius)) =
                    mr_scene::camera::preset_orbit_baseline(preset)
                {
                    self.baseline_theta = theta;
                    self.baseline_phi = phi.clamp(-1.41, 1.41);
                    self.baseline_radius = radius.clamp(2.4, 14.0);
                    self.user_theta = self.baseline_theta;
                    self.user_phi = self.baseline_phi;
                    self.user_radius = self.baseline_radius;
                }
            }
            self.preset_burst *= 0.90;

            let mut audio_levels = if let Some(engine) = self.audio.as_mut() {
                if engine.has_track() {
                    let b = engine.levels();
                    mr_scene::AudioLevels {
                        bass: b.bass,
                        mid: b.mid,
                        treble: b.treble,
                        beat: b.beat,
                        energy: b.energy,
                    }
                } else {
                    simulated_audio(t)
                }
            } else {
                simulated_audio(t)
            };

            // Beat camera: spawn envelope events from the realtime analyser
            // and advance the choreography (port of the original beat-camera
            // runtime, non-DJ path).
            self.beat_cam.shake = self.ui.fx.cinema_shake.clamp(0.0, 1.8);
            // Drain freshly analysed beat maps for the active track.
            while let Ok((key, map)) = self.beat_map_rx.try_recv() {
                if self.ui.active_track_id.as_deref() == Some(key.as_str()) {
                    self.install_beat_map(key, map);
                }
            }
            // Live sonic monitor + map scheduling (original `tickBeatMap` /
            // `scheduleBeatCamera`): the analyser spectrum feeds the realtime
            // detector; cached map beats schedule ahead of the audio clock.
            let dt_secs = (self.last_frame_dt as f64).clamp(1.0 / 240.0, 0.1);
            let mut beat_level = audio_levels.beat;
            if let Some(engine) = self.audio.as_mut() {
                if engine.has_track() {
                    if let Some((spec, sr)) = engine.spectrum_bytes(512) {
                        if (sr - self.sonic_rate).abs() > 1.0 {
                            self.sonic = mr_audio::beat_tracker::SonicMonitor::new(sr as u32);
                            self.sonic_rate = sr;
                        }
                        let frame = self.sonic.update(&spec, dt_secs);
                        let sample = self.sonic.camera_sample(&frame);
                        beat_level = beat_level
                            .max(frame.kick_envelope)
                            .max(frame.trigger_pulse);
                        self.sonic_low_avg +=
                            ((sample.low - self.sonic_low_avg) * 0.03) as f32;
                        self.sonic_energy_avg +=
                            ((frame.energy - self.sonic_energy_avg) * 0.03) as f32;
                        self.tick_beat_map(t as f64, dt_secs as f32, &sample, &frame);
                    }
                }
            }
            beat_level = beat_level.max(self.scheduled_pulse);
            audio_levels.beat = beat_level.min(1.4);
            self.beat_cam
                .update(self.last_frame_dt, t as f64, audio_levels.energy, audio_levels.bass);
            self.tick_orbit(dt_drag, now);

            let lyric_payload = self.lyric_payload(audio_levels, t as f32);
            self.ui.lyrics_3d_active = lyric_payload.is_some();
            let color_mix = self
                .cover_changed_at
                .map(|t| (((now - t) / 0.6) as f32).clamp(0.0, 1.0))
                .unwrap_or(1.0);
            let scene_fx = self
                .ui
                .fx
                .to_scene_fx(self.cover.is_some(), self.preset_burst, color_mix);
            // The glass panels are registered while `ui::draw` lays the shell
            // out, but the scene callback has to be queued *before* it (egui
            // paints in insertion order, and the 2D chrome must land on top of
            // the composited glass). So the callback consumes the previous
            // frame's panel list: the shell's layout is stable frame to frame,
            // which keeps the panels exactly where the current frame draws
            // their 2D contents.
            let mut frame = SceneFrame {
                mode: SceneMode::Main,
                time: t,
                camera: self.animated_camera(t),
                audio: audio_levels,
                fx: scene_fx,
                cover: self.cover.clone(),
                lyrics: lyric_payload,
                star_opacity: 0.34,
                // Rounded window (original `clip-path: inset(0 round 34px)`);
                // maximised/fullscreen drops the radius.
                window_radius: if self.ui.fullscreen { 0.0 } else { 34.0 },
                preset: self.ui.selected_preset.min(12),
                particle_rot: [self.particle_rot.0, self.particle_rot.1],
                // Cursor dent on the cover cloud (original
                // `particleLocalPointFromNdc`): the pointer drives it while it
                // is over the canvas, and also mid-drag (the original keeps
                // `mouseActive` alive while `orbit.rotating`).
                pointer_ndc: if (!over_ui || self.orbit_rotating) && !self.pointer_hidden {
                    ui.input(|i| i.pointer.hover_pos()).map(|p| {
                        let r = full;
                        [
                            (p.x - r.center().x) / (r.width() * 0.5).max(1.0),
                            -(p.y - r.center().y) / (r.height() * 0.5).max(1.0),
                        ]
                    })
                } else {
                    None
                },
                glass: Vec::new(),
                shelf: None,
            };
            // Panel rects are in window points; the scene target covers
            // exactly `full`, so shift them into its local space.
            frame.glass = std::mem::take(&mut self.glass_panels);
            for panel in &mut frame.glass {
                panel.rect[0] -= full.min.x;
                panel.rect[1] -= full.min.y;
            }
            // The 3D shelf renders inside the scene pass; its frame was built
            // by the previous `ui::draw` (one-frame latency, like the glass
            // panels, and invisible at 60 fps).
            if self.ui.shelf.open || self.ui.shelf.open_mix() > 0.001 {
                frame.shelf = self.ui.shelf.scene.clone();
            }
            self.ui.shelf.scene_camera = Some(frame.camera);
            self.ui.shelf.scene_aspect = full.width() / full.height().max(1.0);
            // The shelf shares the particle group's rotation and audio levels
            // for the card canvases (beat progress line / breathing).
            self.ui.shelf.group_rot = [self.particle_rot.0, self.particle_rot.1];
            self.ui.shelf.audio_bass = audio_levels.bass;
            self.ui.shelf.audio_beat = audio_levels.beat;
            ui.painter()
                .add(egui_wgpu::Callback::new_paint_callback(
                    full,
                    SceneCallback::new(frame),
                ));
            crate::ui::draw(ui, &mut self.ui);
            self.glass_panels = std::mem::take(&mut self.ui.glass_panels);
            // Shelf: real playlist fetch / detail track play.
            if let Some(id) = self.ui.shelf.load_playlist.take() {
                if let Some(p) = &self.provider {
                    p.playlist_songs(&id);
                }
            }
            if let Some(idx) = self.ui.shelf.play_track.take() {
                if let Some(track) = self.shelf_tracks_provider.get(idx).cloned() {
                    let ghost = self.ui.queue.get(self.ui.active).cloned();
                    // Make the opened playlist the queue and play the row.
                    self.queue_provider = self.shelf_tracks_provider.clone();
                    self.ui.queue = self
                        .shelf_tracks_provider
                        .iter()
                        .map(|t| ui::DemoTrack {
                            title: t.title.clone(),
                            artist: t.artist.clone(),
                            album: t.album.clone(),
                            duration: t.duration_secs.max(1),
                            hue: (t.id.bytes().fold(0u32, |a, b| {
                                a.wrapping_mul(31).wrapping_add(b as u32)
                            }) % 360) as f32
                                / 360.0,
                            source: t.source.tag(),
                            cover_url: t.cover_url.clone(),
                        })
                        .collect();
                    self.queue_from_provider = true;
                    self.ui.active = idx.min(self.ui.queue.len().saturating_sub(1));
                    self.last_active = self.ui.active;
                    self.ui.playing = true;
                    self.ui.home = false;
                    self.ui.shelf.preview_playing = true;
                    self.ui.switch_ghost = ghost;
                    self.ui.op_toast(format!("正在解析音源：{}", track.title));
                    if let Some(p) = &self.provider {
                        self.pending_track = Some(track.id.clone());
                        {
                        let quality = self.quality_for(&track);
                        p.play(track, quality);
                    }
                    }
                }
            }
            // Browser login request (QQ / Kugou / Qishui official page).
            if let Some(idx) = self.ui.provider_browser_login.take() {
                let source = match idx {
                    1 => mr_providers::Source::Qq,
                    2 => mr_providers::Source::Kugou,
                    3 => mr_providers::Source::Qishui,
                    _ => mr_providers::Source::Netease,
                };
                if let Some(p) = &self.provider {
                    p.browser_login(
                        source,
                        self.ui.browser_mode,
                        self.ui.browser_path_saved.clone(),
                        true,
                    );
                }
            }
            // Settings: browser maintenance requests.
            if self.ui.browser_probe_request {
                self.ui.browser_probe_request = false;
                if let Some(p) = &self.provider {
                    p.browser_probe();
                }
            }
            if self.ui.browser_download_request {
                self.ui.browser_download_request = false;
                if let Some(p) = &self.provider {
                    p.browser_download();
                }
            }
            if self.ui.browser_delete_request {
                self.ui.browser_delete_request = false;
                if let Some(p) = &self.provider {
                    p.browser_delete();
                }
            }
            if self.ui.browser_clean_profile_request {
                self.ui.browser_clean_profile_request = false;
                if let Some(p) = &self.provider {
                    p.browser_clean_profile();
                }
            }
            // RustRadio settings: per-provider logout and the full session
            // wipe both reuse the provider's own logout path.
            if let Some(idx) = self.ui.settings_logout.take() {
                let source = match idx {
                    1 => mr_providers::Source::Qq,
                    2 => mr_providers::Source::Kugou,
                    3 => mr_providers::Source::Qishui,
                    _ => mr_providers::Source::Netease,
                };
                if let Some(p) = &self.provider {
                    p.provider_logout(source);
                }
                self.ui.toast(format!("已退出 {}", source.tag()));
            }
            if self.ui.settings_clear_sessions {
                self.ui.settings_clear_sessions = false;
                if let Some(p) = &self.provider {
                    p.provider_logout(mr_providers::Source::Netease);
                    p.provider_logout(mr_providers::Source::Qq);
                    p.provider_logout(mr_providers::Source::Kugou);
                    p.provider_logout(mr_providers::Source::Qishui);
                }
                self.ui.login_connected_providers = [false; 4];
                self.ui.login_connected = false;
                self.ui.login_ok = false;
                self.ui.toast("已清除全部平台会话");
            }
            // Shelf row actions: like / collect / queue-next.
            if let Some((id, liked)) = self.ui.shelf.like_track.take() {
                if liked {
                    self.ui.liked_ids.insert(id.clone());
                } else {
                    self.ui.liked_ids.remove(&id);
                }
                if let Some(p) = &self.provider {
                    p.like(id, liked);
                }
                self.ui.toast(if liked { "已加入我喜欢的音乐" } else { "已取消喜欢" });
            }
            if let Some(idx) = self.ui.shelf.collect_track.take() {
                if let Some(t) = self.shelf_tracks_provider.get(idx) {
                    self.ui.toast(format!("已收藏「{}」到歌单", t.title));
                }
            }
            if let Some(idx) = self.ui.shelf.queue_next.take() {
                if let Some(track) = self.shelf_tracks_provider.get(idx).cloned() {
                    let demo = ui::DemoTrack {
                        title: track.title.clone(),
                        artist: track.artist.clone(),
                        album: track.album.clone(),
                        duration: track.duration_secs.max(1),
                        hue: (track.id.bytes().fold(0u32, |a, b| {
                            a.wrapping_mul(31).wrapping_add(b as u32)
                        }) % 360) as f32
                            / 360.0,
                        source: track.source.tag(),
                        cover_url: track.cover_url.clone(),
                    };
                    let at = (self.ui.active + 1).min(self.ui.queue.len());
                    self.ui.queue.insert(at, demo.clone());
                    if self.queue_provider.len() == self.ui.queue.len() - 1 {
                        self.queue_provider.insert(at.min(self.queue_provider.len()), track.clone());
                    }
                    self.ui.toast(format!("已插入下一首「{}」", track.title));
                }
            }
            // Shelf detail rows share the shell's cover cache.
            if !self.ui.shelf.cover_requests.is_empty() {
                self.ui
                    .cover_requests
                    .extend(std::mem::take(&mut self.ui.shelf.cover_requests));
            }
            // Fetch any newly visible card covers (deduped; failed URLs are
            // retried only when the UI asks again after a cache eviction).
            for url in std::mem::take(&mut self.ui.cover_requests) {
                if self.cover_requested.insert(url.clone()) {
                    if let Some(p) = &self.provider {
                        p.cover(&url);
                    }
                }
            }
            self.desktop_lyrics
                .store(self.ui.desktop_lyrics, Ordering::Relaxed);
            self.apply_ui_to_audio();
            self.handle_ui_actions();
            self.poll_hotkeys();
            if let Some(enter_at) = self.enter_time {
                // Window-restore entrance (original `desktop-window-restore`,
                // .26s cubic-bezier(.16,.9,.28,1)): a short scale + lift that
                // settles into the stage, layered over the splash fade.
                let k = ((now - enter_at) / 0.62).clamp(0.0, 1.0) as f32;
                if k < 1.0 {
                    ui.painter().rect_filled(
                        full,
                        egui::CornerRadius::ZERO,
                        Color32::from_rgba_unmultiplied(2, 4, 6, ((1.0 - k) * 255.0) as u8),
                    );
                } else {
                    self.enter_time = None;
                }
            }
        } else {
            let frame = SceneFrame {
                mode: SceneMode::Splash,
                time: elapsed,
                window_radius: if self.ui.fullscreen { 0.0 } else { 34.0 },
                ..Default::default()
            };
            ui.painter()
                .add(egui_wgpu::Callback::new_paint_callback(
                    full,
                    SceneCallback::new(frame),
                ));
            self.draw_splash(ui, full, elapsed);
            let response = ui.interact(full, egui::Id::new("mineradio-splash-enter"), Sense::click());
            if response.clicked() || self.forced_main {
                self.enter_main(now);
            }
        }

        ui.ctx().request_repaint();
    }

    pub(crate) fn poll_provider(&mut self, ctx: &egui::Context) {
        let events = self
            .provider
            .as_ref()
            .map(|p| p.poll())
            .unwrap_or_default();
        for ev in events {
            match ev {
                mr_providers::ProviderEvent::Search(tracks) => {
                    self.ui.search_loading = false;
                    self.ui.search_done = true;
                    self.search_provider_tracks = tracks.clone();
                    self.ui.search_scroll = 0.0;
                    self.ui.search_scroll_target = 0.0;
                    self.ui.search_tracks = tracks
                        .iter()
                        .map(|t| ui::DemoTrack {
                            title: t.title.clone(),
                            artist: if t.artist.is_empty() {
                                "未知艺人".to_string()
                            } else {
                                t.artist.clone()
                            },
                            album: t.album.clone(),
                            duration: t.duration_secs.max(1),
                            hue: (t.id.bytes().fold(0u32, |a, b| {
                                a.wrapping_mul(31).wrapping_add(b as u32)
                            }) % 360) as f32
                                / 360.0,
                            source: t.source.tag(),
                            cover_url: t.cover_url.clone(),
                        })
                        .collect();
                    self.ui.search_results = true;
                    if tracks.is_empty() {
                        self.ui.toast("没有找到相关歌曲");
                    } else {
                        self.ui.toast(format!("找到 {} 首歌曲", tracks.len()));
                    }
                }
                mr_providers::ProviderEvent::Audio {
                    track,
                    bytes,
                    cover,
                    quality,
                    trial,
                } => {
                    // A rapid double switch resolves out of order: only the
                    // newest request may install its audio.
                    if self
                        .pending_track
                        .as_ref()
                        .map(|id| *id != track.id)
                        .unwrap_or(false)
                    {
                        continue;
                    }
                    self.pending_track = None;
                    // The quality badge shows what the provider actually
                    // granted (`playbackQualityShortLabel`).
                    self.ui.quality_label = Some(quality);
                    // Preview-only stream: the bar shows the trial banner and
                    // the queue keeps advancing (original `#trial-banner`).
                    self.ui.trial_track = trial.then(|| track.title.clone());
                    // Cuefield must never hold the switch: as soon as the new
                    // source resolves the track is installed. The planned
                    // transition would need the analysis to finish *before*
                    // this point, so it is not run at all here.
                    let Some(engine) = self.audio.as_mut() else {
                        self.ui.toast("没有可用的音频输出设备");
                        continue;
                    };
                    let cache = Arc::new(bytes.clone());
                    let loaded = engine.load_bytes(bytes);
                    match loaded {
                        Ok(duration) => {
                            self.current_bytes = Some(cache);
                            self.spawn_beat_analysis(&track);
                            self.current_lrc.clear();
                            self.ui.track_loading = false;
                            self.ui.switch_ghost = None;
                            self.ui.clear_op_toast();
                            self.adopt_track_ui(&track, duration);
                            if let Some(slot) = self.queue_provider.get_mut(self.ui.active) {
                                *slot = track.clone();
                            }
                            if self.restoring {
                                // Session restore: keep it paused; the resume
                                // seek runs in `apply_ui_to_audio` once the
                                // engine has the track. The bar cover must be
                                // this track's art (cached on disk), not the
                                // demo placeholder.
                                self.restoring = false;
                                self.refresh_cover_for_current(ctx);
                                self.ui.playing = false;
                                self.ui.home = false;
                                if let Some(secs) = self.resume_at {
                                    self.ui.progress = (secs / duration.max(0.1))
                                        .clamp(0.0, 1.0) as f32;
                                }
                            }
                            self.current_provider = Some(track.clone());
                            if let Some(p) = &self.provider {
                                p.lyric_track(&track);
                                if track.source == mr_providers::Source::Netease {
                                    p.hot_comment(&track.id);
                                }
                            }
                            self.ui.toast(format!("正在播放：{}", track.title));
                            if let Some(cover) = cover {
                                self.apply_cover(ctx, &cover);
                            }
                        }
                        Err(err) => {
                            self.ui.track_loading = false;
                            self.ui.switch_ghost = None;
                            self.ui.clear_op_toast();
                            self.ui.toast(format!("无法解码音频：{err}"));
                        }
                    }
                }
                mr_providers::ProviderEvent::Prefetched {
                    track,
                    bytes,
                    cover,
                } => {
                    // The next entry resolved ahead of time: keep it parked so
                    // Cuefield can plan against it (the plan is armed when the
                    // switch actually happens, mirroring the original's
                    // `prepareCuefieldPendingAudio` hand-off).
                    self.cuefield.incoming = Some(cuefield::IncomingAudio {
                        track: track.clone(),
                        bytes: Arc::new(bytes),
                        cover,
                    });
                    self.prefetched = Some(track);
                    tracing::info!("next track prefetched for cuefield");
                }
                mr_providers::ProviderEvent::Playlists(list) => {
                    if list.is_empty() && self.ui.login_ok {
                        // Signed in but the account list came back empty:
                        // drop the guest recommendation rows instead of
                        // presenting them as the user's playlists.
                        self.ui.shelf.playlists.clear();
                        self.ui.shelf.tracks.clear();
                        self.ui.shelf.detail = None;
                        self.ui.shelf.detail_id = None;
                    }
                    if !list.is_empty() {
                        self.ui.shelf.playlists = list
                            .into_iter()
                            .map(|p| crate::shelf::ShelfPlaylist {
                                name: p.name,
                                count: p.count,
                                source: "NE",
                                hue: (p.id.bytes().fold(0u32, |a, b| {
                                    a.wrapping_mul(31).wrapping_add(b as u32)
                                }) % 360) as f32
                                    / 360.0,
                                id: p.id,
                                creator: p.creator,
                                cover_url: p.cover_url,
                            })
                            .collect();
                        self.ui.shelf.center = self
                            .ui
                            .shelf
                            .center
                            .clamp(0.0, self.ui.shelf.playlists.len().saturating_sub(1) as f32);
                    }
                }
                mr_providers::ProviderEvent::PlaylistSongs { id, tracks } => {
                    let opened = self.ui.shelf.detail_id.as_deref() == Some(id.as_str())
                        || (self.ui.shelf.detail.is_some()
                            && self
                                .ui
                                .shelf
                                .playlists
                                .get(self.ui.shelf.detail.unwrap_or(0))
                                .map(|p| p.id == id)
                                .unwrap_or(false));
                    if opened {
                        self.ui.shelf.detail_error = tracks.is_empty();
                        self.ui.shelf.tracks = tracks
                            .iter()
                            .map(|t| crate::shelf::ShelfTrack {
                                id: t.id.clone(),
                                liked: self.ui.liked_ids.contains(&t.id),
                                title: t.title.clone(),
                                artist: t.artist.clone(),
                                duration: t.duration_secs,
                                cover_url: t.cover_url.clone(),
                            })
                            .collect();
                        self.shelf_tracks_provider = tracks;
                    }
                }
                mr_providers::ProviderEvent::LikeResult { id, ok } => {
                    if !ok {
                        // Revert the optimistic heart.
                        let held = self.ui.liked_ids.contains(&id);
                        if held {
                            self.ui.liked_ids.remove(&id);
                        } else {
                            self.ui.liked_ids.insert(id);
                        }
                        self.ui.liked = self
                            .ui
                            .active_track_id
                            .as_ref()
                            .map(|cur| self.ui.liked_ids.contains(cur))
                            .unwrap_or(false);
                        self.ui.toast("收藏同步失败，已还原");
                    }
                }
                mr_providers::ProviderEvent::Cover { url, bytes } => {
                    if let Some(bytes) = bytes {
                        if let Ok(img) = image::load_from_memory(&bytes) {
                            let rgba = img.to_rgba8();
                            let size = [rgba.width() as usize, rgba.height() as usize];
                            let color = egui::ColorImage::from_rgba_unmultiplied(
                                size,
                                rgba.as_raw(),
                            );
                            let tex = ctx.load_texture(
                                "mineradio-cover",
                                color,
                                egui::TextureOptions::LINEAR,
                            );
                            if let Ok(thumb) = image::load_from_memory(&bytes) {
                                let thumb = thumb.thumbnail(128, 128).to_rgba8();
                                self.ui.shelf.cover_pixels.insert(
                                    url.clone(),
                                    (thumb.width(), thumb.height(), thumb.into_raw()),
                                );
                            }
                            self.ui.covers.insert(url.clone(), tex.clone());
                            self.ui.shelf.covers.insert(url.clone(), tex);
                            // A restored session's active cover arrives after
                            // the shell is up: adopt it as the bar / scene art.
                            let active_url = self
                                .queue_provider
                                .get(self.ui.active)
                                .and_then(|t| t.cover_url.clone());
                            if active_url.as_deref() == Some(url.as_str())
                                && self.cover_rev <= 1
                            {
                                self.apply_cover(ctx, &bytes);
                            }
                        }
                    }
                }
                mr_providers::ProviderEvent::HotComment(comment) => match comment {
                    Some((content, nickname, _liked)) => {
                        self.ui.quote =
                            Some((content, format!("热评 · {nickname}")));
                    }
                    None => {}
                },
                mr_providers::ProviderEvent::Lyric { lrc, translation } => {
                    self.current_lrc = lrc.clone();
                    let parsed = lyrics::parse_lrc_pair(&lrc, translation.as_deref());
                    if !parsed.is_empty() {
                        self.set_lyrics(Some(parsed));
                        self.ui.toast("歌词已加载");
                    }
                }
                mr_providers::ProviderEvent::QrCode(png) => {
                    if let Ok(img) = image::load_from_memory(&png) {
                        let rgba = img.to_rgba8();
                        let size = [rgba.width() as usize, rgba.height() as usize];
                        let color = egui::ColorImage::from_rgba_unmultiplied(
                            size,
                            rgba.as_raw(),
                        );
                        self.ui.qr_texture = Some(ctx.load_texture(
                            "mineradio-netease-qr",
                            color,
                            egui::TextureOptions::LINEAR,
                        ));
                        self.ui.login_status =
                            "打开网易云音乐 App，扫描二维码登录".to_string();
                    }
                }
                mr_providers::ProviderEvent::QrStatus(status) => {
                    self.ui.login_status = status;
                }
                mr_providers::ProviderEvent::BrowserProbeResult {
                    system,
                    embedded_version,
                    embedded_mb,
                } => {
                    self.ui.browser_candidates = system;
                    self.ui.browser_probe_state = 2;
                    match embedded_version {
                        Some(version) => {
                            self.ui.browser_embedded_ready = true;
                            self.ui.browser_embedded_version = version;
                            self.ui.browser_embedded_mb = embedded_mb;
                        }
                        None => {
                            self.ui.browser_embedded_ready = false;
                            self.ui.browser_embedded_version.clear();
                            self.ui.browser_embedded_mb = 0.0;
                        }
                    }
                }
                mr_providers::ProviderEvent::BrowserDownloadProgress(p) => {
                    self.ui.browser_downloading = true;
                    self.ui.browser_download_progress = p;
                }
                mr_providers::ProviderEvent::BrowserDownloadDone { ok, message } => {
                    self.ui.browser_downloading = false;
                    self.ui.browser_download_progress = if ok { 1.0 } else { 0.0 };
                    self.ui.toast(message);
                    self.ui.browser_probe_request = true;
                }
                mr_providers::ProviderEvent::BrowserLoginStarted(source) => {
                    self.ui.login_status =
                        format!("已打开 {} 官方登录窗口，请在浏览器中完成扫码/登录", source.tag());
                    self.ui.op_toast(format!("{} 官方登录窗口已打开", source.tag()));
                }
                mr_providers::ProviderEvent::BrowserLoginDone { source } => {
                    self.ui.login_status = format!("{} 登录成功", source.tag());
                }
                mr_providers::ProviderEvent::BrowserLoginFailed { source, message } => {
                    self.ui.login_status = format!("{} 登录失败：{message}", source.tag());
                    self.ui.toast(format!("{} 登录失败：{message}", source.tag()));
                }
                mr_providers::ProviderEvent::BrowserLoginUnavailable(source) => {
                    let idx = match source {
                        mr_providers::Source::Netease => 0,
                        mr_providers::Source::Qq => 1,
                        mr_providers::Source::Kugou => 2,
                        mr_providers::Source::Qishui => 3,
                    };
                    self.ui.login_open = true;
                    self.ui.login_drawer_open = true;
                    self.ui.login_provider = idx;
                    if self.persisted.browser_download_declined || self.ui.browser_prompt_never {
                        self.ui.login_mode = 1;
                        self.ui.login_status =
                            "未找到可用 Chromium，已切换为 Cookie 导入".to_string();
                    } else {
                        self.ui.browser_prompt = Some(idx);
                    }
                }
                mr_providers::ProviderEvent::ProviderLoginOk(source) => {
                    let idx = match source {
                        mr_providers::Source::Netease => 0,
                        mr_providers::Source::Qq => 1,
                        mr_providers::Source::Kugou => 2,
                        mr_providers::Source::Qishui => 3,
                    };
                    self.ui.login_connected_providers[idx] = true;
                    self.ui.login_connected = true;
                    if self.ui.login_pending == Some(idx) {
                        self.ui.login_pending = None;
                    }
                    if source == mr_providers::Source::Netease {
                        self.ui.login_ok = true;
                        self.ui.login_open = false;
                        self.ui.qr_texture = None;
                        self.ui.login_status.clear();
                    } else {
                        self.ui.login_status = "登录成功".to_string();
                    }
                    self.ui.provider_cookie_input.clear();
                    // First login through the cookie sheet must refresh the
                    // account surfaces too: the status call alone leaves the
                    // capsule and the user panel on the placeholder until the
                    // next launch.
                    if source == mr_providers::Source::Netease {
                        if let Some(p) = &self.provider {
                            p.account();
                            p.playlists();
                            self.ui.daily_loading = true;
                            self.ui.daily_quiet = false;
                            p.daily();
                        }
                    }
                    if let Some(p) = &self.provider {
                        p.accounts();
                    }
                    self.ui.op_toast(format!("{} 账号信息已刷新", source.tag()));
                    self.ui.toast(format!("{} 登录成功", source.tag()));
                }
                mr_providers::ProviderEvent::ProviderStatus(status) => {
                    let idx = match status.provider.as_str() {
                        "qq" => 1,
                        "kugou" => 2,
                        "qishui" => 3,
                        _ => 0,
                    };
                    self.ui.login_connected_providers[idx] = status.logged_in;
                    // A just-finished login can race this status poll; never
                    // downgrade a signed-in session from here (logout and the
                    // profile endpoint's "not signed in" own that).
                    if idx == 0 && status.logged_in {
                        self.ui.login_ok = true;
                    }
                    if !status.logged_in && !status.has_cookie {
                        // Nothing stored: keep the neutral "waiting" copy.
                    } else if !status.message.is_empty() {
                        self.ui.login_status = status.message.clone();
                    }
                }
                mr_providers::ProviderEvent::LoginOk => {
                    self.ui.login_open = false;
                    self.ui.qr_texture = None;
                    self.ui.login_status.clear();
                    self.ui.login_ok = true;
                    // The node graph shows NetEase as wired once signed in.
                    self.ui.login_connected_providers[0] = true;
                    self.ui.login_connected = true;
                    self.ui.login_pending = None;
                    self.ui.login_provider = 0;
                    // Auto refresh (original `refreshLoginStatus`): profile,
                    // the user's playlists and the daily mix all refresh the
                    // moment the login lands.
                    if let Some(p) = &self.provider {
                        p.account();
                        p.playlists();
                        self.ui.daily_loading = true;
                        self.ui.daily_quiet = false;
                        p.daily();
                    }
                    self.ui.toast("网易云音乐登录成功，正在刷新账号与每日推荐…");
                }
                mr_providers::ProviderEvent::Accounts(list) => {
                    self.ui.accounts = list
                        .into_iter()
                        .map(|a| (a.user_id, a.nickname, a.current))
                        .collect();
                }
                mr_providers::ProviderEvent::Account(info) => match info {
                    Some(info) => {
                        self.ui.account_nickname = Some(info.nickname.clone());
                        self.ui.account_vip = info.vip;
                        if let Some(bytes) = &info.avatar {
                            if let Ok(img) = image::load_from_memory(bytes) {
                                let rgba = img.to_rgba8();
                                let size = [rgba.width() as usize, rgba.height() as usize];
                                let color = egui::ColorImage::from_rgba_unmultiplied(
                                    size,
                                    rgba.as_raw(),
                                );
                                self.ui.account_avatar = Some(ctx.load_texture(
                                    "mineradio-avatar",
                                    color,
                                    egui::TextureOptions::LINEAR,
                                ));
                            }
                        }
                        if !self.ui.account_announced {
                            self.ui.account_announced = true;
                            self.ui.toast(format!("已登录：{}", info.nickname));
                        }
                    }
                    None => {
                        // The profile endpoint reported "not signed in": the
                        // stored cookie expired. Mirror the original
                        // `refreshLoginStatus` and drop the signed-in state.
                        if self.ui.login_ok {
                            self.ui.login_ok = false;
                            self.ui.account_nickname = None;
                            self.ui.account_avatar = None;
                            self.ui.account_vip = false;
                        }
                    }
                },
                mr_providers::ProviderEvent::Daily(tracks) => {
                    let interactive = self.ui.daily_loading && !self.ui.daily_quiet;
                    let was_loading = interactive;
                    self.ui.daily_loading = false;
                    self.ui.daily_quiet = false;
                    self.ui.search_loading = false;
                    let demos: Vec<ui::DemoTrack> = tracks
                        .iter()
                        .map(|t| ui::DemoTrack {
                            title: t.title.clone(),
                            artist: if t.artist.is_empty() {
                                "未知艺人".to_string()
                            } else {
                                t.artist.clone()
                            },
                            album: t.album.clone(),
                            duration: t.duration_secs.max(1),
                            hue: (t.id.bytes().fold(0u32, |a, b| {
                                a.wrapping_mul(31).wrapping_add(b as u32)
                            }) % 360) as f32
                                / 360.0,
                            source: t.source.tag(),
                            cover_url: t.cover_url.clone(),
                        })
                        .collect();
                    if !tracks.is_empty() {
                        // The daily mix feeds the home dashboard only (FOR YOU,
                        // DAILY MIX card). It deliberately does NOT replace the
                        // play queue: a background refresh must never clobber
                        // the session that was restored on launch.
                        self.ui.daily_tracks = demos.clone();
                        self.provider_tracks = tracks.clone();
                        if self.ui.queue.is_empty() {
                            // No session to protect: the daily mix can seed
                            // the queue so playback works out of the box.
                            // Keep the provider rows in lockstep so the
                            // snapshot (and next/prev) refer to real tracks.
                            self.ui.queue = demos.clone();
                            self.queue_provider = tracks.clone();
                            self.queue_from_provider = true;
                            self.ui.active = 0;
                            self.last_active = 0;
                        }
                        if was_loading {
                            self.search_provider_tracks = tracks.clone();
                            self.ui.search_tracks = demos;
                            self.ui.search_done = true;
                            self.ui.search_results = true;
                            self.ui.toast(format!("每日推荐已更新：{} 首", tracks.len()));
                        } else {
                            tracing::info!(count = tracks.len(), "daily mix loaded");
                        }
                    } else {
                        if was_loading {
                            self.ui.search_done = true;
                            self.ui.toast("每日推荐暂时不可用");
                        }
                    }
                }
                mr_providers::ProviderEvent::Error(msg) => {
                    self.ui.search_loading = false;
                    // A failed play resolution also ends the switch spinner
                    // and releases the deferred title, so the bar stops
                    // showing a track that will never start.
                    self.ui.track_loading = false;
                    if self.pending_track.take().is_some() {
                        self.ui.switch_ghost = None;
                        self.ui.clear_op_toast();
                    }
                    self.ui.login_status = msg.clone();
                    self.ui.toast(msg);
                }
            }
        }
    }

    fn poll_hotkeys(&mut self) {
        while let Ok(event) = GlobalHotKeyEvent::receiver().try_recv() {
            if event.state != HotKeyState::Pressed {
                continue;
            }
            if event.id == self.hotkey_ids.play {
                self.toggle_play_pause();
            } else if event.id == self.hotkey_ids.prev {
                self.ui.prev_track();
            } else if event.id == self.hotkey_ids.next {
                self.ui.next_track();
            } else if event.id == self.hotkey_ids.volume_up {
                self.ui.volume = (self.ui.volume + 0.05).clamp(0.0, 1.0);
            } else if event.id == self.hotkey_ids.volume_down {
                self.ui.volume = (self.ui.volume - 0.05).clamp(0.0, 1.0);
            } else if event.id == self.hotkey_ids.lyrics {
                self.toggle_desktop_lyrics();
            }
            if let Some(engine) = self.audio.as_ref() {
                if engine.has_track() {
                    if self.ui.playing {
                        engine.play();
                    } else {
                        engine.pause();
                    }
                    engine.set_volume(self.ui.volume);
                }
            }
        }
    }

    /// Toggle playback exactly like the player bar's play button (and the
    /// Ctrl+Alt+Space hotkey): starting playback leaves the home dashboard.
    ///
    /// The engine is nudged right away because `sync_ui_from_audio` runs
    /// before `apply_ui_to_audio` next frame and would otherwise copy the old
    /// engine state back over the fresh toggle (same reason the hotkey path
    /// talks to the engine directly).
    pub(crate) fn toggle_play_pause(&mut self) {
        let has_track = self
            .audio
            .as_ref()
            .map(|engine| engine.has_track())
            .unwrap_or(false);
        if !has_track {
            self.ui.toast("请先从搜索或每日推荐中选择歌曲");
            return;
        }
        self.ui.playing = !self.ui.playing;
        if self.ui.playing {
            self.ui.home = false;
        }
        if let Some(engine) = self.audio.as_ref() {
            if self.ui.playing {
                engine.play();
            } else {
                engine.pause();
            }
        }
    }

    /// Toggle the desktop-lyrics overlay; shared by Alt+L, the global hotkey
    /// and the tray menu.
    pub(crate) fn toggle_desktop_lyrics(&mut self) {
        let on = !self.desktop_lyrics.load(Ordering::Relaxed);
        self.desktop_lyrics.store(on, Ordering::Relaxed);
        self.ui.desktop_lyrics = on;
        self.ui.toast(if on { "桌面歌词已开启" } else { "桌面歌词已关闭" });
    }

    /// Kick off one background version check.
    ///
    /// `manual` adds the "checking" toast; the startup check stays silent.
    /// While a check is already in flight this is a no-op.
    pub(crate) fn start_update_check(&mut self, manual: bool) {
        if self.update_rx.is_some() {
            if manual {
                self.ui.toast("正在检查更新…");
            }
            return;
        }
        match update::spawn_check() {
            Some(rx) => {
                self.update_rx = Some(rx);
                self.update_check_manual = manual;
                self.ui.update_checking = true;
                if manual {
                    self.ui.toast("正在检查更新…");
                }
            }
            None => {
                self.ui.update_checking = false;
                self.ui.update_checked = true;
                self.ui.update_note = Some("暂时无法检查更新".to_string());
            }
        }
    }

    /// Drain the background update check once per frame (the same way
    /// `poll_provider` drains the provider worker).
    fn poll_update_check(&mut self) {
        let Some(result) = self.update_rx.as_ref().map(|rx| rx.try_recv()) else {
            return;
        };
        let tag = match result {
            Ok(tag) => tag,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.update_rx = None;
                self.update_check_manual = false;
                self.ui.update_checking = false;
                self.ui.update_checked = true;
                self.ui.update_note = Some("暂时无法获取版本信息".to_string());
                return;
            }
        };
        let manual = std::mem::replace(&mut self.update_check_manual, false);
        self.update_rx = None;
        self.ui.update_checking = false;
        self.ui.update_checked = true;
        let current = env!("CARGO_PKG_VERSION");
        match tag.as_deref().and_then(update::normalize_tag) {
            Some(latest) if update::is_newer(&latest, current) => {
                tracing::info!(%latest, current, "update check: newer release found");
                self.update_latest = Some(latest.clone());
                self.ui.update_available = Some(latest.clone());
                self.ui.update_note = Some(format!("发现新版本 v{latest}"));
                let msg = format!("发现新版本 v{latest}");
                if self.entered {
                    self.ui.toast_update(msg);
                } else {
                    // The splash still owns the screen: hold the notice until
                    // the shell (and its toast layer) is visible.
                    self.update_pending_toast = Some(msg);
                }
            }
            Some(_) => {
                self.update_latest = None;
                self.ui.update_available = None;
                self.ui.update_note = Some(format!("当前已是最新版本 v{current}"));
                if manual {
                    self.ui.toast(format!("当前已是最新版本 v{current}"));
                }
            }
            None => {
                // Private repository (404) or offline: no information is
                // available. Debug log only — never an error toast.
                tracing::debug!("update check: no version information available");
                self.ui.update_note = Some("暂时无法获取版本信息".to_string());
            }
        }
    }

    fn apply_cover(&mut self, ctx: &egui::Context, bytes: &[u8]) {
        let Ok(img) = image::load_from_memory(bytes) else {
            return;
        };
        let scene = img
            .resize_to_fill(512, 512, image::imageops::FilterType::Lanczos3)
            .to_rgba8();
        self.cover_rev = self.cover_rev.wrapping_add(1);
        self.cover = Some(Arc::new(CoverPixels::new(
            512,
            512,
            scene.as_raw().clone(),
            self.cover_rev,
        )));
        let thumb = img
            .resize_to_fill(256, 256, image::imageops::FilterType::Lanczos3)
            .to_rgba8();
        let color = egui::ColorImage::from_rgba_unmultiplied(
            [thumb.width() as usize, thumb.height() as usize],
            thumb.as_raw(),
        );
        self.ui.cover_texture = Some(ctx.load_texture(
            "mineradio-current-cover",
            color,
            egui::TextureOptions::LINEAR,
        ));
        self.cover_changed_at = Some(ctx.input(|i| i.time));
    }

    fn handle_ui_actions(&mut self) {
        if self.ui.queue_shuffle_request {
            self.ui.queue_shuffle_request = false;
            // Original `reorderQueueForShufflePlaybackOrder`: shuffle the rows
            // (current track stays at the front) and keep the provider track
            // list aligned so index -> track resolution still works.
            let n = self.ui.queue.len();
            if n > 1 {
                let mut order: Vec<usize> = (0..n).collect();
                let mut seed = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos() as u64)
                    .unwrap_or(1)
                    | 1;
                for i in (1..n).rev() {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    let j = 1 + (seed % i as u64) as usize;
                    order.swap(i, j);
                }
                if let Some(pos) = order.iter().position(|&i| i == self.ui.active) {
                    order.swap(0, pos);
                }
                self.ui.queue = order.iter().map(|&i| self.ui.queue[i].clone()).collect();
                if self.queue_from_provider && self.queue_provider.len() == n {
                    self.queue_provider =
                        order.iter().map(|&i| self.queue_provider[i].clone()).collect();
                }
                self.ui.active = 0;
                // The track that was playing is still playing; sync the guard
                // so `apply_ui_to_audio` does not restart it.
                self.last_active = 0;
                if self.ui.play_mode == 1 {
                    self.ui.rebuild_shuffle_order();
                }
            }
        }
        if self.ui.play_toggle_request {
            self.ui.play_toggle_request = false;
            self.toggle_play_pause();
        }
        // `applyPlaybackQualityToCurrentTrack` (`P00:269-320`): re-resolve the
        // active track at the new level, keeping the queue position.
        if self.ui.quality_change_request {
            self.ui.quality_change_request = false;
            let active = self.ui.active;
            if let (Some(p), Some(track)) = (
                &self.provider,
                self.queue_provider.get(active).cloned(),
            ) {
                let quality = self.quality_for(&track);
                self.ui.track_loading = true;
                p.play(track, quality);
            }
        }
        if self.ui.cover_crop_commit_request {
            self.ui.cover_crop_commit_request = false;
            if let Some(bytes) = self.pending_cover.take() {
                let ctx = self.pending_ctx.take();
                if let Some(ctx) = ctx {
                    self.apply_cover(&ctx, &bytes);
                }
                self.ui.toast("已应用自定义封面");
            }
            self.ui.cover_crop_texture = None;
        }
        if self.ui.queue_clear_request {
            self.ui.queue_clear_request = false;
            self.ui.queue.clear();
            self.queue_provider.clear();
            self.ui.active = 0;
            self.last_active = usize::MAX;
            self.ui.mini_queue_open = false;
            self.ui.toast("队列已清空");
        }
        // `#mini-queue-popover` row actions (`removeFromQueue` /
        // `moveQueueItemToNext`): keep the provider list aligned.
        if let Some(i) = self.ui.mini_queue_remove_request.take() {
            if i < self.ui.queue.len() {
                self.ui.queue.remove(i);
                if self.queue_from_provider && i < self.queue_provider.len() {
                    self.queue_provider.remove(i);
                }
                if i < self.ui.active {
                    self.ui.active -= 1;
                    self.last_active = self.last_active.saturating_sub(1);
                } else if i == self.ui.active {
                    self.ui.active = self.ui.active.min(self.ui.queue.len().saturating_sub(1));
                    self.last_active = usize::MAX;
                }
            }
        }
        if let Some(i) = self.ui.mini_queue_next_request.take() {
            if i < self.ui.queue.len() {
                let next = (self.ui.active + 1).min(self.ui.queue.len() - 1);
                let t = self.ui.queue.remove(i);
                self.ui.queue.insert(next, t);
                if self.queue_from_provider && i < self.queue_provider.len() {
                    let p = self.queue_provider.remove(i);
                    self.queue_provider.insert(next.min(self.queue_provider.len()), p);
                }
            }
        }
        // `#upload-panel` choices open the hidden file inputs (cover / audio /
        // folder); the native shell has no file dialog yet, so explain.
        if let Some(choice) = self.ui.upload_choice_request.take() {
            let msg = match choice {
                0 => "封面图片导入：请把图片拖入窗口",
                1 => "单曲文件导入：请把音频拖入窗口",
                _ => "多曲文件夹导入：请把音频拖入窗口",
            };
            self.ui.toast(msg);
        }
        if self.ui.search_submit {
            self.ui.search_submit = false;
            let q = self.ui.search.trim().to_string();
            if !q.is_empty() {
                // `rememberSearchQuery`: newest first, case-insensitive dedupe,
                // capped at 8.
                self.ui.search_history.retain(|h| !h.eq_ignore_ascii_case(&q));
                self.ui.search_history.insert(0, q.clone());
                self.ui.search_history.truncate(8);
                let source = match self.ui.search_mode {
                    2 => Some(mr_providers::Source::Qq),
                    3 => Some(mr_providers::Source::Kugou),
                    4 => Some(mr_providers::Source::Qishui),
                    _ => Some(mr_providers::Source::Netease),
                };
                if let (Some(source), Some(p)) = (source, &self.provider) {
                    self.ui.search_loading = true;
                    self.ui.search_done = false;
                    self.ui.search_tracks.clear();
                    p.search(source, &q, 18);
                } else if source.is_some() {
                    self.ui.toast("音源服务未启动");
                }
            }
        }
        if self.ui.logout_request {
            self.ui.logout_request = false;
            if let Some(p) = &self.provider {
                p.logout();
            }
            // Mirror the original logout: clear every signed-in surface and
            // the account-scoped lists immediately.
            self.ui.login_ok = false;
            self.ui.account_nickname = None;
            self.ui.account_avatar = None;
            self.ui.account_vip = false;
            self.ui.accounts.clear();
            // Account-scoped library rows must not survive the sign-out.
            self.ui.shelf.playlists.clear();
            self.ui.shelf.tracks.clear();
            self.ui.shelf.detail = None;
            self.shelf_tracks_provider.clear();
            self.ui.login_open = false;
            self.ui.qr_texture = None;
            self.ui.toast("已退出登录");
        }
        if self.ui.account_refresh_request {
            self.ui.account_refresh_request = false;
            if let Some(p) = &self.provider {
                p.account();
            }
        }
        if let Some(uid) = self.ui.account_switch_request.take() {
            if let Some(p) = &self.provider {
                self.ui.toast("正在切换账号…");
                p.switch_account(&uid);
            }
        }
        if std::mem::take(&mut self.ui.playlists_request) {
            if let Some(p) = &self.provider {
                p.playlists();
            }
        }
        if let Some((id, liked)) = self.ui.like_request.take() {
            if let Some(p) = &self.provider {
                p.like(id, liked);
            } else {
                self.ui.toast("音源服务未启动，收藏未同步");
            }
        }
        if self.ui.daily_request {
            self.ui.daily_request = false;
            self.ui.daily_quiet = false;
            if let Some(p) = &self.provider {
                p.daily();
            } else {
                self.ui.daily_loading = false;
                self.ui.toast("音源服务未启动");
            }
        }
        if let Some(idx) = self.ui.play_request.take() {
            if let Some(track) = self.search_provider_tracks.get(idx).cloned() {
                // `playSearchResult`: the search list becomes the queue, so
                // next/prev and the persisted snapshot refer to these rows.
                let ghost = self.ui.queue.get(self.ui.active).cloned();
                self.queue_provider = self.search_provider_tracks.clone();
                self.ui.queue = self.ui.search_tracks.clone();
                self.queue_from_provider = true;
                self.ui.active = idx.min(self.ui.queue.len().saturating_sub(1));
                self.last_active = self.ui.active;
                self.ui.switch_ghost = ghost;
                self.ui.op_toast(format!("正在解析音源：{}", track.title));
                if let Some(p) = &self.provider {
                    self.pending_track = Some(track.id.clone());
                    let quality = self.quality_for(&track);
                    p.play(track, quality);
                }
            }
        }
        // A home-dashboard row starts playback from the daily mix: swap the
        // mix into the queue (original `playSearchResult` unshifts/moves the
        // song to the top) and start at that row.
        if let Some(idx) = self.ui.daily_play_request.take() {
            if let Some(track) = self.provider_tracks.get(idx).cloned() {
                if self.ui.daily_tracks.len() == self.provider_tracks.len() {
                    self.ui.queue = self.ui.daily_tracks.clone();
                    self.queue_provider = self.provider_tracks.clone();
                    self.queue_from_provider = true;
                }
                self.ui.active = idx.min(self.ui.queue.len().saturating_sub(1));
                self.last_active = self.ui.active;
                self.ui.playing = true;
                self.ui.home = false;
                if let Some(p) = &self.provider {
                    self.ui.track_loading = true;
                    {
                        let quality = self.quality_for(&track);
                        p.play(track, quality);
                    }
                }
            }
        }
        if self.ui.login_requested {
            self.ui.login_requested = false;
            if let Some(p) = &self.provider {
                self.ui.login_status = "正在获取二维码…".to_string();
                // Only NetEase has a pure-HTTP QR flow; the other platforms
                // sign in through their cookie import (or the optional
                // browser bridge for Qishui).
                if self.ui.login_provider == 0 {
                    p.start_login_qr();
                } else {
                    self.ui.login_status =
                        "请在官方网页登录后复制 Cookie，切到 Cookie 导入粘贴保存".to_string();
                }
            } else {
                self.ui.toast("音源服务未启动");
            }
        }
        if self.ui.cookie_submit {
            self.ui.cookie_submit = false;
            let cookie = self.ui.cookie_input.trim().to_string();
            if !cookie.is_empty() {
                if let Some(p) = &self.provider {
                    p.set_cookie(cookie);
                    self.ui.login_status = "Cookie 已保存".to_string();
                }
            }
        }
        if self.ui.provider_cookie_submit {
            self.ui.provider_cookie_submit = false;
            let source = match self.ui.login_provider {
                1 => mr_providers::Source::Qq,
                2 => mr_providers::Source::Kugou,
                3 => mr_providers::Source::Qishui,
                _ => mr_providers::Source::Netease,
            };
            let cookie = self.ui.provider_cookie_input.trim().to_string();
            if !cookie.is_empty() {
                if let Some(p) = &self.provider {
                    // `/api/<provider>/login/cookie`: validate, store in the
                    // per-provider file, and refresh that platform's status.
                    p.set_provider_cookie(source, cookie);
                    self.ui.login_status = "Cookie 已保存，正在验证…".to_string();
                }
            }
        }
        if std::mem::take(&mut self.ui.update_check_request) {
            self.start_update_check(true);
        }
        if std::mem::take(&mut self.ui.update_open_request) {
            let msg = match &self.update_latest {
                Some(latest) => format!("已在浏览器打开 v{latest} 更新页面"),
                None => "已在浏览器打开更新页面".to_string(),
            };
            match open::that(update::RELEASES_URL) {
                Ok(()) => self.ui.toast(msg),
                Err(err) => {
                    tracing::warn!(?err, "open releases page");
                    self.ui.toast("无法打开更新页面");
                }
            }
        }
    }

    fn handle_dropped_files(&mut self, ui: &egui::Ui, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ui.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        let mut audio: Vec<PathBuf> = Vec::new();
        for path in dropped {
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if matches!(ext.as_str(), "mp3" | "flac" | "wav" | "ogg" | "m4a" | "aac" | "opus") {
                audio.push(path);
            } else if matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp") {
                // `05-upload-dragdrop.js` routes images to the cover-crop
                // modal; committing there applies the image.
                match std::fs::read(&path) {
                    Ok(bytes) => match image::load_from_memory(&bytes) {
                        Ok(img) => {
                            let rgba = img.to_rgba8();
                            let color = egui::ColorImage::from_rgba_unmultiplied(
                                [rgba.width() as usize, rgba.height() as usize],
                                rgba.as_raw(),
                            );
                            self.ui.cover_crop_texture = Some(ctx.load_texture(
                                "mineradio-cover-crop",
                                color,
                                egui::TextureOptions::LINEAR,
                            ));
                            self.pending_cover = Some(bytes);
                            self.pending_ctx = Some(ctx.clone());
                            self.ui.cover_crop_zoom = 1.0;
                            self.ui.cover_crop_open = true;
                        }
                        Err(err) => self.ui.toast(format!("无法读取图片：{err}")),
                    },
                    Err(err) => self.ui.toast(format!("无法读取图片：{err}")),
                }
            } else {
                self.ui.toast("不支持的文件类型");
            }
        }
        if audio.is_empty() {
            return;
        }
        if audio.len() == 1 {
            let idx = self.ui.active.min(self.ui.queue.len().saturating_sub(1));
            if self.local_paths.len() <= idx {
                self.local_paths.resize(idx + 1, None);
            }
            self.local_paths[idx] = Some(audio[0].clone());
            self.load_local_audio(&audio[0]);
            return;
        }
        // Multiple files: replace the queue with the dropped local playlist.
        let mut queue = Vec::with_capacity(audio.len());
        let mut paths = Vec::with_capacity(audio.len());
        for (i, path) in audio.iter().enumerate() {
            let title = path
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| format!("本地音乐 {}", i + 1));
            let hue = (path.to_string_lossy().bytes().fold(0u32, |a, b| {
                a.wrapping_mul(31).wrapping_add(b as u32)
            }) % 360) as f32
                / 360.0;
            queue.push(ui::DemoTrack {
                title,
                artist: "本地音乐".to_string(),
                album: String::new(),
                duration: 0,
                hue,
                source: "LOCAL",
                cover_url: None,
            });
            paths.push(Some(path.clone()));
        }
        self.ui.queue = queue;
        self.local_paths = paths;
        self.ui.active = 0;
        self.last_active = 0;
        let first = audio[0].clone();
        self.load_local_audio(&first);
        self.ui.toast(format!("已导入 {} 首本地音乐", audio.len()));
    }

    fn load_local_audio(&mut self, path: &Path) {
        let Some(engine) = self.audio.as_mut() else {
            self.ui.toast("没有可用的音频输出设备");
            return;
        };
        match engine.load_file(path) {
            Ok(duration) => {
                self.end_handled = false;
                let mut title = path
                    .file_stem()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| "本地音乐".to_string());
                let mut artist = "本地音乐".to_string();
                if let Ok(tagged) = Probe::open(path).and_then(|probe| probe.read()) {
                    if let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag()) {
                        if let Some(t) = tag.title() {
                            if !t.trim().is_empty() {
                                title = t.to_string();
                            }
                        }
                        if let Some(a) = tag.artist() {
                            if !a.trim().is_empty() {
                                artist = a.to_string();
                            }
                        }
                    }
                }
                let hue = (path.to_string_lossy().bytes().fold(0u32, |a, b| {
                    a.wrapping_mul(31).wrapping_add(b as u32)
                }) % 360) as f32
                    / 360.0;
                let demo = ui::DemoTrack {
                    title: title.clone(),
                    artist,
                    album: String::new(),
                    duration: duration.max(1.0) as u32,
                    hue,
                    source: "LOCAL",
                    cover_url: None,
                };
                if self.ui.queue.is_empty() {
                    self.ui.queue.push(demo);
                    self.ui.active = 0;
                    self.last_active = 0;
                } else {
                    let idx = self.ui.active.min(self.ui.queue.len() - 1);
                    self.ui.queue[idx] = demo;
                }
                self.ui.playing = true;
                self.ui.home = false;
                self.ui.progress = 0.0;
                self.set_lyrics(lyrics::load_sidecar(path));
                self.current_bytes = None;
                self.current_provider = None;
                self.current_lrc.clear();
                self.ui.toast(format!("正在播放：{title}"));
            }
            Err(err) => {
                self.ui.toast(format!("无法播放：{err}"));
            }
        }
    }

    fn sync_ui_from_audio(&mut self) {
        let Some(engine) = self.audio.as_ref() else {
            return;
        };
        if !engine.has_track() {
            return;
        }
        // Copy the engine snapshot out first so the immutable borrow ends
        // before the UI-side bookkeeping (auto-advance needs &mut self).
        let duration = engine.duration();
        let position = engine.position();
        let playing = engine.is_playing();
        let volume = engine.volume();
        let ended = engine.ended();
        // While the progress bar is being scrubbed the audio is paused and
        // the UI owns `progress` / `playing`; syncing would fight the drag.
        if !self.ui.seek_drag {
            if duration > 0.0 {
                self.ui.progress = (position / duration).clamp(0.0, 1.0) as f32;
                if !self.ui.queue.is_empty() {
                    let idx = self.ui.active.min(self.ui.queue.len() - 1);
                    self.ui.queue[idx].duration = duration.max(1.0) as u32;
                }
            }
            self.ui.playing = playing;
        }
        // End-of-track advance (original `audio.onended`): single repeat
        // replays, otherwise the queue moves on. The deck raises a sticky
        // `ended` flag from the render callback, so a late frame cannot miss
        // the end; the guard stops it firing again until the next load.
        if !self.ui.seek_drag && duration > 1.0 && (ended || (playing && position >= duration - 0.08)) {
            if !self.end_handled {
                self.end_handled = true;
                self.handle_track_end();
            }
        } else if !ended && position < duration - 0.5 {
            self.end_handled = false;
        }
        self.ui.volume = volume;
        // Listening stats: accumulate played seconds each frame while audio
        // is actually rendering (matches the original "listened >= max(5s,
        // 80%/50%)" eligibility spirit in-session).
        if playing {
            self.listen_frame_secs += self.last_frame_dt;
            self.listen_track_secs += self.last_frame_dt as f64;
            self.listen_track_progress = position;
            if self.listen_frame_secs >= 1.0 {
                self.ui.listen_today_secs += self.listen_frame_secs as u32;
                self.listen_frame_secs = 0.0;
            }
            if !self.ui.queue.is_empty() {
                let idx = self.ui.active.min(self.ui.queue.len() - 1);
                let artist = self.ui.queue[idx].artist.clone();
                self.ui.listen_last_artist = Some(artist);
            }
        }
    }

    /// Lyric sheet state is independent of the audio device: the 3D stage and
    /// the 2D fallback must light up as soon as a sheet is loaded (this also
    /// keeps the headless screenshots working without an audio device).
    fn sync_lyrics_ui(&mut self) {
        let Some(l) = &self.lyrics else {
            self.ui.lyrics_active = false;
            return;
        };
        self.ui.lyrics = l.lines.iter().map(|line| line.text.clone()).collect();
        let position = self
            .audio
            .as_ref()
            .filter(|engine| engine.has_track())
            .map(|engine| engine.position())
            .unwrap_or(0.0);
        let adjusted = position + self.ui.lyric_timing_offset as f64;
        self.ui.lyric_index = l.index_at(adjusted);
        self.ui.lyrics_active = !l.is_empty();
    }

    fn apply_ui_to_audio(&mut self) {
        if self.ui.active != self.last_active {
            // The bar keeps the previous title/artist until the new source
            // resolves (original `playQueueAt` only swaps metadata on load).
            let previous = self.ui.queue.get(self.last_active).cloned();
            self.last_active = self.ui.active;
            // Track-switch transaction (original `playQueueAt`): the loading
            // spinner comes up immediately and clears when the audio event
            // lands, whether it plays or fails.
            if self.ui.queue.len() > 1 {
                self.ui.track_loading = true;
            }
            if let Some(Some(path)) = self.local_paths.get(self.ui.active) {
                let path = path.clone();
                self.load_local_audio(&path);
                self.ui.track_loading = false;
            } else if self.queue_from_provider || !self.queue_provider.is_empty() {
                // Queue rows mirror provider tracks: clicking a row or
                // pressing next/prev asks the provider to play it.
                if let Some(track) = self
                    .queue_provider
                    .get(self.ui.active)
                    .or_else(|| self.provider_tracks.get(self.ui.active))
                    .cloned()
                {
                    self.ui.switch_ghost = previous;
                    self.ui.op_toast(format!("正在解析音源：{}", track.title));
                    if let Some(p) = &self.provider {
                        self.pending_track = Some(track.id.clone());
                        let quality = self.quality_for(&track);
                        p.play(track, quality);
                    } else {
                        self.ui.track_loading = false;
                        self.ui.clear_op_toast();
                    }
                } else {
                    self.ui.track_loading = false;
                    self.ui.clear_op_toast();
                    self.ui.toast("该曲目缺少音源信息，无法播放");
                }
            } else {
                self.ui.track_loading = false;
            }
        }
        let Some(engine) = self.audio.as_ref() else {
            return;
        };
        if !engine.has_track() {
            return;
        }
        engine.set_volume(self.ui.volume);
        if self.ui.seek_drag {
            // Scrubbing: silence immediately (original
            // `setAudioOutputGainImmediate(0)`), remember whether to resume.
            if engine.is_playing() {
                engine.pause();
                engine.silence();
                self.seek_resume = true;
            }
            return;
        }
        if self.ui.seek_active {
            engine.set_position_fraction(self.ui.progress);
            self.ui.seek_active = false;
            if self.seek_resume {
                self.seek_resume = false;
                self.ui.playing = true;
                engine.play();
                // Land at the new position at full gain instead of re-running
                // the 460 ms fade (`restorePlaybackGain`).
                engine.restore_gain();
            }
        }
        if let Some(secs) = self.resume_at {
            self.resume_at = None;
            let duration = engine.duration();
            if duration > 0.5 {
                engine.seek(secs.clamp(0.0, (duration - 0.5).max(0.0)));
                self.ui.progress = (engine.position() / duration).clamp(0.0, 1.0) as f32;
            }
        }
        if self.ui.playing && !engine.is_playing() {
            engine.play();
        } else if !self.ui.playing && engine.is_playing() {
            engine.pause();
        }
    }

    /// Advances after the deck reached the end of the track
    /// (original `audio.onended` handler): single mode replays, shuffle
    /// jumps to a random other row, loop goes to the next track.
    fn handle_track_end(&mut self) {
        // `finalizeListenSession` (`02-listen-stats.js:224-233`): a play only
        // counts toward 今日歌曲 when it ran >=45 s, reached half the track,
        // or >=30 s with an unknown duration.
        let duration = self
            .audio
            .as_ref()
            .map(|e| e.duration())
            .unwrap_or(0.0);
        let listened = self.listen_track_secs;
        let progress = if duration > 0.5 {
            (self.listen_track_progress / duration).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let counted = listened >= 45.0
            || (duration > 0.5 && progress >= 0.5)
            || (duration <= 0.5 && listened >= 30.0);
        if counted {
            self.ui.listen_today_count += 1;
        }
        self.listen_track_secs = 0.0;
        self.listen_track_progress = 0.0;
        let Some(engine) = self.audio.as_ref() else {
            return;
        };
        if self.ui.queue.len() <= 1 {
            engine.seek(0.0);
            engine.play();
            engine.restore_gain();
            self.ui.progress = 0.0;
            self.end_handled = false;
            return;
        }
        match self.ui.play_mode {
            2 => {
                engine.seek(0.0);
                engine.play();
                engine.restore_gain();
                self.ui.progress = 0.0;
                self.end_handled = false;
            }
            _ => {
                // Loop and shuffle both advance exactly one step; shuffle
                // walks its one-time permutation (see `next_track`).
                self.ui.next_track();
            }
        }
    }

    fn enter_main(&mut self, now: f64) {
        if !self.entered {
            self.entered = true;
            self.main_start = Some(now);
            self.guide_auto_at = Some(now + 1.4);
            self.enter_time = Some(now);
            self.ui.play_entrance();
            if self.restoring {
                if let Some(track) = self.queue_provider.get(self.ui.active).cloned() {
                    if let Some(p) = &self.provider {
                        {
                        let quality = self.quality_for(&track);
                        p.play(track, quality);
                    }
                    }
                } else {
                    self.restoring = false;
                    self.resume_at = None;
                }
            }
            // A check that finished during the splash was held back so the
            // notice lands on the toast layer the user can actually see.
            if let Some(msg) = self.update_pending_toast.take() {
                // The toast clock has not advanced during the splash.
                self.ui.set_now(now);
                self.ui.toast_update(msg);
            }
        }
    }

    fn draw_splash(&self, ui: &mut egui::Ui, full: egui::Rect, elapsed: f32) {
        // Port of `10-shell/03-splash.js` + `index.css:1323-1676`; see the
        // module docs for the egui mappings (slice-clipped gradient text).
        crate::splash::draw(ui, full, elapsed);
    }

    /// Advances the drag/inertia rig and the damped orbit camera. Port of
    /// `tickGestureRotation` + `updateCinema` + `updateCamera`:
    ///
    /// 1. Particle spin: `spin_target += velocity*dt` with velocity decaying
    ///    `0.90^(dt*60)` per frame and a 0.01 rad/s dead zone; the visible
    ///    rotation (`particle_rot`) chases the target at 0.055/frame.
    /// 2. Cinema offsets: slow sine drift (0.012/0.010/0.080 amplitudes,
    ///    damped to 0.25 while dragging) plus the beat-camera kicks.
    /// 3. Orbit: `orbit_*` lerps toward `user_* + cine_*` at focusEase 0.10 /
    ///    radiusEase 0.07 per frame — the "weighty" camera feel. Double-click
    ///    recenters `user_*` with a distance-scaled exponential ease.
    fn tick_orbit(&mut self, dt: f32, now: f64) {
        let dt = dt.clamp(0.0, 0.08);
        let frames = (dt * 60.0).clamp(0.0, 4.0);
        self.cinema_t += dt;

        // --- 1. particle spin inertia (tickGestureRotation) ------------------
        if self.drag_vx.abs() > 0.0001 || self.drag_vy.abs() > 0.0001 {
            self.spin_target.0 += self.drag_vx * dt;
            self.spin_target.1 += self.drag_vy * dt;
            // Rebase at 10π so the angle never grows unbounded
            // (`rebaseParticleRotationAxis` shifts the target *and* the
            // visible rotation by the same offset, so no extra spin appears).
            let limit = std::f32::consts::PI * 10.0;
            let rebase = |target: &mut f32, rot: &mut f32| {
                if target.abs() > limit {
                    let offset = (*target / std::f32::consts::TAU).round()
                        * std::f32::consts::TAU;
                    *target -= offset;
                    *rot -= offset;
                }
            };
            rebase(&mut self.spin_target.0, &mut self.particle_rot.0);
            rebase(&mut self.spin_target.1, &mut self.particle_rot.1);
        }
        let damp = 0.90f32.powf(dt * 60.0);
        self.drag_vx *= damp;
        self.drag_vy *= damp;
        if self.drag_vx.abs() < 0.01 {
            self.drag_vx = 0.0;
        }
        if self.drag_vy.abs() < 0.01 {
            self.drag_vy = 0.0;
        }
        // `particles.rotation` chases the gesture target at 0.055/frame; a
        // locked (recentered) view forces the target to zero.
        let (tx, ty) = if self.center_locked {
            (0.0, 0.0)
        } else {
            self.spin_target
        };
        let k = 1.0 - (1.0 - 0.055f32).powf(frames);
        self.particle_rot.0 += (tx - self.particle_rot.0) * k;
        self.particle_rot.1 += (ty - self.particle_rot.1) * k;

        // --- 2. recenter (updateCamera recenter block) -----------------------
        if self.orbit_recentering {
            let d_theta = shortest_angle(self.user_theta, self.baseline_theta);
            let d_phi = self.baseline_phi - self.user_phi;
            let d_radius = self.baseline_radius - self.user_radius;
            let dist = (d_theta * d_theta
                + d_phi * d_phi
                + (d_radius / self.baseline_radius.max(1.0)).powi(2))
            .sqrt();
            let ease = (0.050 + dist * 0.080).clamp(0.052, 0.135);
            // Frame-rate independent form of the original per-frame lerp.
            let k = 1.0 - (1.0 - ease).powf(frames);
            self.user_theta += d_theta * k;
            self.user_phi += d_phi * k;
            self.user_radius += d_radius * k;
            let timed_out = now - self.recenter_started > 1.8;
            if d_theta.abs() < 0.0012
                && d_phi.abs() < 0.0012
                && d_radius.abs() < 0.014
                && (timed_out
                    || (self.orbit_theta - self.baseline_theta).abs() < 0.0016
                        && (self.orbit_phi - self.baseline_phi).abs() < 0.0016
                        && (self.orbit_radius - self.baseline_radius).abs() < 0.018)
            {
                self.user_theta = self.baseline_theta;
                self.user_phi = self.baseline_phi;
                self.user_radius = self.baseline_radius;
                self.orbit_recentering = false;
                self.recenter_started = 0.0;
            }
        }

        // --- 3. cinema offsets (updateCinema) -------------------------------
        // The original composes cine = slow drift + beat kicks, then lerps the
        // orbit toward user + cine. We fold the same sum into the target here.
        // Original: idleDamp = (dragging ? 0.25 : 1) * shake, while beat kicks
        // use beatDamp = shake only.
        let shake = self.beat_cam.shake.clamp(0.0, 1.8);
        let idle_damp = (if self.orbit_rotating { 0.25 } else { 1.0 }) * shake;
        let beat_damp = shake;
        let cine_theta = (self.cinema_t * 0.08).sin() * 0.012 * idle_damp
            + self.beat_cam.theta_kick * beat_damp;
        let cine_phi = (self.cinema_t * 0.06 + 1.0).sin() * 0.010 * idle_damp
            + self.beat_cam.phi_kick * beat_damp;
        let cine_radius = (self.cinema_t * 0.04 + 2.0).sin() * 0.080 * idle_damp
            - self.beat_cam.radius_kick * beat_damp * 1.18;

        // --- 4. orbit lerp (updateCamera non-focus path) --------------------
        // While `centerLocked` (after a double-click recenter) the original
        // targets the baseline directly instead of the easing user orbit.
        let (base_theta, base_phi, base_radius) = if self.center_locked {
            (self.baseline_theta, self.baseline_phi, self.baseline_radius)
        } else {
            (self.user_theta, self.user_phi, self.user_radius)
        };
        let target_theta = base_theta + cine_theta;
        let target_phi = (base_phi + cine_phi).clamp(-1.41, 1.41);
        let target_radius = (base_radius + cine_radius).clamp(2.4, 14.0);
        let mut focus_ease = 0.10f32;
        let mut radius_ease = 0.07f32;
        if self.beat_cam.punch > 0.01 {
            focus_ease = focus_ease.max(0.12 + self.beat_cam.punch * 0.12);
            radius_ease = radius_ease.max(0.09 + self.beat_cam.punch * 0.12);
        }
        let kf = 1.0 - (1.0 - focus_ease).powf(frames);
        let kr = 1.0 - (1.0 - radius_ease).powf(frames);
        self.orbit_theta += (target_theta - self.orbit_theta) * kf;
        self.orbit_phi += (target_phi - self.orbit_phi) * kf;
        self.orbit_radius += (target_radius - self.orbit_radius) * kr;
    }

    fn animated_camera(&self, _t: f32) -> OrbitCamera {
        let mut cam = self.camera;
        cam.theta = self.orbit_theta;
        cam.phi = self.orbit_phi;
        cam.radius = self.orbit_radius;
        // Roll kick and FOV punch go straight onto the camera; the positional
        // kicks already flowed into the orbit lerp through the cinema offset.
        cam.roll = 0.0;
        cam.fov_deg = 45.0;
        self.beat_cam.apply_roll_fov(&mut cam);
        cam
    }
}

/// True when the window runs on the X11 backend (real X11 or XWayland), the
/// only place winit's `set_visible(false)` actually unmaps the window. Mirrors
/// the backend selection in `main.rs`: X11 whenever `DISPLAY` is set, unless
/// `MINERADIO_WAYLAND=1` asks for native Wayland.
pub(crate) fn x11_session() -> bool {
    if !cfg!(target_os = "linux") {
        return true;
    }
    std::env::var_os("DISPLAY").is_some()
        && std::env::var("MINERADIO_WAYLAND")
            .map(|v| v != "1")
            .unwrap_or(true)
}

fn simulated_audio(t: f32) -> AudioLevels {
    // Until the real analyser is wired in M2, keep the stage alive with a
    // deterministic, music-like envelope (also gives stable CI screenshots).
    let pulse = ((t * 2.2).sin().max(0.0)).powf(8.0);
    AudioLevels {
        bass: 0.26 + 0.08 * (t * 1.7).sin().abs() + pulse * 0.20,
        mid: 0.18 + 0.05 * (t * 1.1 + 1.0).sin().abs(),
        treble: 0.10 + 0.03 * (t * 2.3).sin().abs(),
        beat: pulse * 0.35,
        energy: 0.35 + 0.10 * (t * 0.9).sin().abs(),
    }
}

/// Installs the .desktop entry + icon into the user's XDG data dir on Linux
/// so the taskbar/tray associate the window with the Mineradio icon instead
/// of a generic Wayland/X11 placeholder. Idempotent; failures are logged and
/// otherwise ignored.
fn install_desktop_entry() {
    #[cfg(target_os = "linux")]
    {
        let Some(home) = std::env::var_os("HOME") else {
            return;
        };
        let data = PathBuf::from(home).join(".local/share");
        let apps = data.join("applications");
        let icon_dir = data.join("icons/hicolor/256x256/apps");
        let _ = std::fs::create_dir_all(&apps);
        let _ = std::fs::create_dir_all(&icon_dir);
        // Point the launcher at this executable so the menu entry works even
        // when the tarball is unpacked outside PATH.
        let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("mineradio"));
        let exe_str = exe.display().to_string();
        let exe_field = if exe_str.contains(' ') {
            format!("\"{exe_str}\"")
        } else {
            exe_str
        };
        let desktop = include_str!("../../../assets/mineradio.desktop")
            .replace("Exec=mineradio", &format!("Exec={exe_field}"));
        let desktop_path = apps.join("mineradio.desktop");
        let icon_path = icon_dir.join("mineradio.png");
        let icon_bytes: &[u8] = include_bytes!("../../../assets/icon.png");
        let desktop_stale = std::fs::read_to_string(&desktop_path)
            .map(|current| current != desktop)
            .unwrap_or(true);
        if desktop_stale {
            match std::fs::write(&desktop_path, &desktop) {
                Ok(()) => tracing::info!(path = %desktop_path.display(), "desktop entry installed"),
                Err(err) => tracing::warn!(?err, "desktop entry write failed"),
            }
        }
        let icon_stale = std::fs::read(&icon_path)
            .map(|current| current != icon_bytes)
            .unwrap_or(true);
        if icon_stale {
            if let Err(err) = std::fs::write(&icon_path, icon_bytes) {
                tracing::warn!(?err, "desktop icon write failed");
            }
        }
    }
}

pub fn install_theme(ctx: &egui::Context) {
    // The original loads Noto Sans SC from Google Fonts. Embed it so CJK text
    // is identical on every platform (and in headless CI screenshots).
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "noto_sans_cjk_sc".to_owned(),
        Arc::new(egui::FontData::from_static(include_bytes!(
            "../../../assets/fonts/NotoSansCJKsc-Regular.otf"
        ))),
    );
    // The CSS wordmark asks for weight 720, which font matching resolves to
    // Noto Sans CJK Black (900). egui has no synthetic weight, so the splash
    // gets a bundled Black subset as its own family.
    fonts.font_data.insert(
        "splash_black".to_owned(),
        Arc::new(egui::FontData::from_static(include_bytes!(
            "../../../assets/fonts/NotoSansCJKsc-Black-Latin.otf"
        ))),
    );
    fonts.families.insert(
        egui::FontFamily::Name("splash_black".into()),
        vec!["splash_black".to_owned()],
    );
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        fonts
            .families
            .entry(family)
            .or_default()
            .insert(0, "noto_sans_cjk_sc".to_owned());
    }
    ctx.set_fonts(fonts);

    // egui tessellates shapes with a 1 px feather by default; state it
    // explicitly so every rounded surface / text edge keeps its AA.
    ctx.tessellation_options_mut(|o| {
        o.feathering = true;
        o.feathering_size_in_pixels = 1.0;
    });
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = Color32::from_rgb(1, 3, 4);
    visuals.window_fill = Color32::from_rgb(12, 16, 20);
    ctx.set_visuals(visuals);
}

pub struct EframeApp {
    pub core: AppCore,
    tray: Option<tray_tray::TrayUi>,
    /// Main-window visibility, toggled by the tray menu.
    window_visible: bool,
    /// Cursor auto-hide (original `CURSOR_HIDE_DELAY = 2500`): the pointer
    /// vanishes after 2.5 s of stillness and returns on any activity.
    /// `None` until the first tick arms the clock.
    cursor_idle_at: Option<f64>,
    cursor_hidden: bool,
    /// Last known pointer position; `PointerMoved` alone drives the wake-up
    /// (delta is zero on the frame a drag starts, for instance).
    cursor_last: Option<egui::Pos2>,
}

impl EframeApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let rs = cc.wgpu_render_state.as_ref().ok_or_else(|| {
            std::io::Error::other("eframe was not started with the wgpu renderer")
        })?;
        install_theme(&cc.egui_ctx);
        mr_scene::install_in_render_state(rs);
        install_desktop_entry();
        let mut core = AppCore::new();
        core.poll_provider(&cc.egui_ctx);
        // One silent version check at startup; the manual triggers live on the
        // titlebar update ring and in the FX console's 系统 tab.
        core.start_update_check(false);
        // Pull the account profile (when signed in) and the daily mix so the
        // shell starts with live data instead of the demo placeholders.
        core.startup_refresh();
        // Preload cached covers for the restored queue so the cards have art
        // immediately, even offline.
        core.preload_cached_covers(&cc.egui_ctx);
        // The restored track's own cover must be on the player bar / 3D scene
        // before the first audio event (which may be seconds away, or never
        // offline). Pull it from the disk cache now.
        core.refresh_cover_for_current(&cc.egui_ctx);
        // If it is not cached yet, fetch it from the network too.
        if core.cover.is_none() {
            if let Some(url) = core
                .queue_provider
                .get(core.ui.active)
                .and_then(|t| t.cover_url.clone())
            {
                if let Some(p) = &core.provider {
                    p.cover(&url);
                }
            }
        }
        // Real playlists for the 3D shelf.
        if let Some(p) = &core.provider {
            p.playlists();
        }
        let tray = tray_tray::TrayUi::new(cc.egui_ctx.clone());
        Ok(Self {
            core,
            tray,
            window_visible: true,
            cursor_idle_at: None,
            cursor_hidden: false,
            cursor_last: None,
        })
    }

    /// Hides the pointer after 2.5 s without input and restores it on the next
    /// move/click/wheel, mirroring `04-bottom-controls-cursor.js`.
    fn tick_cursor_auto_hide(&mut self, ctx: &egui::Context) {
        let now = ctx.input(|i| i.time);
        // The original listens to mousemove/pointermove/mousedown/wheel/
        // touchstart. egui reports a `PointerMoved` event only when the
        // position actually changed, so that plus clicks/wheel covers it.
        let (activity, pos) = ctx.input(|i| {
            let moved = i.events.iter().any(|e| {
                matches!(
                    e,
                    egui::Event::PointerMoved(_) | egui::Event::PointerButton { .. }
                )
            }) || i.pointer.any_click()
                || i.pointer.any_down()
                || i.smooth_scroll_delta != egui::Vec2::ZERO;
            (moved, i.pointer.hover_pos())
        });
        if !self.core.ui.pointer_auto_hide {
            if self.cursor_hidden {
                self.cursor_hidden = false;
                ctx.send_viewport_cmd(egui::ViewportCommand::CursorVisible(true));
            }
            return;
        }
        let moved = activity || pos != self.cursor_last;
        self.cursor_last = pos;
        // The original arms the hide timer at init and re-arms it on every
        // move, so a motionless pointer hides 2.5 s after the app starts too.
        let idle_since = *self.cursor_idle_at.get_or_insert(now);
        if moved {
            self.cursor_idle_at = Some(now);
            if self.cursor_hidden {
                self.cursor_hidden = false;
                ctx.send_viewport_cmd(egui::ViewportCommand::CursorVisible(true));
            }
            return;
        }
        if !self.cursor_hidden && now - idle_since > 2.5 {
            self.cursor_hidden = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::CursorVisible(false));
        }
    }
}

impl eframe::App for EframeApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        // Close-to-tray. winit's Wayland backend cannot hide a mapped window
        // ("set_visible: Unsupported"), so the app prefers the X11 backend
        // (XWayland) on Linux where a hide is a real unmap: the window leaves
        // the taskbar while the tray and the process keep running. Should the
        // process still end up on native Wayland (no DISPLAY), minimise is the
        // only available fallback; the tray's 退出 still quits everywhere.
        if ui.input(|i| i.viewport().close_requested()) {
            if self.tray.is_some() && self.core.ui.close_to_tray {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.core.persist_now();
                self.window_visible = false;
                if let Some(tray) = &self.tray {
                    tray.set_window_visible(false);
                }
                // Unmap the window (X11/XWayland only); native Wayland ignores
                // it, so minimise as the fallback there. Either way the process
                // and tray keep running.
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Visible(false));
                if !crate::x11_session() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                }
            } else {
                // No tray: honour the close, persisting the session first.
                self.core.persist_now();
            }
        }
        self.core.pointer_hidden = self.cursor_hidden;
        self.core.ui(ui);
        self.tick_cursor_auto_hide(ui.ctx());
        // Feed the client rect to the persistence layer and flush settings at
        // most once every 2 seconds (volume/preset/mode/geometry changes).
        if let Some(rect) = ui.ctx().input(|i| i.viewport().inner_rect) {
            self.core.note_window_rect(persist::WindowRect {
                x: rect.min.x,
                y: rect.min.y,
                w: rect.width(),
                h: rect.height(),
            });
        }
        let now = ui.input(|i| i.time);
        self.core.maybe_persist(now);
        if let Some(tray) = &mut self.tray {
            let ctx = ui.ctx().clone();
            tray.handle_events(&mut self.core, &ctx, &mut self.window_visible);
        }
        // Keep the context repainting while the desktop-lyrics window exists
        // or the main window is hidden (the tray only sets atomic flags, so
        // the app must keep ticking to notice "显示主窗口").
        if self
            .core
            .desktop_lyrics
            .load(std::sync::atomic::Ordering::Relaxed)
            || !self.window_visible
        {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(120));
        }
    }

    fn save(&mut self, _storage: &mut dyn eframe::Storage) {
        self.core.persist_now();
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        // Fully transparent: the scene blit owns the whole surface, and its
        // rounded-corner mask needs the corners to stay transparent (the
        // original runs a transparent Electron window with a 34 px clip).
        [0.0, 0.0, 0.0, 0.0]
    }
}

/// Native tray icon and menu.
///
/// Follows the Electron tray semantics from `desktop/main.js`
/// (`createOrUpdateTray`): a disabled title row, a show/focus action and quit.
/// The native shell also exposes playback and the desktop-lyrics overlay so
/// the window can stay hidden while music keeps playing.
mod tray_tray {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

    use crate::AppCore;

    const ICON_PNG: &[u8] = include_bytes!("../../../assets/icon.png");

    // Stable menu ids: muda matches clicks by id, not by label (labels change
    // with the playback state and could be localised).
    const ID_TOGGLE_WINDOW: &str = "mineradio-tray-toggle-window";
    const ID_PLAY_PAUSE: &str = "mineradio-tray-play-pause";
    const ID_DESKTOP_LYRICS: &str = "mineradio-tray-desktop-lyrics";
    const ID_QUIT: &str = "mineradio-tray-quit";

    pub struct TrayUi {
        _tray: TrayIcon,
        /// Play/pause entry; its label mirrors the playback state.
        play_item: MenuItem,
        last_playing: bool,
        /// Shared with the menu thread: it flips this and drives the window
        /// visibility commands itself, so 显示/隐藏 also works while the
        /// window is hidden and egui is not producing frames.
        window_visible: Arc<AtomicBool>,
        play_pause: Arc<AtomicBool>,
        desktop_lyrics: Arc<AtomicBool>,
        quit: Arc<AtomicBool>,
    }

    impl TrayUi {
        pub fn new(ctx: egui::Context) -> Option<Self> {
            let img = image::load_from_memory(ICON_PNG).ok()?;
            let rgba = img.to_rgba8();
            let (w, h) = (rgba.width(), rgba.height());
            let icon = Icon::from_rgba(rgba.into_raw(), w, h).ok()?;

            let menu = Menu::new();
            let header = MenuItem::with_id(
                "mineradio-tray-version",
                format!("Mineradio {}", env!("CARGO_PKG_VERSION")),
                false,
                None,
            );
            let toggle = MenuItem::with_id(ID_TOGGLE_WINDOW, "显示/隐藏主窗口", true, None);
            let play = MenuItem::with_id(ID_PLAY_PAUSE, "播放", true, None);
            let lyrics = MenuItem::with_id(ID_DESKTOP_LYRICS, "桌面歌词", true, None);
            let quit = MenuItem::with_id(ID_QUIT, "退出", true, None);
            let _ = menu.append(&header);
            let _ = menu.append(&PredefinedMenuItem::separator());
            let _ = menu.append(&toggle);
            let _ = menu.append(&play);
            let _ = menu.append(&lyrics);
            let _ = menu.append(&PredefinedMenuItem::separator());
            let _ = menu.append(&quit);

            let tray = TrayIconBuilder::new()
                .with_menu(Box::new(menu))
                .with_tooltip("Mineradio")
                .with_icon(icon)
                .build()
                .ok()?;

            let window_visible = Arc::new(AtomicBool::new(true));
            let play_flag = Arc::new(AtomicBool::new(false));
            let lyrics_flag = Arc::new(AtomicBool::new(false));
            let quit_flag = Arc::new(AtomicBool::new(false));
            let visible_thread = Arc::clone(&window_visible);
            let play_thread = Arc::clone(&play_flag);
            let lyrics_thread = Arc::clone(&lyrics_flag);
            let quit_thread = Arc::clone(&quit_flag);
            std::thread::spawn(move || {
                loop {
                    for event in MenuEvent::receiver().try_iter() {
                        match event.id.0.as_str() {
                            ID_TOGGLE_WINDOW => {
                                // Drive visibility from this thread: with
                                // the window unmapped egui stops repainting,
                                // so a UI-thread flag would never be seen.
                                let show = !visible_thread.load(Ordering::Relaxed);
                                visible_thread.store(show, Ordering::Relaxed);
                                if show {
                                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                                } else {
                                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                                }
                            }
                            ID_PLAY_PAUSE => play_thread.store(true, Ordering::Relaxed),
                            ID_DESKTOP_LYRICS => lyrics_thread.store(true, Ordering::Relaxed),
                            ID_QUIT => {
                                quit_thread.store(true, Ordering::Relaxed);
                                // Settings are flushed when the window hides
                                // and every 2 s while visible; guarantee the
                                // exit even if the UI loop is asleep.
                                ctx.request_repaint();
                                std::thread::sleep(std::time::Duration::from_millis(900));
                                std::process::exit(0);
                            }
                            _ => {}
                        }
                        // Wake the event loop for the remaining flags.
                        ctx.request_repaint();
                    }
                    std::thread::sleep(std::time::Duration::from_millis(120));
                }
            });

            Some(Self {
                _tray: tray,
                play_item: play,
                last_playing: false,
                window_visible,
                play_pause: play_flag,
                desktop_lyrics: lyrics_flag,
                quit: quit_flag,
            })
        }

        /// Mirrors the window-visibility state into the shared flag the menu
        /// thread reads (the close button hides the window without the menu).
        pub fn set_window_visible(&self, visible: bool) {
            self.window_visible.store(visible, Ordering::Relaxed);
        }

        /// Drain tray actions into the app and keep the play/pause label in
        /// sync with playback. Runs on the UI thread because muda menu items
        /// are not `Send`; the menu thread only flips atomic flags.
        pub fn handle_events(
            &mut self,
            core: &mut AppCore,
            _ctx: &egui::Context,
            window_visible: &mut bool,
        ) {
            if self.quit.swap(false, Ordering::Relaxed) {
                core.persist_now();
                std::process::exit(0);
            }
            // 显示/隐藏 is driven by the menu thread. Mirror the tray's own
            // flag (not the UI field) so the hidden-window repaint tick stays
            // in sync without ever forcing a hidden window back on screen.
            *window_visible = self.window_visible.load(Ordering::Relaxed);
            if self.play_pause.swap(false, Ordering::Relaxed) {
                core.toggle_play_pause();
            }
            if self.desktop_lyrics.swap(false, Ordering::Relaxed) {
                core.toggle_desktop_lyrics();
            }
            // Playback also changes from the player bar and the hotkeys, so
            // mirror it into the menu label here. `set_text` re-publishes the
            // DBus menu on the ksni backend and updates the native item
            // elsewhere; rebuilding the menu is not needed.
            if core.ui.playing != self.last_playing {
                self.last_playing = core.ui.playing;
                self.play_item
                    .set_text(if self.last_playing { "暂停" } else { "播放" });
            }
        }
    }
}


struct HotkeyIds {
    play: u32,
    prev: u32,
    next: u32,
    volume_up: u32,
    volume_down: u32,
    lyrics: u32,
}

/// Shortest signed angle from `from` to `to` (original `shortestAngleDelta`).
fn shortest_angle(from: f32, to: f32) -> f32 {
    (to - from).sin().atan2((to - from).cos())
}

fn install_hotkeys() -> (Option<GlobalHotKeyManager>, HotkeyIds) {
    let mods = Some(Modifiers::CONTROL | Modifiers::ALT);
    let play = HotKey::new(mods, Code::Space);
    let prev = HotKey::new(mods, Code::ArrowLeft);
    let next = HotKey::new(mods, Code::ArrowRight);
    let volume_up = HotKey::new(mods, Code::ArrowUp);
    let volume_down = HotKey::new(mods, Code::ArrowDown);
    let lyrics = HotKey::new(mods, Code::KeyL);
    let ids = HotkeyIds {
        play: play.id(),
        prev: prev.id(),
        next: next.id(),
        volume_up: volume_up.id(),
        volume_down: volume_down.id(),
        lyrics: lyrics.id(),
    };
    let manager = match GlobalHotKeyManager::new() {
        Ok(manager) => manager,
        Err(err) => {
            tracing::warn!(?err, "global hotkey manager unavailable");
            return (None, ids);
        }
    };
    for hotkey in [play, prev, next, volume_up, volume_down, lyrics] {
        if let Err(err) = manager.register(hotkey) {
            tracing::warn!(?err, "register global hotkey");
        }
    }
    (Some(manager), ids)
}


/// Maps a cached map event into the camera scheduler input.
fn beat_input_of(b: &MapBeat) -> BeatInput {
    BeatInput {
        time: b.time,
        strength: b.strength as f32,
        confidence: b.confidence as f32,
        impact: b.impact as f32,
        low: b.low as f32,
        body: b.body as f32,
        snap: b.snap as f32,
        mass: b.mass as f32,
        sharpness: b.sharpness as f32,
        combo: b.combo_idx,
        primary: b.primary(),
        dj: b.dj(),
        step: b.step,
    }
}
