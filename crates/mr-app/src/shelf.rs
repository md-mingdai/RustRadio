//! 3D playlist shelf: a right-hand cover-flow of glass playlist cards.
//!
//! Port of the original `04-shelf` module. The cards, the second-level
//! detail panel and its rows are CPU canvases ([`mr_scene::ShelfCanvas`],
//! the CanvasTexture analogue) mapped onto world-space planes inside the
//! wgpu scene (`mr_scene::ShelfStage`); this module owns the layout state,
//! builds the per-frame [`mr_scene::ShelfFrame`] and resolves pointer hits
//! by inverting the projected quads back to canvas UVs. Mouse wheel /
//! vertical drag scroll the stack, clicking a side card re-centres it, the
//! centre card opens the detail list (or plays from the `播放歌单` region),
//! right-click toggles the pin and Escape closes.
//!
//! State lives in [`ShelfState`] on `UiState` so both the windowed app and the
//! headless shot tool (`--scenario shelf`) render the exact same thing.

use egui::{
    Align2, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2,
};

use mr_scene::ShelfCanvas;

use crate::anim::{self, Animated, Easing};

/// Half of the original 720×360 shelf canvas.
const BASE_W: f32 = 336.0;
/// The centred card's left edge sits at `screen.right() - ANCHOR_X`.
const ANCHOR_X: f32 = 360.0;

// -- motion timings (original shelf summon / detail settings) ---------------
/// `shelfSummonOpenDuration: 0.91` in the original FX defaults.
const SUMMON_OPEN_S: f32 = 0.91;
/// `shelfSummonCloseDuration: 0.46`.
const SUMMON_CLOSE_S: f32 = 0.46;
/// `shelfDetailOpenDuration: 0.6`.
const DETAIL_OPEN_S: f32 = 0.60;
/// `shelfDetailCloseDuration: 0.18`.
const DETAIL_CLOSE_S: f32 = 0.18;
/// Card hover lift / row highlight fade (original list rows .18–.22s).
const HOVER_S: f32 = 0.14;
const ROW_HOVER_S: f32 = 0.18;

const DEMO_TRACKS: [(&str, &str, u32); 6] = [
    ("Burning Man", "Patterns", 230),
    ("城外月光", "蓝心慈Cariny", 254),
    ("01 No doubt", "Naoki Sato", 198),
    ("世纪末寂夜", "icyball 冰球乐团", 242),
    ("卸载", "杨默依Moi", 208),
    ("夜航星", "不才", 265),
];

/// One row of the second-level playlist detail.
#[derive(Clone, Debug, Default)]
pub struct ShelfTrack {
    /// Provider id (used for the row like toggle).
    pub id: String,
    pub title: String,
    pub artist: String,
    pub duration: u32,
    pub cover_url: Option<String>,
    /// 红心 state, mirrored from the shell's `liked_ids`.
    pub liked: bool,
}

// ---------------------------------------------------------------------------
// state
// ---------------------------------------------------------------------------

/// Where the card stack is anchored.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ShelfLayout {
    /// Right-hand rail (default, matches the original side shelf).
    Side,
    /// Centred stage under the player console (reserved for M-later).
    Stage,
}

#[derive(Clone)]
pub struct ShelfPlaylist {
    pub name: String,
    pub count: u32,
    pub source: &'static str,
    pub hue: f32,
    /// NetEase playlist id (empty for local/demo rows).
    pub id: String,
    /// Creator nickname shown on the card.
    pub creator: String,
    pub cover_url: Option<String>,
}

fn playlist(name: &str, count: u32, source: &'static str, hue: f32) -> ShelfPlaylist {
    ShelfPlaylist {
        name: name.to_string(),
        count,
        source,
        hue,
        id: String::new(),
        creator: String::new(),
        cover_url: None,
    }
}

fn demo_playlists() -> Vec<ShelfPlaylist> {
    vec![
        playlist("我的歌单", 55, "NE", 0.55),
        playlist("你喜欢的歌曲重新上架", 36, "NE", 0.94),
        playlist("6.30", 341, "NE", 0.08),
        playlist("第二级", 264, "QQ", 0.85),
        playlist("第一级", 277, "KG", 0.02),
        playlist("Burning Man", 3, "LOCAL", 0.98),
        playlist("深夜驾驶", 88, "QS", 0.62),
    ]
}

pub struct ShelfState {
    /// Whether the shelf is requested open (drives the transition target).
    pub open: bool,
    /// Right-click pins the shelf; shown as a champagne chip.
    pub pinned: bool,
    /// Index (fractional during transitions) of the centred card.
    pub center: f32,
    /// Playlist whose second-level detail panel is showing.
    pub detail: Option<usize>,
    /// NetEase id of the opened playlist; the song response matches on this
    /// rather than on the row index (a refreshed list can reorder rows).
    pub detail_id: Option<String>,
    /// The song fetch for the opened sheet came back empty.
    pub detail_error: bool,
    pub layout: ShelfLayout,
    pub playlists: Vec<ShelfPlaylist>,
    /// Demo "试听" transport inside the detail panel.
    pub preview_playing: bool,
    pub selected_track: Option<usize>,

    // -- transition state ---------------------------------------------------
    open_anim: Animated,
    detail_anim: Animated,
    center_anim: f32,
    /// Last opened detail index, kept while the close fade plays out.
    detail_cache: Option<usize>,
    started: bool,
    wheel_accum: f32,
    drag_accum: f32,
    /// Card-rail rect of the last drawn frame (the app uses it to keep the
    /// scene wheel-zoom off the shelf).
    pub last_rail: Rect,
    /// Pointer parallax, eased every frame (`pointerParallax *= 0.040` in the
    /// original, i.e. a ~0.25 s follow).
    parallax: (f32, f32),
    /// Songs of the currently opened detail playlist.
    pub tracks: Vec<ShelfTrack>,
    /// Texture cache shared with the shell (cloned handle per frame).
    pub covers: std::collections::HashMap<String, egui::TextureHandle>,
    /// Decoded RGBA pixels of the same covers (the 3D card canvases need
    /// raw pixels, not egui textures).
    pub cover_pixels: std::collections::HashMap<String, (u32, u32, Vec<u8>)>,
    /// Scene frame built by the last `draw` (consumed by the next scene
    /// callback; the shelf lives inside the wgpu scene, not in egui).
    pub scene: Option<mr_scene::ShelfFrame>,
    /// Art revision counter: bumping it invalidates cached card canvases.
    pub art_rev: u64,
    /// Particle-group rotation (cards share the cover cloud's world
    /// quaternion, `01-manager-core.js:774-793`).
    pub group_rot: [f32; 2],
    /// Camera of the frame being laid out (hit projection) and the scene
    /// aspect; set by the shell before `ui::draw`.
    pub scene_camera: Option<mr_scene::OrbitCamera>,
    pub scene_aspect: f32,
    /// Audio levels feeding the card textures (progress line / beat pulse).
    pub audio_bass: f32,
    pub audio_beat: f32,
    /// Per-card eased hover lift (`card.floatMix`).
    hover_mix: Vec<f32>,
    /// Card textures cached by content hash.
    card_textures: std::collections::HashMap<u64, std::sync::Arc<mr_scene::ShelfTexture>>,
    /// Row scroller inside the detail panel (`centerSmooth` of the list).
    pub detail_center: f32,
    detail_center_anim: f32,
    /// Wall clock the current detail panel opened (row stagger anchor).
    detail_open_at: f64,
    detail_opened_for: Option<usize>,
    /// Detail panel + row canvases by content signature.
    detail_panel_tex: Option<(u64, std::sync::Arc<mr_scene::ShelfTexture>)>,
    row_textures: std::collections::HashMap<u64, std::sync::Arc<mr_scene::ShelfTexture>>,
    /// Monotonic revision for the animated panel sweep strip.
    sweep_rev: u64,
    /// Row action requests consumed by the shell.
    pub like_track: Option<(String, bool)>,
    pub collect_track: Option<usize>,
    pub queue_next: Option<usize>,
    /// Panel bbox of the last frame (wheel/drag zone over the detail list).
    last_detail_rail: Rect,
    /// Cover URLs the shell should fetch.
    pub cover_requests: Vec<String>,
    /// Provider request the app should issue: (playlist id, or track index).
    pub load_playlist: Option<String>,
    pub play_track: Option<usize>,
    /// Wall clock the shelf started opening (per-card summon stagger anchor).
    opened_at: f64,
    /// Open state of the previous frame (detects false -> true).
    was_open: bool,
}

