//! Native Mineradio UI shell.
//!
//! Layout and colours follow the original CSS at a 1600×900 design size. M1
//! covers the window chrome, search, account cluster, home dashboard, player
//! bar, playlist panel, FX console and toasts. Later milestones wire these
//! widgets to real playback, providers and lyrics.

use chrono::{Datelike, Local, Timelike};
use egui::{
    Align2, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2,
};

use crate::anim::{self, Animated, Easing};
use crate::shelf::{self, ShelfState};

const TITLEBAR_H: f32 = 44.0;
const SEARCH_W: f32 = 620.0;
const SEARCH_H: f32 = 58.0;
const PLAYER_H: f32 = 86.0;
const HOME_TOP: f32 = 150.0;
const HOME_BOTTOM: f32 = 118.0;

// ---------------------------------------------------------------------------
// motion timings (mirrors the original CSS / GSAP values)
// ---------------------------------------------------------------------------

/// Home dashboard reveal — original `#empty-home` 720ms.
const HOME_OPEN_S: f32 = 0.72;
/// Home dashboard dismissal when playback starts (same curve, a touch snappier).
const HOME_CLOSE_S: f32 = 0.62;
/// Player bar: `opacity .34s`, `transform .46s cubic-bezier(.16,1,.3,1)`.
const PLAYER_OPEN_S: f32 = 0.46;
/// Playlist panel: `--playlist-panel-open-ms` 280ms / close 180ms.
const PLAYLIST_OPEN_S: f32 = 0.28;
const PLAYLIST_CLOSE_S: f32 = 0.18;
/// FX console: `fx-panel-in .56s` / `fx-panel-out .26s` in the original.
const FX_OPEN_S: f32 = 0.56;
const FX_CLOSE_S: f32 = 0.26;
/// Login modal: mask `.38s power2.out`, panel `.68s expo.out`,
/// close `.28s power2.in` (mask `.34s power2.inOut`).
const LOGIN_MASK_OPEN_S: f32 = 0.38;
const LOGIN_PANEL_OPEN_S: f32 = 0.68;
const LOGIN_PANEL_CLOSE_S: f32 = 0.28;
const LOGIN_MASK_CLOSE_S: f32 = 0.34;
/// Search / chrome: `top -76px -> 24px`, `.45s cubic-bezier(.2,.7,.2,1)`,
/// `opacity .35s`.
const SEARCH_OPEN_S: f32 = 0.45;
const SEARCH_CLOSE_S: f32 = 0.35;
/// Lyric stage and active-line crossfade.
const LYRIC_STAGE_OPEN_S: f32 = 0.44;
const LYRIC_STAGE_CLOSE_S: f32 = 0.34;
const LYRIC_LINE_S: f32 = 0.90;
/// Toast: `.18s` fade/slide in, `.30s` fade out at the end of its lifetime.
const TOAST_IN_S: f64 = 0.30;
const TOAST_OUT_S: f64 = 0.30;
/// Hover / press smoothing (original list rows & buttons `.14–.18s`).
const HOVER_S: f32 = 0.20;
const HOVER_FAST_S: f32 = 0.18;
const HOVER_CARD_S: f32 = 0.24;
/// Original list/queue rows settle at `.18s` (CSS `transition: ... .18s`).
const HOVER_ROW_S: f32 = 0.26;
const PRESS_S: f32 = 0.12;

/// Visual-console parameters: the scene knobs exposed by the FX console and
/// persisted with the other settings. Defaults mirror [`mr_scene::SceneFx`].
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct FxSettings {
    pub intensity: f32,
    pub point_scale: f32,
    pub speed: f32,
    pub twist: f32,
    pub color_boost: f32,
    pub scatter: f32,
    pub depth: f32,
    pub tint: [f32; 3],
    pub tint_strength: f32,
    pub particle_dim: f32,
    pub backdrop_adapt: f32,
    pub cover_resolution: f32,
    pub bg_fade: f32,
    /// Camera shake multiplier (original `fx.cinemaShake`, 0..1.8, default
    /// 0.5); scales the beat kicks, roll and FOV punch.
    pub cinema_shake: f32,
    /// `fx.controlGlassChromaticOffset` (30..140, default 50): how far apart
    /// the red/blue refraction channels sit on the glass panels.
    pub glass_chroma: f32,
}

impl Default for FxSettings {
    fn default() -> Self {
        Self {
            intensity: 0.85,
            point_scale: 1.35,
            speed: 1.0,
            twist: 0.0,
            color_boost: 1.1,
            scatter: 0.0,
            depth: 0.2,
            tint: [0.62, 0.72, 0.81],
            tint_strength: 0.0,
            particle_dim: 1.0,
            backdrop_adapt: 0.72,
            cover_resolution: 1.55,
            bg_fade: 0.2,
            cinema_shake: 0.5,
            glass_chroma: 50.0,
        }
    }
}

impl FxSettings {
    /// Builds the per-frame scene parameters (animated fields are owned by
    /// the caller).
    pub fn to_scene_fx(&self, has_cover: bool, burst: f32, color_mix: f32) -> mr_scene::SceneFx {
        mr_scene::SceneFx {
            intensity: self.intensity,
            point_scale: self.point_scale,
            speed: self.speed,
            twist: self.twist,
            color_boost: self.color_boost,
            scatter: self.scatter,
            depth: self.depth,
            tint: self.tint,
            tint_strength: self.tint_strength,
            particle_dim: self.particle_dim,
            backdrop_adapt: self.backdrop_adapt,
            cover_resolution: self.cover_resolution,
            bg_fade: self.bg_fade,
            color_mix,
            has_cover: if has_cover { 1.0 } else { 0.0 },
            burst,
            ai_boost: 1.0,
        }
    }
}

#[derive(Clone)]
pub struct DemoTrack {
    pub title: String,
    pub artist: String,
    pub duration: u32,
    pub hue: f32,
    pub source: &'static str,
    /// Remote cover image URL (loaded into `UiState::covers` on demand).
    pub cover_url: Option<String>,
}

impl DemoTrack {
    fn new(title: &str, artist: &str, duration: u32, hue: f32) -> Self {
        Self {
            title: title.to_string(),
            artist: artist.to_string(),
            duration,
            hue,
            source: "NE",
            cover_url: None,
        }
    }
}

/// Composite hover/press animation for one player-bar control.
#[derive(Clone, Copy, Default)]
pub struct BtnFx {
    pub hover: f32,
    pub press: f32,
    /// Icon rotation in radians (release flick, elastic settle).
    pub icon_rot: f32,
}

/// A one-shot expanding ring (click pulse).
#[derive(Clone, Copy)]
pub struct Pulse {
    pub center: Pos2,
    pub radius: f32,
    pub started: f64,
    pub secs: f64,
    pub color: Color32,
}

pub struct UiState {
    pub home: bool,
    pub diy: bool,
    pub playing: bool,
    pub progress: f32,
    pub volume: f32,
    pub liked: bool,
    pub search: String,
    pub search_focus: bool,
    pub search_mode: usize,
    pub search_results: bool,
    /// Recent search queries (original `searchHistory`, newest first, 8 max);
    /// shown as chips when the box is focused and empty.
    pub search_history: Vec<String>,
    pub playlist_open: bool,
    pub fx_open: bool,
    /// The console was pinned open by a fab click (survives pointer leave).
    pub fx_pinned: bool,
    /// Clock the mini queue opened (row stagger anchor).
    pub mini_queue_at: f64,
    /// Rotation offset of the FOR YOU strip (换一首 advances it).
    pub foryou_offset: usize,
    /// Controls auto-hide is on (original `fx.controlsAutoHide`, default off).
    pub auto_hide_controls: bool,
    /// The bar is currently tucked away (soft-hidden, translateY 88px).
    pub controls_hidden: bool,
    /// Pointer last interacted with the controls; the hide delay runs from it.
    controls_awake_at: f64,
    pub playlist_tab: usize,
    pub fx_tab: usize,
    pub selected_preset: u32,
    /// Cuefield automix toggle (capsule playbar).
    pub cuefield: bool,
    /// Scene knobs driven by the FX console (persisted).
    pub fx: FxSettings,
    /// Liquid-glass surfaces requested this frame, in window points. The scene
    /// callback composites them over the 3D backdrop (see
    /// `mr_scene::SceneFrame::glass`).
    pub glass_panels: Vec<mr_scene::GlassPanel>,
    pub active: usize,
    pub queue: Vec<DemoTrack>,
    pub quote_index: usize,
    pub toast: Option<(String, f64)>,
    /// Latest release version when the background check found a newer build
    /// (without the leading `v`); drives the glowing titlebar ring.
    pub update_available: Option<String>,
    /// A background version check is in flight.
    pub update_checking: bool,
    /// At least one check completed (drives the FX console 系统 tab copy).
    pub update_checked: bool,
    /// Human-readable result of the last check, shown in the 系统 tab.
    pub update_note: Option<String>,
    /// The titlebar ring / 系统 tab asked for a check; consumed by `AppCore`.
    pub update_check_request: bool,
    /// A click asked to open the GitHub releases page; consumed by `AppCore`.
    pub update_open_request: bool,
    /// The visible toast is the "new version" notice; clicking it opens the
    /// releases page.
    pub update_toast: bool,
    pub volume_open: bool,
    pub immersive: bool,
    pub fullscreen: bool,
    pub desktop_lyrics: bool,
    pub lyrics: Vec<String>,
    pub lyric_index: usize,
    pub lyrics_active: bool,
    /// The 3D scene stage is rendering the current lyric sheet; the 2D egui
    /// fallback then hides itself (desktop lyrics keep using it).
    pub lyrics_3d_active: bool,
    pub seek_active: bool,
    pub lyric_timing_offset: f32,
    pub lyric_timing_open: bool,
    pub search_submit: bool,
    pub search_loading: bool,
    /// A track switch is resolving its audio source (original
    /// `showLoading({trackSwitch:true})`): the bar shows a spinner over the
    /// cover until the new track lands.
    pub track_loading: bool,
    /// Quality level actually resolved for the current track (e.g. "hires",
    /// "lossless"); drives the player-bar badge. `None` = provider default.
    pub quality_label: Option<String>,
    /// Home "每日推荐" / "平台推荐": fetch the daily mix.
    pub daily_request: bool,
    pub daily_loading: bool,
    /// Daily-mix rows for the home dashboard (FOR YOU / DAILY MIX card art).
    /// Kept separate from the play queue so a background daily refresh never
    /// clobbers the restored session queue.
    pub daily_tracks: Vec<DemoTrack>,
    /// The home dashboard asked to play one of [`Self::daily_tracks`]; the app
    /// swaps it into the queue and starts playback.
    pub daily_play_request: Option<usize>,
    /// 每日热评 (content, byline) — real NetEase hot comment when available.
    pub quote: Option<(String, String)>,
    /// Signed-in NetEase profile.
    pub account_nickname: Option<String>,
    pub account_avatar: Option<egui::TextureHandle>,
    pub account_vip: bool,
    /// Title of the current track when the provider only served a preview
    /// clip (original `#trial-banner`); `None` hides the banner.
    pub trial_track: Option<String>,
    /// A search request was submitted and its answer arrived (drives the
    /// "no results" state instead of the old demo fallback).
    pub search_done: bool,
    /// The user is scrubbing the progress bar: audio is paused meanwhile and
    /// resumes on release (original `progressDragState.resumeAfterSeek`).
    pub seek_drag: bool,
    /// Play mode: 0 loop, 1 shuffle, 2 single (original `playMode`).
    pub play_mode: u8,
    /// Shuffle playback order built when shuffle mode is entered
    /// (original `reorderQueueForShufflePlaybackOrder`: the current track
    /// stays first, the rest are shuffled once) and the cursor into it.
    shuffle_order: Vec<usize>,
    shuffle_pos: usize,
    /// The queue-panel 随机 button asks the app to really reorder the queue.
    pub queue_shuffle_request: bool,
    /// Real cover textures fetched by URL (home cards / queue rows).
    pub covers: std::collections::HashMap<String, egui::TextureHandle>,
    /// URLs the UI wants fetched this frame; drained by the app.
    pub cover_requests: Vec<String>,
    /// Mini-queue popover above the player bar (original `miniQueueOpen`).
    pub mini_queue_open: bool,
    /// Wall clock the search-results list (re)appeared; rows stagger from it.
    search_anim_at: f64,
    /// Last seen result count, so a new search restarts the stagger.
    search_anim_len: usize,
    /// Wall clock the playlist panel opened; queue rows stagger from it.
    playlist_rows_at: f64,
    /// Visual guide step (`None` = inactive).
    pub guide_step: Option<usize>,
    /// The guide was completed once (persisted).
    pub guide_seen: bool,
    /// Clock the current guide step appeared (entrance + scan-line phase).
    pub guide_started_at: f64,
    /// Last step index drawn (restarts the entrance clock on change).
    guide_step_index: usize,
    /// Pointer is over a panel/control; suppresses the scene wheel zoom.
    pub pointer_over_ui: bool,
    /// Files are being dragged over the window (drop overlay).
    pub drag_hover: bool,
    /// Per-control hover/press state for the composite button feedback
    /// (original GSAP `control-glass-animations`).
    pub btn_fx: std::collections::HashMap<&'static str, BtnFx>,
    /// One-shot click pulse rings: (centre, radius0, started at).
    pub pulses: Vec<Pulse>,
    /// Play-mode switch animation clock (0 = settled).
    pub mode_pop_at: f64,
    /// FX fab hover clock (drives the peek of the visual console).
    fx_peek_enter_at: f64,
    /// Pointer left the FX zone; console closes when this passes.
    fx_peek_leave_at: f64,
    /// Pointer entered the top search hot zone; the bar peeks open.
    search_peek_enter_at: f64,
    /// Pointer left; the bar retracts when this passes (170 ms).
    search_peek_leave_at: f64,
    /// Rects of interactive panels this frame (rebuilt every draw).
    pub hot_rects: Vec<Rect>,
    /// The capsule play button asked for a play/pause toggle; consumed by the
    /// app so it can report "no track loaded" instead of silently flipping.
    pub play_toggle_request: bool,
    /// The account pill asked for a profile refresh (signed-in state).
    pub account_refresh_request: bool,
    /// Logout double-confirm (original `confirmLogout`: a second click within
    /// 5 s actually signs out). `None` when not armed.
    pub logout_armed_at: Option<f64>,
    /// The confirm click landed; drained by the app.
    pub logout_request: bool,
    /// Remembered NetEase accounts: (user_id, nickname, current).
    pub accounts: Vec<(String, String, bool)>,
    /// user_id the user asked to switch to; consumed by the app.
    pub account_switch_request: Option<String>,
    /// Fractional row offset of the search result list.
    pub search_scroll: f32,
    /// Target of the eased search scroll.
    pub search_scroll_target: f32,
    /// The in-flight daily fetch is a silent background refresh (startup):
    /// results load into the queue without opening the search overlay.
    pub daily_quiet: bool,
    /// First profile fetch of the session was announced.
    pub account_announced: bool,
    pub search_tracks: Vec<DemoTrack>,
    pub play_request: Option<usize>,
    pub login_open: bool,
    pub login_requested: bool,
    pub login_status: String,
    /// A NetEase cookie is stored on disk (loaded at startup or set by a
    /// successful QR/Cookie login this session). Drives the login modal's
    /// "already signed in" state.
    pub login_ok: bool,
    /// Selected provider node in the login graph: 0 NE, 1 QQ, 2 KG, 3 QS.
    pub login_provider: usize,
    /// Selected login mode node: 0 扫码 (QR / official window), 1 Cookie.
    pub login_mode: usize,
    /// The provider node is wired to the MR hub (draws the connector line).
    /// The original starts unconnected and shows the QR drawer after a drag;
    /// we wire the selected provider automatically so the flow still works.
    pub login_connected: bool,
    /// Providers that already have a live session (draw a connected line and
    /// a champagne border).
    pub login_connected_providers: [bool; 4],
    pub qr_texture: Option<egui::TextureHandle>,
    pub cookie_input: String,
    pub cookie_submit: bool,
    /// QQ / Kugou / Qishui cookie box (per-platform text, original
    /// `#qq-cookie-input`).
    pub provider_cookie_input: String,
    /// A per-provider cookie was submitted; the app routes it by
    /// [`Self::login_provider`].
    pub provider_cookie_submit: bool,
    pub cover_texture: Option<egui::TextureHandle>,
    /// Listening stats for the home card (seconds today, songs today).
    pub listen_today_secs: u32,
    pub listen_today_count: u32,
    pub listen_last_artist: Option<String>,
    pub shelf: ShelfState,
    // -- animation state ----------------------------------------------------
    /// Home dashboard fade / slide / scale (0 = hidden, 1 = settled).
    pub home_mix: Animated,
    /// Player bar reveal, rising from the bottom edge.
    pub player_mix: Animated,
    pub playlist_mix: Animated,
    pub fx_mix: Animated,
    /// Login panel (and backdrop) mixes; the mask opens a little faster than
    /// the panel, matching the GSAP modal timeline.
    pub login_mix: Animated,
    pub login_mask_mix: Animated,
    /// Top chrome fade (search bar + mode tabs) when entering immersive mode.
    pub search_mix: Animated,
    /// Active lyric line crossfade.
    pub lyric_mix: Animated,
    /// Lyric stage fade-in/out.
    pub lyric_stage_mix: Animated,
    pub lyric_prev: Option<usize>,
    /// Wall clock when the current toast appeared (drives its fade in/out).
    pub toast_start: f64,
    lyric_seen: usize,
    first_frame: bool,
    now: f64,
}

impl Default for UiState {
    fn default() -> Self {
        Self::new()
    }
}

/// Deterministic demo queue for CI screenshots; release builds never seed
/// this (the daily mix fills the queue instead).
pub fn demo_tracks() -> Vec<DemoTrack> {
    vec![
        DemoTrack::new("Burning Man", "Patterns", 230, 0.92),
        DemoTrack::new("城外月光", "蓝心慈Cariny", 254, 0.58),
        DemoTrack::new("01 No doubt", "Naoki Sato", 198, 0.72),
        DemoTrack::new("世纪末寂夜", "icyball 冰球乐团", 242, 0.63),
        DemoTrack::new("卸载", "杨默依Moi", 208, 0.80),
    ]
}

impl UiState {
    pub fn new() -> Self {
        Self {
            home: true,
            diy: false,
            playing: false,
            progress: 0.24,
            volume: 0.72,
            liked: false,
            search: String::new(),
            search_focus: false,
            search_mode: 0,
            search_results: false,
            search_history: Vec::new(),
            playlist_open: false,
            fx_open: false,
            fx_pinned: false,
            mini_queue_at: 0.0,
            foryou_offset: 0,
            auto_hide_controls: false,
            controls_hidden: false,
            controls_awake_at: 0.0,
            playlist_tab: 0,
            fx_tab: 0,
            selected_preset: 0,
            cuefield: false,
            fx: FxSettings::default(),
            glass_panels: Vec::new(),
            active: 0,
            // Release builds start with an empty queue; the daily mix fills
            // it at startup. CI screenshots seed demo tracks explicitly via
            // AppCore::seed_demo_queue.
            queue: Vec::new(),
            quote_index: 0,
            toast: None,
            update_available: None,
            update_checking: false,
            update_checked: false,
            update_note: None,
            update_check_request: false,
            update_open_request: false,
            update_toast: false,
            volume_open: false,
            immersive: false,
            fullscreen: false,
            desktop_lyrics: false,
            lyrics: Vec::new(),
            lyric_index: 0,
            lyrics_active: false,
            lyrics_3d_active: false,
            seek_active: false,
            seek_drag: false,
            play_mode: 0,
            shuffle_order: Vec::new(),
            shuffle_pos: 0,
            queue_shuffle_request: false,
            covers: std::collections::HashMap::new(),
            cover_requests: Vec::new(),
            mini_queue_open: false,
            search_anim_at: 0.0,
            search_anim_len: 0,
            playlist_rows_at: 0.0,
            guide_step: None,
            guide_seen: false,
            guide_started_at: 0.0,
            guide_step_index: usize::MAX,
            pointer_over_ui: false,
            drag_hover: false,
            btn_fx: std::collections::HashMap::new(),
            pulses: Vec::new(),
            mode_pop_at: 0.0,
            fx_peek_enter_at: 0.0,
            fx_peek_leave_at: 0.0,
            search_peek_enter_at: 0.0,
            search_peek_leave_at: 0.0,
            hot_rects: Vec::new(),
            lyric_timing_offset: 0.0,
            lyric_timing_open: false,
            search_submit: false,
            search_loading: false,
            track_loading: false,
            quality_label: None,
            daily_request: false,
            daily_loading: false,
            daily_tracks: Vec::new(),
            daily_play_request: None,
            quote: None,
            account_nickname: None,
            account_avatar: None,
            account_vip: false,
            trial_track: None,
            search_done: false,
            play_toggle_request: false,
            account_refresh_request: false,
            logout_armed_at: None,
            logout_request: false,
            accounts: Vec::new(),
            account_switch_request: None,
            search_scroll: 0.0,
            search_scroll_target: 0.0,
            daily_quiet: false,
            account_announced: false,
            search_tracks: Vec::new(),
            play_request: None,
            login_open: false,
            login_requested: false,
            login_status: String::new(),
            login_ok: false,
            login_provider: 0,
            login_mode: 0,
            login_connected: false,
            login_connected_providers: [false; 4],
            qr_texture: None,
            cookie_input: String::new(),
            cookie_submit: false,
            provider_cookie_input: String::new(),
            provider_cookie_submit: false,
            cover_texture: None,
            listen_today_secs: 0,
            listen_today_count: 0,
            listen_last_artist: None,
            shelf: ShelfState::new(),
            home_mix: Animated::new(1.0),
            player_mix: Animated::new(1.0),
            playlist_mix: Animated::new(0.0),
            fx_mix: Animated::new(0.0),
            login_mix: Animated::new(0.0),
            login_mask_mix: Animated::new(0.0),
            search_mix: Animated::new(1.0),
            lyric_mix: Animated::new(1.0),
            lyric_stage_mix: Animated::new(0.0),
            lyric_prev: None,
            toast_start: 0.0,
            lyric_seen: 0,
            first_frame: true,
            now: 0.0,
        }
    }

    pub fn set_now(&mut self, now: f64) {
        self.now = now;
    }

    /// Current shell clock (egui time, seconds).
    pub fn now(&self) -> f64 {
        self.now
    }

    pub fn toast(&mut self, msg: impl Into<String>) {
        // Keep the fade-in clock when a toast is already fully visible so a
        // rapid sequence of messages doesn't flicker; restart it when the old
        // toast is fading out (or there is none).
        let keep_visible = self
            .toast
            .as_ref()
            .map(|(_, until)| (until - self.now) > TOAST_OUT_S)
            .unwrap_or(false);
        if !keep_visible {
            self.toast_start = self.now;
        }
        // Any regular message replaces the clickable update notice.
        self.update_toast = false;
        self.toast = Some((msg.into(), self.now + 2.6));
    }

    /// Show the "发现新版本" toast; clicking it opens the releases page.
    pub fn toast_update(&mut self, msg: impl Into<String>) {
        self.toast(msg);
        self.update_toast = true;
    }

    /// Replay the shell entrance: the home dashboard settles in and the
    /// player bar rises from the bottom. The host (splash hand-off) may call
    /// this once after the scene splash ends. Headless captures never call
    /// this, so their first frame snaps straight to the settled state.
    pub fn play_entrance(&mut self) {
        self.first_frame = false;
        self.home_mix.snap(0.0);
        self.home_mix.set(if self.home { 1.0 } else { 0.0 }, HOME_OPEN_S);
        self.player_mix.snap(0.0);
        self.player_mix.set(1.0, PLAYER_OPEN_S);
    }

    /// Drive every global transition once per frame.
    fn advance_animations(&mut self, dt: f32, first: bool) {
        let dt = dt.clamp(0.0, 0.05);

        // Home dashboard: 720ms cubic-bezier(.16, 1, .3, 1) in the original.
        let home_target = if self.home { 1.0 } else { 0.0 };
        let home_dur = if self.home { HOME_OPEN_S } else { HOME_CLOSE_S };
        self.home_mix.set(home_target, home_dur);
        if first {
            self.home_mix.snap(home_target);
        } else {
            self.home_mix.update(dt, Easing::Bezier16_1_3_1);
        }

        // Player bar stays visible across home and the player stage; the mix
        // is the entrance/exit that rises it from the bottom edge.
        self.player_mix.set(1.0, PLAYER_OPEN_S);
        if first {
            self.player_mix.snap(1.0);
        } else {
            self.player_mix.update(dt, Easing::Bezier16_1_3_1);
        }

        // Playlist panel.
        let playlist_target = if self.playlist_open { 1.0 } else { 0.0 };
        let playlist_dur = if self.playlist_open {
            PLAYLIST_OPEN_S
        } else {
            PLAYLIST_CLOSE_S
        };
        if playlist_target > 0.5 && self.playlist_mix.value() < 0.05 {
            // Fresh open: restart the queue-row stagger clock.
            self.playlist_rows_at = self.now;
        }
        self.playlist_mix.set(playlist_target, playlist_dur);
        if first {
            self.playlist_mix.snap(playlist_target);
        } else {
            self.playlist_mix.update(dt, Easing::Bezier16_1_3_1);
        }

        // FX console.
        let fx_target = if self.fx_open { 1.0 } else { 0.0 };
        let fx_dur = if self.fx_open { FX_OPEN_S } else { FX_CLOSE_S };
        self.fx_mix.set(fx_target, fx_dur);
        if first {
            self.fx_mix.snap(fx_target);
        } else {
            let curve = if self.fx_open {
                Easing::Bezier16_1_3_1
            } else {
                // `fx-panel-out .26s cubic-bezier(.5,0,.7,1)`.
                Easing::Bezier5_0_7_1
            };
            self.fx_mix.update(dt, curve);
        }

        // Login modal: mask and panel run on slightly different timings.
        let login_target = if self.login_open { 1.0 } else { 0.0 };
        let mask_dur = if self.login_open {
            LOGIN_MASK_OPEN_S
        } else {
            LOGIN_MASK_CLOSE_S
        };
        let panel_dur = if self.login_open {
            LOGIN_PANEL_OPEN_S
        } else {
            LOGIN_PANEL_CLOSE_S
        };
        self.login_mask_mix.set(login_target, mask_dur);
        self.login_mix.set(login_target, panel_dur);
        if first {
            self.login_mask_mix.snap(login_target);
            self.login_mix.snap(login_target);
        } else {
            let mask_curve = if self.login_open {
                Easing::OutCubic
            } else {
                Easing::InOutCubic
            };
            let panel_curve = if self.login_open {
                // Original panel entrance is `expo.out`.
                Easing::OutExpo
            } else {
                Easing::InCubic
            };
            self.login_mask_mix.update(dt, mask_curve);
            self.login_mix.update(dt, panel_curve);
        }

        // Search chrome: always visible on the home dashboard; on the stage
        // it peeks in when the pointer reaches the top 66px band or hovers
        // the bar, and retracts 170 ms after the pointer leaves.
        let search_target = if self.immersive {
            0.0
        } else if self.home {
            1.0
        } else if self.search_peek_enter_at > 0.0
            && self.now < self.search_peek_leave_at
        {
            1.0
        } else {
            0.0
        };
        let search_dur = if self.immersive {
            SEARCH_CLOSE_S
        } else {
            SEARCH_OPEN_S
        };
        self.search_mix.set(search_target, search_dur);
        if first {
            self.search_mix.snap(search_target);
        } else {
            self.search_mix.update(dt, Easing::Bezier2_8_2_1);
        }

        // Lyric stage fade.
        let stage_target = if !self.home && self.lyrics_active && !self.lyrics.is_empty() {
            1.0
        } else {
            0.0
        };
        let stage_dur = if stage_target > 0.5 {
            LYRIC_STAGE_OPEN_S
        } else {
            LYRIC_STAGE_CLOSE_S
        };
        self.lyric_stage_mix.set(stage_target, stage_dur);
        if first {
            self.lyric_stage_mix.snap(stage_target);
        } else {
            self.lyric_stage_mix.update(dt, Easing::OutCubic);
        }

        // Active lyric line: 0.22s crossfade whenever the index advances.
        if first {
            self.lyric_seen = self.lyric_index;
            self.lyric_prev = None;
            self.lyric_mix.snap(1.0);
        } else {
            if self.lyric_index != self.lyric_seen {
                self.lyric_prev = Some(self.lyric_seen);
                self.lyric_seen = self.lyric_index;
                self.lyric_mix.snap(0.0);
                self.lyric_mix.set(1.0, LYRIC_LINE_S);
            }
            self.lyric_mix.update(dt, Easing::OutCubic);
        }
    }

