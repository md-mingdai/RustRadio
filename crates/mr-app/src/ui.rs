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
/// `#search-stack` in DIY mode is `min(520px, 58vw)`; simple mode widens the
/// whole `#search-area` to `min(620px, 100vw - 56px)` (`index.css:1809`,
/// `2237`), and the immersive stage narrows it to `min(360px, 52vw)`
/// (`1801`).
const SEARCH_W_DIY: f32 = 520.0;
const SEARCH_W_SIMPLE: f32 = 620.0;
const SEARCH_H: f32 = 58.0;
/// `#search-results { max-height: 360px }` (`index.css:1899`); simple mode
/// raises it to `min(420px, 100vh - 210px)` (`2269`).
const SEARCH_RESULTS_MAX_H: f32 = 360.0;
const SEARCH_RESULTS_MAX_H_SIMPLE: f32 = 420.0;
/// One result row: `.search-result { padding: 10px 16px; gap: 12px }` around
/// a 40px cover → 60px pitch (`index.css:1992`).
const SEARCH_ROW_H: f32 = 60.0;
/// `#bottom-bar` is content-driven: padding `9px 22px 14px`, a 4px progress
/// row (margins 4/1), 10px gap and a 62px control cluster → 104px
/// (`index.css:5092-5112`).
const PLAYER_H: f32 = 104.0;
/// `#progress-bar { width: calc(100% - clamp(86px,10vw,156px)) }`.
const PLAYER_PROGRESS_INSET: f32 = 156.0;
const PLAYER_PAD_X: f32 = 22.0;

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
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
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
    /// Every remaining console knob (`fxDefaults` in
    /// `00-state/04-fx-defaults.js`), keyed by its console label. Sliders and
    /// toggles read/write here so the full 189-item console persists even
    /// where the renderer has no consumer yet.
    #[serde(default)]
    pub extra: std::collections::BTreeMap<String, f32>,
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
            extra: std::collections::BTreeMap::new(),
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
    /// Album name (shown in the track-detail modal).
    pub album: String,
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
            album: String::new(),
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

/// Wire drag from a provider output port to the MR input (`dragging-line`).
#[derive(Clone, Copy, Default)]
pub struct LoginWireDrag {
    /// Provider index the wire starts from.
    pub provider: usize,
    /// Source port centre.
    pub from: Pos2,
    /// Latest pointer position (unsnapped).
    pub raw: Pos2,
    /// Drop test passed on this frame.
    pub over_hub: bool,
}

/// Grip drag that reorders provider rows (`sorting-provider`).
#[derive(Clone, Copy, Default)]
pub struct LoginRowDrag {
    pub provider: usize,
    pub press: Pos2,
    /// Passed the 5 px threshold.
    pub active: bool,
}

pub struct UiState {
    pub home: bool,
    pub diy: bool,
    pub playing: bool,
    pub progress: f32,
    pub volume: f32,
    pub liked: bool,
    /// NetEase ids currently liked (persisted + mirrored to the cloud).
    pub liked_ids: std::collections::HashSet<String>,
    /// Provider id of the track on the player bar (for the heart button).
    pub active_track_id: Option<String>,
    /// `(id, liked)` queued for the provider's `/api/song/like`.
    pub like_request: Option<(String, bool)>,
    pub search: String,
    pub search_focus: bool,
    pub search_mode: usize,
    pub search_results: bool,
    /// Recent search queries (original `searchHistory`, newest first, 8 max);
    /// shown as chips when the box is focused and empty.
    pub search_history: Vec<String>,
    /// `#upload-panel` is open (the DIY import menu under the upload button).
    pub upload_open: bool,
    /// 0 = cover image, 1 = single file, 2 = folder; drained by the app.
    pub upload_choice_request: Option<usize>,
    /// Audio fade-in / fade-out in seconds (`mineradio-audio-fade-v1`,
    /// `ST00:64`, defaults 0.45 / 0.40; volume popover rows).
    pub fade_in_secs: f32,
    pub fade_out_secs: f32,
    /// Centre of the 词 button this frame (anchors the timing popover).
    pub lyric_btn_center: Option<Pos2>,
    /// Mini-queue row asked to be removed / promoted to next; drained by the
    /// app (`mini-queue-remove` / `mini-queue-next`).
    pub mini_queue_remove_request: Option<usize>,
    pub mini_queue_next_request: Option<usize>,
    pub playlist_open: bool,
    pub fx_open: bool,
    /// Vertical scroll offset of the FX console content (`#fx-panel` has
    /// `overflow-y:auto`, `index.css:11480`).
    pub fx_scroll: f32,
    /// Tab the scroll offset belongs to (reset on tab change).
    pub fx_scroll_tab: usize,
    /// `#fx-console-search` query; matching rows get highlighted and
    /// non-matching groups collapse.
    pub fx_search: String,
    /// The console was pinned open by a fab click (survives pointer leave).
    pub fx_pinned: bool,
    /// Clock the mini queue opened (row stagger anchor).
    pub mini_queue_at: f64,
    /// Mini queue scroll offset in pixels (wheel-eased).
    pub mini_queue_scroll: f32,
    pub mini_queue_scroll_target: f32,
    /// Rotation offset of the FOR YOU strip (换一首 advances it).
    pub foryou_offset: usize,
    /// Controls auto-hide is on (original `fx.controlsAutoHide`, default off).
    pub auto_hide_controls: bool,
    /// The bar is currently tucked away (soft-hidden, translateY 88px).
    pub controls_hidden: bool,
    /// Pointer last interacted with the controls; the hide delay runs from it.
    controls_awake_at: f64,
    pub playlist_tab: usize,
    /// Ask the app for the signed-in user's playlists (panel/library open).
    pub playlists_request: bool,
    /// Playlist-panel scroll offset for the song-list tabs.
    pub playlist_scroll: f32,
    pub playlist_scroll_target: f32,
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
    /// Transient operation notice pinned to the bottom-right ("正在解析
    /// 音源…" / "正在分析混音…"), separate from the top-centre `toast`.
    pub op_toast: Option<(String, f64)>,
    pub op_toast_start: f64,
    /// While a track switch is still resolving the source, the player bar
    /// keeps showing the previous title/artist (the original only swaps the
    /// metadata once `playQueueAt` has the new audio).
    pub switch_ghost: Option<DemoTrack>,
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
    pub search_peek_enter_at: f64,
    /// Pointer left; the bar retracts when this passes (170 ms).
    pub search_peek_leave_at: f64,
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
    /// `#playlist-panel.pinned` (`mineradio-playlist-panel-pinned-v1`): the
    /// panel stays open instead of closing when the pointer leaves.
    pub playlist_pinned: bool,
    /// Left-edge dwell timers for the playlist peek
    /// (`02-peek-panels-upload.js:200-300`): open after 220 ms in the edge
    /// band, close 72 ms after leaving the panel + 46px bridge.
    pub playlist_peek_enter_at: f64,
    pub playlist_peek_leave_at: f64,
    /// `清空` in the queue toolbar (`clearQueue`); drained by the app.
    pub queue_clear_request: bool,
    /// `body.fx-fab-auto-hide`: the fab tucks off-screen until the pointer
    /// reaches the right edge (`mineradio-fx-fab-auto-hide`).
    pub fx_fab_auto_hide: bool,
    /// `body.user-capsule-auto-hide`: the top-right cluster slides out until
    /// the pointer nears the right edge (`mineradio-user-capsule-auto-hide-v1`).
    pub capsule_auto_hide: bool,
    /// `mineradio-playback-quality-v1`: per-provider quality key, index by
    /// `Source` order (NE, QQ, KG, QS). Defaults `hires/lossless/lossless/
    /// standard` (`00-core-stores.js:113`).
    pub quality_prefs: [&'static str; 4],
    /// `#quality-popover` is open (click the quality pill in the player bar).
    pub quality_open: bool,
    /// A new quality level was picked; the app re-resolves the current track
    /// (`applyPlaybackQualityToCurrentTrack`).
    pub quality_change_request: bool,
    /// `#update-modal` (click the update ring or the "发现新版本" toast).
    pub update_modal_open: bool,
    /// `#cover-crop-modal`: opened after dropping an image; commit applies
    /// the cropped cover.
    pub cover_crop_open: bool,
    /// `#wallpaper-engine-modal` (Windows-only library browser).
    pub wallpaper_modal_open: bool,
    /// Zoom of the crop stage (`#cover-crop-zoom`, 1..3.2).
    pub cover_crop_zoom: f32,
    /// 使用封面 was pressed; the app applies the pending image.
    pub cover_crop_commit_request: bool,
    /// The image being cropped (already decoded to a texture).
    pub cover_crop_texture: Option<egui::TextureHandle>,
    /// `#collect-modal` (collect button in the player bar).
    pub collect_modal_open: bool,
    pub collect_new_name: String,
    /// `#local-beat-modal` (offered when a local file starts playing).
    pub local_beat_modal_open: bool,
    /// 0 MR, 1 DJ.
    pub local_beat_mode: usize,
    /// `#custom-lyric-modal` (自定义歌词 editor).
    pub custom_lyric_modal_open: bool,
    pub custom_lyric_input: String,
    /// `#audio-output-workflow-modal` (音频路由 Patch Bay).
    pub audio_output_modal_open: bool,
    /// `#source-fallback-notice`: title + body of the auto-switch notice.
    pub fallback_notice: Option<(String, String)>,
    pub fallback_notice_at: f64,
    /// `#cuefield-feedback`: the transition-quality prompt (title/meta).
    pub cuefield_feedback: Option<(String, String)>,
    /// `#user-modal` (account info, opened by the capsule when signed in).
    pub user_modal_open: bool,
    /// Active provider tab in the user modal: 0 NE, 1 QQ, 2 KG, 3 QS.
    pub user_modal_provider: usize,
    /// `#track-detail-modal` (`openTrackDetailModal('song'|'artist'|'album')`).
    pub track_detail_open: bool,
    /// Which tab the detail modal shows: 0 歌曲, 1 歌手, 2 专辑.
    pub track_detail_view: usize,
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
    /// `#login-auth-drawer.show` — opened once a provider port is wired.
    pub login_drawer_open: bool,
    /// Per-provider `展示` switch (external capsule visibility).
    pub login_external: [bool; 4],
    /// The provider node is wired to the MR hub (draws the connector line).
    /// The original starts unconnected and shows the QR drawer after a drag;
    /// we wire the selected provider automatically so the flow still works.
    pub login_connected: bool,
    /// Providers that already have a live session (draw a connected line and
    /// a champagne border).
    pub login_connected_providers: [bool; 4],
    /// Active wire drag (port → hub) and grip reorder drag.
    pub login_wire_drag: Option<LoginWireDrag>,
    pub login_row_drag: Option<LoginRowDrag>,
    /// Transient "dropped on MR, waiting for login" provider (`loginWorkflowPendingProvider`).
    pub login_pending: Option<usize>,
    /// Display order of provider rows (`mineradio-account-provider-order-v1`).
    pub login_order: [usize; 4],
    /// Wall clock until the `.connecting` breathe ends.
    pub login_connecting_until: f64,
    // --- RustRadio settings (see `draw_settings_modal`) -------------------
    pub settings_open: bool,
    pub settings_tab: usize,
    pub restore_last: bool,
    pub close_to_tray: bool,
    pub pointer_auto_hide: bool,
    /// Browser backend: 0 system / 1 embedded / 2 custom.
    pub browser_mode: u8,
    pub browser_path_input: String,
    pub browser_path_saved: String,
    /// Detected system browsers: (name, version, path).
    pub browser_candidates: Vec<(String, String, String)>,
    /// 0 idle, 1 probing, 2 done.
    pub browser_probe_state: u8,
    pub browser_embedded_ready: bool,
    pub browser_embedded_version: String,
    pub browser_embedded_mb: f32,
    pub browser_downloading: bool,
    pub browser_download_progress: f32,
    pub browser_probe_request: bool,
    pub browser_download_request: bool,
    pub browser_delete_request: bool,
    pub browser_clean_profile_request: bool,
    pub browser_path_save_request: bool,
    /// Provider index the browser-unavailable dialog is for.
    pub browser_prompt: Option<usize>,
    pub browser_prompt_never: bool,
    pub settings_logout: Option<usize>,
    pub settings_clear_sessions: bool,
    /// Provider whose browser login the shell should open (node-graph drop or
    /// the drawer's 开始登录 for QQ/Kugou/Qishui).
    pub provider_browser_login: Option<usize>,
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
            liked_ids: std::collections::HashSet::new(),
            active_track_id: None,
            like_request: None,
            search: String::new(),
            search_focus: false,
            search_mode: 0,
            search_results: false,
            search_history: Vec::new(),
            upload_open: false,
            upload_choice_request: None,
            fade_in_secs: 0.45,
            fade_out_secs: 0.40,
            lyric_btn_center: None,
            mini_queue_remove_request: None,
            mini_queue_next_request: None,
            playlist_open: false,
            fx_open: false,
            fx_scroll: 0.0,
            fx_scroll_tab: 0,
            fx_search: String::new(),
            fx_pinned: false,
            mini_queue_at: 0.0,
            mini_queue_scroll: 0.0,
            mini_queue_scroll_target: 0.0,
            foryou_offset: 0,
            auto_hide_controls: false,
            controls_hidden: false,
            controls_awake_at: 0.0,
            playlist_tab: 0,
            playlists_request: false,
            playlist_scroll: 0.0,
            playlist_scroll_target: 0.0,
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
            op_toast: None,
            op_toast_start: 0.0,
            switch_ghost: None,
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
            playlist_pinned: false,
            playlist_peek_enter_at: 0.0,
            playlist_peek_leave_at: 0.0,
            queue_clear_request: false,
            fx_fab_auto_hide: false,
            capsule_auto_hide: false,
            quality_prefs: ["hires", "lossless", "lossless", "standard"],
            quality_open: false,
            quality_change_request: false,
            update_modal_open: false,
            cover_crop_open: false,
            wallpaper_modal_open: false,
            cover_crop_zoom: 1.0,
            cover_crop_commit_request: false,
            cover_crop_texture: None,
            collect_modal_open: false,
            collect_new_name: String::new(),
            local_beat_modal_open: false,
            local_beat_mode: 0,
            custom_lyric_modal_open: false,
            custom_lyric_input: String::new(),
            audio_output_modal_open: false,
            fallback_notice: None,
            fallback_notice_at: 0.0,
            cuefield_feedback: None,
            user_modal_open: false,
            user_modal_provider: 0,
            track_detail_open: false,
            track_detail_view: 0,
            account_announced: false,
            search_tracks: Vec::new(),
            play_request: None,
            login_open: false,
            login_requested: false,
            login_status: String::new(),
            login_ok: false,
            login_provider: 0,
            login_mode: 0,
            login_drawer_open: false,
            login_external: [false; 4],
            login_connected: false,
            login_connected_providers: [false; 4],
            login_wire_drag: None,
            login_row_drag: None,
            login_pending: None,
            login_order: [0, 1, 2, 3],
            login_connecting_until: 0.0,
            settings_open: false,
            settings_tab: 0,
            restore_last: true,
            close_to_tray: true,
            pointer_auto_hide: true,
            browser_mode: 0,
            browser_path_input: String::new(),
            browser_path_saved: String::new(),
            browser_candidates: Vec::new(),
            browser_probe_state: 0,
            browser_embedded_ready: false,
            browser_embedded_version: String::new(),
            browser_embedded_mb: 0.0,
            browser_downloading: false,
            browser_download_progress: 0.0,
            browser_probe_request: false,
            browser_download_request: false,
            browser_delete_request: false,
            browser_clean_profile_request: false,
            browser_path_save_request: false,
            browser_prompt: None,
            browser_prompt_never: false,
            settings_logout: None,
            settings_clear_sessions: false,
            provider_browser_login: None,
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
    /// Bottom-right operation notice: short-lived, replaced in place, and
    /// cleared by whoever finishes the operation.
    pub fn op_toast(&mut self, msg: impl Into<String>) {
        self.op_toast = Some((msg.into(), self.now + 2.6));
        self.op_toast_start = self.now;
    }

    pub fn clear_op_toast(&mut self) {
        self.op_toast = None;
    }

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
        // `#search-area` starts at `top:-76px` and only peeks in on the top
        // band / focus / results — including over the home dashboard
        // (`index.css:1775-1793`, `02-peek-panels-upload.js:413-421`).
        let search_target = if self.immersive {
            0.0
        } else if !self.search.trim().is_empty() || self.search_focus {
            // A typed query (or an active field) pins the bar and its
            // results open even after the pointer leaves the peek band.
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

    // `#hint` starts empty in the original (`index.html:97`); it only ever
    // carries transient guidance text and fades over 1 s. Nothing to draw on
    // the idle stage.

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
    if player_mix > 0.5 {
        // Called every frame so the popover can fade *out* (the guard lives
        // inside, on the animation).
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
    // Always called: the modal's own animation owns the fade in/out.
    draw_track_detail_modal(ui, &painter, s, full);
    // Always called: the modal's own animation owns the fade in/out.
    draw_user_modal(ui, &painter, s, full);
    // Always called: the modal's own animation owns the fade in/out.
    draw_update_modal(ui, &painter, s, full);
    // Always called: the modal's own animation owns the fade in/out.
    draw_cover_crop_modal(ui, &painter, s, full);
    // Always called: the modal's own animation owns the fade in/out.
    draw_wallpaper_modal(ui, &painter, s, full);
    // Always called: the modal's own animation owns the fade in/out.
    draw_collect_modal(ui, &painter, s, full);
    // Always called: the modal's own animation owns the fade in/out.
    draw_local_beat_modal(ui, &painter, s, full);
    // Always called: the modal's own animation owns the fade in/out.
    draw_custom_lyric_modal(ui, &painter, s, full);
    // Always called: the modal's own animation owns the fade in/out.
    draw_audio_output_modal(ui, &painter, s, full);
    // RustRadio settings page + the embedded-browser download prompt.
    draw_settings_modal(ui, &painter, s, full);
    draw_browser_prompt_modal(ui, &painter, s, full);

    tick_pulses(s, &painter);
    draw_thumb(ui, &painter, s, full);
    draw_fallback_notice(ui, &painter, s, full);
    draw_cuefield_feedback(ui, &painter, s, full);
    draw_trial_banner(ui, &painter, s, full);
    draw_toast(ui, &painter, s, full);
    draw_op_toast(&painter, s, full);
    draw_drop_overlay(&painter, s, full);
    draw_guide(ui, &painter, s, full);

    // Which regions swallow the scene wheel zoom (original isPointerOverUi).
    let pointer = ui.input(|i| i.pointer.hover_pos());
    // Top hot band: y < 66px or hovering the search cluster / its drop-down.
    let sw = search_width(full, s);
    let search_hover = pointer
        .map(|p| {
            p.y < 66.0
                || Rect::from_min_size(
                    Pos2::new(full.center().x - sw * 0.5 - 12.0, full.top() + 24.0),
                    Vec2::new(sw + 100.0, SEARCH_H + 24.0),
                )
                .expand(24.0)
                .contains(p)
                || (s.search_results
                    && Rect::from_min_max(
                        Pos2::new(full.center().x - sw * 0.5, full.top() + 90.0),
                        Pos2::new(full.center().x + sw * 0.5, full.top() + 460.0),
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

    // Left-edge playlist peek (`02-peek-panels-upload.js:200-300`): the
    // trigger band is `x < 104` (fullscreen 128, home dashboard 16), between
    // `clamp(82, .14H, 132)` and `H - clamp(104, .16H, 150)`, excluding the
    // bottom-left controls block. Entering dwells 220 ms, leaving closes
    // after 72 ms once the pointer clears the panel + 46px bridge.
    let panel_open = s.playlist_open;
    if let Some(p) = pointer {
        let h = full.height();
        let top_gut = (h * 0.14).clamp(82.0, 132.0);
        let bot_gut = (h * 0.16).clamp(104.0, 150.0);
        let trigger_x = if s.home { 16.0 } else if s.fullscreen { 128.0 } else { 104.0 };
        let band_y = p.y > top_gut && p.y < h - bot_gut;
        let bottom_block = p.y >= h - 112.0 && p.x < 176.0;
        let in_trigger = band_y && !bottom_block && p.x >= 0.0 && p.x < trigger_x;
        let panel_rect = Rect::from_min_size(
            Pos2::new(full.left() + 32.0, full.top() + 78.0),
            Vec2::new(340.0, full.height() - 120.0),
        );
        let in_panel = panel_open
            && p.x >= panel_rect.left() - 26.0
            && p.x <= panel_rect.right() + 28.0
            && p.y >= panel_rect.top() - 30.0
            && p.y <= panel_rect.bottom() + 30.0;
        // Bridge: anywhere left of the panel edge + focus padding (42) while
        // vertically inside the panel ± 34.
        let in_bridge = panel_open
            && p.x >= 0.0
            && p.x <= panel_rect.right() + 42.0
            && p.y >= panel_rect.top() - 34.0
            && p.y <= panel_rect.bottom() + 34.0;
        if in_trigger {
            if s.playlist_peek_enter_at <= 0.0 {
                s.playlist_peek_enter_at = s.now;
            }
            s.playlist_peek_leave_at = s.now + 0.072;
        } else if in_panel || in_bridge {
            s.playlist_peek_leave_at = s.now + 0.072;
        }
        if s.playlist_peek_enter_at > 0.0 && s.now - s.playlist_peek_enter_at >= 0.220 && !panel_open {
            s.playlist_open = true;
            s.playlist_rows_at = s.now;
        }
        // The panel stays open once summoned; it closes on an outside click,
        // Escape or the close button — not because the pointer left.
    } else {
        s.playlist_peek_enter_at = 0.0;
        s.playlist_peek_leave_at = 0.0;
    }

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

    // Shelf wheel-equivalent keys (`[`, `]`, PageUp / PageDown).
    if s.shelf.open {
        if ui.input(|i| i.key_pressed(egui::Key::OpenBracket) || i.key_pressed(egui::Key::PageUp)) {
            s.shelf.step(-1);
        }
        if ui.input(|i| i.key_pressed(egui::Key::CloseBracket) || i.key_pressed(egui::Key::PageDown)) {
            s.shelf.step(1);
        }
    }
    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        if s.settings_open {
            s.settings_open = false;
        } else if s.browser_prompt.is_some() {
            s.browser_prompt = None;
        } else if s.guide_step.is_some() {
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

/// egui ships a single weight per family; the reference sets 700-950 on
/// names, logos and headings, so those labels are painted twice with a
/// sub-pixel offset to fake the bold.
fn text_l_bold(painter: &egui::Painter, pos: Pos2, text: impl ToString, size: f32, color: Color32) {
    let t = text.to_string();
    text_l(painter, pos, &t, size, color);
    text_l(painter, pos + Vec2::new(0.55, 0.0), &t, size, color);
}

fn text_c_bold(painter: &egui::Painter, pos: Pos2, text: impl ToString, size: f32, color: Color32) {
    let t = text.to_string();
    text_c(painter, pos, &t, size, color);
    text_c(painter, pos + Vec2::new(0.55, 0.0), &t, size, color);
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
            rounded_texture(painter, tex, rect, radius);
            return;
        }
        if !s.cover_requests.iter().any(|u| u == url) {
            s.cover_requests.push(url.clone());
        }
    }
    cover_art(painter, rect, track.hue, radius);
}

/// Rounded cover art as a textured triangle fan. `Image::paint_at` paints on
/// the `Ui`'s own painter, so it escaped any `with_clip_rect` a caller had
/// applied (the search sheet's scrolled rows showed covers spilling over the
/// panel edge); building the mesh on the passed painter keeps the clip.
fn rounded_texture(painter: &egui::Painter, tex: &egui::TextureHandle, rect: Rect, radius: u8) {
    if rect.width() < 1.0 || rect.height() < 1.0 {
        return;
    }
    let r = (radius as f32)
        .min(rect.width() * 0.5)
        .min(rect.height() * 0.5);
    let size = rect.size();
    let uv_at = |pos: Pos2| {
        egui::pos2(
            (pos.x - rect.left()) / size.x,
            (pos.y - rect.top()) / size.y,
        )
    };
    let mut mesh = egui::Mesh::with_texture(tex.id());
    let mut idx: Vec<u32> = Vec::new();
    let push = |mesh: &mut egui::Mesh, pos: Pos2| {
        mesh.vertices.push(egui::epaint::Vertex {
            pos,
            uv: uv_at(pos),
            color: Color32::WHITE,
        });
        (mesh.vertices.len() - 1) as u32
    };
    let center = push(&mut mesh, rect.center());
    let arcs = [
        (Pos2::new(rect.left() + r, rect.top() + r), std::f32::consts::PI, 1.5 * std::f32::consts::PI),
        (Pos2::new(rect.right() - r, rect.top() + r), 1.5 * std::f32::consts::PI, 2.0 * std::f32::consts::PI),
        (Pos2::new(rect.right() - r, rect.bottom() - r), 0.0, 0.5 * std::f32::consts::PI),
        (Pos2::new(rect.left() + r, rect.bottom() - r), 0.5 * std::f32::consts::PI, std::f32::consts::PI),
    ];
    for (c, a0, a1) in arcs {
        for i in 0..=6 {
            let a = a0 + (a1 - a0) * i as f32 / 6.0;
            idx.push(push(&mut mesh, Pos2::new(c.x + a.cos() * r, c.y + a.sin() * r)));
        }
    }
    for w in idx.windows(2) {
        mesh.add_triangle(center, w[0], w[1]);
    }
    if let (Some(first), Some(last)) = (idx.first(), idx.last()) {
        mesh.add_triangle(center, *last, *first);
    }
    painter.add(egui::Shape::mesh(mesh));
}

/// Row/cell placeholder: `.queue-item img` / `.search-result img` /
/// `#thumb-cover` all use a flat `rgba(255,255,255,.05..075)` block — no
/// artwork until the real cover resolves.
fn cover_art(painter: &egui::Painter, rect: Rect, _hue: f32, radius: u8) {
    painter.rect_filled(
        rect,
        corner(radius),
        Color32::from_rgba_unmultiplied(255, 255, 255, 14),
    );
    painter.rect_stroke(rect, corner(radius), Stroke::new(1.0, white_a(10)), StrokeKind::Inside);
}

/// `.control-cover.cover-empty`: `radial-gradient(circle at 35% 28%,
/// rgba(255,255,255,.18), transparent 24%), linear-gradient(135deg,
/// rgba(255,255,255,.10), rgba(255,255,255,.025))` (`index.css:5369`).
fn cover_empty(painter: &egui::Painter, rect: Rect, radius: u8) {
    diagonal_gradient(
        painter,
        rect,
        radius,
        Color32::from_rgba_unmultiplied(255, 255, 255, 26),
        Color32::from_rgba_unmultiplied(255, 255, 255, 14),
        Color32::from_rgba_unmultiplied(255, 255, 255, 6),
    );
    for i in 0..10 {
        let t = i as f32 / 9.0;
        painter.circle_filled(
            Pos2::new(rect.left() + rect.width() * 0.35, rect.top() + rect.height() * 0.28),
            rect.width() * 0.24 * (1.0 - t),
            Color32::from_rgba_unmultiplied(255, 255, 255, (5.0 * (1.0 - t)) as u8),
        );
    }
}


/// Seam-free linear gradient over `rect` using a 4-vertex mesh (per-vertex
/// colours interpolate in the shader, unlike stacked bands).
fn gradient_rect(painter: &egui::Painter, rect: Rect, top: Color32, bottom: Color32) {
    let mut mesh = egui::Mesh::default();
    for (pos, col) in [
        (rect.left_top(), top),
        (rect.right_top(), top),
        (rect.right_bottom(), bottom),
        (rect.left_bottom(), bottom),
    ] {
        mesh.vertices.push(egui::epaint::Vertex {
            pos,
            uv: egui::epaint::WHITE_UV,
            color: col,
        });
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(egui::Shape::mesh(mesh));
}

/// Seam-free 2D gradient over a rounded rect: a triangle fan whose vertex
/// colours come from `f`. Linear gradients interpolate exactly in the shader,
/// and unlike a 4-vertex mesh the corners stay rounded.
fn rounded_gradient(painter: &egui::Painter, rect: Rect, radius: u8, f: impl Fn(Pos2) -> Color32) {
    if rect.width() <= 2.0 || rect.height() <= 2.0 {
        painter.rect_filled(rect, corner(radius), f(rect.center()));
        return;
    }
    let r = (radius as f32)
        .min(rect.width() * 0.5)
        .min(rect.height() * 0.5);
    let mut mesh = egui::Mesh::default();
    let mut idx: Vec<u32> = Vec::new();
    let push = |mesh: &mut egui::Mesh, pos: Pos2| {
        mesh.vertices.push(egui::epaint::Vertex {
            pos,
            uv: egui::epaint::WHITE_UV,
            color: f(pos),
        });
        (mesh.vertices.len() - 1) as u32
    };
    let center = push(&mut mesh, rect.center());
    let arcs = [
        (Pos2::new(rect.left() + r, rect.top() + r), std::f32::consts::PI, 1.5 * std::f32::consts::PI),
        (Pos2::new(rect.right() - r, rect.top() + r), 1.5 * std::f32::consts::PI, 2.0 * std::f32::consts::PI),
        (Pos2::new(rect.right() - r, rect.bottom() - r), 0.0, 0.5 * std::f32::consts::PI),
        (Pos2::new(rect.left() + r, rect.bottom() - r), 0.5 * std::f32::consts::PI, std::f32::consts::PI),
    ];
    for (c, a0, a1) in arcs {
        for i in 0..=6 {
            let a = a0 + (a1 - a0) * i as f32 / 6.0;
            idx.push(push(&mut mesh, Pos2::new(c.x + a.cos() * r, c.y + a.sin() * r)));
        }
    }
    for w in idx.windows(2) {
        mesh.add_triangle(center, w[0], w[1]);
    }
    if let (Some(first), Some(last)) = (idx.first(), idx.last()) {
        mesh.add_triangle(center, *last, *first);
    }
    painter.add(egui::Shape::mesh(mesh));
}

/// Soft radial highlight (`radial-gradient(circle, c, transparent)`): a
/// 48-segment fan fading linearly from `color` at `center` to transparent.
fn radial_glow(painter: &egui::Painter, center: Pos2, radius: f32, color: Color32) {
    if radius <= 1.0 || color.a() == 0 {
        return;
    }
    let n = 48usize;
    let mut mesh = egui::Mesh::default();
    mesh.vertices.push(egui::epaint::Vertex {
        pos: center,
        uv: egui::epaint::WHITE_UV,
        color,
    });
    let edge = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 0);
    for i in 0..=n {
        let a = i as f32 / n as f32 * std::f32::consts::TAU;
        mesh.vertices.push(egui::epaint::Vertex {
            pos: center + Vec2::new(a.cos(), a.sin()) * radius,
            uv: egui::epaint::WHITE_UV,
            color: edge,
        });
    }
    for i in 1..=n as u32 {
        mesh.add_triangle(0, i, i + 1);
    }
    painter.add(egui::Shape::mesh(mesh));
}

/// Paints `linear-gradient(135deg, c0, c1, c2)` over a rounded rect as a
/// triangle fan with per-vertex colours (egui has no gradient fill and a
/// plain clipped band stack would square off the corners).
fn diagonal_gradient(painter: &egui::Painter, rect: Rect, radius: u8, c0: Color32, c1: Color32, c2: Color32) {
    let r = radius as f32;
    if rect.width() <= 2.0 || rect.height() <= 2.0 {
        painter.rect_filled(rect, corner(radius), c0);
        return;
    }
    let grad = |pos: Pos2| {
        // t = 0 at the top-left corner, 1 at the bottom-right (135°).
        let t = (((pos.x - rect.left()) + (pos.y - rect.top()))
            / (rect.width() + rect.height()).max(1.0))
            .clamp(0.0, 1.0);
        if t < 0.5 {
            lerp_color(c0, c1, t * 2.0)
        } else {
            lerp_color(c1, c2, (t - 0.5) * 2.0)
        }
    };
    let mut mesh = egui::Mesh::default();
    let mut add = |pos: Pos2| {
        mesh.vertices.push(egui::epaint::Vertex {
            pos,
            uv: egui::epaint::WHITE_UV,
            color: grad(pos),
        });
        (mesh.vertices.len() - 1) as u32
    };
    let center = add(rect.center());
    // Rounded-rect outline: 4 arcs of 6 segments.
    let mut outline: Vec<u32> = Vec::new();
    let corners = [
        (Pos2::new(rect.left() + r, rect.top() + r), std::f32::consts::PI, 1.5 * std::f32::consts::PI),
        (Pos2::new(rect.right() - r, rect.top() + r), 1.5 * std::f32::consts::PI, 2.0 * std::f32::consts::PI),
        (Pos2::new(rect.right() - r, rect.bottom() - r), 0.0, 0.5 * std::f32::consts::PI),
        (Pos2::new(rect.left() + r, rect.bottom() - r), 0.5 * std::f32::consts::PI, std::f32::consts::PI),
    ];
    for (c, a0, a1) in corners {
        for i in 0..=6 {
            let a = a0 + (a1 - a0) * i as f32 / 6.0;
            outline.push(add(Pos2::new(c.x + a.cos() * r, c.y + a.sin() * r)));
        }
    }
    for w in outline.windows(2) {
        mesh.add_triangle(center, w[0], w[1]);
    }
    if let (Some(first), Some(last)) = (outline.first(), outline.last()) {
        mesh.add_triangle(center, *last, *first);
    }
    painter.add(egui::Shape::mesh(mesh));
    painter.rect_stroke(rect, corner(radius), Stroke::new(1.0, white_a(16)), StrokeKind::Inside);
}

/// `#empty-home .home-next-cover` / `.home-discovery-cover`:
/// `linear-gradient(135deg, rgba(accent,.30..38), rgba(36,66,255,.24..30),
/// rgba(8,10,14,.86))` (`index.css:17745`, `17997`).
fn cover_blue(painter: &egui::Painter, rect: Rect, radius: u8) {
    diagonal_gradient(
        painter,
        rect,
        radius,
        Color32::from_rgba_unmultiplied(0, 245, 212, 92),
        Color32::from_rgba_unmultiplied(36, 66, 255, 70),
        Color32::from_rgba_unmultiplied(8, 10, 14, 220),
    );
}

/// `.home-card-art:not(.has-cover)` (`index.css:2896-2929`): a mint sleeve
/// with the signature vinyl disc — conic mint→cyan→cream gradient, 1px rings
/// every 8px, a 14px dark inset ring and a diagonal sheen.
fn vinyl_art(painter: &egui::Painter, rect: Rect, radius: u8) {
    // Sleeve: `linear-gradient(135deg, mix(tone-a 78%,#14141a),
    // mix(tone-b 68%,#09090d))` — tone-a #00f5d4, tone-b is accent×58%+blue.
    diagonal_gradient(
        painter,
        rect,
        radius,
        Color32::from_rgb(22, 96, 90),
        Color32::from_rgb(14, 60, 78),
        Color32::from_rgb(8, 22, 30),
    );
    let c = rect.center();
    let disc_r = rect.width().min(rect.height()) * 0.5 - rect.width() * 0.167;
    let tone_a = [70.0, 166.0, 151.0];
    let tone_b = [127.0, 178.0, 168.0];
    let tone_c = [240.0, 244.0, 240.0];
    // conic-gradient(from 180deg, tone-a, tone-b, tone-c, tone-a)
    let wedges = 96;
    for i in 0..wedges {
        let a0 = std::f32::consts::PI
            + i as f32 / wedges as f32 * std::f32::consts::TAU;
        let a1 = a0 + std::f32::consts::TAU / wedges as f32 * 1.02;
        let t = i as f32 / wedges as f32;
        let mix3 = |a: [f32; 3], b: [f32; 3], k: f32| {
            [
                a[0] + (b[0] - a[0]) * k,
                a[1] + (b[1] - a[1]) * k,
                a[2] + (b[2] - a[2]) * k,
            ]
        };
        let col = if t < 0.34 {
            mix3(tone_a, tone_b, t / 0.34)
        } else if t < 0.67 {
            mix3(tone_b, tone_c, (t - 0.34) / 0.33)
        } else {
            mix3(tone_c, tone_a, (t - 0.67) / 0.33)
        };
        painter.add(egui::Shape::convex_polygon(
            vec![
                c,
                c + Vec2::new(a0.cos(), a0.sin()) * disc_r,
                c + Vec2::new(a1.cos(), a1.sin()) * disc_r,
            ],
            Color32::from_rgb(col[0] as u8, col[1] as u8, col[2] as u8),
            Stroke::NONE,
        ));
    }
    // `repeating-radial-gradient(circle, rgba(255,255,255,.16) 0 1px,
    // transparent 1px 8px)`.
    let mut r = 3.0;
    while r < disc_r - 2.0 {
        painter.circle_stroke(c, r, Stroke::new(1.0, white_a(41)));
        r += 8.0;
    }
    // `inset 0 0 0 14px rgba(5,5,8,.44)` — the label ring.
    let ring_w = (rect.width() * 0.13).clamp(6.0, 14.0);
    painter.circle_stroke(c, (disc_r - ring_w * 0.5).max(1.0), Stroke::new(ring_w, Color32::from_rgba_unmultiplied(5, 5, 8, 112)));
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
    // `#desktop-titlebar { height:44px; padding:0 12px 0 18px }`, window
    // controls `gap:6px`, buttons 38×30 r10, guide/update 30×30 r10
    // (`index.css:537-702`).
    let right = full.right() - 12.0;
    let h = 30.0;
    let y = top + (TITLEBAR_H - h) * 0.5;

    let close = Rect::from_min_size(Pos2::new(right - 38.0, y), Vec2::new(38.0, h));
    let max = Rect::from_min_size(Pos2::new(close.left() - 44.0, y), Vec2::new(38.0, h));
    let min = Rect::from_min_size(Pos2::new(max.left() - 44.0, y), Vec2::new(38.0, h));
    let diy = Rect::from_min_size(Pos2::new(min.left() - 84.0, y), Vec2::new(78.0, h));
    let update = Rect::from_min_size(Pos2::new(diy.left() - 36.0, y), Vec2::new(30.0, 30.0));
    let help = Rect::from_min_size(Pos2::new(update.left() - 36.0, y), Vec2::new(30.0, 30.0));
    // RustRadio's own settings entry (MR has no such page).
    let gear = Rect::from_min_size(Pos2::new(help.left() - 36.0, y), Vec2::new(30.0, 30.0));
    s.hot_rects.push(Rect::from_min_max(
        Pos2::new(gear.left() - 4.0, top),
        Pos2::new(full.right(), top + TITLEBAR_H),
    ));

    // Drag region: everything left of the buttons.
    let drag = Rect::from_min_max(Pos2::new(full.left(), top), Pos2::new(gear.left() - 8.0, top + TITLEBAR_H));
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
            // Leaving DIY drops back to the album-cover visualizer (preset 0,
            // the original `leaveDiyMode` restores the cover stage) and closes
            // the console.
            s.fx_open = false;
            s.selected_preset = 0;
        }
        s.toast(if s.diy { "DIY 玩家模式已开启" } else { "已切回简约模式" });
    }

    let upd_resp = interact(ui, update, "update", Sense::click());
    let upd_h = hover_amount(ui, &upd_resp);
    let has_update = s.update_available.is_some();
    // Breathing clock for the "update available" halo / in-flight check.
    let pulse = (0.5 + 0.5 * (s.now as f32 * 2.4).sin()).clamp(0.0, 1.0);
    // `#update-entry` / `#visual-guide-btn`: 30×30 r10, `rgba(4,8,10,.42)`,
    // border `.08`; hover pink `rgba(255,83,103,.10)` + `-1px`
    // (`index.css:678-702`).
    let upd_bg = if upd_h > 0.005 {
        Color32::from_rgba_unmultiplied(255, 83, 103, (26.0 * upd_h) as u8)
    } else if has_update {
        Color32::from_rgba_unmultiplied(244, 210, 138, (22.0 + 18.0 * pulse) as u8)
    } else {
        Color32::from_rgba_unmultiplied(4, 8, 10, 107)
    };
    painter.rect_filled(update.translate(Vec2::new(0.0, -1.0 * upd_h)), corner(10), upd_bg);
    painter.rect_stroke(
        update.translate(Vec2::new(0.0, -1.0 * upd_h)),
        corner(10),
        Stroke::new(
            1.0,
            if upd_h > 0.005 {
                Color32::from_rgba_unmultiplied(255, 83, 103, (82.0 * upd_h) as u8)
            } else {
                white_a(20)
            },
        ),
        StrokeKind::Inside,
    );
    if upd_h > 0.005 {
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
        // `#update-entry` → `openUpdatePanel()`: the release modal; checking
        // happens from the 系统 tab.
        s.update_modal_open = true;
        if !s.update_checked && !s.update_checking {
            s.update_check_request = true;
        }
    }

    let help_resp = interact(ui, help, "help", Sense::click());
    let help_h = hover_amount(ui, &help_resp);
    painter.rect_filled(
        help.translate(Vec2::new(0.0, -1.0 * help_h)),
        corner(10),
        if help_h > 0.005 {
            Color32::from_rgba_unmultiplied(255, 83, 103, (26.0 * help_h) as u8)
        } else {
            Color32::from_rgba_unmultiplied(4, 8, 10, 107)
        },
    );
    painter.rect_stroke(
        help.translate(Vec2::new(0.0, -1.0 * help_h)),
        corner(10),
        Stroke::new(1.0, white_a(20)),
        StrokeKind::Inside,
    );
    if help_h > 0.005 {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let help_col = white_a((110.0 + 70.0 * help_h) as u8);
    text_c(painter, help.center(), "?", 14.0, help_col);
    if help_resp.clicked() {
        s.guide_step = Some(0);
    }

    // RustRadio settings gear (left of the help entry).
    let gear_resp = interact(ui, gear, "settings-gear", Sense::click());
    let gear_h = hover_amount(ui, &gear_resp);
    painter.rect_filled(
        gear.translate(Vec2::new(0.0, -1.0 * gear_h)),
        corner(10),
        if gear_h > 0.005 {
            Color32::from_rgba_unmultiplied(0, 245, 212, (26.0 * gear_h) as u8)
        } else {
            Color32::from_rgba_unmultiplied(4, 8, 10, 107)
        },
    );
    painter.rect_stroke(
        gear.translate(Vec2::new(0.0, -1.0 * gear_h)),
        corner(10),
        Stroke::new(
            1.0,
            if s.settings_open {
                Color32::from_rgba_unmultiplied(0, 245, 212, 120)
            } else {
                white_a(20)
            },
        ),
        StrokeKind::Inside,
    );
    if gear_h > 0.005 {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let gcol = if s.settings_open {
        home_accent()
    } else {
        white_a((110.0 + 70.0 * gear_h) as u8)
    };
    let gc = gear.center();
    painter.circle_stroke(gc, 6.2, Stroke::new(1.5, gcol));
    painter.circle_filled(gc, 2.2, gcol);
    for k in 0..8 {
        let ang = k as f32 * std::f32::consts::TAU / 8.0;
        let dir = Vec2::new(ang.cos(), ang.sin());
        painter.line_segment([gc + dir * 6.8, gc + dir * 9.2], Stroke::new(1.6, gcol));
    }
    if gear_resp.clicked() {
        s.settings_open = !s.settings_open;
        if s.settings_open {
            s.browser_probe_request = true;
            s.browser_probe_state = 1;
        }
    }
}

// ---------------------------------------------------------------------------
// search
// ---------------------------------------------------------------------------

fn search_modes() -> [&'static str; 6] {
    ["All", "NE", "QQ", "KG", "QS", "Podcast"]
}

/// `#search-stack` width for the current mode: DIY `min(520px, 58vw)`, simple
/// mode `min(620px, 100vw - 56px)` (`index.css:1809/2237`). The 360px variant
/// belongs to the shelf "stage" mode (`1801`), where the bar is hidden anyway.
fn search_width(full: Rect, s: &UiState) -> f32 {
    if s.diy {
        SEARCH_W_DIY.min(full.width() * 0.58)
    } else {
        SEARCH_W_SIMPLE.min(full.width() - 56.0)
    }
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
    let w = search_width(full, s);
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

    // `#upload-actions` is DIY-only (`body.simple-mode #upload-actions {
    // display:none }`, `index.css:2225`).
    if s.diy {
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
            s.upload_open = !s.upload_open;
        }
    }

    // Original simple mode hides the source tabs entirely
    // (`body.simple-mode #search-mode-tabs { display:none }`); on the empty
    // home the tabs stay hidden until a search has results
    // (`body.empty-home-active.diy-mode #search-area:not(.has-results)
    // #search-mode-tabs`, `index.css:1895`).
    let tabs_visible = s.diy && !s.immersive && (!s.home || s.search_results);
    if tabs_visible {
        let modes = search_modes();
        // `.search-mode-tabs button`: height 24, padding 0 12, 10.5px/650,
        // letter-spacing .7 (`index.css:1870`); the container is a 3px padded
        // pill (`1856`).
        let pad = 12.0;
        let font = FontId::proportional(10.5);
        let widths: Vec<f32> = modes
            .iter()
            .map(|m| {
                (painter.layout_no_wrap(m.to_string(), font.clone(), ink()).size().x + pad * 2.0)
                    .max(30.0)
            })
            .collect();
        let gap = 4.0;
        let inner: f32 = widths.iter().sum::<f32>() + gap * (modes.len() - 1) as f32;
        let track = Rect::from_min_size(
            Pos2::new(rect.center().x - inner * 0.5 - 3.0, rect.bottom() + 8.0),
            Vec2::new(inner + 6.0, 30.0),
        );
        s.hot_rects.push(track);
        painter.rect_filled(track, corner(15), Color32::from_rgba_unmultiplied(255, 255, 255, (0.045 * 255.0 * mix) as u8));
        painter.rect_stroke(
            track,
            corner(15),
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, (0.12 * 255.0 * mix) as u8)),
            StrokeKind::Inside,
        );
        let mut x = track.left() + 3.0;
        for (i, mode) in modes.iter().enumerate() {
            let r = Rect::from_min_size(Pos2::new(x, track.top() + 3.0), Vec2::new(widths[i], 24.0));
            x += widths[i] + gap;
            let active = s.search_mode == i;
            let resp = interact(ui, r, &format!("search-mode-{i}"), Sense::click());
            let h = hover_amount(ui, &resp);
            if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if active {
                painter.rect_filled(r, corner(12), Color32::from_rgba_unmultiplied(0, 245, 212, (0.11 * 255.0) as u8));
                painter.rect_stroke(
                    r,
                    corner(12),
                    Stroke::new(1.0, Color32::from_rgba_unmultiplied(0, 245, 212, (0.22 * 255.0) as u8)),
                    StrokeKind::Inside,
                );
            } else if h > 0.005 {
                painter.rect_filled(r, corner(12), white_a((10.0 * h) as u8));
            }
            let col = if active {
                Color32::from_rgb(234, 255, 251)
            } else {
                lerp_color(Color32::from_rgba_unmultiplied(255, 255, 255, 107), white_a(199), h)
            };
            text_c(painter, r.center(), mode, 10.5, col);
            if resp.clicked() {
                s.search_mode = i;
            }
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

    // `#upload-panel` sits above the results sheet (z-index 8) and closes on
    // any outside click (`toggleUploadPanel`).
    if s.upload_open {
        draw_upload_panel(ui, painter, s, rect, full, mix);
    }
}

/// `#upload-panel`: 232px, padding 9, radius 14, a 10px diamond notch pointing
/// at the upload button, three `.upload-choice` rows (min-height 42, radius
/// 10, icon 18 + strong 12px + small 10px) (`index.css:3585-3680`).
fn draw_upload_panel(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    s: &mut UiState,
    search: Rect,
    full: Rect,
    mix: f32,
) {
    let anim = ui.ctx().animate_bool_with_time_and_easing(
        egui::Id::new(("mineradio", "upload-panel-anim")),
        true,
        0.18,
        anim::ease_out_cubic,
    );
    // `.upload-panel { right: 0; top: 56px }` relative to `#upload-actions`:
    // right-aligned with the upload button (`index.css:3585`).
    let w = 232.0f32.min(search.width() + SEARCH_H + 12.0);
    let h = 9.0 * 2.0 + 42.0 * 3.0 + 7.0 * 2.0;
    let right_edge = search.right() + SEARCH_H + 12.0;
    let rect = Rect::from_min_size(
        Pos2::new(right_edge - w, search.bottom() + 56.0 - 8.0 * (1.0 - anim)),
        Vec2::new(w, h),
    );
    s.hot_rects.push(rect);
    let p = &painter_alpha(painter, anim * mix);
    if outside_click(ui, full, rect, "upload-panel") {
        s.upload_open = false;
    }
    // Notch.
    let notch = Rect::from_center_size(
        Pos2::new(rect.right() - 27.0, rect.top()),
        Vec2::splat(10.0),
    );
    let notch_pts = vec![
        notch.center_top(),
        Pos2::new(notch.right(), notch.center().y),
        notch.center_bottom(),
        Pos2::new(notch.left(), notch.center().y),
    ];
    painter.add(egui::Shape::convex_polygon(
        notch_pts,
        Color32::from_rgba_unmultiplied(20, 22, 27, 240),
        Stroke::new(1.0, white_a(26)),
    ));
    // Panel surface: 150° gradient over blur(26px) saturate(1.12).
    glass(
        s,
        rect,
        14.0,
        [0.055, 0.06, 0.07, 0.90],
        1.12,
        1.0,
        0.5,
        26.0,
        anim * mix,
    );
    p.rect_filled(rect, corner(14), Color32::from_rgba_unmultiplied(14, 16, 20, 226));
    p.rect_stroke(rect, corner(14), Stroke::new(1.0, white_a(26)), StrokeKind::Inside);

    let rows = [
        ("封面图片", "给当前歌曲换封面"),
        ("单曲文件", "导入并立即播放"),
        ("多曲文件夹", "批量导入到队列"),
    ];
    let mut y = rect.top() + 9.0;
    for (i, (title, sub)) in rows.iter().enumerate() {
        let r = Rect::from_min_size(Pos2::new(rect.left() + 9.0, y), Vec2::new(w - 18.0, 42.0));
        y += 42.0 + 7.0;
        let resp = interact(ui, r, &format!("upload-choice-{i}"), Sense::click());
        let h = hover_amount(ui, &resp);
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let r = r.translate(Vec2::new(0.0, -1.0 * h));
        p.rect_filled(
            r,
            corner(10),
            lerp_color(
                Color32::from_rgba_unmultiplied(255, 255, 255, 10),
                Color32::from_rgba_unmultiplied(0, 245, 212, 26),
                h,
            ),
        );
        p.rect_stroke(
            r,
            corner(10),
            Stroke::new(1.0, lerp_color(white_a(19), Color32::from_rgba_unmultiplied(0, 245, 212, 87), h)),
            StrokeKind::Inside,
        );
        // Row icon (18px), drawn with simple strokes per row.
        let ic = Pos2::new(r.left() + 19.0, r.center().y);
        let col = lerp_color(Color32::from_rgba_unmultiplied(255, 255, 255, 209), Color32::WHITE, h);
        match i {
            0 => {
                p.rect_stroke(
                    Rect::from_center_size(ic, Vec2::new(13.0, 11.0)),
                    corner(2),
                    Stroke::new(1.3, col),
                    StrokeKind::Inside,
                );
                p.circle_filled(ic + Vec2::new(-3.0, -2.5), 1.1, col);
                p.line_segment([ic + Vec2::new(-5.0, 4.5), ic + Vec2::new(4.5, -2.5)], Stroke::new(1.3, col));
            }
            1 => {
                p.line_segment([ic + Vec2::new(-2.0, 5.0), ic + Vec2::new(-2.0, -4.0)], Stroke::new(1.3, col));
                p.line_segment([ic + Vec2::new(-2.0, -4.0), ic + Vec2::new(5.0, -5.5)], Stroke::new(1.3, col));
                p.circle_stroke(ic + Vec2::new(-4.5, 5.0), 2.4, Stroke::new(1.3, col));
                p.circle_stroke(ic + Vec2::new(2.5, 3.5), 2.4, Stroke::new(1.3, col));
            }
            _ => {
                p.rect_stroke(
                    Rect::from_center_size(ic + Vec2::new(0.0, 1.0), Vec2::new(14.0, 10.0)),
                    corner(2),
                    Stroke::new(1.3, col),
                    StrokeKind::Inside,
                );
                p.line_segment([ic + Vec2::new(-3.0, 1.0), ic + Vec2::new(3.0, 1.0)], Stroke::new(1.3, col));
            }
        }
        text_l(
            p,
            Pos2::new(r.left() + 36.0, r.top() + 8.0),
            *title,
            12.0,
            col,
        );
        text_l(
            p,
            Pos2::new(r.left() + 36.0, r.top() + 24.0),
            *sub,
            10.0,
            Color32::from_rgba_unmultiplied(255, 255, 255, 112),
        );
        if resp.clicked() {
            s.upload_open = false;
            s.upload_choice_request = Some(i);
        }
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
    // `.search-history { padding: 10px }` inside `#search-results
    // .search-history-surface` (18 radius, 34 blur, gradient)
    // (`index.css:16196-16210`).
    let rect = Rect::from_min_size(
        Pos2::new(search.left(), search.bottom() + 8.0),
        Vec2::new(search.width(), 40.0 + rows as f32 * 35.0),
    );
    glass(
        s,
        rect,
        18.0,
        [0.055, 0.060, 0.075, 0.60],
        1.34,
        1.08,
        0.5,
        34.0,
        1.0,
    );
    painter.rect_filled(rect, corner(18), Color32::from_rgba_unmultiplied(18, 20, 26, 92));
    painter.rect_stroke(rect, corner(18), Stroke::new(1.0, white_a(31)), StrokeKind::Inside);
    // `.search-history-head`: 10.5px / ls .8 / `.42`, clear link mint `.68`.
    text_l(
        painter,
        Pos2::new(rect.left() + 12.0, rect.top() + 20.0),
        "搜索历史",
        10.5,
        white_a(107),
    );
    let clear = Rect::from_min_size(
        Pos2::new(rect.right() - 50.0, rect.top() + 10.0),
        Vec2::new(40.0, 20.0),
    );
    let resp = interact(ui, clear, "search-history-clear", Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    text_c(painter, clear.center(), "清空", 10.0, lerp_color(muted(), ink(), hover_amount(ui, &resp)));
    if resp.clicked() {
        s.search_history.clear();
    }
    // `.search-history-list { gap: 7px }`; `.search-history-chip` height 28,
    // padding `0 11`, radius 999, border `.08`, bg `.04`, 11.5px / `.66`;
    // hover mint `.10` / border `.30` / `-1px` (`index.css:1957-1990`).
    let chip_w = (rect.width() - 24.0 - 3.0 * 7.0) / per_row as f32;
    for (i, q) in items.iter().enumerate() {
        let col = i % per_row;
        let row = i / per_row;
        let chip = Rect::from_min_size(
            Pos2::new(
                rect.left() + 12.0 + col as f32 * (chip_w + 7.0),
                rect.top() + 34.0 + row as f32 * 35.0,
            ),
            Vec2::new(chip_w, 28.0),
        );
        let cresp = interact(ui, chip, &format!("search-history-{i}"), Sense::click());
        let h = hover_amount(ui, &cresp);
        painter.rect_filled(
            chip,
            corner(14),
            lerp_color(white_a(10), Color32::from_rgba_unmultiplied(0, 245, 212, 26), h),
        );
        painter.rect_stroke(
            chip,
            corner(14),
            Stroke::new(1.0, lerp_color(white_a(20), Color32::from_rgba_unmultiplied(0, 245, 212, 77), h)),
            StrokeKind::Inside,
        );
        text_c(
            painter,
            chip.center(),
            truncate(q, chip_w - 14.0, 11.5),
            11.5,
            lerp_color(white_a(168), Color32::WHITE, h),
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
            Pos2::new(search.left(), search.bottom() + 8.0),
            Vec2::new(search.width(), 58.0),
        )
        .translate(Vec2::new(0.0, 6.0 * (1.0 - anim_mix)));
        panel(painter, rect, 14, Color32::from_rgba_unmultiplied(12, 12, 18, 140));
        text_c(painter, rect.center(), "正在搜索…", 12.0, muted());
        return;
    }
    let q = s.search.trim().to_string();
    // Real provider results only: the demo queue is never presented as search
    // results (that made every query look like a fake preset list).
    let matches: Vec<usize> = (0..s.search_tracks.len()).collect();
    // `#search-results { margin-top: 8px; max-height: 360px; overflow-y:auto }`
    // (`index.css:1899`); simple mode raises the cap to
    // `min(420px, 100vh - 210px)` (`2269`).
    let max_h = if s.diy {
        SEARCH_RESULTS_MAX_H
    } else {
        SEARCH_RESULTS_MAX_H_SIMPLE
    };
    let content_h = matches.len().max(1) as f32 * SEARCH_ROW_H;
    let rect = Rect::from_min_size(
        Pos2::new(search.left(), search.bottom() + 8.0),
        Vec2::new(search.width(), content_h.min(max_h)),
    )
    .translate(Vec2::new(0.0, 6.0 * (1.0 - anim_mix)));
    // `#search-results`: `rgba(12,12,18,.55)` over `blur(40px) saturate(1.4)`,
    // radius 14, hairline white border (`index.css:1899-1916`). The glass can
    // only refract the 3D stage, so when the home dashboard (egui-drawn) sits
    // behind the sheet the sheet falls back to its own near-opaque fill
    // instead of showing an unrelated refraction.
    // The dashboard is egui-drawn (no backdrop to refract): any frame that
    // still has it behind must use the opaque fallback, not only mid-state.
    let over_dashboard = s.home || s.home_mix.value() > 0.05;
    if !over_dashboard {
        glass(
            s,
            rect,
            14.0,
            [0.047, 0.047, 0.07, 0.55 * anim_mix],
            1.4,
            1.0,
            0.5 * anim_mix,
            40.0,
            anim_mix,
        );
    }
    painter.rect_filled(
        rect,
        corner(14),
        Color32::from_rgba_unmultiplied(
            12,
            12,
            18,
            // Without a real backdrop blur the sheet must read opaque over
            // the dashboard (the original blurs 40px behind .55 alpha).
            if over_dashboard { (0.965 * 255.0 * anim_mix) as u8 } else { 60 },
        ),
    );
    painter.rect_stroke(
        rect,
        corner(14),
        Stroke::new(1.0, white_a((15.0 * anim_mix) as u8)),
        StrokeKind::Inside,
    );
    if matches.is_empty() {
        let hint = if s.search_done {
            "没有找到相关歌曲"
        } else if q.is_empty() {
            "输入歌曲名或歌手，按回车搜索"
        } else {
            "按回车搜索"
        };
        // `.search-empty { padding:16px; 12px; rgba(255,255,255,.42) }`.
        text_c(painter, rect.center(), hint, 12.0, Color32::from_rgba_unmultiplied(255, 255, 255, 107));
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
    let visible = (rect.height() / SEARCH_ROW_H).floor().max(1.0);
    let max_scroll = (total as f32 - visible).max(0.0);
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
    let rows = visible.ceil() as usize + 1;
    let painter = &painter.with_clip_rect(rect.intersect(painter.clip_rect()));
    let mut y = rect.top() - frac * SEARCH_ROW_H;
    for idx in matches.into_iter().skip(start).take(rows) {
        let row = Rect::from_min_size(
            Pos2::new(rect.left(), y),
            Vec2::new(rect.width(), SEARCH_ROW_H),
        );
        if row.bottom() <= rect.top() + 0.5 || row.top() >= rect.bottom() - 0.5 {
            y += SEARCH_ROW_H;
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
        let rh = hover_amount(ui, &resp);
        // `.search-result { background: rgba(255,255,255,.026); border-bottom:
        // 1px solid rgba(255,255,255,.055) }`, hover `rgba(accent,.075)`
        // (`index.css:16183-16191`).
        painter.rect_filled(row, corner(0), white_a((7.0 + 12.0 * rh) as u8));
        if idx + 1 < total {
            painter.line_segment(
                [row.left_bottom(), row.right_bottom()],
                Stroke::new(1.0, white_a(14)),
            );
        }
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let track = s.search_tracks[idx].clone();
        // `.search-result { padding:10px 16px; gap:12px }` around a 40px
        // radius-6 cover (`index.css:1992-2016`).
        let art = Rect::from_min_size(
            Pos2::new(row.left() + 16.0, row.center().y - 20.0),
            Vec2::splat(40.0),
        );
        track_art(ui, painter, s, art, &track, 6);
        text_l(
            painter,
            Pos2::new(art.right() + 12.0, row.center().y - 13.0),
            truncate(&track.title, row.width() - 190.0, 13.0),
            13.0,
            Color32::from_rgba_unmultiplied(255, 255, 255, 235),
        );
        text_l(
            painter,
            Pos2::new(art.right() + 12.0, row.center().y + 3.0),
            truncate(&track.artist, row.width() - 190.0, 11.0),
            11.0,
            Color32::from_rgba_unmultiplied(255, 255, 255, 89),
        );
        text_r(
            painter,
            Pos2::new(row.right() - 16.0, row.center().y),
            track.source,
            10.0,
            source_color(track.source),
        );
        if resp.clicked() {
            s.search_results = false;
            s.play_request = Some(idx);
        }
        y += SEARCH_ROW_H;
    }
}

// ---------------------------------------------------------------------------
// top-right account cluster
// ---------------------------------------------------------------------------

fn draw_top_right(ui: &mut egui::Ui, painter: &egui::Painter, s: &mut UiState, full: Rect) {
    if s.immersive {
        return;
    }
    // `body.user-capsule-auto-hide #top-right { right:-96px; opacity:0 }`,
    // peeking back at `right:18px` when the pointer nears the edge
    // (`index.css:3809-3835`).
    let pointer = ui.input(|i| i.pointer.hover_pos());
    let near_edge = pointer
        .map(|p| p.x > full.right() - 150.0 && p.y < full.top() + 140.0)
        .unwrap_or(false);
    let cluster_show = if s.capsule_auto_hide && !near_edge { 0.0 } else { 1.0 };
    let cluster_anim = ui.ctx().animate_bool_with_time_and_easing(
        egui::Id::new(("mineradio", "capsule-anim")),
        cluster_show > 0.5,
        0.18,
        anim::ease_out_cubic,
    );
    if cluster_anim <= 0.01 {
        return;
    }
    let painter = &painter_alpha(painter, cluster_anim);
    let slide = (1.0 - cluster_anim) * 96.0;
    // `body.desktop-shell #top-right { top:58px; right:24px }` (`index.css:729`);
    // `#user-btn` min-width 58, height 44, radius 24, padding `0 16px`, gap 8,
    // 12px (`3775`); `#home-btn` is a 44px circle with a mint border that
    // turns pink while the home dashboard is active (`3853-3868`).
    let top = full.top() + 58.0;
    let right = full.right() - 24.0 + slide;
    let user_h_px = 44.0;
    let user = Rect::from_min_size(
        Pos2::new(right - 128.0, top),
        Vec2::new(128.0, user_h_px),
    );
    let home = Rect::from_min_size(
        Pos2::new(user.left() - 54.0, top),
        Vec2::new(44.0, user_h_px),
    );
    s.hot_rects.push(user);
    s.hot_rects.push(home);

    let home_resp = interact(ui, home, "go-home", Sense::click());
    let home_h = hover_amount(ui, &home_resp);
    let home_active = s.home;
    painter.circle_filled(home.center(), 22.0, Color32::from_rgba_unmultiplied(8, 10, 13, 180));
    painter.circle_stroke(
        home.center(),
        22.0,
        Stroke::new(
            1.0,
            if home_active {
                Color32::from_rgba_unmultiplied(255, 83, 103, 92)
            } else {
                Color32::from_rgba_unmultiplied(0, 245, 212, 77)
            },
        ),
    );
    if home_active {
        painter.circle_filled(home.center(), 22.0, Color32::from_rgba_unmultiplied(255, 83, 103, 28));
    } else if home_h > 0.005 {
        painter.circle_filled(home.center(), 22.0, Color32::from_rgba_unmultiplied(0, 245, 212, (19.0 * home_h) as u8));
    }
    if home_resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let c = home.center();
    painter.line_segment([c + Vec2::new(-8.0, -1.0), c + Vec2::new(0.0, -9.0)], Stroke::new(1.3, white_a(170)));
    painter.line_segment([c + Vec2::new(0.0, -9.0), c + Vec2::new(8.0, -1.0)], Stroke::new(1.3, white_a(170)));
    painter.line_segment([c + Vec2::new(-5.5, 0.0), c + Vec2::new(-5.5, 8.0)], Stroke::new(1.3, white_a(170)));
    painter.line_segment([c + Vec2::new(5.5, 0.0), c + Vec2::new(5.5, 8.0)], Stroke::new(1.3, white_a(170)));
    painter.line_segment([c + Vec2::new(-5.5, 8.0), c + Vec2::new(5.5, 8.0)], Stroke::new(1.3, white_a(170)));
    if home_resp.clicked() {
        // Toggle: home icon shows the dashboard, a second click returns to
        // the player stage (playback keeps running).
        s.home = !s.home;
    }

    // `#user-btn.login-eye-avatar`: signed-out is a 48px circle showing the
    // compact ink-blob eyes (`index.html:319-324`, `index.css:4297-4315`).
    let signed_in = s.account_nickname.is_some() || s.login_ok;
    if !signed_in {
        let eye = Rect::from_center_size(Pos2::new(right - 24.0, top + 22.0), Vec2::splat(48.0));
        s.hot_rects.push(eye);
        let resp = interact(ui, eye, "user", Sense::click());
        let h = hover_amount(ui, &resp);
        painter.circle_filled(eye.center(), 24.0, Color32::from_rgba_unmultiplied(255, 255, 255, (7.0 + 10.0 * h) as u8));
        painter.circle_stroke(
            eye.center(),
            24.0,
            Stroke::new(1.0, white_a((36.0 + 36.0 * h) as u8)),
        );
        // `.login-easter-eyes.compact`: 31×24, two blobs (11×17 / 8×12).
        let big = Rect::from_center_size(eye.center() + Vec2::new(-5.5, 0.0), Vec2::new(11.0, 17.0));
        let small = Rect::from_center_size(eye.center() + Vec2::new(6.5, 1.0), Vec2::new(8.0, 12.0));
        for (r, rot) in [(big, -7.0f32), (small, 8.0)] {
            let steps = 24;
            let mut pts = Vec::new();
            for k in 0..steps {
                let a = k as f32 / steps as f32 * std::f32::consts::TAU;
                let local = Vec2::new(a.cos() * r.width() * 0.5, a.sin() * r.height() * 0.5);
                let (sn, cs) = rot.to_radians().sin_cos();
                pts.push(r.center() + Vec2::new(local.x * cs - local.y * sn, local.x * sn + local.y * cs));
            }
            painter.add(egui::Shape::convex_polygon(pts, white_a(235), Stroke::NONE));
        }
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if resp.clicked() {
            s.login_open = true;
            s.login_requested = true;
            s.login_status = "正在获取二维码…".to_string();
        }
        return;
    }

    let user_resp = interact(ui, user, "user", Sense::click());
    let user_h = hover_amount(ui, &user_resp);
    // `.top-account-pill::before`: `--saved-button-glass-bg` with the
    // account-pill SVG filter (a shallow 28px refraction, so it reads as a
    // soft frosted capsule rather than a lens).
    glass(
        s,
        user,
        24.0,
        [0.0, 0.0, 0.0, 0.10],
        1.0,
        1.06,
        0.6,
        0.0,
        1.0,
    );
    painter.rect_filled(user, corner(24), Color32::from_rgba_unmultiplied(8, 10, 13, 40));
    painter.rect_stroke(user, corner(24), Stroke::new(1.0, white_a(26)), StrokeKind::Inside);
    if user_h > 0.005 {
        painter.rect_filled(user, corner(24), white_a((12.0 * user_h) as u8));
    }
    if user_resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let av = Pos2::new(user.left() + 20.0, user.center().y);
    let av_rect = Rect::from_center_size(av, Vec2::splat(26.0));
    match &s.account_avatar {
        Some(tex) => {
            rounded_texture(painter, tex, av_rect, 13);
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
        if s.login_ok {
            // `#user-btn` → `openUserModal()`: account info, not the login
            // graph (`08-account/04-user-modal-logout.js`).
            s.user_modal_open = true;
            s.account_refresh_request = true;
        } else {
            s.login_open = true;
            s.login_requested = true;
            s.login_status = "正在获取二维码…".to_string();
        }
    }
}

/// `#user-modal` (`index.html:1617`): `.modal.dual-user-modal` (470px),
/// provider chip, 72px avatar, name + VIP line, five platform tabs, four
/// 补登 buttons, hint line, then 关闭 / 退出当前平台
/// (`index.css:7670`, `04-user-modal-logout.js`).
fn draw_user_modal(ui: &mut egui::Ui, painter: &egui::Painter, s: &mut UiState, full: Rect) {
    let anim = ui.ctx().animate_bool_with_time_and_easing(
        egui::Id::new(("mineradio", "user-modal-anim")),
        s.user_modal_open,
        0.34,
        anim::ease_out_cubic,
    );
    if anim <= 0.01 {
        return;
    }
    painter.rect_filled(full, corner(0), black_a((199.0 * anim) as u8));
    for i in 0..6 {
        let t = i as f32 / 5.0;
        painter.circle_filled(
            Pos2::new(full.center().x, full.center().y - full.height() * 0.02),
            full.height() * 0.34 * (1.0 - t),
            Color32::from_rgba_unmultiplied(244, 210, 138, (5.0 * (1.0 - t) * anim) as u8),
        );
    }
    // `.dual-user-modal`: 470px wide, content-height card (`index.css:7670`).
    let w = 470.0f32.min(full.width() - 44.0);
    let h = 470.0f32.min(full.height() - 44.0);
    let rect = Rect::from_center_size(
        full.center() + Vec2::new(0.0, 18.0 * (1.0 - anim)),
        Vec2::new(w, h) * (0.97 + 0.03 * anim),
    );
    s.hot_rects.push(rect);
    if outside_click(ui, full, rect, "user-modal") {
        s.user_modal_open = false;
    }
    let p = &painter_alpha(painter, anim);
    // `.modal`: `180deg rgba(24,23,26,.96) → rgba(12,11,12,.92)`, champagne
    // border `.16`, radius 18, padding 32 (`index.css:7642`).
    p.rect_filled(rect, corner(18), Color32::from_rgba_unmultiplied(18, 17, 19, 247));
    p.rect_stroke(rect, corner(18), Stroke::new(1.0, Color32::from_rgba_unmultiplied(244, 210, 138, 41)), StrokeKind::Inside);
    text_c(p, Pos2::new(rect.center().x, rect.top() + 34.0), "账号信息", 18.0, Color32::from_rgba_unmultiplied(255, 255, 255, 242));

    let providers = [
        ("netease", "网易云音乐", Color32::from_rgb(236, 65, 65)),
        ("qq", "QQ 音乐", Color32::from_rgb(49, 194, 124)),
        ("kugou", "酷狗音乐", Color32::from_rgb(43, 145, 255)),
        ("qishui", "汽水音乐", Color32::from_rgb(255, 122, 90)),
    ];
    let pi = s.user_modal_provider.min(3);
    let (_, pname, pcol) = providers[pi];
    // `.account-provider-chip`: pill with the provider dot + name.
    let chip = Rect::from_center_size(Pos2::new(rect.center().x, rect.top() + 62.0), Vec2::new(118.0, 24.0));
    p.rect_filled(chip, corner(12), Color32::from_rgba_unmultiplied(pcol.r(), pcol.g(), pcol.b(), 26));
    p.circle_filled(Pos2::new(chip.left() + 12.0, chip.center().y), 3.5, pcol);
    text_c(p, chip.center() + Vec2::new(5.0, 0.0), pname, 10.5, Color32::from_rgba_unmultiplied(255, 255, 255, 209));
    // 72px avatar.
    let av = Rect::from_center_size(Pos2::new(rect.center().x, rect.top() + 120.0), Vec2::splat(72.0));
    match &s.account_avatar {
        Some(tex) => rounded_texture(p, tex, av, 36),
        None => {
            p.circle_filled(av.center(), 36.0, Color32::from_rgba_unmultiplied(255, 255, 255, 26));
            p.circle_filled(av.center() + Vec2::new(-9.0, -11.0), 14.0, white_a(170));
            p.circle_filled(av.center() + Vec2::new(6.0, 14.0), 20.0, white_a(120));
        }
    }
    let nick = s.account_nickname.clone().unwrap_or_else(|| "Mineradio 用户".to_string());
    text_c(p, Pos2::new(rect.center().x, rect.top() + 174.0), nick, 15.0, ink());
    let vip = if s.account_vip { "SVIP 会员 · 已连接" } else { "未开通会员" };
    text_c(p, Pos2::new(rect.center().x, rect.top() + 196.0), vip, 11.0, white_a(128));
    // `.user-platform-tabs`: five pills.
    let tabs = ["网易云", "QQ 音乐", "酷狗音乐", "汽水音乐", "我两个都要"];
    let tab_w = 78.0;
    let gap = 6.0;
    let total = tab_w * 5.0 + gap * 4.0;
    let mut tx = rect.center().x - total * 0.5;
    for (i, tab) in tabs.iter().enumerate() {
        let r = Rect::from_min_size(Pos2::new(tx, rect.top() + 214.0), Vec2::new(tab_w, 26.0));
        tx += tab_w + gap;
        let active = i < 4 && s.user_modal_provider == i;
        let resp = interact(ui, r, &format!("user-provider-{i}"), Sense::click());
        let h = hover_amount(ui, &resp);
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        p.rect_filled(
            r,
            corner(13),
            if active {
                Color32::from_rgba_unmultiplied(0, 245, 212, 26)
            } else {
                lerp_color(white_a(8), white_a(16), h)
            },
        );
        p.rect_stroke(
            r,
            corner(13),
            Stroke::new(
                1.0,
                if active {
                    Color32::from_rgba_unmultiplied(0, 245, 212, 87)
                } else {
                    white_a(26)
                },
            ),
            StrokeKind::Inside,
        );
        text_c(p, r.center(), tab, 10.5, if active { Color32::WHITE } else { white_a(166) });
        if resp.clicked() && i < 4 {
            s.user_modal_provider = i;
        }
    }
    // 补登 buttons: the ones without a session, laid out 2×2.
    let add_labels = ["补登网易云", "补登 QQ 音乐", "补登酷狗音乐", "登录汽水音乐"];
    for (i, label) in add_labels.iter().enumerate() {
        let col = i % 2;
        let row = i / 2;
        let r = Rect::from_min_size(
            Pos2::new(rect.center().x - 172.0 + col as f32 * 176.0, rect.top() + 256.0 + row as f32 * 40.0),
            Vec2::new(168.0, 32.0),
        );
        let connected = s.login_connected_providers[i.min(3)];
        let resp = interact_enabled(ui, r, &format!("user-add-{i}"), Sense::click(), !connected);
        let h = hover_amount(ui, &resp);
        if resp.hovered() && !connected {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        p.rect_filled(r, corner(8), white_a((13.0 + if connected { 0.0 } else { 18.0 * h }) as u8));
        p.rect_stroke(r, corner(8), Stroke::new(1.0, white_a(38)), StrokeKind::Inside);
        let label = if connected { "已连接" } else { *label };
        text_c(p, r.center(), label, 12.0, if connected { white_a(110) } else { ink() });
        if resp.clicked() {
            s.user_modal_open = false;
            s.login_open = true;
            s.login_provider = i.min(3);
            s.login_requested = true;
        }
    }
    text_l(
        p,
        Pos2::new(rect.left() + 32.0, rect.top() + 348.0),
        "QQ 音乐真实登录暂未接入，当前先预览双平台账号交互。",
        10.5,
        white_a(110),
    );
    // `.btn-row`: 关闭 + 退出当前平台 (primary).
    let close = Rect::from_min_size(Pos2::new(rect.center().x - 104.0, rect.bottom() - 46.0), Vec2::new(96.0, 32.0));
    let logout = Rect::from_min_size(Pos2::new(rect.center().x + 8.0, rect.bottom() - 46.0), Vec2::new(96.0, 32.0));
    let cresp = interact(ui, close, "user-close", Sense::click());
    let ch = hover_amount(ui, &cresp);
    p.rect_filled(close, corner(8), white_a((13.0 + 18.0 * ch) as u8));
    p.rect_stroke(close, corner(8), Stroke::new(1.0, white_a(38)), StrokeKind::Inside);
    text_c(p, close.center(), "关闭", 12.5, ink());
    if cresp.clicked() {
        s.user_modal_open = false;
    }
    let lresp = interact(ui, logout, "user-logout", Sense::click());
    let lh = hover_amount(ui, &lresp);
    p.rect_filled(
        logout,
        corner(8),
        lerp_color(Color32::from_rgba_unmultiplied(0, 245, 212, 31), Color32::from_rgba_unmultiplied(0, 245, 212, 51), lh),
    );
    p.rect_stroke(logout, corner(8), Stroke::new(1.0, Color32::from_rgba_unmultiplied(0, 245, 212, 97)), StrokeKind::Inside);
    text_c(p, logout.center(), "退出当前平台", 12.5, Color32::from_rgb(234, 255, 251));
    if lresp.clicked() {
        // Double-confirm within 5 s (original `confirmLogout`).
        match s.logout_armed_at {
            Some(at) if s.now - at <= 5.0 => {
                s.logout_request = true;
                s.logout_armed_at = None;
                s.user_modal_open = false;
            }
            _ => {
                s.logout_armed_at = Some(s.now);
                s.toast("再次点击「退出当前平台」确认退出");
            }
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
    // `#empty-home { top:158px; bottom:58px; width:min(1240px,100vw-72px) }`
    // (`index.css:2314`); `body.desktop-shell` uses `132/46` (`3866`) and an
    // active empty home with the controls visible grows its bottom to 126px
    // (`18189`).
    let (top_off, bot_off) = (132.0, 126.0);
    let cw = (full.width() - 72.0).min(1240.0);
    let top = full.top() + top_off;
    let bottom = full.bottom() - bot_off;
    let container = Rect::from_min_size(
        Pos2::new(full.center().x - cw * 0.5, top),
        Vec2::new(cw, (bottom - top).max(240.0)),
    );

    // `#empty-home .empty-home-shell`: `minmax(320px,.82fr) minmax(0,1.78fr)`,
    // rows `auto minmax(0,1fr)`, gap 14 (`index.css:17398` overrides the
    // earlier .94/1.06 split).
    let gap = 14.0;
    let free = (cw - gap).max(0.0);
    let hero_w = ((free * 0.82 / 2.6).max(320.0)).min(free * 0.5);
    let right_w = free - hero_w;
    let hero = Rect::from_min_size(container.min, Vec2::new(hero_w, container.height()));
    let right_x = hero.right() + gap;
    draw_home_hero(ui, painter, s, hero, full, enabled);

    // `.home-quick-grid`: `minmax(320px,1.75fr) repeat(3,minmax(145px,1fr))`,
    // gap 13; featured min-height 176, quick cards 158
    // (`index.css:17539-17572`).
    let qgap = 13.0;
    let q_free = right_w - qgap * 3.0;
    let featured_w = (q_free * 1.75 / 4.75).max(320.0).min(q_free);
    let quick_w = (q_free - featured_w) / 3.0;
    let quick_h = 176.0f32.min(container.height() * 0.28).max(120.0);

    let labels = ["CONTINUE", "LIBRARY", "DAILY MIX", "RECENT"];
    let titles = ["继续播放", "音乐库", "每日推荐", "最近播放"];
    let subs = [
        "从当前队列或最近播放继续",
        "歌单、本地音乐和已登录平台",
        "使用当前 Mineradio 推荐数据",
        "播放过的歌曲会出现在这里",
    ];
    let hues = [0.46, 0.62, 0.74, 0.90];
    let mut x = right_x;
    for i in 0..4 {
        let w = if i == 0 { featured_w } else { quick_w };
        let r = Rect::from_min_size(Pos2::new(x, container.top()), Vec2::new(w, quick_h));
        x += w + qgap;
        let resp = interact_enabled(ui, r, &format!("home-card-{i}"), Sense::click(), enabled);
        let hover = hover_anim(ui, &resp, HOVER_CARD_S);
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        // `home-card-float`: 7.4 s cycle, -2px, delays -1.4/-2.6/-3.8 s; the
        // float freezes while hovered (`index.css:2832`).
        // `home-card-float`: 7.4 s ease-in-out, 0 → -2px → 0, delays
        // -1.4/-2.6/-3.8 s on cards 2-4 (`index.css:2809-2831`).
        let float = if hover > 0.05 {
            0.0
        } else {
            let delay = match i {
                1 => 1.4,
                2 => 2.6,
                3 => 3.8,
                _ => 0.0,
            };
            let phase = (s.now as f32 + delay) * (std::f32::consts::TAU / 7.4);
            -(0.5 - 0.5 * phase.cos()) * 2.0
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
                    s.playlists_request = true;
                }
                _ => {
                    s.playlist_open = true;
                    s.playlist_tab = 0;
                }
            }
        }
    }

    // `.home-insight-rail`: grid row 2, padding-top 14 (`index.css:17622`).
    let rail = Rect::from_min_size(
        Pos2::new(right_x, container.top() + quick_h + gap + 14.0),
        Vec2::new(right_w, (container.bottom() - (container.top() + quick_h + gap + 14.0)).max(0.0)),
    );
    // `.home-insight-dock`: `minmax(0,1.12fr) minmax(280px,.88fr)`, gap 13,
    // min-height 132 (`index.css:17622`).
    let dgap = 13.0;
    let d_free = rail.width() - dgap;
    let listen_w = if d_free >= 280.0 + 200.0 {
        (d_free * 1.12 / 2.0).max(0.0)
    } else {
        d_free * 0.56
    };
    let next_w = d_free - listen_w;
    // Cards keep their min-heights (132/104/94); the rail scrolls when the
    // window is short instead of stretching the rows.
    let card_h = 132.0f32.min(rail.height()).max(0.0);
    let listen = Rect::from_min_size(rail.min, Vec2::new(listen_w, card_h));
    draw_listening_card(ui, painter, s, listen, enabled);
    let next = Rect::from_min_size(
        Pos2::new(rail.left() + listen_w + dgap, rail.top()),
        Vec2::new(next_w, card_h),
    );
    draw_next_card(ui, painter, s, next, enabled);

    // `.home-discovery-strip`: spans both dock columns, min-height 104
    // (`index.css:17927`).
    let strip_h = 104.0f32.min((rail.bottom() - (rail.top() + card_h + dgap)).max(0.0));
    if strip_h > 40.0 {
        let strip = Rect::from_min_size(
            Pos2::new(rail.left(), rail.top() + card_h + dgap),
            Vec2::new(rail.width(), strip_h),
        );
        draw_for_you(ui, painter, s, strip, enabled);
    }

    // Two `.home-ranking-entry` bars (min-height 94, `16px 18px`, 3-column
    // grid `1fr auto 30px`) (`index.css:17795`).
    let entries_y = rail.top() + card_h + dgap + strip_h + dgap;
    let entry_h = 94.0f32.min((rail.bottom() - entries_y).max(0.0));
    if entry_h > 60.0 {
        let half = (rail.width() - dgap) * 0.5;
        let discover = Rect::from_min_size(Pos2::new(rail.left(), entries_y), Vec2::new(half, entry_h));
        let picks = Rect::from_min_size(
            Pos2::new(rail.left() + half + dgap, entries_y),
            Vec2::new(half, entry_h),
        );
        draw_entry_card(ui, painter, s, discover, "DISCOVER · 音乐发现", "平台热歌与个人偏好", "打开平台推荐中心；没有可信推荐接口时会明确留空", 81, enabled);
        draw_entry_card(ui, painter, s, picks, "PLATFORM PICKS · 平台推荐", "推荐电台 / 歌单", "读取每日歌曲、推荐歌单与推荐 Feed，不用关键词搜索", 98, enabled);
    }
}

fn draw_home_hero(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    s: &mut UiState,
    rect: Rect,
    full: Rect,
    enabled: bool,
) {
    // `.home-hero`: gradient `rgba(33,29,34,.64) → rgba(9,10,14,.76) →
    // rgba(17,20,25,.70)` over `blur(30px) saturate(1.16)`, radius 28,
    // padding 28 (`index.css:2357`).
    let mix = s.home_mix.value();
    glass(
        s,
        rect,
        28.0,
        [0.10, 0.09, 0.10, 0.70],
        1.16,
        1.0,
        0.5,
        30.0,
        mix,
    );
    // `.daily-review-card`: `160deg rgba(26,31,41,.38) → rgba(4,6,10,.88)`
    // (`index.css:17416`) — a light slate top falling to near-black, painted
    // as 24 bands since egui has no gradient fill.
    let steps = 20;
    for i in 0..steps {
        let t0 = i as f32 / steps as f32;
        let t1 = (i + 1) as f32 / steps as f32;
        let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
        // `rgba(26,31,41,.38)` at the top to `rgba(4,6,10,.88)` at the
        // bottom — the alpha is what makes it read as a slate card.
        let col = Color32::from_rgba_unmultiplied(
            lerp(44.0, 5.0, t0) as u8,
            lerp(45.0, 7.0, t0) as u8,
            lerp(49.0, 11.0, t0) as u8,
            lerp(150.0, 224.0, t0) as u8,
        );
        painter.rect_filled(
            Rect::from_min_max(
                Pos2::new(rect.left(), rect.top() + rect.height() * t0),
                Pos2::new(rect.right(), rect.top() + rect.height() * t1 + 1.0),
            ),
            corner(0),
            col,
        );
    }
    // Two radial accents: mint `.18` top-left, blue `.17` top-right, both
    // fading to transparent by ~64% of their radius.
    for i in 0..10 {
        let t = i as f32 / 9.0;
        painter.circle_filled(
            Pos2::new(rect.left() + rect.width() * 0.20, rect.top() + rect.height() * 0.12),
            rect.width() * 0.52 * (1.0 - t),
            Color32::from_rgba_unmultiplied(0, 245, 212, (1.2 * (1.0 - t)) as u8),
        );
    }
    for i in 0..10 {
        let t = i as f32 / 9.0;
        painter.circle_filled(
            Pos2::new(rect.right() - rect.width() * 0.04, rect.top() + rect.height() * 0.04),
            rect.width() * 0.36 * (1.0 - t),
            Color32::from_rgba_unmultiplied(76, 100, 255, (1.2 * (1.0 - t)) as u8),
        );
    }
    // `.home-hero` border: `color-mix(accent 22%, rgba(255,255,255,.085))`.
    painter.rect_stroke(rect, corner(28), Stroke::new(1.0, Color32::from_rgba_unmultiplied(0, 245, 212, 40)), StrokeKind::Inside);
    // `::before`: repeating 42px vertical grid + bottom darkening
    // (`index.css:17441`).
    let mut x = rect.left();
    while x < rect.right() {
        painter.line_segment(
            [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
            Stroke::new(1.0, white_a(6)),
        );
        x += 42.0;
    }
    for i in 0..14 {
        let t = i as f32 / 13.0;
        let y = rect.bottom() - (rect.height() * 0.55) * t;
        painter.line_segment(
            [Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)],
            Stroke::new(2.0, black_a((2.0 + 3.0 * t) as u8)),
        );
    }
    // `::after`: bottom accent hairline 28px in from each side
    // (`index.css:2380`).
    painter.line_segment(
        [
            Pos2::new(rect.left() + 28.0, rect.bottom() - 22.0),
            Pos2::new(rect.right() - 28.0, rect.bottom() - 22.0),
        ],
        Stroke::new(
            1.0,
            Color32::from_rgba_unmultiplied(0, 245, 212, 132),
        ),
    );

    let (date, time, _day, quote_idx) = home_now();
    let q = s.quote.clone().unwrap_or_else(|| {
        let (content, tag) = QUOTES[(quote_idx + s.quote_index) % QUOTES.len()];
        (content.to_string(), tag.to_string())
    });
    // `.daily-review-card` is bottom-aligned: `justify-content: flex-end`,
    // padding `clamp(24px, 3vw, 40px)` — vw is the *viewport*, not the card.
    let pad = (full.width() * 0.03).clamp(24.0, 40.0);
    let wrap_w = (rect.width() - pad * 2.0).max(180.0);
    // Measure the quote first so the whole stack can be bottom-anchored.
    // Hot comments can be arbitrarily long; keep the hero at three lines so
    // the bottom-anchored stack never spills past the card.
    let quote_size = (full.width() * 0.022).clamp(21.0, 34.0);
    let quote_text = format!("“{}”", truncate(&q.0, wrap_w * 2.7, quote_size));
    let quote_galley = painter.layout(
        quote_text,
        FontId::proportional(quote_size),
        ink(),
        wrap_w,
    );
    let quote_h = quote_galley.size().y;
    let clock_size = (full.width() * 0.05).clamp(42.0, 68.0);
    let clock_h = clock_size * 1.0;
    let date_h = 11.0 + 7.0;
    let source_h = 12.0 + 12.0;
    let actions_h = 32.0;
    let stack = date_h + clock_h + 24.0 + quote_h + source_h + 24.0 + actions_h;
    let mut y = (rect.bottom() - pad - stack).max(rect.top() + pad);

    // `.daily-review-date`: 11px / 800 / ls .15em / `.62` uppercase.
    text_l(
        painter,
        Pos2::new(rect.left() + pad, y),
        date.to_uppercase(),
        11.0,
        white_a(158),
    );
    y += date_h;
    // `.daily-review-time`: `clamp(42px, 5vw, 68px)` / 760.
    painter.text(
        Pos2::new(rect.left() + pad, y),
        Align2::LEFT_TOP,
        time,
        FontId::proportional(clock_size),
        ink(),
    );
    y += clock_h + 24.0;
    // `.daily-review-quote`: `clamp(21px, 2.2vw, 34px)` / 760, line-height
    // 1.36.
    painter.galley(Pos2::new(rect.left() + pad, y), quote_galley, ink());
    y += quote_h + 12.0;
    // `.daily-review-source`: 12px / `.58`; the original prints "— Mineradio".
    text_l(
        painter,
        Pos2::new(rect.left() + pad, y),
        "— Mineradio",
        12.0,
        white_a(148),
    );
    y += source_h + 24.0;

    // `.daily-review-actions button`: h32, padding `0 12`, r999, border
    // `.15`, bg `rgba(0,0,0,.26)`, 11px/700 (`index.css:17522`).
    let mut bx = rect.left() + pad;
    let actions = [
        ("换一条", "quote-next", 0usize),
        ("选择 MP4", "hero-mp4", 1),
        ("展开播放器控制台", "hero-console", 2),
    ];
    for (label, id, idx) in actions {
        let w = painter
            .layout_no_wrap(label.to_string(), FontId::proportional(11.0), ink())
            .size()
            .x
            + 24.0;
        let r = Rect::from_min_size(Pos2::new(bx, y), Vec2::new(w, 32.0));
        bx += w + 8.0;
        let resp = interact_enabled(ui, r, id, Sense::click(), enabled);
        let h = hover_amount(ui, &resp);
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        painter.rect_filled(
            r,
            corner(16),
            lerp_color(
                Color32::from_rgba_unmultiplied(0, 0, 0, 66),
                Color32::from_rgba_unmultiplied(255, 255, 255, 31),
                h,
            ),
        );
        painter.rect_stroke(
            r,
            corner(16),
            Stroke::new(1.0, white_a(38)),
            StrokeKind::Inside,
        );
        text_c(
            painter,
            r.center(),
            label,
            11.0,
            lerp_color(white_a(199), Color32::WHITE, h),
        );
        if resp.clicked() {
            match idx {
                0 => {
                    // 换一条 must leave a live hot-comment quote behind.
                    s.quote = None;
                    s.quote_index = (s.quote_index + 1) % QUOTES.len();
                }
                1 => s.toast("背景视频将在后续版本接入"),
                _ => {
                    s.home = false;
                    s.toast("播放器控制台已展开");
                }
            }
        }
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
    let featured = variant == 0;
    // `.home-card`: 142° gradient `rgba(18,21,26,.66) → rgba(8,9,13,.76)`
    // over `blur(24px) saturate(1.12)`, radius 22, 1px accent-tinted border
    // (`index.css:2739`); the quick grid overrides padding to 20 and the art
    // to 126px (featured) / 70px (quick) (`17549-17599`).
    let mix = s.home_mix.value();
    glass(
        s,
        rect,
        22.0,
        [0.071, 0.082, 0.102, 0.70],
        1.12,
        1.0,
        0.4,
        24.0,
        mix,
    );
    let fill = lerp_color(
        Color32::from_rgba_unmultiplied(13, 15, 20, 60),
        Color32::from_rgba_unmultiplied(22, 26, 33, 80),
        hover,
    );
    painter.rect_filled(rect, corner(22), fill);
    // Tier-D tint (accent 145deg sweep) + top sheen: the home cards read as
    // liquid glass, lighter than the player bar (`index.css:15802`).
    diagonal_gradient(
        painter,
        rect,
        22,
        Color32::from_rgba_unmultiplied(0, 245, 212, 10),
        Color32::from_rgba_unmultiplied(12, 16, 22, 26),
        Color32::from_rgba_unmultiplied(3, 5, 9, 34),
    );
    painter.line_segment(
        [
            Pos2::new(rect.left() + 20.0, rect.top() + 1.0),
            Pos2::new(rect.right() - 20.0, rect.top() + 1.0),
        ],
        Stroke::new(1.0, white_a(24)),
    );
    painter.rect_stroke(
        rect,
        corner(22),
        Stroke::new(1.0, white_a((20.0 + 22.0 * hover) as u8)),
        StrokeKind::Inside,
    );
    // `::after`: a 38×70 skewed tone stripe at the right edge
    // (`index.css:2792`).
    let stripe = Rect::from_min_size(
        Pos2::new(rect.right() - 30.0, rect.top() + 8.0),
        Vec2::new(14.0, rect.height() - 16.0),
    );
    painter.add(egui::Shape::convex_polygon(
        vec![
            stripe.left_top() + Vec2::new(10.0, 0.0),
            stripe.right_top(),
            stripe.right_bottom(),
            stripe.left_bottom() + Vec2::new(10.0, 0.0),
        ],
        Color32::from_rgba_unmultiplied(0, 245, 212, (7.0 + 8.0 * hover) as u8),
        Stroke::NONE,
    ));

    let art_sz = if featured { 126.0 } else { 70.0 };
    let art_rad = if featured { 26.0 } else { 18.0 };
    let art_off = if featured { 20.0 } else { 14.0 };
    let art = Rect::from_min_size(
        Pos2::new(rect.right() - art_sz - art_off, rect.bottom() - art_sz - art_off),
        Vec2::splat(art_sz),
    );
    // `.home-card-art:not(.has-cover)::before` — the vinyl disc sleeve. A
    // queued track without a cached texture still gets the placeholder (the
    // original only swaps in art once `has-cover` is set).
    let has_art = art_track
        .as_ref()
        .map(|t| {
            t.cover_url
                .as_ref()
                .map(|u| s.covers.contains_key(u))
                .unwrap_or(false)
        })
        .unwrap_or(false);
    if has_art {
        let track = art_track.unwrap();
        track_art(ui, painter, s, art, &track, art_rad as u8);
    } else {
        if let Some(t) = &art_track {
            if let Some(url) = &t.cover_url {
                if !s.cover_requests.iter().any(|u| u == url) {
                    s.cover_requests.push(url.clone());
                }
            }
        }
        vinyl_art(painter, art, art_rad as u8);
    }
    if variant == 2 && !has_art {
        painter.circle_filled(art.center(), art.width() * 0.18, white_a(120));
    }
    let pad = 20.0;
    // `.home-card-featured .home-card-title { max-width: calc(100% - 142px) }`,
    // `.home-card-quick … calc(100% - 78px)` (`index.css:17559-17580`).
    let text_w = (rect.width() - if featured { 142.0 } else { 78.0 }).max(60.0);
    // `.home-card-label`: 9.5px, `.42` (`index.css:2775`).
    text_l(painter, Pos2::new(rect.left() + pad, rect.top() + 18.0), label, 9.5, white_a(107));
    let title_size = if featured { 24.0 } else { 18.0 };
    let title_y = if featured { 40.0 } else { 40.0 };
    painter.text(
        Pos2::new(rect.left() + pad, rect.top() + title_y),
        Align2::LEFT_TOP,
        truncate(title, text_w, title_size),
        FontId::proportional(title_size),
        ink(),
    );
    // `.home-card-sub`: featured 12.5px / quick 10.5px, 2-line clamp
    // (`index.css:17559-17586`).
    let sub_size = if featured { 12.5 } else { 10.5 };
    let sub_y = rect.top() + title_y + title_size + 12.0;
    let galley = painter.layout(
        sub.to_string(),
        FontId::proportional(sub_size),
        muted(),
        text_w,
    );
    painter.galley(Pos2::new(rect.left() + pad, sub_y), galley, muted());
    painter.rect_stroke(rect, corner(22), Stroke::new(1.0, white_a(8)), StrokeKind::Inside);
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
    // `.home-insight-card`: gradient `rgba(20,24,31,.62) → rgba(7,9,13,.72)`
    // over `blur(25px) saturate(1.18)`, radius 22, border `.105`
    // (`index.css:17630`).
    let mix = s.home_mix.value();
    glass(
        s,
        rect,
        22.0,
        [0.078, 0.094, 0.122, 0.70],
        1.18,
        1.0,
        0.4,
        25.0,
        mix,
    );
    panel(painter, rect, 22, Color32::from_rgba_unmultiplied(7, 9, 13, 60));
    painter.rect_stroke(rect, corner(22), Stroke::new(1.0, white_a(27)), StrokeKind::Inside);
    // `::before`: radial mint accent at the top-left plus a soft 112° sweep
    // (`index.css:17643`).
    for i in 0..8 {
        let t = i as f32 / 7.0;
        painter.circle_filled(
            Pos2::new(rect.left() + rect.width() * 0.04, rect.top()),
            rect.width() * 0.42 * (1.0 - t),
            Color32::from_rgba_unmultiplied(0, 245, 212, (1.2 * (1.0 - t)) as u8),
        );
    }
    // `.home-listen-card { padding: 18px 20px }`, kicker 9.5/800/ls .18em.
    let px = rect.left() + 20.0;
    let py = rect.top() + 18.0;
    text_l(
        painter,
        Pos2::new(px, py + 6.0),
        "LISTENING TODAY · 今日聆听",
        9.5,
        Color32::from_rgba_unmultiplied(0, 245, 212, 209),
    );
    text_r(
        painter,
        Pos2::new(rect.right() - 20.0, py + 6.0),
        "查看偏好",
        10.0,
        lerp_color(Color32::from_rgba_unmultiplied(255, 255, 255, 107), Color32::WHITE, hover),
    );
    let inner_w = rect.width() - 40.0;
    let col_w = (inner_w - 28.0) / 3.0;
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
    // `.home-listen-metrics`: 3 equal columns, gap 14, `margin-top:17px`; each
    // column after the first gets a 14px left pad + hairline divider
    // (`index.css:17688-17710`).
    let metrics_x = rect.left() + 20.0;
    let metrics_y = rect.top() + 47.0;
    for (i, (v, l)) in metrics.iter().enumerate() {
        let x = metrics_x + i as f32 * (col_w + 14.0);
        if i > 0 {
            painter.line_segment(
                [Pos2::new(x - 7.0, metrics_y), Pos2::new(x - 7.0, rect.bottom() - 18.0)],
                Stroke::new(1.0, white_a(22)),
            );
        }
        // `.home-listen-value`: 21px / 780, tabular numerals; the artist
        // name is set smaller so it never overruns its column.
        let v_size = if i == 2 { 14.5 } else { 21.0 };
        let v_y = if i == 2 { metrics_y + 5.0 } else { metrics_y };
        painter.text(
            Pos2::new(x, v_y),
            Align2::LEFT_TOP,
            v,
            FontId::proportional(v_size),
            if i == 2 && s.listen_today_count == 0 {
                white_a(148)
            } else {
                Color32::from_rgba_unmultiplied(255, 255, 255, 245)
            },
        );
        // `.home-listen-label`: 10px / `.43`, clear of the 21px numerals.
        text_l(painter, Pos2::new(x, metrics_y + 34.0), *l, 10.0, white_a(110));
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
    let rect = lift_scale(rect, 2.0 * hover, 1.0 + 0.006 * hover);
    let mix = s.home_mix.value();
    glass(
        s,
        rect,
        22.0,
        [0.078, 0.094, 0.122, 0.70],
        1.18,
        1.0,
        0.4,
        25.0,
        mix,
    );
    panel(painter, rect, 22, Color32::from_rgba_unmultiplied(7, 9, 13, 60));
    // `.home-next-card`: padding 16, grid `82px minmax(0,1fr) 28px`, gap 14
    // (`index.css:17727`).
    let art = Rect::from_min_size(
        Pos2::new(rect.left() + 16.0, rect.center().y - 41.0),
        Vec2::splat(82.0),
    );
    let next = if s.queue.is_empty() {
        None
    } else {
        Some(s.queue[(s.active + 1) % s.queue.len()].clone())
    };
    let copy_x = art.right() + 14.0;
    let copy_w = (rect.right() - 28.0 - 14.0 - copy_x).max(60.0);
    match &next {
        Some(t) => {
            let t = t.clone();
            track_art(ui, painter, s, art, &t, 19);
            text_l(painter, Pos2::new(copy_x, rect.center().y - 34.0), "NEXT UP · 接下来播放", 9.5, Color32::from_rgba_unmultiplied(0, 245, 212, 209));
            // `.home-next-title`: 17px / 760, margin-top 8.
            painter.text(
                Pos2::new(copy_x, rect.center().y - 18.0),
                Align2::LEFT_TOP,
                truncate(&t.title, copy_w, 17.0),
                FontId::proportional(17.0),
                Color32::from_rgba_unmultiplied(255, 255, 255, 245),
            );
            text_l(painter, Pos2::new(copy_x, rect.center().y + 10.0), truncate(&t.artist, copy_w, 10.5), 10.5, white_a(122));
        }
        None => {
            cover_blue(painter, art, 19);
            text_l(painter, Pos2::new(copy_x, rect.center().y - 34.0), "NEXT UP · 接下来播放", 9.5, Color32::from_rgba_unmultiplied(0, 245, 212, 209));
            painter.text(
                Pos2::new(copy_x, rect.center().y - 18.0),
                Align2::LEFT_TOP,
                "队列里还没有歌曲",
                FontId::proportional(17.0),
                Color32::from_rgba_unmultiplied(255, 255, 255, 245),
            );
            text_l(painter, Pos2::new(copy_x, rect.center().y + 10.0), "点击打开音乐库", 10.5, white_a(122));
        }
    }
    // `.home-next-arrow`: 28px circle, `rgba(255,255,255,.07)`, 17px glyph.
    let c = Pos2::new(rect.right() - 30.0, rect.center().y);
    painter.circle_filled(c, 14.0, white_a(18));
    text_c(painter, c, "›", 17.0, lerp_color(white_a(173), Color32::WHITE, hover));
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
    // `.home-discovery-strip`: `120deg rgba(16,20,27,.55) → rgba(7,9,13,.66)`
    // over `blur(25px) saturate(1.18)`, radius 21, padding `12px 14px`,
    // columns `minmax(160px,.48fr) minmax(0,1.52fr)` gap 14
    // (`index.css:17927`).
    let mix = s.home_mix.value();
    glass(
        s,
        rect,
        21.0,
        [0.063, 0.078, 0.106, 0.60],
        1.18,
        1.0,
        0.4,
        25.0,
        mix,
    );
    panel(painter, rect, 21, Color32::from_rgba_unmultiplied(7, 9, 13, 60));
    painter.rect_stroke(rect, corner(21), Stroke::new(1.0, white_a(23)), StrokeKind::Inside);

    let pad = 14.0;
    let gap = 14.0;
    let copy_w = ((rect.width() - pad * 2.0 - gap) * 0.48 / 2.0).max(160.0)
        .min(rect.width() - pad * 2.0 - gap - 120.0);
    let copy_x = rect.left() + pad + 4.0;
    let list_x = rect.left() + pad + copy_w + gap;
    let list_w = rect.right() - pad - list_x;

    text_l(painter, Pos2::new(copy_x, rect.top() + 18.0), "FOR YOU · 为你挑选", 9.5, Color32::from_rgba_unmultiplied(0, 245, 212, 209));
    // `.home-discovery-title`: 17px / 790, margin-top 7.
    painter.text(
        Pos2::new(copy_x, rect.top() + 33.0),
        Align2::LEFT_TOP,
        "换一首，也许正合心意",
        FontId::proportional(17.0),
        Color32::from_rgba_unmultiplied(255, 255, 255, 245),
    );
    // `.home-discovery-sub`: 10px / `.43`, line-height 1.45.
    let sub_galley = painter.layout(
        "从每日推荐、歌单与本地音乐中挑选".to_string(),
        FontId::proportional(10.0),
        white_a(110),
        copy_w,
    );
    painter.galley(Pos2::new(copy_x, rect.top() + 58.0), sub_galley, white_a(110));

    // `.home-discovery-list`: 3 columns gap 9; each song is a 78px card with
    // a 58px cover (`index.css:17972-18000`).
    let n = 3usize;
    let cgap = 9.0;
    let card_w = (list_w - cgap * (n - 1) as f32) / n as f32;
    let card_h = 78.0f32.min(rect.height() - 24.0).max(56.0);
    let card_y = rect.center().y - card_h * 0.5;
    if s.daily_tracks.is_empty() {
        let r = Rect::from_min_size(Pos2::new(list_x, card_y), Vec2::new(list_w, card_h));
        painter.rect_filled(r, corner(16), white_a(6));
        painter.rect_stroke(r, corner(16), Stroke::new(1.0, white_a(31)), StrokeKind::Inside);
        text_l(painter, Pos2::new(r.left() + 16.0, r.center().y - 14.0), "等待你的音乐", 11.0, white_a(209));
        text_l(painter, Pos2::new(r.left() + 16.0, r.center().y + 4.0), "登录平台或导入本地音乐后生成推荐", 10.0, white_a(110));
        return;
    }
    let start = s.foryou_offset % s.daily_tracks.len();
    let items: Vec<(usize, DemoTrack)> = s
        .daily_tracks
        .iter()
        .enumerate()
        .cycle()
        .skip(start)
        .take(n.min(s.daily_tracks.len()))
        .map(|(idx, t)| (idx, t.clone()))
        .collect();
    for (i, (track_idx, track)) in items.iter().enumerate() {
        let r = Rect::from_min_size(
            Pos2::new(list_x + i as f32 * (card_w + cgap), card_y),
            Vec2::new(card_w, card_h),
        );
        if r.width() < 60.0 {
            break;
        }
        let resp = interact_enabled(ui, r, &format!("foryou-{i}"), Sense::click(), enabled);
        let hover = hover_anim(ui, &resp, HOVER_CARD_S);
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let r = r.translate(Vec2::new(0.0, -2.0 * hover));
        painter.rect_filled(
            r,
            corner(16),
            lerp_color(white_a(9), Color32::from_rgba_unmultiplied(0, 245, 212, 18), hover),
        );
        painter.rect_stroke(
            r,
            corner(16),
            Stroke::new(1.0, lerp_color(white_a(19), Color32::from_rgba_unmultiplied(0, 245, 212, 82), hover)),
            StrokeKind::Inside,
        );
        let cover = Rect::from_min_size(Pos2::new(r.left() + 8.0, r.center().y - 29.0), Vec2::splat(58.0));
        track_art(ui, painter, s, cover, track, 13);
        let copy_x = cover.right() + 10.0;
        let copy_w = (r.right() - 8.0 - copy_x).max(20.0);
        // `.home-discovery-song-name`: 12px / 760; artist 9.5 / `.44` mt 6.
        text_l(painter, Pos2::new(copy_x, r.center().y - 12.0), truncate(&track.title, copy_w, 12.0), 12.0, white_a(245));
        text_l(painter, Pos2::new(copy_x, r.center().y + 6.0), truncate(&track.artist, copy_w, 9.5), 9.5, white_a(112));
        if enabled && resp.clicked() {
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
    let rect = lift_scale(rect, 2.0 * hover, 1.0 + 0.006 * hover);
    // `.home-ranking-entry`: 142° gradient over the same insight-card glass,
    // radius 22, padding `16px 18px`, grid `1fr auto 30px` gap 16
    // (`index.css:17795`).
    let mix = s.home_mix.value();
    let wash = if icon == 98 {
        // `.home-radio-entry`: `rgba(21,29,36,.66) → rgba(9,10,16,.76)`.
        [0.082, 0.114, 0.141, 0.70]
    } else {
        [0.078, 0.094, 0.122, 0.70]
    };
    glass(s, rect, 22.0, wash, 1.18, 1.0, 0.4, 25.0, mix);
    panel(painter, rect, 22, Color32::from_rgba_unmultiplied(7, 9, 13, 60));
    // Glass tint + rim, same recipe as the home cards.
    diagonal_gradient(
        painter,
        rect,
        22,
        Color32::from_rgba_unmultiplied(0, 245, 212, 8),
        Color32::from_rgba_unmultiplied(12, 16, 22, 22),
        Color32::from_rgba_unmultiplied(3, 5, 9, 30),
    );
    painter.line_segment(
        [
            Pos2::new(rect.left() + 18.0, rect.top() + 1.0),
            Pos2::new(rect.right() - 18.0, rect.top() + 1.0),
        ],
        Stroke::new(1.0, white_a(20)),
    );
    painter.rect_stroke(
        rect,
        corner(22),
        Stroke::new(
            1.0,
            lerp_color(white_a(27), Color32::from_rgba_unmultiplied(0, 245, 212, 97), hover),
        ),
        StrokeKind::Inside,
    );
    let px = rect.left() + 18.0;
    text_l(painter, Pos2::new(px, rect.top() + 17.0), label, 9.5, Color32::from_rgba_unmultiplied(0, 245, 212, 209));
    // `.home-ranking-entry-title`: 18px / 790, margin-top 7.
    painter.text(
        Pos2::new(px, rect.top() + 31.0),
        Align2::LEFT_TOP,
        title,
        FontId::proportional(18.0),
        Color32::from_rgba_unmultiplied(255, 255, 255, 247),
    );
    // `.home-ranking-entry-sub`: 10.5px / `.48`, margin-top 5. Anchored far
    // enough below the 18px title that the two never overlap.
    text_l(
        painter,
        Pos2::new(px, rect.top() + 62.0),
        truncate(sub, rect.width() - 36.0 - 100.0, 10.5),
        10.5,
        white_a(122),
    );
    // Right art: 5 bars (`.home-ranking-entry-art`) or the radio glyph
    // (`.home-radio-entry-art`) (`index.css:17827-17920`).
    let arrow_c = Pos2::new(rect.right() - 18.0 - 15.0, rect.center().y);
    if icon == 98 {
        let box_r = Rect::from_center_size(
            Pos2::new(arrow_c.x - 30.0 - 16.0, rect.center().y),
            Vec2::new(64.0, 52.0),
        );
        painter.rect_filled(box_r, corner(16), white_a(9));
        painter.rect_stroke(box_r, corner(16), Stroke::new(1.0, white_a(28)), StrokeKind::Inside);
        // `::before`: 19px ring with mint halos.
        painter.circle_filled(box_r.center(), 20.0, Color32::from_rgba_unmultiplied(0, 245, 212, 20));
        painter.circle_stroke(box_r.center(), 9.5, Stroke::new(2.0, white_a(224)));
        // Two mirrored 3px waveform stacks.
        for side in [-1.0f32, 1.0] {
            let base = Pos2::new(box_r.center().x + side * (box_r.width() * 0.5 - 14.0), box_r.center().y + 2.0);
            let heights = [13.0f32, 25.0, 19.0];
            for (k, hgt) in heights.iter().enumerate() {
                let x = base.x + side * k as f32 * 6.0;
                painter.rect_filled(
                    Rect::from_min_max(Pos2::new(x - 1.5, base.y - hgt * 0.5), Pos2::new(x + 1.5, base.y + hgt * 0.5)),
                    corner(2),
                    white_a(184),
                );
            }
        }
    } else {
        let art = Rect::from_center_size(
            Pos2::new(arrow_c.x - 30.0 - 34.0, rect.center().y),
            Vec2::new(72.0, 52.0),
        );
        painter.rect_filled(art, corner(15), Color32::from_rgba_unmultiplied(0, 245, 212, 18));
        painter.rect_stroke(art, corner(15), Stroke::new(1.0, white_a(28)), StrokeKind::Inside);
        // Five bars with the original heights 22/38/29/44/18 and opacities
        // .58/1/.76/.92/.48 (`index.css:17842-17872`), animated by
        // `home-eq-rise`.
        let heights = [22.0f32, 38.0, 29.0, 44.0, 18.0];
        let alphas = [148u8, 255, 194, 235, 122];
        for (i, (hgt, alpha)) in heights.iter().zip(alphas.iter()).enumerate() {
            let phase = s.now as f32 * (std::f32::consts::TAU / 1.8) + i as f32 * 0.7;
            let rise = 0.68 + 0.32 * (0.5 + 0.5 * phase.sin());
            let h = hgt * rise;
            let x = art.left() + 12.0 + i as f32 * 11.0;
            painter.rect_filled(
                Rect::from_min_max(Pos2::new(x, art.bottom() - 6.0 - h), Pos2::new(x + 9.0, art.bottom() - 6.0)),
                corner(2),
                white_a((*alpha as f32 * (0.7 + 0.3 * rise)) as u8),
            );
        }
    }
    // `.home-next-arrow` reused: 28px circle `.07`, 17px glyph.
    painter.circle_filled(arrow_c, 14.0, white_a(18));
    text_c(painter, arrow_c, "›", 17.0, lerp_color(white_a(173), Color32::WHITE, hover));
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
    // The fab and console are hover-peek surfaces (original
    // `02-peek-panels-upload.js:423-431`): the console is open while peeking
    // or pinned, and closes again 170 ms after the pointer leaves. Clicking
    // the fab pins it open (`toggleFxPanel`), a second click unpins.
    s.fx_open = s.fx_pinned || peeking;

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

    // `#fx-fab-hide-btn`: 18×28 pill at `right:84px bottom:37px`, revealed on
    // fab hover (or when auto-hide is on), toggling `body.fx-fab-auto-hide`
    // (`index.css:11572-11615`).
    let hide_btn = Rect::from_min_size(
        Pos2::new(full.right() - 84.0 - 18.0, full.bottom() - 37.0 - 28.0),
        Vec2::new(18.0, 28.0),
    );
    let hide_resp = interact(ui, hide_btn, "fx-fab-hide", Sense::click());
    let hide_anim = ui.ctx().animate_bool_with_time_and_easing(
        egui::Id::new(("mineradio", "fx-fab-hide-anim")),
        h > 0.3 || hide_resp.hovered() || s.fx_fab_auto_hide,
        0.18,
        anim::ease_out_cubic,
    );
    if hide_anim > 0.01 {
        let hh = hover_amount(ui, &hide_resp);
        let col = if s.fx_fab_auto_hide {
            Color32::from_rgba_unmultiplied(0, 245, 212, 26)
        } else {
            lerp_color(white_a(9), Color32::from_rgba_unmultiplied(0, 245, 212, 26), hh)
        };
        painter.rect_filled(hide_btn, corner(9), Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), (col.a() as f32 * hide_anim) as u8));
        painter.rect_stroke(
            hide_btn,
            corner(9),
            Stroke::new(1.0, white_a((20.0 * hide_anim) as u8)),
            StrokeKind::Inside,
        );
        text_c(
            painter,
            hide_btn.center(),
            "‹",
            11.0,
            Color32::from_rgba_unmultiplied(255, 255, 255, (if s.fx_fab_auto_hide { 255.0 } else { 87.0 }) as u8),
        );
        if hide_resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if hide_resp.clicked() {
            s.fx_fab_auto_hide = !s.fx_fab_auto_hide;
            s.toast(if s.fx_fab_auto_hide {
                "视觉控制台自动隐藏：开"
            } else {
                "视觉控制台自动隐藏：关"
            });
        }
    }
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
    // `#bottom-bar`: `min(1080px, 100vw-56px)` (`index.css:5106`); simple mode
    // `min(1060px, ...)` (`2283`); immersive `min(620px, ...)` with radius 22
    // (`7367`).
    let w = if s.immersive {
        620.0f32.min(full.width() - 56.0)
    } else if s.diy {
        1080.0f32.min(full.width() - 56.0)
    } else {
        1060.0f32.min(full.width() - 56.0)
    };
    let bar_r = if s.immersive { 22.0 } else { 50.0 };
    let rect = Rect::from_min_size(
        Pos2::new(full.center().x - w * 0.5, full.bottom() - PLAYER_H - 16.0),
        Vec2::new(w, PLAYER_H),
    );
    s.hot_rects.push(rect);
    for i in 0..6 {
        painter.rect_filled(rect.expand(i as f32 * 3.0), corner(bar_r as u8), black_a(9));
    }
    // Liquid glass, the original's
    // `backdrop-filter: url(#mineradio-control-glass-filter) saturate(1)` over
    // `rgba(0,0,0,.10)`, with the inset white rims from
    // `--saved-panel-glass-shadow`. The whole element sits at opacity .91.
    if mix > 0.02 {
        if s.immersive {
            // `body.immersive-mode #bottom-bar.visible`: radial highlight +
            // `112deg` gradient over `blur(46px) saturate(1.36)`
            // (`index.css:7367`).
            glass(s, rect, 22.0, [0.06, 0.07, 0.08, 0.45 * mix], 1.36, 1.0, mix, 46.0, mix);
            painter.rect_filled(
                rect,
                corner(22),
                Color32::from_rgba_unmultiplied(4, 6, 9, (150.0 * mix) as u8),
            );
            for i in 0..8 {
                let t = i as f32 / 7.0;
                painter.circle_filled(
                    Pos2::new(rect.left() + rect.width() * 0.20, rect.top()),
                    rect.height() * 0.9 * (1.0 - t),
                    Color32::from_rgba_unmultiplied(255, 255, 255, (5.0 * (1.0 - t) * mix) as u8),
                );
            }
        } else {
            // `#bottom-bar.visible` sits at opacity .91; the rise-in multiplies it.
            glass(
                s,
                rect,
                bar_r,
                [0.0, 0.0, 0.0, 0.10 * mix],
                1.8,
                1.16,
                mix,
                0.0,
                0.91 * mix,
            );
            painter.rect_filled(
                rect,
                corner(bar_r as u8),
                Color32::from_rgba_unmultiplied(3, 4, 6, (14.0 * mix) as u8),
            );
        }
    } else {
        painter.rect_filled(rect, corner(bar_r as u8), Color32::from_rgba_unmultiplied(6, 8, 11, 200));
    }

    let track = s.active_track().clone();
    let dur = track.duration as f32;

    // `#progress-bar`: width `calc(100% - clamp(86px,10vw,156px))`, height 4
    // (5 on hover), margins `4px auto 1px`, inset rims (`index.css:5173`).
    let inset = (full.width() * 0.10).clamp(86.0, PLAYER_PROGRESS_INSET);
    let pg_w = (w - PLAYER_PAD_X * 2.0 - inset).max(120.0);
    let pg = Rect::from_min_size(
        Pos2::new(rect.center().x - pg_w * 0.5, rect.top() + 9.0 + 4.0),
        Vec2::new(pg_w, 4.0),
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
    let pg_hover = hover_amount(ui, &pg_resp);
    let pg_h = 4.0 + pg_hover * 1.0;
    let pg = Rect::from_center_size(pg.center(), Vec2::new(pg.width(), pg_h));
    painter.rect_filled(pg, corner(3), Color32::from_rgba_unmultiplied(255, 255, 255, 24));
    let fill = Rect::from_min_max(pg.min, Pos2::new(pg.left() + pg.width() * s.progress, pg.bottom()));
    // Fill: `linear-gradient(90deg, rgba(255,255,255,.92), rgba(accent,.74))`
    // with a 16px accent glow (`index.css:5192-5202`).
    let steps = 24;
    for i in 0..steps {
        let t0 = i as f32 / steps as f32;
        let t1 = (i + 1) as f32 / steps as f32;
        let x0 = fill.left() + fill.width() * t0;
        let x1 = fill.left() + fill.width() * t1;
        if x1 - x0 < 0.2 {
            continue;
        }
        let mixc = t0;
        let col = Color32::from_rgba_unmultiplied(
            (255.0 * (1.0 - mixc) + 0.0 * mixc) as u8,
            (255.0 * (1.0 - mixc) + 245.0 * mixc) as u8,
            (255.0 * (1.0 - mixc) + 212.0 * mixc) as u8,
            (235.0 * (1.0 - mixc) + 189.0 * mixc) as u8,
        );
        painter.rect_filled(
            Rect::from_min_max(Pos2::new(x0, fill.top()), Pos2::new(x1, fill.bottom())),
            corner(3),
            col,
        );
    }
    if pg_hover > 0.02 || pg_resp.dragged() {
        // `#progress-thumb`: 13px radial white dot (`index.css:5204`).
        let thumb_c = Pos2::new(pg.left() + pg.width() * s.progress, pg.center().y);
        let a = (pg_hover.max(if pg_resp.dragged() { 1.0 } else { 0.0 }) * 255.0) as u8;
        for i in 0..4 {
            let t = i as f32 / 3.0;
            painter.circle_filled(
                thumb_c,
                6.5 * (1.0 - t * 0.45),
                Color32::from_rgba_unmultiplied(0, 245, 212, (a as f32 * 0.10 * (1.0 - t)) as u8),
            );
        }
        painter.circle_filled(
            thumb_c,
            6.5,
            Color32::from_rgba_unmultiplied(255, 255, 255, a),
        );
    }

    // left cluster
    // `#controls`: `padding 9 22 14` + progress row + 10px gap, then the
    // 62px control cluster (`index.css:5308`); its centre sits 58px below the
    // bar top.
    let cluster_y = rect.top() + 58.0;
    let art = Rect::from_min_size(
        Pos2::new(rect.left() + PLAYER_PAD_X, cluster_y - 26.0),
        Vec2::splat(52.0),
    );
    // `#control-cover` / `#control-title` / `#control-artist` all open the
    // track-detail modal (`index.html:1322-1338`).
    let art_resp = interact(ui, art, "control-cover", Sense::click());
    let title_resp = interact(
        ui,
        Rect::from_min_size(
            Pos2::new(art.right() + 12.0, cluster_y - 26.0),
            Vec2::new(200.0, 26.0),
        ),
        "control-title",
        Sense::click(),
    );
    let artist_resp = interact(
        ui,
        Rect::from_min_size(
            Pos2::new(art.right() + 12.0, cluster_y + 1.0),
            Vec2::new(200.0, 20.0),
        ),
        "control-artist",
        Sense::click(),
    );
    for r in [&art_resp, &title_resp, &artist_resp] {
        if r.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if r.clicked() {
            s.track_detail_open = true;
        }
    }
    if let Some(tex) = &s.cover_texture {
        // `.control-cover`: 52px, radius 12 (`index.css:5349`).
        rounded_texture(painter, tex, art, 12);
        painter.rect_stroke(art, corner(12), Stroke::new(1.0, white_a(26)), StrokeKind::Inside);
    } else {
        // `.control-cover.cover-empty`
        cover_empty(painter, art, 12);
    }
    // Track-switch spinner (`showLoading({trackSwitch:true})`): a rotating arc
    // over the dimmed cover while the next source resolves.
    if s.track_loading {
        painter.rect_filled(art, corner(12), black_a(150));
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
    // `.control-track { gap: 12px }`, `.control-title` 13.5px/700 and
    // `.control-artist` 11.5px / `.48` (`index.css:5336-5396`).
    // `.control-meta { max-width: 360px }` (simple mode 420, `index.css:2290`).
    let meta_max = if s.diy { 360.0 } else { 420.0 };
    // While the next source resolves, the bar keeps the old title/artist.
    let shown = s.switch_ghost.as_ref().unwrap_or(&track);
    let title_text = truncate(&shown.title, meta_max, 13.5);
    text_l(
        painter,
        Pos2::new(art.right() + 12.0, cluster_y - 15.0),
        &title_text,
        13.5,
        Color32::from_rgba_unmultiplied(255, 255, 255, 235),
    );
    text_l(
        painter,
        Pos2::new(art.right() + 12.0, cluster_y + 3.0),
        truncate(&shown.artist, meta_max, 11.5),
        11.5,
        Color32::from_rgba_unmultiplied(255, 255, 255, 122),
    );
    // Quality badge inline after the title (original .quality-pill); in the
    // 620px immersive bar there is no room, so it is dropped there too.
    let title_w = if s.immersive { 0.0 } else { painter
        .layout_no_wrap(title_text.clone(), FontId::proportional(13.5), ink())
        .size()
        .x
    };
    let mut quality_btn = Rect::NOTHING;
    if !s.immersive && s.diy {
        // `#quality-btn` short label (`playbackQualityShortLabel`): 母带 /
        // 臻音 / SQ / HQ / STD for NetEase, "QQ SQ" etc. for the others.
        let label = quality_short_label(s.quality_label.as_deref(), &track.source);
        let w = (label.len() as f32 * 6.2 + 12.0).max(30.0);
        let q = Rect::from_min_size(
            Pos2::new(art.right() + 12.0 + title_w + 8.0, cluster_y - 21.0),
            Vec2::new(w, 15.0),
        );
        quality_btn = q.expand(3.0);
        let qresp = interact(ui, quality_btn, "quality-btn", Sense::click());
        let qh = hover_amount(ui, &qresp);
        if qresp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        painter.rect_filled(
            q,
            corner(4),
            Color32::from_rgba_unmultiplied(86, 224, 255, (19.0 + 18.0 * qh) as u8),
        );
        painter.rect_stroke(q, corner(4), Stroke::new(1.0, Color32::from_rgba_unmultiplied(86, 224, 255, 77)), StrokeKind::Inside);
        text_c(painter, q.center(), &label, 8.0, Color32::from_rgb(201, 245, 255));
        if qresp.clicked() {
            s.quality_open = !s.quality_open;
        }
    }
    // `#quality-popover`: 238px, radius 14, `bottom:46px`, option list with
    // title + sub per level (`index.css:5965-6010`).
    let q_anim = ui.ctx().animate_bool_with_time_and_easing(
        egui::Id::new(("mineradio", "quality-pop-anim")),
        s.quality_open,
        0.20,
        anim::ease_out_cubic,
    );
    if q_anim > 0.01 && quality_btn != Rect::NOTHING {
        let options: &[(&str, &str)] = match track.source {
            "QQ" | "KG" => &[
                ("hires", "Hi-Res FLAC"),
                ("lossless", "无损 FLAC"),
                ("exhigh", "320k MP3"),
                ("standard", "128k MP3"),
            ],
            "QS" => &[("standard", "汽水匹配源")],
            _ => &[
                ("jymaster", "超清母带 · SVIP"),
                ("hires", "高清臻音"),
                ("lossless", "无损 SQ"),
                ("exhigh", "极高 HQ"),
                ("standard", "标准"),
            ],
        };
        let pop_h = 10.0 + options.len() as f32 * 30.0 + 10.0;
        let pop = Rect::from_min_size(
            Pos2::new(
                (quality_btn.center().x - 119.0).clamp(full.left() + 8.0, full.right() - 246.0),
                rect.top() - 46.0 - pop_h,
            ),
            Vec2::new(238.0, pop_h),
        )
        .translate(Vec2::new(0.0, 8.0 * (1.0 - q_anim)));
        if outside_click(ui, full, pop, "quality-pop") {
            s.quality_open = false;
        }
        let painter = &painter_alpha(painter, q_anim);
        glass(s, pop, 14.0, [0.047, 0.047, 0.063, 0.82 * q_anim], 1.16, 1.0, 0.4, 24.0, q_anim);
        painter.rect_filled(pop, corner(14), Color32::from_rgba_unmultiplied(10, 10, 14, 209));
        painter.rect_stroke(pop, corner(14), Stroke::new(1.0, white_a(26)), StrokeKind::Inside);
        let current: String = s.quality_label.clone().unwrap_or_default();
        let provider_idx = match track.source {
            "QQ" => 1,
            "KG" => 2,
            "QS" => 3,
            _ => 0,
        };
        let mut y = pop.top() + 10.0;
        for (key, sub) in options {
            let r = Rect::from_min_size(
                Pos2::new(pop.left() + 8.0, y),
                Vec2::new(pop.width() - 16.0, 28.0),
            );
            y += 30.0;
            let resp = interact(ui, r, &format!("quality-opt-{key}"), Sense::click());
            let h = hover_amount(ui, &resp);
            let active = *key == current.as_str() || (current.is_empty() && s.quality_prefs[provider_idx] == *key);
            if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            painter.rect_filled(
                r,
                corner(8),
                if active {
                    Color32::from_rgba_unmultiplied(86, 224, 255, 20)
                } else {
                    lerp_color(white_a(0), white_a(12), h)
                },
            );
            text_l(painter, Pos2::new(r.left() + 10.0, r.center().y), *sub, 11.0, if active { Color32::from_rgb(201, 245, 255) } else { ink() });
            if active {
                text_r(painter, Pos2::new(r.right() - 10.0, r.center().y), "✓", 10.0, Color32::from_rgb(201, 245, 255));
            }
            if resp.clicked() {
                s.quality_prefs[provider_idx] = key;
                s.quality_open = false;
                s.quality_change_request = true;
                s.toast(format!("音质已切换：{sub}"));
            }
        }
    }
    // Left group: heart + collect sit at the right edge of the actions
    // column (`.control-cluster.actions` is `flex` with `.control-track
    // { flex:1 }`), `#controls` = `minmax(0,1fr) max-content minmax(0,1fr)`
    // gap clamp(8,1.7vw,18) (`index.css:7206`).
    let left_names: &[&str] = if s.immersive { &[] } else { &["heart", "collect"] };
    let grid_gap = (full.width() * 0.017).clamp(8.0, 18.0);
    let content_w = w - PLAYER_PAD_X * 2.0;
    let transport_w = 5.0 * (if s.immersive { 40.0 } else { 36.0 })
        + (if s.immersive { 64.0 } else { 58.0 })
        + 5.0 * (if s.immersive { 9.0 } else { 13.0 });
    let actions_w = ((content_w - 2.0 * grid_gap - transport_w) * 0.5).max(200.0);
    let mut lx = rect.left() + PLAYER_PAD_X + actions_w;
    for name in left_names.iter().rev() {
        lx -= 36.0;
        let r = Rect::from_center_size(
            Pos2::new(lx + 18.0, cluster_y),
            Vec2::splat(36.0),
        );
        lx -= 13.0;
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
            let remote_ok = s.active_track_id.is_some() && track.source == "NE";
            let hc = if s.liked { Color32::from_rgb(255, 122, 144) } else { col };
            text_c(painter, c, "♥", 16.0, if remote_ok { hc } else { white_a(100) });
            let hh = resp.hovered() && remote_ok;
            if hh {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if resp.clicked() {
                if let Some(id) = s.active_track_id.clone() {
                    if track.source != "NE" {
                        s.toast("仅支持同步网易云歌曲的收藏");
                        s.liked = false;
                        continue;
                    }
                    let next = !s.liked;
                    if next {
                        s.liked_ids.insert(id.clone());
                    } else {
                        s.liked_ids.remove(&id);
                    }
                    s.liked = next;
                    s.like_request = Some((id, next));
                    s.toast(if next { "已加入红心喜欢" } else { "已取消红心" });
                } else {
                    s.toast("暂无法收藏该歌曲");
                }
            }
        } else {
            painter.line_segment([c + Vec2::new(0.0, -6.0), c + Vec2::new(0.0, 6.0)], Stroke::new(1.4, col));
            painter.line_segment([c + Vec2::new(-6.0, 0.0), c + Vec2::new(6.0, 0.0)], Stroke::new(1.4, col));
            if resp.clicked() {
                s.collect_modal_open = true;
            }
        }
    }

    // centre cluster (original `#controls` middle group, `.control-cluster`
    // gap 13)
    let center = Pos2::new(rect.center().x, cluster_y);
    let order = ["mode", "cuefield", "prev", "play", "next", "list"];
    // `body.immersive-mode .ctrl-btn` 40px / `#play-btn` 64px
    // (`index.css:7449-7461`).
    let btn = if s.immersive { 40.0 } else { 36.0 };
    let play_sz = if s.immersive { 64.0 } else { 58.0 };
    let gap = if s.immersive { 9.0 } else { 13.0 };
    let total = 5.0 * btn + play_sz + 5.0 * gap;
    let mut x = center.x - total * 0.5;
    let mut queue_btn = Rect::NOTHING;
    for name in order.iter() {
        let is_play = *name == "play";
        let sz = if is_play { play_sz } else { btn };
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
                        s.mini_queue_scroll = 0.0;
                        s.mini_queue_scroll_target = 0.0;
                    }
                }
            }
            _ => {}
        }
    }

    // Mini queue popover (original `#mini-queue-popover`: 420 wide,
    // `max-height:min(420px,100vh-170px)`, padding 14, radius 16,
    // `145deg rgba(18,18,23,.82) → rgba(8,8,12,.88)` over blur 30 sat 1.08;
    // `index.css:6799`).
    let mq_anim = ui.ctx().animate_bool_with_time_and_easing(
        egui::Id::new(("mineradio", "mini-queue-anim")),
        s.mini_queue_open,
        0.22,
        anim::ease_out_cubic,
    );
    if s.mini_queue_open || mq_anim > 0.01 {
        let mq_w = 420.0f32.min(full.width() - 32.0);
        let max_h = (full.height() - 170.0).min(420.0);
        let rows = s.queue.len();
        let list_h = (rows as f32 * 60.0 + (rows.saturating_sub(1)) as f32 * 6.0).min(max_h - 14.0 - 42.0 - 10.0 - 14.0);
        let mq_h = (14.0 + 42.0 + 10.0 + list_h + 14.0).max(120.0);
        let mq_scale = 0.98 + 0.02 * mq_anim;
        let mq_base = Rect::from_min_size(
            Pos2::new(rect.center().x - mq_w * 0.5, rect.top() - 14.0 - mq_h),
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
        // 145° gradient over `blur(30px) saturate(1.08)`.
        glass(s, mq, 16.0, [0.071, 0.071, 0.090, 0.88 * mq_anim], 1.08, 1.0, 0.4, 30.0, mq_anim);
        p.rect_filled(mq, corner(16), Color32::from_rgba_unmultiplied(8, 8, 12, 224));
        p.rect_stroke(mq, corner(16), Stroke::new(1.0, white_a(19)), StrokeKind::Inside);
        // `.mini-queue-head`: title 12/700 + count 10.5 `.44`, close 26px.
        text_l(p, Pos2::new(mq.left() + 14.0, mq.top() + 18.0), "当前队列", 12.0, Color32::from_rgba_unmultiplied(255, 255, 255, 235));
        text_l(p, Pos2::new(mq.left() + 14.0, mq.top() + 34.0), format!("{rows} 首"), 10.5, white_a(112));
        let close = Rect::from_min_size(Pos2::new(mq.right() - 14.0 - 38.0, mq.top() + 14.0), Vec2::new(38.0, 26.0));
        let close_resp = interact(ui, close, "mini-queue-close", Sense::click());
        let ch = hover_amount(ui, &close_resp);
        p.rect_filled(close, corner(8), white_a((14.0 * ch) as u8));
        text_c(p, close.center(), "×", 13.0, lerp_color(white_a(140), Color32::WHITE, ch));
        if close_resp.clicked() {
            s.mini_queue_open = false;
        }
        // `.mini-queue-list`: column gap 6; rows padding 8, radius 11,
        // `rgba(255,255,255,.032)` + `.055` border; 38px cover r7.
        let list = Rect::from_min_size(
            Pos2::new(mq.left() + 14.0, mq.top() + 52.0),
            Vec2::new(mq.width() - 28.0, mq.bottom() - 14.0 - (mq.top() + 52.0)),
        );
        let mq_open_at = s.mini_queue_at;
        let mut remove_request = None;
        let mut play_request = None;
        let queue_rows: Vec<DemoTrack> = s.queue.clone();
        // `.mini-queue-list { overflow-y: auto }`: the wheel scrolls the
        // queue, the view eases after the target (original
        // `gsap.to(scrollTop, .2s power2.out)`).
        let row_stride = 66.0;
        let content_h = queue_rows.len() as f32 * row_stride;
        let max_scroll = (content_h - list.height()).max(0.0);
        if list.contains(ui.input(|i| i.pointer.hover_pos()).unwrap_or(Pos2::new(-1.0, -1.0))) {
            let dy = ui.input(|i| i.smooth_scroll_delta.y);
            if dy.abs() > 0.01 {
                s.mini_queue_scroll_target =
                    (s.mini_queue_scroll_target - dy * 0.6).clamp(0.0, max_scroll);
            }
        }
        s.mini_queue_scroll_target = s.mini_queue_scroll_target.clamp(0.0, max_scroll);
        let dt = anim::frame_dt(ui);
        s.mini_queue_scroll +=
            (s.mini_queue_scroll_target - s.mini_queue_scroll) * (1.0 - (-dt / 0.2 * 2.4).exp());
        if (s.mini_queue_scroll_target - s.mini_queue_scroll).abs() < 0.4 {
            s.mini_queue_scroll = s.mini_queue_scroll_target;
        }
        s.mini_queue_scroll = s.mini_queue_scroll.clamp(0.0, max_scroll);
        // Rows are clipped to the list viewport.
        let p_clip = p.with_clip_rect(list.intersect(p.clip_rect()));
        let p = &p_clip;
        let mut y = list.top() - s.mini_queue_scroll;
        for (i, t) in queue_rows.iter().enumerate() {
            let row_h = 60.0;
            if y + row_h < list.top() - 0.5 {
                y += row_stride;
                continue;
            }
            if y > list.bottom() - 0.5 {
                break;
            }
            // Rows stagger (original `animateListItems(y:6, stagger:.010,
            // .20s, limit 16)`).
            let age = (s.now - mq_open_at).max(0.0) as f32;
            let t_in = ((age - i as f32 * 0.010) / 0.20).clamp(0.0, 1.0);
            let st = anim::ease_out_cubic(t_in);
            let row = Rect::from_min_size(
                Pos2::new(list.left(), y + 6.0 * (1.0 - st)),
                Vec2::new(list.width(), row_h),
            );
            let resp = interact(ui, row, &format!("mini-queue-row-{i}"), Sense::click());
            let rh = hover_anim(ui, &resp, HOVER_ROW_S);
            let active = i == s.active;
            if active {
                p.rect_filled(row, corner(11), Color32::from_rgba_unmultiplied(0, 245, 212, 19));
                p.rect_stroke(row, corner(11), Stroke::new(1.0, Color32::from_rgba_unmultiplied(0, 245, 212, 92)), StrokeKind::Inside);
            } else {
                p.rect_filled(
                    row,
                    corner(11),
                    lerp_color(white_a(8), white_a(18), rh),
                );
                p.rect_stroke(row, corner(11), Stroke::new(1.0, white_a(14)), StrokeKind::Inside);
            }
            let art = Rect::from_min_size(Pos2::new(row.left() + 8.0, row.center().y - 19.0), Vec2::splat(38.0));
            track_art(ui, p, s, art, t, 7);
            let name_x = art.right() + 10.0;
            text_l(p, Pos2::new(name_x, row.center().y - 10.0), truncate(&t.title, row.width() - 140.0, 12.0), 12.0, Color32::from_rgba_unmultiplied(255, 255, 255, if active { 255 } else { 230 }));
            text_l(p, Pos2::new(name_x, row.center().y + 6.0), truncate(&t.artist, row.width() - 140.0, 10.5), 10.5, white_a(107));
            // `设为下一首` + `×` buttons (24×24, radius 6).
            let remove = Rect::from_center_size(Pos2::new(row.right() - 20.0, row.center().y), Vec2::splat(24.0));
            let nextb = Rect::from_center_size(Pos2::new(row.right() - 50.0, row.center().y), Vec2::splat(24.0));
            let rr = interact(ui, remove, &format!("mini-queue-remove-{i}"), Sense::click());
            let nr = interact(ui, nextb, &format!("mini-queue-next-{i}"), Sense::click());
            p.rect_filled(remove, corner(6), if rr.hovered() { Color32::from_rgba_unmultiplied(255, 86, 100, 199) } else { white_a(15) });
            text_c(p, remove.center(), "×", 12.0, lerp_color(white_a(128), Color32::WHITE, if rr.hovered() { 1.0 } else { 0.0 }));
            p.rect_filled(nextb, corner(6), if nr.hovered() { Color32::from_rgba_unmultiplied(0, 245, 212, 41) } else { white_a(15) });
            text_c(p, nextb.center(), "→", 11.0, lerp_color(white_a(128), Color32::from_rgb(234, 255, 251), if nr.hovered() { 1.0 } else { 0.0 }));
            if rr.clicked() {
                remove_request = Some(i);
            }
            if nr.clicked() {
                s.mini_queue_next_request = Some(i);
            }
            if resp.clicked() && !rr.clicked() && !nr.clicked() {
                play_request = Some(i);
            }
            y += row_stride;
        }
        // Slim scrollbar when the queue overflows.
        if max_scroll > 0.5 {
            let track = Rect::from_min_size(
                Pos2::new(list.right() - 3.0, list.top() + 2.0),
                Vec2::new(3.0, list.height() - 4.0),
            );
            p.rect_filled(track, corner(2), white_a(14));
            let frac = list.height() / content_h;
            let thumb_h = (list.height() * frac).max(28.0);
            let t = (s.mini_queue_scroll / max_scroll).clamp(0.0, 1.0);
            let thumb = Rect::from_min_size(
                Pos2::new(track.left(), track.top() + (track.height() - thumb_h) * t),
                Vec2::new(3.0, thumb_h),
            );
            p.rect_filled(thumb, corner(2), white_a(70));
        }
        if let Some(i) = play_request {
            s.active = i;
            s.playing = true;
            s.home = false;
            s.mini_queue_open = false;
        }
        if let Some(i) = remove_request {
            s.mini_queue_remove_request = Some(i);
        }
    }

    // right cluster: `.control-cluster.modes` is right-aligned with gap 13
    // (12 in simple mode); order lyric-timing, volume, [hide], immersive,
    // [fullscreen], time (`index.html:1390-1453`). Simple mode hides
    // `#quality-control`, `#controls-hide-btn` and `.fullscreen-toggle-btn`
    // (`index.css:2273-2277`).
    let time_w = 86.0;
    let total_secs = dur * s.progress;
    let mut x = rect.right() - PLAYER_PAD_X;
    text_r(
        painter,
        Pos2::new(x, cluster_y + 2.0),
        format!("{} / {}", fmt_time(total_secs), fmt_time(dur)),
        12.0,
        Color32::from_rgba_unmultiplied(255, 255, 255, 128),
    );
    x -= time_w;
    let cluster_gap = if s.diy { 13.0 } else { 12.0 };
    // `body.immersive-mode` hides the mini-queue popover and keeps only the
    // immersive / lyrics toggles on the right (`index.css:7446-7480`).
    let mut buttons: Vec<&str> = vec!["fullscreen", "immersive", "hide", "volume", "lyrics-timing"];
    if s.immersive {
        buttons.retain(|n| *n == "immersive" || *n == "lyrics-timing");
    } else if !s.diy {
        buttons.retain(|n| *n != "fullscreen" && *n != "hide");
    }
    let mut volume_btn = Rect::NOTHING;
    for name in buttons {
        let r = Rect::from_center_size(Pos2::new(x - 18.0, cluster_y), Vec2::new(36.0, 36.0));
        x -= 36.0 + cluster_gap;
        let resp = interact(ui, r, &format!("right-{name}"), Sense::click());
        let h = hover_amount(ui, &resp);
        // `.ctrl-btn:hover`: radius 11, `rgba(255,255,255,.045)`, -1px lift.
        if h > 0.005 {
            painter.rect_filled(
                r.translate(Vec2::new(0.0, -1.0 * h)),
                corner(11),
                white_a((11.0 * h) as u8),
            );
        }
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let c = r.center();
        let col = lerp_color(Color32::from_rgba_unmultiplied(255, 255, 255, 179), Color32::WHITE, h);
        match name {
            "lyrics-timing" => {
                s.lyric_btn_center = Some(c);
                let offset = s.lyric_timing_offset;
                // `.lyrics-word-icon`: 20px 词.
                text_c(painter, c, "词", 20.0, col);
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
        // `.volume-popover`: 226px, padding `10 12 11`, radius 14, bottom 46,
        // grid gap 8 with three rows: volume, fade-in, fade-out
        // (`index.css:5783-5818`, `index.html:1414-1429`).
        let pop_h = 10.0 + 3.0 * 24.0 + 2.0 * 8.0 + 11.0;
        let pop = Rect::from_min_size(
            Pos2::new(
                (volume_btn.center().x - 113.0).clamp(full.left() + 8.0, full.right() - 234.0),
                rect.top() - 46.0 - pop_h + 8.0 * (1.0 - vol_anim),
            ),
            Vec2::new(226.0, pop_h),
        );
        let painter = &painter_alpha(painter, vol_anim);
        if outside_click(ui, full, pop, "volume-pop") {
            s.volume_open = false;
        }
        // `rgba(12,12,16,.78)` over `blur(24px) saturate(1.12)`.
        glass(s, pop, 14.0, [0.047, 0.047, 0.063, 0.78 * vol_anim], 1.12, 1.0, 0.4, 24.0, vol_anim);
        painter.rect_filled(pop, corner(14), Color32::from_rgba_unmultiplied(12, 12, 16, 199));
        painter.rect_stroke(pop, corner(14), Stroke::new(1.0, white_a(23)), StrokeKind::Inside);
        // `.volume-main-row` / `.fade-control-row`: `34px 1fr 34px` grids with
        // 9px gaps; slider 4px track + 5px white knob.
        let row = |i: usize| {
            Rect::from_min_size(
                Pos2::new(pop.left() + 12.0, pop.top() + 10.0 + i as f32 * 32.0),
                Vec2::new(pop.width() - 24.0, 24.0),
            )
        };
        let slider_row = |ui: &mut egui::Ui,
                              painter: &egui::Painter,
                              row: Rect,
                              label: &str,
                              value: f32,
                              max: f32,
                              id: &str,
                              display: String|
         -> f32 {
            let label_w = if label.is_empty() { 0.0 } else { 34.0 };
            let value_w = 34.0;
            if !label.is_empty() {
                text_l(painter, Pos2::new(row.left(), row.center().y - 6.0), label, 10.0, muted());
            }
            let track = Rect::from_min_max(
                Pos2::new(row.left() + label_w + 9.0, row.center().y - 2.0),
                Pos2::new(row.right() - value_w - 9.0, row.center().y + 2.0),
            );
            painter.rect_filled(track, corner(2), white_a(30));
            let frac = (value / max).clamp(0.0, 1.0);
            let fill = Rect::from_min_max(
                track.min,
                Pos2::new(track.left() + track.width() * frac, track.bottom()),
            );
            painter.rect_filled(fill, corner(2), white_a(210));
            painter.circle_filled(
                Pos2::new(track.left() + track.width() * frac, track.center().y),
                5.0,
                Color32::WHITE,
            );
            let sr = interact(ui, track.expand2(Vec2::new(0.0, 8.0)), id, Sense::click_and_drag());
            let mut out = value;
            if sr.dragged() || sr.clicked() {
                if let Some(p) = ui.input(|i| i.pointer.interact_pos()) {
                    out = (((p.x - track.left()) / track.width().max(1.0)).clamp(0.0, 1.0) * max * 20.0)
                        .round()
                        / 20.0;
                }
            }
            text_r(
                painter,
                Pos2::new(row.right(), row.center().y),
                display,
                10.0,
                muted(),
            );
            out
        };
        let r0 = row(0);
        s.volume = slider_row(ui, painter, r0, "", s.volume, 1.0, "volume-slider", format!("{}%", (s.volume * 100.0) as i32));
        let r1 = row(1);
        s.fade_in_secs = slider_row(
            ui,
            painter,
            r1,
            "淡入",
            s.fade_in_secs,
            3.0,
            "fade-in-slider",
            format!("{:.2}s", s.fade_in_secs),
        );
        let r2 = row(2);
        s.fade_out_secs = slider_row(
            ui,
            painter,
            r2,
            "淡出",
            s.fade_out_secs,
            3.0,
            "fade-out-slider",
            format!("{:.2}s", s.fade_out_secs),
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
            // `lyr-in` (900ms bez(.16,.84,.32,1.02)): the line enters from
            // (-60, +40, -160) rotated 28°/-22° at .7 scale, blur 14px, then
            // settles; `lyr-bob` (5.6s) keeps it drifting ±6px / ±2° after
            // (`index.css:16542-16625`). egui text cannot rotate or blur, so
            // the same motion is applied as a 3D-ish scale/offset (the depth
            // and rotation ride the 3D stage when it is active).
            let t_in = anim::Easing::Bezier16_84_32_1_02.eval(fade);
            let bob = if fade >= 1.0 {
                let p = ((now % 5.6) / 5.6) as f32 * std::f32::consts::TAU;
                Vec2::new(p.sin() * 6.0, (p * 2.0).cos() * -3.5)
            } else {
                Vec2::ZERO
            };
            y += 40.0 * (1.0 - t_in) + bob.y;
            let x = center.x - 60.0 * (1.0 - t_in) + bob.x;
            let scale = 0.7 + 0.3 * t_in;
            let size = active_size * scale;
            let glow1 = 22.0 * pulse * t_in;
            let glow2 = 40.0 * pulse * t_in;
            // `.stage-lyric-line`: gradient `#F6FDFF → #A8F6FF → #7ECDFF`
            // with cyan glow shadows (`index.css:16542-16560`). The 2D
            // fallback stacks a wide cyan halo, a tight cyan halo and the
            // near-white core.
            painter.text(
                Pos2::new(x, y),
                Align2::CENTER_CENTER,
                text,
                FontId::proportional(size + 6.0),
                Color32::from_rgba_unmultiplied(115, 167, 255, (glow1 * 0.5) as u8),
            );
            painter.text(
                Pos2::new(x, y),
                Align2::CENTER_CENTER,
                text,
                FontId::proportional(size + 2.0),
                Color32::from_rgba_unmultiplied(168, 246, 255, (glow2 * 0.9) as u8),
            );
            painter.text(
                Pos2::new(x, y),
                Align2::CENTER_CENTER,
                text,
                FontId::proportional(size),
                Color32::from_rgba_unmultiplied(246, 253, 255, (255.0 * t_in) as u8),
            );
        } else {
            // Neighbours; the outgoing active line starts large and bright,
            // then recedes to neighbour size while fading out.
            let a = if off.abs() == 1 { 107.0 } else { 46.0 };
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
    let anim = ui.ctx().animate_bool_with_time_and_easing(
        egui::Id::new(("mineradio", "lyric-timing-anim")),
        s.lyric_timing_open,
        0.22,
        anim::ease_out_cubic,
    );
    if anim <= 0.01 {
        return;
    }
    let painter = &painter_alpha(painter, anim);
    // `.lyric-timing-popover`: anchored to the 词 button, `bottom:46px`,
    // width 226, padding 10, radius 14, gap 8 (`index.css:5832`).
    let anchor = s
        .lyric_btn_center
        .unwrap_or(Pos2::new(full.right() - 250.0, full.bottom() - 170.0));
    let w = 226.0f32;
    let h = 10.0 + 14.0 + 8.0 + 16.0 + 8.0 + 26.0 + 10.0;
    let rect = Rect::from_min_size(
        Pos2::new(
            (anchor.x - w * 0.5).clamp(full.left() + 8.0, full.right() - w - 8.0),
            anchor.y - 30.0 - 46.0 - h,
        ),
        Vec2::new(w, h),
    )
    .translate(Vec2::new(0.0, 8.0 * (1.0 - anim)));
    if outside_click(ui, full, rect, "lyric-timing") {
        s.lyric_timing_open = false;
    }
    glass(s, rect, 14.0, [0.039, 0.039, 0.055, 0.82 * anim], 1.16, 1.0, 0.4, 24.0, anim);
    painter.rect_filled(rect, corner(14), Color32::from_rgba_unmultiplied(10, 10, 14, 209));
    painter.rect_stroke(rect, corner(14), Stroke::new(1.0, white_a(26)), StrokeKind::Inside);
    let px = rect.left() + 10.0;
    let py = rect.top() + 10.0;
    // `.lyric-timing-head span` 11px/850 `.72`; strong 12px champagne.
    text_l(painter, Pos2::new(px, py + 5.0), "歌词校准", 11.0, white_a(184));
    let offset = s.lyric_timing_offset;
    text_r(
        painter,
        Pos2::new(rect.right() - 10.0, py + 5.0),
        format!("{offset:+.1}s"),
        12.0,
        Color32::from_rgba_unmultiplied(255, 246, 200, 240),
    );
    // `.lyric-timing-song`: 10.5px / `.44`.
    let song = s
        .active_track()
        .title
        .clone();
    text_l(
        painter,
        Pos2::new(px, py + 14.0 + 8.0),
        truncate(&song, w - 20.0, 10.5),
        10.5,
        white_a(112),
    );
    // `.lyric-timing-actions`: three equal columns gap 6.
    let ay = py + 14.0 + 8.0 + 16.0 + 8.0;
    let bw = (w - 20.0 - 12.0) / 3.0;
    let minus = Rect::from_min_size(Pos2::new(px, ay), Vec2::new(bw, 26.0));
    let reset = Rect::from_min_size(Pos2::new(px + bw + 6.0, ay), Vec2::new(bw, 26.0));
    let plus = Rect::from_min_size(Pos2::new(px + (bw + 6.0) * 2.0, ay), Vec2::new(bw, 26.0));
    if pill(ui, painter, minus, "-0.1", "lyr-minus", false, true).clicked() {
        s.lyric_timing_offset = (s.lyric_timing_offset - 0.1).clamp(-5.0, 5.0);
    }
    if pill(ui, painter, plus, "+0.1", "lyr-plus", false, true).clicked() {
        s.lyric_timing_offset = (s.lyric_timing_offset + 0.1).clamp(-5.0, 5.0);
    }
    if pill(ui, painter, reset, "0", "lyr-reset", false, true).clicked() {
        s.lyric_timing_offset = 0.0;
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
    // `#playlist-panel { top:78px; left:32px; width:340px;
    // max-height:calc(100vh - 120px); padding:18px; radius:20px }`
    // (`index.css:14347`).
    let rect = Rect::from_min_size(
        Pos2::new(full.left() + 32.0, full.top() + 78.0),
        Vec2::new(340.0, full.height() - 120.0),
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
    // The dashboard is egui-drawn (no backdrop to refract): any frame that
    // still has it behind must use the opaque fallback, not only mid-state.
    // Liquid glass even over the egui dashboard: a frosted dark sheet with a
    // white sheen and hairline rims (lighter than the player bar/search).
    glass(
        s,
        rect,
        20.0,
        [0.047, 0.047, 0.07, 0.56 * mix],
        1.4,
        1.0,
        0.0,
        40.0,
        mix,
    );
    // `.panel-glass-bg` rollback: rgba(0,0,0,.90) under blur(22px). The
    // blur is not reproducible over egui content, so the black is dense
    // enough that the dashboard behind only ghosts faintly.
    panel(
        painter,
        rect,
        20,
        Color32::from_rgba_unmultiplied(0, 0, 0, (230.0 * mix) as u8),
    );
    rounded_gradient(painter, rect, 20, |p| {
        let tx = ((p.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
        let ty = ((p.y - rect.top()) / rect.height()).clamp(0.0, 1.0);
        let v = 12.0 - 7.0 * (0.6 * tx + ty);
        white_a(v.clamp(0.0, 255.0) as u8)
    });
    radial_glow(
        painter,
        Pos2::new(rect.left() + rect.width() * 0.08, rect.top() + rect.height() * 0.04),
        rect.width() * 0.34,
        Color32::from_rgba_unmultiplied(0, 245, 212, (8.0 * mix) as u8),
    );
    painter.rect_stroke(
        rect,
        corner(20),
        Stroke::new(1.0, white_a((34.0 * mix) as u8)),
        StrokeKind::Inside,
    );
    painter.line_segment(
        [
            Pos2::new(rect.left() + 20.0, rect.top() + 0.5),
            Pos2::new(rect.right() - 20.0, rect.top() + 0.5),
        ],
        Stroke::new(1.0, white_a((22.0 * mix) as u8)),
    );
    // `.playlist-panel-sticky`: sticky header at `top:-18`, margin
    // `-18 -18 12`, padding `18 18 10`, radius `20 20 15 15`, own gradient
    // over `blur(38px) saturate(1.34) brightness(1.06)`, accent hairline
    // (`index.css:14432`).
    let sticky = Rect::from_min_size(rect.min, Vec2::new(rect.width(), 92.0));
    glass(s, sticky, 20.0, [0.055, 0.063, 0.078, 0.94 * mix], 1.34, 1.06, 0.6, 38.0, mix);
    painter.rect_filled(sticky, corner(20), Color32::from_rgba_unmultiplied(12, 14, 18, (240.0 * mix) as u8));
    painter.rect_stroke(sticky, corner(20), Stroke::new(1.0, white_a((23.0 * mix) as u8)), StrokeKind::Inside);
    painter.line_segment(
        [
            Pos2::new(sticky.left() + 14.0, sticky.bottom() - 0.5),
            Pos2::new(sticky.right() - 14.0, sticky.bottom() - 0.5),
        ],
        Stroke::new(1.0, white_a((56.0 * mix) as u8)),
    );
    text_l(painter, Pos2::new(rect.left() + 18.0, rect.top() + 26.0), "歌单 / 队列", 14.0, ink());
    text_l(painter, Pos2::new(rect.left() + 18.0, rect.top() + 46.0), "QUEUE · 点击面板外关闭", 9.0, white_a(122));
    // `#playlist-pin-btn` (30×30) + `随机` in `.queue-head-act` gap 6.
    let shuffle = Rect::from_min_size(Pos2::new(rect.right() - 18.0 - 58.0, rect.top() + 16.0), Vec2::new(58.0, 24.0));
    let pin = Rect::from_min_size(Pos2::new(shuffle.left() - 36.0, rect.top() + 13.0), Vec2::new(30.0, 30.0));
    let pin_resp = interact(ui, pin, "playlist-pin", Sense::click());
    let pin_h = hover_amount(ui, &pin_resp);
    if pin_resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    painter.rect_filled(
        pin,
        corner(8),
        if s.playlist_pinned {
            Color32::from_rgba_unmultiplied(0, 245, 212, 26)
        } else {
            white_a((14.0 * pin_h) as u8)
        },
    );
    painter.rect_stroke(
        pin,
        corner(8),
        Stroke::new(
            1.0,
            if s.playlist_pinned {
                Color32::from_rgba_unmultiplied(0, 245, 212, 97)
            } else {
                white_a(20)
            },
        ),
        StrokeKind::Inside,
    );
    // Pin glyph.
    let pc = pin.center();
    let pcol = if s.playlist_pinned { Color32::WHITE } else { lerp_color(white_a(140), Color32::WHITE, pin_h) };
    painter.line_segment([pc + Vec2::new(2.0, -5.0), pc + Vec2::new(5.0, -2.0)], Stroke::new(1.4, pcol));
    painter.line_segment([pc + Vec2::new(-3.0, 4.0), pc + Vec2::new(0.0, 7.0)], Stroke::new(1.4, pcol));
    painter.line_segment([pc + Vec2::new(2.0, -5.0), pc + Vec2::new(-1.0, 0.0)], Stroke::new(1.4, pcol));
    painter.line_segment([pc + Vec2::new(0.0, 7.0), pc + Vec2::new(-4.0, 8.0)], Stroke::new(1.4, pcol));
    if pin_resp.clicked() {
        s.playlist_pinned = !s.playlist_pinned;
        s.toast(if s.playlist_pinned { "歌单常开" } else { "歌单恢复自动隐藏" });
    }
    if pill(ui, painter, shuffle, "随机", "playlist-shuffle", false, true).clicked() {
        // Really reorder the queue (original `reorderQueueForShufflePlayback-
        // Order`): the app shuffles the rows and the provider track list in
        // lockstep so playback indices stay aligned.
        s.queue_shuffle_request = true;
        s.toast("已随机排序队列");
    }
    // `.panel-tab`: padding `6 12`, r999, 11px; active mint `.10` + border
    // `.34` (`index.css:14511`).
    let tabs = ["当前队列", "我的歌单", "我的播客"];
    let mut tx = rect.left() + 18.0;
    for (i, tab) in tabs.iter().enumerate() {
        let w = painter
            .layout_no_wrap(tab.to_string(), FontId::proportional(11.0), ink())
            .size()
            .x
            + 24.0;
        let r = Rect::from_min_size(Pos2::new(tx, rect.top() + 64.0), Vec2::new(w, 28.0));
        tx += w + 8.0;
        let resp = interact(ui, r, &format!("playlist-tab-{i}"), Sense::click());
        let h = hover_amount(ui, &resp);
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let active = s.playlist_tab == i;
        painter.rect_filled(
            r,
            corner(14),
            if active {
                Color32::from_rgba_unmultiplied(0, 245, 212, 26)
            } else {
                lerp_color(white_a(8), white_a(16), h)
            },
        );
        painter.rect_stroke(
            r,
            corner(14),
            Stroke::new(
                1.0,
                if active {
                    Color32::from_rgba_unmultiplied(0, 245, 212, 87)
                } else {
                    white_a(26)
                },
            ),
            StrokeKind::Inside,
        );
        text_c(
            painter,
            r.center(),
            tab,
            11.0,
            if active {
                Color32::from_rgb(234, 255, 251)
            } else {
                lerp_color(white_a(140), Color32::WHITE, h)
            },
        );
        if resp.clicked() {
            s.playlist_tab = i;
            s.playlist_scroll = 0.0;
            s.playlist_scroll_target = 0.0;
            if i == 1 {
                // 我的歌单: pull the signed-in account's playlists.
                s.playlists_request = true;
            }
        }
    }
    // `.queue-toolbar`: sticky at `top:82px`, margin `0 -4px 8px`, padding
    // `7px 4px 6px`, radius 12, gradient over blur (`index.css:14742`).
    let list_top = rect.top() + 158.0;
    let chip_y = rect.top() + 106.0;
    let toolbar = Rect::from_min_size(
        Pos2::new(rect.left() + 14.0, chip_y - 7.0),
        Vec2::new(rect.width() - 28.0, 40.0),
    );
    glass(s, toolbar, 12.0, [0.043, 0.051, 0.070, 0.88 * mix], 1.2, 1.0, 0.4, 20.0, mix);
    painter.rect_filled(toolbar, corner(12), Color32::from_rgba_unmultiplied(8, 10, 14, (224.0 * mix) as u8));
    painter.rect_stroke(toolbar, corner(12), Stroke::new(1.0, white_a((19.0 * mix) as u8)), StrokeKind::Inside);
    // Toolbar per tab (`index.html:1133-1165`): the queue tab shows the play
    // mode + 切换模式/清空; 我的歌单 shows the platform-mix chip + 刷新.
    let chip_label = if s.playlist_tab == 1 {
        "内置歌单可混合全部平台".to_string()
    } else if s.playlist_tab == 2 {
        "收藏 / 创建 / 喜欢".to_string()
    } else {
        match s.play_mode {
            1 => "随机播放",
            2 => "单曲循环",
            _ => "顺序循环",
        }
        .to_string()
    };
    let chip_w = painter
        .layout_no_wrap(chip_label.clone(), FontId::proportional(10.5), ink())
        .size()
        .x
        + 20.0;
    let chip_rect = Rect::from_min_size(
        Pos2::new(rect.left() + 18.0, chip_y),
        Vec2::new(chip_w, 26.0),
    );
    painter.rect_filled(chip_rect, corner(13), white_a(8));
    painter.rect_stroke(chip_rect, corner(13), Stroke::new(1.0, white_a(26)), StrokeKind::Inside);
    text_c(
        painter,
        chip_rect.center(),
        chip_label,
        10.5,
        white_a(166),
    );
    if s.playlist_tab == 0 {
        let mode_btn = Rect::from_min_size(Pos2::new(rect.right() - 18.0 - 58.0 - 66.0, chip_y), Vec2::new(58.0, 26.0));
        let clear_btn = Rect::from_min_size(Pos2::new(rect.right() - 18.0 - 58.0, chip_y), Vec2::new(58.0, 26.0));
        if pill(ui, painter, mode_btn, "切换模式", "queue-mode", false, true).clicked() {
            s.play_mode = (s.play_mode + 1) % 3;
        }
        if pill(ui, painter, clear_btn, "清空", "queue-clear", false, true).clicked() {
            s.queue_clear_request = true;
        }
    } else if s.playlist_tab == 1 {
        let refresh = Rect::from_min_size(Pos2::new(rect.right() - 18.0 - 58.0, chip_y), Vec2::new(58.0, 26.0));
        if pill(ui, painter, refresh, "刷新", "pl-refresh", false, true).clicked() {
            s.playlists_request = true;
            s.toast("正在刷新歌单…");
        }
    }
    if s.playlist_tab == 2 {
        text_c(painter, Pos2::new(rect.center().x, list_top + 60.0), "登录后显示我的播客", 12.0, muted());
        return;
    }
    // 我的歌单: grouped by provider, clicking a card expands its songs inline
    // (`06-lyrics/02-playlist-detail.js:645-695, 282-306`). The expanded card
    // stays in the list and the detail block follows it; the remaining groups
    // continue below.
    if s.playlist_tab == 1 {
        if s.shelf.playlists.is_empty() {
            let signed_in = s.login_ok || s.account_nickname.is_some();
            text_c(
                painter,
                Pos2::new(rect.center().x, list_top + 46.0),
                if signed_in {
                    "正在同步我的歌单…"
                } else {
                    "登录后同步你的歌单"
                },
                12.0,
                muted(),
            );
            return;
        }
        const GROUPS: [(&str, &str); 6] = [
            ("MR", "MINERADIO 内置歌单"),
            ("NE", "网易云歌单"),
            ("QQ", "QQ 音乐歌单"),
            ("KG", "酷狗音乐歌单"),
            ("QS", "汽水音乐歌单"),
            ("SP", "Spotify 歌单"),
        ];
        let playlists = s.shelf.playlists.clone();
        let tracks = s.shelf.tracks.clone();
        let detail = s.shelf.detail.filter(|d| *d < playlists.len());
        let detail_h = 154.0 + tracks.len().max(1) as f32 * 56.0;
        // Content height mirrors the draw loop (label 31, card 69).
        let mut content_h = 0.0f32;
        let mut known = false;
        for (tag, _) in GROUPS {
            let n = playlists.iter().filter(|p| p.source == tag).count();
            if n == 0 {
                continue;
            }
            known = true;
            content_h += 31.0 + n as f32 * 69.0;
            if let Some(di) = detail {
                if playlists[di].source == tag {
                    content_h += detail_h;
                }
            }
        }
        if !known {
            content_h = playlists.len() as f32 * 69.0;
        }
        let list_bottom = rect.bottom() - 18.0;
        let max_scroll = (content_h - (list_bottom - list_top)).max(0.0);
        if rect.contains(ui.input(|i| i.pointer.hover_pos()).unwrap_or(Pos2::new(-1.0, -1.0))) {
            let dy = ui.input(|i| i.smooth_scroll_delta.y);
            if dy.abs() > 0.01 {
                s.playlist_scroll_target =
                    (s.playlist_scroll_target - dy * 0.7).clamp(0.0, max_scroll);
            }
        }
        s.playlist_scroll_target = s.playlist_scroll_target.clamp(0.0, max_scroll);
        let pdt = anim::frame_dt(ui);
        s.playlist_scroll +=
            (s.playlist_scroll_target - s.playlist_scroll) * (1.0 - (-pdt / 0.2 * 2.4).exp());
        if (s.playlist_scroll_target - s.playlist_scroll).abs() < 0.4 {
            s.playlist_scroll = s.playlist_scroll_target;
        }
        s.playlist_scroll = s.playlist_scroll.clamp(0.0, max_scroll);
        let list_clip = Rect::from_min_max(
            Pos2::new(rect.left() + 10.0, list_top),
            Pos2::new(rect.right() - 10.0, list_bottom),
        );
        let outer = painter;
        let pc = outer.with_clip_rect(list_clip.intersect(outer.clip_rect()));
        let painter = &pc;
        let mut y = list_top - s.playlist_scroll;
        for (tag, label) in GROUPS {
            let members: Vec<usize> = playlists
                .iter()
                .enumerate()
                .filter(|(_, p)| p.source == tag)
                .map(|(i, _)| i)
                .collect();
            if members.is_empty() {
                continue;
            }
            if y + 31.0 > list_top && y < list_bottom {
                text_l(
                    painter,
                    Pos2::new(rect.left() + 14.0, y + 16.0),
                    label,
                    10.0,
                    Color32::from_rgba_unmultiplied(0, 245, 212, 128),
                );
            }
            y += 31.0;
            for i in members {
                let pl = playlists[i].clone();
                let expanded = detail == Some(i);
                if y + 62.0 < list_top {
                    y += 69.0;
                    continue;
                }
                if y > list_bottom {
                    break;
                }
                let row = Rect::from_min_size(
                    Pos2::new(rect.left() + 10.0, y),
                    Vec2::new(rect.width() - 20.0, 62.0),
                );
                let resp = interact(ui, row, &format!("playlist-row-{i}"), Sense::click());
                let rh = hover_anim(ui, &resp, HOVER_ROW_S);
                let radius = egui::CornerRadius {
                    nw: 13,
                    ne: 13,
                    sw: if expanded { 6 } else { 13 },
                    se: if expanded { 6 } else { 13 },
                };
                painter.rect_filled(
                    row,
                    radius,
                    if expanded {
                        Color32::from_rgba_unmultiplied(0, 245, 212, 15)
                    } else {
                        lerp_color(white_a(6), white_a(14), rh)
                    },
                );
                painter.rect_stroke(
                    row,
                    radius,
                    Stroke::new(
                        1.0,
                        if expanded {
                            Color32::from_rgba_unmultiplied(0, 245, 212, 82)
                        } else {
                            white_a(10)
                        },
                    ),
                    StrokeKind::Inside,
                );
                if expanded {
                    painter.rect_filled(
                        Rect::from_min_size(
                            Pos2::new(row.left(), row.top() + 6.0),
                            Vec2::new(3.0, row.height() - 12.0),
                        ),
                        corner(2),
                        Color32::from_rgba_unmultiplied(0, 245, 212, 209),
                    );
                }
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                let art = Rect::from_min_size(
                    Pos2::new(row.left() + 9.0, row.center().y - 22.0),
                    Vec2::splat(44.0),
                );
                let demo = DemoTrack {
                    title: pl.name.clone(),
                    artist: String::new(),
                    album: String::new(),
                    duration: pl.count,
                    hue: pl.hue,
                    source: pl.source,
                    cover_url: pl.cover_url.clone(),
                };
                track_art(ui, painter, s, art, &demo, 8);
                let name = truncate(&pl.name, row.width() - 110.0, 12.0);
                let name_w = painter
                    .layout_no_wrap(name.clone(), FontId::proportional(12.0), ink())
                    .size()
                    .x;
                text_l(
                    painter,
                    Pos2::new(art.right() + 10.0, row.center().y - 9.0),
                    name,
                    12.0,
                    ink(),
                );
                let chip = Rect::from_min_size(
                    Pos2::new(art.right() + 10.0 + name_w + 6.0, row.center().y - 16.0),
                    Vec2::new(22.0, 13.0),
                );
                painter.rect_filled(chip, corner(3), white_a(16));
                text_c(painter, chip.center(), pl.source, 7.5, source_color(pl.source));
                let creator = if pl.creator.is_empty() {
                    "我"
                } else {
                    pl.creator.as_str()
                };
                text_l(
                    painter,
                    Pos2::new(art.right() + 10.0, row.center().y + 9.0),
                    truncate(&format!("{} 首 · {}", pl.count, creator), row.width() - 110.0, 10.0),
                    10.0,
                    muted(),
                );
                if resp.clicked() {
                    if expanded {
                        s.shelf.detail = None;
                        s.shelf.detail_id = None;
                    } else {
                        s.shelf.detail = Some(i);
                        s.shelf.detail_id = Some(pl.id.clone());
                        s.shelf.load_playlist = Some(pl.id.clone());
                        s.shelf.detail_error = false;
                    }
                }
                y += 69.0;
                if expanded {
                    let block = Rect::from_min_size(
                        Pos2::new(rect.left() + 10.0, y),
                        Vec2::new(rect.width() - 20.0, detail_h),
                    );
                    let dr = egui::CornerRadius {
                        nw: 0,
                        ne: 0,
                        sw: 15,
                        se: 15,
                    };
                    painter.rect_filled(block, dr, Color32::from_rgba_unmultiplied(0, 245, 212, 7));
                    painter.rect_stroke(
                        block,
                        dr,
                        Stroke::new(1.0, Color32::from_rgba_unmultiplied(0, 245, 212, 46)),
                        StrokeKind::Inside,
                    );
                    let art = Rect::from_min_size(
                        Pos2::new(block.left() + 10.0, block.top() + 8.0),
                        Vec2::splat(48.0),
                    );
                    track_art(ui, painter, s, art, &demo, 10);
                    text_l(
                        painter,
                        Pos2::new(art.right() + 10.0, block.top() + 20.0),
                        truncate(&pl.name, block.width() - 110.0, 13.0),
                        13.0,
                        ink(),
                    );
                    text_l(
                        painter,
                        Pos2::new(art.right() + 10.0, block.top() + 40.0),
                        format!("{} 首 · {}", pl.count, creator),
                        10.0,
                        muted(),
                    );
                    text_r(
                        painter,
                        Pos2::new(block.right() - 10.0, block.top() + 20.0),
                        format!("{}", tracks.len()),
                        10.0,
                        muted(),
                    );
                    let play = Rect::from_min_size(
                        Pos2::new(block.left() + 10.0, block.top() + 62.0),
                        Vec2::new(98.0, 30.0),
                    );
                    if modal_button(ui, painter, play, "播放歌单", &format!("pl-play-{i}"), true) {
                        s.shelf.play_track = Some(0);
                    }
                    let to_top = Rect::from_min_size(
                        Pos2::new(block.left() + 116.0, block.top() + 62.0),
                        Vec2::new(82.0, 30.0),
                    );
                    if modal_button(ui, painter, to_top, "回到顶部", &format!("pl-top-{i}"), false) {
                        s.playlist_scroll_target = 0.0;
                    }
                    let mut ry = block.top() + 104.0;
                    if tracks.is_empty() {
                        text_c(
                            painter,
                            Pos2::new(block.center().x, ry + 24.0),
                            "正在载入首批歌曲…",
                            11.0,
                            muted(),
                        );
                    } else {
                        for (k, t) in tracks.iter().enumerate() {
                            if ry + 50.0 > list_bottom {
                                break;
                            }
                            if ry + 50.0 < list_top {
                                ry += 56.0;
                                continue;
                            }
                            let r = Rect::from_min_size(
                                Pos2::new(block.left() + 6.0, ry),
                                Vec2::new(block.width() - 12.0, 50.0),
                            );
                            let rr = interact(ui, r, &format!("pl-song-{i}-{k}"), Sense::click());
                            let rh = hover_anim(ui, &rr, HOVER_ROW_S);
                            painter.rect_filled(r, corner(10), lerp_color(white_a(5), white_a(12), rh));
                            painter.rect_stroke(
                                r,
                                corner(10),
                                Stroke::new(1.0, white_a(9)),
                                StrokeKind::Inside,
                            );
                            if rr.hovered() {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            let a = Rect::from_min_size(
                                Pos2::new(r.left() + 7.0, r.center().y - 17.0),
                                Vec2::splat(34.0),
                            );
                            let song = DemoTrack {
                                title: t.title.clone(),
                                artist: t.artist.clone(),
                                album: String::new(),
                                duration: t.duration,
                                hue: (pl.hue + k as f32 * 0.05).fract(),
                                source: pl.source,
                                cover_url: t.cover_url.clone(),
                            };
                            track_art(ui, painter, s, a, &song, 7);
                            text_l(
                                painter,
                                Pos2::new(a.right() + 9.0, r.center().y - 8.0),
                                truncate(&t.title, r.width() - 72.0, 11.5),
                                11.5,
                                ink(),
                            );
                            text_l(
                                painter,
                                Pos2::new(a.right() + 9.0, r.center().y + 9.0),
                                truncate(&t.artist, r.width() - 72.0, 10.0),
                                10.0,
                                white_a(107),
                            );
                            if rr.clicked() {
                                s.shelf.play_track = Some(k);
                            }
                            ry += 56.0;
                        }
                    }
                    let footer = if s.shelf.detail_error {
                        "歌单加载失败".to_string()
                    } else if tracks.is_empty() {
                        "正在预载后续歌曲".to_string()
                    } else {
                        format!("已加载全部 {} 首", tracks.len())
                    };
                    text_c(
                        painter,
                        Pos2::new(block.center().x, block.bottom() - 18.0),
                        footer,
                        10.0,
                        muted(),
                    );
                    y += detail_h;
                }
            }
        }
        return;
    }
    if s.playlist_tab == 0 {
        // `.queue-item`: padding 8, gap 10, radius 10,
        // `rgba(255,255,255,.025)` + `.04` border, active mint `.075`/`.34`;
        // 38px cover r6; `.queue-list` gap 6 (`index.css:14591-14620`).
        let stagger_age = (s.now - s.playlist_rows_at).max(0.0) as f32;
        let mut y = list_top;
        for (i, track) in s.queue.clone().iter().enumerate() {
            let t = ((stagger_age - i as f32 * 0.010) / 0.20).clamp(0.0, 1.0);
            let st = if i < 16 { anim::ease_out_cubic(t) } else { 1.0 };
            let row = Rect::from_min_size(
                Pos2::new(rect.left() + 18.0 - 8.0 * (1.0 - st), y + 6.0 * (1.0 - st)),
                Vec2::new(rect.width() - 36.0, 56.0),
            );
            let resp = interact(ui, row, &format!("queue-row-{i}"), Sense::click());
            let rh = hover_anim(ui, &resp, HOVER_ROW_S);
            if s.active == i {
                painter.rect_filled(row, corner(10), Color32::from_rgba_unmultiplied(0, 245, 212, 19));
                painter.rect_stroke(row, corner(10), Stroke::new(1.0, Color32::from_rgba_unmultiplied(0, 245, 212, 87)), StrokeKind::Inside);
            } else {
                painter.rect_filled(row, corner(10), lerp_color(white_a(6), white_a(13), rh));
                painter.rect_stroke(row, corner(10), Stroke::new(1.0, white_a(10)), StrokeKind::Inside);
            }
            if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            let art = Rect::from_min_size(Pos2::new(row.left() + 8.0, row.center().y - 19.0), Vec2::splat(38.0));
            track_art(ui, painter, s, art, track, 6);
            text_l(
                painter,
                Pos2::new(art.right() + 10.0, row.center().y - 9.0),
                truncate(&track.title, row.width() - 130.0, 12.5),
                12.5,
                ink(),
            );
            text_l(painter, Pos2::new(art.right() + 10.0, row.center().y + 7.0), truncate(&track.artist, row.width() - 130.0, 10.5), 10.5, white_a(107));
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
    // The dashboard is egui-drawn (no backdrop to refract): any frame that
    // still has it behind must use the opaque fallback, not only mid-state.
    let over_dashboard = s.home || s.home_mix.value() > 0.05;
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

    // `.fx-console-toolbar` search row: 22px icon + input + two 27px tool
    // buttons, min-height 34, radius 11 (`index.css:16984-17060`).
    let search_row = Rect::from_min_size(
        Pos2::new(rect.left() + 16.0, rect.top() + 58.0),
        Vec2::new(rect.width() - 32.0, 34.0),
    );
    painter.rect_filled(search_row, corner(11), white_a(6));
    painter.rect_stroke(search_row, corner(11), Stroke::new(1.0, white_a(18)), StrokeKind::Inside);
    text_c(painter, Pos2::new(search_row.left() + 15.0, search_row.center().y), "⌕", 17.0, white_a(112));
    let edit = Rect::from_min_max(
        Pos2::new(search_row.left() + 28.0, search_row.top() + 4.0),
        Pos2::new(search_row.right() - 110.0, search_row.bottom() - 4.0),
    );
    let search_resp = ui.put(
        edit,
        egui::TextEdit::singleline(&mut s.fx_search)
            .frame(egui::Frame::default().fill(Color32::TRANSPARENT).inner_margin(egui::Margin::ZERO))
            .hint_text("搜索功能，如：粒子、缓存、歌词")
            .text_color(Color32::from_rgba_unmultiplied(255, 255, 255, 224))
            .font(FontId::proportional(11.5))
            .vertical_align(egui::Align::Center)
            .desired_width(edit.width()),
    );
    let _ = search_resp;
    let undo = Rect::from_min_size(
        Pos2::new(search_row.right() - 106.0, search_row.center().y - 13.5),
        Vec2::new(50.0, 27.0),
    );
    let history = Rect::from_min_size(
        Pos2::new(search_row.right() - 52.0, search_row.center().y - 13.5),
        Vec2::new(50.0, 27.0),
    );
    for (r, glyph, label, id) in [
        (undo, "↶", "撤销", "fx-undo"),
        (history, "◷", "历史", "fx-history"),
    ] {
        let resp = interact(ui, r, id, Sense::click());
        let h = hover_amount(ui, &resp);
        painter.rect_filled(r, corner(8), lerp_color(white_a(8), white_a(18), h));
        painter.rect_stroke(r, corner(8), Stroke::new(1.0, white_a(20)), StrokeKind::Inside);
        text_c(painter, r.center(), format!("{glyph} {label}"), 9.5, white_a(140));
    }
    // `.fx-panel-tabs`: a 6-column grid, padding 5, radius 14,
    // `rgba(0,0,0,.50)` over blur 18, gap 5; buttons height 30 r10 11px/700,
    // active white on accent `.15` (`index.css:16324-16363`).
    let tabs = ["常用", "界面", "歌词", "动效", "歌单架", "系统"];
    let track = Rect::from_min_size(
        Pos2::new(rect.left() + 16.0, rect.top() + 100.0),
        Vec2::new(rect.width() - 32.0, 40.0),
    );
    painter.rect_filled(track, corner(14), Color32::from_rgba_unmultiplied(0, 0, 0, (128.0 * mix) as u8));
    painter.rect_stroke(track, corner(14), Stroke::new(1.0, white_a(19)), StrokeKind::Inside);
    let tab_w = (track.width() - 10.0 - 5.0 * 5.0) / 6.0;
    for (i, tab) in tabs.iter().enumerate() {
        let r = Rect::from_min_size(
            Pos2::new(track.left() + 5.0 + i as f32 * (tab_w + 5.0), track.top() + 5.0),
            Vec2::new(tab_w, 30.0),
        );
        let resp = interact(ui, r, &format!("fx-tab-{i}"), Sense::click());
        let h = hover_amount(ui, &resp);
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let active = s.fx_tab == i;
        if active {
            painter.rect_filled(r, corner(10), Color32::from_rgba_unmultiplied(0, 245, 212, 38));
            painter.rect_stroke(r, corner(10), Stroke::new(1.0, Color32::from_rgba_unmultiplied(0, 245, 212, 61)), StrokeKind::Inside);
        } else if h > 0.005 {
            painter.rect_filled(r, corner(10), white_a((14.0 * h) as u8));
        }
        text_c(
            painter,
            r.center(),
            tab,
            11.0,
            if active {
                Color32::WHITE
            } else {
                lerp_color(Color32::from_rgba_unmultiplied(255, 255, 255, 133), Color32::WHITE, h)
            },
        );
        if resp.clicked() {
            s.fx_tab = i;
        }
    }
    let sep_y = rect.top() + 152.0;
    painter.line_segment(
        [Pos2::new(rect.left() + 18.0, sep_y), Pos2::new(rect.right() - 18.0, sep_y)],
        Stroke::new(1.0, white_a(14)),
    );

    // `#fx-panel { overflow-y:auto }`: the wheel scrolls the tab body.
    if s.fx_scroll_tab != s.fx_tab {
        s.fx_scroll_tab = s.fx_tab;
        s.fx_scroll = 0.0;
    }
    let body = Rect::from_min_max(
        Pos2::new(rect.left() + 18.0, sep_y + 12.0),
        Pos2::new(rect.right() - 18.0, rect.bottom() - 16.0),
    );
    if body.contains(ui.input(|i| i.pointer.hover_pos()).unwrap_or(Pos2::new(-1.0, -1.0))) {
        let dy = ui.input(|i| i.smooth_scroll_delta.y);
        if dy.abs() > 0.01 {
            s.fx_scroll = (s.fx_scroll - dy * 0.6).max(0.0);
        }
    }
    let content = body.translate(Vec2::new(0.0, -s.fx_scroll));
    let painter = &painter.with_clip_rect(body.intersect(painter.clip_rect()));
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
    // `.preset-card { min-height: 94px; border-radius: 11px; border: 1.5px }
    // (`index.css:11888`).
    let ch = 94.0;
    let mut y = content.top();
    for (i, (name, sub, _hue)) in presets.iter().enumerate() {
        let preset_id = PRESET_ORDER[i];
        let col = i % cols;
        let row = i / cols;
        let r = Rect::from_min_size(
            Pos2::new(content.left() + col as f32 * (cw + 10.0), content.top() + row as f32 * (ch + 10.0)),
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
        let active = s.selected_preset == preset_id;
        painter.rect_filled(
            r,
            corner(11),
            if active {
                Color32::from_rgba_unmultiplied(0, 245, 212, 19)
            } else {
                lerp_color(white_a(6), white_a(13), hover)
            },
        );
        if active {
            // Active: mint border `.54` + outer ring `.22` + mint glow.
            painter.rect_stroke(r, corner(11), Stroke::new(1.5, Color32::from_rgba_unmultiplied(0, 245, 212, 138)), StrokeKind::Inside);
            painter.rect_stroke(r.expand(1.0), corner(12), Stroke::new(1.0, Color32::from_rgba_unmultiplied(0, 245, 212, 56)), StrokeKind::Outside);
        } else {
            painter.rect_stroke(
                r,
                corner(11),
                Stroke::new(1.5, white_a((20.0 + 30.0 * hover) as u8)),
                StrokeKind::Inside,
            );
        }
        // `.preset-card`: 24px icon top-right (`.pc-icon`, `.45`), name
        // 13px/700 `.92` and desc 10px `.44` bottom-aligned, padding 10
        // (`index.css:11920-11945`).
        let ic = Rect::from_min_size(Pos2::new(r.right() - 32.0, r.top() + 8.0), Vec2::splat(24.0));
        let icon_col = if active {
            home_accent()
        } else {
            white_a(115)
        };
        // Simple preset glyph: concentric rings / wave depending on index.
        match i % 4 {
            0 => {
                painter.circle_stroke(ic.center(), 7.0, Stroke::new(1.4, icon_col));
                painter.circle_stroke(ic.center(), 3.0, Stroke::new(1.4, icon_col));
            }
            1 => {
                for k in -1..=1 {
                    let y0 = ic.center().y + k as f32 * 4.0;
                    painter.line_segment(
                        [Pos2::new(ic.left() + 5.0, y0), Pos2::new(ic.right() - 5.0, y0)],
                        Stroke::new(1.4, icon_col),
                    );
                }
            }
            2 => {
                painter.circle_stroke(ic.center(), 7.0, Stroke::new(1.4, icon_col));
                painter.circle_filled(ic.center(), 1.6, icon_col);
            }
            _ => {
                painter.line_segment([ic.center() + Vec2::new(-7.0, 3.0), ic.center() + Vec2::new(7.0, -3.0)], Stroke::new(1.4, icon_col));
                painter.line_segment([ic.center() + Vec2::new(-7.0, -3.0), ic.center() + Vec2::new(7.0, 3.0)], Stroke::new(1.4, icon_col));
            }
        }
        text_l(painter, Pos2::new(r.left() + 10.0, r.bottom() - 30.0), truncate(name, r.width() - 20.0, 13.0), 13.0, if active { Color32::WHITE } else { white_a(235) });
        text_l(painter, Pos2::new(r.left() + 10.0, r.bottom() - 15.0), truncate(sub, r.width() - 20.0, 10.0), 10.0, white_a(112));
        if resp.clicked() {
            s.selected_preset = preset_id;
            s.toast(format!("已选择视觉预设：{name}"));
        }
        y += ch + 10.0;
        let _ = row;
    }

    // Live controls under the preset grid (常用 page).
    let controls_top = (y + 14.0).min(content.bottom() - 74.0);
    let mut cy = controls_top;
    fx_slider(ui, painter, content, &mut cy, "强度", &mut s.fx.intensity, (0.3, 1.6), "fx-intensity");
    fx_slider(ui, painter, content, &mut cy, "速度", &mut s.fx.speed, (0.2, 3.0), "fx-speed");

    // `.fx-actions` 恢复默认 at the bottom of the 常用 page
    // (`fxConsoleItem('.fx-actions', '恢复默认')`).
    let reset = Rect::from_min_size(
        Pos2::new(content.left(), (cy + 8.0).min(content.bottom() - 32.0)),
        Vec2::new(content.width(), 28.0),
    );
    if pill(ui, painter, reset, "恢复默认", "fx-reset", false, true).clicked() {
        s.fx = FxSettings::default();
        s.selected_preset = 0;
        s.toast("已恢复视觉默认参数");
    }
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
    if cy + 44.0 > content.bottom() {
        return false;
    }
    // `.fx-slider`: min-height 44, margin `8 0`, padding `9 10`, radius 12,
    // border `.06`, `rgba(255,255,255,.030)` (`index.css:12332`).
    let row = Rect::from_min_size(
        Pos2::new(content.left(), cy + 4.0),
        Vec2::new(content.width(), 40.0),
    );
    painter.rect_filled(row, corner(12), white_a(8));
    painter.rect_stroke(row, corner(12), Stroke::new(1.0, white_a(15)), StrokeKind::Inside);
    text_l(
        painter,
        Pos2::new(content.left() + 10.0, cy + 24.0),
        label,
        11.5,
        white_a(184),
    );
    let track = Rect::from_min_max(
        Pos2::new(content.left() + 104.0, cy + 21.0),
        Pos2::new(content.right() - 58.0, cy + 27.0),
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
        Pos2::new(content.right() - 10.0, cy + 24.0),
        shown,
        10.0,
        white_a(140),
    );
    *y += 48.0;
    changed
}

/// One `.fx-toggle` row: label on the left, a 34×18 switch on the right.
/// Advances `y` by 44 px (the original slider row pitch).
fn fx_toggle(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    content: Rect,
    y: &mut f32,
    label: &str,
    value: &mut bool,
    id: &str,
) -> bool {
    let cy = *y;
    if cy + 40.0 > content.bottom() {
        return false;
    }
    let row = Rect::from_min_size(
        Pos2::new(content.left(), cy + 2.0),
        Vec2::new(content.width(), 36.0),
    );
    let resp = interact(ui, row, id, Sense::click());
    let h = hover_amount(ui, &resp);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    painter.rect_filled(row, corner(10), lerp_color(white_a(6), white_a(13), h));
    text_l(painter, Pos2::new(row.left() + 10.0, row.center().y), label, 11.5, white_a(184));
    // `.fx-toggle` switch: 34×18 track, 14px knob.
    let track = Rect::from_center_size(Pos2::new(row.right() - 28.0, row.center().y), Vec2::new(34.0, 18.0));
    let on = *value;
    painter.rect_filled(
        track,
        corner(9),
        if on {
            Color32::from_rgba_unmultiplied(0, 245, 212, 138)
        } else {
            white_a(26)
        },
    );
    let knob_x = if on { track.right() - 10.0 } else { track.left() + 10.0 };
    painter.circle_filled(Pos2::new(knob_x, track.center().y), 7.0, if on { Color32::WHITE } else { white_a(200) });
    if resp.clicked() {
        *value = !*value;
        *y += 40.0;
        return true;
    }
    *y += 40.0;
    false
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
            if fx_toggle(ui, painter, content, &mut cy, "沉浸模式", &mut s.immersive, "fx-immersive") {
                s.toast(if s.immersive { "已进入沉浸模式" } else { "已退出沉浸模式" });
            }
        }
        2 => {
            // 歌词: offset + desktop overlay toggle.
            fx_slider(ui, painter, content, &mut cy, "歌词偏移", &mut s.lyric_timing_offset, (-5.0, 5.0), "fx-lyric-offset");
            cy += 6.0;
            fx_toggle(ui, painter, content, &mut cy, "桌面歌词", &mut s.desktop_lyrics, "fx-desktop-lyrics");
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
    // The remaining console rows of this tab (`FX_CONSOLE_LAYOUT` in
    // `07-fx/09-console-workspace.js`), rendered from the same data table so
    // every group / item of the original 189-entry console is present and
    // persists through `FxSettings::extra`.
    let group_list = FX_GROUPS[s.fx_tab.min(FX_GROUPS.len() - 1)];
    for (group_name, items) in group_list {
        if cy + 26.0 > content.bottom() {
            break;
        }
        // `.fx-section-label`: 10px / 700 / ls 1.2 uppercase mint `.56` with
        // a fading hairline to the right (`index.css:11857`).
        cy += 8.0;
        let label_rect = text_l(
            painter,
            Pos2::new(content.left(), cy + 8.0),
            *group_name,
            10.0,
            Color32::from_rgba_unmultiplied(0, 245, 212, 143),
        );
        painter.line_segment(
            [
                Pos2::new(label_rect.right() + 8.0, cy + 8.0),
                Pos2::new(content.right(), cy + 8.0),
            ],
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(0, 245, 212, 24)),
        );
        cy += 20.0;
        for &(label, kind) in items.iter() {
            if cy + 28.0 > content.bottom() {
                break;
            }
            // Labels repeat across tabs ("上下位置"…), so the persistence key
            // is scoped to the tab.
            let key = format!("{}-{label}", s.fx_tab);
            match kind {
                Kind::Slider => {
                    let id = format!("fx-extra-{key}");
                    let mut value = *s.fx.extra.get(&key).unwrap_or(&0.5);
                    fx_slider(ui, painter, content, &mut cy, label, &mut value, (0.0, 1.0), &id);
                    s.fx.extra.insert(key, value);
                }
                Kind::Toggle => {
                    let on = s.fx.extra.get(&key).copied().unwrap_or(1.0) > 0.5;
                    let r = Rect::from_min_size(
                        Pos2::new(content.left(), cy + 2.0),
                        Vec2::new(content.width(), 26.0),
                    );
                    let label_txt = format!("{label}：{}", if on { "开" } else { "关" });
                    if pill(ui, painter, r, &label_txt, &format!("fx-extra-{key}"), on, true).clicked() {
                        s.fx.extra.insert(key, if on { 0.0 } else { 1.0 });
                    }
                    cy += 30.0;
                }
                Kind::Color | Kind::Seg => {
                    // Colour wheels and segmented controls are not editable
                    // in the native console yet; show the row so the layout
                    // matches and persist a placeholder.
                    text_l(painter, Pos2::new(content.left(), cy + 12.0), label, 10.5, white_a(180));
                    let value = s.fx.extra.get(&key).copied().unwrap_or(0.5);
                    let track = Rect::from_min_max(
                        Pos2::new(content.left() + 88.0, cy + 9.0),
                        Pos2::new(content.right() - 52.0, cy + 15.0),
                    );
                    painter.rect_filled(track, corner(3), white_a(24));
                    painter.rect_filled(
                        Rect::from_min_max(track.min, Pos2::new(track.left() + track.width() * value, track.bottom())),
                        corner(3),
                        white_a(190),
                    );
                    cy += 32.0;
                }
            }
        }
    }
}

/// Console row kinds, mirroring `fxConsoleItem`'s control types.
#[derive(Clone, Copy)]
enum Kind {
    Slider,
    Toggle,
    Color,
    Seg,
}

/// The remaining FX-console rows per tab, transcribed from
/// `FX_CONSOLE_LAYOUT` (`07-fx/09-console-workspace.js`). Tabs: 0 常用
/// (presets + live sliders, drawn directly), 1 界面, 2 歌词, 3 动效, 4 歌单架,
/// 5 系统.
#[allow(clippy::type_complexity)]
const FX_GROUPS: [&[(&str, &[(&str, Kind)])]; 6] = [
    &[],
    &[
        ("背景媒体", &[
            ("背景透明度", Kind::Slider),
            ("裁切左右", Kind::Slider),
            ("裁切上下", Kind::Slider),
            ("裁切缩放", Kind::Slider),
        ]),
        ("玻璃与左栏", &[
            ("窗口背景透明", Kind::Slider),
            ("毛玻璃透明", Kind::Slider),
            ("左栏雾面", Kind::Slider),
            ("左栏遮挡", Kind::Slider),
            ("左栏唤出", Kind::Slider),
            ("左栏收起", Kind::Slider),
        ]),
    ],
    &[
        ("显示与翻译", &[
            ("显示行数", Kind::Slider),
            ("译文间距", Kind::Slider),
            ("译文字号", Kind::Slider),
            ("译文透明", Kind::Slider),
        ]),
        ("颜色与光效", &[
            ("溢光强度", Kind::Slider),
            ("亮底避光", Kind::Slider),
        ]),
        ("字体与排版", &[
            ("字间距", Kind::Slider),
            ("行距", Kind::Slider),
            ("字重", Kind::Slider),
            ("歌词大小", Kind::Slider),
            ("左右位置", Kind::Slider),
            ("上下位置", Kind::Slider),
            ("前后景深", Kind::Slider),
            ("上下旋转", Kind::Slider),
            ("左右旋转", Kind::Slider),
        ]),
        ("歌词动画", &[
            ("上下句清晰", Kind::Slider),
            ("上下句间距", Kind::Slider),
            ("边缘渐隐", Kind::Slider),
            ("动画柔顺", Kind::Slider),
        ]),
        ("桌面歌词", &[
            ("桌面歌词大小", Kind::Slider),
            ("桌面歌词透明度", Kind::Slider),
            ("桌面歌词高度", Kind::Slider),
        ]),
    ],
    &[
        ("粒子与光影", &[
            ("光晕强度", Kind::Slider),
        ]),
        ("音域地形", &[
            ("地面起伏", Kind::Slider),
            ("起伏速度", Kind::Slider),
            ("地形密度", Kind::Slider),
            ("地面范围", Kind::Slider),
            ("歌词避让", Kind::Slider),
            ("地面远近", Kind::Slider),
            ("地形自转", Kind::Slider),
            ("音域光强", Kind::Slider),
        ]),
        ("频谱响应", &[
            ("Kick 灵敏", Kind::Slider),
            ("范围起点", Kind::Slider),
            ("范围终点", Kind::Slider),
            ("触发阈值", Kind::Slider),
            ("触发力度", Kind::Slider),
            ("中心低频", Kind::Slider),
            ("低频重量", Kind::Slider),
            ("慢波流动", Kind::Slider),
            ("方向流", Kind::Slider),
            ("尖峰", Kind::Slider),
            ("闪光触发", Kind::Slider),
            ("边缘微闪", Kind::Slider),
            ("空气颗粒", Kind::Slider),
        ]),
        ("音域方块", &[
            ("方块数量", Kind::Slider),
            ("方块强度", Kind::Slider),
            ("方块小值", Kind::Slider),
            ("方块大值", Kind::Slider),
            ("方块速度", Kind::Slider),
        ]),
        ("音域回响 · WE", &[
            ("输入压制", Kind::Slider),
            ("音频响应", Kind::Slider),
            ("响应范围", Kind::Slider),
            ("中心高光", Kind::Slider),
        ]),
    ],
    &[
        ("外观与位置", &[
            ("歌单架大小", Kind::Slider),
            ("左右位置", Kind::Slider),
            ("上下位置", Kind::Slider),
            ("前后景深", Kind::Slider),
            ("侧向角度", Kind::Slider),
            ("整体透明度", Kind::Slider),
            ("背景透明度", Kind::Slider),
        ]),
        ("详情页位置", &[
            ("详情左右", Kind::Slider),
            ("详情上下", Kind::Slider),
            ("详情前后", Kind::Slider),
            ("详情大小", Kind::Slider),
            ("详情俯仰", Kind::Slider),
            ("详情侧旋", Kind::Slider),
            ("详情行间距", Kind::Slider),
        ]),
        ("详情页动画", &[
            ("展开秒数", Kind::Slider),
            ("关闭秒数", Kind::Slider),
            ("行入场秒数", Kind::Slider),
            ("展开位移", Kind::Slider),
            ("悬浮视差", Kind::Slider),
        ]),
        ("唤出动画", &[
            ("唤出秒数", Kind::Slider),
            ("收起秒数", Kind::Slider),
            ("唤出位移", Kind::Slider),
            ("卡片错层", Kind::Slider),
            ("唤出缩放", Kind::Slider),
            ("唤出视差", Kind::Slider),
            ("镜头进入速度", Kind::Slider),
            ("镜头离开速度", Kind::Slider),
        ]),
        ("摄像头交互", &[
            ("播放手势", Kind::Slider),
        ]),
    ],
    &[
        ("性能与后台", &[
            ("歌词实时边界", Kind::Toggle),
            ("上下句高清纹理", Kind::Toggle),
            ("全局歌词避光", Kind::Toggle),
            ("封面粒子避光", Kind::Toggle),
            ("直播后台保持", Kind::Toggle),
        ]),
        ("内存管理", &[
            ("自动压缩播放器", Kind::Toggle),
            ("后台触发压缩", Kind::Toggle),
            ("系统级定时释放", Kind::Toggle),
            ("需要时请求管理员", Kind::Toggle),
            ("系统释放范围", Kind::Seg),
            ("定时释放", Kind::Slider),
            ("占用阈值", Kind::Slider),
        ]),
        ("缓存与存储", &[
            ("本地缓存", Kind::Slider),
        ]),
    ],
];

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
    y += 26.0;
    // The rest of the 系统 tab (`启动与退出` / `播放输出` / `性能与后台` /
    // `内存管理` / `缓存与存储` / `实验功能`), same data-driven rows as the
    // other tabs.
    let mut cy = y + 6.0;
    for (group_name, items) in FX_GROUPS[5] {
        if cy + 26.0 > content.bottom() {
            break;
        }
        // `.fx-section-label`: 10px / 700 / ls 1.2 uppercase mint `.56` with
        // a fading hairline to the right (`index.css:11857`).
        cy += 8.0;
        let label_rect = text_l(
            painter,
            Pos2::new(content.left(), cy + 8.0),
            *group_name,
            10.0,
            Color32::from_rgba_unmultiplied(0, 245, 212, 143),
        );
        painter.line_segment(
            [
                Pos2::new(label_rect.right() + 8.0, cy + 8.0),
                Pos2::new(content.right(), cy + 8.0),
            ],
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(0, 245, 212, 24)),
        );
        cy += 20.0;
        for &(label, kind) in items.iter() {
            if cy + 28.0 > content.bottom() {
                break;
            }
            let key = format!("5-{label}");
            match kind {
                Kind::Slider => {
                    let id = format!("fx-extra-{key}");
                    let mut value = *s.fx.extra.get(&key).unwrap_or(&0.5);
                    fx_slider(ui, painter, content, &mut cy, label, &mut value, (0.0, 1.0), &id);
                    s.fx.extra.insert(key, value);
                }
                Kind::Toggle => {
                    let on = s.fx.extra.get(&key).copied().unwrap_or(1.0) > 0.5;
                    let r = Rect::from_min_size(
                        Pos2::new(content.left(), cy + 2.0),
                        Vec2::new(content.width(), 26.0),
                    );
                    let label_txt = format!("{label}：{}", if on { "开" } else { "关" });
                    if pill(ui, painter, r, &label_txt, &format!("fx-extra-{key}"), on, true).clicked() {
                        s.fx.extra.insert(key, if on { 0.0 } else { 1.0 });
                    }
                    cy += 30.0;
                }
                Kind::Color | Kind::Seg => {
                    text_l(painter, Pos2::new(content.left(), cy + 12.0), label, 10.5, white_a(180));
                    let value = s.fx.extra.get(&key).copied().unwrap_or(0.5);
                    let track = Rect::from_min_max(
                        Pos2::new(content.left() + 88.0, cy + 9.0),
                        Pos2::new(content.right() - 52.0, cy + 15.0),
                    );
                    painter.rect_filled(track, corner(3), white_a(24));
                    painter.rect_filled(
                        Rect::from_min_max(track.min, Pos2::new(track.left() + track.width() * value, track.bottom())),
                        corner(3),
                        white_a(190),
                    );
                    cy += 32.0;
                }
            }
        }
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
// track detail modal
// ---------------------------------------------------------------------------

/// Shared modal shell: mask + centred `.modal` card (gradient, champagne
/// border, radius 18, padding 32) with an 18px/500 title. Returns the card
/// rect and the fade mix, or `None` while closing.
fn modal_shell(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    full: Rect,
    open: bool,
    id: &str,
    title: &str,
    w: f32,
    h: f32,
) -> Option<(Rect, f32)> {
    let anim = ui.ctx().animate_bool_with_time_and_easing(
        egui::Id::new(("mineradio", id)),
        open,
        0.30,
        anim::ease_out_cubic,
    );
    if anim <= 0.01 {
        return None;
    }
    painter.rect_filled(full, corner(0), black_a((199.0 * anim) as u8));
    for i in 0..6 {
        let t = i as f32 / 5.0;
        painter.circle_filled(
            Pos2::new(full.center().x, full.center().y - full.height() * 0.02),
            full.height() * 0.34 * (1.0 - t),
            Color32::from_rgba_unmultiplied(244, 210, 138, (5.0 * (1.0 - t) * anim) as u8),
        );
    }
    let w = w.min(full.width() - 44.0);
    let h = h.min(full.height() - 44.0);
    let rect = Rect::from_center_size(
        full.center() + Vec2::new(0.0, 18.0 * (1.0 - anim)),
        Vec2::new(w, h) * (0.97 + 0.03 * anim),
    );
    let p = &painter_alpha(painter, anim);
    // Secondary cards share the login card's language: a soft drop shadow,
    // a 20px slate panel that lightens toward the top-left, a hairline rim
    // and a champagne seam under the title.
    for i in (1..=10).rev() {
        let t = i as f32 / 10.0;
        let grow = 2.0 + 20.0 * t;
        p.rect_filled(
            rect.expand(grow),
            corner((20.0 + grow) as u8),
            Color32::from_rgba_unmultiplied(0, 0, 0, (13.0 * (1.0 - t)) as u8),
        );
    }
    rounded_gradient(p, rect, 20, |pos| {
        let ty = ((pos.y - rect.top()) / rect.height()).clamp(0.0, 1.0);
        let tx = ((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
        let v = 27.0 - 13.0 * ty - 4.0 * tx;
        Color32::from_rgba_unmultiplied(
            v as u8,
            (v - 1.0).max(0.0) as u8,
            (v + 2.0) as u8,
            250,
        )
    });
    p.rect_stroke(
        rect,
        corner(20),
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 18)),
        StrokeKind::Inside,
    );
    p.line_segment(
        [
            Pos2::new(rect.left() + 20.0, rect.top() + 0.5),
            Pos2::new(rect.right() - 20.0, rect.top() + 0.5),
        ],
        Stroke::new(1.0, white_a(24)),
    );
    text_c_bold(
        p,
        Pos2::new(rect.center().x, rect.top() + 34.0),
        title,
        18.0,
        Color32::from_rgba_unmultiplied(255, 255, 255, 244),
    );
    p.line_segment(
        [
            Pos2::new(rect.left() + 28.0, rect.top() + 54.0),
            Pos2::new(rect.right() - 28.0, rect.top() + 54.0),
        ],
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(244, 210, 138, 22)),
    );
    Some((rect, anim))
}

/// One `.modal-btn` (padding 8 20, radius 8, 12.5px, border `.15`); `primary`
/// gets the mint fill (`index.css:9853-9880`).
fn modal_button(
    ui: &mut egui::Ui,
    p: &egui::Painter,
    rect: Rect,
    label: &str,
    id: &str,
    primary: bool,
) -> bool {
    let resp = interact(ui, rect, id, Sense::click());
    let h = hover_amount(ui, &resp);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if primary {
        // `.modal-btn.primary`: champagne `rgba(244,210,138,.14)` fill,
        // `.50` border, champagne text; hover `.24` (`index.css:9871`).
        p.rect_filled(
            rect,
            corner(8),
            lerp_color(
                Color32::from_rgba_unmultiplied(244, 210, 138, 36),
                Color32::from_rgba_unmultiplied(244, 210, 138, 61),
                h,
            ),
        );
        p.rect_stroke(rect, corner(8), Stroke::new(1.0, Color32::from_rgba_unmultiplied(244, 210, 138, 128)), StrokeKind::Inside);
        text_c(p, rect.center(), label, 12.5, champagne());
    } else {
        p.rect_filled(rect, corner(8), white_a((13.0 + 18.0 * h) as u8));
        p.rect_stroke(rect, corner(8), Stroke::new(1.0, white_a(38)), StrokeKind::Inside);
        text_c(p, rect.center(), label, 12.5, ink());
    }
    resp.clicked()
}

/// `#wallpaper-engine-modal` (`index.html:1700`): the Windows Wallpaper
/// Engine library browser. The native shell has no WE bridge yet, so the
/// dialog explains the state and offers manual-root hints.
fn draw_wallpaper_modal(ui: &mut egui::Ui, painter: &egui::Painter, s: &mut UiState, full: Rect) {
    let Some((rect, anim)) = modal_shell(ui, painter, full, s.wallpaper_modal_open, "wallpaper-modal-anim", "Wallpaper Engine", 640.0, 480.0) else {
        return;
    };
    s.hot_rects.push(rect);
    if outside_click(ui, full, rect, "wallpaper-modal") {
        s.wallpaper_modal_open = false;
    }
    let p = &painter_alpha(painter, anim);
    text_l(
        p,
        Pos2::new(rect.left() + 32.0, rect.top() + 72.0),
        "等待识别本机 Wallpaper Engine 库",
        12.0,
        ink(),
    );
    text_l(
        p,
        Pos2::new(rect.left() + 32.0, rect.top() + 94.0),
        if cfg!(windows) {
            "未找到 steamapps/common/wallpaper_engine。可在下方手动添加库目录。"
        } else {
            "当前平台不支持 Wallpaper Engine 库（仅 Windows）。"
        },
        10.5,
        muted(),
    );
    // Grid placeholder with 6 empty cards.
    let grid = Rect::from_min_size(Pos2::new(rect.left() + 32.0, rect.top() + 116.0), Vec2::new(rect.width() - 64.0, 260.0));
    for i in 0..6 {
        let col = i % 3;
        let row = i / 3;
        let w = (grid.width() - 20.0) / 3.0;
        let h = 120.0;
        let r = Rect::from_min_size(
            Pos2::new(grid.left() + col as f32 * (w + 10.0), grid.top() + row as f32 * (h + 10.0)),
            Vec2::new(w, h),
        );
        p.rect_filled(r, corner(12), white_a(6));
        p.rect_stroke(r, corner(12), Stroke::new(1.0, white_a(16)), StrokeKind::Inside);
        text_c(p, r.center(), "无壁纸", 10.5, white_a(80));
    }
    let by = rect.bottom() - 54.0;
    let close = Rect::from_min_size(Pos2::new(rect.right() - 32.0 - 96.0, by), Vec2::new(96.0, 34.0));
    if modal_button(ui, p, close, "关闭", "wallpaper-close", false) {
        s.wallpaper_modal_open = false;
    }
}

/// `#cover-crop-modal` (`index.html:1650`): 720px card, 312px crop stage with
/// a rule-of-thirds overlay, a 160px preview, 缩放 slider (1..3.2), and
/// 取消 / 使用封面 (`index.css:9881-9975`).
fn draw_cover_crop_modal(ui: &mut egui::Ui, painter: &egui::Painter, s: &mut UiState, full: Rect) {
    let Some((rect, anim)) = modal_shell(ui, painter, full, s.cover_crop_open, "cover-crop-modal-anim", "裁剪封面", 720.0, 520.0) else {
        return;
    };
    s.hot_rects.push(rect);
    if outside_click(ui, full, rect, "cover-crop-modal") {
        s.cover_crop_open = false;
    }
    let p = &painter_alpha(painter, anim);
    // `.cover-crop-layout`: `minmax(260px,312px) 1fr`, gap 24.
    let stage = Rect::from_min_size(
        Pos2::new(rect.left() + 28.0, rect.top() + 64.0),
        Vec2::splat(312.0),
    );
    p.rect_filled(stage, corner(16), Color32::from_rgb(7, 7, 10));
    p.rect_stroke(stage, corner(16), Stroke::new(1.0, white_a(20)), StrokeKind::Inside);
    if let Some(tex) = &s.cover_crop_texture {
        let side = stage.width() * s.cover_crop_zoom.clamp(1.0, 3.2);
        let img = Rect::from_center_size(stage.center(), Vec2::splat(side));
        let clipped = painter.with_clip_rect(stage.intersect(painter.clip_rect()));
        clipped.image(
            tex.id(),
            img,
            egui::Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
    } else {
        text_c(p, stage.center(), "尚未选择图片", 12.0, muted());
    }
    // `.cover-crop-stage::before`: rule-of-thirds grid at `.15` white.
    for t in [1.0f32 / 3.0, 2.0 / 3.0] {
        let x = stage.left() + stage.width() * t;
        let y = stage.top() + stage.height() * t;
        p.line_segment([Pos2::new(x, stage.top()), Pos2::new(x, stage.bottom())], Stroke::new(1.0, white_a(38)));
        p.line_segment([Pos2::new(stage.left(), y), Pos2::new(stage.right(), y)], Stroke::new(1.0, white_a(38)));
    }
    // Side: 160² preview + 缩放 slider.
    let side_x = stage.right() + 24.0;
    let preview = Rect::from_min_size(Pos2::new(side_x, stage.top()), Vec2::splat(160.0));
    p.rect_filled(preview, corner(12), Color32::from_rgb(7, 7, 10));
    p.rect_stroke(preview, corner(12), Stroke::new(1.0, white_a(20)), StrokeKind::Inside);
    if let Some(tex) = &s.cover_crop_texture {
        p.image(tex.id(), preview, egui::Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
    }
    // `.cover-zoom-control`: label + range 1..3.2.
    text_l(p, Pos2::new(side_x, stage.top() + 184.0), "缩放", 11.0, muted());
    let slider = Rect::from_min_max(
        Pos2::new(side_x + 36.0, stage.top() + 182.0),
        Pos2::new((rect.right() - 28.0).max(side_x + 160.0), stage.top() + 188.0),
    );
    p.rect_filled(slider, corner(3), white_a(24));
    let frac = ((s.cover_crop_zoom - 1.0) / 2.2).clamp(0.0, 1.0);
    p.rect_filled(
        Rect::from_min_max(slider.min, Pos2::new(slider.left() + slider.width() * frac, slider.bottom())),
        corner(3),
        white_a(190),
    );
    p.circle_filled(Pos2::new(slider.left() + slider.width() * frac, slider.center().y), 5.0, Color32::WHITE);
    let sresp = interact(ui, slider.expand2(Vec2::new(0.0, 8.0)), "cover-zoom", Sense::click_and_drag());
    if sresp.dragged() || sresp.clicked() {
        if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
            let t = ((pos.x - slider.left()) / slider.width().max(1.0)).clamp(0.0, 1.0);
            s.cover_crop_zoom = 1.0 + 2.2 * t;
        }
    }
    text_l(p, Pos2::new(side_x, stage.top() + 220.0), "拖动图片调整位置", 10.0, white_a(110));
    // 取消 / 使用封面.
    let by = rect.bottom() - 56.0;
    let cancel = Rect::from_min_size(Pos2::new(rect.right() - 28.0 - 96.0 - 10.0 - 96.0, by), Vec2::new(96.0, 34.0));
    let commit = Rect::from_min_size(Pos2::new(rect.right() - 28.0 - 96.0, by), Vec2::new(96.0, 34.0));
    if modal_button(ui, p, cancel, "取消", "cover-crop-cancel", false) {
        s.cover_crop_open = false;
        s.cover_crop_texture = None;
    }
    if modal_button(ui, p, commit, "使用封面", "cover-crop-commit", true) {
        s.cover_crop_open = false;
        s.cover_crop_commit_request = true;
    }
}

/// `#collect-modal` (`index.html:1747`): current track, a new-playlist input,
/// the built-in playlist list, 关闭.
fn draw_collect_modal(ui: &mut egui::Ui, painter: &egui::Painter, s: &mut UiState, full: Rect) {
    let Some((rect, anim)) = modal_shell(ui, painter, full, s.collect_modal_open, "collect-modal-anim", "收藏到歌单", 420.0, 460.0) else {
        return;
    };
    s.hot_rects.push(rect);
    if outside_click(ui, full, rect, "collect-modal") {
        s.collect_modal_open = false;
    }
    let p = &painter_alpha(painter, anim);
    let track = s.active_track().clone();
    // `.collect-current`: current track row with a 44px cover.
    let cur = Rect::from_min_size(Pos2::new(rect.left() + 32.0, rect.top() + 56.0), Vec2::new(rect.width() - 64.0, 56.0));
    p.rect_filled(cur, corner(12), white_a(8));
    p.rect_stroke(cur, corner(12), Stroke::new(1.0, white_a(15)), StrokeKind::Inside);
    let art = Rect::from_min_size(Pos2::new(cur.left() + 6.0, cur.center().y - 22.0), Vec2::splat(44.0));
    track_art(ui, p, s, art, &track, 8);
    text_l(p, Pos2::new(art.right() + 10.0, cur.center().y - 9.0), truncate(&track.title, cur.width() - 90.0, 12.5), 12.5, ink());
    text_l(p, Pos2::new(art.right() + 10.0, cur.center().y + 8.0), truncate(&track.artist, cur.width() - 90.0, 10.0), 10.0, muted());
    // `.collect-create`: text input + 创建内置.
    let input = Rect::from_min_size(Pos2::new(rect.left() + 32.0, rect.top() + 128.0), Vec2::new(rect.width() - 64.0 - 96.0, 34.0));
    p.rect_filled(input, corner(8), Color32::from_rgba_unmultiplied(255, 255, 255, 13));
    p.rect_stroke(input, corner(8), Stroke::new(1.0, white_a(26)), StrokeKind::Inside);
    let edit = egui::TextEdit::singleline(&mut s.collect_new_name)
        .frame(egui::Frame::default().fill(Color32::TRANSPARENT).inner_margin(egui::Margin::symmetric(10, 6)))
        .hint_text("新建 Mineradio 内置歌单")
        .text_color(ink())
        .font(FontId::proportional(12.0))
        .desired_width(input.width() - 20.0);
    ui.put(input.shrink2(Vec2::new(6.0, 4.0)), edit);
    let create = Rect::from_min_size(Pos2::new(input.right() + 8.0, input.top()), Vec2::new(88.0, 34.0));
    if modal_button(ui, p, create, "创建内置", "collect-create", true) && !s.collect_new_name.trim().is_empty() {
        s.toast(format!("已创建内置歌单：{}", s.collect_new_name.trim()));
        s.collect_new_name.clear();
    }
    // `.collect-list`: built-in playlists.
    let names = ["我的歌单", "你喜欢的歌曲重新上架", "6.30", "第二级", "第一级", "Burning Man"];
    let mut y = rect.top() + 176.0;
    for (i, name) in names.iter().enumerate() {
        if y + 40.0 > rect.bottom() - 64.0 {
            break;
        }
        let r = Rect::from_min_size(Pos2::new(rect.left() + 32.0, y), Vec2::new(rect.width() - 64.0, 38.0));
        let resp = interact(ui, r, &format!("collect-row-{i}"), Sense::click());
        let h = hover_amount(ui, &resp);
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        p.rect_filled(r, corner(8), lerp_color(white_a(5), white_a(14), h));
        text_l(p, Pos2::new(r.left() + 10.0, r.center().y), *name, 12.0, ink());
        text_r(p, Pos2::new(r.right() - 10.0, r.center().y), "收藏", 10.0, lerp_color(muted(), home_accent(), h));
        if resp.clicked() {
            s.toast(format!("已收藏到「{name}」"));
            s.collect_modal_open = false;
        }
        y += 40.0;
    }
    let close = Rect::from_min_size(Pos2::new(rect.center().x - 44.0, rect.bottom() - 48.0), Vec2::new(88.0, 32.0));
    if modal_button(ui, p, close, "关闭", "collect-close", false) {
        s.collect_modal_open = false;
    }
}

/// `#local-beat-modal` (`index.html:1762`): MR/DJ tabs, description, status,
/// 暂不分析 / 开始分析.
fn draw_local_beat_modal(ui: &mut egui::Ui, painter: &egui::Painter, s: &mut UiState, full: Rect) {
    let Some((rect, anim)) = modal_shell(ui, painter, full, s.local_beat_modal_open, "local-beat-modal-anim", "本地节奏分析", 460.0, 400.0) else {
        return;
    };
    s.hot_rects.push(rect);
    if outside_click(ui, full, rect, "local-beat-modal") {
        s.local_beat_modal_open = false;
    }
    let p = &painter_alpha(painter, anim);
    let track = s.active_track().clone();
    text_c(p, Pos2::new(rect.center().x, rect.top() + 64.0), truncate(&track.title, rect.width() - 80.0, 14.0), 14.0, ink());
    text_c(p, Pos2::new(rect.center().x, rect.top() + 84.0), "选择一种电影视角分析方式", 11.0, muted());
    // `.local-beat-tabs`: two cards (MR 分析 / DJ 分析).
    let tabs = [("MR 分析", "日常电影视角"), ("DJ 分析", "长混音/强节奏")];
    let bw = (rect.width() - 64.0 - 10.0) * 0.5;
    for (i, (title, sub)) in tabs.iter().enumerate() {
        let r = Rect::from_min_size(
            Pos2::new(rect.left() + 32.0 + i as f32 * (bw + 10.0), rect.top() + 104.0),
            Vec2::new(bw, 64.0),
        );
        let resp = interact(ui, r, &format!("local-beat-tab-{i}"), Sense::click());
        let h = hover_amount(ui, &resp);
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let active = s.local_beat_mode == i;
        p.rect_filled(
            r,
            corner(12),
            if active {
                Color32::from_rgba_unmultiplied(0, 245, 212, 26)
            } else {
                lerp_color(white_a(8), white_a(16), h)
            },
        );
        p.rect_stroke(
            r,
            corner(12),
            Stroke::new(
                1.0,
                if active {
                    Color32::from_rgba_unmultiplied(0, 245, 212, 87)
                } else {
                    white_a(26)
                },
            ),
            StrokeKind::Inside,
        );
        text_l(p, Pos2::new(r.left() + 14.0, r.top() + 22.0), *title, 13.0, if active { Color32::WHITE } else { ink() });
        text_l(p, Pos2::new(r.left() + 14.0, r.top() + 44.0), *sub, 10.0, muted());
        if resp.clicked() {
            s.local_beat_mode = i;
        }
    }
    text_l(
        p,
        Pos2::new(rect.left() + 32.0, rect.top() + 196.0),
        if s.local_beat_mode == 0 {
            "MR 分析：按电影视角提取鼓点、段落与镜头提示，适合日常播放。"
        } else {
            "DJ 分析：针对长混音与强节奏曲目，强调 tempo 锁定与连续过渡。"
        },
        11.0,
        muted(),
    );
    text_l(p, Pos2::new(rect.left() + 32.0, rect.top() + 232.0), "状态：等待开始", 10.5, white_a(110));
    let by = rect.bottom() - 52.0;
    let later = Rect::from_min_size(Pos2::new(rect.center().x - 148.0, by), Vec2::new(140.0, 34.0));
    let start = Rect::from_min_size(Pos2::new(rect.center().x + 8.0, by), Vec2::new(140.0, 34.0));
    if modal_button(ui, p, later, "暂不分析", "local-beat-later", false) {
        s.local_beat_modal_open = false;
    }
    if modal_button(ui, p, start, "开始分析", "local-beat-start", true) {
        s.local_beat_modal_open = false;
        s.toast("已开始本地节奏分析");
    }
}

/// `#custom-lyric-modal` (`index.html:1789`): title, LRC textarea, status,
/// 删除 / 关闭 / 保存使用.
fn draw_custom_lyric_modal(ui: &mut egui::Ui, painter: &egui::Painter, s: &mut UiState, full: Rect) {
    let Some((rect, anim)) = modal_shell(ui, painter, full, s.custom_lyric_modal_open, "custom-lyric-modal-anim", "自定义歌词", 520.0, 460.0) else {
        return;
    };
    s.hot_rects.push(rect);
    if outside_click(ui, full, rect, "custom-lyric-modal") {
        s.custom_lyric_modal_open = false;
    }
    let p = &painter_alpha(painter, anim);
    let track = s.active_track().clone();
    text_c(p, Pos2::new(rect.center().x, rect.top() + 62.0), truncate(&track.title, rect.width() - 80.0, 13.5), 13.5, ink());
    text_c(p, Pos2::new(rect.center().x, rect.top() + 82.0), "支持 LRC 时间轴，也可以直接输入纯文本歌词", 10.5, muted());
    let area = Rect::from_min_size(Pos2::new(rect.left() + 32.0, rect.top() + 100.0), Vec2::new(rect.width() - 64.0, rect.height() - 200.0));
    p.rect_filled(area, corner(10), Color32::from_rgba_unmultiplied(255, 255, 255, 10));
    p.rect_stroke(area, corner(10), Stroke::new(1.0, white_a(26)), StrokeKind::Inside);
    let edit = egui::TextEdit::multiline(&mut s.custom_lyric_input)
        .frame(egui::Frame::default().fill(Color32::TRANSPARENT).inner_margin(egui::Margin::same(10)))
        .hint_text("[00:12.00] 第一行歌词
[00:16.50] 第二行歌词

没有时间轴也可以，每一行会按歌曲时长自动铺开")
        .text_color(ink())
        .font(FontId::proportional(12.0))
        .desired_width(area.width() - 20.0)
        .desired_rows(10);
    ui.put(area.shrink2(Vec2::new(4.0, 4.0)), edit);
    text_l(p, Pos2::new(rect.left() + 32.0, rect.top() + 100.0 + area.height() + 14.0), "状态：未保存", 10.0, white_a(110));
    let by = rect.bottom() - 50.0;
    let del = Rect::from_min_size(Pos2::new(rect.left() + 32.0, by), Vec2::new(76.0, 32.0));
    let close = Rect::from_min_size(Pos2::new(rect.right() - 32.0 - 88.0 - 96.0 - 10.0, by), Vec2::new(88.0, 32.0));
    let save = Rect::from_min_size(Pos2::new(rect.right() - 32.0 - 96.0, by), Vec2::new(96.0, 32.0));
    if modal_button(ui, p, del, "删除", "custom-lyric-delete", false) {
        s.custom_lyric_input.clear();
        s.toast("已删除自定义歌词");
    }
    if modal_button(ui, p, close, "关闭", "custom-lyric-close", false) {
        s.custom_lyric_modal_open = false;
    }
    if modal_button(ui, p, save, "保存使用", "custom-lyric-save", true) {
        s.custom_lyric_modal_open = false;
        s.toast("已保存自定义歌词");
    }
}

/// `#audio-output-workflow-modal` (`index.html:1598`): 音频路由 Patch Bay —
/// device list, mirror/input-bridge rows, 系统默认 / 刷新接口.
fn draw_audio_output_modal(ui: &mut egui::Ui, painter: &egui::Painter, s: &mut UiState, full: Rect) {
    let Some((rect, anim)) = modal_shell(ui, painter, full, s.audio_output_modal_open, "audio-output-modal-anim", "音频路由", 470.0, 420.0) else {
        return;
    };
    s.hot_rects.push(rect);
    if outside_click(ui, full, rect, "audio-output-modal") {
        s.audio_output_modal_open = false;
    }
    let p = &painter_alpha(painter, anim);
    text_c(p, Pos2::new(rect.center().x, rect.top() + 60.0), "Patch Bay · 输出设备", 11.0, muted());
    // Device rows (system default + a "主输出" row for the opened device).
    let rows = ["系统默认输出", "主输出（当前）"];
    let mut y = rect.top() + 80.0;
    for (i, name) in rows.iter().enumerate() {
        let r = Rect::from_min_size(Pos2::new(rect.left() + 32.0, y), Vec2::new(rect.width() - 64.0, 46.0));
        let resp = interact(ui, r, &format!("audio-out-{i}"), Sense::click());
        let h = hover_amount(ui, &resp);
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let active = i == 1;
        p.rect_filled(
            r,
            corner(10),
            if active {
                Color32::from_rgba_unmultiplied(0, 245, 212, 20)
            } else {
                lerp_color(white_a(8), white_a(16), h)
            },
        );
        p.rect_stroke(
            r,
            corner(10),
            Stroke::new(1.0, if active { Color32::from_rgba_unmultiplied(0, 245, 212, 77) } else { white_a(20) }),
            StrokeKind::Inside,
        );
        text_l(p, Pos2::new(r.left() + 14.0, r.center().y - 8.0), *name, 12.0, ink());
        text_l(p, Pos2::new(r.left() + 14.0, r.center().y + 9.0), if active { "默认路由 · 立体声" } else { "跟随系统设置" }, 9.5, muted());
        y += 52.0;
    }
    // Mirror / input-bridge toggles.
    let toggles = ["镜像输出", "输入桥接"];
    for (i, name) in toggles.iter().enumerate() {
        let r = Rect::from_min_size(Pos2::new(rect.left() + 32.0, y), Vec2::new(rect.width() - 64.0, 34.0));
        let on = s.fx.extra.get(&format!("audio-{i}")).copied().unwrap_or(0.0) > 0.5;
        let label = format!("{name}：{}", if on { "开" } else { "关" });
        if pill(ui, p, r, &label, &format!("audio-toggle-{i}"), on, true).clicked() {
            s.fx.extra.insert(format!("audio-{i}"), if on { 0.0 } else { 1.0 });
        }
        y += 40.0;
    }
    let by = rect.bottom() - 50.0;
    let def = Rect::from_min_size(Pos2::new(rect.center().x - 168.0, by), Vec2::new(160.0, 34.0));
    let refresh = Rect::from_min_size(Pos2::new(rect.center().x + 8.0, by), Vec2::new(160.0, 34.0));
    if modal_button(ui, p, def, "系统默认", "audio-out-default", false) {
        s.toast("已切回系统默认输出");
    }
    if modal_button(ui, p, refresh, "刷新接口", "audio-out-refresh", true) {
        s.toast("已刷新音频接口");
    }
}

/// `#update-modal` (`index.html:1817`): `.update-panel-inner` 28/30/24
/// padding, champagne kicker, 38px version, hero line, update list,
/// primary "查看更新页面" (44px, radius 13) + 取消, footnote
/// (`index.css:4696-4920`).
/// RustRadio's own settings page (independent of the MR compat layer).
///
/// Four left-hand tabs: 通用 / 浏览器 / 账号与会话 / 关于. The browser tab
/// mirrors the detection / embedded-download state the provider worker
/// reports through `ProviderEvent`s; the request flags below are consumed by
/// `AppCore` each frame.
fn draw_settings_modal(ui: &mut egui::Ui, painter: &egui::Painter, s: &mut UiState, full: Rect) {
    let Some((rect, anim)) = modal_shell(
        ui,
        painter,
        full,
        s.settings_open,
        "settings-modal-anim",
        "RustRadio 设置",
        720.0,
        520.0,
    ) else {
        return;
    };
    s.hot_rects.push(rect);
    if outside_click(ui, full, rect, "settings-modal") {
        s.settings_open = false;
    }
    let p = &painter_alpha(painter, anim);
    let tabs = ["通用", "浏览器", "账号与会话", "关于"];
    let tab_w = 132.0;
    let tab_h = 34.0;
    for (i, label) in tabs.iter().enumerate() {
        let r = Rect::from_min_size(
            Pos2::new(rect.left() + 20.0, rect.top() + 72.0 + i as f32 * 40.0),
            Vec2::new(tab_w, tab_h),
        );
        let resp = interact(ui, r, &format!("settings-tab-{i}"), Sense::click());
        let sel = s.settings_tab == i;
        if sel {
            p.rect_filled(r, corner(9), Color32::from_rgba_unmultiplied(244, 210, 138, 24));
            p.rect_stroke(
                r,
                corner(9),
                Stroke::new(1.0, Color32::from_rgba_unmultiplied(244, 210, 138, 66)),
                StrokeKind::Inside,
            );
            p.rect_filled(
                Rect::from_min_size(
                    Pos2::new(r.left() - 1.0, r.top() + 8.0),
                    Vec2::new(2.0, r.height() - 16.0),
                ),
                corner(1),
                champagne(),
            );
        } else if resp.hovered() {
            p.rect_filled(r, corner(9), white_a(10));
        }
        text_l(
            p,
            Pos2::new(r.left() + 16.0, r.center().y),
            *label,
            12.5,
            if sel { ink() } else { muted() },
        );
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if resp.clicked() {
            s.settings_tab = i;
        }
    }
    // Divider between the tab column and the content.
    p.line_segment(
        [
            Pos2::new(rect.left() + 164.0, rect.top() + 64.0),
            Pos2::new(rect.left() + 164.0, rect.bottom() - 20.0),
        ],
        Stroke::new(1.0, white_a(12)),
    );
    let cx = rect.left() + 178.0;
    let cw = rect.right() - 24.0 - cx;
    let top = rect.top() + 72.0;

    match s.settings_tab {
        0 => {
            let mut y = top;
            let rows: [(&str, &str); 3] = [
                ("恢复上次播放", "启动时回到上次的队列与播放进度"),
                ("关闭到托盘", "点击关闭时隐藏窗口，托盘菜单可退出"),
                ("指针自动隐藏", "指针静止 2.5 秒后自动隐藏"),
            ];
            let vals = [s.restore_last, s.close_to_tray, s.pointer_auto_hide];
            for (i, (label, desc)) in rows.iter().enumerate() {
                let r = Rect::from_min_size(Pos2::new(cx, y), Vec2::new(cw, 44.0));
                if settings_toggle(ui, p, r, label, desc, vals[i], &format!("settings-toggle-{i}")) {
                    match i {
                        0 => s.restore_last = !s.restore_last,
                        1 => s.close_to_tray = !s.close_to_tray,
                        _ => s.pointer_auto_hide = !s.pointer_auto_hide,
                    }
                }
                y += 52.0;
            }
            text_l(p, Pos2::new(cx, y + 6.0), "界面语言", 12.5, ink());
            text_l(p, Pos2::new(cx, y + 24.0), "简体中文（跟随系统，暂不可切换）", 9.5, muted());
            let check = Rect::from_min_size(Pos2::new(cx, y + 44.0), Vec2::new(110.0, 30.0));
            if modal_button(ui, p, check, "检查更新", "settings-check-update", false) {
                s.update_check_request = true;
                s.update_checking = true;
                s.toast("正在检查更新…");
            }
            text_l(
                p,
                Pos2::new(cx + 122.0, y + 59.0),
                format!("RustRadio v{}", env!("CARGO_PKG_VERSION")),
                10.0,
                muted(),
            );
        }
        1 => {
            // Detection list.
            text_l(p, Pos2::new(cx, top + 5.0), "系统 Chromium 内核", 12.5, ink());
            let probe_text = match s.browser_probe_state {
                1 => "检测中…".to_string(),
                2 if s.browser_candidates.is_empty() => "未检测到可用浏览器".to_string(),
                2 => format!("已找到 {} 个浏览器", s.browser_candidates.len()),
                _ => "点击“重新检测”开始扫描".to_string(),
            };
            text_l(p, Pos2::new(cx, top + 24.0), &probe_text, 9.5, muted());
            let list = Rect::from_min_size(Pos2::new(cx, top + 38.0), Vec2::new(cw, 54.0));
            p.rect_filled(list, corner(8), white_a(6));
            p.rect_stroke(list, corner(8), Stroke::new(1.0, white_a(16)), StrokeKind::Inside);
            if s.browser_candidates.is_empty() {
                text_l(p, Pos2::new(cx + 10.0, list.center().y), "—", 10.5, muted());
            } else {
                for (i, (name, version, _path)) in
                    s.browser_candidates.iter().take(2).enumerate()
                {
                    text_l(
                        p,
                        Pos2::new(cx + 10.0, list.top() + 16.0 + i as f32 * 18.0),
                        format!("{name} · {version}"),
                        10.5,
                        ink(),
                    );
                }
            }
            // Backend picker.
            let seg_y = top + 100.0;
            text_l(p, Pos2::new(cx, seg_y), "登录浏览器", 12.5, ink());
            let opts = ["系统浏览器", "内嵌 Chromium", "自定义路径"];
            let seg_w = (cw - 16.0) / 3.0;
            for (i, opt) in opts.iter().enumerate() {
                let r = Rect::from_min_size(
                    Pos2::new(cx + i as f32 * (seg_w + 8.0), seg_y + 14.0),
                    Vec2::new(seg_w, 30.0),
                );
                let sel = s.browser_mode as usize == i;
                let resp = interact(ui, r, &format!("settings-browser-mode-{i}"), Sense::click());
                p.rect_filled(
                    r,
                    corner(8),
                    if sel {
                        Color32::from_rgba_unmultiplied(0, 245, 212, 26)
                    } else {
                        white_a(8)
                    },
                );
                p.rect_stroke(
                    r,
                    corner(8),
                    Stroke::new(
                        1.0,
                        if sel {
                            Color32::from_rgba_unmultiplied(0, 245, 212, 90)
                        } else {
                            white_a(18)
                        },
                    ),
                    StrokeKind::Inside,
                );
                text_c(p, r.center(), *opt, 10.5, if sel { ink() } else { muted() });
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if resp.clicked() {
                    s.browser_mode = i as u8;
                }
            }
            // Embedded Chromium package state.
            let emb_y = seg_y + 56.0;
            let status = if s.browser_downloading {
                format!("下载中 {:.0}%", s.browser_download_progress * 100.0)
            } else if s.browser_embedded_ready {
                format!("已就绪 · {} · {:.0} MB", s.browser_embedded_version, s.browser_embedded_mb)
            } else {
                "未下载（仅当系统无 Chromium 时用于扫码登录）".to_string()
            };
            text_l(p, Pos2::new(cx, emb_y), "内嵌 Chromium", 12.5, ink());
            text_l(p, Pos2::new(cx, emb_y + 18.0), &status, 9.5, muted());
            let dl = Rect::from_min_size(Pos2::new(cx + cw - 190.0, emb_y - 2.0), Vec2::new(88.0, 28.0));
            let del = Rect::from_min_size(Pos2::new(cx + cw - 96.0, emb_y - 2.0), Vec2::new(88.0, 28.0));
            if !s.browser_downloading {
                if modal_button(ui, p, dl, if s.browser_embedded_ready { "重新下载" } else { "下载" }, "settings-browser-download", false) {
                    s.browser_download_request = true;
                    s.browser_downloading = true;
                    s.browser_download_progress = 0.0;
                }
            }
            if s.browser_embedded_ready
                && modal_button(ui, p, del, "删除", "settings-browser-delete", false)
            {
                s.browser_delete_request = true;
            }
            // Custom executable path.
            let path_y = emb_y + 44.0;
            text_l(p, Pos2::new(cx, path_y), "自定义可执行文件", 12.5, ink());
            let input = Rect::from_min_size(Pos2::new(cx, path_y + 12.0), Vec2::new(cw - 92.0, 30.0));
            p.rect_filled(input, corner(8), white_a(10));
            p.rect_stroke(input, corner(8), Stroke::new(1.0, white_a(24)), StrokeKind::Inside);
            let edit = egui::TextEdit::singleline(&mut s.browser_path_input)
                .frame(egui::Frame::default().fill(Color32::TRANSPARENT).inner_margin(egui::Margin::symmetric(9, 5)))
                .hint_text("例如 /usr/bin/chromium 或 C:\\Program Files\\Google\\Chrome\\chrome.exe")
                .text_color(ink())
                .font(FontId::proportional(11.0))
                .desired_width(input.width() - 18.0);
            ui.put(input.shrink2(Vec2::new(5.0, 3.0)), edit);
            let save = Rect::from_min_size(Pos2::new(input.right() + 8.0, input.top()), Vec2::new(84.0, 30.0));
            if modal_button(ui, p, save, "保存", "settings-browser-save", false) {
                s.browser_path_save_request = true;
                s.browser_path_saved = s.browser_path_input.clone();
                s.browser_mode = 2;
                s.toast("已保存自定义浏览器路径");
            }
            // Footer actions.
            let fy = rect.bottom() - 44.0;
            let rd = Rect::from_min_size(Pos2::new(cx, fy), Vec2::new(104.0, 30.0));
            let cl = Rect::from_min_size(Pos2::new(cx + 112.0, fy), Vec2::new(150.0, 30.0));
            if modal_button(ui, p, rd, "重新检测", "settings-browser-probe", false) {
                s.browser_probe_request = true;
                s.browser_probe_state = 1;
            }
            if modal_button(ui, p, cl, "清除登录浏览器数据", "settings-browser-clean", false) {
                s.browser_clean_profile_request = true;
                s.toast("已请求清除登录浏览器配置");
            }
        }
        2 => {
            let names = ["网易云音乐", "QQ 音乐", "酷狗音乐", "汽水音乐"];
            let sources = [
                mr_providers::Source::Netease,
                mr_providers::Source::Qq,
                mr_providers::Source::Kugou,
                mr_providers::Source::Qishui,
            ];
            let mut y = top;
            for (i, name) in names.iter().enumerate() {
                let r = Rect::from_min_size(Pos2::new(cx, y), Vec2::new(cw, 46.0));
                p.rect_filled(r, corner(8), white_a(5));
                let connected = s.login_connected_providers[i];
                text_l(p, Pos2::new(cx + 12.0, r.top() + 17.0), *name, 12.0, ink());
                if let Some(path) = mr_providers::accounts::provider_cookie_path(sources[i]) {
                    let shown = path.display().to_string();
                    text_l(
                        p,
                        Pos2::new(cx + 12.0, r.top() + 34.0),
                        truncate(&shown, cw - 140.0, 8.5),
                        8.5,
                        muted(),
                    );
                }
                text_l(
                    p,
                    Pos2::new(cx + cw - 160.0, r.center().y),
                    if connected { "已登录" } else { "未登录" },
                    10.0,
                    if connected { Color32::from_rgb(122, 215, 194) } else { muted() },
                );
                let out = Rect::from_min_size(Pos2::new(r.right() - 82.0, r.center().y - 14.0), Vec2::new(72.0, 28.0));
                if connected && modal_button(ui, p, out, "退出", &format!("settings-logout-{i}"), false) {
                    s.settings_logout = Some(i);
                }
                y += 52.0;
            }
            text_l(
                p,
                Pos2::new(cx, y + 2.0),
                "会话保存在本机配置目录，登录后音源解析全部走 Cookie HTTP。",
                9.5,
                muted(),
            );
            let clear = Rect::from_min_size(Pos2::new(cx, rect.bottom() - 44.0), Vec2::new(132.0, 30.0));
            if modal_button(ui, p, clear, "清除全部会话", "settings-clear-sessions", false) {
                s.settings_clear_sessions = true;
            }
        }
        _ => {
            let lines = [
                format!("RustRadio v{} · Rust + egui + wgpu 复刻 Mineradio 2.2.0", env!("CARGO_PKG_VERSION")),
                "内嵌 Chromium 仅用于打开各平台的官方登录页并以 --no-sandbox 启动，".to_string(),
                "登录完成后立即关闭浏览器；播放与解析始终使用捕获的会话 Cookie。".to_string(),
                "开源许可：RustRadio（MIT）· Mineradio（原项目许可见其仓库）".to_string(),
            ];
            for (i, line) in lines.iter().enumerate() {
                text_l(p, Pos2::new(cx, top + 8.0 + i as f32 * 26.0), line, 10.5, if i == 0 { ink() } else { muted() });
            }
        }
    }
}

/// Confirmation shown when a provider needs the embedded Chromium because no
/// system browser was found (`BrowserLoginUnavailable`).
fn draw_browser_prompt_modal(ui: &mut egui::Ui, painter: &egui::Painter, s: &mut UiState, full: Rect) {
    let open = s.browser_prompt.is_some();
    let Some((rect, anim)) = modal_shell(
        ui,
        painter,
        full,
        open,
        "browser-prompt-anim",
        "需要 Chromium 才能扫码登录",
        430.0,
        224.0,
    ) else {
        return;
    };
    s.hot_rects.push(rect);
    let p = &painter_alpha(painter, anim);
    text_l(
        p,
        Pos2::new(rect.left() + 28.0, rect.top() + 86.0),
        "未检测到系统 Chromium 内核浏览器。",
        12.0,
        ink(),
    );
    text_l(
        p,
        Pos2::new(rect.left() + 28.0, rect.top() + 108.0),
        "下载内嵌 Chromium 后即可打开官方登录页完成扫码；",
        10.0,
        muted(),
    );
    text_l(
        p,
        Pos2::new(rect.left() + 28.0, rect.top() + 124.0),
        "也可以继续使用 Cookie 导入方式登录。",
        10.0,
        muted(),
    );
    let by = rect.bottom() - 48.0;
    let never = Rect::from_min_size(Pos2::new(rect.left() + 24.0, by), Vec2::new(104.0, 32.0));
    let cookie = Rect::from_min_size(Pos2::new(rect.center().x - 24.0, by), Vec2::new(110.0, 32.0));
    let dl = Rect::from_min_size(Pos2::new(rect.right() - 24.0 - 118.0, by), Vec2::new(118.0, 32.0));
    if modal_button(ui, p, never, "不再提示", "browser-prompt-never", false) {
        s.browser_prompt_never = true;
        s.browser_prompt = None;
    }
    if modal_button(ui, p, cookie, "用 Cookie 导入", "browser-prompt-cookie", false) {
        s.login_open = true;
        s.login_drawer_open = true;
        s.login_mode = 1;
        s.browser_prompt = None;
    }
    if modal_button(ui, p, dl, "下载 Chromium", "browser-prompt-download", true) {
        s.browser_download_request = true;
        s.browser_downloading = true;
        s.settings_open = true;
        s.settings_tab = 1;
        s.browser_prompt = None;
    }
}

/// One settings toggle row (label + description + switch).
fn settings_toggle(
    ui: &mut egui::Ui,
    p: &egui::Painter,
    rect: Rect,
    label: &str,
    desc: &str,
    on: bool,
    id: &str,
) -> bool {
    let resp = interact(ui, rect, id, Sense::click());
    let h = hover_amount(ui, &resp);
    if h > 0.005 {
        p.rect_filled(rect, corner(10), white_a((8.0 * h) as u8));
    }
    text_l(p, Pos2::new(rect.left() + 12.0, rect.center().y - 7.0), label, 12.0, ink());
    text_l(p, Pos2::new(rect.left() + 12.0, rect.center().y + 9.0), desc, 9.0, muted());
    let track = Rect::from_center_size(Pos2::new(rect.right() - 30.0, rect.center().y), Vec2::new(40.0, 22.0));
    p.rect_filled(
        track,
        corner(11),
        if on {
            Color32::from_rgba_unmultiplied(0, 245, 212, 58)
        } else {
            white_a(14)
        },
    );
    p.rect_stroke(
        track,
        corner(11),
        Stroke::new(
            1.0,
            if on {
                Color32::from_rgba_unmultiplied(0, 245, 212, 120)
            } else {
                white_a(26)
            },
        ),
        StrokeKind::Inside,
    );
    let knob_x = if on { track.right() - 11.0 } else { track.left() + 11.0 };
    p.circle_filled(
        Pos2::new(knob_x, track.center().y),
        7.5,
        if on { Color32::from_rgb(220, 255, 248) } else { white_a(120) },
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.clicked()
}

fn draw_update_modal(ui: &mut egui::Ui, painter: &egui::Painter, s: &mut UiState, full: Rect) {
    let anim = ui.ctx().animate_bool_with_time_and_easing(
        egui::Id::new(("mineradio", "update-modal-anim")),
        s.update_modal_open,
        0.34,
        anim::ease_out_cubic,
    );
    if anim <= 0.01 {
        return;
    }
    painter.rect_filled(full, corner(0), black_a((199.0 * anim) as u8));
    for i in 0..6 {
        let t = i as f32 / 5.0;
        painter.circle_filled(
            Pos2::new(full.center().x, full.center().y - full.height() * 0.02),
            full.height() * 0.34 * (1.0 - t),
            Color32::from_rgba_unmultiplied(244, 210, 138, (5.0 * (1.0 - t) * anim) as u8),
        );
    }
    let w = 420.0f32.min(full.width() - 44.0);
    let h = 470.0f32.min(full.height() - 44.0);
    let rect = Rect::from_center_size(
        full.center() + Vec2::new(0.0, 18.0 * (1.0 - anim)),
        Vec2::new(w, h) * (0.97 + 0.03 * anim),
    );
    s.hot_rects.push(rect);
    if outside_click(ui, full, rect, "update-modal") {
        s.update_modal_open = false;
    }
    let p = &painter_alpha(painter, anim);
    p.rect_filled(rect, corner(18), Color32::from_rgba_unmultiplied(20, 19, 21, 248));
    p.rect_stroke(rect, corner(18), Stroke::new(1.0, Color32::from_rgba_unmultiplied(244, 210, 138, 41)), StrokeKind::Inside);
    let pad = 30.0;
    // `.update-kicker`: 9.5px / 760 / ls .18em, champagne `.62`.
    text_l(
        p,
        Pos2::new(rect.left() + pad, rect.top() + 34.0),
        "MINERADIO",
        9.5,
        Color32::from_rgba_unmultiplied(244, 210, 138, 158),
    );
    // `.update-version`: 38px / 760, `rgba(255,246,225,.97)`.
    let version = s
        .update_available
        .clone()
        .unwrap_or_else(|| format!("v{}", env!("CARGO_PKG_VERSION")));
    painter.text(
        Pos2::new(rect.left() + pad, rect.top() + 52.0),
        Align2::LEFT_TOP,
        version,
        FontId::proportional(38.0),
        Color32::from_rgba_unmultiplied(255, 246, 225, 247),
    );
    p.line_segment(
        [
            Pos2::new(rect.left() + pad, rect.top() + 112.0),
            Pos2::new(rect.right() - pad, rect.top() + 112.0),
        ],
        Stroke::new(1.0, white_a(19)),
    );
    // `.update-hero-main`: 13.5px / 560, `rgba(255,244,218,.82)`.
    let hero = if s.update_available.is_some() {
        "发现新版本。更新通过浏览器打开下载页，软件不会在本地下载或应用补丁。"
    } else if s.update_checking {
        "正在从 GitHub 获取最新版本…"
    } else {
        "请以本次发布公告中的最新网盘链接为准。"
    };
    let hero_galley = painter.layout(
        hero.to_string(),
        FontId::proportional(13.5),
        Color32::from_rgba_unmultiplied(255, 244, 218, 209),
        rect.width() - pad * 2.0,
    );
    painter.galley(Pos2::new(rect.left() + pad, rect.top() + 128.0), hero_galley.clone(), Color32::from_rgba_unmultiplied(255, 244, 218, 209));
    let mut y = rect.top() + 128.0 + hero_galley.size().y + 20.0;
    // `.update-list`: rows with a 34px icon column.
    let rows: Vec<(String, String)> = if let Some(latest) = s.update_available.clone() {
        vec![
            ("↓".to_string(), format!("下载 Mineradio {latest}")),
            ("✎".to_string(), "查看本次发布说明".to_string()),
        ]
    } else {
        vec![("✓".to_string(), format!("当前版本 v{}", env!("CARGO_PKG_VERSION")))]
    };
    for (icon, label) in rows.iter() {
        if y + 40.0 > rect.bottom() - 100.0 {
            break;
        }
        text_c(p, Pos2::new(rect.left() + pad + 17.0, y + 20.0), icon, 14.0, champagne());
        text_l(p, Pos2::new(rect.left() + pad + 46.0, y + 20.0), label, 12.5, ink());
        p.line_segment(
            [Pos2::new(rect.left() + pad, y + 40.0), Pos2::new(rect.right() - pad, y + 40.0)],
            Stroke::new(1.0, white_a(14)),
        );
        y += 41.0;
    }
    // `.update-actions`: `1fr 76px` gap 10; primary 44px r13 champagne.
    let actions_y = rect.bottom() - 76.0;
    let primary = Rect::from_min_size(
        Pos2::new(rect.left() + pad, actions_y),
        Vec2::new(rect.width() - pad * 2.0 - 86.0, 44.0),
    );
    let cancel = Rect::from_min_size(
        Pos2::new(primary.right() + 10.0, actions_y),
        Vec2::new(76.0, 44.0),
    );
    let presp = interact(ui, primary, "update-primary", Sense::click());
    let ph = hover_amount(ui, &presp);
    if presp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    p.rect_filled(
        primary,
        corner(13),
        lerp_color(
            Color32::from_rgba_unmultiplied(244, 210, 138, 27),
            Color32::from_rgba_unmultiplied(244, 210, 138, 38),
            ph,
        ),
    );
    p.rect_stroke(primary, corner(13), Stroke::new(1.0, Color32::from_rgba_unmultiplied(244, 210, 138, (87.0 + 61.0 * ph) as u8)), StrokeKind::Inside);
    let label = if s.update_available.is_some() { "查看更新页面" } else { "重新检查" };
    text_c(p, primary.center(), label, 13.0, Color32::from_rgba_unmultiplied(255, 244, 214, 245));
    if presp.clicked() {
        if s.update_available.is_some() {
            s.update_open_request = true;
        } else {
            s.update_check_request = true;
        }
    }
    let cresp = interact(ui, cancel, "update-cancel", Sense::click());
    let ch = hover_amount(ui, &cresp);
    p.rect_filled(cancel, corner(13), white_a((10.0 + 16.0 * ch) as u8));
    p.rect_stroke(cancel, corner(13), Stroke::new(1.0, white_a(31)), StrokeKind::Inside);
    text_c(p, cancel.center(), "取消", 12.5, ink());
    if cresp.clicked() {
        s.update_modal_open = false;
    }
    // `.update-footnote`: 9.5px, `.36`, centred.
    text_c(
        p,
        Pos2::new(rect.center().x, rect.bottom() - 18.0),
        "将在浏览器打开下载页面，软件不会在本地下载或应用补丁。",
        9.5,
        white_a(92),
    );
}

/// `#track-detail-modal` (`index.html:1807`): a centred `.modal` card
/// (`index.css:7642`: gradient `rgba(24,23,26,.96) → rgba(12,11,12,.92)`,
/// champagne border `.16`, radius 18, padding 32, max-width 380) with the
/// current track's cover, title, artist, album, source and duration.
fn draw_track_detail_modal(ui: &mut egui::Ui, painter: &egui::Painter, s: &mut UiState, full: Rect) {
    let anim = ui.ctx().animate_bool_with_time_and_easing(
        egui::Id::new(("mineradio", "track-detail-anim")),
        s.track_detail_open,
        0.28,
        anim::ease_out_cubic,
    );
    if anim <= 0.01 {
        return;
    }
    painter.rect_filled(full, corner(0), black_a((199.0 * anim) as u8));
    for i in 0..6 {
        let t = i as f32 / 5.0;
        painter.circle_filled(
            Pos2::new(full.center().x, full.center().y - full.height() * 0.02),
            full.height() * 0.34 * (1.0 - t),
            Color32::from_rgba_unmultiplied(244, 210, 138, (5.0 * (1.0 - t) * anim) as u8),
        );
    }
    let w = 380.0f32.min(full.width() - 44.0);
    let h = 420.0f32.min(full.height() - 44.0);
    let rect = Rect::from_center_size(
        full.center() + Vec2::new(0.0, 18.0 * (1.0 - anim)),
        Vec2::new(w, h) * (0.97 + 0.03 * anim),
    );
    s.hot_rects.push(rect);
    if outside_click(ui, full, rect, "track-detail") {
        s.track_detail_open = false;
    }
    let p = &painter_alpha(painter, anim);
    p.rect_filled(rect, corner(18), Color32::from_rgba_unmultiplied(18, 17, 20, 248));
    p.rect_stroke(rect, corner(18), Stroke::new(1.0, Color32::from_rgba_unmultiplied(244, 210, 138, 41)), StrokeKind::Inside);

    let track = s.active_track().clone();
    // `.modal h2`: 18px / 500 / ls .5, margin-bottom 18.
    let heading = match s.track_detail_view {
        1 => "歌手详情",
        2 => "专辑详情",
        _ => "歌曲详情",
    };
    text_c(p, Pos2::new(rect.center().x, rect.top() + 34.0), heading, 18.0, Color32::from_rgba_unmultiplied(255, 255, 255, 242));
    // Cover 160², radius 14.
    let cover = Rect::from_center_size(Pos2::new(rect.center().x, rect.top() + 150.0), Vec2::splat(160.0));
    track_art(ui, p, s, cover, &track, 14);
    // Title / artist / album / source rows.
    let mut y = cover.bottom() + 28.0;
    let rows: [(&str, String); 5] = [
        ("歌曲", track.title.clone()),
        ("歌手", track.artist.clone()),
        ("专辑", track.album.clone()),
        ("来源", track.source.to_string()),
        ("时长", format!("{}:{:02}", track.duration / 60, track.duration % 60)),
    ];
    for (label, value) in rows.iter() {
        text_l(p, Pos2::new(rect.left() + 32.0, y), *label, 11.0, white_a(110));
        text_r(p, Pos2::new(rect.right() - 32.0, y), truncate(value, rect.width() - 130.0, 12.5), 12.5, ink());
        y += 22.0;
    }
    // `.btn-row` 关闭.
    let close = Rect::from_min_size(
        Pos2::new(rect.center().x - 44.0, rect.bottom() - 48.0),
        Vec2::new(88.0, 32.0),
    );
    let cresp = interact(ui, close, "track-detail-close", Sense::click());
    let ch = hover_amount(ui, &cresp);
    p.rect_filled(close, corner(8), white_a((13.0 + 18.0 * ch) as u8));
    p.rect_stroke(close, corner(8), Stroke::new(1.0, white_a(38)), StrokeKind::Inside);
    text_c(p, close.center(), "关闭", 12.5, ink());
    if cresp.clicked() {
        s.track_detail_open = false;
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
    // `.modal-mask`: `rgba(0,0,0,.78)` + champagne radial at 50% 48%.
    painter.rect_filled(full, corner(0), black_a((199.0 * mask_mix) as u8));
    for i in 0..6 {
        let t = i as f32 / 5.0;
        painter.circle_filled(
            Pos2::new(full.center().x, full.center().y - full.height() * 0.02),
            full.height() * 0.34 * (1.0 - t),
            Color32::from_rgba_unmultiplied(244, 210, 138, (5.0 * (1.0 - t) * mask_mix) as u8),
        );
    }
    let scale = 0.965 + 0.035 * panel_mix;
    // `.dual-login-modal { width: fit-content; min-width: min(610px,…);
    // max-width: min(720px,…); padding: 24px 30px 26px; radius 24 }`. The
    // collapsed auth drawer (`max-height:0; visibility:hidden`) still
    // contributes its max-content width, so the real window builds the card
    // at the 720px max — verified against the Windows screenshot.
    let content_w: f32 = 720.0;
    let panel_w = content_w.min(full.width() - 44.0);
    // `.dual-login-modal` is content-sized (`index.css:7676-7687`,
    // `8920-8970`). Sampled card spans y 312..589 = 277px with the rows at
    // 345..556, i.e. 33px of padding above and below the 211px row block.
    // Drawer (`#login-auth-drawer.show`): 14 padding + a 156px QR row + 14 +
    // a 30px action row + 14 = 228; the manual-cookie panel adds a 137px
    // panel + 8px gap → 373. Card = 24 (pad) + 225 (graph) + 18 (margin) +
    // drawer + 26 (pad).
    let panel_h = match (s.login_drawer_open, s.login_mode) {
        (true, 1) => 672.0f32,
        (true, _) => 527.0,
        _ => 277.0,
    }
    .min(full.height() - 42.0);
    let rect = Rect::from_center_size(
        full.center() + Vec2::new(0.0, 26.0 * (1.0 - panel_mix)),
        Vec2::new(panel_w, panel_h) * scale,
    );
    s.hot_rects.push(rect);
    if outside_click(ui, full, rect, "login-modal") {
        s.login_open = false;
    }
    let painter = &painter_alpha(painter, panel_mix);
    // `.dual-login-modal` background: two radial highlights over
    // `rgba(6,7,10,.34)`; with nothing blurrable behind, the fill stays
    // near-opaque so it reads as a solid card.
    // `.dual-login-modal` background: `radial(circle at 18% 10%, white .09)
    // + radial(78% 62%, accent .055) + rgba(6,7,10,.34)` over blur(28).
    // With nothing to blur the card reads as a slate card measured off the
    // reference: ~rgb 38 at the top-left, ~25 at the top-right, ~2 at the
    // dark bottom-right corner (the blurred home scene shows through).
    let a = |v: f32| (v * panel_mix) as u8;
    // `box-shadow: 0 26px 84px rgba(0,0,0,.40)`: stacked rounded fills
    // behind the card, fading out to ~26px.
    for i in (1..=12).rev() {
        let t = i as f32 / 12.0;
        let grow = 2.0 + 26.0 * t;
        painter.rect_filled(
            rect.expand(grow),
            corner((24.0 + grow) as u8),
            Color32::from_rgba_unmultiplied(0, 0, 0, (14.0 * (1.0 - t) * panel_mix) as u8),
        );
    }
    rounded_gradient(painter, rect, 24, |p| {
        let tx = ((p.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
        let ty = ((p.y - rect.top()) / rect.height()).clamp(0.0, 1.0);
        // The CSS card is only 34% opaque over a blurred, 78%-dimmed home
        // page, which gives it a strong teal cast over the dashboard:
        // sampled left edge (19,44,44) → right (6,30,29) at the top,
        // (13,28,27)/(16,29,30) mid, (6,12,14)/(6,7,8) at the bottom. egui
        // has no backdrop blur, so the sampled ramp is baked into a
        // near-opaque fill: G ≈ B, R ≈ 0.43·G with an extra right-edge fall.
        let g = (44.0 - 30.0 * ty - 14.0 * tx + 1.7 * tx * ty).clamp(4.0, 255.0);
        let r = (g * 0.43 - 6.0 * tx * (1.0 - ty)).clamp(2.0, 255.0);
        Color32::from_rgba_unmultiplied(r as u8, g as u8, g as u8, a(243.0))
    });
    // Radial highlight at 18% 10% (white .09) and accent at 78% 62%.
    let glow = painter.with_clip_rect(rect.shrink(8.0));
    radial_glow(
        &glow,
        Pos2::new(rect.left() + rect.width() * 0.18, rect.top() + rect.height() * 0.10),
        rect.width() * 0.26,
        Color32::from_rgba_unmultiplied(255, 255, 255, a(10.0)),
    );
    // The 78%/62% accent pool is only visible through the translucent hub
    // (~+10 around x 1010, y 470), but the card corner stays at rgb 3, so the
    // pool is much smaller than the CSS farthest-corner 38%.
    radial_glow(
        &glow,
        Pos2::new(rect.left() + rect.width() * 0.78, rect.top() + rect.height() * 0.62),
        rect.width() * 0.15,
        Color32::from_rgba_unmultiplied(255, 255, 255, a(22.0)),
    );
    // Border `.060` + inner top rim.
    // `border-color: rgba(255,255,255,.060)` plus `inset 0 1px 0 rgba(…,.060)`:
    // the sampled top edge reads rgb 73 against the card's 33.
    painter.line_segment(
        [
            Pos2::new(rect.left() + 22.0, rect.top() + 0.5),
            Pos2::new(rect.right() - 22.0, rect.top() + 0.5),
        ],
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(150, 196, 192, (26.0 * panel_mix) as u8)),
    );
    painter.rect_stroke(
        rect,
        corner(24),
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(140, 180, 176, (15.0 * panel_mix) as u8)),
        StrokeKind::Inside,
    );
    // `.login-panel-head` is absolutely positioned at `top:12 right:12` with
    // only 退出登录 + × visible (`> div { display:none }`, `index.css:8314`).
    let close = Rect::from_center_size(
        Pos2::new(rect.right() - 26.5, rect.top() + 26.5),
        Vec2::splat(29.0),
    );
    let close_resp = interact(ui, close, "login-close", Sense::click());
    let close_h = hover_amount(ui, &close_resp);
    painter.circle_filled(close.center(), 14.5, white_a((10.0 + 15.0 * close_h) as u8));
    painter.circle_stroke(close.center(), 14.5, Stroke::new(1.0, white_a(22)));
    // `.login-panel-close` glyph: a thin 11px cross, not a text "×".
    let xc = lerp_color(white_a(170), Color32::WHITE, close_h);
    let xo = 5.5;
    painter.line_segment(
        [
            Pos2::new(close.center().x - xo, close.center().y - xo),
            Pos2::new(close.center().x + xo, close.center().y + xo),
        ],
        Stroke::new(1.8, xc),
    );
    painter.line_segment(
        [
            Pos2::new(close.center().x + xo, close.center().y - xo),
            Pos2::new(close.center().x - xo, close.center().y + xo),
        ],
        Stroke::new(1.8, xc),
    );
    if close_resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if close_resp.clicked() {
        s.login_open = false;
    }
    // `.login-reset-all-btn`: 78×29, `rgba(92,25,31,.28)` + red `.24` border.
    let reset = Rect::from_min_size(
        Pos2::new(close.left() - 8.0 - 78.0, close.center().y - 14.5),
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
    text_c_bold(painter, reset.center(), "退出登录", 11.0, Color32::from_rgba_unmultiplied(255, 226, 226, 199));
    if reset_resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if reset_resp.clicked() {
        s.logout_request = true;
    }

    draw_login_graph(ui, painter, s, rect);
}

/// `#login-node-graph` (`index.css:8391-8890`): 248px provider column,
/// 112px gap, 168px MR hub; four provider nodes (grip / logo / name / 展示
/// switch / output port) and the hub (input port / MR orb / copy / 扫码 +
/// Cookie mode nodes). The accent token is **white** (`--fc-accent:#FFF`),
/// so every node chrome is a white-grey, not mint.
///
/// Interactions mirror `03-login-modal-flows.js`: wires drag from the output
/// port with no threshold and drop on the in-port / hub / 108px halo; the
/// grip reorders rows past a 5px threshold; edges render under the nodes.
fn draw_login_graph(ui: &mut egui::Ui, painter: &egui::Painter, s: &mut UiState, rect: Rect) {
    let prov_w = 248.0f32;
    let hub_w = 168.0f32;
    let gap = 112.0f32;
    let total = prov_w + gap + hub_w;
    // `.dual-login-modal { padding: 24px 30px 26px }` + the graph's own
    // `padding: 10px 4px 4px; margin: 0 auto` — the 528px grid is centred in
    // the 550px content box, so it starts 41px in from the card edge.
    let content_left = rect.left() + 30.0;
    let content_w = (rect.width() - 60.0).max(total);
    let prov_x = content_left + (content_w - total) * 0.5;
    let hub_x = prov_x + prov_w + gap;
    let row_h = 46.0;
    let row_gap = 9.0;
    let block_h = 4.0 * row_h + 3.0 * row_gap;
    // `.login-details-open .login-node-graph { transform: translateY(-4px) }`
    let graph_top = rect.top() + 33.0 - if s.login_drawer_open { 4.0 } else { 0.0 };
    let prov_cy = graph_top + block_h * 0.5;
    // `.login-node-graph::before`: 1px divider at `calc(50% + 8px)`, inset
    // 9px top/bottom, white .16 → accent .30 → white .12 at 58% opacity.
    let div_x = rect.center().x + 8.0;
    let div_top = graph_top - 1.0;
    let div_bot = graph_top + block_h + 1.0;

    let names = ["网易云", "QQ 音乐", "酷狗音乐", "汽水音乐"];
    let logos = ["NE", "QQ", "KG", "QS"];

    // Rows follow `mineradio-account-provider-order-v1` (drag reorder below).
    let mut rows: [Rect; 4] = [Rect::NOTHING; 4];
    let mut ports: [Pos2; 4] = [Pos2::ZERO; 4];
    for (slot, &p) in s.login_order.iter().enumerate() {
        rows[p] = Rect::from_min_size(
            Pos2::new(prov_x, graph_top + slot as f32 * (row_h + row_gap)),
            Vec2::new(prov_w, row_h),
        );
        // `.flow-port.out { right: -12px }` on a 40px hit box ⇒ centre 4px
        // past the row edge.
        ports[p] = Pos2::new(rows[p].right() + 4.0, rows[p].center().y);
    }
    // `.login-node-hub`: 168 × 149 (37px orb row + 9 + two 32px mode nodes
    // + 13px padding).
    let hub = Rect::from_center_size(
        Pos2::new(hub_x + hub_w * 0.5, prov_cy),
        Vec2::new(hub_w, 149.0),
    );
    // `.flow-port.in { left: -10px }` — centre 4px left of the hub edge.
    let in_port = Pos2::new(hub.left() - 4.0, hub.center().y);
    let in_hit = Rect::from_center_size(in_port, Vec2::splat(40.0));

    let t_now = ui.input(|i| i.time);
    let ptr = ui.input(|i| i.pointer.interact_pos());
    let pressed = ui.input(|i| i.pointer.primary_pressed());
    let down = ui.input(|i| i.pointer.primary_down());
    let released = ui.input(|i| i.pointer.any_released());

    // --- Wire drag (`dragging-line`): starts on any output port press with
    // no movement threshold; drop hits the in-port, the hub or 108px around
    // the in-port. Release outside cancels silently.
    if pressed {
        if let Some(pt) = ptr {
            for &p in &s.login_order {
                if Rect::from_center_size(ports[p], Vec2::splat(40.0)).contains(pt) {
                    s.login_provider = p;
                    s.login_wire_drag = Some(LoginWireDrag {
                        provider: p,
                        from: ports[p],
                        raw: pt,
                        over_hub: false,
                    });
                    break;
                }
            }
        }
    }
    if let Some(mut d) = s.login_wire_drag {
        if let Some(pt) = ptr {
            d.raw = pt;
        }
        d.over_hub = in_hit.contains(d.raw) || hub.contains(d.raw) || d.raw.distance(in_port) <= 108.0;
        if released {
            if d.over_hub {
                login_start_flow(s, d.provider, t_now);
            }
            s.login_wire_drag = None;
        } else if down {
            s.login_wire_drag = Some(d);
            ui.ctx().request_repaint();
        } else {
            s.login_wire_drag = None;
        }
    }
    if s.login_wire_drag.is_some() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    }

    // --- Row reorder (`sorting-provider`): starts on the 18×32 grip only,
    // 5px threshold, continuous reorder (no drop commit).
    if pressed {
        if let Some(pt) = ptr {
            for &p in &s.login_order {
                let grip = Rect::from_center_size(
                    Pos2::new(rows[p].left() + 14.0, rows[p].center().y),
                    Vec2::new(18.0, 32.0),
                );
                if grip.contains(pt) {
                    s.login_provider = p;
                    s.login_row_drag = Some(LoginRowDrag { provider: p, press: pt, active: false });
                    break;
                }
            }
        }
    }
    if let Some(mut d) = s.login_row_drag {
        if let Some(pt) = ptr {
            if !d.active && (pt - d.press).length() >= 5.0 {
                d.active = true;
            }
            if d.active {
                let slot = (((pt.y - graph_top) / (row_h + row_gap)).floor() as i32).clamp(0, 3) as usize;
                let cur = s.login_order.iter().position(|&q| q == d.provider).unwrap_or(0);
                if slot != cur {
                    let val = s.login_order[cur];
                    if cur < slot {
                        for k in cur..slot {
                            s.login_order[k] = s.login_order[k + 1];
                        }
                    } else {
                        for k in (slot + 1..=cur).rev() {
                            s.login_order[k] = s.login_order[k - 1];
                        }
                    }
                    s.login_order[slot] = val;
                }
            }
        }
        if released {
            s.login_row_drag = None;
        } else if down {
            s.login_row_drag = Some(d);
            ui.ctx().request_repaint();
        } else {
            s.login_row_drag = None;
        }
    }

    // --- Edges first (SVG sits under the nodes). Connected wires are a
    // white .46 core with a 7px halo; a just-dropped provider shows the gold
    // pending dash until its login state flips.
    for &p in &s.login_order {
        if !s.login_connected_providers[p] {
            continue;
        }
        let path = login_wire_points(ports[p], in_port);
        painter.add(egui::Shape::line(path.clone(), Stroke::new(7.0, white_a(26))));
        painter.add(egui::Shape::line(path, Stroke::new(1.6, white_a(117))));
    }
    if let Some(p) = s.login_pending.filter(|p| !s.login_connected_providers[*p]) {
        let path = login_wire_points(ports[p], in_port);
        dashed_polyline(
            painter,
            &path,
            Stroke::new(1.6, Color32::from_rgba_unmultiplied(244, 210, 138, 128)),
            5.0,
            6.0,
            0.0,
        );
    }
    if let Some(d) = s.login_wire_drag {
        let target = if d.raw.distance(in_port) <= 92.0 { in_port } else { d.raw };
        let path = login_wire_points(d.from, target);
        painter.add(egui::Shape::line(path.clone(), Stroke::new(7.0, white_a(18))));
        // `stroke-dashoffset` animates at 22px/s along a 6/5 dash pattern.
        let phase = -((t_now as f32 * 22.0) % 11.0);
        dashed_polyline(painter, &path, Stroke::new(1.6, white_a(194)), 6.0, 5.0, phase);
    }

    // `.login-node-graph::before`: 1px divider 8px right of the graph
    // centre, fading in at 18% and out at 82%.
    let div_stops: [(f32, Color32); 5] = [
        (0.0, white_a(0)),
        (0.18, white_a((41.0 * 0.47) as u8)),
        (0.5, white_a((76.0 * 0.47) as u8)),
        (0.82, white_a((31.0 * 0.47) as u8)),
        (1.0, white_a(0)),
    ];
    for w in div_stops.windows(2) {
        let (t0, c0) = w[0];
        let (t1, c1) = w[1];
        let seg = Rect::from_min_max(
            Pos2::new(div_x, div_top + (div_bot - div_top) * t0),
            Pos2::new(div_x + 1.0, div_top + (div_bot - div_top) * t1),
        );
        gradient_rect(painter, seg, c0, c1);
    }

    // --- Provider rows.
    let reordering = s.login_row_drag.map(|d| d.provider);
    for &i in &s.login_order.clone() {
        let mut row = rows[i];
        let dragged = reordering == Some(i);
        if dragged {
            // `translateY(-1) scale(1.01)` on the lifted row.
            row = row.translate(egui::vec2(0.0, -1.0)).expand(0.5);
        }
        // Non-dragged rows dim to 72% while a reorder is in flight.
        let dim = if reordering.is_some() && !dragged { 0.72 } else { 1.0 };
        let resp = interact(ui, row, &format!("login-provider-{i}"), Sense::click());
        let h = hover_amount(ui, &resp);
        let selected = s.login_provider == i;
        let connected = s.login_connected_providers[i];
        let pending = s.login_pending == Some(i) && !connected;
        // `linear-gradient(90deg, rgba(255,255,255,.042), rgba(255,255,255,.014))`
        // with the sampled brightness peak at t≈0.2 (row reads (30,42,43) at
        // the left, peaks (39,48,48) around 20%, then falls to (18,18,19)).
        let hv = (1.0 + 0.22 * h) * dim;
        rounded_gradient(painter, row, 13, |p| {
            let tx = ((p.x - row.left()) / row.width()).clamp(0.0, 1.0);
            let ty = ((p.y - row.top()) / row.height()).clamp(0.0, 1.0);
            let bell = (-((tx - 0.20) / 0.22).powi(2)).exp();
            let v = (1.5 + 6.0 * (1.0 - tx) + 8.0 * bell + 3.0 * (1.0 - ty)) * hv;
            white_a(v.clamp(0.0, 255.0) as u8)
        });
        if selected {
            painter.rect_filled(row, corner(13), white_a((6.0 * dim) as u8));
        }
        // `.external-on { background: linear-gradient(135deg, rgba(244,210,138,.09), rgba(255,255,255,.030)) }`
        if s.login_external[i] {
            painter.rect_filled(
                row,
                corner(13),
                Color32::from_rgba_unmultiplied(244, 210, 138, (12.0 * dim) as u8),
            );
        }
        // Pending rows: champagne `.09` gradient + `.26` border.
        if pending {
            painter.rect_filled(row, corner(13), Color32::from_rgba_unmultiplied(244, 210, 138, 23));
        }
        painter.rect_stroke(
            row,
            corner(13),
            Stroke::new(
                1.0,
                if connected {
                    Color32::from_rgba_unmultiplied(244, 210, 138, 77)
                } else if pending {
                    Color32::from_rgba_unmultiplied(244, 210, 138, 66)
                } else if s.login_external[i] {
                    Color32::from_rgba_unmultiplied(244, 210, 138, 87)
                } else {
                    white_a(((13.0 + 18.0 * h) * dim) as u8)
                },
            ),
            StrokeKind::Inside,
        );
        // `button.active::before` / `.connected::before`: 2px left bar.
        if selected || connected {
            painter.rect_filled(
                Rect::from_min_size(
                    Pos2::new(row.left() - 1.0, row.top() + 12.0),
                    Vec2::new(2.0, row.height() - 24.0),
                ),
                corner(1),
                white_a(219),
            );
        }
        // `.login-provider-sort-handle`: 18×32 grip, three 8px lines.
        let handle = Rect::from_center_size(Pos2::new(row.left() + 14.0, row.center().y), Vec2::new(18.0, 32.0));
        painter.rect_filled(handle, corner(9), white_a((10.0 * dim) as u8));
        for k in 0..3 {
            painter.line_segment(
                [
                    Pos2::new(handle.center().x - 4.0, handle.center().y - 3.0 + k as f32 * 3.0),
                    Pos2::new(handle.center().x + 4.0, handle.center().y - 3.0 + k as f32 * 3.0),
                ],
                Stroke::new(1.0, white_a((143.0 * dim) as u8)),
            );
        }
        // `.provider-logo`: 31×31 r10, white `.14` fill, initials 10px/950.
        let logo = Rect::from_center_size(Pos2::new(row.left() + 49.0, row.center().y), Vec2::splat(31.0));
        painter.rect_filled(logo, corner(10), white_a((40.0 * dim) as u8));
        painter.rect_stroke(
            logo,
            corner(10),
            Stroke::new(1.0, white_a((20.0 * dim) as u8)),
            StrokeKind::Inside,
        );
        text_c_bold(painter, logo.center(), logos[i], 10.0, white_a((245.0 * dim) as u8));
        let name_w = if connected { 60.0 } else { 90.0 };
        text_l_bold(
            painter,
            Pos2::new(logo.right() + 8.0, row.center().y),
            truncate(names[i], name_w, 13.0),
            13.0,
            white_a((235.0 * dim) as u8),
        );
        // `.login-provider-state-badge` (only once connected): champagne pill
        // with the 135° `#fff3c2 → #f4d28a(46%) → #c9963d` ramp + 10px glow.
        if connected {
            // grid column 4: `auto`, ending 6px before the 56px switch track.
            // grid: 18 / 35 / 1fr / auto / 56, gaps 8, right padding 14.
            let badge = Rect::from_min_size(
                Pos2::new(row.right() - 14.0 - 56.0 - 8.0 - 34.0, row.center().y - 7.5),
                Vec2::new(34.0, 15.0),
            );
            radial_glow(painter, badge.center(), 16.0, Color32::from_rgba_unmultiplied(244, 210, 138, 46));
            rounded_gradient(painter, badge, 3, |p| {
                let tx = ((p.x - badge.left()) / badge.width()).clamp(0.0, 1.0);
                let ty = ((p.y - badge.top()) / badge.height()).clamp(0.0, 1.0);
                let t = (tx * 0.74 + ty * 0.26).clamp(0.0, 1.0);
                let (a, b, k) = if t < 0.46 {
                    ((255.0, 243.0, 194.0), (244.0, 210.0, 138.0), t / 0.46)
                } else {
                    ((244.0, 210.0, 138.0), (201.0, 150.0, 61.0), (t - 0.46) / 0.54)
                };
                Color32::from_rgb(
                    (a.0 + (b.0 - a.0) * k) as u8,
                    (a.1 + (b.1 - a.1) * k) as u8,
                    (a.2 + (b.2 - a.2) * k) as u8,
                )
            });
            text_c(painter, badge.center(), "VIP", 8.5, Color32::from_rgb(32, 19, 3));
        }
        // `.login-provider-external-switch`: 56×22 track, 14px knob.
        let toggle = Rect::from_center_size(Pos2::new(row.right() - 14.0 - 28.0, row.center().y), Vec2::new(56.0, 22.0));
        let on = s.login_external[i];
        // The whole switch sits at `opacity: .72` when off, so the track is
        // barely lighter than the row and the knob reads ~rgb 123.
        painter.rect_filled(
            toggle,
            corner(11),
            if on {
                Color32::from_rgba_unmultiplied(244, 210, 138, 71)
            } else {
                Color32::from_rgba_unmultiplied(255, 255, 255, 10)
            },
        );
        painter.rect_stroke(
            toggle,
            corner(11),
            Stroke::new(1.0, if on { Color32::from_rgba_unmultiplied(244, 210, 138, 117) } else { white_a(24) }),
            StrokeKind::Inside,
        );
        let knob_x = if on { toggle.right() - 11.0 } else { toggle.left() + 11.0 };
        painter.circle_filled(
            Pos2::new(knob_x, toggle.center().y),
            7.0,
            if on { Color32::from_rgb(255, 244, 207) } else { white_a(99) },
        );
        // `.login-provider-external-label`: left 18 / right 6, so the word
        // sits 34px in from the track edge on the off side.
        let label_x = if on { toggle.left() + 16.0 } else { toggle.right() - 18.0 };
        text_c_bold(
            painter,
            Pos2::new(label_x, toggle.center().y),
            "展示",
            9.0,
            if on { Color32::from_rgba_unmultiplied(255, 244, 207, 235) } else { white_a(116) },
        );
        let toggle_resp = interact(ui, toggle, &format!("login-external-{i}"), Sense::click());
        if toggle_resp.clicked() {
            s.login_external[i] = !s.login_external[i];
        }
        // `.flow-port.out`: 14px ring (r7) at the row's right edge, 40×40 hit
        // box, 4px centre dot.
        let port = ports[i];
        let port_resp = interact(ui, Rect::from_center_size(port, Vec2::splat(40.0)), &format!("login-port-{i}"), Sense::click());
        let port_hot = selected || port_resp.hovered() || s.login_wire_drag.map(|d| d.provider == i).unwrap_or(false);
        radial_glow(painter, port, 14.0, white_a(if port_hot { 46 } else { 26 }));
        painter.circle_filled(port, 7.0, Color32::from_rgba_unmultiplied(9, 11, 16, 240));
        painter.circle_stroke(port, 7.0, Stroke::new(1.0, white_a(if port_hot { 224 } else { 112 })));
        painter.circle_filled(port, 2.0, white_a(209));
        if resp.hovered() || port_resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        // Row click selects; the drawer only opens when the interface is
        // already wired (connected or pending) — a first login starts by
        // dragging the wire into MR (`updateLoginProviderUi`).
        if resp.clicked() {
            s.login_provider = i;
            if connected || pending {
                s.login_drawer_open = true;
            }
        }
        if port_resp.clicked() && s.login_wire_drag.is_none() {
            s.login_provider = i;
        }
    }

    // `.login-node-hub`: 145deg white .045 → .018 58% → accent .030. Sampled:
    // the hub reads ~2-7 levels above the card at the top and blends into it
    // at the bottom, so the fill stays very low alpha.
    rounded_gradient(painter, hub, 12, |p| {
        let ty = ((p.y - hub.top()) / hub.height()).clamp(0.0, 1.0);
        let tx = ((p.x - hub.left()) / hub.width()).clamp(0.0, 1.0);
        white_a((9.5 - 7.5 * ty + 1.5 * tx).clamp(0.0, 255.0) as u8)
    });
    painter.rect_stroke(hub, corner(12), Stroke::new(1.0, white_a(26)), StrokeKind::Inside);
    // `.connecting`: loginNodeBreathe 0.72s ×2 over 980ms — a pulsing gold
    // halo while the pending provider finishes its login.
    if t_now < s.login_connecting_until {
        let t = ((t_now - (s.login_connecting_until - 0.98)) / 0.72) as f32;
        let breathe = (std::f32::consts::TAU * t).sin().abs();
        radial_glow(
            painter,
            hub.center(),
            hub.width() * 0.62,
            Color32::from_rgba_unmultiplied(244, 210, 138, (16.0 + 44.0 * breathe) as u8),
        );
    }
    // `.flow-port.in` — 14px ring straddling the hub edge; while a wire
    // hovers the drop zone it scales to 1.06 with an 8px spread / 22px glow.
    let any_connected = s.login_connected_providers.iter().any(|v| *v);
    let drop_ready = s.login_wire_drag.map(|d| d.over_hub).unwrap_or(false);
    let in_r = if drop_ready { 7.4 } else { 7.0 };
    if drop_ready {
        radial_glow(painter, in_port, 22.0, white_a(61));
    }
    painter.circle_filled(in_port, in_r, Color32::from_rgba_unmultiplied(9, 11, 16, 240));
    painter.circle_stroke(in_port, in_r, Stroke::new(1.0, white_a(if any_connected || drop_ready { 224 } else { 112 })));
    painter.circle_filled(in_port, 2.0, white_a(209));
    let orb = Rect::from_center_size(Pos2::new(hub.left() + 13.0 + 15.5, hub.top() + 31.5), Vec2::splat(31.0));
    painter.rect_filled(orb, corner(10), white_a(36));
    text_c_bold(painter, orb.center(), "MR", 10.0, white_a(245));
    text_l_bold(painter, Pos2::new(hub.left() + 60.0, hub.top() + 20.0), "MR", 13.0, white_a(235));
    // `.login-node-copy small` copy (`03-login-modal-flows.js:473`).
    let connected_n = s.login_connected_providers.iter().filter(|v| **v).count();
    let pending = s.login_pending.filter(|p| !s.login_connected_providers[*p]);
    let hub_sub = if let Some(p) = pending {
        format!("{} 待登录确认", names[p])
    } else if s.login_connected_providers[s.login_provider.min(3)] {
        format!("{} 已接入 / 共 {} 个接口", names[s.login_provider.min(3)], connected_n)
    } else if any_connected {
        format!("已接入 {connected_n} 个接口，拖入当前接口可继续添加")
    } else {
        "把左侧接口拖入这里".to_string()
    };
    text_l(
        painter,
        Pos2::new(hub.left() + 60.0, hub.top() + 32.0),
        truncate(&hub_sub, 94.0, 9.5),
        9.5,
        white_a(107),
    );
    // `.login-mode-nodes`: two 32px nodes with 22px logo, first top +65,
    // 39px pitch.
    let modes = ["扫码", "Cookie"];
    let mode_logos = ["QR", "CK"];
    for i in 0..2 {
        let m = Rect::from_min_size(
            Pos2::new(hub.left() + 13.0, hub.top() + 65.0 + i as f32 * 39.0),
            Vec2::new(hub.width() - 26.0, 32.0),
        );
        let resp = interact(ui, m, &format!("login-mode-{i}"), Sense::click());
        let h = hover_amount(ui, &resp);
        let sel = s.login_mode == i;
        rounded_gradient(painter, m, 10, |p| {
            let tx = ((p.x - m.left()) / m.width()).clamp(0.0, 1.0);
            let base = if sel { 9.0 + 3.0 * (1.0 - tx) } else { 6.0 + 2.0 * (1.0 - tx) + 4.0 * h };
            white_a(base.clamp(0.0, 255.0) as u8)
        });
        painter.rect_stroke(
            m,
            corner(10),
            Stroke::new(1.0, white_a(if sel { 36 } else { 20 })),
            StrokeKind::Inside,
        );
        let ml = Rect::from_center_size(Pos2::new(m.left() + 5.0 + 11.0, m.center().y), Vec2::splat(22.0));
        painter.rect_filled(ml, corner(8), white_a(46));
        text_c_bold(painter, ml.center(), mode_logos[i], 9.0, white_a(235));
        text_l_bold(painter, Pos2::new(ml.right() + 7.0, m.center().y), modes[i], 13.0, white_a(209));
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if resp.clicked() {
            s.login_mode = i;
            s.login_drawer_open = true;
        }
    }

    if !s.login_drawer_open {
        return;
    }
    // `.login-node-graph` bottom (4px graph padding) + 18px drawer margin.
    let drawer_top = rect.top() + 266.0;
    draw_login_drawer(ui, painter, s, rect, drawer_top);
}

/// Cubic bezier matching the original wire path (`dx = clamp(|Δx|*0.55,
/// 18, 86)`, horizontal control points).
fn login_wire_points(a: Pos2, b: Pos2) -> Vec<Pos2> {
    let dx = ((b.x - a.x).abs() * 0.55).clamp(18.0, 86.0);
    let p1 = Pos2::new(a.x + dx, a.y);
    let p2 = Pos2::new(b.x - dx, b.y);
    let steps = 24;
    let mut pts = Vec::with_capacity(steps + 1);
    pts.push(a);
    for k in 1..=steps {
        let t = k as f32 / steps as f32;
        let mt = 1.0 - t;
        pts.push(Pos2::new(
            mt * mt * mt * a.x + 3.0 * mt * mt * t * p1.x + 3.0 * mt * t * t * p2.x + t * t * t * b.x,
            mt * mt * mt * a.y + 3.0 * mt * mt * t * p1.y + 3.0 * mt * t * t * p2.y + t * t * t * b.y,
        ));
    }
    pts
}

/// Hand-rolled dashed polyline (egui has no offset dashes): walk the path by
/// arc length at 1.5px steps and keep the runs inside each dash window.
fn dashed_polyline(painter: &egui::Painter, pts: &[Pos2], stroke: Stroke, dash: f32, gap: f32, phase: f32) {
    if pts.len() < 2 {
        return;
    }
    let period = (dash + gap).max(0.5);
    let mut travelled = 0.0f32;
    for w in pts.windows(2) {
        let (a, b) = (w[0], w[1]);
        let seg = (b - a).length();
        if seg <= 0.01 {
            continue;
        }
        let steps = ((seg / 1.5).ceil() as usize).max(1);
        for k in 0..steps {
            let t0 = k as f32 / steps as f32;
            let t1 = (k + 1) as f32 / steps as f32;
            let mid = travelled + seg * (t0 + t1) * 0.5;
            let m = ((mid + phase) % period + period) % period;
            if m < dash {
                painter.line_segment([a + (b - a) * t0, a + (b - a) * t1], stroke);
            }
        }
        travelled += seg;
    }
}

/// Successful wire drop: mark the provider pending, open the drawer, start
/// the `.connecting` breathe and kick off the provider's login flow.
fn login_start_flow(s: &mut UiState, p: usize, now: f64) {
    s.login_provider = p;
    s.login_drawer_open = true;
    if s.login_connected_providers[p] {
        return;
    }
    s.login_pending = Some(p);
    s.login_connecting_until = now + 0.98;
    if p == 0 {
        s.login_requested = true;
        s.login_status = "正在获取二维码…".to_string();
    } else {
        s.provider_browser_login = Some(p.min(3));
        s.login_status = "正在打开官方登录窗口…".to_string();
    }
}

/// `#login-auth-drawer.show` (`index.css:8920-8970`): full content width,
/// `padding: 14px`, `grid-template-columns: minmax(0, 1fr) 168px; gap: 14px`,
/// radius 15; copy + 156px QR in the body row and a right-aligned action row.
fn draw_login_drawer(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    s: &mut UiState,
    rect: Rect,
    top: f32,
) {
    // `.login-auth-body { display: grid; justify-items: center; gap: 8px }`
    // stacks the 156px shell and, with the manual cookie panel open, the
    // 137px `.qq-cookie-panel` under it.
    let body_h = if s.login_mode == 1 { 156.0 + 8.0 + 137.0 } else { 156.0 };
    let drawer_h = 14.0 + body_h + 14.0 + 30.0 + 14.0;
    let drawer = Rect::from_min_size(
        Pos2::new(rect.left() + 30.0, top),
        Vec2::new(rect.width() - 60.0, drawer_h),
    );
    // `linear-gradient(135deg, rgba(255,255,255,.035), rgba(255,255,255,.014))`
    // + `inset 0 1px 0 rgba(255,255,255,.06)`, border `.075`.
    rounded_gradient(painter, drawer, 15, |p| {
        let t = (((p.x - drawer.left()) + (p.y - drawer.top())) / (drawer.width() + drawer.height()))
            .clamp(0.0, 1.0);
        white_a((9.0 - 5.5 * t).clamp(0.0, 255.0) as u8)
    });
    painter.rect_stroke(drawer, corner(15), Stroke::new(1.0, white_a(19)), StrokeKind::Inside);

    let body_top = drawer.top() + 14.0;
    let col2_x = drawer.right() - 14.0 - 168.0;
    let px = drawer.left() + 14.0;
    // The copy column is centred against the body row (`align-items: center`):
    // h2 19 + 7 + desc 15 + 8 + status 22 = 72.
    let copy_top = body_top + ((body_h - 72.0) * 0.5).max(0.0);
    let meta = ["网易云音乐", "QQ 音乐", "酷狗音乐", "汽水音乐"][s.login_provider.min(3)];
    let title = if s.login_provider == 3 {
        "扫码登录汽水音乐".to_string()
    } else {
        format!("扫码登录{meta}")
    };
    text_l_bold(painter, Pos2::new(px, copy_top + 9.5), title, 15.0, ink());
    // `#login-modal-desc` copy per provider (`03-login-modal-flows.js:990`).
    let desc = match s.login_provider.min(3) {
        1 => "打开 QQ 音乐官方网页登录窗口 扫码，成功后会自动同步账号会话。",
        2 => "打开 酷狗音乐官方网页登录窗口 登录，成功后会自动同步账号会话。",
        3 => "使用已登录账号的 抖音 App 扫描官方二维码并确认，登录后可同步我的喜欢、歌单。",
        _ => "使用 网易云音乐 App 扫码，可同步歌单、红心与播客。",
    };
    text_l(painter, Pos2::new(px, copy_top + 33.5), truncate(desc, 336.0, 11.0), 11.0, white_a(122));
    let status = if s.login_status.is_empty() {
        "拖动接口到 MR 接入口后开始登录。"
    } else {
        s.login_status.as_str()
    };
    text_l(
        painter,
        Pos2::new(px, copy_top + 60.0),
        truncate(status, 336.0, 11.0),
        11.0,
        Color32::from_rgba_unmultiplied(244, 210, 138, 179),
    );

    // `.login-auth-drawer .qr-shell`: 156px, r12, centred in the 168 col.
    let qr = Rect::from_min_size(Pos2::new(col2_x + 6.0, body_top), Vec2::splat(156.0));
    // `.qr-shell.web-login-preview`: QQ/KG always show the official-window
    // card, NetEase once the manual cookie panel opens — a dark lime-tinted
    // card, not the white QR sheet.
    let preview = s.login_provider != 0 || s.login_mode == 1;
    if preview {
        painter.rect_filled(qr, corner(12), white_a(9));
        radial_glow(
            painter,
            qr.center() + Vec2::new(0.0, -12.0),
            qr.width() * 0.46,
            Color32::from_rgba_unmultiplied(191, 214, 107, 56),
        );
        painter.rect_stroke(
            qr,
            corner(12),
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(191, 214, 107, 66)),
            StrokeKind::Inside,
        );
    } else {
        painter.rect_filled(qr, corner(12), Color32::WHITE);
        painter.rect_stroke(
            qr,
            corner(12),
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(244, 210, 138, 46)),
            StrokeKind::Inside,
        );
    }
    match (preview, &s.qr_texture) {
        (false, Some(tex)) => {
            painter.image(
                tex.id(),
                qr.shrink(10.0),
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        (false, None) => {
            text_c(painter, qr.center(), "二维码加载中…", 11.0, Color32::from_rgb(40, 44, 50));
        }
        _ => {
            // `#qq-web-login-card .qq-login-mark`: the official-window card
            // replaces the QR for the bridge providers.
            text_c(
                painter,
                qr.center() + Vec2::new(0.0, -10.0),
                ["NE", "QQ", "KG", "QS"][s.login_provider.min(3)],
                18.0,
                Color32::from_rgba_unmultiplied(243, 255, 209, 224),
            );
            text_c(painter, qr.center() + Vec2::new(0.0, 14.0), "打开官方登录窗口", 9.0, white_a(150));
        }
    }

    // `.qq-cookie-panel.show`: 12 padding, r14, lime `.18` hairline.
    if s.login_mode == 1 {
        let panel = Rect::from_min_size(
            Pos2::new(col2_x, body_top + 164.0),
            Vec2::new(168.0, 137.0),
        );
        painter.rect_filled(panel, corner(14), white_a(9));
        painter.rect_stroke(
            panel,
            corner(14),
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(191, 214, 107, 46)),
            StrokeKind::Inside,
        );
        let input = Rect::from_min_size(
            Pos2::new(panel.left() + 12.0, panel.top() + 12.0),
            Vec2::new(144.0, 74.0),
        );
        painter.rect_filled(input, corner(10), Color32::from_rgba_unmultiplied(0, 0, 0, 56));
        painter.rect_stroke(input, corner(10), Stroke::new(1.0, white_a(20)), StrokeKind::Inside);
        let hint = match s.login_provider.min(3) {
            1 => "uin=...; qqmusic_key=...; qm_keyst=...",
            2 => "KuGoo=...; token=...; userid=...; kg_mid=...",
            _ => "MUSIC_U=...; __csrf=...",
        };
        let edit_rect = input.shrink2(Vec2::new(8.0, 6.0));
        let edit = egui::TextEdit::multiline(&mut s.provider_cookie_input)
            .frame(egui::Frame::default().fill(Color32::TRANSPARENT).inner_margin(egui::Margin::ZERO))
            .hint_text(hint)
            .text_color(ink())
            .font(FontId::proportional(11.0))
            .desired_width(edit_rect.width());
        ui.put(edit_rect, edit);
        // `.qq-cookie-actions`: note on the left, 保存 Cookie on the right.
        let note_y = input.bottom() + 9.0 + 13.0;
        let note = match s.login_provider.min(3) {
            1 => "从 y.qq.com 的登录会话导入。",
            2 => "从 kugou.com 的登录会话导入。",
            _ => "从 music.163.com 的登录会话导入。",
        };
        text_l(painter, Pos2::new(panel.left() + 12.0, note_y), truncate(note, 62.0, 10.0), 10.0, white_a(92));
        let save = Rect::from_min_size(
            Pos2::new(panel.right() - 12.0 - 72.0, note_y - 13.0),
            Vec2::new(72.0, 26.0),
        );
        if modal_button(ui, painter, save, "保存 Cookie", "login-cookie-save", true)
            && !s.provider_cookie_input.trim().is_empty()
        {
            s.provider_cookie_submit = true;
            s.login_status = "正在验证 Cookie…".to_string();
        }
    }

    // `.login-auth-actions`: right-aligned action row spanning both columns.
    let actions_y = drawer.bottom() - 14.0 - 30.0;
    let mut bx = drawer.right() - 14.0;
    let start_w = 92.0;
    let start = Rect::from_min_size(Pos2::new(bx - start_w, actions_y), Vec2::new(start_w, 30.0));
    bx -= start_w + 8.0;
    let toggle_w = 92.0;
    let toggle = Rect::from_min_size(Pos2::new(bx - toggle_w, actions_y), Vec2::new(toggle_w, 30.0));
    bx -= toggle_w + 8.0;
    let skip_w = 108.0;
    let skip = Rect::from_min_size(Pos2::new(bx - skip_w, actions_y), Vec2::new(skip_w, 30.0));
    if modal_button(ui, painter, skip, "先搜索一首歌", "login-skip", false) {
        s.login_open = false;
    }
    let toggle_label = if s.login_mode == 1 { "收起导入" } else { "Cookie 导入" };
    if modal_button(ui, painter, toggle, toggle_label, "login-cookie-toggle", false) {
        s.login_mode = if s.login_mode == 1 { 0 } else { 1 };
    }
    if modal_button(ui, painter, start, "开始登录", "login-start", true) {
        if s.login_provider == 0 {
            s.login_requested = true;
            s.login_status = "正在获取二维码…".to_string();
        } else {
            // QQ / Kugou / Qishui have no protocol-level QR: the official
            // page runs inside Chromium, exactly like MR's BrowserWindow.
            s.provider_browser_login = Some(s.login_provider.min(3));
            s.login_status = "正在打开官方登录窗口…".to_string();
        }
    }
}

// ---------------------------------------------------------------------------
// trial banner
// ---------------------------------------------------------------------------

/// `#trial-banner`: champagne pill under the search bar when the provider only
/// served a preview clip, with a 扫码登录 shortcut and a dismiss ×.
/// `#source-fallback-notice` (`index.css:11208`): 330px, top 72 right 24,
/// radius 14, `rgba(12,13,18,.86)` over blur 26 sat 1.25, head + close,
/// body line. Auto-hides after 7 s.
fn draw_fallback_notice(ui: &mut egui::Ui, painter: &egui::Painter, s: &mut UiState, full: Rect) {
    let Some((title, body)) = s.fallback_notice.clone() else {
        return;
    };
    if s.now - s.fallback_notice_at > 7.0 {
        s.fallback_notice = None;
        return;
    }
    let anim = ui.ctx().animate_bool_with_time_and_easing(
        egui::Id::new(("mineradio", "fallback-notice-anim")),
        true,
        0.26,
        anim::ease_out_cubic,
    );
    let w = 330.0f32.min(full.width() - 48.0);
    let rect = Rect::from_min_size(
        Pos2::new(full.right() - 24.0 - w, full.top() + 72.0 - 8.0 * (1.0 - anim)),
        Vec2::new(w, 86.0),
    );
    s.hot_rects.push(rect);
    let p = &painter_alpha(painter, anim);
    glass(s, rect, 14.0, [0.047, 0.051, 0.07, 0.86 * anim], 1.25, 1.0, 0.5, 26.0, anim);
    p.rect_filled(rect, corner(14), Color32::from_rgba_unmultiplied(12, 13, 18, 219));
    p.rect_stroke(rect, corner(14), Stroke::new(1.0, Color32::from_rgba_unmultiplied(157, 184, 207, 61)), StrokeKind::Inside);
    // `.source-fallback-title`: 12.5/700 `.35` `#eaf2ff`.
    text_l(p, Pos2::new(rect.left() + 14.0, rect.top() + 22.0), truncate(&title, w - 60.0, 12.5), 12.5, Color32::from_rgb(234, 242, 255));
    let close = Rect::from_center_size(Pos2::new(rect.right() - 26.0, rect.top() + 22.0), Vec2::splat(24.0));
    let cresp = interact(ui, close, "fallback-close", Sense::click());
    p.circle_filled(close.center(), 12.0, white_a(if cresp.hovered() { 26 } else { 12 }));
    text_c(p, close.center(), "×", 15.0, if cresp.hovered() { Color32::WHITE } else { white_a(158) });
    if cresp.clicked() {
        s.fallback_notice = None;
    }
    let body_galley = painter.layout(body, FontId::proportional(11.5), white_a(148), w - 28.0);
    painter.galley(Pos2::new(rect.left() + 14.0, rect.top() + 36.0), body_galley, white_a(148));
}

/// `#cuefield-feedback` (`index.css:11021`): 330px, bottom 112, radius 14,
/// champagne kicker + title + meta + three 顺滑/生硬/不确定 buttons.
fn draw_cuefield_feedback(ui: &mut egui::Ui, painter: &egui::Painter, s: &mut UiState, full: Rect) {
    let Some((title, meta)) = s.cuefield_feedback.clone() else {
        return;
    };
    let anim = ui.ctx().animate_bool_with_time_and_easing(
        egui::Id::new(("mineradio", "cuefield-feedback-anim")),
        true,
        0.28,
        anim::ease_out_cubic,
    );
    let w = 330.0f32.min(full.width() - 34.0);
    let rect = Rect::from_min_size(
        Pos2::new(full.center().x - w * 0.5, full.bottom() - 112.0 - 118.0 + 14.0 * (1.0 - anim)),
        Vec2::new(w, 118.0),
    );
    s.hot_rects.push(rect);
    let p = &painter_alpha(painter, anim);
    glass(s, rect, 14.0, [0.055, 0.05, 0.045, 0.80 * anim], 1.16, 1.0, 0.5, 24.0, anim);
    p.rect_filled(rect, corner(14), Color32::from_rgba_unmultiplied(16, 14, 12, 204));
    p.rect_stroke(rect, corner(14), Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 240, 196, 46)), StrokeKind::Inside);
    // `.cuefield-feedback-kicker`: 9px/800/ls 1.1 champagne `.72`.
    text_l(p, Pos2::new(rect.left() + 14.0, rect.top() + 20.0), "CUEFIELD · LOCAL FEEDBACK", 9.0, Color32::from_rgba_unmultiplied(255, 212, 128, 184));
    // `.cuefield-feedback-title`: 13px/700.
    text_l(p, Pos2::new(rect.left() + 14.0, rect.top() + 38.0), title, 13.0, Color32::from_rgba_unmultiplied(255, 250, 238, 235));
    text_l(p, Pos2::new(rect.left() + 14.0, rect.top() + 54.0), truncate(&meta, w - 28.0, 10.5), 10.5, white_a(140));
    let actions = ["顺滑", "生硬", "不确定"];
    let bw = (w - 28.0 - 14.0) / 3.0;
    let mut bx = rect.left() + 14.0;
    for (i, label) in actions.iter().enumerate() {
        let r = Rect::from_min_size(Pos2::new(bx, rect.top() + 70.0), Vec2::new(bw, 29.0));
        bx += bw + 7.0;
        let resp = interact(ui, r, &format!("cuefield-fb-{i}"), Sense::click());
        let h = hover_amount(ui, &resp);
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        p.rect_filled(
            r,
            corner(9),
            lerp_color(white_a(14), Color32::from_rgba_unmultiplied(255, 201, 104, 33), h),
        );
        p.rect_stroke(
            r,
            corner(9),
            Stroke::new(1.0, lerp_color(white_a(31), Color32::from_rgba_unmultiplied(255, 218, 144, 107), h)),
            StrokeKind::Inside,
        );
        text_c(p, r.center(), label, 11.0, white_a(209));
        if resp.clicked() {
            s.cuefield_feedback = None;
            s.toast("已记录本次过渡反馈");
        }
    }
}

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
    // Text by login / vip level (`P13:1248-1261`).
    let text = if s.login_ok && s.account_vip {
        "此歌曲需要单曲、专辑购买或更高权限"
    } else if s.login_ok {
        "此歌曲需 VIP · 当前仅播放试听片段"
    } else {
        "当前未登录 · 仅播放试听片段"
    };
    let text_w = painter
        .layout_no_wrap(text.to_string(), FontId::proportional(12.0), champagne())
        .size()
        .x;
    // `padding: 10px 18px 10px 14px`, gap 10 (`index.css:7541`); desktop top
    // 112 (`736`), stage 80.
    let login_btn = !s.login_ok;
    let w = 14.0 + 18.0 + 10.0 + text_w + if login_btn { 10.0 + 74.0 } else { 0.0 } + 10.0 + 20.0 + 18.0;
    let rect = Rect::from_center_size(
        Pos2::new(full.center().x, full.top() + 112.0 + 22.0 - 10.0 * (1.0 - show)),
        Vec2::new(w, 38.0),
    );
    let p = painter_alpha(painter, show);
    // rgba(244,210,138,.11) over blur(20px), 12px radius, champagne border.
    p.rect_filled(rect, corner(12), Color32::from_rgba_unmultiplied(244, 210, 138, 28));
    p.rect_stroke(
        rect,
        corner(12),
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(244, 210, 138, 102)),
        StrokeKind::Inside,
    );
    // Warning glyph (`.ic`).
    let ic = Pos2::new(rect.left() + 14.0 + 9.0, rect.center().y);
    p.circle_stroke(ic, 7.0, Stroke::new(1.2, champagne()));
    text_c(&p, ic, "!", 9.0, champagne());
    text_l(&p, Pos2::new(ic.x + 10.0, rect.center().y), text, 12.0, champagne());
    let mut x = ic.x + 10.0 + text_w + 10.0;
    if login_btn {
        // `#trial-login-btn`: white pill `rgba(255,255,255,.1)`, padding 4 10.
        let login = Rect::from_center_size(Pos2::new(x + 37.0, rect.center().y), Vec2::new(74.0, 24.0));
        let resp = interact(ui, login, "trial-login", Sense::click());
        let h = hover_amount(ui, &resp);
        p.rect_filled(login, corner(8), white_a((26.0 + 20.0 * h) as u8));
        text_c(&p, login.center(), "去登录", 10.0, Color32::WHITE);
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if resp.clicked() {
            s.login_open = true;
            s.login_requested = true;
            s.login_status = "正在获取二维码…".to_string();
        }
        x += 74.0 + 10.0;
    }
    let _ = x;
    // Dismiss ×.
    let close = Rect::from_center_size(
        Pos2::new(rect.right() - 18.0, rect.center().y),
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

/// Bottom-right transient notice for source resolution / mix analysis: a
/// small dark pill with a breathing dot, so switching a track shows what the
/// app is doing without taking over the top-centre toast lane.
fn draw_op_toast(painter: &egui::Painter, s: &mut UiState, full: Rect) {
    let Some((msg, until)) = s.op_toast.clone() else {
        return;
    };
    if s.now > until {
        s.op_toast = None;
        return;
    }
    let age = (s.now - s.op_toast_start).max(0.0);
    let remaining = (until - s.now).max(0.0);
    let fade_in = anim::ease_out_cubic((age / 0.16).clamp(0.0, 1.0) as f32);
    let fade_out = anim::smoothstep((remaining / 0.30).clamp(0.0, 1.0) as f32);
    let alpha = fade_in.min(fade_out);
    let text_w = painter
        .layout_no_wrap(msg.clone(), FontId::proportional(11.5), ink())
        .size()
        .x;
    let w = text_w + 46.0;
    let rect = Rect::from_min_size(
        Pos2::new(full.right() - 24.0 - w, full.bottom() - 118.0 - 30.0),
        Vec2::new(w, 30.0),
    )
    .translate(Vec2::new(0.0, 8.0 * (1.0 - fade_in)));
    let p = painter_alpha(painter, alpha);
    p.rect_filled(rect, corner(15), Color32::from_rgba_unmultiplied(16, 18, 22, 232));
    p.rect_stroke(rect, corner(15), Stroke::new(1.0, white_a(28)), StrokeKind::Inside);
    // Breathing activity dot.
    let pulse = 0.55 + 0.45 * (0.5 + 0.5 * (s.now as f32 * 6.0).sin());
    p.circle_filled(
        Pos2::new(rect.left() + 15.0, rect.center().y),
        3.4,
        Color32::from_rgba_unmultiplied(0, 245, 212, (220.0 * pulse) as u8),
    );
    p.circle_filled(
        Pos2::new(rect.left() + 15.0, rect.center().y),
        6.5,
        Color32::from_rgba_unmultiplied(0, 245, 212, (26.0 * pulse) as u8),
    );
    text_l(&p, Pos2::new(rect.left() + 27.0, rect.center().y), msg, 11.5, ink());
}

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
    // Original `#toast`: top 84 (desktop 60), padding `10px 18px`, radius 10,
    // 12.5px text / ls .5, `rgba(20,20,28,.44)`, border `rgba(255,255,255,.18)`,
    // `blur(28px) saturate(1.45)` (`index.css:10995`).
    let text_w = painter
        .layout_no_wrap(msg.clone(), FontId::proportional(12.5), ink())
        .size()
        .x;
    let w = (text_w + 36.0).clamp(120.0, 640.0);
    let rect = Rect::from_center_size(
        Pos2::new(full.center().x, full.top() + 84.0 + dy),
        Vec2::new(w, 38.0),
    );
    let p = painter_alpha(painter, alpha);
    glass(
        s,
        rect,
        10.0,
        [0.078, 0.078, 0.11, 0.44 * alpha],
        1.45,
        1.0,
        0.5 * alpha,
        28.0,
        alpha,
    );
    p.rect_stroke(rect, corner(10), Stroke::new(1.0, white_a((46.0 * alpha) as u8)), StrokeKind::Inside);
    text_c(&p, rect.center(), msg, 12.5, ink());
    if s.update_toast {
        // The "发现新版本" notice doubles as a shortcut to the release page.
        let resp = interact(ui, rect, "toast-update", Sense::click());
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if resp.clicked() {
            s.update_modal_open = true;
            s.toast = None;
            s.update_toast = false;
        }
    }
}

/// Bottom-left cover chip (original `#thumb-wrap`: 64×64 art, 8px radius,
/// title/artist beside it). Only shown when the player bar is hidden or the
/// stage is immersive, like the original's idle thumbnail.
fn draw_thumb(ui: &mut egui::Ui, painter: &egui::Painter, s: &mut UiState, full: Rect) {
    // `#thumb-wrap` gets `.visible` when playback starts and stays until
    // immersive mode hides it (`13-playback-start-audio.js:1100`,
    // `index.css:7341`).
    let show = s.playing && !s.immersive;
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
        Some(tex) => rounded_texture(&p, tex, art, 8),
        None => cover_art(&p, art, track.hue, 8),
    }
    let resp = interact(ui, art, "thumb-art", Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if resp.clicked() {
        s.home = false;
    }
    // `#thumb-info`: `gap:4px`, max-width 250; title 13/500 `.92`, artist
    // 11/300 `.45` ls .5 (`index.css:4972-5003`).
    let title_resp = interact(
        ui,
        Rect::from_min_size(Pos2::new(art.right() + 14.0, art.center().y - 14.0), Vec2::new(250.0, 15.0)),
        "thumb-title",
        Sense::click(),
    );
    let artist_resp = interact(
        ui,
        Rect::from_min_size(Pos2::new(art.right() + 14.0, art.center().y + 1.0), Vec2::new(250.0, 14.0)),
        "thumb-artist",
        Sense::click(),
    );
    let title_hover = title_resp.hovered() as u8 as f32;
    let artist_hover = artist_resp.hovered() as u8 as f32;
    for r in [&title_resp, &artist_resp] {
        if r.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if r.clicked() {
            s.track_detail_open = true;
        }
    }
    text_l(
        &p,
        Pos2::new(art.right() + 14.0, art.center().y - 8.0),
        truncate(&track.title, 250.0, 13.0),
        13.0,
        lerp_color(white_a(235), Color32::from_rgb(255, 240, 191), title_hover),
    );
    text_l(
        &p,
        Pos2::new(art.right() + 14.0, art.center().y + 10.0),
        truncate(&track.artist, 250.0, 11.0),
        11.0,
        lerp_color(white_a(115), Color32::from_rgb(255, 240, 191), artist_hover),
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
            let w = SEARCH_W_DIY.min(full.width() * 0.58);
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

    // `.visual-guide-scrim`: a 120° champagne → pink → dark gradient over a
    // radial spotlight (`index.css:11286`). egui has no gradient paint for a
    // masked region, so the same mix is approximated with flat bands + a
    // coral tint over the top-left quadrant.
    let scrim = Color32::from_rgba_unmultiplied(6, 6, 10, 168);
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

    // `.visual-guide-ring`: 1.5px `rgba(255,255,255,.74)` border, an outer
    // pink halo (`0 0 0 7px rgba(255,83,103,.13)` + `0 0 42px
    // rgba(255,83,103,.24)`), an inset champagne hairline at 6px and a
    // scanning white line along the top edge (`index.css:11302-11345`).
    for i in 0..6 {
        let t = i as f32 / 5.0;
        painter.rect_stroke(
            ring.expand(1.0 + 6.0 * (1.0 - t)),
            corner(radius + 2),
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 83, 103, (10.0 * t) as u8)),
            StrokeKind::Outside,
        );
    }
    painter.rect_stroke(
        ring,
        corner(radius),
        Stroke::new(1.5, Color32::from_rgba_unmultiplied(255, 255, 255, 189)),
        StrokeKind::Inside,
    );
    painter.rect_stroke(
        ring.shrink(6.0),
        corner((radius as i32 - 6).max(1) as u8),
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(244, 210, 138, 87)),
        StrokeKind::Inside,
    );
    // `visual-guide-scan`: a 1px white line sweeping the ring top-to-bottom on
    // a 1.8 s cycle.
    let scan_t = ((s.now % 1.8) / 1.8) as f32;
    let scan_y = ring.top() + ring.height() * scan_t;
    painter.line_segment(
        [
            Pos2::new(ring.left() + 10.0, scan_y),
            Pos2::new(ring.right() - 10.0, scan_y),
        ],
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, (110.0 * (1.0 - (scan_t - 0.5).abs() * 2.0).max(0.0)) as u8)),
    );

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
    // `#drop-overlay`: `rgba(0,0,0,.85)` + `blur(10px)`; the `.drop-text` box
    // is a 50×70 padded, 20px-radius dashed frame (`index.css:10904-10928`).
    painter.rect_filled(full, corner(0), black_a(217));
    let text_w: f32 = 18.0 * 5.0 + 3.0 * 6.0 * 4.0;
    let frame = Rect::from_center_size(
        full.center(),
        Vec2::new((text_w + 140.0).max(320.0), 18.0 + 100.0),
    );
    let dash = 12.0;
    let mut x = frame.left();
    while x < frame.right() {
        let x2 = (x + dash).min(frame.right());
        painter.line_segment(
            [Pos2::new(x, frame.top()), Pos2::new(x2, frame.top())],
            Stroke::new(2.0, white_a(51)),
        );
        painter.line_segment(
            [Pos2::new(x, frame.bottom()), Pos2::new(x2, frame.bottom())],
            Stroke::new(2.0, white_a(51)),
        );
        x += dash * 2.0;
    }
    let mut y = frame.top();
    while y < frame.bottom() {
        let y2 = (y + dash).min(frame.bottom());
        painter.line_segment(
            [Pos2::new(frame.left(), y), Pos2::new(frame.left(), y2)],
            Stroke::new(2.0, white_a(51)),
        );
        painter.line_segment(
            [Pos2::new(frame.right(), y), Pos2::new(frame.right(), y2)],
            Stroke::new(2.0, white_a(51)),
        );
        y += dash * 2.0;
    }
    // `.drop-text`: 18px / 300 / ls 3, `rgba(255,255,255,.65)`.
    painter.text(
        full.center(),
        Align2::CENTER_CENTER,
        "拖 放 音 乐 或 封 面",
        FontId::proportional(18.0),
        white_a(166),
    );
}