impl Default for ShelfState {
    fn default() -> Self {
        Self::new()
    }
}

impl ShelfState {
    pub fn new() -> Self {
        Self {
            open: false,
            pinned: false,
            center: 0.0,
            detail: None,
            detail_id: None,
            detail_error: false,
            layout: ShelfLayout::Side,
            playlists: demo_playlists(),
            preview_playing: false,
            selected_track: None,
            open_anim: Animated::new(0.0),
            detail_anim: Animated::new(0.0),
            center_anim: 0.0,
            detail_cache: None,
            started: false,
            wheel_accum: 0.0,
            drag_accum: 0.0,
            last_rail: Rect::NOTHING,
            parallax: (0.0, 0.0),
            tracks: Vec::new(),
            covers: std::collections::HashMap::new(),
            cover_pixels: std::collections::HashMap::new(),
            scene: None,
            art_rev: 1,
            group_rot: [0.0, 0.0],
            scene_camera: None,
            scene_aspect: 1.0,
            audio_bass: 0.0,
            audio_beat: 0.0,
            hover_mix: Vec::new(),
            card_textures: std::collections::HashMap::new(),
            detail_center: 0.0,
            detail_center_anim: 0.0,
            detail_open_at: -10.0,
            detail_opened_for: None,
            detail_panel_tex: None,
            row_textures: std::collections::HashMap::new(),
            sweep_rev: 0,
            like_track: None,
            collect_track: None,
            queue_next: None,
            last_detail_rail: Rect::NOTHING,
            cover_requests: Vec::new(),
            load_playlist: None,
            play_track: None,
            opened_at: -10.0,
            was_open: false,
        }
    }

    /// Open the shelf when closed, close it (and its detail) when open.
    /// Current open-transition value (0 hidden .. 1 fully summoned).
    pub fn open_mix(&self) -> f32 {
        self.open_anim.value()
    }

    pub fn toggle(&mut self) {
        if self.open {
            self.close();
        } else {
            self.open = true;
        }
    }

    pub fn close(&mut self) {
        self.open = false;
        self.pinned = false;
        self.detail = None;
        self.detail_id = None;
        self.wheel_accum = 0.0;
        self.drag_accum = 0.0;
    }

    /// Escape closes the detail panel first, then the shelf itself.
    /// Returns true when the shelf consumed the key press.
    pub fn on_escape(&mut self) -> bool {
        if !self.open {
            return false;
        }
        if self.detail.take().is_none() {
            self.close();
        }
        true
    }

    fn toggle_pin(&mut self) {
        self.pinned = !self.pinned;
    }

    pub fn step(&mut self, dir: i32) {
        let max = self.playlists.len().saturating_sub(1) as f32;
        self.center = (self.center + dir as f32).clamp(0.0, max);
    }
}

fn smooth(cur: &mut f32, target: f32, k: f32) {
    *cur += (target - *cur) * k;
    if (target - *cur).abs() < 0.001 {
        *cur = target;
    }
}

/// Smoothed hover amount in `0..=1`, sharing the UI's `.14s` hover fade.
fn hover_amount(ui: &egui::Ui, resp: &egui::Response, secs: f32) -> f32 {
    ui.ctx().animate_bool_with_time_and_easing(
        resp.id.with("shelf-hover"),
        resp.hovered(),
        secs,
        anim::ease_out_cubic,
    )
}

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

// ---------------------------------------------------------------------------
// shelf
// ---------------------------------------------------------------------------