    fn active_track(&self) -> &DemoTrack {
        if self.queue.is_empty() {
            static EMPTY: std::sync::OnceLock<DemoTrack> = std::sync::OnceLock::new();
            return EMPTY.get_or_init(|| DemoTrack::new("未播放", "从每日推荐或搜索开始", 1, 0.55));
        }
        &self.queue[self.active.min(self.queue.len() - 1)]
    }

    pub fn next_track(&mut self) {
        if self.queue.is_empty() {
            return;
        }
        // Shuffle mode walks its own one-time permutation
        // (`reorderQueueForShufflePlaybackOrder`) instead of re-rolling per
        // track, so every song plays exactly once per cycle.
        if self.play_mode == 1 && self.shuffle_order.len() == self.queue.len() {
            self.shuffle_pos = (self.shuffle_pos + 1) % self.shuffle_order.len();
            self.active = self.shuffle_order[self.shuffle_pos];
        } else {
            self.active = (self.active + 1) % self.queue.len();
        }
        self.progress = 0.0;
        self.playing = true;
        self.home = false;
    }

    pub fn prev_track(&mut self) {
        if self.queue.is_empty() {
            return;
        }
        if self.play_mode == 1 && self.shuffle_order.len() == self.queue.len() {
            self.shuffle_pos =
                (self.shuffle_pos + self.shuffle_order.len() - 1) % self.shuffle_order.len();
            self.active = self.shuffle_order[self.shuffle_pos];
        } else {
            self.active = (self.active + self.queue.len() - 1) % self.queue.len();
        }
        self.progress = 0.0;
        self.playing = true;
        self.home = false;
    }

    /// Rebuilds the shuffle permutation with the current track first, the rest
    /// shuffled with a cheap xorshift (deterministic per call is fine — this
    /// runs on user actions, not per frame).
    pub fn rebuild_shuffle_order(&mut self) {
        let n = self.queue.len();
        let mut order: Vec<usize> = (0..n).collect();
        let mut seed = self
            .now
            .to_bits()
            .wrapping_mul(0x9e3779b97f4a7c15)
            .max(1);
        for i in (1..n).rev() {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let j = (seed % (i as u64 + 1)) as usize;
            order.swap(i, j);
        }
        // Current track first: find it and rotate to the front, then record
        // its position as the cursor.
        if let Some(pos) = order.iter().position(|&i| i == self.active) {
            order.swap(0, pos);
        }
        self.shuffle_order = order;
        self.shuffle_pos = 0;
    }
}

/// Requests a liquid-glass surface for this frame. Panels are composited by
/// the scene callback, which samples the blurred 3D backdrop; `ui::draw` fills
/// `UiState::glass_panels` and `AppCore` hands the list to the next frame's
/// scene callback (egui paints the callback before the 2D chrome). The rect is
/// in window points.
///
/// `soft` adds a wide Gaussian-like backdrop blur (`0` keeps the sharp
/// SVG-filter refraction the player bar and search box use), `rim` scales the
/// inset white highlight and `opacity` is the whole-element alpha.
#[allow(clippy::too_many_arguments)]
pub fn glass(
    s: &mut UiState,
    rect: Rect,
    radius: f32,
    wash: [f32; 4],
    saturate: f32,
    brightness: f32,
    rim: f32,
    soft: f32,
    opacity: f32,
) {
    if rect.width() < 2.0
        || rect.height() < 2.0
        || opacity <= 0.004
        || (wash[3] <= 0.002 && rim <= 0.002)
    {
        return;
    }
    // `fx.controlGlassChromaticOffset / 140 * 22` (original
    // `applyControlGlassChromaticOffsetToFilter`).
    let chroma = (s.fx.glass_chroma.clamp(30.0, 140.0) / 140.0) * 22.0;
    s.glass_panels.push(mr_scene::GlassPanel {
        rect: [rect.left(), rect.top(), rect.width(), rect.height()],
        radius,
        chroma,
        saturate,
        brightness,
        wash,
        rim,
        soft,
        opacity,
    });
}

pub fn draw(ui: &mut egui::Ui, s: &mut UiState) {
    s.set_now(ui.input(|i| i.time));
    s.glass_panels.clear();
    let dt = anim::frame_dt(ui);
    let first = std::mem::replace(&mut s.first_frame, false);
    // The first frame snaps every mix to its current target so the headless
    // screenshot tool (three warm-up frames at large time jumps) captures the
    // settled state; from then on every change eases with the original
    // durations.
    s.advance_animations(dt, first);

    let full = ui.max_rect();
    let painter = ui.painter().clone();
    let now = s.now;
    s.hot_rects.clear();
    s.drag_hover = !ui.input(|i| i.raw.hovered_files.is_empty());

    // Right-click on the empty canvas toggles the playlist shelf. Registered
    // before every other widget so controls keep priority for the click.
    if !s.login_open && interact(ui, full, "canvas", Sense::click()).secondary_clicked() {
        s.shelf.toggle();
    }

    // Home dashboard: fade + translateY(18px -> 0) + scale(.985 -> 1).
    let home_mix = s.home_mix.value();
    if home_mix > 0.01 {
        let scale = 0.992 + 0.008 * home_mix;
        let home_full = Rect::from_center_size(
            full.center() + Vec2::new(0.0, 18.0 * (1.0 - home_mix)),
            full.size() * scale,
        );
        let p = painter_alpha(&painter, home_mix);
        let home_enabled = s.home && home_mix > 0.6;
        draw_home(ui, &p, s, home_full, home_enabled);
    }

    // Idle hint on the empty stage (original `#hint`): centred, faint,
    // letterspaced; fades out once playback starts.
    if !s.home && !s.playing {
        let a = (1.0 - s.player_mix.value() * 0.0).clamp(0.0, 1.0);
        text_c(
            &painter,
            Pos2::new(full.center().x, full.center().y + 180.0),
            "M I N E R A D I O",
            13.0,
            Color32::from_rgba_unmultiplied(255, 255, 255, (46.0 * a) as u8),
        );
        text_c(
            &painter,
            Pos2::new(full.center().x, full.center().y + 204.0),
            "搜索一首歌，开始你的视觉电台",
            10.0,
            Color32::from_rgba_unmultiplied(255, 255, 255, (26.0 * a) as u8),
        );
    }

    let lyrics_stage = s.lyric_stage_mix.value();
    if !s.lyrics_3d_active && !s.lyrics.is_empty() && lyrics_stage > 0.01 {
        let p = painter_alpha(&painter, lyrics_stage);
        draw_lyrics(&p, s, full, now);
    }

    if s.search_mix.value() > 0.01 {
        draw_search(ui, &painter, s, full);
    }
    draw_top_right(ui, &painter, s, full);
    draw_titlebar(ui, &painter, s, full);

    let player_mix = s.player_mix.value();
    if player_mix > 0.01 {
        let p = painter_alpha(&painter, player_mix);
        draw_player(ui, &p, s, full, player_mix);
    }

    draw_fx_fab(ui, &painter, s, full);
    let playlist_mix = s.playlist_mix.value();
    if s.playlist_open || playlist_mix > 0.01 {
        draw_playlist_panel(ui, &painter, s, full, playlist_mix);
    }
    let fx_mix = s.fx_mix.value();
    if s.fx_open || fx_mix > 0.01 {
        draw_fx_panel(ui, &painter, s, full, fx_mix);
    }
    if player_mix > 0.5 && s.lyric_timing_open {
        draw_lyric_timing_popover(ui, &painter, s, full);
    }
    shelf::draw(ui, &painter, &mut s.shelf, full);
    if s.shelf.open && s.shelf.open_mix() > 0.01 {
        s.hot_rects.push(s.shelf.last_rail);
    }
    let login_mix = s.login_mix.value();
    let login_mask = s.login_mask_mix.value();
    if s.login_open || login_mix > 0.01 || login_mask > 0.01 {
        draw_login_modal(ui, &painter, s, full, login_mix, login_mask);
    }

    tick_pulses(s, &painter);
    draw_thumb(ui, &painter, s, full);
    draw_trial_banner(ui, &painter, s, full);
    draw_toast(ui, &painter, s, full);
    draw_drop_overlay(&painter, s, full);
    draw_guide(ui, &painter, s, full);

    // Which regions swallow the scene wheel zoom (original isPointerOverUi).
    let pointer = ui.input(|i| i.pointer.hover_pos());
    // Top hot band: y < 66px or hovering the search cluster / its drop-down.
    let search_hover = pointer
        .map(|p| {
            p.y < 66.0
                || Rect::from_min_size(
                    Pos2::new(full.center().x - SEARCH_W.min(full.width() - 56.0) * 0.5 - 12.0, full.top() + 24.0),
                    Vec2::new(SEARCH_W.min(full.width() - 56.0) + 100.0, SEARCH_H + 24.0),
                )
                .expand(24.0)
                .contains(p)
                || (s.search_results
                    && Rect::from_min_max(
                        Pos2::new(full.center().x - SEARCH_W.min(full.width() - 56.0) * 0.5, full.top() + 90.0),
                        Pos2::new(full.center().x + SEARCH_W.min(full.width() - 56.0) * 0.5, full.top() + 460.0),
                    )
                    .expand(42.0)
                    .contains(p))
        })
        .unwrap_or(false);
    if search_hover || s.search_focus || s.search_results {
        if s.search_peek_enter_at <= 0.0 {
            s.search_peek_enter_at = s.now;
        }
        s.search_peek_leave_at = s.now + 0.17;
    } else if s.search_peek_leave_at > 0.0 && s.now > s.search_peek_leave_at {
        s.search_peek_enter_at = 0.0;
        s.search_peek_leave_at = 0.0;
    }
    s.pointer_over_ui = match pointer {
        Some(p) => s.hot_rects.iter().any(|r| r.contains(p)),
        None => false,
    };

    // Local keyboard shortcuts (original
    // `10-shell/01-viewport-resize-shortcuts.js`): Space play/pause,
    // ←/→ prev/next, ↑/↓ volume ±0.05, F fullscreen, L lyrics, I immersive,
    // Home back to the dashboard. Suppressed while a text field has focus.
    if !ui.ctx().memory(|m| m.focused().is_some()) {
        let keys = ui.input(|i| {
            (
                i.key_pressed(egui::Key::Space),
                i.key_pressed(egui::Key::ArrowLeft),
                i.key_pressed(egui::Key::ArrowRight),
                i.key_pressed(egui::Key::ArrowUp),
                i.key_pressed(egui::Key::ArrowDown),
                i.key_pressed(egui::Key::F),
                i.key_pressed(egui::Key::L),
                i.key_pressed(egui::Key::I),
                i.key_pressed(egui::Key::Home),
            )
        });
        if keys.0 {
            s.play_toggle_request = true;
        }
        if keys.1 {
            s.prev_track();
        }
        if keys.2 {
            s.next_track();
        }
        if keys.3 {
            s.volume = (s.volume + 0.05).clamp(0.0, 1.0);
        }
        if keys.4 {
            s.volume = (s.volume - 0.05).clamp(0.0, 1.0);
        }
        if keys.5 {
            s.fullscreen = !s.fullscreen;
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Fullscreen(s.fullscreen));
        }
        if keys.6 {
            s.desktop_lyrics = !s.desktop_lyrics;
        }
        if keys.7 {
            s.immersive = !s.immersive;
        }
        if keys.8 {
            s.home = true;
            s.search_results = false;
        }
    }

    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        if s.guide_step.is_some() {
            // Escape leaves the guide (counts as seen, like 跳过).
            s.guide_step = None;
            s.guide_seen = true;
        } else if s.shelf.on_escape() {
            // The shelf eats Escape to close its detail panel first, then
            // the shelf itself.
        } else if s.fx_open {
            s.fx_open = false;
            s.fx_pinned = false;
        } else if s.playlist_open {
            s.playlist_open = false;
        } else if s.search_results {
            s.search_results = false;
        }
    }
}

// ---------------------------------------------------------------------------
// palette / drawing helpers
// ---------------------------------------------------------------------------

fn ink() -> Color32 {
    Color32::from_rgb(232, 236, 239)
}
fn muted() -> Color32 {
    Color32::from_rgb(138, 144, 153)
}
fn home_accent() -> Color32 {
    Color32::from_rgb(0, 245, 212)
}
fn champagne() -> Color32 {
    Color32::from_rgb(244, 210, 138)
}
fn white_a(a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(255, 255, 255, a)
}
fn black_a(a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(0, 0, 0, a)
}
fn corner(r: u8) -> CornerRadius {
    CornerRadius::same(r)
}

fn source_color(source: &str) -> Color32 {
    match source {
        "QQ" => Color32::from_rgb(0, 245, 212),
        "KG" => Color32::from_rgb(115, 167, 255),
        "QS" => Color32::from_rgb(69, 214, 143),
        "LOCAL" => Color32::from_rgb(157, 184, 207),
        _ => Color32::from_rgb(217, 91, 103),
    }
}

fn hsv(hue: f32, sat: f32, val: f32) -> Color32 {
    let h = (hue.fract() + 1.0).fract() * 6.0;
    let i = h.floor() as i32;
    let f = h - i as f32;
    let p = val * (1.0 - sat);
    let q = val * (1.0 - sat * f);
    let t = val * (1.0 - sat * (1.0 - f));
    let (r, g, b) = match i.rem_euclid(6) {
        0 => (val, t, p),
        1 => (q, val, p),
        2 => (p, val, t),
        3 => (p, q, val),
        4 => (t, p, val),
        _ => (val, p, q),
    };
    Color32::from_rgb(
        (r.clamp(0.0, 1.0) * 255.0) as u8,
        (g.clamp(0.0, 1.0) * 255.0) as u8,
        (b.clamp(0.0, 1.0) * 255.0) as u8,
    )
}

fn panel(painter: &egui::Painter, rect: Rect, radius: u8, fill: Color32) {
    for i in 0..4 {
        let r = rect.expand(i as f32 * 2.0 + 1.0);
        painter.rect_filled(r, corner(radius), black_a(10));
    }
    painter.rect_filled(rect, corner(radius), fill);
    painter.rect_stroke(
        rect,
        corner(radius),
        Stroke::new(1.0, white_a(20)),
        StrokeKind::Inside,
    );
    painter.line_segment(
        [
            Pos2::new(rect.left() + radius as f32, rect.top() + 1.0),
            Pos2::new(rect.right() - radius as f32, rect.top() + 1.0),
        ],
        Stroke::new(1.0, white_a(16)),
    );
}

/// Full-screen click catcher for floating panels: returns true when the user
/// clicked outside `panel_rect` (caller closes the panel). Registering this
/// after the base UI also stops clicks from falling through to the controls
/// underneath the panel; the absorb pad over the panel keeps its own empty
/// areas inert.
fn outside_click(ui: &mut egui::Ui, full: Rect, panel_rect: Rect, id: &str) -> bool {
    let outside = interact(ui, full, &format!("{id}-outside"), Sense::click());
    let _absorb = interact(ui, panel_rect, &format!("{id}-absorb"), Sense::click());
    outside.clicked()
}

fn interact(ui: &mut egui::Ui, rect: Rect, id: &str, sense: Sense) -> egui::Response {
    ui.interact(rect, egui::Id::new(("mineradio", id)), sense)
}

/// Like [`interact`], but a disabled widget only senses hover so it cannot
/// steal clicks while it is fading away.
fn interact_enabled(
    ui: &mut egui::Ui,
    rect: Rect,
    id: &str,
    sense: Sense,
    enabled: bool,
) -> egui::Response {
    let sense = if enabled { sense } else { Sense::hover() };
    interact(ui, rect, id, sense)
}

/// Smoothed hover amount in `0..=1` for a widget. Uses egui's own animation
/// manager (per-widget id) with the original `.14s` hover fade.
fn hover_anim(ui: &egui::Ui, resp: &egui::Response, secs: f32) -> f32 {
    ui.ctx().animate_bool_with_time_and_easing(
        resp.id.with("hover"),
        resp.hovered(),
        secs,
        anim::ease_out_cubic,
    )
}

fn hover_amount(ui: &egui::Ui, resp: &egui::Response) -> f32 {
    hover_anim(ui, resp, HOVER_S)
}

/// Smoothed pressed amount (`1` while held, `0` otherwise).
fn press_amount(ui: &egui::Ui, resp: &egui::Response) -> f32 {
    ui.ctx().animate_bool_with_time_and_easing(
        resp.id.with("press"),
        resp.is_pointer_button_down_on(),
        PRESS_S,
        anim::ease_out_cubic,
    )
}

/// Release-flick magnitude: |rot| / 0.087 in 0..1 (used to swell the icon
/// briefly while it swings back).
fn fx_press_icon(icon_rot: f32) -> f32 {
    (icon_rot.abs() / 0.087).clamp(0.0, 1.0)
}

/// Stable `'static` key for a player-bar control id.
fn name_id(name: &str) -> &'static str {
    match name {
        "mode" => "mode",
        "cuefield" => "cuefield",
        "prev" => "prev",
        "play" => "play",
        "next" => "next",
        "list" => "list",
        _ => "other",
    }
}

/// Advances one player-bar control's composite feedback and returns
/// `(lift_px, scale, press, icon_rot)` (original `control-glass-animations`:
/// hover y-2 scale 1.08 / .20s, press scale .90 / .10s, release
/// back.out(1.9) / .24s, icon flick -5deg elastic).
fn ctrl_fx(s: &mut UiState, ui: &egui::Ui, resp: &egui::Response, id: &'static str, is_play: bool) -> (f32, f32, f32, f32) {
    let dt = anim::frame_dt(ui);
    let fx = s.btn_fx.entry(id).or_default();
    let hover_t = if resp.hovered() { 1.0 } else { 0.0 };
    let press_t = if resp.is_pointer_button_down_on() { 1.0 } else { 0.0 };
    let rate_h = 1.0 - (-dt / if hover_t > fx.hover { 0.070 } else { 0.090 }).exp();
    let rate_p = 1.0 - (-dt / if press_t > fx.press { 0.035 } else { 0.085 }).exp();
    fx.hover += (hover_t - fx.hover) * rate_h;
    let was_pressed = fx.press > 0.25;
    fx.press += (press_t - fx.press) * rate_p;
    // Release flick: the icon swings -5deg and settles elastically.
    if was_pressed && press_t < 0.5 {
        fx.icon_rot = -0.087;
    }
    fx.icon_rot *= (-dt / 0.11).exp();
    let lift = 2.0 * fx.hover;
    let scale = 1.0 + if is_play { 0.012 * fx.hover } else { 0.08 * fx.hover } - 0.10 * fx.press;
    (lift, scale, fx.press, fx.icon_rot)
}

/// Advances the one-shot pulse rings (expanding, fading stroke).
fn tick_pulses(s: &mut UiState, painter: &egui::Painter) {
    let now = s.now;
    s.pulses.retain(|p| now - p.started < p.secs);
    for p in &s.pulses {
        let t = ((now - p.started) / p.secs).clamp(0.0, 1.0) as f32;
        let e = anim::ease_out_cubic(t);
        let r = p.radius + 18.0 * e;
        let a = (0.34 * (1.0 - t)) * 255.0;
        let col = Color32::from_rgba_unmultiplied(p.color.r(), p.color.g(), p.color.b(), a as u8);
        painter.circle_stroke(p.center, r, Stroke::new(2.0, col));
    }
}

/// Blend two colours (including alpha) in `0..=1` space.
fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_unmultiplied(
        f(a.r(), b.r()),
        f(a.g(), b.g()),
        f(a.b(), b.b()),
        f(a.a(), b.a()),
    )
}

/// Clone a painter with a global alpha multiplier. Used to fade whole panels
/// and the home dashboard without touching every individual colour.
fn painter_alpha(painter: &egui::Painter, opacity: f32) -> egui::Painter {
    let mut p = painter.clone();
    p.multiply_opacity(opacity.clamp(0.0, 1.0));
    p
}

/// Lift a rect by `lift` pixels and scale it around its (lifted) centre.
fn lift_scale(rect: Rect, lift: f32, scale: f32) -> Rect {
    Rect::from_center_size(
        rect.center() - Vec2::new(0.0, lift),
        rect.size() * scale,
    )
}

fn hover_bg(ui: &egui::Ui, painter: &egui::Painter, rect: Rect, radius: u8, resp: &egui::Response) {
    let h = hover_amount(ui, resp);
    if h > 0.005 {
        painter.rect_filled(rect, corner(radius), white_a((16.0 * h).round() as u8));
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
}

fn truncate(text: &str, max_px: f32, font_size: f32) -> String {
    let mut out = String::new();
    let mut w = 0.0;
    for ch in text.chars() {
        let cw = if (ch as u32) > 0x2e80 {
            font_size
        } else if ch == ' ' {
            font_size * 0.30
        } else {
            font_size * 0.56
        };
        if w + cw > max_px {
            out.push('…');
            break;
        }
        w += cw;
        out.push(ch);
    }
    out
}

fn text_l(
    painter: &egui::Painter,
    pos: Pos2,
    text: impl ToString,
    size: f32,
    color: Color32,
) -> Rect {
    painter.text(pos, Align2::LEFT_CENTER, text, FontId::proportional(size), color)
}

fn text_c(
    painter: &egui::Painter,
    pos: Pos2,
    text: impl ToString,
    size: f32,
    color: Color32,
) -> Rect {
    painter.text(pos, Align2::CENTER_CENTER, text, FontId::proportional(size), color)
}

fn text_r(
    painter: &egui::Painter,
    pos: Pos2,
    text: impl ToString,
    size: f32,
    color: Color32,
) -> Rect {
    painter.text(pos, Align2::RIGHT_CENTER, text, FontId::proportional(size), color)
}

fn pill(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    rect: Rect,
    label: &str,
    id: &str,
    active: bool,
    enabled: bool,
) -> egui::Response {
    let resp = interact_enabled(ui, rect, id, Sense::click(), enabled);
    let h = hover_amount(ui, &resp);
    let fill = if active {
        Color32::from_rgba_unmultiplied(255, 255, 255, 30)
    } else {
        white_a((9.0 + 7.0 * h).round() as u8)
    };
    painter.rect_filled(rect, corner(9), fill);
    if active {
        painter.rect_stroke(
            rect,
            corner(9),
            Stroke::new(1.0, white_a(40)),
            StrokeKind::Inside,
        );
    } else if h > 0.01 {
        painter.rect_stroke(
            rect,
            corner(9),
            Stroke::new(1.0, white_a((20.0 * h) as u8)),
            StrokeKind::Inside,
        );
    }
    let col = if active {
        ink()
    } else {
        lerp_color(muted(), ink(), h)
    };
    text_c(painter, rect.center(), label, 11.0, col);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// Paints a track's real cover when the texture cache has it, otherwise the
/// hue placeholder; pushes the URL into `cover_requests` so the app fetches
/// it. Rounded corners are real texture clipping (the original CSS
/// `border-radius` on card art), not just a rounded stroke.
fn track_art(
    ui: &egui::Ui,
    painter: &egui::Painter,
    s: &mut UiState,
    rect: Rect,
    track: &DemoTrack,
    radius: u8,
) {
    if let Some(url) = &track.cover_url {
        if let Some(tex) = s.covers.get(url) {
            rounded_texture(ui, tex, rect, radius);
            return;
        }
        if !s.cover_requests.iter().any(|u| u == url) {
            s.cover_requests.push(url.clone());
        }
    }
    cover_art(painter, rect, track.hue, radius);
}

fn rounded_texture(ui: &egui::Ui, tex: &egui::TextureHandle, rect: Rect, radius: u8) {
    let image = egui::Image::new(egui::load::SizedTexture::new(tex.id(), rect.size()))
        .corner_radius(corner(radius))
        .tint(Color32::WHITE);
    image.paint_at(ui, rect);
}

fn cover_art(painter: &egui::Painter, rect: Rect, hue: f32, radius: u8) {
    painter.rect_filled(rect, corner(radius), hsv(hue, 0.45, 0.10));
    // Soft two-tone gradient bands, then a "moon" and a rim.
    let steps = 14;
    for i in 0..steps {
        let t = i as f32 / (steps - 1) as f32;
        let band = Rect::from_min_max(
            Pos2::new(rect.left(), rect.top() + rect.height() * t),
            Pos2::new(rect.right(), rect.top() + rect.height() * (t + 1.0 / steps as f32) + 1.0),
        );
        let col = hsv(hue + 0.10 * t, 0.72, 0.10 + 0.42 * (1.0 - (t - 0.55).abs()));
        painter.rect_filled(band, corner(0), Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), 160));
    }
    let c = rect.center();
    let r = rect.width().min(rect.height()) * 0.30;
    painter.circle_filled(c + Vec2::new(-r * 0.15, -r * 0.10), r, hsv(hue + 0.45, 0.30, 0.92));
    painter.circle_filled(c + Vec2::new(-r * 0.05, -r * 0.02), r * 0.82, hsv(hue + 0.10, 0.55, 0.28));
    painter.rect_stroke(rect, corner(radius), Stroke::new(1.0, white_a(26)), StrokeKind::Inside);
}