pub fn draw(ui: &mut egui::Ui, painter: &egui::Painter, s: &mut ShelfState, full: Rect) {
    let now = ui.input(|i| i.time);
    let dt = anim::frame_dt(ui);
    let first = !s.started;
    s.started = true;

    let max_center = s.playlists.len().saturating_sub(1) as f32;
    s.center = s.center.clamp(0.0, max_center);

    // Open / close uses the original shelf summon durations (0.91s / 0.46s);
    // the detail panel opens in 0.6s and closes in 0.18s. The first frame
    // snaps so the headless screenshot tool always captures a settled shelf.
    let open_target = if s.open { 1.0 } else { 0.0 };
    let detail_target = if s.open && s.detail.is_some() { 1.0 } else { 0.0 };
    s.open_anim
        .set(open_target, if s.open { SUMMON_OPEN_S } else { SUMMON_CLOSE_S });
    s.detail_anim.set(
        detail_target,
        if detail_target > 0.5 { DETAIL_OPEN_S } else { DETAIL_CLOSE_S },
    );
    if s.open && !s.was_open {
        s.opened_at = now;
    }
    s.was_open = s.open;
    if first {
        // A snapped shelf is fully summoned from the start.
        if open_target > 0.5 {
            s.opened_at = now - SUMMON_OPEN_S as f64 * 2.0;
        }
        s.open_anim.snap(open_target);
        s.detail_anim.snap(detail_target);
        s.center_anim = s.center;
        s.detail_cache = s.detail;
    } else {
        s.open_anim.update(
            dt,
            if s.open { Easing::Bezier16_1_3_1 } else { Easing::OutCubic },
        );
        s.detail_anim.update(
            dt,
            if detail_target > 0.5 { Easing::Bezier16_1_3_1 } else { Easing::InCubic },
        );
        let k = 1.0 - (-dt * 13.0).exp();
        smooth(&mut s.center_anim, s.center, k);
    }
    if s.detail.is_some() {
        s.detail_cache = s.detail;
    }
    // Row-list timeline anchor + scroller smoothing (`centerSmooth` 0.18).
    if s.detail != s.detail_opened_for {
        s.detail_opened_for = s.detail;
        if s.detail.is_some() {
            s.detail_open_at = now;
            s.detail_center = 0.0;
            s.detail_center_anim = 0.0;
        }
    }
    let max_dc = s.tracks.len().saturating_sub(1) as f32;
    s.detail_center = s.detail_center.clamp(0.0, max_dc);
    s.detail_center_anim += (s.detail_center - s.detail_center_anim) * 0.18;
    if (s.detail_center - s.detail_center_anim).abs() < 0.001 {
        s.detail_center_anim = s.detail_center;
    }
    if !s.open {
        // Only clear the detail while the shelf's own close animation is
        // still running; the queue panel uses `detail` as its inline
        // expansion state, and it must survive while the 3D shelf is closed.
        if s.open_anim.value() > 0.01 {
            s.detail = None;
            s.detail_id = None;
            s.detail_error = false;
        }
        if s.open_anim.value() < 0.01 {
            return;
        }
    }
    let vis = s.open_anim.value().clamp(0.0, 1.0);
    if vis < 0.01 {
        return;
    }
    // Pointer parallax: normalized [-1,1], eased with the original 0.040
    // per-frame factor (≈0.25 s follow at 60 Hz).
    let target_par = ui
        .input(|i| i.pointer.hover_pos())
        .map(|p| {
            (
                ((p.x - full.center().x) / full.width().max(1.0) * 2.0).clamp(-1.0, 1.0),
                ((p.y - full.center().y) / full.height().max(1.0) * 2.0).clamp(-1.0, 1.0),
            )
        })
        .unwrap_or((0.0, 0.0));
    let par_k = 1.0 - 0.040f32.powf(dt * 60.0);
    s.parallax.0 += (target_par.0 - s.parallax.0) * par_k;
    s.parallax.1 += (target_par.1 - s.parallax.1) * par_k;

    // A little slide-in from the right edge while fading in.
    let slide = (1.0 - vis) * 80.0;
    let cards_cy = full.center().y - 6.0 + slide * 0.35;
    let rail_h = (full.height() - 220.0).clamp(380.0, 680.0);
    let anchor_left = match s.layout {
        ShelfLayout::Side => full.right() - ANCHOR_X + slide,
        ShelfLayout::Stage => full.center().x - BASE_W * 0.5 + slide,
    };
    let rail_left = match s.layout {
        ShelfLayout::Side => anchor_left - 16.0,
        ShelfLayout::Stage => anchor_left - 32.0,
    };
    let rail = Rect::from_min_size(
        Pos2::new(rail_left, cards_cy - rail_h * 0.5),
        Vec2::new(ANCHOR_X + 40.0, rail_h),
    );
    s.last_rail = rail;

    let detail_sel = s.detail.or(s.detail_cache);

    // Vertical drag over the rail scrolls the stack (the wheel is handled
    // below). Clicks are resolved against the projected card / detail
    // polygons further down — the cards are scene quads, not egui widgets.
    let rail_drag = interact(ui, rail, "shelf-drag", Sense::drag());
    if rail_drag.dragged() {
        s.drag_accum = (s.drag_accum + rail_drag.drag_delta().y).clamp(-160.0, 160.0);
        let mut steps = 0;
        while s.drag_accum >= 52.0 {
            s.drag_accum -= 52.0;
            steps -= 1;
        }
        while s.drag_accum <= -52.0 {
            s.drag_accum += 52.0;
            steps += 1;
        }
        if steps != 0 {
            s.step(steps);
        }
    }
    let pointer = ui.input(|i| i.pointer.hover_pos());
    let scroll = ui.input(|i| i.smooth_scroll_delta.y);
    if let Some(p) = pointer {
        if s.detail.is_some() && s.last_detail_rail.contains(p) && scroll.abs() > 0.01 {
            let dir = if scroll < 0.0 { 1.0 } else { -1.0 };
            s.detail_center += dir;
        } else if rail.contains(p) && scroll.abs() > 0.01 {
            s.wheel_accum = (s.wheel_accum + scroll).clamp(-144.0, 144.0);
            let mut steps = 0;
            while s.wheel_accum >= 36.0 {
                s.wheel_accum -= 36.0;
                steps -= 1;
            }
            while s.wheel_accum <= -36.0 {
                s.wheel_accum += 36.0;
                steps += 1;
            }
            if steps != 0 {
                s.step(steps);
            }
        }
    }

    // --- 3D cards ---------------------------------------------------------
    // The cards are textured planes inside the scene (`04-shelf/
    // 01-manager-core.js`), so build the shelf frame here and project the
    // quads back to screen for the pointer tests. The scene callback picks
    // the frame up on the next paint (same one-frame latency as the glass).
    let vp = s
        .scene_camera
        .map(|cam| cam.view_proj(s.scene_aspect.max(0.01)));
    let pointer = ui.input(|i| i.pointer.hover_pos());
    let click = ui.input(|i| i.pointer.primary_clicked());
    let secondary = ui.input(|i| i.pointer.secondary_clicked());
    let detail_open = s.detail.is_some();
    // Header / close / pin chrome floats above the card stack; pointer
    // events there must not fall through to the card polygons.
    let close_cx = (rail.right() - 34.0).min(full.right() - 30.0);
    let close_rect = Rect::from_center_size(
        Pos2::new(close_cx, rail.top() + 24.0),
        Vec2::splat(26.0),
    );
    let pin_rect = Rect::from_center_size(
        Pos2::new(close_rect.center().x - 64.0, close_rect.center().y),
        Vec2::new(64.0, 24.0),
    );
    let head_rect = Rect::from_min_size(
        Pos2::new(rail.left() + 12.0, rail.top() + 12.0),
        Vec2::new(128.0, 40.0),
    );
    let over_chrome = |p: Pos2| {
        head_rect.contains(p) || close_rect.contains(p) || pin_rect.contains(p)
    };

    let mut order: Vec<(usize, f32)> = (0..s.playlists.len())
        .map(|i| (i, (i as f32 - s.center_anim).abs()))
        .filter(|(_, d)| *d <= 5.5)
        .collect();
    order.sort_by(|a, b| b.1.total_cmp(&a.1));

    // Detail panel + rows first: they sit in front of the card stack, so the
    // pointer tests below must know their polygons.
    let mut row_hits: Vec<(usize, [Pos2; 4])> = Vec::new();
    let mut panel_poly = [Pos2::ZERO; 4];
    let mut detail_front = false;
    let mut detail_quads: Vec<mr_scene::ShelfQuad> = Vec::new();
    let mut detail_group = None;
    if s.detail_anim.value() > 0.01 {
        if let Some(sel) = detail_sel {
            if let Some((dquads, group, rhits, ppoly)) = build_detail(s, full, now, vis, sel) {
                detail_quads = dquads;
                detail_group = Some(group);
                row_hits = rhits;
                panel_poly = ppoly;
                detail_front = true;
                let mut bb = Rect::NOTHING;
                for pt in panel_poly {
                    bb = bb.union(Rect::from_min_max(pt, pt));
                }
                if bb.is_positive() {
                    s.last_detail_rail = bb;
                }
            }
        }
    }
    let over_panel = |p: Pos2| detail_front && quad_uv(&panel_poly, p).is_some();

    if s.hover_mix.len() != s.playlists.len() {
        s.hover_mix = vec![0.0; s.playlists.len()];
    }
    // Front-most projected card under the pointer.
    let mut hover_card: Option<(usize, [f32; 2])> = None;
    if let (Some(vp), Some(p)) = (vp, pointer.filter(|p| !over_chrome(*p) && !over_panel(*p))) {
        for (idx, _) in &order {
            let pose = card_pose(s, *idx, now, vis, 0.0, detail_open);
            let ndc = mr_scene::project_pose(&vp, s.group_rot, pose.center, pose.size, pose.rot);
            let poly = poly_screen(&ndc, full);
            if let Some(uv) = quad_uv(&poly, p) {
                hover_card = Some((*idx, uv));
                break;
            }
        }
    }
    // Hover lift eases 0.20 up / 0.13 down per frame (`card.floatMix`).
    for idx in 0..s.playlists.len() {
        let target = if hover_card.map(|h| h.0) == Some(idx) && !detail_open {
            1.0
        } else {
            0.0
        };
        let k = if target > s.hover_mix[idx] { 0.20 } else { 0.13 };
        s.hover_mix[idx] += (target - s.hover_mix[idx]) * k;
        if s.hover_mix[idx] < 0.004 {
            s.hover_mix[idx] = 0.0;
        }
    }
    if hover_card.is_some() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    // Card canvases are cached by content signature; rebuild on cover load,
    // centre/selection change or a beat-pulse bucket change.
    let mut frame = mr_scene::ShelfFrame {
        visible: vis,
        rot: s.group_rot,
        quads: Vec::new(),
        detail_group: None,
    };
    let mut hits: Vec<(usize, [Pos2; 4])> = Vec::new();
    let mut bbox = Rect::NOTHING;
    for (idx, _) in &order {
        let idx = *idx;
        let lift = s.hover_mix[idx];
        let pose = card_pose(s, idx, now, vis, lift, detail_open);
        let center = (idx as f32 - s.center_anim).abs() < 0.5;
        let pl = s.playlists[idx].clone();
        if let Some(url) = &pl.cover_url {
            if !s.cover_pixels.contains_key(url) && !s.cover_requests.iter().any(|u| u == url) {
                s.cover_requests.push(url.clone());
            }
        }
        let cover = pl.cover_url.as_ref().and_then(|u| s.cover_pixels.get(u));
        let has_cover = cover.is_some();
        // Only the centred card animates its beat line / pulse bucket in the
        // original (`cardDrawSignature`); rebuilding every side card per beat
        // would re-rasterise 11 full canvases a second.
        let (bass, beat) = if center {
            (s.audio_bass, s.audio_beat)
        } else {
            (0.0, 0.0)
        };
        let rev = card_signature(&pl, idx, center, has_cover, bass, beat);
        let tex = if let Some(t) = s.card_textures.get(&rev) {
            t.clone()
        } else {
            let mut built = build_card_texture(&pl, center, cover, bass);
            // The stage caches uploads by `rev`; use the content signature.
            built.rev = rev;
            let built = std::sync::Arc::new(built);
            s.card_textures.insert(rev, built.clone());
            built
        };
        if s.card_textures.len() > 240 {
            let keep = rev;
            s.card_textures.retain(|k, _| *k == keep);
        }
        if let Some(vp) = vp {
            let ndc =
                mr_scene::project_pose(&vp, s.group_rot, pose.center, pose.size, pose.rot);
            let poly = poly_screen(&ndc, full);
            for pt in poly {
                bbox = bbox.union(Rect::from_min_max(pt, pt));
            }
            hits.push((idx, poly));
        }
        frame.quads.push(mr_scene::ShelfQuad {
            tex,
            center: pose.center,
            size: pose.size,
            rot: pose.rot,
            opacity: pose.opacity,
            order: pose.order,
            dim: if detail_open {
                if center { 0.42 } else { 0.25 }
            } else {
                1.0
            },
            in_detail: false,
        });
    }
    frame.quads.extend(detail_quads);
    frame.detail_group = detail_group;
    s.scene = Some(frame);
    if bbox.is_positive() {
        s.last_rail = bbox.expand(6.0);
    }

    // Card clicks (`05-card-interactions.js`): centre card → play region
    // (`uv .49-.72 × .13-.42`) starts playback, otherwise the detail panel
    // opens; side cards re-centre; empty space dismisses / unpins.
    if click {
        if let Some(p) = pointer.filter(|p| !over_chrome(*p)) {
            let mut handled = false;
            // Detail rows and the panel sit in front of every card.
            if detail_front {
                for (row_idx, poly) in row_hits.iter().rev() {
                    if let Some(uv) = quad_uv(poly, p) {
                        handled = true;
                        let region = if (0.20..0.82).contains(&uv[1]) {
                            if (0.61..0.68).contains(&uv[0]) {
                                0
                            } else if (0.68..0.75).contains(&uv[0]) {
                                1
                            } else if (0.75..0.82).contains(&uv[0]) {
                                2
                            } else {
                                3
                            }
                        } else {
                            3
                        };
                        match region {
                            0 => {
                                if let Some(t) = s.tracks.get_mut(*row_idx) {
                                    t.liked = !t.liked;
                                    if !t.id.is_empty() {
                                        s.like_track = Some((t.id.clone(), t.liked));
                                    }
                                }
                            }
                            1 => s.collect_track = Some(*row_idx),
                            2 => s.queue_next = Some(*row_idx),
                            _ => s.play_track = Some(*row_idx),
                        }
                        break;
                    }
                }
                if !handled && over_panel(p) {
                    handled = true;
                }
            }
            if !handled && detail_front {
                // Clicking anywhere off the list closes it first.
                s.detail = None;
                s.detail_id = None;
                s.detail_error = false;
            }
            if !handled {
                for (idx, poly) in hits.iter().rev() {
                    if let Some(uv) = quad_uv(poly, p) {
                        handled = true;
                        if (*idx as f32 - s.center).abs() < 0.5 {
                            s.detail = Some(*idx);
                            s.selected_track = None;
                            s.tracks.clear();
                            s.detail_id = None;
                            s.detail_error = false;
                            if let Some(pl) = s.playlists.get(*idx) {
                                if !pl.id.is_empty() {
                                    s.detail_id = Some(pl.id.clone());
                                    s.load_playlist = Some(pl.id.clone());
                                }
                            }
                            let in_play = (0.49..=0.72).contains(&uv[0])
                                && (0.13..=0.42).contains(&uv[1]);
                            if in_play {
                                s.play_track = Some(0);
                            }
                        } else {
                            s.center = *idx as f32;
                        }
                        break;
                    }
                }
            }
            if !handled {
                // Empty rail space unpins; anywhere else dismisses the shelf
                // (original empty-click behaviour).
                if s.last_rail.contains(p) && s.pinned {
                    s.pinned = false;
                } else {
                    s.open = false;
                }
            }
        }
    }
    if secondary && pointer.map(|p| s.last_rail.contains(p)).unwrap_or(false) {
        s.toggle_pin();
    }

    // Floating header + corner controls (registered last so they stay on top
    // of any card that reaches into the top-right corner).
    let head = Rect::from_min_size(
        Pos2::new(rail.left() + 12.0, rail.top() + 12.0),
        Vec2::new(128.0, 40.0),
    );
    painter.rect_filled(head, corner(12), black_a((70.0 * vis) as u8));
    painter.rect_stroke(
        head,
        corner(12),
        Stroke::new(1.0, white_a((12.0 * vis) as u8)),
        StrokeKind::Inside,
    );
    text_l(
        painter,
        Pos2::new(head.left() + 10.0, head.top() + 14.0),
        "PLAYLIST SHELF",
        8.5,
        white_a((140.0 * vis) as u8),
    );
    text_l(
        painter,
        Pos2::new(head.left() + 10.0, head.top() + 29.0),
        "歌单架 · 滚轮切换",
        10.5,
        Color32::from_rgba_unmultiplied(232, 236, 239, (205.0 * vis) as u8),
    );

    let close_cx = (rail.right() - 34.0).min(full.right() - 30.0);
    let close = Rect::from_center_size(
        Pos2::new(close_cx, rail.top() + 24.0),
        Vec2::splat(26.0),
    );
    let close_resp = interact(ui, close, "shelf-close", Sense::click());
    let close_h = hover_amount(ui, &close_resp, HOVER_S);
    painter.circle_filled(
        close.center(),
        13.0,
        lerp_color(
            black_a((120.0 * vis) as u8),
            white_a((36.0 * vis) as u8),
            close_h,
        ),
    );
    painter.circle_stroke(
        close.center(),
        13.0,
        Stroke::new(1.0, white_a((26.0 * vis) as u8)),
    );
    text_c(
        painter,
        close.center(),
        "×",
        14.0,
        lerp_color(white_a((176.0 * vis) as u8), ink(), close_h),
    );
    if close_resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if close_resp.clicked() {
        s.close();
    }

    let pin = Rect::from_center_size(
        Pos2::new(close.center().x - 64.0, close.center().y),
        Vec2::new(64.0, 24.0),
    );
    let pin_resp = interact(ui, pin, "shelf-pin", Sense::click());
    let pin_h = hover_amount(ui, &pin_resp, HOVER_S);
    let pinned = s.pinned;
    painter.rect_filled(
        pin,
        corner(12),
        if pinned {
            champagne_a((38.0 * vis) as u8)
        } else {
            lerp_color(
                black_a((110.0 * vis) as u8),
                white_a((16.0 * vis) as u8),
                pin_h,
            )
        },
    );
    painter.rect_stroke(
        pin,
        corner(12),
        Stroke::new(
            1.0,
            if pinned {
                champagne_a((70.0 * vis) as u8)
            } else {
                white_a((18.0 * vis) as u8)
            },
        ),
        StrokeKind::Inside,
    );
    text_c(
        painter,
        pin.center(),
        if pinned { "已固定" } else { "固定" },
        9.5,
        if pinned {
            champagne()
        } else {
            white_a((170.0 * vis) as u8)
        },
    );
    if pin_resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if pin_resp.clicked() {
        s.toggle_pin();
    }
}