fn window_button(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    rect: Rect,
    id: &str,
    kind: u8,
    danger: bool,
) -> egui::Response {
    let resp = interact(ui, rect, id, Sense::click());
    let h = hover_amount(ui, &resp);
    // `.desktop-window-btn`: a resting `rgba(4,8,10,.42)` pill, lifting 1 px
    // and warming to champagne on hover; close turns red.
    let lift = rect.translate(Vec2::new(0.0, -1.0 * h));
    painter.rect_filled(lift, corner(10), Color32::from_rgba_unmultiplied(4, 8, 10, 107));
    if h > 0.005 {
        let fill = if danger {
            Color32::from_rgba_unmultiplied(255, 86, 100, (219.0 * h) as u8)
        } else {
            Color32::from_rgba_unmultiplied(244, 210, 138, (36.0 * h) as u8)
        };
        painter.rect_filled(lift, corner(10), fill);
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let c = lift.center();
    let col = if danger {
        lerp_color(Color32::from_rgba_unmultiplied(224, 250, 255, 184), Color32::WHITE, h)
    } else if h > 0.005 {
        lerp_color(
            Color32::from_rgba_unmultiplied(224, 250, 255, 184),
            Color32::from_rgb(255, 241, 189),
            h,
        )
    } else {
        Color32::from_rgba_unmultiplied(224, 250, 255, 184)
    };
    match kind {
        0 => {
            painter.line_segment([c + Vec2::new(-4.0, 0.0), c + Vec2::new(4.0, 0.0)], Stroke::new(1.2, col));
        }
        1 => {
            painter.rect_stroke(
                Rect::from_center_size(c, Vec2::splat(8.0)),
                corner(1),
                Stroke::new(1.1, col),
                StrokeKind::Inside,
            );
        }
        _ => {
            painter.line_segment([c + Vec2::new(-4.0, -4.0), c + Vec2::new(4.0, 4.0)], Stroke::new(1.2, col));
            painter.line_segment([c + Vec2::new(4.0, -4.0), c + Vec2::new(-4.0, 4.0)], Stroke::new(1.2, col));
        }
    }
    resp
}

// ---------------------------------------------------------------------------
// title bar
// ---------------------------------------------------------------------------

fn draw_titlebar(ui: &mut egui::Ui, painter: &egui::Painter, s: &mut UiState, full: Rect) {
    if s.immersive {
        return;
    }
    let top = full.top();
    let right = full.right() - 10.0;
    let h = 30.0;
    let y = top + (TITLEBAR_H - h) * 0.5;

    let close = Rect::from_min_size(Pos2::new(right - 38.0, y), Vec2::new(38.0, h));
    let max = Rect::from_min_size(Pos2::new(close.left() - 38.0, y), Vec2::new(38.0, h));
    let min = Rect::from_min_size(Pos2::new(max.left() - 38.0, y), Vec2::new(38.0, h));
    let diy = Rect::from_min_size(Pos2::new(min.left() - 88.0, y), Vec2::new(78.0, h));
    let update = Rect::from_min_size(Pos2::new(diy.left() - 38.0, y), Vec2::new(30.0, 30.0));
    let help = Rect::from_min_size(Pos2::new(update.left() - 38.0, y), Vec2::new(30.0, 30.0));
    s.hot_rects.push(Rect::from_min_max(
        Pos2::new(help.left() - 4.0, top),
        Pos2::new(full.right(), top + TITLEBAR_H),
    ));

    // Drag region: everything left of the buttons.
    let drag = Rect::from_min_max(Pos2::new(full.left(), top), Pos2::new(help.left() - 8.0, top + TITLEBAR_H));
    let drag_resp = interact(ui, drag, "titlebar-drag", Sense::drag());
    if drag_resp.drag_started() {
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
    }
    if drag_resp.double_clicked() {
        s.fullscreen = !s.fullscreen;
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Fullscreen(s.fullscreen));
    }

    if window_button(ui, painter, close, "win-close", 2, true).clicked() {
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
    }
    if window_button(ui, painter, max, "win-max", 1, false).clicked() {
        s.fullscreen = !s.fullscreen;
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Fullscreen(s.fullscreen));
    }
    if window_button(ui, painter, min, "win-min", 0, false).clicked() {
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Minimized(true));
    }

    let diy_resp = interact(ui, diy, "diy", Sense::click());
    hover_bg(ui, painter, diy, 10, &diy_resp);
    let dot = if s.diy { home_accent() } else { white_a(110) };
    painter.circle_filled(Pos2::new(diy.left() + 14.0, diy.center().y), 3.2, dot);
    text_c(painter, diy.center() + Vec2::new(6.0, 0.0), "DIY", 11.0, if s.diy { ink() } else { white_a(170) });
    if diy_resp.clicked() {
        s.diy = !s.diy;
        if !s.diy {
            s.fx_open = false;
        }
        s.toast(if s.diy { "DIY 玩家模式已开启" } else { "已切回简约模式" });
    }

    let upd_resp = interact(ui, update, "update", Sense::click());
    let upd_h = hover_amount(ui, &upd_resp);
    let has_update = s.update_available.is_some();
    // Breathing clock for the "update available" halo / in-flight check.
    let pulse = (0.5 + 0.5 * (s.now as f32 * 2.4).sin()).clamp(0.0, 1.0);
    if has_update {
        // Champagne halo, echoing the original update-entry glow.
        painter.circle_filled(
            update.center(),
            14.0,
            Color32::from_rgba_unmultiplied(244, 210, 138, (30.0 + 26.0 * pulse) as u8),
        );
        painter.circle_filled(
            update.center(),
            11.5,
            Color32::from_rgba_unmultiplied(244, 210, 138, (24.0 + 22.0 * pulse) as u8),
        );
    }
    if upd_h > 0.005 {
        painter.circle_filled(update.center(), 15.0, white_a((14.0 * upd_h) as u8));
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let upd_col = if has_update {
        lerp_color(champagne(), Color32::WHITE, 0.2 + 0.4 * upd_h)
    } else if s.update_checking {
        // A check is in flight: the ring breathes while waiting.
        lerp_color(white_a(110), white_a(220), pulse)
    } else {
        white_a((120.0 + 60.0 * upd_h) as u8)
    };
    painter.circle_stroke(update.center(), 9.0, Stroke::new(1.3, upd_col));
    painter.line_segment(
        [update.center() + Vec2::new(0.0, 5.0), update.center() + Vec2::new(0.0, -4.0)],
        Stroke::new(1.3, upd_col),
    );
    painter.line_segment(
        [update.center() + Vec2::new(-3.0, -1.0), update.center() + Vec2::new(0.0, -4.0)],
        Stroke::new(1.3, upd_col),
    );
    painter.line_segment(
        [update.center() + Vec2::new(3.0, -1.0), update.center() + Vec2::new(0.0, -4.0)],
        Stroke::new(1.3, upd_col),
    );
    if upd_resp.clicked() {
        // The ring is the manual update-check trigger; the "发现新版本" toast
        // and the 系统 tab carry the "open releases" action once a newer
        // version is known.
        s.update_check_request = true;
    }

    let help_resp = interact(ui, help, "help", Sense::click());
    let help_h = hover_amount(ui, &help_resp);
    if help_h > 0.005 {
        painter.circle_filled(help.center(), 15.0, white_a((14.0 * help_h) as u8));
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let help_col = white_a((110.0 + 70.0 * help_h) as u8);
    painter.circle_stroke(help.center(), 9.0, Stroke::new(1.1, help_col));
    text_c(painter, help.center(), "?", 11.0, help_col);
    if help_resp.clicked() {
        s.guide_step = Some(0);
    }
}

// ---------------------------------------------------------------------------
// search
// ---------------------------------------------------------------------------

fn search_modes() -> [&'static str; 6] {
    ["All", "NE", "QQ", "KG", "QS", "Podcast"]
}

fn draw_search(ui: &mut egui::Ui, painter: &egui::Painter, s: &mut UiState, full: Rect) {
    let mix = s.search_mix.value();
    if mix <= 0.01 {
        s.search_focus = false;
        return;
    }
    // The search cluster fades and slides down from -12px while appearing.
    let painter = &painter_alpha(painter, mix);
    // Original: top -76px -> 24px (100px drop).
    let offset = Vec2::new(0.0, -100.0 * (1.0 - mix));
    let w = SEARCH_W.min(full.width() - 56.0);
    let rect = Rect::from_min_size(
        Pos2::new(full.center().x - w * 0.5, full.top() + 24.0),
        Vec2::new(w, SEARCH_H),
    )
    .translate(offset);
    s.hot_rects.push(rect);
    for i in 0..5 {
        painter.rect_filled(rect.expand(i as f32 * 2.5), corner(22), black_a(8));
    }
    // `#search-area.peek #search-box`: saved-panel glass, 22px radius.
    glass(s, rect, 22.0, [0.0, 0.0, 0.0, 0.10 * mix], 1.8, 1.16, mix, 0.0, mix);
    painter.rect_filled(
        rect,
        corner(22),
        Color32::from_rgba_unmultiplied(4, 6, 9, (40.0 * mix) as u8),
    );

    let icon_c = Pos2::new(rect.left() + 24.0, rect.center().y);
    painter.circle_stroke(icon_c + Vec2::new(-1.0, -1.0), 6.0, Stroke::new(1.5, white_a(130)));
    painter.line_segment(
        [icon_c + Vec2::new(3.4, 3.4), icon_c + Vec2::new(8.0, 8.0)],
        Stroke::new(1.5, white_a(130)),
    );
    // The magnifier doubles as the submit button.
    let icon_resp = interact(
        ui,
        Rect::from_center_size(icon_c, Vec2::splat(30.0)),
        "search-submit-icon",
        Sense::click(),
    );
    if icon_resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if icon_resp.clicked() && !s.search.trim().is_empty() {
        s.search_results = true;
        s.search_submit = true;
    }

    let edit_rect = Rect::from_min_max(
        Pos2::new(rect.left() + 46.0, rect.top() + 10.0),
        Pos2::new(rect.right() - 16.0, rect.bottom() - 10.0),
    );
    // egui draws the TextEdit itself, so a painter-wide opacity does not
    // reach it. Hide it only once the surrounding bar is nearly gone; while
    // fading it stays live so typing is never interrupted.
    if mix > 0.35 {
        let edit = egui::TextEdit::singleline(&mut s.search)
            .frame(
                egui::Frame::default()
                    .fill(Color32::TRANSPARENT)
                    .inner_margin(egui::Margin::ZERO),
            )
            .hint_text("搜索歌曲、歌手...")
            .text_color(ink())
            .font(FontId::proportional(13.5))
            .vertical_align(egui::Align::Center)
            .desired_width(edit_rect.width());
        let resp = ui.put(edit_rect, edit);
        s.search_focus = resp.has_focus();
        if resp.changed() {
            s.search_results = !s.search.trim().is_empty();
        }
        // egui's documented submit idiom: Enter blurs the singleline edit in
        // some versions, so accept either lost_focus or has_focus.
        let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
        if enter && (resp.has_focus() || resp.lost_focus()) && !s.search.trim().is_empty() {
            s.search_results = true;
            s.search_submit = true;
        }
    } else {
        s.search_focus = false;
    }

    // upload button
    let up = Rect::from_min_size(
        Pos2::new(rect.right() + 12.0, rect.top()),
        Vec2::new(SEARCH_H, SEARCH_H),
    );
    s.hot_rects.push(up);
    let up_resp = interact(ui, up, "upload", Sense::click());
    let up_h = hover_amount(ui, &up_resp);
    glass(s, up, 22.0, [0.0, 0.0, 0.0, 0.10 * mix], 1.8, 1.16, mix, 0.0, mix);
    painter.rect_filled(
        up,
        corner(22),
        Color32::from_rgba_unmultiplied(4, 6, 9, (40.0 * mix) as u8),
    );
    if up_h > 0.005 {
        painter.rect_filled(up, corner(22), white_a((10.0 * up_h) as u8));
    }
    if up_resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let uc = up.center();
    painter.line_segment([uc + Vec2::new(0.0, 7.0), uc + Vec2::new(0.0, -6.0)], Stroke::new(1.4, white_a(160)));
    painter.line_segment([uc + Vec2::new(-4.5, -1.5), uc + Vec2::new(0.0, -6.0)], Stroke::new(1.4, white_a(160)));
    painter.line_segment([uc + Vec2::new(4.5, -1.5), uc + Vec2::new(0.0, -6.0)], Stroke::new(1.4, white_a(160)));
    painter.line_segment([uc + Vec2::new(-8.0, 5.0), uc + Vec2::new(8.0, 5.0)], Stroke::new(1.2, white_a(90)));
    if up_resp.clicked() {
        s.toast("请拖入音频或封面文件");
    }

    // Original simple mode hides the source tabs entirely
    // (`body.simple-mode #search-mode-tabs { display:none }`).
    if s.diy && (s.search_focus || s.search_results) {
        let modes = search_modes();
        let tab_w = 54.0;
        let gap = 6.0;
        let total = tab_w * modes.len() as f32 + gap * (modes.len() - 1) as f32;
        let mut x = rect.center().x - total * 0.5;
        let y = rect.bottom() + 9.0;
        for (i, mode) in modes.iter().enumerate() {
            let r = Rect::from_min_size(Pos2::new(x, y), Vec2::new(tab_w, 24.0));
            // `.search-mode-tabs button`: `--saved-button-glass-bg` under the
            // 118/108/100-scale pill filter, i.e. a gentler lens than the bar.
            glass(
                s,
                r,
                9.0,
                [0.0, 0.0, 0.0, 0.10 * mix],
                1.8,
                1.16,
                0.55 * mix,
                0.0,
                mix,
            );
            if pill(ui, painter, r, mode, &format!("search-mode-{i}"), s.search_mode == i, true).clicked() {
                s.search_mode = i;
            }
            x += tab_w + gap;
        }
    }

    // Results sheet: 0.16s fade/slide instead of popping in.
    let results_anim = ui.ctx().animate_bool_with_time_and_easing(
        egui::Id::new(("mineradio", "search-results-anim")),
        s.search_results,
        0.16,
        anim::ease_out_cubic,
    );
    if s.search_results || results_anim > 0.01 {
        let rp = painter_alpha(painter, results_anim);
        draw_search_results(ui, &rp, s, rect, results_anim);
    } else if s.search_focus && s.search.trim().is_empty() && !s.search_history.is_empty() {
        // Empty focused box: the recent queries (`renderSearchHistory`).
        draw_search_history(ui, painter, s, rect);
    }
}

/// `#search-results.search-history-surface`: a "搜索历史" header with 清空 and
/// a wrap of query chips.
fn draw_search_history(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    s: &mut UiState,
    search: Rect,
) {
    let items = s.search_history.clone();
    let per_row = 4usize;
    let rows = items.len().div_ceil(per_row);
    let rect = Rect::from_min_size(
        Pos2::new(search.left(), search.bottom() + 42.0),
        Vec2::new(search.width(), 46.0 + rows as f32 * 34.0),
    );
    glass(
        s,
        rect,
        18.0,
        [0.045, 0.05, 0.06, 0.68],
        1.34,
        1.08,
        0.5,
        34.0,
        1.0,
    );
    painter.rect_filled(rect, corner(18), Color32::from_rgba_unmultiplied(10, 12, 17, 96));
    text_l(
        painter,
        Pos2::new(rect.left() + 16.0, rect.top() + 22.0),
        "搜索历史",
        11.0,
        muted(),
    );
    let clear = Rect::from_min_size(
        Pos2::new(rect.right() - 58.0, rect.top() + 12.0),
        Vec2::new(42.0, 20.0),
    );
    let resp = interact(ui, clear, "search-history-clear", Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    text_c(painter, clear.center(), "清空", 10.0, lerp_color(muted(), ink(), hover_amount(ui, &resp)));
    if resp.clicked() {
        s.search_history.clear();
    }
    let chip_w = (rect.width() - 32.0 - 3.0 * 8.0) / per_row as f32;
    for (i, q) in items.iter().enumerate() {
        let col = i % per_row;
        let row = i / per_row;
        let chip = Rect::from_min_size(
            Pos2::new(
                rect.left() + 16.0 + col as f32 * (chip_w + 8.0),
                rect.top() + 40.0 + row as f32 * 34.0,
            ),
            Vec2::new(chip_w, 26.0),
        );
        let cresp = interact(ui, chip, &format!("search-history-{i}"), Sense::click());
        let h = hover_amount(ui, &cresp);
        painter.rect_filled(chip, corner(8), white_a((9.0 + 9.0 * h) as u8));
        text_c(
            painter,
            chip.center(),
            truncate(q, chip_w - 14.0, 10.5),
            10.5,
            lerp_color(muted(), ink(), h),
        );
        if cresp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if cresp.clicked() {
            s.search = q.clone();
            s.search_results = true;
            s.search_submit = true;
        }
    }
}

fn draw_search_results(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    s: &mut UiState,
    search: Rect,
    anim_mix: f32,
) {
    if s.search_loading {
        let rect = Rect::from_min_size(
            Pos2::new(search.left(), search.bottom() + 42.0),
            Vec2::new(search.width(), 58.0),
        )
        .translate(Vec2::new(0.0, 6.0 * (1.0 - anim_mix)));
        panel(painter, rect, 18, Color32::from_rgba_unmultiplied(10, 12, 17, 238));
        text_c(painter, rect.center(), "正在搜索…", 12.0, muted());
        return;
    }
    let q = s.search.trim().to_string();
    // Real provider results only: the demo queue is never presented as search
    // results (that made every query look like a fake preset list).
    let matches: Vec<usize> = (0..s.search_tracks.len()).collect();
    // Up to 10 rows in a scrolling list sized to the viewport.
    let rows = matches.len().max(1).min(10);
    let rect = Rect::from_min_size(
        Pos2::new(search.left(), search.bottom() + 42.0),
        Vec2::new(search.width(), 18.0 + rows as f32 * 54.0),
    )
    .translate(Vec2::new(0.0, 6.0 * (1.0 - anim_mix)));
    // `#search-results.show`: 34px blur, saturate 1.34, brightness 1.08 over a
    // 145° white-to-black gradient wash. The glass can only refract the 3D
    // stage, so when the home dashboard (egui-drawn) sits behind the sheet the
    // sheet falls back to its own near-opaque fill instead of showing an
    // unrelated refraction.
    let over_dashboard = s.home_mix.value() > 0.5;
    if !over_dashboard {
        glass(
            s,
            rect,
            18.0,
            [0.045, 0.05, 0.06, 0.68 * anim_mix],
            1.34,
            1.08,
            0.5 * anim_mix,
            34.0,
            anim_mix,
        );
    }
    painter.rect_filled(
        rect,
        corner(18),
        Color32::from_rgba_unmultiplied(10, 12, 17, if over_dashboard { 238 } else { 96 }),
    );
    if matches.is_empty() {
        let hint = if s.search_done {
            "没有找到相关歌曲"
        } else if q.is_empty() {
            "输入歌曲名或歌手，按回车搜索"
        } else {
            "按回车搜索"
        };
        text_c(painter, rect.center(), hint, 12.0, muted());
        return;
    }
    // Results (re)appear / change → restart the stagger (original
    // `animateListItems('.search-result', y:6, stagger.012, .18s)`).
    if s.search_anim_len != matches.len() || s.search_anim_at <= 0.0 {
        s.search_anim_len = matches.len();
        s.search_anim_at = s.now;
    }
    // Scroll wheel moves the window over the full result list.
    let total = matches.len();
    let max_scroll = total.saturating_sub(rows) as f32;
    if rect.contains(ui.input(|i| i.pointer.hover_pos()).unwrap_or(Pos2::new(-1.0, -1.0))) {
        let dy = ui.input(|i| i.smooth_scroll_delta.y);
        if dy.abs() > 0.01 {
            // Wheel moves the target; the view eases after it (original
            // `gsap.to(scrollTop, .24s power2.out)`).
            s.search_scroll_target =
                (s.search_scroll_target - dy * 0.012).clamp(0.0, max_scroll);
        }
    }
    s.search_scroll_target = s.search_scroll_target.clamp(0.0, max_scroll);
    let dt = anim::frame_dt(ui);
    let k = 1.0 - (-dt / 0.24 * 2.4).exp();
    s.search_scroll += (s.search_scroll_target - s.search_scroll) * k;
    if (s.search_scroll_target - s.search_scroll).abs() < 0.002 {
        s.search_scroll = s.search_scroll_target;
    }
    s.search_scroll = s.search_scroll.clamp(0.0, max_scroll);
    let start = s.search_scroll.floor() as usize;
    let frac = s.search_scroll - start as f32;
    let mut y = rect.top() + 12.0 - frac * 54.0;
    for idx in matches.into_iter().skip(start).take(rows + 1) {
        let row = Rect::from_min_size(Pos2::new(rect.left() + 8.0, y), Vec2::new(rect.width() - 16.0, 50.0));
        if row.top() < rect.top() + 4.0 || row.bottom() > rect.bottom() - 4.0 {
            y += 54.0;
            continue;
        }
        // Stagger: row i starts 12 ms after its predecessor, slides 6px up
        // and fades over 180 ms.
        let age = (s.now - s.search_anim_at).max(0.0) as f32;
        let delay = (idx as f32 - start as f32) * 0.012;
        let t = ((age - delay) / 0.18).clamp(0.0, 1.0);
        let stagger = anim::ease_out_cubic(t);
        let row = row.translate(Vec2::new(0.0, 6.0 * (1.0 - stagger)));
        let resp = interact(ui, row, &format!("search-row-{idx}"), Sense::click());
        let rh = hover_anim(ui, &resp, HOVER_ROW_S);
        if rh > 0.005 {
            painter.rect_filled(row, corner(12), white_a((12.0 * rh) as u8));
        }
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let track = s.search_tracks[idx].clone();
        let art = Rect::from_min_size(Pos2::new(row.left() + 6.0, row.center().y - 20.0), Vec2::splat(40.0));
        track_art(ui, painter, s, art, &track, 6);
        text_l(
            painter,
            Pos2::new(art.right() + 10.0, row.center().y - 8.0),
            truncate(&track.title, row.width() - 150.0, 13.0),
            13.0,
            ink(),
        );
        text_l(
            painter,
            Pos2::new(art.right() + 10.0, row.center().y + 10.0),
            &track.artist,
            11.0,
            muted(),
        );
        text_r(
            painter,
            Pos2::new(row.right() - 12.0, row.center().y),
            track.source,
            10.0,
            source_color(track.source),
        );
        if resp.clicked() {
            s.search_results = false;
            s.play_request = Some(idx);
        }
        y += 54.0;
    }
}

// ---------------------------------------------------------------------------
// top-right account cluster
// ---------------------------------------------------------------------------

fn draw_top_right(ui: &mut egui::Ui, painter: &egui::Painter, s: &mut UiState, full: Rect) {
    if s.immersive {
        return;
    }
    let top = full.top() + TITLEBAR_H + 14.0;
    let right = full.right() - 24.0;
    let user = Rect::from_min_size(Pos2::new(right - 128.0, top), Vec2::new(128.0, 38.0));
    let home = Rect::from_min_size(Pos2::new(user.left() - 48.0, top), Vec2::new(38.0, 38.0));
    s.hot_rects.push(user);
    s.hot_rects.push(home);

    let home_resp = interact(ui, home, "go-home", Sense::click());
    let home_h = hover_amount(ui, &home_resp);
    painter.circle_filled(home.center(), 19.0, Color32::from_rgba_unmultiplied(8, 10, 13, 180));
    painter.circle_stroke(home.center(), 19.0, Stroke::new(1.0, white_a(28)));
    if home_h > 0.005 {
        painter.circle_filled(home.center(), 19.0, white_a((16.0 * home_h) as u8));
    }
    if home_resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let c = home.center();
    painter.line_segment([c + Vec2::new(-7.0, -1.0), c + Vec2::new(0.0, -8.0)], Stroke::new(1.3, white_a(170)));
    painter.line_segment([c + Vec2::new(0.0, -8.0), c + Vec2::new(7.0, -1.0)], Stroke::new(1.3, white_a(170)));
    painter.line_segment([c + Vec2::new(-5.0, 0.0), c + Vec2::new(-5.0, 7.0)], Stroke::new(1.3, white_a(170)));
    painter.line_segment([c + Vec2::new(5.0, 0.0), c + Vec2::new(5.0, 7.0)], Stroke::new(1.3, white_a(170)));
    painter.line_segment([c + Vec2::new(-5.0, 7.0), c + Vec2::new(5.0, 7.0)], Stroke::new(1.3, white_a(170)));
    if home_resp.clicked() {
        // Toggle: home icon shows the dashboard, a second click returns to
        // the player stage (playback keeps running).
        s.home = !s.home;
    }

    let user_resp = interact(ui, user, "user", Sense::click());
    let user_h = hover_amount(ui, &user_resp);
    // `.top-account-pill::before`: `--saved-button-glass-bg` with the
    // account-pill SVG filter (a shallow 28px refraction, so it reads as a
    // soft frosted capsule rather than a lens).
    glass(
        s,
        user,
        19.0,
        [0.0, 0.0, 0.0, 0.10],
        1.0,
        1.06,
        0.6,
        0.0,
        1.0,
    );
    painter.rect_filled(user, corner(19), Color32::from_rgba_unmultiplied(8, 10, 13, 40));
    painter.rect_stroke(user, corner(19), Stroke::new(1.0, white_a(26)), StrokeKind::Inside);
    if user_h > 0.005 {
        painter.rect_filled(user, corner(19), white_a((12.0 * user_h) as u8));
    }
    if user_resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let av = Pos2::new(user.left() + 20.0, user.center().y);
    let av_rect = Rect::from_center_size(av, Vec2::splat(26.0));
    match &s.account_avatar {
        Some(tex) => {
            rounded_texture(ui, tex, av_rect, 13);
            painter.circle_stroke(av, 13.0, Stroke::new(1.0, white_a(40)));
        }
        None => {
            painter.circle_filled(av, 13.0, hsv(0.55, 0.55, 0.55));
            painter.circle_filled(av + Vec2::new(-3.0, -4.0), 5.0, white_a(170));
            painter.circle_filled(av + Vec2::new(2.0, 5.0), 7.0, white_a(120));
        }
    }
    let nick = s
        .account_nickname
        .clone()
        .unwrap_or_else(|| "Mineradio".to_string());
    text_l(painter, Pos2::new(user.left() + 40.0, user.center().y - 8.0), truncate(&nick, 66.0, 12.0), 12.0, ink());
    let state = if s.account_nickname.is_some() || s.login_ok { "已登录" } else { "未登录" };
    text_l(painter, Pos2::new(user.left() + 40.0, user.center().y + 8.0), state, 10.0, muted());
    if s.account_vip {
        let vip = Rect::from_min_size(Pos2::new(user.right() - 38.0, user.center().y - 8.0), Vec2::new(28.0, 16.0));
        painter.rect_filled(vip, corner(5), Color32::from_rgba_unmultiplied(244, 210, 138, 36));
        text_c(painter, vip.center(), "VIP", 9.0, champagne());
    }
    if user_resp.clicked() {
        s.login_open = true;
        if s.login_ok {
            // Signed in: refresh the profile instead of starting a new QR
            // login. The modal offers 重新扫码登录 explicitly.
            s.account_refresh_request = true;
        } else {
            s.login_requested = true;
            s.login_status = "正在获取二维码…".to_string();
        }
    }
}

// ---------------------------------------------------------------------------
// home dashboard
// ---------------------------------------------------------------------------

const QUOTES: [(&str, &str); 6] = [
    ("慢一点没关系，重要的是一直在向喜欢的生活靠近。", "每日热评"),
    ("保持热爱，奔赴下一场山海。", "每日热评"),
    ("生活的理想，就是为了理想的生活。", "每日热评"),
    ("耳机里的世界，比外面安静一点。", "每日热评"),
    ("把普通的日子过得浪漫一点。", "每日热评"),
    ("今天也要好好听歌。", "每日热评"),
];

fn home_now() -> (String, String, String, usize) {
    let now = Local::now();
    let weekdays = ["周一", "周二", "周三", "周四", "周五", "周六", "周日"];
    let wd = weekdays[now.weekday().num_days_from_monday() as usize];
    let date = format!("{}年{}月{}日{}", now.year(), now.month(), now.day(), wd);
    let time = format!("{:02}:{:02}", now.hour(), now.minute());
    let day = now.ordinal() as usize;
    (date, time, format!("{day}"), day % QUOTES.len())
}

fn draw_home(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    s: &mut UiState,
    full: Rect,
    enabled: bool,
) {
    let cw = (full.width() - 72.0).min(1240.0);
    let top = full.top() + HOME_TOP;
    let bottom = full.bottom() - HOME_BOTTOM;
    let container = Rect::from_min_size(
        Pos2::new(full.center().x - cw * 0.5, top),
        Vec2::new(cw, (bottom - top).max(240.0)),
    );
    let gap = 14.0;
    // Original grid: minmax(320px,.82fr) | minmax(0,1.78fr).
    let hero_w = (cw * 0.315).max(320.0);
    let hero = Rect::from_min_size(container.min, Vec2::new(hero_w, container.height()));
    let right_x = hero.right() + gap;
    let right_w = container.right() - right_x;

    draw_home_hero(ui, painter, s, hero, enabled);
    let row_h = (container.height() - gap * 3.0) / 4.0;
    let card_w = (right_w - gap * 3.0) / 4.0;
    let labels = ["CONTINUE", "LIBRARY", "DAILY MIX", "RECENT"];
    let titles = ["开始听歌", "音乐库", "每日推荐", "最近播放"];
    let subs = [
        "从音乐库或每日推荐开始",
        "歌单 · 本地音乐",
        "使用当前 Mineradio",
        "播放过的歌曲会出现在这里",
    ];
    let hues = [0.46, 0.62, 0.74, 0.90];
    for i in 0..4 {
        let r = Rect::from_min_size(
            Pos2::new(right_x + i as f32 * (card_w + gap), container.top()),
            Vec2::new(card_w, row_h),
        );
        let resp = interact_enabled(ui, r, &format!("home-card-{i}"), Sense::click(), enabled);
        let hover = hover_anim(ui, &resp, HOVER_CARD_S);
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        // Cards float on a 7.4 s cycle (original `home-card-float`, delays
        // -1.4/-2.6/-3.8 s) and lift 3px on hover, which freezes the float.
        let float = if hover > 0.05 {
            0.0
        } else {
            let phase = s.now as f32 * (std::f32::consts::TAU / 7.4)
                - i as f32 * (std::f32::consts::TAU / 7.4) * 1.4;
            phase.sin() * 2.4
        };
        let draw_rect = lift_scale(
            r.translate(Vec2::new(0.0, float)),
            3.0 * hover,
            1.0 + 0.009 * hover,
        );
        let art_track = match i {
            1 => None,
            2 => s.daily_tracks.first().cloned(),
            _ => s
                .queue
                .get(s.active.min(s.queue.len().saturating_sub(1)))
                .cloned(),
        };
        draw_home_card(
            ui,
            painter,
            s,
            draw_rect,
            labels[i],
            titles[i],
            subs[i],
            hues[i],
            i,
            hover,
            art_track,
        );
        if enabled && resp.clicked() {
            match i {
                0 => {
                    s.playing = true;
                    s.home = false;
                    s.toast("开始播放");
                }
                2 => {
                    s.daily_request = true;
                    s.daily_loading = true;
                    s.toast("正在获取每日推荐…");
                }
                1 => {
                    s.playlist_open = true;
                    s.playlist_tab = 1;
                }
                _ => {
                    s.playlist_open = true;
                    s.playlist_tab = 0;
                }
            }
        }
    }

    let y2 = container.top() + row_h + gap;
    let listen_w = right_w * 0.62 - gap * 0.5;
    let listen = Rect::from_min_size(Pos2::new(right_x, y2), Vec2::new(listen_w, row_h));
    draw_listening_card(ui, painter, s, listen, enabled);
    let next = Rect::from_min_size(
        Pos2::new(right_x + listen_w + gap, y2),
        Vec2::new(right_w - listen_w - gap, row_h),
    );
    draw_next_card(ui, painter, s, next, enabled);

    let y3 = y2 + row_h + gap;
    let foryou = Rect::from_min_size(Pos2::new(right_x, y3), Vec2::new(right_w, row_h));
    draw_for_you(ui, painter, s, foryou, enabled);

    let y4 = y3 + row_h + gap;
    let half = (right_w - gap) * 0.5;
    let discover = Rect::from_min_size(Pos2::new(right_x, y4), Vec2::new(half, row_h));
    let picks = Rect::from_min_size(Pos2::new(right_x + half + gap, y4), Vec2::new(half, row_h));
    draw_entry_card(ui, painter, s, discover, "DISCOVER · 音乐发现", "平台热歌与个人偏好", "打开平台推荐中心", 81, enabled);
    draw_entry_card(ui, painter, s, picks, "PLATFORM PICKS · 平台推荐", "推荐电台 / 歌单", "读取每日歌曲、推荐歌单", 98, enabled);
}

fn draw_home_hero(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    s: &mut UiState,
    rect: Rect,
    enabled: bool,
) {
    // `.home-hero`: gradient over `blur(30px) saturate(1.16)`.
    let mix = s.home_mix.value();
    glass(
        s,
        rect,
        28.0,
        [0.06, 0.055, 0.06, 0.68],
        1.16,
        1.0,
        0.5,
        30.0,
        mix,
    );
    panel(painter, rect, 28, Color32::from_rgba_unmultiplied(12, 14, 19, 60));
    // subtle vertical light + grid lines
    for i in 0..10 {
        let x = rect.left() + rect.width() * (i as f32 / 9.0);
        painter.line_segment(
            [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
            Stroke::new(1.0, white_a(4)),
        );
    }
    for i in 0..8 {
        let y = rect.top() + rect.height() * (i as f32 / 7.0);
        painter.line_segment(
            [Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)],
            Stroke::new(1.0, white_a(4)),
        );
    }
    painter.rect_filled(
        Rect::from_min_size(rect.min, Vec2::new(rect.width(), 3.0)),
        corner(2),
        Color32::from_rgba_unmultiplied(0, 245, 212, 150),
    );

    let (date, time, _day, quote_idx) = home_now();
    let q = s.quote.clone().unwrap_or_else(|| {
        let (content, tag) = QUOTES[(quote_idx + s.quote_index) % QUOTES.len()];
        (content.to_string(), tag.to_string())
    });
    text_l(
        painter,
        Pos2::new(rect.left() + 28.0, rect.top() + 46.0),
        date,
        12.0,
        white_a(170),
    );
    // Clock stays left of the cover (hero is narrow), 52px.
    painter.text(
        Pos2::new(rect.left() + 26.0, rect.top() + 84.0),
        Align2::LEFT_TOP,
        time,
        FontId::proportional(52.0),
        ink(),
    );
    // Current cover art, top-right of the hero. The quote starts below it so
    // the two never overlap (the hero is narrow, ~1/3 of the window).
    let cover_side = 150.0f32.min(rect.width() * 0.46);
    // `home-visual-drift`: gentle 8.8 s vertical drift.
    let drift = -4.0 * (0.5 + 0.5 * (s.now as f32 * std::f32::consts::TAU / 8.8).sin());
    let cover = Rect::from_center_size(
        Pos2::new(
            rect.right() - cover_side * 0.5 - 26.0,
            rect.top() + 104.0 + cover_side * 0.5 + drift,
        ),
        Vec2::splat(cover_side),
    );
    for i in 0..4 {
        painter.rect_filled(
            cover.expand(i as f32 * 4.0),
            corner(18 + i as u8 * 2),
            black_a(10),
        );
    }
    if let Some(tex) = &s.cover_texture {
        rounded_texture(ui, tex, cover, 18);
        painter.rect_stroke(cover, corner(18), Stroke::new(1.0, white_a(30)), StrokeKind::Inside);
    } else {
        cover_art(painter, cover, s.active_track().hue, 18);
    }

    // Quote sits under the clock + cover, full hero width.
    let quote_y = cover.bottom() + 22.0;
    let wrap_w = (rect.width() - 56.0).max(180.0);
    let galley = painter.layout(
        format!("“{}”", q.0),
        FontId::proportional(20.0),
        ink(),
        wrap_w,
    );
    painter.galley(Pos2::new(rect.left() + 28.0, quote_y), galley, ink());
    text_l(
        painter,
        Pos2::new(rect.left() + 28.0, rect.bottom() - 94.0),
        q.1,
        11.0,
        muted(),
    );

    let by = rect.bottom() - 58.0;
    let b1 = Rect::from_min_size(Pos2::new(rect.left() + 28.0, by), Vec2::new(64.0, 30.0));
    let b2 = Rect::from_min_size(Pos2::new(b1.right() + 8.0, by), Vec2::new(82.0, 30.0));
    let b3 = Rect::from_min_size(Pos2::new(b2.right() + 8.0, by), Vec2::new(126.0, 30.0));
    if pill(ui, painter, b1, "换一条", "quote-next", false, enabled).clicked() {
        s.quote_index = (s.quote_index + 1) % QUOTES.len();
    }
    if pill(ui, painter, b2, "选择 MP4", "hero-mp4", false, enabled).clicked() {
        s.toast("背景视频将在后续版本接入");
    }
    if pill(ui, painter, b3, "展开播放器控制台", "hero-console", false, enabled).clicked() {
        s.home = false;
        s.toast("播放器控制台已展开");
    }
}

fn draw_home_card(
    ui: &egui::Ui,
    painter: &egui::Painter,
    s: &mut UiState,
    rect: Rect,
    label: &str,
    title: &str,
    sub: &str,
    hue: f32,
    variant: usize,
    hover: f32,
    art_track: Option<DemoTrack>,
) {
    let hover = hover.clamp(0.0, 1.0);
    // `.home-card`: 142° gradient over `blur(24px) saturate(1.12)`.
    let mix = s.home_mix.value();
    glass(
        s,
        rect,
        20.0,
        [0.05, 0.055, 0.06, 0.70],
        1.12,
        1.0,
        0.4,
        24.0,
        mix,
    );
    let fill = lerp_color(
        Color32::from_rgba_unmultiplied(12, 14, 19, 50),
        Color32::from_rgba_unmultiplied(18, 21, 27, 70),
        hover,
    );
    painter.rect_filled(rect, corner(20), fill);
    painter.rect_stroke(
        rect,
        corner(20),
        Stroke::new(1.0, white_a((18.0 + 22.0 * hover) as u8)),
        StrokeKind::Inside,
    );
    let art_sz = (rect.height() * 0.50).clamp(54.0, 74.0);
    let art = Rect::from_min_size(
        Pos2::new(rect.right() - art_sz - 10.0, rect.top() + 14.0),
        Vec2::splat(art_sz),
    );
    let has_art = art_track.is_some();
    match art_track {
        Some(track) => track_art(ui, painter, s, art, &track, 24),
        None => cover_art(painter, art, hue, 24),
    }
    if variant == 2 && !has_art {
        painter.circle_filled(art.center(), art.width() * 0.18, white_a(120));
    }
    text_l(painter, Pos2::new(rect.left() + 14.0, rect.top() + 18.0), label, 9.5, white_a(150));
    let title = truncate(title, rect.width() - art.width() - 22.0, 17.5);
    painter.text(
        Pos2::new(rect.left() + 14.0, rect.top() + 38.0),
        Align2::LEFT_TOP,
        title,
        FontId::proportional(17.5),
        ink(),
    );
    painter.text(
        Pos2::new(rect.left() + 14.0, rect.bottom() - 36.0),
        Align2::LEFT_TOP,
        truncate(sub, rect.width() - art.width() - 30.0, 10.5),
        FontId::proportional(10.5),
        muted(),
    );
    painter.rect_stroke(rect, corner(20), Stroke::new(1.0, white_a(8)), StrokeKind::Inside);
}

fn draw_listening_card(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    s: &mut UiState,
    rect: Rect,
    enabled: bool,
) {
    let resp = interact_enabled(ui, rect, "listening-card", Sense::click(), enabled);
    let hover = hover_anim(ui, &resp, HOVER_CARD_S);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let rect = lift_scale(rect, 2.0 * hover, 1.0 + 0.006 * hover);
    let mix = s.home_mix.value();
    glass(
        s,
        rect,
        20.0,
        [0.05, 0.055, 0.06, 0.70],
        1.12,
        1.0,
        0.4,
        24.0,
        mix,
    );
    panel(painter, rect, 20, Color32::from_rgba_unmultiplied(12, 14, 19, 50));
    if hover > 0.005 {
        painter.rect_stroke(
            rect,
            corner(20),
            Stroke::new(1.0, white_a((14.0 * hover) as u8)),
            StrokeKind::Inside,
        );
    }
    text_l(
        painter,
        Pos2::new(rect.left() + 16.0, rect.top() + 20.0),
        "LISTENING TODAY · 今日聆听",
        10.0,
        white_a(160),
    );
    text_r(
        painter,
        Pos2::new(rect.right() - 16.0, rect.top() + 20.0),
        "查看偏好",
        10.0,
        lerp_color(muted(), ink(), hover),
    );
    let col_w = (rect.width() - 32.0) / 3.0;
    let minutes = s.listen_today_secs / 60;
    let artist = s
        .listen_last_artist
        .clone()
        .unwrap_or_else(|| "等待记录".to_string());
    let metrics = [
        (
            if minutes > 0 {
                format!("{minutes} 分钟")
            } else {
                "0 分钟".to_string()
            },
            "聆听时长",
        ),
        (
            if s.listen_today_count > 0 {
                format!("{} 首", s.listen_today_count)
            } else {
                "0 首".to_string()
            },
            "今日歌曲",
        ),
        (
            if s.listen_today_count > 0 {
                truncate(&artist, col_w.max(60.0) - 24.0, 14.0)
            } else {
                "等待记录".to_string()
            },
            if s.listen_today_count > 0 {
                "最近循环歌手"
            } else {
                "开始播放后生成"
            },
        ),
    ];
    let col_w = (rect.width() - 32.0) / 3.0;
    for (i, (v, l)) in metrics.iter().enumerate() {
        let x = rect.left() + 16.0 + i as f32 * col_w;
        painter.text(
            Pos2::new(x, rect.top() + 48.0),
            Align2::LEFT_TOP,
            v,
            FontId::proportional(20.0),
            if i == 2 && s.listen_today_count == 0 {
                muted()
            } else {
                ink()
            },
        );
        text_l(painter, Pos2::new(x, rect.top() + 78.0), *l, 9.5, muted());
    }
    if enabled && resp.clicked() {
        s.toast("听歌画像将在后续版本接入");
    }
}

fn draw_next_card(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    s: &mut UiState,
    rect: Rect,
    enabled: bool,
) {
    let resp = interact_enabled(ui, rect, "next-card", Sense::click(), enabled);
    let hover = hover_anim(ui, &resp, HOVER_CARD_S);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let rect = lift_scale(rect, 2.5 * hover, 1.0 + 0.006 * hover);
    let mix = s.home_mix.value();
    glass(
        s,
        rect,
        20.0,
        [0.05, 0.055, 0.06, 0.70],
        1.12,
        1.0,
        0.4,
        24.0,
        mix,
    );
    panel(painter, rect, 20, Color32::from_rgba_unmultiplied(12, 14, 19, 50));
    let art = Rect::from_min_size(
        Pos2::new(rect.left() + 16.0, rect.center().y - 30.0),
        Vec2::splat(60.0),
    );
    let next = if s.queue.is_empty() {
        None
    } else {
        Some(s.queue[(s.active + 1) % s.queue.len()].clone())
    };
    match &next {
        Some(t) => {
            let t = t.clone();
            track_art(ui, painter, s, art, &t, 14);
            text_l(painter, Pos2::new(art.right() + 12.0, rect.top() + 22.0), "NEXT UP · 接下来播放", 9.5, white_a(150));
            text_l(painter, Pos2::new(art.right() + 12.0, rect.top() + 44.0), truncate(&t.title, 190.0, 14.0), 14.0, ink());
            text_l(painter, Pos2::new(art.right() + 12.0, rect.top() + 64.0), truncate(&t.artist, 190.0, 10.0), 10.0, muted());
        }
        None => {
            cover_art(painter, art, 0.55, 14);
            text_l(painter, Pos2::new(art.right() + 12.0, rect.top() + 22.0), "NEXT UP · 接下来播放", 9.5, white_a(150));
            text_l(painter, Pos2::new(art.right() + 12.0, rect.top() + 44.0), "队列里还没有歌曲", 14.0, ink());
            text_l(painter, Pos2::new(art.right() + 12.0, rect.top() + 64.0), "点击打开音乐库", 10.0, muted());
        }
    }
    let c = Pos2::new(rect.right() - 22.0, rect.center().y);
    painter.circle_stroke(c, 14.0, Stroke::new(1.0, white_a((40.0 + 60.0 * hover) as u8)));
    text_c(painter, c, "›", 16.0, lerp_color(white_a(130), ink(), hover));
    if enabled && resp.clicked() {
        s.playlist_open = true;
        s.playlist_tab = 0;
    }
}

fn draw_for_you(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    s: &mut UiState,
    rect: Rect,
    enabled: bool,
) {
    let mix = s.home_mix.value();
    glass(
        s,
        rect,
        20.0,
        [0.05, 0.055, 0.06, 0.70],
        1.12,
        1.0,
        0.4,
        24.0,
        mix,
    );
    panel(painter, rect, 20, Color32::from_rgba_unmultiplied(12, 14, 19, 50));
    text_l(painter, Pos2::new(rect.left() + 16.0, rect.top() + 20.0), "FOR YOU · 为你挑选", 9.5, white_a(150));
    // 换一首: rotate the strip and re-request the daily mix.
    let swap = Rect::from_min_size(
        Pos2::new(rect.left() + rect.width() * 0.40 - 62.0, rect.top() + 36.0),
        Vec2::new(54.0, 22.0),
    );
    if pill(ui, painter, swap, "换一首", "foryou-swap", false, enabled).clicked() {
        s.foryou_offset = s.foryou_offset.wrapping_add(1);
        s.daily_request = true;
        s.daily_loading = true;
    }
    painter.text(
        Pos2::new(rect.left() + 16.0, rect.top() + 36.0),
        Align2::LEFT_TOP,
        "换一首，也许正合心意",
        FontId::proportional(16.0),
        ink(),
    );
    text_l(painter, Pos2::new(rect.left() + 16.0, rect.bottom() - 24.0), "从每日推荐、歌单与本地音乐中挑选", 9.5, muted());
    let note = Rect::from_min_size(
        Pos2::new(rect.left() + rect.width() * 0.42, rect.top() + 18.0),
        Vec2::new(rect.width() * 0.56 - 16.0, rect.height() - 36.0),
    );
    painter.rect_filled(note, corner(14), Color32::from_rgba_unmultiplied(20, 24, 30, 190));
    painter.rect_stroke(note, corner(14), Stroke::new(1.0, white_a(14)), StrokeKind::Inside);
    if !s.daily_tracks.is_empty() {
        text_l(painter, Pos2::new(note.left() + 14.0, note.top() + 22.0), "今日推荐已就绪", 12.0, ink());
        let sub = if s.account_nickname.is_some() {
            "来自你的网易云每日推荐，点击左侧封面即可播放。"
        } else {
            "来自网易云每日推荐；登录后可获得个性化推荐。"
        };
        text_l(painter, Pos2::new(note.left() + 14.0, note.top() + 42.0), sub, 9.5, muted());
    } else {
        text_l(painter, Pos2::new(note.left() + 14.0, note.top() + 22.0), "等待你的音乐", 12.0, ink());
        text_l(painter, Pos2::new(note.left() + 14.0, note.top() + 42.0), "登录平台或导入本地音乐后生成推荐。", 9.5, muted());
    }
    // FOR YOU rotates through the daily mix so "换一首" surfaces new songs
    // (original: a rotating recommendation slice, not always the first 3).
    let start = if s.daily_tracks.is_empty() {
        0
    } else {
        s.foryou_offset % s.daily_tracks.len()
    };
    let items: Vec<(usize, String, String, f32, Option<String>)> = s
        .daily_tracks
        .iter()
        .enumerate()
        .cycle()
        .skip(start)
        .take(3.min(s.daily_tracks.len()))
        .map(|(idx, t)| (idx, t.title.clone(), t.artist.clone(), t.hue, t.cover_url.clone()))
        .collect();
    let item_w = (rect.width() * 0.40 - 46.0) / 3.0;
    for (i, (track_idx, title, artist, hue, cover_url)) in items.iter().enumerate() {
        let x = rect.left() + 16.0 + i as f32 * (item_w + 8.0);
        let r = Rect::from_min_size(Pos2::new(x, rect.top() + 66.0), Vec2::new(item_w, rect.height() - 96.0));
        if r.width() < 70.0 {
            break;
        }
        let resp = interact_enabled(ui, r, &format!("foryou-{i}"), Sense::click(), enabled);
        let hover = hover_anim(ui, &resp, HOVER_CARD_S);
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        // Covers lift 2px and scale 1.010 on hover.
        let r = lift_scale(r, 2.0 * hover, 1.0 + 0.010 * hover);
        if let Some(url) = cover_url {
            if let Some(tex) = s.covers.get(url) {
                rounded_texture(ui, tex, r, 12);
            } else {
                if !s.cover_requests.iter().any(|u| u == url) {
                    s.cover_requests.push(url.clone());
                }
                cover_art(painter, r, *hue, 12);
            }
        } else {
            cover_art(painter, r, *hue, 12);
        }
        painter.rect_filled(
            Rect::from_min_size(Pos2::new(r.left(), r.bottom() - 30.0), Vec2::new(r.width(), 30.0)),
            corner(0),
            black_a(110),
        );
        text_l(painter, Pos2::new(r.left() + 6.0, r.bottom() - 20.0), truncate(title, r.width() - 12.0, 9.5), 9.5, ink());
        text_l(painter, Pos2::new(r.left() + 6.0, r.bottom() - 9.0), truncate(artist, r.width() - 12.0, 8.0), 8.0, muted());
        if hover > 0.005 {
            painter.rect_stroke(
                r,
                corner(12),
                Stroke::new(1.0, white_a((34.0 * hover) as u8)),
                StrokeKind::Inside,
            );
        }
        if enabled && resp.clicked() {
            // Play the actual daily row: the app swaps the daily mix into the
            // queue and starts at this index (original `playSearchResult`).
            s.daily_play_request = Some(*track_idx);
        }
    }
}

fn draw_entry_card(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    s: &mut UiState,
    rect: Rect,
    label: &str,
    title: &str,
    sub: &str,
    icon: u8,
    enabled: bool,
) {
    let resp = interact_enabled(ui, rect, label, Sense::click(), enabled);
    let hover = hover_anim(ui, &resp, HOVER_CARD_S);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let rect = lift_scale(rect, 2.5 * hover, 1.0 + 0.006 * hover);
    // `.home-tile`: same `--panel-glass-bg` family as the cards.
    let mix = s.home_mix.value();
    glass(
        s,
        rect,
        20.0,
        [0.05, 0.055, 0.06, 0.70],
        1.12,
        1.0,
        0.4,
        24.0,
        mix,
    );
    panel(painter, rect, 20, Color32::from_rgba_unmultiplied(12, 14, 19, 50));
    text_l(painter, Pos2::new(rect.left() + 16.0, rect.top() + 20.0), label, 9.5, white_a((150.0 + 60.0 * hover) as u8));
    painter.text(
        Pos2::new(rect.left() + 16.0, rect.top() + 38.0),
        Align2::LEFT_TOP,
        title,
        FontId::proportional(18.0),
        ink(),
    );
    text_l(painter, Pos2::new(rect.left() + 16.0, rect.bottom() - 22.0), sub, 9.5, muted());
    let ic = Rect::from_min_size(Pos2::new(rect.right() - 96.0, rect.center().y - 22.0), Vec2::new(64.0, 44.0));
    for i in 0..4 {
        // `home-eq-rise`: each bar swells 0.68 -> 1 on a 1.8 s cycle, offset
        // per bar so the group ripples.
        let phase = s.now as f32 * (std::f32::consts::TAU / 1.8) + i as f32 * 0.9;
        let rise = 0.68 + 0.32 * (0.5 + 0.5 * phase.sin());
        let h = (10.0 + ((icon as f32 * 7.0 + i as f32 * 11.0) % 26.0)) * rise;
        let x = ic.left() + i as f32 * 15.0;
        painter.rect_filled(
            Rect::from_min_max(Pos2::new(x, ic.bottom() - h), Pos2::new(x + 8.0, ic.bottom())),
            corner(2),
            white_a(((40.0 + i as f32 * 18.0) * (0.66 + 0.34 * rise)) as u8),
        );
    }
    let c = Pos2::new(rect.right() - 22.0, rect.center().y);
    painter.circle_stroke(c, 14.0, Stroke::new(1.0, white_a((40.0 + 60.0 * hover) as u8)));
    text_c(painter, c, "›", 16.0, lerp_color(white_a(130), ink(), hover));
    if enabled && resp.clicked() {
        s.daily_request = true;
        s.daily_loading = true;
        s.toast("正在获取每日推荐…");
    }
}

/// 164×4 white pill at the bottom edge (original `#bottom-handle`); it fades
/// in as the controls tuck away and lifts on hover.
fn draw_bottom_handle(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    s: &mut UiState,
    full: Rect,
    vis: f32,
    hovered: bool,
) {
    let hit = Rect::from_center_size(
        Pos2::new(full.center().x, full.bottom() - 13.0 - 14.0),
        Vec2::new(236.0, 28.0),
    );
    let resp = interact(ui, hit, "bottom-handle", Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let h = hover_amount(ui, &resp);
    let alpha = ((0.14 + 0.68 * h.max(if hovered { 0.5 } else { 0.0 })) * vis).clamp(0.0, 1.0);
    let w = 164.0 * (0.88 + 0.12 * h);
    let bar = Rect::from_center_size(
        Pos2::new(full.center().x, full.bottom() - 13.0 - 2.0 * h),
        Vec2::new(w, 4.0),
    );
    painter.rect_filled(bar, corner(2), white_a((185.0 * alpha) as u8));
    if resp.clicked() {
        s.controls_hidden = false;
        s.controls_awake_at = s.now;
    }
}

/// Bottom-right visual-console fab (original `#fx-fab`: 54px glass circle,
/// mint border, hover -2px scale 1.04). Hovering it (or the console itself)
/// peeks the console open; leaving closes it after the original 170 ms.
fn draw_fx_fab(ui: &mut egui::Ui, painter: &egui::Painter, s: &mut UiState, full: Rect) {
    if s.immersive || !s.diy {
        // Original simple mode hides the fab and the console entirely.
        s.fx_open = false;
        return;
    }
    let center = Pos2::new(full.right() - 51.0, full.bottom() - 51.0);
    let resp = interact(
        ui,
        Rect::from_center_size(center, Vec2::splat(54.0)),
        "fx-fab",
        Sense::click(),
    );
    let h = hover_amount(ui, &resp);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    // Peek state machine: 170 ms hide delay, hover on the fab or console
    // keeps it open.
    let now = s.now;
    let console_rect = fx_console_rect(full);
    let over_console = ui
        .input(|i| i.pointer.hover_pos())
        .map(|p| console_rect.expand(24.0).contains(p) || p.y > full.bottom() - 96.0)
        .unwrap_or(false);
    if resp.hovered() || over_console {
        if s.fx_peek_enter_at <= 0.0 {
            s.fx_peek_enter_at = now;
        }
        s.fx_peek_leave_at = now + 0.17;
    } else if s.fx_peek_leave_at > 0.0 && now > s.fx_peek_leave_at {
        s.fx_peek_enter_at = 0.0;
        s.fx_peek_leave_at = 0.0;
    }
    let peeking = s.fx_peek_enter_at > 0.0 && s.fx_peek_leave_at > now;
    s.fx_open = s.fx_open || peeking;

    // Circle: glass fill, mint border, hover lift.
    let scale = 1.0 + 0.04 * h;
    let c = center + Vec2::new(0.0, -2.0 * h);
    painter.circle_filled(c, 27.0 * scale, Color32::from_rgba_unmultiplied(24, 28, 34, 200));
    painter.circle_filled(
        c,
        27.0 * scale,
        Color32::from_rgba_unmultiplied(0, 245, 212, (10.0 + 10.0 * h) as u8),
    );
    painter.circle_stroke(
        c,
        27.0 * scale,
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(0, 245, 212, (77.0 + 51.0 * h) as u8)),
    );
    let col = lerp_color(Color32::from_rgba_unmultiplied(232, 236, 239, 224), Color32::WHITE, h);
    // Sliders glyph (original fab SVG).
    painter.line_segment([c + Vec2::new(-8.0, -5.0), c + Vec2::new(0.0, -5.0)], Stroke::new(1.6, col));
    painter.line_segment([c + Vec2::new(4.0, -5.0), c + Vec2::new(8.0, -5.0)], Stroke::new(1.6, col));
    painter.circle_stroke(c + Vec2::new(2.0, -5.0), 2.2, Stroke::new(1.6, col));
    painter.line_segment([c + Vec2::new(-8.0, 5.0), c + Vec2::new(-4.0, 5.0)], Stroke::new(1.6, col));
    painter.line_segment([c + Vec2::new(0.0, 5.0), c + Vec2::new(8.0, 5.0)], Stroke::new(1.6, col));
    painter.circle_stroke(c + Vec2::new(-2.0, 5.0), 2.2, Stroke::new(1.6, col));
    if resp.clicked() {
        // Click pins the console open; a second click (or its × button)
        // unpins it.
        s.fx_pinned = !s.fx_pinned;
        s.fx_open = s.fx_pinned;
        s.fx_peek_enter_at = 0.0;
        s.fx_peek_leave_at = 0.0;
    }
    s.hot_rects.push(Rect::from_center_size(center, Vec2::splat(54.0)));
}

/// Console rect used by the peek hit test (same geometry as `draw_fx_panel`).
fn fx_console_rect(full: Rect) -> Rect {
    let w = 444.0f32.min(full.width() - 48.0);
    let h = (full.height() - 132.0).min(650.0);
    Rect::from_min_size(
        Pos2::new(full.right() - w - 24.0, full.bottom() - 92.0 - h),
        Vec2::new(w, h),
    )
}

// ---------------------------------------------------------------------------
// player bar
// ---------------------------------------------------------------------------

/// Short quality badge (`playbackQualityShortLabel`, 00-api-quality-output.js).
/// `label` is the requested level ("hires", "lossless", …); unknown falls back
/// to the provider default.
pub fn quality_short_label(label: Option<&str>, source: &str) -> String {
    let provider = match source {
        "QQ" => "qq",
        "KG" => "kugou",
        "QS" => "qishui",
        _ => "netease",
    };
    let value = label.unwrap_or(match provider {
        "qq" | "kugou" => "lossless",
        "qishui" => "standard",
        _ => "hires",
    });
    match provider {
        "qishui" => "QS".to_string(),
        "qq" => match value {
            "hires" => "QQ Hires".to_string(),
            "exhigh" => "QQ 320".to_string(),
            "standard" => "QQ 128".to_string(),
            _ => "QQ SQ".to_string(),
        },
        "kugou" => match value {
            "hires" => "KG Hires".to_string(),
            "exhigh" => "KG 320".to_string(),
            "standard" => "KG 128".to_string(),
            _ => "KG SQ".to_string(),
        },
        _ => match value {
            "jymaster" => "母带".to_string(),
            "lossless" => "SQ".to_string(),
            "exhigh" => "HQ".to_string(),
            "standard" => "STD".to_string(),
            _ => "臻音".to_string(),
        },
    }
}

fn fmt_time(secs: f32) -> String {
    let secs = secs.max(0.0) as u32;
    format!("{}:{:02}", secs / 60, secs % 60)
}

fn draw_player(ui: &mut egui::Ui, painter: &egui::Painter, s: &mut UiState, full: Rect, mix: f32) {
    // Rise 36px and scale .972 -> 1 while fading in (original #bottom-bar:
    // translateY(36px) scale(.972), .46s cubic-bezier(.16,1,.3,1)).
    let full = full.translate(Vec2::new(0.0, 36.0 * (1.0 - mix)));

    // Controls auto-hide (original `fx.controlsAutoHide`, off by default):
    // 480 ms after the pointer leaves the bar the controls tuck away
    // (soft-hidden: translateY 88px) and a 164x4 handle appears.
    let bar_guess = Rect::from_min_size(
        Pos2::new(full.center().x - 540.0, full.bottom() - PLAYER_H - 16.0),
        Vec2::new(1080.0, PLAYER_H),
    );
    let pointer = ui.input(|i| i.pointer.hover_pos());
    let over_bar = pointer
        .map(|p| bar_guess.expand(18.0).contains(p) || p.y > full.bottom() - 60.0)
        .unwrap_or(false);
    if s.auto_hide_controls {
        if over_bar {
            s.controls_awake_at = s.now;
            s.controls_hidden = false;
        } else if s.now - s.controls_awake_at > 0.48 {
            s.controls_hidden = true;
        }
    } else {
        s.controls_hidden = false;
        s.controls_awake_at = s.now;
    }
    let hidden_anim = ui.ctx().animate_bool_with_time_and_easing(
        egui::Id::new(("mineradio", "controls-hidden")),
        s.controls_hidden,
        0.42,
        anim::ease_out_cubic,
    );
    if hidden_anim > 0.01 {
        draw_bottom_handle(ui, painter, s, full, hidden_anim, over_bar);
    }
    let full = full.translate(Vec2::new(0.0, 88.0 * hidden_anim));
    let mix = mix * (1.0 - hidden_anim);
    let w = if s.immersive {
        620.0
    } else {
        1080.0f32.min(full.width() - 56.0)
    };
    let rect = Rect::from_min_size(
        Pos2::new(full.center().x - w * 0.5, full.bottom() - PLAYER_H - 16.0),
        Vec2::new(w, PLAYER_H),
    );
    s.hot_rects.push(rect);
    for i in 0..6 {
        painter.rect_filled(rect.expand(i as f32 * 3.0), corner(50), black_a(9));
    }
    // Liquid glass, the original's
    // `backdrop-filter: url(#mineradio-control-glass-filter) saturate(1)` over
    // `rgba(0,0,0,.10)`, with the inset white rims from
    // `--saved-panel-glass-shadow`. The whole element sits at opacity .91.
    if mix > 0.02 {
        // `#bottom-bar.visible` sits at opacity .91; the rise-in multiplies it.
        glass(
            s,
            rect,
            50.0,
            [0.0, 0.0, 0.0, 0.10 * mix],
            1.8,
            1.16,
            mix,
            0.0,
            0.91 * mix,
        );
        painter.rect_filled(
            rect,
            corner(50),
            Color32::from_rgba_unmultiplied(3, 4, 6, (14.0 * mix) as u8),
        );
    } else {
        painter.rect_filled(rect, corner(50), Color32::from_rgba_unmultiplied(6, 8, 11, 200));
    }

    let track = s.active_track().clone();
    let dur = track.duration as f32;

    // progress line
    let pg = Rect::from_min_max(
        Pos2::new(rect.left() + 40.0, rect.top() + 10.0),
        Pos2::new(rect.right() - 40.0, rect.top() + 14.0),
    );
    let pg_resp = interact(ui, pg.expand2(Vec2::new(0.0, 8.0)), "progress", Sense::click_and_drag());
    // Original progress-seek rig: pointerdown pauses the audio while the
    // user scrubs (preview clock only), pointerup commits the seek and
    // resumes when it was playing before.
    if pg_resp.drag_started() {
        s.seek_drag = true;
    }
    if pg_resp.dragged() || pg_resp.clicked() {
        if let Some(p) = ui.input(|i| i.pointer.interact_pos()) {
            s.progress = ((p.x - pg.left()) / pg.width().max(1.0)).clamp(0.0, 1.0);
            if pg_resp.clicked() {
                s.seek_active = true;
            }
        }
    }
    if pg_resp.drag_stopped() {
        s.seek_drag = false;
        s.seek_active = true;
    }
    painter.rect_filled(pg, corner(2), white_a(28));
    let fill = Rect::from_min_max(pg.min, Pos2::new(pg.left() + pg.width() * s.progress, pg.bottom()));
    let pg_hover = hover_amount(ui, &pg_resp);
    painter.rect_filled(fill, corner(2), lerp_color(white_a(225), Color32::WHITE, pg_hover * 0.35));
    if pg_hover > 0.02 || pg_resp.dragged() {
        let thumb = 6.0 * pg_hover.max(if pg_resp.dragged() { 1.0 } else { 0.0 });
        painter.circle_filled(
            Pos2::new(pg.left() + pg.width() * s.progress, pg.center().y),
            thumb,
            Color32::WHITE,
        );
    }

    // left cluster
    let art = Rect::from_min_size(
        Pos2::new(rect.left() + 20.0, rect.center().y - 26.0 + 2.0),
        Vec2::splat(52.0),
    );
    if let Some(tex) = &s.cover_texture {
        rounded_texture(ui, tex, art, 20);
        painter.rect_stroke(art, corner(20), Stroke::new(1.0, white_a(26)), StrokeKind::Inside);
    } else {
        cover_art(painter, art, track.hue, 20);
    }
    // Track-switch spinner (`showLoading({trackSwitch:true})`): a rotating arc
    // over the dimmed cover while the next source resolves.
    if s.track_loading {
        painter.rect_filled(art, corner(20), black_a(150));
        let c = art.center();
        let phase = (s.now as f32 * 3.2) % std::f32::consts::TAU;
        let r = 11.0;
        let n = 24;
        for i in 0..n {
            let a0 = phase + i as f32 / n as f32 * std::f32::consts::TAU;
            let a1 = a0 + std::f32::consts::TAU / n as f32 * 0.55;
            let alpha = (i as f32 / n as f32 * 200.0) as u8 + 30;
            painter.line_segment(
                [
                    c + Vec2::new(a0.cos(), a0.sin()) * r,
                    c + Vec2::new(a1.cos(), a1.sin()) * r,
                ],
                Stroke::new(1.8, white_a(alpha)),
            );
        }
    }
    let title_text = truncate(&track.title, 130.0, 13.0);
    text_l(
        painter,
        Pos2::new(art.right() + 12.0, rect.center().y - 12.0),
        &title_text,
        13.0,
        ink(),
    );
    text_l(painter, Pos2::new(art.right() + 12.0, rect.center().y + 10.0), truncate(&track.artist, 130.0, 10.0), 10.0, muted());
    // Quality badge inline after the title (original .quality-pill); in the
    // 620px immersive bar there is no room, so it is dropped there too.
    let title_w = if s.immersive { 0.0 } else { painter
        .layout_no_wrap(title_text.clone(), FontId::proportional(13.0), ink())
        .size()
        .x
    };
    if !s.immersive {
        // `#quality-btn` short label (`playbackQualityShortLabel`): 母带 /
        // 臻音 / SQ / HQ / STD for NetEase, "QQ SQ" etc. for the others.
        let label = quality_short_label(s.quality_label.as_deref(), &track.source);
        let w = (label.len() as f32 * 6.2 + 12.0).max(30.0);
        let q = Rect::from_min_size(
            Pos2::new(art.right() + 12.0 + title_w + 8.0, rect.center().y - 20.0),
            Vec2::new(w, 15.0),
        );
        painter.rect_filled(q, corner(4), Color32::from_rgba_unmultiplied(86, 224, 255, 19));
        painter.rect_stroke(q, corner(4), Stroke::new(1.0, Color32::from_rgba_unmultiplied(86, 224, 255, 77)), StrokeKind::Inside);
        text_c(painter, q.center(), &label, 8.0, Color32::from_rgb(201, 245, 255));
    }
    // Left group: heart + collect to the right of the meta block. Immersive
    // mode narrows the bar to 620px, so the extra cluster is dropped there.
    let left_names: &[&str] = if s.immersive { &[] } else { &["heart", "collect"] };
    for (i, name) in left_names.iter().enumerate() {
        let r = Rect::from_center_size(
            Pos2::new(art.right() + 190.0 + i as f32 * 40.0, rect.center().y),
            Vec2::splat(36.0),
        );
        let resp = interact(ui, r, &format!("left-{name}"), Sense::click());
        let h = hover_amount(ui, &resp);
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if h > 0.005 {
            painter.circle_filled(r.center(), 14.0, white_a((14.0 * h) as u8));
        }
        let c = r.center();
        let col = lerp_color(white_a(190), ink(), h);
        if *name == "heart" {
            let hc = if s.liked { Color32::from_rgb(255, 122, 144) } else { col };
            text_c(painter, c, "♥", 16.0, hc);
            if resp.clicked() {
                s.liked = !s.liked;
                s.toast(if s.liked { "已喜欢" } else { "已取消喜欢" });
            }
        } else {
            painter.line_segment([c + Vec2::new(0.0, -6.0), c + Vec2::new(0.0, 6.0)], Stroke::new(1.4, col));
            painter.line_segment([c + Vec2::new(-6.0, 0.0), c + Vec2::new(6.0, 0.0)], Stroke::new(1.4, col));
            if resp.clicked() {
                s.toast("收藏到歌单");
            }
        }
    }

    // centre cluster (original #controls middle group)
    let center = Pos2::new(rect.center().x, rect.center().y);
    let order = ["mode", "cuefield", "prev", "play", "next", "list"];
    let btn = 36.0;
    let gap = 10.0;
    let total = 5.0 * btn + 58.0 + 5.0 * gap;
    let mut x = center.x - total * 0.5;
    let mut queue_btn = Rect::NOTHING;
    for name in order.iter() {
        let is_play = *name == "play";
        let sz = if is_play { 58.0 } else { btn };
        let r = Rect::from_center_size(Pos2::new(x + sz * 0.5, center.y), Vec2::splat(sz));
        x += sz + gap;
        let resp = interact(ui, r, &format!("player-{name}"), Sense::click());
        let is_play_btn = *name == "play";
        let (lift, fx_scale, press, icon_rot) =
            ctrl_fx(s, ui, &resp, name_id(name), is_play_btn);
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        // Composite transform: lift on hover, shrink on press, overshoot on
        // release (the release flick is baked into icon_rot).
        let r = Rect::from_center_size(
            r.center() - Vec2::new(0.0, lift - 2.0 * press),
            r.size() * fx_scale,
        );
        let h = s.btn_fx.get(name_id(name)).map(|f| f.hover).unwrap_or(0.0);
        if resp.clicked() {
            let col = if is_play_btn {
                Color32::from_rgb(255, 63, 85)
            } else {
                Color32::WHITE
            };
            s.pulses.push(Pulse {
                center: r.center(),
                radius: r.width() * 0.5,
                started: s.now,
                secs: if is_play_btn { 0.58 } else { 0.42 },
                color: col,
            });
        }
        if is_play {
            // Original #play-btn: 58px glass circle (dark, inner white rim,
            // accent glow on hover), -1px + 1.012 scale on hover, .965 held.
            let scale = fx_scale;
            let radius = sz * 0.5 * scale;
            let center = r.center() + Vec2::new(0.0, -1.0 * h);
            if h > 0.005 {
                painter.circle_filled(center, radius + 6.0 * h, Color32::from_rgba_unmultiplied(0, 245, 212, (13.0 * h) as u8));
            }
            painter.circle_filled(center, radius, Color32::from_rgba_unmultiplied(255, 255, 255, (10.0 + 6.0 * h) as u8));
            painter.circle_stroke(center, radius - 1.0, Stroke::new(1.0, white_a((88.0 + 20.0 * h) as u8)));
            painter.circle_stroke(center, radius - 5.0, Stroke::new(3.0, white_a((22.0 + 8.0 * h) as u8)));
            let col = white_a(245);
            let gs = 0.92 + 0.08 * scale;
            if s.playing {
                painter.rect_filled(
                    Rect::from_center_size(center + Vec2::new(-5.0 * gs, 0.0), Vec2::new(4.0, 16.0 * gs)),
                    corner(1),
                    col,
                );
                painter.rect_filled(
                    Rect::from_center_size(center + Vec2::new(5.0 * gs, 0.0), Vec2::new(4.0, 16.0 * gs)),
                    corner(1),
                    col,
                );
            } else {
                let c = center + Vec2::new(1.5 * gs, 0.0);
                painter.add(egui::Shape::convex_polygon(
                    vec![
                        c + Vec2::new(-4.0 * gs, -6.0 * gs),
                        c + Vec2::new(-4.0 * gs, 6.0 * gs),
                        c + Vec2::new(6.0 * gs, 0.0),
                    ],
                    col,
                    Stroke::NONE,
                ));
            }
            if resp.clicked() {
                s.play_toggle_request = true;
            }
        } else if h > 0.005 {
            painter.circle_filled(r.center(), r.width() * 0.38, white_a((14.0 * h) as u8));
        }
        let col = lerp_color(white_a(190), ink(), h);
        // Icon layer: release flick rotation + mode-pop spring.
        let mode_pop = if *name == "mode" {
            let age = (s.now - s.mode_pop_at).max(0.0) as f32;
            if s.mode_pop_at > 0.0 && age < 0.60 {
                // 0..0.16s: scale up to 1.12/4deg; 0.16..0.50s: back.out(2.1).
                if age < 0.16 {
                    let t = anim::ease_out_cubic(age / 0.16);
                    (1.0 + 0.12 * t, 4.0f32.to_radians() * t)
                } else {
                    let t = ((age - 0.16) / 0.34).clamp(0.0, 1.0);
                    let e = anim::ease_out_back(t, 2.1);
                    (1.12 + (1.0 - 1.12) * e, 4.0f32.to_radians() * (1.0 - e))
                }
            } else {
                (1.0, 0.0)
            }
        } else {
            (1.0, 0.0)
        };
        // Icon layer: the mode-pop spring and the release flick both scale
        // the icon around the button centre.
        let icon_scale = mode_pop.0 * (1.0 + 0.10 * fx_press_icon(icon_rot));
        let r = Rect::from_center_size(r.center(), r.size() * icon_scale);
        // Icon translation (release flick lifts the icon slightly).
        let icon_dy = -1.5 * fx_press_icon(icon_rot);
        let r = r.translate(Vec2::new(0.0, icon_dy));
        match *name {
            "mode" => {
                // One play-mode button cycling loop -> shuffle -> single
                // (original `cyclePlayMode`); accented when not looping.
                let c = r.center();
                let mcol = if s.play_mode != 0 { home_accent() } else { col };
                match s.play_mode {
                    1 => {
                        // Shuffle: two crossing arrows.
                        painter.line_segment([c + Vec2::new(-7.0, 4.0), c + Vec2::new(7.0, -4.0)], Stroke::new(1.3, mcol));
                        painter.line_segment([c + Vec2::new(-7.0, -4.0), c + Vec2::new(7.0, 4.0)], Stroke::new(1.3, mcol));
                        painter.line_segment([c + Vec2::new(7.0, -4.0), c + Vec2::new(3.5, -4.0)], Stroke::new(1.3, mcol));
                        painter.line_segment([c + Vec2::new(7.0, -4.0), c + Vec2::new(7.0, -0.5)], Stroke::new(1.3, mcol));
                    }
                    2 => {
                        // Single repeat: loop arrows with a "1".
                        painter.line_segment([c + Vec2::new(-7.0, 0.0), c + Vec2::new(7.0, 0.0)], Stroke::new(1.3, mcol));
                        painter.line_segment([c + Vec2::new(-7.0, 0.0), c + Vec2::new(-3.0, -4.0)], Stroke::new(1.3, mcol));
                        painter.line_segment([c + Vec2::new(7.0, 0.0), c + Vec2::new(3.0, 4.0)], Stroke::new(1.3, mcol));
                        text_c(painter, c + Vec2::new(0.0, 0.0), "1", 8.5, mcol);
                    }
                    _ => {
                        // Loop: plain repeat arrows.
                        painter.line_segment([c + Vec2::new(-7.0, 0.0), c + Vec2::new(7.0, 0.0)], Stroke::new(1.3, mcol));
                        painter.line_segment([c + Vec2::new(-7.0, 0.0), c + Vec2::new(-3.0, -4.0)], Stroke::new(1.3, mcol));
                        painter.line_segment([c + Vec2::new(7.0, 0.0), c + Vec2::new(3.0, 4.0)], Stroke::new(1.3, mcol));
                    }
                }
                if resp.clicked() {
                    s.play_mode = (s.play_mode + 1) % 3;
                    s.mode_pop_at = s.now;
                    // Entering shuffle re-orders once (`reorderQueueForShuffle-
                    // PlaybackOrder`), so "next" walks the permutation rather
                    // than re-rolling each track.
                    if s.play_mode == 1 {
                        s.rebuild_shuffle_order();
                    } else {
                        s.shuffle_order.clear();
                    }
                    s.toast(match s.play_mode {
                        1 => "播放模式: 随机播放",
                        2 => "播放模式: 单曲循环",
                        _ => "播放模式: 列表循环",
                    });
                }
            }
            "prev" | "next" => {
                let dir = if *name == "prev" { -1.0 } else { 1.0 };
                let c = r.center() + Vec2::new(dir * 1.0, 0.0);
                painter.add(egui::Shape::convex_polygon(
                    vec![
                        c + Vec2::new(-dir * 6.0, -5.0),
                        c + Vec2::new(-dir * 6.0, 5.0),
                        c + Vec2::new(dir * 4.0, 0.0),
                    ],
                    col,
                    Stroke::NONE,
                ));
                painter.line_segment(
                    [c + Vec2::new(-dir * 7.5, -5.0), c + Vec2::new(-dir * 7.5, 5.0)],
                    Stroke::new(1.4, col),
                );
                if resp.clicked() {
                    if *name == "prev" {
                        s.prev_track();
                    } else {
                        s.next_track();
                    }
                }
            }
            "cuefield" => {
                // Equalizer glyph: three bars, accent colour when armed.
                let c = r.center();
                let on = s.cuefield;
                let col = if on {
                    Color32::from_rgb(0, 245, 212)
                } else {
                    col
                };
                for (i, hh) in [7.0f32, 13.0, 9.0].iter().enumerate() {
                    painter.rect_filled(
                        Rect::from_center_size(
                            c + Vec2::new((i as f32 - 1.0) * 4.5, 0.0),
                            Vec2::new(2.2, *hh),
                        ),
                        corner(1),
                        col,
                    );
                }
                if resp.clicked() {
                    s.cuefield = !s.cuefield;
                    s.toast(if s.cuefield {
                        "Cuefield 自动混音已开启"
                    } else {
                        "Cuefield 自动混音已关闭"
                    });
                }
            }
            "list" => {
                queue_btn = r;
                let c = r.center();
                for i in -1..=1 {
                    painter.line_segment(
                        [c + Vec2::new(-7.0, i as f32 * 4.5), c + Vec2::new(7.0, i as f32 * 4.5)],
                        Stroke::new(1.3, col),
                    );
                }
                if resp.clicked() {
                    s.mini_queue_open = !s.mini_queue_open;
                    if s.mini_queue_open {
                        s.mini_queue_at = s.now;
                    }
                }
            }
            _ => {}
        }
    }

    // Mini queue popover (original #mini-queue-popover: 420 wide, 16 radius,
    // rides 14px above the bar, row list scrollable).
    let mq_anim = ui.ctx().animate_bool_with_time_and_easing(
        egui::Id::new(("mineradio", "mini-queue-anim")),
        s.mini_queue_open,
        0.18,
        anim::ease_out_cubic,
    );
    if s.mini_queue_open || mq_anim > 0.01 {
        let mq_w = 420.0f32.min(full.width() - 32.0);
        let rows = 8.0f32;
        let mq_h = (s.queue.len() as f32 * 34.0 + 52.0).clamp(120.0, rows * 34.0 + 52.0);
        let mq_scale = 0.98 + 0.02 * mq_anim;
        let mq_base = Rect::from_min_size(
            Pos2::new(rect.right() - mq_w, rect.top() - 14.0 - mq_h),
            Vec2::new(mq_w, mq_h),
        );
        let mq = Rect::from_center_size(
            mq_base.center() + Vec2::new(0.0, 12.0 * (1.0 - mq_anim)),
            mq_base.size() * mq_scale,
        );
        let p = &painter_alpha(painter, mq_anim);
        // Non-blocking outside click: the rest of the UI keeps working while
        // the popover is open; a click anywhere outside closes it.
        if s.mini_queue_open && ui.input(|i| i.pointer.any_click()) {
            if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                if !mq.contains(pos) && !queue_btn.contains(pos) {
                    s.mini_queue_open = false;
                }
            }
        }
        s.hot_rects.push(mq);
        panel(p, mq, 16, Color32::from_rgba_unmultiplied(10, 12, 17, 228));
        text_l(p, Pos2::new(mq.left() + 16.0, mq.top() + 22.0), "当前队列", 13.0, ink());
        text_r(
            p,
            Pos2::new(mq.right() - 42.0, mq.top() + 22.0),
            format!("{} 首", s.queue.len()),
            10.0,
            muted(),
        );
        let close = Rect::from_center_size(Pos2::new(mq.right() - 24.0, mq.top() + 22.0), Vec2::splat(22.0));
        let close_resp = interact(ui, close, "mini-queue-close", Sense::click());
        if close_resp.clicked() {
            s.mini_queue_open = false;
        }
        text_c(p, close.center(), "×", 14.0, lerp_color(muted(), ink(), hover_amount(ui, &close_resp)));
        let mq_open_at = s.mini_queue_at;
        let mut y = mq.top() + 44.0;
        for (i, t) in s.queue.iter().take(8).enumerate() {
            // Rows stagger (original `animateListItems(y:6, stagger:.010,
            // .20s, limit 16)`).
            let age = (s.now - mq_open_at).max(0.0) as f32;
            let t_in = ((age - i as f32 * 0.010) / 0.20).clamp(0.0, 1.0);
            let st = anim::ease_out_cubic(t_in);
            let row = Rect::from_min_size(
                Pos2::new(mq.left() + 8.0, y + 6.0 * (1.0 - st)),
                Vec2::new(mq.width() - 16.0, 30.0),
            );
            if row.bottom() > mq.bottom() - 6.0 {
                break;
            }
            let resp = interact(ui, row, &format!("mini-queue-row-{i}"), Sense::click());
            let rh = hover_anim(ui, &resp, HOVER_ROW_S);
            let active = i == s.active;
            if active {
                p.rect_filled(row, corner(9), Color32::from_rgba_unmultiplied(0, 245, 212, 18));
            } else if rh > 0.005 {
                p.rect_filled(row, corner(9), white_a((10.0 * rh) as u8));
            }
            text_l(
                p,
                Pos2::new(row.left() + 10.0, row.center().y),
                truncate(&t.title, row.width() - 120.0, 12.0),
                12.0,
                if active { home_accent() } else { ink() },
            );
            text_r(p, Pos2::new(row.right() - 10.0, row.center().y), t.artist.as_str(), 9.5, muted());
            if resp.clicked() {
                s.active = i;
                s.playing = true;
                s.home = false;
                s.mini_queue_open = false;
            }
            y += 32.0;
        }
    }

    // right cluster
    let mut x = rect.right() - 18.0;
    let time_w = 86.0;
    let total_secs = dur * s.progress;
    text_r(
        painter,
        Pos2::new(x, rect.center().y + 2.0),
        format!("{} / {}", fmt_time(total_secs), fmt_time(dur)),
        12.0,
        white_a(128),
    );
    x -= time_w;
    let buttons = ["fullscreen", "immersive", "hide", "volume", "lyrics-timing"];
    let mut volume_btn = Rect::NOTHING;
    for name in buttons {
        let r = Rect::from_center_size(Pos2::new(x - 18.0, rect.center().y), Vec2::new(30.0, 30.0));
        x -= 36.0;
        let resp = interact(ui, r, &format!("right-{name}"), Sense::click());
        let h = hover_amount(ui, &resp);
        if h > 0.005 {
            painter.circle_filled(r.center(), 14.0, white_a((14.0 * h) as u8));
        }
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let c = r.center();
        let col = lerp_color(white_a(180), ink(), h);
        match name {
            "lyrics-timing" => {
                // 词 timing offset chip (original per-song 0.1 s steps).
                let offset = s.lyric_timing_offset;
                text_c(painter, c, "词", 12.0, col);
                if offset.abs() >= 0.05 {
                    let sign = if offset > 0.0 { "+" } else { "-" };
                    let chip = Rect::from_min_size(
                        c + Vec2::new(-9.0, -18.0),
                        Vec2::new(18.0, 10.0),
                    );
                    painter.rect_filled(chip, corner(4), white_a(26));
                    text_c(
                        painter,
                        chip.center(),
                        format!("{sign}{}", (offset.abs() * 10.0).round() as i32),
                        7.5,
                        champagne(),
                    );
                }
                if resp.clicked() {
                    s.lyric_timing_open = !s.lyric_timing_open;
                }
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
            }
            "fullscreen" => {
                painter.line_segment([c + Vec2::new(-7.0, -2.0), c + Vec2::new(-7.0, -7.0)], Stroke::new(1.3, col));
                painter.line_segment([c + Vec2::new(-7.0, -7.0), c + Vec2::new(-2.0, -7.0)], Stroke::new(1.3, col));
                painter.line_segment([c + Vec2::new(7.0, -2.0), c + Vec2::new(7.0, -7.0)], Stroke::new(1.3, col));
                painter.line_segment([c + Vec2::new(7.0, -7.0), c + Vec2::new(2.0, -7.0)], Stroke::new(1.3, col));
                painter.line_segment([c + Vec2::new(-7.0, 2.0), c + Vec2::new(-7.0, 7.0)], Stroke::new(1.3, col));
                painter.line_segment([c + Vec2::new(-7.0, 7.0), c + Vec2::new(-2.0, 7.0)], Stroke::new(1.3, col));
                painter.line_segment([c + Vec2::new(7.0, 2.0), c + Vec2::new(7.0, 7.0)], Stroke::new(1.3, col));
                painter.line_segment([c + Vec2::new(7.0, 7.0), c + Vec2::new(2.0, 7.0)], Stroke::new(1.3, col));
                if resp.clicked() {
                    s.fullscreen = !s.fullscreen;
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Fullscreen(s.fullscreen));
                }
            }
            "immersive" => {
                painter.circle_stroke(c, 7.0, Stroke::new(1.2, col));
                painter.circle_filled(c, 2.2, col);
                if resp.clicked() {
                    s.immersive = !s.immersive;
                    s.toast(if s.immersive { "沉浸模式" } else { "已退出沉浸模式" });
                }
            }
            "hide" => {
                painter.rect_stroke(
                    Rect::from_center_size(c, Vec2::new(14.0, 9.0)),
                    corner(4),
                    Stroke::new(1.2, col),
                    StrokeKind::Inside,
                );
                painter.line_segment([c + Vec2::new(-3.0, 0.0), c + Vec2::new(3.0, 0.0)], Stroke::new(1.2, col));
                if resp.clicked() {
                    s.auto_hide_controls = !s.auto_hide_controls;
                    s.controls_awake_at = s.now;
                    s.toast(if s.auto_hide_controls {
                        "控制台自动隐藏：开"
                    } else {
                        "控制台自动隐藏：关"
                    });
                }
            }
            "volume" => {
                volume_btn = r;
                painter.line_segment([c + Vec2::new(-7.0, -3.0), c + Vec2::new(-3.0, -3.0)], Stroke::new(1.3, col));
                painter.line_segment([c + Vec2::new(-3.0, -3.0), c + Vec2::new(2.0, -7.0)], Stroke::new(1.3, col));
                painter.line_segment([c + Vec2::new(-3.0, 3.0), c + Vec2::new(2.0, 7.0)], Stroke::new(1.3, col));
                painter.line_segment([c + Vec2::new(-3.0, -3.0), c + Vec2::new(-3.0, 3.0)], Stroke::new(1.3, col));
                painter.line_segment([c + Vec2::new(-3.0, 3.0), c + Vec2::new(-7.0, 3.0)], Stroke::new(1.3, col));
                painter.circle_stroke(c + Vec2::new(4.0, 0.0), 6.0, Stroke::new(1.0, col));
                if resp.clicked() {
                    s.volume_open = !s.volume_open;
                }
            }
            _ => {}
        }
    }

    // Original opens the volume popover on hover (.volume-control:hover);
    // do the same by treating hover as open.
    let vol_hover = ui
        .input(|i| i.pointer.hover_pos())
        .map(|p| volume_btn.expand(6.0).contains(p))
        .unwrap_or(false);
    let vol_open = s.volume_open || vol_hover;
    let vol_anim = ui.ctx().animate_bool_with_time_and_easing(
        egui::Id::new(("mineradio", "volume-pop-anim")),
        vol_open,
        0.16,
        anim::ease_out_cubic,
    );
    if vol_open || vol_anim > 0.01 {
        let pop = Rect::from_min_size(
            Pos2::new(
                (volume_btn.center().x - 113.0).clamp(full.left() + 8.0, full.right() - 234.0),
                rect.top() - 54.0 + 6.0 * (1.0 - vol_anim),
            ),
            Vec2::new(226.0, 40.0),
        );
        let painter = &painter_alpha(painter, vol_anim);
        if outside_click(ui, full, pop, "volume-pop") {
            s.volume_open = false;
        }
        panel(painter, pop, 14, Color32::from_rgba_unmultiplied(10, 12, 17, 238));
        let slider = Rect::from_min_max(
            Pos2::new(pop.left() + 16.0, pop.center().y - 2.0),
            Pos2::new(pop.right() - 44.0, pop.center().y + 2.0),
        );
        painter.rect_filled(slider, corner(2), white_a(30));
        let fill = Rect::from_min_max(
            slider.min,
            Pos2::new(slider.left() + slider.width() * s.volume, slider.bottom()),
        );
        painter.rect_filled(fill, corner(2), white_a(210));
        painter.circle_filled(
            Pos2::new(slider.left() + slider.width() * s.volume, slider.center().y),
            5.0,
            Color32::WHITE,
        );
        let sr = interact(ui, slider.expand2(Vec2::new(0.0, 8.0)), "volume-slider", Sense::click_and_drag());
        if sr.dragged() || sr.clicked() {
            if let Some(p) = ui.input(|i| i.pointer.interact_pos()) {
                s.volume = ((p.x - slider.left()) / slider.width().max(1.0)).clamp(0.0, 1.0);
            }
        }
        text_r(
            painter,
            Pos2::new(pop.right() - 12.0, pop.center().y),
            format!("{}%", (s.volume * 100.0) as i32),
            10.0,
            muted(),
        );
    }
}