// ---------------------------------------------------------------------------
// 3D card art (port of 04-shelf/01-manager-core.js `drawCard`)
// ---------------------------------------------------------------------------

const CARD_W: u32 = 720;
const CARD_H: u32 = 360;

fn fnv_bytes(mut h: u64, bytes: &[u8]) -> u64 {
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// `compactCount` (`04-cover-api-helpers.js:1-6`).
fn compact_count(n: u32) -> String {
    if n >= 100_000_000 {
        format!("{:.1}亿", n as f64 / 1e8)
    } else if n >= 10_000 {
        format!("{:.1}万", n as f64 / 1e4)
    } else {
        n.to_string()
    }
}

/// The `item.tag` label on the card head.
fn card_tag(pl: &ShelfPlaylist) -> &'static str {
    match pl.source {
        "LOCAL" => "内置歌单",
        "NE" => "网易云歌单",
        "QQ" => "QQ 歌单",
        "KG" => "酷狗歌单",
        "QS" => "汽水歌单",
        "SP" => "我的播客",
        _ => "收藏歌单",
    }
}

/// Character-by-character wrap (`wrapText`, 01-manager-core.js:102-114):
/// greedily fills each line up to `max_w`, at most `max_lines` lines.
fn wrap_text(c: &ShelfCanvas, text: &str, font_px: f32, max_w: f32, max_lines: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut cur = String::new();
    for ch in text.chars() {
        let mut candidate = cur.clone();
        candidate.push(ch);
        if c.measure(&candidate, font_px, 0.0) > max_w && !cur.is_empty() {
            lines.push(cur.clone());
            cur.clear();
            cur.push(ch);
            if lines.len() + 1 >= max_lines {
                break;
            }
        } else {
            cur = candidate;
        }
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    if lines.len() > max_lines {
        lines.truncate(max_lines);
    }
    // Overflow marker on the last line when the text did not fit.
    if lines.len() == max_lines {
        let joined: usize = lines.iter().map(|l| l.chars().count()).sum();
        if joined < text.chars().count() {
            if let Some(last) = lines.last_mut() {
                last.push('…');
            }
        }
    }
    lines
}

/// Focused-canvas rebuild key (`cardDrawSignature`, 01-manager-core.js:115-126).
fn card_signature(
    pl: &ShelfPlaylist,
    idx: usize,
    center: bool,
    has_cover: bool,
    bass: f32,
    beat: f32,
) -> u64 {
    let mut h = fnv_bytes(0xcbf29ce484222325, pl.name.as_bytes());
    h = fnv_bytes(h, pl.source.as_bytes());
    h = fnv_bytes(h, pl.creator.as_bytes());
    h = fnv_bytes(h, &pl.count.to_le_bytes());
    h = fnv_bytes(h, &(idx as u32).to_le_bytes());
    h = fnv_bytes(h, &[center as u8, has_cover as u8]);
    // The beat progress line and pulse pulse the texture; bucket so it does
    // not rebuild every frame.
    let pulse = ((bass + beat * 0.85) * 6.0).round() as i32;
    h = fnv_bytes(h, &pulse.to_le_bytes());
    h
}

/// `drawCard` (`01-manager-core.js:128-242`), default accent `#ffffff`.
fn build_card_texture(
    pl: &ShelfPlaylist,
    center: bool,
    cover: Option<&(u32, u32, Vec<u8>)>,
    bass: f32,
) -> mr_scene::ShelfTexture {
    let mut c = mr_scene::ShelfCanvas::new(CARD_W, CARD_H);
    let (w, h) = (CARD_W as f32, CARD_H as f32);
    let pad = 18.0f32;
    let (x0, y0, x1, y1) = (pad, pad, w - pad, h - pad);
    // 2–4: base glass + diagonal sheen + border.
    c.fill_round_rect(x0, y0, x1, y1, 32.0, [0.0, 0.0, 0.0, 0.79]);
    c.linear_gradient(
        x0,
        y0,
        x1,
        y1,
        32.0,
        [1.0, 1.0, 1.0, 0.10],
        [1.0, 1.0, 1.0, 0.018],
        (w, h),
    );
    c.stroke_round_rect(x0, y0, x1, y1, 32.0, 1.1, [1.0, 1.0, 1.0, 0.14]);
    // 5: selected glow — `shadowBlur 18` + 2.2px accent stroke approximated
    // with stacked strokes.
    if center {
        for i in 0..5 {
            let t = i as f32 / 4.0;
            let grow = 1.5 + 6.0 * t;
            c.stroke_round_rect(
                20.0 - grow,
                20.0 - grow,
                700.0 + grow,
                340.0 + grow,
                30.0 + grow,
                1.6 + grow * 0.45,
                [1.0, 1.0, 1.0, 0.055 * (1.0 - t)],
            );
        }
        c.stroke_round_rect(20.0, 20.0, 700.0, 340.0, 30.0, 2.2, [1.0, 1.0, 1.0, 0.55]);
    }
    // 6: square cover block, 24..340 × 22..338.
    let (cvx0, cvy0, cvx1, cvy1) = (24.0, 22.0, 340.0, 338.0);
    if let Some((sw, sh, rgba)) = cover {
        c.blit_rgba(rgba, *sw, *sh, cvx0, cvy0, cvx1, cvy1, 26.0, 1.0);
    } else {
        c.fill_round_rect(cvx0, cvy0, cvx1, cvy1, 26.0, [1.0, 1.0, 1.0, 0.04]);
    }
    // 7: tag.
    let tx = 366.0f32;
    c.text_left(card_tag(pl), tx, 54.0, 17.0, 0.0, [1.0, 1.0, 1.0, 0.92], 700.0);
    // 8: title (2 lines, 30px/700, line height 36).
    let title_lines = wrap_text(&c, &pl.name, 30.0, 322.0, 2);
    for (i, line) in title_lines.iter().enumerate() {
        c.text_left(line, tx, 96.0 + i as f32 * 36.0, 30.0, 0.0, [1.0, 1.0, 1.0, 0.96], 700.0);
    }
    // 9: sub line (`"<SRC> · <n> 首"`; play counts are not carried by the
    // providers here, so the compact play segment is omitted).
    let sub = format!("{} · {} 首", pl.source, compact_count(pl.count));
    let sub_lines = wrap_text(&c, &sub, 17.0, 322.0, 2);
    for (i, line) in sub_lines.iter().enumerate() {
        c.text_left(line, tx, 174.0 + i as f32 * 24.0, 17.0, 0.0, [1.0, 1.0, 1.0, 0.52], 400.0);
    }
    // 10: beat progress line (playlists are never "now playing", so the
    // white `.30` variant).
    let prog_w = (80.0 + bass * 320.0).min(260.0);
    c.fill_round_rect(tx, 318.25, tx + prog_w, 321.75, 1.75, [1.0, 1.0, 1.0, 0.30]);
    // 11: centre-only action row.
    if center {
        let (ax, ay) = (tx, 264.0);
        // Primary `▶ 播放歌单` pill with the 3-stop gradient.
        let (px0, py0, px1, py1) = (ax, ay, ax + 138.0, ay + 38.0);
        let dir = (px1 - px0, py1 - py0);
        let len = (dir.0 * dir.0 + dir.1 * dir.1).sqrt().max(0.0001);
        let (dx, dy) = (dir.0 / len, dir.1 / len);
        let span = (px1 - px0) * dx.abs() + (py1 - py0) * dy.abs();
        let cx = (px0 + px1) * 0.5;
        let cy = (py0 + py1) * 0.5;
        c.round_rect(px0, py0, px1, py1, 18.0, |x, y| {
            let t = (((x - cx) * dx + (y - cy) * dy) / span + 0.5).clamp(0.0, 1.0);
            let (a, b, k) = if t < 0.55 {
                (
                    [1.0, 1.0, 1.0, 0.88],
                    [1.0, 1.0, 1.0, 0.94],
                    t / 0.55,
                )
            } else {
                ([1.0, 1.0, 1.0, 0.94], [1.0, 1.0, 1.0, 0.58], (t - 0.55) / 0.45)
            };
            [
                a[0] + (b[0] - a[0]) * k,
                a[1] + (b[1] - a[1]) * k,
                a[2] + (b[2] - a[2]) * k,
                a[3] + (b[3] - a[3]) * k,
            ]
        });
        c.stroke_round_rect(px0, py0, px1, py1, 18.0, 1.1, [1.0, 1.0, 1.0, 0.44]);
        // `readableInkForHex('#ffffff')` = #06100f.
        c.text_left(
            "▶ 播放歌单",
            ax + 25.0,
            ay + 24.0,
            14.0,
            0.0,
            [0.024, 0.063, 0.059, 1.0],
            800.0,
        );
        // Secondary `详情` chip.
        let (sx0, sy0) = (ax + 150.0, ay);
        c.fill_round_rect(sx0, sy0, sx0 + 104.0, sy0 + 38.0, 18.0, [1.0, 1.0, 1.0, 0.055]);
        c.stroke_round_rect(sx0, sy0, sx0 + 104.0, sy0 + 38.0, 18.0, 1.1, [1.0, 1.0, 1.0, 0.14]);
        c.text_left("详情", sx0 + 34.0, sy0 + 24.0, 14.0, 0.0, [1.0, 1.0, 1.0, 0.78], 700.0);
    }
    c.finish(0)
}

/// Default desktop card pose (`01-manager-core.js:437-505`).
struct CardPose {
    center: [f32; 3],
    size: [f32; 2],
    rot: [f32; 3],
    opacity: f32,
    order: f32,
}

fn card_pose(s: &ShelfState, idx: usize, now: f64, vis: f32, lift: f32, detail_open: bool) -> CardPose {
    let delta = idx as f32 - s.center_anim;
    let absd = delta.abs();
    let reveal_raw = (((now - s.opened_at) as f32 - absd * 0.035) / SUMMON_OPEN_S).clamp(0.0, 1.0);
    let reveal = anim::smoothstep(reveal_raw);
    let entry = (1.0 - reveal) * (0.82 + absd * 0.075) * 1.9;
    let par_weight = (1.0 - absd * 0.16).max(0.0);
    let (par_x, par_y) = s.parallax;
    let hover_breath = if !s.pinned && !detail_open { vis } else { 0.0 };
    let breath_pulse = hover_breath * (0.5 + 0.5 * (now as f32 * 1.22 + idx as f32 * 0.74).sin());
    let t = now as f32;
    let mut px = 2.84 + absd * 0.040 + entry * 0.82;
    let mut py = -0.20 - delta * 0.68
        + (1.0 - reveal) * if delta < 0.0 { -0.18 } else { 0.18 } * 1.9;
    let mut pz = 0.98 - absd * 0.170 - (1.0 - reveal) * 0.20 * 1.9;
    px += par_x * 0.060 * par_weight;
    py += par_y * 0.046 * par_weight;
    pz += (par_y * 0.026 - par_x * 0.028) * par_weight;
    py += (t * 0.92 + idx as f32 * 0.64).sin() * 0.052 * hover_breath * par_weight.max(0.20);
    pz += (t * 0.78 + idx as f32 * 0.52).cos() * 0.030 * hover_breath * par_weight;
    if lift > 0.001 {
        px -= lift * 0.145;
        py += lift * 0.105;
        pz += lift * 0.220;
    }
    let reveal_scale = 1.0 - (1.0 - reveal) * 0.12;
    let scale = (if absd < 0.5 { 1.12 } else { (1.04 - absd * 0.14).max(0.55) })
        * reveal_scale
        * (1.0 + breath_pulse * 0.026 + lift * 0.075)
        * 0.92;
    let rot_y = 0.088014 + (1.0 - reveal) * 0.16 * 1.9 + par_x * 0.038 * par_weight;
    let rot_x = -delta * 0.042 - par_y * 0.024 * par_weight;
    let base_op = if absd < 0.5 { 1.0 } else { (1.0 - absd * 0.30).max(0.22) };
    let opacity = (base_op * vis * reveal + breath_pulse * 0.035).clamp(0.0, 1.0);
    let order = 60.0 + (6.0 - absd.min(6.0)) * 10.0 + lift * 70.0;
    CardPose {
        center: [px, py, pz],
        size: [2.05 * scale, 1.025 * scale],
        rot: [rot_y, rot_x, 0.0],
        opacity,
        order,
    }
}

/// Maps NDC corners (`+y` up) to screen points.
fn poly_screen(ndc: &[[f32; 2]; 4], full: Rect) -> [Pos2; 4] {
    let mut out = [Pos2::ZERO; 4];
    for (i, [x, y]) in ndc.iter().enumerate() {
        out[i] = Pos2::new(
            full.left() + (x * 0.5 + 0.5) * full.width(),
            full.top() + (0.5 - y * 0.5) * full.height(),
        );
    }
    out
}

/// Affine inverse of the projected (unit-quad) corners: returns the
/// bottom-left-origin UV when the point is inside the quad.
fn quad_uv(poly: &[Pos2; 4], p: Pos2) -> Option<[f32; 2]> {
    // poly: [bottom-left, bottom-right, top-right, top-left]
    let e1 = poly[1] - poly[0];
    let e2 = poly[3] - poly[0];
    let d = p - poly[0];
    let det = e1.x * e2.y - e1.y * e2.x;
    if det.abs() < 1e-6 {
        return None;
    }
    let u = (d.x * e2.y - d.y * e2.x) / det;
    let v = (e1.x * d.y - e1.y * d.x) / det;
    if (0.0..=1.0).contains(&u) && (0.0..=1.0).contains(&v) {
        Some([u, v])
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// detail panel art (port of 04-shelf/03-content-list-manager.js)
// ---------------------------------------------------------------------------

const PANEL_W: u32 = 900;
const PANEL_H: u32 = 1024;
const ROW_W: u32 = 800;
const ROW_H: u32 = 104;

fn accent(a: f32) -> [f32; 4] {
    // Default accent `#ffffff` (shelfAccentRgba).
    [1.0, 1.0, 1.0, a]
}

/// `readableInkForHex('#ffffff')` = `#06100f`.
const INK_DARK: [f32; 4] = [0.024, 0.063, 0.059, 1.0];

fn ellipsize(c: &ShelfCanvas, text: &str, font: f32, max_w: f32) -> String {
    if c.measure(text, font, 0.0) <= max_w {
        return text.to_string();
    }
    let mut out: Vec<char> = Vec::new();
    for ch in text.chars() {
        out.push(ch);
        let candidate: String = out.iter().collect::<String>() + "...";
        if c.measure(&candidate, font, 0.0) > max_w {
            out.pop();
            break;
        }
    }
    out.iter().collect::<String>() + "..."
}

fn heart(c: &mut ShelfCanvas, cx: f32, cy: f32, size: f32, color: [f32; 4]) {
    let s = size.max(4.0);
    // Two lobes + a lower point (approximation of the canvas bezier heart).
    c.triangle(
        (cx - s * 0.46, cy),
        (cx - s * 0.05, cy - s * 0.42),
        (cx + s * 0.02, cy),
        color,
    );
    c.triangle(
        (cx + s * 0.46, cy),
        (cx + s * 0.05, cy - s * 0.42),
        (cx - s * 0.02, cy),
        color,
    );
    c.triangle(
        (cx - s * 0.46, cy),
        (cx + s * 0.46, cy),
        (cx, cy + s * 0.44),
        color,
    );
}

/// `drawRow` (`03-content-list-manager.js:321-488`), accent white.
fn build_row_texture(
    track: &ShelfTrack,
    idx: usize,
    center: bool,
    cover: Option<&(u32, u32, Vec<u8>)>,
) -> mr_scene::ShelfTexture {
    let mut c = mr_scene::ShelfCanvas::new(ROW_W, ROW_H);
    let (w, h) = (ROW_W as f32, ROW_H as f32);
    let (x0, y0, x1, y1) = (14.0, 10.0, w - 14.0, h - 10.0);
    let playable = !track.id.is_empty();
    // 2: row glass.
    if center {
        for i in 0..5 {
            let t = i as f32 / 4.0;
            let grow = 1.0 + 7.0 * t;
            c.stroke_round_rect(
                x0 - grow,
                y0 - grow,
                x1 + grow,
                y1 + grow,
                22.0 + grow,
                1.5 + grow * 0.4,
                accent(0.05 * (1.0 - t)),
            );
        }
        c.round_rect(x0, y0, x1, y1, 22.0, |x, y| {
            let t = ((x / w) * 0.7 + (y / h) * 0.3).clamp(0.0, 1.0);
            let (a0, a1) = (0.960f32, 0.935f32);
            let a = if t < 0.48 {
                a0 + (0.950 - a0) * (t / 0.48)
            } else {
                0.950 + (a1 - 0.950) * ((t - 0.48) / 0.52)
            };
            [0.0, 0.0, 0.0, a]
        });
        c.stroke_round_rect(x0, y0, x1, y1, 22.0, 1.6, accent(0.48));
    } else {
        c.linear_gradient(
            x0,
            y0,
            x1,
            y1,
            22.0,
            [0.063, 0.063, 0.078, 0.77],
            [0.0, 0.0, 0.0, 0.75],
            (w, h),
        );
        c.stroke_round_rect(x0, y0, x1, y1, 22.0, 1.0, [1.0, 1.0, 1.0, 0.10]);
    }
    // 5: index.
    let num = format!("{:02}", idx + 1);
    let num_c = if center { accent(0.95) } else { [1.0, 1.0, 1.0, 0.34] };
    c.text_left(&num, 32.0, 52.0, 18.0, 0.0, num_c, 700.0);
    // 6: 54px cover.
    let (cx, cy, cs) = (84.0, 25.0, 54.0);
    if let Some((sw, sh, rgba)) = cover {
        c.blit_rgba(rgba, *sw, *sh, cx, cy, cx + cs, cy + cs, 13.0, 1.0);
    } else {
        let fill = if center { accent(0.12) } else { [1.0, 1.0, 1.0, 0.07] };
        c.fill_round_rect(cx, cy, cx + cs, cy + cs, 13.0, fill);
    }
    // 7: title / artist.
    let text_x = if playable { 154.0 } else { 82.0 };
    let text_max = if center && playable {
        500.0 - text_x - 24.0
    } else {
        w - text_x - 42.0
    };
    let (title_font, title_w, title_c, artist_c) = if center {
        (24.0, 800.0, [1.0, 0.973, 0.878, 0.96], [1.0, 1.0, 1.0, 0.88])
    } else {
        (20.0, 600.0, [1.0, 1.0, 1.0, 0.80], [1.0, 1.0, 1.0, 0.64])
    };
    let title = ellipsize(&c, &track.title, title_font, text_max);
    c.text_left(&title, text_x, 44.0, title_font, 0.0, title_c, title_w);
    let artist = ellipsize(&c, &track.artist, 15.0, text_max);
    c.text_left(&artist, text_x, 72.0, 15.0, 0.0, artist_c, 500.0);
    // 9: centre action buttons.
    if center && playable {
        let (btn_x, btn_y, btn_w, btn_h) = (656.0f32, 28.0f32, 104.0f32, 48.0f32);
        let mini = |c: &mut mr_scene::ShelfCanvas, mx: f32, fill: [f32; 4], stroke: [f32; 4]| {
            c.fill_round_rect(mx, 30.0, mx + 44.0, 74.0, 15.0, fill);
            c.stroke_round_rect(mx, 30.0, mx + 44.0, 74.0, 15.0, 1.1, stroke);
        };
        // Heart.
        let (like_x, collect_x, next_x) = (500.0, 552.0, 604.0);
        mini(
            &mut c,
            like_x,
            if track.liked {
                [1.0, 0.478, 0.565, 0.18]
            } else {
                [1.0, 1.0, 1.0, 0.075]
            },
            if track.liked {
                [1.0, 0.478, 0.565, 0.52]
            } else {
                [1.0, 1.0, 1.0, 0.14]
            },
        );
        heart(
            &mut c,
            like_x + 22.0,
            54.0,
            20.0,
            if track.liked {
                [1.0, 0.478, 0.565, 1.0]
            } else {
                [1.0, 1.0, 1.0, 0.76]
            },
        );
        // Collect (tray + plus).
        mini(&mut c, collect_x, [1.0, 1.0, 1.0, 0.08], accent(0.22));
        let (ix, iy) = (collect_x + 22.0, 52.0);
        c.line(ix - 11.0, iy + 1.0, ix - 11.0, iy + 12.0, 2.35, accent(0.72));
        c.line(ix - 11.0, iy + 12.0, ix + 11.0, iy + 12.0, 2.35, accent(0.72));
        c.line(ix + 11.0, iy + 12.0, ix + 11.0, iy + 1.0, 2.35, accent(0.72));
        c.line(ix, iy - 9.0, ix, iy + 5.0, 2.35, accent(0.72));
        c.line(ix - 7.0, iy - 2.0, ix + 7.0, iy - 2.0, 2.35, accent(0.72));
        // Next (a plus in the reference).
        mini(
            &mut c,
            next_x,
            [0.98, 0.98, 0.98, 0.06],
            accent(0.24),
        );
        let (nx, ny) = (next_x + 22.0, 52.0);
        c.line(nx, ny - 8.0, nx, ny + 8.0, 2.8, [1.0, 1.0, 1.0, 0.90]);
        c.line(nx - 8.0, ny, nx + 8.0, ny, 2.8, [1.0, 1.0, 1.0, 0.90]);
        // Play pill.
        let (px0, py0, px1, py1) = (btn_x, btn_y, btn_x + btn_w, btn_y + btn_h);
        let dir: (f32, f32) = (px1 - px0, py1 - py0);
        let len = (dir.0 * dir.0 + dir.1 * dir.1).sqrt().max(0.0001);
        let (dx, dy) = (dir.0 / len, dir.1 / len);
        let cx = (px0 + px1) * 0.5;
        let cy = (py0 + py1) * 0.5;
        let span = (px1 - px0) * dx.abs() + (py1 - py0) * dy.abs();
        c.round_rect(px0, py0, px1, py1, 18.0, |x, y| {
            let t = (((x - cx) * dx + (y - cy) * dy) / span + 0.5).clamp(0.0, 1.0);
            let (a, b, k) = if t < 0.56 {
                (
                    [1.0, 1.0, 1.0, 0.88],
                    [1.0, 1.0, 1.0, 0.94],
                    t / 0.56,
                )
            } else {
                ([1.0, 1.0, 1.0, 0.94], [1.0, 1.0, 1.0, 0.58], (t - 0.56) / 0.44)
            };
            [
                a[0] + (b[0] - a[0]) * k,
                a[1] + (b[1] - a[1]) * k,
                a[2] + (b[2] - a[2]) * k,
                a[3] + (b[3] - a[3]) * k,
            ]
        });
        c.stroke_round_rect(px0, py0, px1, py1, 18.0, 1.2, accent(0.42));
        c.text_left("播放", btn_x + 36.0, btn_y + 29.0, 15.0, 0.0, INK_DARK, 700.0);
    }
    c.finish(0)
}

/// `drawPanel` (`03-content-list-manager.js:97-154`), accent white.
fn build_panel_texture(
    pl: &ShelfPlaylist,
    loaded: usize,
    error: bool,
    cover: Option<&(u32, u32, Vec<u8>)>,
) -> mr_scene::ShelfTexture {
    let mut c = mr_scene::ShelfCanvas::new(PANEL_W, PANEL_H);
    let (w, h) = (PANEL_W as f32, PANEL_H as f32);
    let (x0, y0, x1, y1) = (24.0, 28.0, w - 24.0, h - 28.0);
    // 2: panel glass gradient (0.810 → 0.790 @42% → 0.750).
    c.round_rect(x0, y0, x1, y1, 34.0, |x, y| {
        let t = ((x / w) * 0.7 + (y / h) * 0.3).clamp(0.0, 1.0);
        let a = if t < 0.42 {
            0.810 + (0.790 - 0.810) * (t / 0.42)
        } else {
            0.790 + (0.750 - 0.790) * ((t - 0.42) / 0.58)
        };
        [0.0, 0.0, 0.0, a]
    });
    c.stroke_round_rect(x0, y0, x1, y1, 34.0, 1.4, [1.0, 1.0, 1.0, 0.16]);
    // 4: title.
    let title = ellipsize(&c, &pl.name, 38.0, w - 310.0);
    c.text_left(&title, 72.0, 92.0, 38.0, 0.0, [1.0, 0.965, 0.863, 0.94], 800.0);
    // 5: count line.
    let count_text = if error {
        "暂无可播放歌曲".to_string()
    } else if loaded == 0 {
        "正在载入".to_string()
    } else if loaded as u32 != pl.count {
        format!("{}/{} 首已载入", loaded, pl.count)
    } else {
        format!("{} 首歌曲", pl.count)
    };
    c.text_left(&count_text, 74.0, 128.0, 18.0, 0.0, accent(0.62), 500.0);
    // 6: 96px cover.
    let (cx, cy, cs) = (728.0, 56.0, 96.0);
    if let Some((sw, sh, rgba)) = cover {
        c.blit_rgba(rgba, *sw, *sh, cx, cy, cx + cs, cy + cs, 22.0, 1.0);
    } else {
        c.fill_round_rect(cx, cy, cx + cs, cy + cs, 22.0, [1.0, 1.0, 1.0, 0.06]);
    }
    c.finish(0)
}

/// Animated shine strip at panel y=154 (`03-content-list-manager.js:145-152`).
fn build_sweep_texture(t: f32) -> mr_scene::ShelfTexture {
    let mut c = mr_scene::ShelfCanvas::new(756, 4);
    let sweep = (0.5 + 0.5 * (t * 1.7).sin()).clamp(0.0, 1.0);
    let hot = sweep * 0.72;
    c.round_rect(0.0, 0.0, 756.0, 4.0, 1.0, |x, _| {
        let t = (x / 756.0).clamp(0.0, 1.0);
        let a = if t <= hot {
            0.14 * (t / hot.max(0.0001))
        } else if t <= hot + 0.14 {
            let k = (t - hot) / 0.14;
            if k < 0.5 {
                0.14 + (0.56 - 0.14) * (k * 2.0)
            } else {
                0.56 + (0.0 - 0.56) * ((k - 0.5) * 2.0)
            }
        } else {
            0.0
        };
        accent(a)
    });
    c.finish(0)
}

/// Detail group pose (`00-layout-hover.js:53-66`, open pose `03:670-685`).
fn detail_group_pose(s: &ShelfState) -> mr_scene::ShelfGroup {
    let p = s.detail_anim.value().clamp(0.0, 1.0);
    let intro = 1.0 - p;
    let center = [
        1.0692 + 0.16 * p,
        0.07 - 0.024 * p,
        1.414 - 0.070 * p,
    ];
    let scale = 1.29168 * (0.965 + 0.035 * p) * (1.0 - intro * 0.035);
    mr_scene::ShelfGroup {
        center,
        rot: [-0.31249, -0.008],
        scale,
    }
}

/// Builds the panel / sweep / row quads plus their projected hit polygons.
#[allow(clippy::type_complexity)]
fn build_detail(
    s: &mut ShelfState,
    full: Rect,
    now: f64,
    vis: f32,
    sel: usize,
) -> Option<(
    Vec<mr_scene::ShelfQuad>,
    mr_scene::ShelfGroup,
    Vec<(usize, [Pos2; 4])>,
    [Pos2; 4],
)> {
    let pl = s.playlists.get(sel)?.clone();
    let group = detail_group_pose(s);
    let da = s.detail_anim.value().clamp(0.0, 1.0);
    if da < 0.01 {
        return None;
    }
    let vp = s
        .scene_camera
        .map(|cam| cam.view_proj(s.scene_aspect.max(0.01)));
    let mut quads: Vec<mr_scene::ShelfQuad> = Vec::new();
    let mut row_hits: Vec<(usize, [Pos2; 4])> = Vec::new();
    // Panel canvas.
    let cover = pl.cover_url.as_ref().and_then(|u| s.cover_pixels.get(u));
    let has_cover = cover.is_some();
    let loaded = s.tracks.len();
    let mut ph = fnv_bytes(0xcbf29ce484222325, pl.name.as_bytes());
    ph = fnv_bytes(ph, &(sel as u32).to_le_bytes());
    ph = fnv_bytes(ph, &(loaded as u32).to_le_bytes());
    ph = fnv_bytes(ph, &[has_cover as u8, s.detail_error as u8]);
    let cached_panel = s
        .detail_panel_tex
        .as_ref()
        .filter(|(rev, _)| *rev == ph)
        .map(|(_, t)| t.clone());
    let panel_tex = if let Some(t) = cached_panel {
        t
    } else {
        let mut t = build_panel_texture(&pl, loaded, s.detail_error, cover);
        t.rev = ph;
        let t = std::sync::Arc::new(t);
        s.detail_panel_tex = Some((ph, t.clone()));
        t
    };
    let panel_a = 0.86 * da * vis;
    quads.push(mr_scene::ShelfQuad {
        tex: panel_tex,
        center: [-0.02, 0.0, 0.20],
        size: [2.62, 3.02],
        rot: [0.0, 0.0, 0.0],
        opacity: panel_a,
        order: 232.0,
        dim: 1.0,
        in_detail: true,
    });
    // Sweep strip (rebuilt every frame; 756×4 is cheap).
    s.sweep_rev = s.sweep_rev.wrapping_add(1);
    let mut sweep = build_sweep_texture(now as f32);
    sweep.rev = 0xF00D_0000_0000_0000u64.wrapping_add(s.sweep_rev);
    quads.push(mr_scene::ShelfQuad {
        tex: std::sync::Arc::new(sweep),
        center: [-0.02, 1.0559, 0.2005],
        size: [2.2009, 0.0177],
        rot: [0.0, 0.0, 0.0],
        opacity: da * vis,
        order: 233.0,
        dim: 1.0,
        in_detail: true,
    });
    let panel_poly = if let Some(vp) = vp {
        let model = mr_scene::pose_model_in(
            s.group_rot,
            Some(&group),
            [-0.02, 0.0, 0.20],
            [2.62, 3.02],
            [0.0, 0.0, 0.0],
        );
        let ndc = mr_scene::project_model(&vp, model);
        poly_screen(&ndc, full)
    } else {
        [Pos2::ZERO; 4]
    };
    // Rows: separate scroller, 0.42 step, 0.72s stagger reveal.
    let row_a = s.detail_anim.value().clamp(0.0, 1.0) * vis;
    for (idx, track) in s.tracks.iter().enumerate() {
        let delta = idx as f32 - s.detail_center_anim;
        let absd = delta.abs();
        if absd > 5.5 {
            continue;
        }
        let reveal_raw =
            (((now - s.detail_open_at) as f32 - absd * 0.040) / 0.72).clamp(0.0, 1.0);
        let reveal = anim::smoothstep(reveal_raw);
        let px = -0.04 + absd * 0.014 + (1.0 - reveal) * (0.38 + absd * 0.014);
        let py = -delta * 0.42
            + (1.0 - reveal) * (0.20 + if delta < 0.0 { -0.10 } else { 0.10 });
        let pz = (if absd < 0.5 { 0.62 } else { 0.58 - absd * 0.048 })
            - (1.0 - reveal) * 0.16;
        let scale = (if absd < 0.5 {
            1.0
        } else {
            (0.94 - absd * 0.070).max(0.66)
        }) * (0.90 + reveal * 0.10);
        let opacity = (if absd < 0.5 {
            1.0
        } else {
            (1.0 - absd * 0.12).max(0.34)
        }) * reveal
            * row_a;
        if opacity <= 0.005 {
            continue;
        }
        let center_row = absd < 0.5;
        let cover = track.cover_url.as_ref().and_then(|u| s.cover_pixels.get(u));
        let has_cover = cover.is_some();
        let mut rh = fnv_bytes(0xcbf29ce484222325, track.title.as_bytes());
        rh = fnv_bytes(rh, track.artist.as_bytes());
        rh = fnv_bytes(rh, &(idx as u32).to_le_bytes());
        rh = fnv_bytes(rh, &[center_row as u8, has_cover as u8, track.liked as u8]);
        let tex = if let Some(t) = s.row_textures.get(&rh) {
            t.clone()
        } else {
            let mut built = build_row_texture(track, idx, center_row, cover);
            built.rev = rh;
            let built = std::sync::Arc::new(built);
            s.row_textures.insert(rh, built.clone());
            built
        };
        if s.row_textures.len() > 240 {
            s.row_textures.retain(|k, _| *k == rh);
        }
        let center = [px, py, pz];
        let size = [2.50 * scale, 0.36 * scale];
        let rot = [0.10 + (1.0 - reveal) * 0.052, -delta * 0.022, 0.0];
        if let Some(vp) = vp {
            let model =
                mr_scene::pose_model_in(s.group_rot, Some(&group), center, size, rot);
            let ndc = mr_scene::project_model(&vp, model);
            row_hits.push((idx, poly_screen(&ndc, full)));
        }
        quads.push(mr_scene::ShelfQuad {
            tex,
            center,
            size,
            rot,
            opacity,
            order: 240.0 + (6.0 - absd.min(6.0)) * 14.0,
            dim: 1.0,
            in_detail: true,
        });
    }
    Some((quads, group, row_hits, panel_poly))
}

// ---------------------------------------------------------------------------
// small duplicated helpers (mirrors of the ui.rs design tokens)
// ---------------------------------------------------------------------------

fn ink() -> Color32 {
    Color32::from_rgb(232, 236, 239)
}

fn champagne() -> Color32 {
    Color32::from_rgb(244, 210, 138)
}

fn champagne_a(a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(244, 210, 138, a)
}

fn white_a(a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(255, 255, 255, a)
}

fn black_a(a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(0, 0, 0, a)
}

fn with_a(c: Color32, a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a)
}

fn corner(r: u8) -> CornerRadius {
    CornerRadius::same(r)
}

fn source_color(src: &str) -> Color32 {
    match src {
        "NE" => Color32::from_rgb(217, 91, 103),
        "QQ" => Color32::from_rgb(94, 200, 130),
        "KG" => Color32::from_rgb(92, 156, 240),
        "QS" => Color32::from_rgb(238, 168, 96),
        _ => Color32::from_rgb(158, 163, 173),
    }
}

fn interact(ui: &mut egui::Ui, rect: Rect, id: &str, sense: Sense) -> egui::Response {
    ui.interact(rect, egui::Id::new(("mineradio", id)), sense)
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

fn fmt_mmss(secs: u32) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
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

/// Gradient "moon" cover, mirroring `ui::cover_art` so the shelf reads as the
/// same product.
fn shelf_cover(painter: &egui::Painter, rect: Rect, hue: f32, radius: u8) {
    painter.rect_filled(rect, corner(radius), hsv(hue, 0.45, 0.10));
    let steps = 14;
    for i in 0..steps {
        let t = i as f32 / (steps - 1) as f32;
        let band = Rect::from_min_max(
            Pos2::new(rect.left(), rect.top() + rect.height() * t),
            Pos2::new(
                rect.right(),
                rect.top() + rect.height() * (t + 1.0 / steps as f32) + 1.0,
            ),
        );
        let col = hsv(hue + 0.10 * t, 0.72, 0.10 + 0.42 * (1.0 - (t - 0.55).abs()));
        painter.rect_filled(
            band,
            corner(0),
            Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), 160),
        );
    }
    let c = rect.center();
    let r = rect.width().min(rect.height()) * 0.30;
    painter.circle_filled(
        c + Vec2::new(-r * 0.15, -r * 0.10),
        r,
        hsv(hue + 0.45, 0.30, 0.92),
    );
    painter.circle_filled(
        c + Vec2::new(-r * 0.05, -r * 0.02),
        r * 0.82,
        hsv(hue + 0.10, 0.55, 0.28),
    );
    painter.rect_stroke(
        rect,
        corner(radius),
        Stroke::new(1.0, white_a(26)),
        StrokeKind::Inside,
    );
}