// ---------------------------------------------------------------------------
// lyric stage (2D fallback until the 3D mesh stage lands)
// ---------------------------------------------------------------------------

fn draw_lyrics(painter: &egui::Painter, s: &UiState, full: Rect, now: f64) {
    if s.lyrics.is_empty() {
        return;
    }
    let idx = s.lyric_index.min(s.lyrics.len() - 1);
    let fade = s.lyric_mix.value().clamp(0.0, 1.0);
    let prev = s
        .lyric_prev
        .filter(|p| *p < s.lyrics.len() && *p != idx);
    let center = Pos2::new(full.center().x, full.center().y - 30.0);
    let gap = if s.immersive { 62.0 } else { 52.0 };
    let active_size = if s.immersive { 46.0 } else { 38.0 };

    // Gentle 0.3 Hz breathing glow instead of fixed halo layers.
    let pulse = 0.80 + 0.20 * (0.5 + 0.5 * (now as f32 * 1.9).sin());

    // Slide the whole column from the previous index to the new one while the
    // two active lines crossfade.
    let stage_shift = prev
        .map(|p| (p as f32 - idx as f32) * gap * (1.0 - fade))
        .unwrap_or(0.0);

    for off in -2i32..=2 {
        let i = idx as i32 + off;
        if i < 0 || i as usize >= s.lyrics.len() {
            continue;
        }
        let text = &s.lyrics[i as usize];
        if text.trim().is_empty() {
            continue;
        }
        let i_usize = i as usize;
        let is_prev = Some(i_usize) == prev;
        let mut y = center.y + off as f32 * gap + stage_shift;
        if off == 0 {
            // New active line: fade in 0.22s while rising 8px.
            y += 8.0 * (1.0 - fade);
            let glow1 = 22.0 * pulse * fade;
            let glow2 = 40.0 * pulse * fade;
            painter.text(
                Pos2::new(center.x, y),
                Align2::CENTER_CENTER,
                text,
                FontId::proportional(active_size + 4.0),
                Color32::from_rgba_unmultiplied(255, 240, 184, glow1 as u8),
            );
            painter.text(
                Pos2::new(center.x, y),
                Align2::CENTER_CENTER,
                text,
                FontId::proportional(active_size + 1.0),
                Color32::from_rgba_unmultiplied(255, 240, 184, glow2 as u8),
            );
            painter.text(
                Pos2::new(center.x, y),
                Align2::CENTER_CENTER,
                text,
                FontId::proportional(active_size),
                Color32::from_rgba_unmultiplied(255, 248, 226, (255.0 * fade) as u8),
            );
        } else {
            // Neighbours; the outgoing active line starts large and bright,
            // then recedes to neighbour size while fading out.
            let a = if off.abs() == 1 { 120.0 } else { 54.0 };
            if is_prev {
                // `lyr-out`: flies to (+60, -40) and shrinks to .78 while the
                // new line takes over.
                let t_out = 1.0 - fade;
                let e_out = anim::Easing::Bezier55_0_85_45.eval(t_out);
                let size = active_size * (1.0 - 0.22 * e_out);
                let alpha = (255.0 * (1.0 - t_out)).clamp(0.0, 255.0) as u8;
                y += -40.0 * e_out;
                let x = center.x + 60.0 * e_out;
                painter.text(
                    Pos2::new(x, y),
                    Align2::CENTER_CENTER,
                    text,
                    FontId::proportional(size),
                    Color32::from_rgba_unmultiplied(232, 236, 239, alpha),
                );
            } else {
                painter.text(
                    Pos2::new(center.x, y),
                    Align2::CENTER_CENTER,
                    text,
                    FontId::proportional(active_size * 0.58),
                    Color32::from_rgba_unmultiplied(232, 236, 239, a as u8),
                );
            }
        }
    }
    // Fine accent line under the active row (kept, with the glow pulse).
    let line_w = 54.0;
    let line_y = center.y + 8.0 * (1.0 - fade) + active_size * 0.8;
    painter.line_segment(
        [
            Pos2::new(center.x - line_w * 0.5, line_y),
            Pos2::new(center.x + line_w * 0.5, line_y),
        ],
        Stroke::new(
            1.0,
            Color32::from_rgba_unmultiplied(255, 240, 184, (80.0 * pulse * fade) as u8),
        ),
    );
}

/// Lyric timing popover: ±0.1 s per step, persisted per song by the caller
/// (original `06-lyric-timing-offset.js`).
fn draw_lyric_timing_popover(ui: &mut egui::Ui, painter: &egui::Painter, s: &mut UiState, full: Rect) {
    if !s.lyric_timing_open {
        return;
    }
    let anchor = Pos2::new(full.right() - 250.0, full.bottom() - 170.0);
    let rect = Rect::from_min_size(anchor, Vec2::new(190.0, 74.0));
    if outside_click(ui, full, rect, "lyric-timing") {
        s.lyric_timing_open = false;
    }
    panel(painter, rect, 14, Color32::from_rgba_unmultiplied(10, 12, 17, 242));
    text_l(painter, Pos2::new(rect.left() + 14.0, rect.top() + 20.0), "歌词提前 / 延后", 10.5, white_a(190));
    let offset = s.lyric_timing_offset;
    text_c(
        painter,
        Pos2::new(rect.center().x, rect.top() + 40.0),
        if offset.abs() < 0.05 {
            "已同步".to_string()
        } else if offset > 0.0 {
            format!("提前 {:.1} 秒", offset)
        } else {
            format!("延后 {:.1} 秒", -offset)
        },
        12.0,
        if offset.abs() < 0.05 { muted() } else { champagne() },
    );
    let minus = Rect::from_min_size(Pos2::new(rect.left() + 14.0, rect.bottom() - 26.0), Vec2::new(28.0, 20.0));
    let plus = Rect::from_min_size(Pos2::new(rect.right() - 42.0, rect.bottom() - 26.0), Vec2::new(28.0, 20.0));
    let reset = Rect::from_min_size(Pos2::new(rect.center().x - 24.0, rect.bottom() - 26.0), Vec2::new(48.0, 20.0));
    if pill(ui, painter, minus, "−0.1", "lyr-minus", false, true).clicked() {
        s.lyric_timing_offset = (s.lyric_timing_offset - 0.1).clamp(-5.0, 5.0);
    }
    if pill(ui, painter, plus, "+0.1", "lyr-plus", false, true).clicked() {
        s.lyric_timing_offset = (s.lyric_timing_offset + 0.1).clamp(-5.0, 5.0);
    }
    if pill(ui, painter, reset, "归零", "lyr-reset", false, true).clicked() {
        s.lyric_timing_offset = 0.0;
    }
    if ui.input(|i| i.pointer.any_click()) && ui.input(|i| i.pointer.interact_pos()).map(|p| !rect.contains(p)).unwrap_or(false) {
        s.lyric_timing_open = false;
    }
}

// ---------------------------------------------------------------------------
// playlist panel
// ---------------------------------------------------------------------------

fn draw_playlist_panel(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    s: &mut UiState,
    full: Rect,
    mix: f32,
) {
    let mix = mix.clamp(0.0, 1.0);
    // Slide in from the left (-60px) while fading (opacity + this offset).
    // Original: translate3d(calc(-100% - 64px), 0, 0) -> 0.
    let offset = Vec2::new(-404.0 * (1.0 - mix), 0.0);
    let painter = &painter_alpha(painter, mix);
    let rect = Rect::from_min_size(
        Pos2::new(full.left() + 32.0, full.top() + 78.0),
        Vec2::new(340.0, (full.height() - 120.0).min(720.0)),
    )
    .translate(offset);
    s.hot_rects.push(rect);
    if outside_click(ui, full, rect, "playlist") {
        s.playlist_open = false;
    }
    // `#playlist-panel`: `rgba(12,12,18,.42)` under `blur(40px) saturate(1.4)`.
    // Over the home dashboard the glass would show an unrelated refraction
    // (egui content is not part of the backdrop), so it falls back to the
    // original's near-opaque panel fill there.
    let over_dashboard = s.home_mix.value() > 0.5;
    if !over_dashboard {
        glass(
            s,
            rect,
            20.0,
            [0.047, 0.047, 0.07, 0.42 * mix],
            1.4,
            1.0,
            0.0,
            40.0,
            mix,
        );
    }
    panel(
        painter,
        rect,
        20,
        Color32::from_rgba_unmultiplied(
            8,
            10,
            14,
            if over_dashboard { (238.0 * mix) as u8 } else { (70.0 * mix) as u8 },
        ),
    );
    text_l(painter, Pos2::new(rect.left() + 18.0, rect.top() + 26.0), "歌单 / 队列", 14.0, ink());
    text_l(painter, Pos2::new(rect.left() + 18.0, rect.top() + 46.0), "QUEUE · 鼠标移开自动隐藏", 9.0, muted());
    let shuffle = Rect::from_min_size(Pos2::new(rect.right() - 76.0, rect.top() + 16.0), Vec2::new(58.0, 24.0));
    if pill(ui, painter, shuffle, "随机", "playlist-shuffle", false, true).clicked() {
        // Really reorder the queue (original `reorderQueueForShufflePlayback-
        // Order`): the app shuffles the rows and the provider track list in
        // lockstep so playback indices stay aligned.
        s.queue_shuffle_request = true;
        s.toast("已随机排序队列");
    }
    let tabs = ["当前队列", "我的歌单", "我的播客"];
    let tab_w = 82.0;
    for (i, tab) in tabs.iter().enumerate() {
        let r = Rect::from_min_size(
            Pos2::new(rect.left() + 14.0 + i as f32 * (tab_w + 6.0), rect.top() + 62.0),
            Vec2::new(tab_w, 24.0),
        );
        if pill(ui, painter, r, tab, &format!("playlist-tab-{i}"), s.playlist_tab == i, true).clicked() {
            s.playlist_tab = i;
        }
    }
    let list_top = rect.top() + 98.0;
    if s.playlist_tab == 2 {
        text_c(painter, Pos2::new(rect.center().x, list_top + 60.0), "登录后显示我的播客", 12.0, muted());
        return;
    }
    let rows = if s.playlist_tab == 1 {
        vec![
            ("我的歌单", "55 首 · 云音乐私人雷达", 0.55),
            ("你喜欢的歌曲重新上架", "36 首 · 幻想的旅人", 0.94),
            ("6.30", "341 首 · 幻想的旅人", 0.08),
            ("第二级", "264 首 · 幻想的旅人", 0.85),
            ("第一级", "277 首 · 幻想的旅人", 0.02),
            ("Burning Man", "3 首 · 幻想的旅人", 0.98),
        ]
    } else {
        Vec::new()
    };
    if s.playlist_tab == 0 {
        // Rows stagger in from the panel-open clock (original
        // `animateListItems(x:-8, y:6, stagger:.01, .20s, limit 16)`).
        let stagger_age = (s.now - s.playlist_rows_at).max(0.0) as f32;
        let mut y = list_top;
        for (i, track) in s.queue.clone().iter().enumerate() {
            let t = ((stagger_age - i as f32 * 0.010) / 0.20).clamp(0.0, 1.0);
            let st = if i < 16 { anim::ease_out_cubic(t) } else { 1.0 };
            let row = Rect::from_min_size(
                Pos2::new(rect.left() + 10.0 - 8.0 * (1.0 - st), y + 6.0 * (1.0 - st)),
                Vec2::new(rect.width() - 20.0, 58.0),
            );
            let resp = interact(ui, row, &format!("queue-row-{i}"), Sense::click());
            let rh = hover_anim(ui, &resp, HOVER_ROW_S);
            if s.active == i {
                painter.rect_filled(row, corner(12), white_a((18.0 + 4.0 * rh) as u8));
            } else if rh > 0.005 {
                painter.rect_filled(row, corner(12), white_a((10.0 * rh) as u8));
            }
            if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            let art = Rect::from_min_size(Pos2::new(row.left() + 6.0, row.center().y - 21.0), Vec2::splat(42.0));
            track_art(ui, painter, s, art, track, 10);
            text_l(
                painter,
                Pos2::new(art.right() + 10.0, row.center().y - 9.0),
                truncate(&track.title, row.width() - 120.0, 12.5),
                12.5,
                ink(),
            );
            text_l(painter, Pos2::new(art.right() + 10.0, row.center().y + 9.0), truncate(&track.artist, row.width() - 120.0, 10.0), 10.0, muted());
            text_r(
                painter,
                Pos2::new(row.right() - 10.0, row.center().y),
                track.source,
                9.0,
                source_color(track.source),
            );
            if resp.clicked() {
                s.active = i;
                s.playing = true;
                s.home = false;
            }
            y += 62.0;
        }
    } else {
        let mut y = list_top;
        for (i, (title, sub, hue)) in rows.iter().enumerate() {
            let row = Rect::from_min_size(Pos2::new(rect.left() + 10.0, y), Vec2::new(rect.width() - 20.0, 62.0));
            let resp = interact(ui, row, &format!("playlist-row-{i}"), Sense::click());
            let rh = hover_anim(ui, &resp, HOVER_ROW_S);
            if rh > 0.005 {
                painter.rect_filled(row, corner(12), white_a((10.0 * rh) as u8));
            }
            if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            let art = Rect::from_min_size(Pos2::new(row.left() + 6.0, row.center().y - 22.0), Vec2::splat(44.0));
            cover_art(painter, art, *hue, 10);
            text_l(painter, Pos2::new(art.right() + 10.0, row.center().y - 9.0), truncate(title, row.width() - 110.0, 12.5), 12.5, ink());
            text_l(painter, Pos2::new(art.right() + 10.0, row.center().y + 9.0), truncate(sub, row.width() - 110.0, 9.5), 9.5, muted());
            if resp.clicked() {
                s.toast("歌单详情将在 M4 接入");
            }
            y += 66.0;
        }
    }
}

// ---------------------------------------------------------------------------
// FX console
// ---------------------------------------------------------------------------

const PRESET_ORDER: [u32; 13] = [0, 9, 10, 11, 12, 6, 7, 8, 5, 4, 2, 1, 3];

fn preset_names() -> [(&'static str, &'static str, f32); 13] {
    [
        ("emily 专辑封面", "封面粒子 · 快速入场", 0.55),
        ("月蚀圣环", "日蚀轨道 · 冷金月冕", 0.12),
        ("雨幕霓虹", "城市雨丝 · 色谱残光", 0.70),
        ("折光蝶群", "折纸阵群 · 光蝶迁徒", 0.45),
        ("深海绽放", "生物荧光 · 潮汐花冠", 0.52),
        ("安魂", "暗骸 · YUI7W", 0.08),
        ("音域回响", "Sonic Topography", 0.60),
        ("音域回响", "Sonic Workshop", 0.30),
        ("星河", "壁纸脉冲", 0.85),
        ("唱片", "黑胶唱片", 0.02),
        ("星球", "轨道星球", 0.58),
        ("滚筒", "隧道自旋", 0.66),
        ("虚空", "极简背景", 0.0),
    ]
}

fn draw_fx_panel(ui: &mut egui::Ui, painter: &egui::Painter, s: &mut UiState, full: Rect, mix: f32) {
    let mix = mix.clamp(0.0, 1.0);
    // Enter from +80px right, 18px down and scale .97 -> 1.
    let scale = 0.96 + 0.04 * mix;
    let w = 444.0f32.min(full.width() - 48.0);
    let h = (full.height() - 132.0).min(650.0);
    let base = Rect::from_min_size(Pos2::new(full.right() - w - 24.0, full.bottom() - 92.0 - h), Vec2::new(w, h));
    let rect = Rect::from_center_size(
        base.center() + Vec2::new(32.0 * (1.0 - mix), 18.0 * (1.0 - mix)),
        base.size() * scale,
    );
    let painter = &painter_alpha(painter, mix);
    s.hot_rects.push(rect);
    if outside_click(ui, full, rect, "fx-console") {
        s.fx_open = false;
        s.fx_pinned = false;
    }
    // `#fx-panel`: `--glass-bg` gradient over `blur(44px) saturate(1.34)`, with
    // the same dashboard fallback as the playlist panel.
    let over_dashboard = s.home_mix.value() > 0.5;
    if !over_dashboard {
        glass(
            s,
            rect,
            20.0,
            [0.055, 0.06, 0.065, 0.7 * mix],
            1.34,
            1.0,
            0.0,
            44.0,
            mix,
        );
    }
    panel(
        painter,
        rect,
        20,
        Color32::from_rgba_unmultiplied(
            6,
            8,
            10,
            if over_dashboard { (244.0 * mix) as u8 } else { (80.0 * mix) as u8 },
        ),
    );
    text_l(painter, Pos2::new(rect.left() + 18.0, rect.top() + 26.0), "视觉控制台", 14.0, ink());
    text_l(painter, Pos2::new(rect.left() + 18.0, rect.top() + 46.0), "MINERADIO VISUALS · 鼠标移开自动隐藏", 9.0, muted());
    let close = Rect::from_min_size(Pos2::new(rect.right() - 34.0, rect.top() + 14.0), Vec2::new(20.0, 20.0));
    let close_resp = interact(ui, close, "fx-close", Sense::click());
    let close_h = hover_amount(ui, &close_resp);
    if close_h > 0.005 {
        painter.circle_filled(close.center(), 10.0, white_a((20.0 * close_h) as u8));
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    text_c(painter, close.center(), "×", 13.0, lerp_color(muted(), ink(), close_h));
    if close_resp.clicked() {
        s.fx_open = false;
        s.fx_pinned = false;
    }

    let tabs = ["常用", "界面", "歌词", "动效", "歌单架", "系统"];
    let tab_w = 54.0;
    for (i, tab) in tabs.iter().enumerate() {
        let r = Rect::from_min_size(
            Pos2::new(rect.left() + 18.0 + i as f32 * (tab_w + 5.0), rect.top() + 66.0),
            Vec2::new(tab_w, 24.0),
        );
        if pill(ui, painter, r, tab, &format!("fx-tab-{i}"), s.fx_tab == i, true).clicked() {
            s.fx_tab = i;
        }
    }
    let sep_y = rect.top() + 100.0;
    painter.line_segment(
        [Pos2::new(rect.left() + 18.0, sep_y), Pos2::new(rect.right() - 18.0, sep_y)],
        Stroke::new(1.0, white_a(14)),
    );

    let content = Rect::from_min_max(
        Pos2::new(rect.left() + 18.0, sep_y + 12.0),
        Pos2::new(rect.right() - 18.0, rect.bottom() - 16.0),
    );
    if s.fx_tab == 5 {
        draw_fx_system_tab(ui, painter, s, content);
        return;
    }
    if s.fx_tab != 0 {
        draw_fx_tab_content(ui, painter, s, content);
        return;
    }
    let presets = preset_names();
    let cols = 2;
    let cw = (content.width() - 10.0) / cols as f32;
    let ch = 56.0;
    let mut y = content.top();
    for (i, (name, sub, hue)) in presets.iter().enumerate() {
        let preset_id = PRESET_ORDER[i];
        let col = i % cols;
        let row = i / cols;
        let r = Rect::from_min_size(
            Pos2::new(content.left() + col as f32 * (cw + 10.0), content.top() + row as f32 * (ch + 6.0)),
            Vec2::new(cw, ch),
        );
        if r.bottom() > content.bottom() {
            break;
        }
        let resp = interact(ui, r, &format!("preset-{i}"), Sense::click());
        let hover = hover_anim(ui, &resp, HOVER_FAST_S);
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        // 1px lift + slight scale; the fill and border fade instead of popping.
        let r = lift_scale(r, 1.0 * hover, 1.0 + 0.004 * hover);
        painter.rect_filled(
            r,
            corner(12),
            lerp_color(
                Color32::from_rgba_unmultiplied(16, 19, 24, 230),
                Color32::from_rgba_unmultiplied(22, 26, 33, 238),
                hover,
            ),
        );
        if s.selected_preset == preset_id {
            painter.rect_stroke(r, corner(12), Stroke::new(1.0, white_a(44)), StrokeKind::Inside);
        } else if hover > 0.005 {
            painter.rect_stroke(
                r,
                corner(12),
                Stroke::new(1.0, white_a((44.0 * hover) as u8)),
                StrokeKind::Inside,
            );
        }
        let art = Rect::from_min_size(Pos2::new(r.left() + 8.0, r.top() + 9.0), Vec2::new(38.0, r.height() - 18.0));
        cover_art(painter, art, *hue, 8);
        text_l(painter, Pos2::new(art.right() + 8.0, r.top() + 20.0), truncate(name, r.width() - 64.0, 10.5), 10.5, ink());
        text_l(painter, Pos2::new(art.right() + 8.0, r.top() + 37.0), truncate(sub, r.width() - 64.0, 8.0), 8.0, muted());
        if resp.clicked() {
            s.selected_preset = preset_id;
            s.toast(format!("已选择视觉预设：{name}"));
        }
        y += ch + 6.0;
        let _ = row;
    }

    // Live controls under the preset grid (常用 page).
    let controls_top = (y + 14.0).min(content.bottom() - 74.0);
    let mut cy = controls_top;
    fx_slider(ui, painter, content, &mut cy, "强度", &mut s.fx.intensity, (0.3, 1.6), "fx-intensity");
    fx_slider(ui, painter, content, &mut cy, "速度", &mut s.fx.speed, (0.2, 3.0), "fx-speed");
}

/// Draggable FX slider row: label on the left, value on the right. Advances
/// `y` by one row height (32 px) and returns whether the value changed.
#[allow(clippy::too_many_arguments)]
fn fx_slider(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    content: Rect,
    y: &mut f32,
    label: &str,
    value: &mut f32,
    range: (f32, f32),
    id: &str,
) -> bool {
    let cy = *y;
    if cy + 28.0 > content.bottom() {
        return false;
    }
    text_l(
        painter,
        Pos2::new(content.left(), cy + 12.0),
        label,
        10.5,
        white_a(180),
    );
    let track = Rect::from_min_max(
        Pos2::new(content.left() + 88.0, cy + 9.0),
        Pos2::new(content.right() - 52.0, cy + 15.0),
    );
    let resp = interact(ui, track.expand2(Vec2::new(0.0, 8.0)), id, Sense::click_and_drag());
    let mut changed = false;
    if resp.dragged() || resp.clicked() {
        if let Some(p) = ui.input(|i| i.pointer.interact_pos()) {
            let t = ((p.x - track.left()) / track.width().max(1.0)).clamp(0.0, 1.0);
            let next = (range.0 + (range.1 - range.0) * t).clamp(range.0, range.1);
            if (next - *value).abs() > 1e-6 {
                *value = next;
                changed = true;
            }
        }
    }
    if resp.hovered() || resp.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
    }
    let frac = ((*value - range.0) / (range.1 - range.0).max(1e-6)).clamp(0.0, 1.0);
    let glow = hover_amount(ui, &resp);
    painter.rect_filled(track, corner(3), white_a(24));
    let fill = Rect::from_min_max(
        track.min,
        Pos2::new(track.left() + track.width() * frac, track.bottom()),
    );
    painter.rect_filled(fill, corner(3), lerp_color(white_a(190), Color32::WHITE, glow * 0.5));
    painter.circle_filled(
        Pos2::new(fill.right(), track.center().y),
        4.5 + glow * 1.5,
        Color32::WHITE,
    );
    // The original prints integer ranges without decimals
    // (`fx-glassaberration` is 30..140).
    let shown = if id == "fx-glassaberration" {
        format!("{:.0}", value)
    } else {
        format!("{value:.2}")
    };
    text_r(
        painter,
        Pos2::new(content.right(), cy + 12.0),
        shown,
        9.5,
        muted(),
    );
    *y += 32.0;
    changed
}

/// Dedicated content for the 界面 / 歌词 / 动效 / 歌单架 pages.
fn draw_fx_tab_content(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    s: &mut UiState,
    content: Rect,
) {
    let mut cy = content.top();
    match s.fx_tab {
        1 => {
            // 界面: background adaptation + toggles.
            fx_slider(ui, painter, content, &mut cy, "背景适配", &mut s.fx.backdrop_adapt, (0.0, 1.0), "fx-adapt");
            fx_slider(ui, painter, content, &mut cy, "背景淡化", &mut s.fx.bg_fade, (0.0, 1.0), "fx-bgfade");
            fx_slider(ui, painter, content, &mut cy, "封面缩放", &mut s.fx.cover_resolution, (0.8, 2.2), "fx-cover");
            fx_slider(ui, painter, content, &mut cy, "粒子亮度", &mut s.fx.particle_dim, (0.2, 1.5), "fx-dim");
            // `#fx-glassaberration`: the SVG glass chroma offset (30..140),
            // shown as a plain number like the original.
            fx_slider(ui, painter, content, &mut cy, "控制台玻璃色差", &mut s.fx.glass_chroma, (30.0, 140.0), "fx-glassaberration");
            cy += 6.0;
            let label = if s.immersive { "沉浸模式：开" } else { "沉浸模式：关" };
            let r = Rect::from_min_size(Pos2::new(content.left(), cy), Vec2::new(content.width(), 30.0));
            if pill(ui, painter, r, label, "fx-immersive", s.immersive, true).clicked() {
                s.immersive = !s.immersive;
                s.toast(if s.immersive { "已进入沉浸模式" } else { "已退出沉浸模式" });
            }
        }
        2 => {
            // 歌词: offset + desktop overlay toggle.
            fx_slider(ui, painter, content, &mut cy, "歌词偏移", &mut s.lyric_timing_offset, (-5.0, 5.0), "fx-lyric-offset");
            cy += 6.0;
            let label = if s.desktop_lyrics { "桌面歌词：开" } else { "桌面歌词：关" };
            let r = Rect::from_min_size(Pos2::new(content.left(), cy), Vec2::new(content.width(), 30.0));
            if pill(ui, painter, r, label, "fx-desktop-lyrics", s.desktop_lyrics, true).clicked() {
                s.desktop_lyrics = !s.desktop_lyrics;
            }
        }
        3 => {
            // 动效: motion feel.
            fx_slider(ui, painter, content, &mut cy, "流动速度", &mut s.fx.speed, (0.2, 3.0), "fx-speed-2");
            fx_slider(ui, painter, content, &mut cy, "扭曲", &mut s.fx.twist, (-1.0, 1.0), "fx-twist");
            fx_slider(ui, painter, content, &mut cy, "散射", &mut s.fx.scatter, (0.0, 1.0), "fx-scatter");
            fx_slider(ui, painter, content, &mut cy, "景深", &mut s.fx.depth, (0.0, 1.0), "fx-depth");
            fx_slider(ui, painter, content, &mut cy, "镜头抖动", &mut s.fx.cinema_shake, (0.0, 1.8), "fx-cineshake");
        }
        4 => {
            // 歌单架 / 视觉: point field look.
            fx_slider(ui, painter, content, &mut cy, "粒子大小", &mut s.fx.point_scale, (0.6, 2.4), "fx-points");
            fx_slider(ui, painter, content, &mut cy, "色彩增强", &mut s.fx.color_boost, (0.4, 2.0), "fx-boost");
            fx_slider(ui, painter, content, &mut cy, "粒子强度", &mut s.fx.intensity, (0.3, 1.6), "fx-intensity-2");
            fx_slider(ui, painter, content, &mut cy, "色调强度", &mut s.fx.tint_strength, (0.0, 1.0), "fx-tint");
        }
        _ => {}
    }
}

/// 系统 tab: build information and the manual update check. The other tabs
/// still share the preset grid; only this one has dedicated content.
fn draw_fx_system_tab(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    s: &mut UiState,
    content: Rect,
) {
    let row_h = 56.0;
    let gap = 6.0;
    let mut y = content.top();
    let current = env!("CARGO_PKG_VERSION");

    // Static build row.
    let version_rect =
        Rect::from_min_size(Pos2::new(content.left(), y), Vec2::new(content.width(), row_h));
    if version_rect.bottom() <= content.bottom() {
        fx_system_card(
            painter,
            version_rect,
            "当前版本",
            &format!("Mineradio v{current}"),
            false,
            0.0,
        );
    }
    y += row_h + gap;

    let status = if s.update_checking {
        "正在从 GitHub 获取最新版本…".to_string()
    } else if let Some(latest) = &s.update_available {
        format!("发现新版本 v{latest}")
    } else if let Some(note) = &s.update_note {
        note.clone()
    } else if s.update_checked {
        format!("当前已是最新版本 v{current}")
    } else {
        "从 GitHub Releases 获取最新版本".to_string()
    };
    let check_rect =
        Rect::from_min_size(Pos2::new(content.left(), y), Vec2::new(content.width(), row_h));
    if check_rect.bottom() <= content.bottom() {
        let resp = interact(ui, check_rect, "fx-update-check", Sense::click());
        let hover = hover_anim(ui, &resp, HOVER_FAST_S);
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        fx_system_card(painter, check_rect, "检查更新", &status, true, hover);
        if resp.clicked() && !s.update_checking {
            s.update_check_request = true;
        }
    }
    y += row_h + gap;

    // Only offered once a newer release is known; the toast disappears after
    // a few seconds, this row keeps the download page reachable.
    if let Some(latest) = s.update_available.clone() {
        let open_rect =
            Rect::from_min_size(Pos2::new(content.left(), y), Vec2::new(content.width(), row_h));
        if open_rect.bottom() <= content.bottom() {
            let resp = interact(ui, open_rect, "fx-update-open", Sense::click());
            let hover = hover_anim(ui, &resp, HOVER_FAST_S);
            if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            fx_system_card(
                painter,
                open_rect,
                "前往下载页面",
                &format!("v{latest} · 在浏览器打开 GitHub Releases"),
                true,
                hover,
            );
            if resp.clicked() {
                s.update_open_request = true;
            }
        }
        y += row_h + gap;
    }

    if y + 26.0 < content.bottom() {
        // Same promise as the original update panel: no local patching.
        text_l(
            painter,
            Pos2::new(content.left(), y + 10.0),
            "软件不会在本地下载或应用补丁，更新通过浏览器打开。",
            9.0,
            muted(),
        );
    }
}

/// One row of the 系统 tab, styled like a preset card.
fn fx_system_card(
    painter: &egui::Painter,
    rect: Rect,
    title: &str,
    sub: &str,
    interactive: bool,
    hover: f32,
) {
    let base = Color32::from_rgba_unmultiplied(16, 19, 24, 230);
    let lifted = Color32::from_rgba_unmultiplied(22, 26, 33, 238);
    painter.rect_filled(rect, corner(12), lerp_color(base, lifted, hover));
    if hover > 0.005 {
        painter.rect_stroke(
            rect,
            corner(12),
            Stroke::new(1.0, white_a((44.0 * hover) as u8)),
            StrokeKind::Inside,
        );
    } else {
        painter.rect_stroke(
            rect,
            corner(12),
            Stroke::new(1.0, white_a(14)),
            StrokeKind::Inside,
        );
    }
    let title_col = if interactive { ink() } else { white_a(200) };
    text_l(
        painter,
        Pos2::new(rect.left() + 14.0, rect.top() + 21.0),
        title,
        11.0,
        title_col,
    );
    text_l(
        painter,
        Pos2::new(rect.left() + 14.0, rect.top() + 39.0),
        truncate(sub, rect.width() - 48.0, 8.5),
        8.5,
        muted(),
    );
    if interactive {
        let c = Pos2::new(rect.right() - 18.0, rect.center().y);
        let col = lerp_color(white_a(90), ink(), hover);
        painter.line_segment(
            [c + Vec2::new(-2.0, -4.0), c + Vec2::new(2.0, 0.0)],
            Stroke::new(1.2, col),
        );
        painter.line_segment(
            [c + Vec2::new(2.0, 0.0), c + Vec2::new(-2.0, 4.0)],
            Stroke::new(1.2, col),
        );
    }
}

// ---------------------------------------------------------------------------
// login modal
// ---------------------------------------------------------------------------

fn draw_login_modal(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    s: &mut UiState,
    full: Rect,
    panel_mix: f32,
    mask_mix: f32,
) {
    let panel_mix = panel_mix.clamp(0.0, 1.0);
    let mask_mix = mask_mix.clamp(0.0, 1.0);
    // Backdrop fades over .38s (power2.out); panel rises 26px and scales
    // .965 -> 1 over .68s (expo.out), closing together in .30s.
    painter.rect_filled(full, corner(0), black_a((150.0 * mask_mix) as u8));
    let scale = 0.965 + 0.035 * panel_mix;
    // `.dual-login-modal`: 610–720 px wide, 24/30 padding, 24 px radius.
    let panel_w = 640.0f32.min(full.width() - 44.0);
    let panel_h = 560.0f32.min(full.height() - 42.0);
    let rect = Rect::from_center_size(
        full.center() + Vec2::new(0.0, 26.0 * (1.0 - panel_mix)),
        Vec2::new(panel_w, panel_h) * scale,
    );
    s.hot_rects.push(rect);
    if outside_click(ui, full, rect, "login-modal") {
        s.login_open = false;
    }
    let painter = &painter_alpha(painter, panel_mix);
    // `.dual-login-modal`: radial highlights over `blur(28px) saturate(1.18)`.
    // The dashboard behind is egui-drawn (not part of the glass backdrop), so
    // the modal keeps a near-opaque fill instead of a see-through refraction.
    let over_dashboard = s.home_mix.value() > 0.5;
    if !over_dashboard {
        glass(
            s,
            rect,
            24.0,
            [0.022, 0.024, 0.032, 0.62 * panel_mix],
            1.18,
            1.02,
            0.45 * panel_mix,
            28.0,
            panel_mix,
        );
    }
    panel(
        painter,
        rect,
        24,
        Color32::from_rgba_unmultiplied(
            10,
            12,
            16,
            if over_dashboard { (246.0 * panel_mix) as u8 } else { (40.0 * panel_mix) as u8 },
        ),
    );

    // Header: title block left, 退出登录 + × right (`.login-panel-head`).
    text_l(painter, Pos2::new(rect.left() + 30.0, rect.top() + 28.0), "登录接入", 13.5, ink());
    text_l(
        painter,
        Pos2::new(rect.left() + 30.0, rect.top() + 46.0),
        "拖动接口端口到 MR",
        9.5,
        white_a(92),
    );
    let close = Rect::from_center_size(
        Pos2::new(rect.right() - 30.0, rect.top() + 28.0),
        Vec2::splat(29.0),
    );
    let close_resp = interact(ui, close, "login-close", Sense::click());
    let close_h = hover_amount(ui, &close_resp);
    painter.circle_filled(close.center(), 14.5, white_a((10.0 + 15.0 * close_h) as u8));
    painter.circle_stroke(close.center(), 14.5, Stroke::new(1.0, white_a(22)));
    text_c(painter, close.center(), "×", 15.0, lerp_color(muted(), ink(), close_h));
    if close_resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if close_resp.clicked() {
        s.login_open = false;
    }
    let reset = Rect::from_min_size(
        Pos2::new(close.left() - 86.0, rect.top() + 14.0),
        Vec2::new(78.0, 29.0),
    );
    let reset_resp = interact(ui, reset, "login-reset-all", Sense::click());
    let reset_h = hover_amount(ui, &reset_resp);
    painter.rect_filled(
        reset,
        corner(9),
        Color32::from_rgba_unmultiplied(92, 25, 31, (72.0 + 50.0 * reset_h) as u8),
    );
    painter.rect_stroke(
        reset,
        corner(9),
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 118, 118, (61.0 + 60.0 * reset_h) as u8)),
        StrokeKind::Inside,
    );
    text_c(painter, reset.center(), "退出登录", 11.0, Color32::from_rgba_unmultiplied(255, 226, 226, 200));
    if reset_resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if reset_resp.clicked() {
        s.logout_request = true;
    }

    // ---- node graph (`.login-node-graph`) --------------------------------
    // 248 px provider column, 112 px gap, 168 px MR hub.
    let graph_top = rect.top() + 70.0;
    let prov_w = 248.0f32.min(rect.width() - 60.0 - 168.0 - 40.0);
    let prov_x = rect.left() + 30.0;
    let hub_w = 168.0;
    let hub_x = rect.right() - 30.0 - hub_w;
    let names = ["网易云", "QQ 音乐", "酷狗音乐", "汽水音乐"];
    let logos = ["NE", "QQ", "KG", "QS"];
    let row_h = 46.0;
    let row_gap = 9.0;
    let mut ports: [Pos2; 4] = [Pos2::ZERO; 4];
    for i in 0..4 {
        let row = Rect::from_min_size(
            Pos2::new(prov_x, graph_top + i as f32 * (row_h + row_gap)),
            Vec2::new(prov_w, row_h),
        );
        let resp = interact(ui, row, &format!("login-provider-{i}"), Sense::click());
        let h = hover_amount(ui, &resp);
        let selected = s.login_provider == i;
        let connected = s.login_connected_providers[i];
        painter.rect_filled(
            row,
            corner(13),
            if selected {
                Color32::from_rgba_unmultiplied(255, 255, 255, 17)
            } else {
                white_a((10.0 + 8.0 * h) as u8)
            },
        );
        painter.rect_stroke(
            row,
            corner(13),
            Stroke::new(
                1.0,
                if connected {
                    Color32::from_rgba_unmultiplied(244, 210, 138, 77)
                } else {
                    white_a((13.0 + 18.0 * h) as u8)
                },
            ),
            StrokeKind::Inside,
        );
        if selected {
            painter.rect_filled(
                Rect::from_min_size(Pos2::new(row.left() - 1.0, row.top() + 12.0), Vec2::new(2.0, row.height() - 24.0)),
                corner(1),
                Color32::from_rgba_unmultiplied(0, 245, 212, 219),
            );
        }
        // Sort handle (decorative in the native build).
        for k in 0..2 {
            painter.line_segment(
                [
                    Pos2::new(row.left() + 12.0, row.center().y - 2.0 + k as f32 * 4.0),
                    Pos2::new(row.left() + 16.0, row.center().y - 2.0 + k as f32 * 4.0),
                ],
                Stroke::new(1.0, white_a(90)),
            );
        }
        let logo = Rect::from_center_size(
            Pos2::new(row.left() + 33.0, row.center().y),
            Vec2::splat(31.0),
        );
        painter.rect_filled(logo, corner(10), Color32::from_rgba_unmultiplied(0, 245, 212, 36));
        text_c(painter, logo.center(), logos[i], 9.5, ink());
        text_l(painter, Pos2::new(row.left() + 56.0, row.center().y), names[i], 13.0, ink());
        // State badge.
        let badge = Rect::from_center_size(
            Pos2::new(row.right() - 82.0, row.center().y),
            Vec2::new(36.0, 17.0),
        );
        painter.rect_filled(
            badge,
            corner(4),
            if connected {
                Color32::from_rgba_unmultiplied(244, 210, 138, 36)
            } else {
                white_a(12)
            },
        );
        text_c(
            painter,
            badge.center(),
            if connected { "已接入" } else { "普通" },
            8.5,
            if connected { champagne() } else { white_a(150) },
        );
        // Toggle (external login switch) — decorative but clickable-looking.
        let toggle = Rect::from_center_size(
            Pos2::new(row.right() - 34.0, row.center().y),
            Vec2::new(56.0, 22.0),
        );
        painter.rect_filled(toggle, corner(11), white_a(14));
        painter.rect_stroke(toggle, corner(11), Stroke::new(1.0, white_a(33)), StrokeKind::Inside);
        painter.circle_filled(
            Pos2::new(toggle.left() + 11.0, toggle.center().y),
            7.0,
            white_a(150),
        );
        text_c(painter, toggle.center() + Vec2::new(6.0, 0.0), "展示", 9.0, white_a(170));
        // Output port.
        let port = Pos2::new(row.right() + 4.0, row.center().y);
        painter.circle_filled(port, 5.0, Color32::from_rgba_unmultiplied(6, 8, 11, 255));
        painter.circle_stroke(
            port,
            5.0,
            Stroke::new(
                1.2,
                if selected {
                    Color32::from_rgba_unmultiplied(0, 245, 212, 220)
                } else {
                    white_a(70)
                },
            ),
        );
        ports[i] = port;
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if resp.clicked() {
            s.login_provider = i;
            s.login_connected = true;
            if i == 0 {
                // Selecting NetEase wires it and starts the QR flow.
                if s.login_mode == 0 && !s.login_ok {
                    s.login_requested = true;
                    s.login_status = "正在获取二维码…".to_string();
                }
            }
        }
    }

    // MR hub node (`.login-node-hub`): orb + copy, then the two mode nodes.
    let hub = Rect::from_min_size(Pos2::new(hub_x, graph_top + 6.0), Vec2::new(hub_w, 128.0));
    painter.rect_filled(
        hub,
        corner(12),
        Color32::from_rgba_unmultiplied(255, 255, 255, 9),
    );
    painter.rect_stroke(hub, corner(12), Stroke::new(1.0, white_a(26)), StrokeKind::Inside);
    let in_port = Pos2::new(hub.left() - 4.0, hub.top() + 34.0);
    painter.circle_filled(in_port, 5.0, Color32::from_rgba_unmultiplied(6, 8, 11, 255));
    painter.circle_stroke(
        in_port,
        5.0,
        Stroke::new(
            1.2,
            if s.login_connected {
                Color32::from_rgba_unmultiplied(0, 245, 212, 220)
            } else {
                white_a(70)
            },
        ),
    );
    let orb = Rect::from_center_size(
        Pos2::new(hub.left() + 32.0, hub.top() + 34.0),
        Vec2::splat(31.0),
    );
    painter.rect_filled(orb, corner(10), Color32::from_rgba_unmultiplied(0, 245, 212, 36));
    text_c(painter, orb.center(), "MR", 9.5, ink());
    text_l(painter, Pos2::new(orb.right() + 10.0, hub.top() + 27.0), "MR", 13.0, ink());
    text_l(
        painter,
        Pos2::new(orb.right() + 10.0, hub.top() + 43.0),
        if s.login_connected { "已接入" } else { "等待接入" },
        9.5,
        white_a(107),
    );
    // Connector: cubic bezier from the selected provider port to the hub.
    if s.login_connected {
        let a = ports[s.login_provider.min(3)];
        let b = in_port;
        let dx = ((b.x - a.x).abs() * 0.55).clamp(18.0, 86.0);
        let p0 = a;
        let p1 = Pos2::new(a.x + dx, a.y);
        let p2 = Pos2::new(b.x - dx, b.y);
        let p3 = b;
        // Sample the curve (egui has no cubic-bezier stroke primitive here).
        let mut prev = p0;
        let steps = 24;
        for k in 1..=steps {
            let t = k as f32 / steps as f32;
            let mt = 1.0 - t;
            let pt = Pos2::new(
                mt * mt * mt * p0.x + 3.0 * mt * mt * t * p1.x + 3.0 * mt * t * t * p2.x + t * t * t * p3.x,
                mt * mt * mt * p0.y + 3.0 * mt * mt * t * p1.y + 3.0 * mt * t * t * p2.y + t * t * t * p3.y,
            );
            painter.line_segment([prev, pt], Stroke::new(1.4, Color32::from_rgba_unmultiplied(0, 245, 212, 150)));
            prev = pt;
        }
    }
    // Mode nodes (扫码 / Cookie).
    let modes = ["扫码", "Cookie"];
    for (i, label) in modes.iter().enumerate() {
        let m = Rect::from_min_size(
            Pos2::new(hub.left() + 12.0, hub.top() + 60.0 + i as f32 * 32.0),
            Vec2::new(hub.width() - 24.0, 28.0),
        );
        let resp = interact(ui, m, &format!("login-mode-{i}"), Sense::click());
        let h = hover_amount(ui, &resp);
        painter.rect_filled(
            m,
            corner(9),
            if s.login_mode == i {
                Color32::from_rgba_unmultiplied(255, 255, 255, 17)
            } else {
                white_a((8.0 + 8.0 * h) as u8)
            },
        );
        painter.rect_stroke(m, corner(9), Stroke::new(1.0, white_a(20)), StrokeKind::Inside);
        text_l(painter, Pos2::new(m.left() + 8.0, m.center().y), label, 10.5, ink());
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if resp.clicked() {
            s.login_mode = i;
            s.login_connected = true;
            if i == 0 && s.login_provider == 0 && !s.login_ok {
                s.login_requested = true;
                s.login_status = "正在获取二维码…".to_string();
            }
        }
    }
    let drawer_top = graph_top + 4.0 * (row_h + row_gap) + 16.0;

    if s.login_ok {
        // Signed in: a compact account row (avatar + nickname + VIP) plus the
        // remembered-account switcher, laid out under the node graph.
        let av_c = Pos2::new(rect.left() + 52.0, drawer_top + 32.0);
        match &s.account_avatar {
            Some(tex) => {
                let av = Rect::from_center_size(av_c, Vec2::splat(48.0));
                rounded_texture(ui, tex, av, 24);
                painter.circle_stroke(av_c, 24.0, Stroke::new(1.5, white_a(60)));
            }
            None => {
                painter.circle_filled(av_c, 24.0, hsv(0.55, 0.45, 0.55));
                painter.circle_stroke(av_c, 24.0, Stroke::new(1.5, white_a(60)));
            }
        }
        let nick = s
            .account_nickname
            .clone()
            .unwrap_or_else(|| "网易云用户".to_string());
        text_l(painter, Pos2::new(av_c.x + 34.0, drawer_top + 24.0), truncate(&nick, 240.0, 14.0), 14.0, ink());
        let state = if s.account_vip { "已登录 · VIP" } else { "已登录" };
        text_l(
            painter,
            Pos2::new(av_c.x + 34.0, drawer_top + 42.0),
            state,
            9.5,
            Color32::from_rgb(0, 245, 212),
        );
        let refresh = Rect::from_min_size(
            Pos2::new(rect.right() - 30.0 - 96.0, drawer_top + 18.0),
            Vec2::new(96.0, 28.0),
        );
        if pill(ui, painter, refresh, "刷新资料", "login-account-refresh", false, true).clicked() {
            s.account_refresh_request = true;
        }
        text_l(
            painter,
            Pos2::new(rect.left() + 30.0, drawer_top + 76.0),
            "已保存账号",
            10.0,
            muted(),
        );
        let mut y = drawer_top + 90.0;
        let mut any = false;
        let accounts = s.accounts.clone();
        for (uid, nickname, current) in accounts.iter().take(4) {
            any = true;
            let row = Rect::from_min_size(
                Pos2::new(rect.left() + 30.0, y),
                Vec2::new(rect.width() - 60.0, 32.0),
            );
            let resp = interact(ui, row, &format!("login-account-{uid}"), Sense::click());
            let hover = hover_amount(ui, &resp);
            painter.rect_filled(
                row,
                corner(10),
                if *current {
                    Color32::from_rgba_unmultiplied(0, 245, 212, 22)
                } else {
                    white_a((10.0 * hover) as u8)
                },
            );
            text_l(
                painter,
                Pos2::new(row.left() + 12.0, row.center().y),
                truncate(nickname, row.width() - 90.0, 11.0),
                11.0,
                ink(),
            );
            text_r(
                painter,
                Pos2::new(row.right() - 12.0, row.center().y),
                if *current { "当前" } else { "切换" },
                9.5,
                if *current {
                    Color32::from_rgb(0, 245, 212)
                } else {
                    muted()
                },
            );
            if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if resp.clicked() && !*current {
                s.account_switch_request = Some(uid.clone());
            }
            y += 36.0;
        }
        if !any {
            text_c(
                painter,
                Pos2::new(rect.center().x, drawer_top + 106.0),
                "登录后这里会记住你的账号",
                10.0,
                muted(),
            );
        }
        let add = Rect::from_min_size(
            Pos2::new(rect.left() + 30.0, rect.bottom() - 46.0),
            Vec2::new(96.0, 30.0),
        );
        if pill(ui, painter, add, "添加账号", "login-refresh", false, true).clicked() {
            s.login_ok = false;
            s.login_requested = true;
            s.login_status = "正在获取二维码…".to_string();
        }
        // Logout needs a second click within 5 s (original `confirmLogout`).
        let armed = s
            .logout_armed_at
            .map(|at| s.now - at < 5.0)
            .unwrap_or(false);
        if !armed {
            s.logout_armed_at = None;
        }
        let logout_label = if armed { "确认退出？" } else { "退出登录" };
        let logout = Rect::from_min_size(
            Pos2::new(rect.left() + 134.0, rect.bottom() - 46.0),
            Vec2::new(104.0, 30.0),
        );
        if pill(ui, painter, logout, logout_label, "login-logout", false, true).clicked() {
            if armed {
                s.logout_armed_at = None;
                s.logout_request = true;
            } else {
                s.logout_armed_at = Some(s.now);
                s.toast("再次点击「退出登录」以确认");
            }
        }
    } else if s.login_mode == 0 {
        // 扫码 drawer: copy on the left, QR shell on the right.
        let drawer = Rect::from_min_size(
            Pos2::new(rect.left() + 30.0, drawer_top),
            Vec2::new(rect.width() - 60.0, rect.bottom() - drawer_top - 22.0),
        );
        painter.rect_filled(drawer, corner(15), white_a(8));
        painter.rect_stroke(drawer, corner(15), Stroke::new(1.0, white_a(19)), StrokeKind::Inside);
        let title = match s.login_provider {
            1 => "扫码登录 QQ 音乐",
            2 => "扫码登录酷狗音乐",
            3 => "扫码登录汽水音乐",
            _ => "扫码登录网易云音乐",
        };
        text_l(painter, Pos2::new(drawer.left() + 16.0, drawer.top() + 26.0), title, 15.0, ink());
        let desc = match s.login_provider {
            1 => "使用 QQ 音乐 App 扫码，同步红心与歌单。",
            2 => "使用酷狗音乐 App 扫码登录。",
            3 => "使用抖音 App 扫码，登录汽水音乐。",
            _ => "使用网易云音乐 App 扫码，可同步歌单、红心与播客。",
        };
        text_l(painter, Pos2::new(drawer.left() + 16.0, drawer.top() + 46.0), desc, 11.0, muted());
        let status = if s.login_status.is_empty() {
            "拖动接口到 MR 接入口后开始登录。"
        } else {
            s.login_status.as_str()
        };
        text_l(
            painter,
            Pos2::new(drawer.left() + 16.0, drawer.top() + 68.0),
            status,
            11.0,
            Color32::from_rgba_unmultiplied(244, 210, 138, 179),
        );
        let qr = Rect::from_min_size(
            Pos2::new(drawer.right() - 16.0 - 156.0, drawer.top() + 14.0),
            Vec2::splat(156.0),
        );
        painter.rect_filled(qr, corner(12), Color32::from_rgba_unmultiplied(24, 28, 34, 230));
        painter.rect_stroke(qr, corner(12), Stroke::new(1.0, white_a(18)), StrokeKind::Inside);
        match (s.login_provider, &s.qr_texture) {
            (0, Some(tex)) => {
                painter.image(
                    tex.id(),
                    qr.shrink(8.0),
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
                );
            }
            (0, None) => {
                text_c(painter, qr.center(), "二维码加载中…", 12.0, muted());
            }
            (_, _) => {
                // Non-NetEase providers open the official window; show a mark.
                text_c(painter, qr.center() + Vec2::new(0.0, -10.0), logos[s.login_provider], 20.0, ink());
                text_c(painter, qr.center() + Vec2::new(0.0, 14.0), "打开官方扫码窗口", 9.5, muted());
            }
        }
        let refresh = Rect::from_min_size(
            Pos2::new(drawer.left() + 16.0, drawer.bottom() - 40.0),
            Vec2::new(108.0, 30.0),
        );
        if pill(ui, painter, refresh, "刷新二维码", "login-refresh", false, true).clicked() {
            s.login_requested = true;
            s.login_status = "正在获取二维码…".to_string();
        }
    } else {
        // Cookie drawer: per-provider textarea + save.
        let drawer = Rect::from_min_size(
            Pos2::new(rect.left() + 30.0, drawer_top),
            Vec2::new(rect.width() - 60.0, rect.bottom() - drawer_top - 22.0),
        );
        painter.rect_filled(drawer, corner(15), white_a(8));
        painter.rect_stroke(drawer, corner(15), Stroke::new(1.0, white_a(19)), StrokeKind::Inside);
        let title = match s.login_provider {
            1 => "导入 QQ 音乐 Cookie",
            2 => "导入酷狗音乐 Cookie",
            3 => "导入汽水音乐 Cookie",
            _ => "导入网易云 Cookie",
        };
        text_l(painter, Pos2::new(drawer.left() + 16.0, drawer.top() + 24.0), title, 14.0, ink());
        let box_rect = Rect::from_min_size(
            Pos2::new(drawer.left() + 16.0, drawer.top() + 40.0),
            Vec2::new(drawer.width() - 32.0, (drawer.height() - 106.0).max(60.0)),
        );
        painter.rect_filled(box_rect, corner(12), Color32::from_rgba_unmultiplied(16, 19, 24, 230));
        painter.rect_stroke(box_rect, corner(12), Stroke::new(1.0, white_a(20)), StrokeKind::Inside);
        let edit_rect = box_rect.shrink(10.0);
        // TextEdit paints itself, so skip it once the panel is nearly gone.
        if panel_mix > 0.35 {
            let hint = match s.login_provider {
                1 => "uin=...; qqmusic_key=...; qm_keyst=...",
                2 => "KuGoo=...; KugooID=...",
                3 => "粘贴汽水音乐会话 Cookie",
                _ => "粘贴 music.163.com 的 Cookie（需包含 MUSIC_U）",
            };
            let text = if s.login_provider == 0 {
                &mut s.cookie_input
            } else {
                &mut s.provider_cookie_input
            };
            let edit = egui::TextEdit::multiline(text)
                .frame(
                    egui::Frame::default()
                        .fill(Color32::TRANSPARENT)
                        .inner_margin(egui::Margin::ZERO),
                )
                .hint_text(hint)
                .text_color(ink())
                .font(FontId::proportional(11.0))
                .desired_width(edit_rect.width());
            ui.put(edit_rect, edit);
        }
        let submit = Rect::from_min_size(
            Pos2::new(drawer.left() + 16.0, drawer.bottom() - 42.0),
            Vec2::new(104.0, 30.0),
        );
        if pill(ui, painter, submit, "保存 Cookie", "login-cookie", false, true).clicked() {
            if s.login_provider == 0 {
                if !s.cookie_input.trim().is_empty() {
                    s.cookie_submit = true;
                    s.login_status = "正在验证 Cookie…".to_string();
                }
            } else if !s.provider_cookie_input.trim().is_empty() {
                s.provider_cookie_submit = true;
                s.login_status = "正在验证 Cookie…".to_string();
            }
        }
        text_l(
            painter,
            Pos2::new(drawer.left() + 132.0, drawer.bottom() - 27.0),
            "Cookie 只保存在本机配置目录",
            9.0,
            muted(),
        );
    }
}

// ---------------------------------------------------------------------------
// trial banner
// ---------------------------------------------------------------------------

/// `#trial-banner`: champagne pill under the search bar when the provider only
/// served a preview clip, with a 扫码登录 shortcut and a dismiss ×.
fn draw_trial_banner(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    s: &mut UiState,
    full: Rect,
) {
    if s.trial_track.is_none() || s.immersive {
        return;
    }
    let show = ui.ctx().animate_bool_with_time_and_easing(
        egui::Id::new(("mineradio", "trial-banner")),
        true,
        0.5,
        anim::ease_out_cubic,
    );
    let text = "仅播放试听片段";
    let w = 96.0 + text.len() as f32 * 6.4;
    let rect = Rect::from_center_size(
        Pos2::new(full.center().x, full.top() + 80.0 + 22.0 - 10.0 * (1.0 - show)),
        Vec2::new(w, 38.0),
    );
    let p = painter_alpha(painter, show);
    // rgba(244,210,138,.11) over blur(20px), 12px radius, champagne border.
    painter.rect_filled(rect, corner(12), Color32::from_rgba_unmultiplied(244, 210, 138, 28));
    painter.rect_stroke(
        rect,
        corner(12),
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(244, 210, 138, 102)),
        StrokeKind::Inside,
    );
    // Warning glyph.
    let ic = Pos2::new(rect.left() + 20.0, rect.center().y);
    p.circle_stroke(ic, 7.0, Stroke::new(1.2, champagne()));
    text_c(&p, ic, "!", 9.0, champagne());
    text_l(&p, Pos2::new(rect.left() + 36.0, rect.center().y), text, 12.0, champagne());
    // 扫码登录 chip.
    let login = Rect::from_min_size(
        Pos2::new(rect.left() + 36.0 + text.len() as f32 * 6.4 + 10.0, rect.center().y - 11.0),
        Vec2::new(64.0, 22.0),
    );
    let resp = interact(ui, login, "trial-login", Sense::click());
    let h = hover_amount(ui, &resp);
    painter.rect_filled(login, corner(6), white_a((26.0 + 20.0 * h) as u8));
    text_c(&p, login.center(), "扫码登录", 10.0, ink());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if resp.clicked() {
        s.login_open = true;
        s.login_requested = true;
        s.login_status = "正在获取二维码…".to_string();
    }
    // Dismiss ×.
    let close = Rect::from_center_size(
        Pos2::new(rect.right() - 14.0, rect.center().y),
        Vec2::splat(20.0),
    );
    let cresp = interact(ui, close, "trial-close", Sense::click());
    let ch = hover_amount(ui, &cresp);
    text_c(&p, close.center(), "×", 12.0, lerp_color(champagne(), ink(), ch));
    if cresp.clicked() {
        s.trial_track = None;
    }
}

// ---------------------------------------------------------------------------
// toast
// ---------------------------------------------------------------------------

fn draw_toast(ui: &mut egui::Ui, painter: &egui::Painter, s: &mut UiState, full: Rect) {
    let Some((msg, until)) = s.toast.clone() else {
        return;
    };
    if s.now > until {
        s.toast = None;
        s.update_toast = false;
        return;
    }
    // 0.18s fade+slide in, 0.30s fade out at the end of the 2.6s lifetime.
    let age = (s.now - s.toast_start).max(0.0);
    let remaining = (until - s.now).max(0.0);
    let fade_in = anim::ease_out_cubic((age / TOAST_IN_S).clamp(0.0, 1.0) as f32);
    let fade_out = anim::smoothstep((remaining / TOAST_OUT_S).clamp(0.0, 1.0) as f32);
    let alpha = fade_in.min(fade_out);
    let dy = -8.0 * (1.0 - fade_in);
    // Original #toast: 10px radius, 12.5px text, 10/18 padding, top 84px.
    let w = (msg.len() as f32 * 13.0 + 36.0).clamp(120.0, 520.0);
    let rect = Rect::from_center_size(
        Pos2::new(full.center().x, full.top() + 84.0 + dy),
        Vec2::new(w, 38.0),
    );
    let p = painter_alpha(painter, alpha);
    // `--panel-glass-bg` + `--panel-glass-filter: blur(22px) saturate(1.22)
    // brightness(1.04)`.
    glass(
        s,
        rect,
        10.0,
        [0.02, 0.022, 0.03, 0.72 * alpha],
        1.22,
        1.04,
        0.5 * alpha,
        22.0,
        alpha,
    );
    panel(&p, rect, 10, Color32::from_rgba_unmultiplied(20, 20, 28, (40.0 * alpha) as u8));
    text_c(&p, rect.center(), msg, 12.5, ink());
    if s.update_toast {
        // The "发现新版本" notice doubles as a shortcut to the release page.
        let resp = interact(ui, rect, "toast-update", Sense::click());
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if resp.clicked() {
            s.update_open_request = true;
            s.toast = None;
            s.update_toast = false;
        }
    }
}

/// Bottom-left cover chip (original `#thumb-wrap`: 64×64 art, 8px radius,
/// title/artist beside it). Only shown when the player bar is hidden or the
/// stage is immersive, like the original's idle thumbnail.
fn draw_thumb(ui: &mut egui::Ui, painter: &egui::Painter, s: &mut UiState, full: Rect) {
    let show = s.playing && (s.immersive || s.player_mix.value() < 0.55);
    let anim = ui.ctx().animate_bool_with_time_and_easing(
        egui::Id::new(("mineradio", "thumb-anim")),
        show,
        0.5,
        anim::ease_out_cubic,
    );
    if anim <= 0.01 {
        return;
    }
    let p = painter_alpha(painter, anim);
    let art = Rect::from_min_size(
        Pos2::new(full.left() + 24.0, full.bottom() - 24.0 - 64.0),
        Vec2::splat(64.0),
    );
    let track = s.active_track().clone();
    match &s.cover_texture {
        Some(tex) => rounded_texture(ui, tex, art, 8),
        None => cover_art(&p, art, track.hue, 8),
    }
    let resp = interact(ui, art, "thumb-art", Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if resp.clicked() {
        s.home = false;
    }
    text_l(
        &p,
        Pos2::new(art.right() + 14.0, art.center().y - 9.0),
        truncate(&track.title, 230.0, 13.0),
        13.0,
        ink(),
    );
    text_l(
        &p,
        Pos2::new(art.right() + 14.0, art.center().y + 9.0),
        truncate(&track.artist, 230.0, 11.0),
        11.0,
        muted(),
    );
    s.hot_rects.push(Rect::from_min_max(art.min, Pos2::new(art.right() + 250.0, art.bottom())));
}

// ---------------------------------------------------------------------------
// visual guide (original `startVisualGuide` / `visualGuideSteps`)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum GuideTarget {
    Stage,
    Search,
    BottomBar,
    User,
    Shelf,
    Diy,
    PlaylistPanel,
    FxPanel,
}

struct GuideStep {
    target: GuideTarget,
    kicker: &'static str,
    title: &'static str,
    body: &'static str,
}

const GUIDE_STEPS: [GuideStep; 6] = [
    GuideStep {
        target: GuideTarget::Stage,
        kicker: "01 / WELCOME",
        title: "Mineradio 是用来听歌的视觉播放器",
        body: "它不是单纯歌单页：搜索或导入一首歌后，封面、歌词、粒子和镜头会跟着音乐一起动。",
    },
    GuideStep {
        target: GuideTarget::Search,
        kicker: "02 / PLAY",
        title: "从搜索或导入开始",
        body: "输入歌名、歌手或关键词即可播放；如果有本地音乐，也可以用导入入口直接放进舞台。",
    },
    GuideStep {
        target: GuideTarget::BottomBar,
        kicker: "03 / CONTROL",
        title: "播放以后看底部控制台",
        body: "播放、切歌、进度、队列和歌词都集中在底部，先把它当作一个正常播放器使用就可以。",
    },
    GuideStep {
        target: GuideTarget::User,
        kicker: "04 / ACCOUNT",
        title: "登录只是为了同步你的音乐库",
        body: "登录后会同步歌单、红心和播客；不登录也可以搜索和播放，不会强制卡住你。",
    },
    GuideStep {
        target: GuideTarget::Shelf,
        kicker: "05 / VISUAL",
        title: "进阶视觉都放在舞台周围",
        body: "右侧 3D 歌单架和 DIY 玩家模式是进阶入口；先播放一首歌，再慢慢调视觉效果。",
    },
    GuideStep {
        target: GuideTarget::Diy,
        kicker: "06 / DIY",
        title: "高级功能在 DIY 玩家模式",
        body: "视觉控制台、上传/封面、自定义歌词、音质和更多面板都会在这里展开。",
    },
];

const GUIDE_STEPS_DIY: [GuideStep; 6] = [
    GuideStep {
        target: GuideTarget::Diy,
        kicker: "01 / DIY",
        title: "DIY 玩家模式已展开",
        body: "这里可以随时切回默认模式。DIY 模式会显示完整控制台、上传、视觉面板和高级调参。",
    },
    GuideStep {
        target: GuideTarget::Search,
        kicker: "02 / SEARCH",
        title: "搜索源和导入入口会展开",
        body: "顶部搜索支持更多来源切换，上传歌曲、封面等入口也会在 DIY 模式中显示。",
    },
    GuideStep {
        target: GuideTarget::PlaylistPanel,
        kicker: "03 / LIBRARY",
        title: "左侧是完整歌单和队列",
        body: "靠近左侧边缘可以打开歌单/队列面板，在这里管理队列、个人歌单和播客。",
    },
    GuideStep {
        target: GuideTarget::FxPanel,
        kicker: "04 / VISUAL LAB",
        title: "右侧是视觉控制台",
        body: "靠近右下角或点击视觉按钮，可以调节粒子、歌词、镜头、3D 歌单架和更多视觉参数。",
    },
    GuideStep {
        target: GuideTarget::BottomBar,
        kicker: "05 / CONTROLS",
        title: "高级播放控制会补全",
        body: "音质、播放顺序、收藏、歌词源和更多按钮会在 DIY 模式中完整显示。",
    },
    GuideStep {
        target: GuideTarget::Shelf,
        kicker: "06 / SHELF",
        title: "3D 歌单架支持直接打开",
        body: "右侧的 3D 歌单架会在靠近时半透明浮现，点击卡片可打开歌单，点卡片里的播放按钮可直接播放整张歌单。",
    },
];

fn guide_target_rect(target: GuideTarget, full: Rect) -> Rect {
    match target {
        GuideTarget::Stage => {
            let w = 620.0f32.min((full.width() - 72.0).max(260.0));
            let h = 310.0f32.min((full.height() * 0.34).max(178.0));
            Rect::from_min_size(
                Pos2::new(full.center().x - w * 0.5, (full.height() * 0.32 - h * 0.5).max(116.0)),
                Vec2::new(w, h),
            )
        }
        GuideTarget::Search => {
            let w = SEARCH_W.min(full.width() - 56.0);
            Rect::from_min_size(
                Pos2::new(full.center().x - w * 0.5, full.top() + 24.0),
                Vec2::new(w, SEARCH_H),
            )
        }
        GuideTarget::BottomBar => {
            let w = 1080.0f32.min(full.width() - 56.0);
            Rect::from_min_size(
                Pos2::new(full.center().x - w * 0.5, full.bottom() - PLAYER_H - 16.0),
                Vec2::new(w, PLAYER_H),
            )
        }
        GuideTarget::User => {
            let top = full.top() + TITLEBAR_H + 14.0;
            let right = full.right() - 24.0;
            Rect::from_min_size(Pos2::new(right - 176.0, top), Vec2::new(176.0, 38.0))
        }
        GuideTarget::Shelf => Rect::from_min_max(
            Pos2::new(full.right() - 400.0, full.center().y - 330.0),
            Pos2::new(full.right() - 16.0, full.center().y + 330.0),
        ),
        GuideTarget::Diy => {
            let top = full.top();
            let right = full.right() - 10.0;
            let y = top + (TITLEBAR_H - 30.0) * 0.5;
            let min_left = right - 38.0 * 3.0;
            Rect::from_min_size(Pos2::new(min_left - 88.0, y), Vec2::new(78.0, 30.0))
        }
        GuideTarget::PlaylistPanel => Rect::from_min_size(
            Pos2::new(full.left() + 32.0, full.top() + 78.0),
            Vec2::new(340.0, (full.height() - 120.0).min(720.0)),
        ),
        GuideTarget::FxPanel => {
            let w = 444.0f32.min(full.width() - 48.0);
            let h = (full.height() - 132.0).min(650.0);
            Rect::from_min_size(
                Pos2::new(full.right() - w - 24.0, full.bottom() - 92.0 - h),
                Vec2::new(w, h),
            )
        }
    }
}

fn draw_guide(ui: &mut egui::Ui, painter: &egui::Painter, s: &mut UiState, full: Rect) {
    let Some(idx) = s.guide_step else {
        s.guide_started_at = 0.0;
        return;
    };
    if s.guide_started_at <= 0.0 || s.guide_step_index != idx {
        s.guide_started_at = s.now;
        s.guide_step_index = idx;
    }
    let steps: &[GuideStep] = if s.diy { &GUIDE_STEPS_DIY } else { &GUIDE_STEPS };
    let idx = idx.min(steps.len() - 1);
    let step = &steps[idx];
    let target = guide_target_rect(step.target, full);
    let pad = match step.target {
        GuideTarget::Shelf => 14.0,
        GuideTarget::BottomBar => 10.0,
        _ => 8.0,
    };
    let ring = Rect::from_min_max(
        Pos2::new((target.left() - pad).max(12.0), (target.top() - pad).max(12.0)),
        Pos2::new(
            (target.right() + pad).min(full.right() - 12.0),
            (target.bottom() + pad).min(full.bottom() - 12.0),
        ),
    );
    let radius = match step.target {
        GuideTarget::Shelf => 28,
        GuideTarget::BottomBar => 20,
        _ => 16,
    };

    // Scrim: darken everything outside the ring (four bands).
    let scrim = Color32::from_rgba_unmultiplied(3, 4, 6, 176);
    painter.rect_filled(
        Rect::from_min_max(full.min, Pos2::new(full.right(), ring.top())),
        corner(0),
        scrim,
    );
    painter.rect_filled(
        Rect::from_min_max(Pos2::new(full.left(), ring.bottom()), full.max),
        corner(0),
        scrim,
    );
    painter.rect_filled(
        Rect::from_min_max(Pos2::new(full.left(), ring.top()), Pos2::new(ring.left(), ring.bottom())),
        corner(0),
        scrim,
    );
    painter.rect_filled(
        Rect::from_min_max(Pos2::new(ring.right(), ring.top()), Pos2::new(full.right(), ring.bottom())),
        corner(0),
        scrim,
    );

    // Spotlight ring: soft champagne glow + crisp inner stroke.
    painter.rect_stroke(ring.expand(2.0), corner(radius + 2), Stroke::new(5.0, Color32::from_rgba_unmultiplied(244, 210, 138, 26)), StrokeKind::Outside);
    painter.rect_stroke(ring, corner(radius), Stroke::new(1.6, Color32::from_rgba_unmultiplied(244, 210, 138, 190)), StrokeKind::Inside);

    // Card geometry.
    let card_w = 326.0f32.min(full.width() - 32.0);
    let body_galley = painter.layout(
        step.body.to_string(),
        FontId::proportional(12.5),
        Color32::from_rgba_unmultiplied(255, 255, 255, 168),
        card_w - 36.0,
    );
    let card_h = 17.0 + 10.0 + 3.0 + 24.0 + 4.0 + body_galley.size().y + 11.0 + 30.0 + 10.0 + 28.0 + 15.0;
    let mut card_left = ring.center().x - card_w * 0.5;
    card_left = card_left.clamp(16.0, (full.width() - card_w - 16.0).max(16.0));
    let below = ring.bottom() + 18.0;
    let card_top = if below + card_h < full.bottom() - 16.0 {
        below
    } else {
        (ring.top() - card_h - 18.0).max(16.0)
    };
    let card = Rect::from_min_size(Pos2::new(card_left, card_top), Vec2::new(card_w, card_h));

    // Surface click advances (registered before the buttons so they win).
    let surface = interact(ui, full, "guide-surface", Sense::click());
    if surface.clicked() {
        advance_guide(s, steps.len());
    }

    // Entrance: card rises 10px and scales .982 -> 1 over .38s; the ring
    // slides to the new target (both handled by easing this frame's offsets
    // against the guide clock).
    let guide_t = ((s.now - s.guide_started_at) / 0.38).clamp(0.0, 1.0) as f32;
    let g_ease = anim::Easing::Bezier16_1_3_1.eval(guide_t);
    let card = Rect::from_center_size(
        card.center() + Vec2::new(0.0, 10.0 * (1.0 - g_ease)),
        card.size() * (0.982 + 0.018 * g_ease),
    );
    let card_painter = &painter_alpha(painter, 0.4 + 0.6 * g_ease);
    let painter = card_painter;

    // Scanning line inside the ring (original `visual-guide-scan 1.8s`:
    // translateY 0 -> 82px, opacity .26 -> .72 -> .18).
    let scan_t = ((s.now - s.guide_started_at) % 1.8) / 1.8;
    let scan_y = ring.top() + ring.height() * scan_t as f32;
    let scan_a = if scan_t < 0.5 {
        0.26 + (0.72 - 0.26) * (scan_t as f32 / 0.5)
    } else {
        0.72 + (0.18 - 0.72) * ((scan_t as f32 - 0.5) / 0.5)
    };
    painter.line_segment(
        [
            Pos2::new(ring.left() + 6.0, scan_y),
            Pos2::new(ring.right() - 6.0, scan_y),
        ],
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, (scan_a * 255.0) as u8)),
    );

    // Card glass.
    for i in 0..4 {
        painter.rect_filled(card.expand(i as f32 * 3.0 + 2.0), corner(14), black_a(9));
    }
    // The card sits on an opaque scrim, so the glass backdrop would show
    // unrelated scene content: keep the original's near-opaque fill.
    painter.rect_filled(card, corner(14), Color32::from_rgba_unmultiplied(18, 18, 22, 246));
    painter.rect_stroke(card, corner(14), Stroke::new(1.0, Color32::from_rgba_unmultiplied(244, 210, 138, 46)), StrokeKind::Inside);
    // Top accent line: pink -> champagne fade.
    let accent = Rect::from_min_size(card.min, Vec2::new(card.width(), 1.5));
    painter.rect_filled(Rect::from_min_max(accent.min, Pos2::new(accent.left() + card.width() * 0.55, accent.bottom())), corner(0), Color32::from_rgba_unmultiplied(255, 83, 103, 178));
    painter.rect_filled(Rect::from_min_max(Pos2::new(accent.left() + card.width() * 0.55, accent.top()), Pos2::new(accent.right(), accent.bottom())), corner(0), Color32::from_rgba_unmultiplied(244, 210, 138, 130));

    let mut y = card.top() + 17.0;
    text_l(painter, Pos2::new(card.left() + 18.0, y), step.kicker, 10.0, Color32::from_rgba_unmultiplied(255, 83, 103, 200));
    y += 22.0;
    painter.text(
        Pos2::new(card.left() + 18.0, y),
        Align2::LEFT_TOP,
        step.title,
        FontId::proportional(16.0),
        ink(),
    );
    y += 31.0;
    painter.galley(Pos2::new(card.left() + 18.0, y), body_galley, Color32::WHITE);
    y += painter.layout(step.body.to_string(), FontId::proportional(12.5), Color32::WHITE, card_w - 36.0).size().y;
    y += 11.0;
    // Hint strip.
    let hint = Rect::from_min_size(Pos2::new(card.left() + 18.0, y), Vec2::new(card.width() - 36.0, 24.0));
    painter.rect_filled(hint, corner(8), white_a(9));
    let hint_text = if idx == steps.len() - 1 { "点击空白处完成引导" } else { "点击空白处也可以继续" };
    text_l(painter, Pos2::new(hint.left() + 9.0, hint.center().y), hint_text, 9.5, muted());
    y += 34.0;

    // Actions: 跳过 | progress | 下一步/完成.
    let skip = Rect::from_min_size(Pos2::new(card.left() + 18.0, y), Vec2::new(56.0, 28.0));
    let skip_resp = interact(ui, skip, "guide-skip", Sense::click());
    let skip_h = hover_anim(ui, &skip_resp, HOVER_FAST_S);
    if skip_resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    painter.rect_filled(skip, corner(9), white_a((10.0 + 10.0 * skip_h) as u8));
    text_c(painter, skip.center(), "跳过", 11.0, lerp_color(muted(), ink(), skip_h));
    if skip_resp.clicked() {
        close_guide(s);
        return;
    }

    let next_label = if idx == steps.len() - 1 { "完成" } else { "下一步" };
    let next = Rect::from_min_size(Pos2::new(card.right() - 18.0 - 84.0, y), Vec2::new(84.0, 28.0));
    let next_resp = interact(ui, next, "guide-next", Sense::click());
    let next_h = hover_anim(ui, &next_resp, HOVER_FAST_S);
    if next_resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    painter.rect_filled(next, corner(9), lerp_color(Color32::from_rgba_unmultiplied(244, 210, 138, 216), Color32::from_rgb(244, 210, 138), next_h));
    text_c(painter, next.center(), next_label, 11.0, Color32::from_rgb(24, 18, 8));
    if next_resp.clicked() {
        advance_guide(s, steps.len());
        return;
    }

    text_r(
        painter,
        Pos2::new(next.left() - 10.0, next.center().y),
        &format!("{} / {}", idx + 1, steps.len()),
        10.0,
        muted(),
    );
}

fn advance_guide(s: &mut UiState, total: usize) {
    match s.guide_step {
        Some(idx) if idx + 1 < total => s.guide_step = Some(idx + 1),
        Some(_) => close_guide(s),
        None => {}
    }
}

fn close_guide(s: &mut UiState) {
    s.guide_step = None;
    s.guide_seen = true;
}

/// Full-screen drop target overlay (original `#drop-overlay`: black 85% +
/// 10px blur, dashed frame, 18px letterspaced label).
fn draw_drop_overlay(painter: &egui::Painter, s: &UiState, full: Rect) {
    if !s.drag_hover {
        return;
    }
    painter.rect_filled(full, corner(0), black_a(216));
    let frame = full.shrink2(Vec2::new(48.0, 48.0));
    let dash = 14.0;
    let mut x = frame.left();
    while x < frame.right() {
        let x2 = (x + dash).min(frame.right());
        painter.line_segment(
            [Pos2::new(x, frame.top()), Pos2::new(x2, frame.top())],
            Stroke::new(1.4, white_a(120)),
        );
        painter.line_segment(
            [Pos2::new(x, frame.bottom()), Pos2::new(x2, frame.bottom())],
            Stroke::new(1.4, white_a(120)),
        );
        x += dash * 2.0;
    }
    let mut y = frame.top();
    while y < frame.bottom() {
        let y2 = (y + dash).min(frame.bottom());
        painter.line_segment(
            [Pos2::new(frame.left(), y), Pos2::new(frame.left(), y2)],
            Stroke::new(1.4, white_a(120)),
        );
        painter.line_segment(
            [Pos2::new(frame.right(), y), Pos2::new(frame.right(), y2)],
            Stroke::new(1.4, white_a(120)),
        );
        y += dash * 2.0;
    }
    painter.text(
        full.center(),
        Align2::CENTER_CENTER,
        "拖 放 音 乐 或 封 面",
        FontId::proportional(18.0),
        white_a(200),
    );
}
