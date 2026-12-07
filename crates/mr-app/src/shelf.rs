//! 3D-ish playlist shelf: a right-hand cover-flow of glass playlist cards,
//! painted with plain egui primitives (no windows, no wgpu).
//!
//! The shelf is a native take on the original `04-shelf` module: the cards
//! keep the 720×360 (2:1) canvas proportions, stack vertically around a
//! smooth `center`, shrink and dim with distance, and the centred card gets
//! the champagne accent border. Mouse wheel / vertical drag scroll the stack,
//! clicking a side card re-centres it, clicking the centre card opens the
//! second-level detail panel, right-click toggles the pin and Escape closes.
//!
//! State lives in [`ShelfState`] on `UiState` so both the windowed app and the
//! headless shot tool (`--scenario shelf`) render the exact same thing.

use egui::{
    Align2, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2,
};

use crate::anim::{self, Animated, Easing};

/// Half of the original 720×360 shelf canvas.
const BASE_W: f32 = 336.0;
const BASE_H: f32 = 168.0;
/// Vertical distance between two neighbouring card slots.
const SPACING: f32 = 92.0;
/// Cards further than this many slots from the centre are culled.
const CULL: f32 = 3.05;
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
    pub title: String,
    pub artist: String,
    pub duration: u32,
    pub cover_url: Option<String>,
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

    fn step(&mut self, dir: i32) {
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

/// Painter clone with a global alpha multiplier (for fading whole cards).
fn painter_alpha(painter: &egui::Painter, opacity: f32) -> egui::Painter {
    let mut p = painter.clone();
    p.multiply_opacity(opacity.clamp(0.0, 1.0));
    p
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

    // Clicking outside the shelf dismisses it (unless pinned). Registered
    // before the detail panel and cards so their own widgets win the click.
    if s.open && !s.pinned {
        let outside = interact(ui, full, "shelf-outside", Sense::click());
        if outside.clicked() || outside.secondary_clicked() {
            s.open = false;
        }
    }

    let detail_sel = s.detail.or(s.detail_cache);
    if s.detail_anim.value() > 0.01 {
        if let Some(sel) = detail_sel {
            draw_detail(ui, painter, s, full, anchor_left, vis, now, sel);
        }
    }

    // Shelf interactions under the cards: right-click pins, vertical drag
    // (and the wheel below) scrolls. Separate click/drag senses so card
    // clicks still win over the rail.
    let rail_click = interact(ui, rail, "shelf-rail", Sense::click());
    if rail_click.secondary_clicked() {
        s.toggle_pin();
    }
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
        if rail.contains(p) && scroll.abs() > 0.01 {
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

    // Glass rail behind the cards.
    for i in 0..3 {
        painter.rect_filled(
            rail.expand(i as f32 * 3.0 + 2.0),
            corner(22),
            black_a((7.0 * vis) as u8),
        );
    }
    painter.rect_filled(
        rail,
        corner(22),
        Color32::from_rgba_unmultiplied(5, 7, 10, (120.0 * vis) as u8),
    );
    painter.rect_stroke(
        rail,
        corner(22),
        Stroke::new(1.0, white_a((14.0 * vis) as u8)),
        StrokeKind::Inside,
    );
    if s.pinned {
        painter.rect_stroke(
            rail,
            corner(22),
            Stroke::new(1.0, champagne_a((70.0 * vis) as u8)),
            StrokeKind::Inside,
        );
    }

    // Cards, far to near so the centred one paints on top.
    let mut order: Vec<(usize, f32)> = (0..s.playlists.len())
        .map(|i| (i, (i as f32 - s.center_anim).abs()))
        .filter(|(_, d)| *d <= CULL)
        .collect();
    order.sort_by(|a, b| b.1.total_cmp(&a.1));

    for (idx, dist) in order {
        let pl = &s.playlists[idx];
        let off = idx as f32 - s.center_anim;
        // Per-card summon reveal (original `revealRaw` with absD*0.035
        // stagger, smoothstepped): far cards arrive later and further out.
        // A snapped (idle) shelf is fully revealed; only a live summon
        // animates the per-card stagger (the headless capture snaps the
        // transition, and elapsed() is 0 there).
        let raw = (((now - s.opened_at) as f32 - dist * 0.035) / SUMMON_OPEN_S)
            .clamp(0.0, 1.0);
        let reveal = anim::smoothstep(raw);
        let entry = (1.0 - reveal) * (0.82 + dist * 0.075) * 1.9;
        let scale = (1.0 - dist * 0.105).max(0.60) * (1.0 - (1.0 - reveal) * 0.12);
        // Breathing: only while floating (not pinned, no detail panel).
        let breath = if !s.pinned && s.detail.is_none() {
            let b = 0.5 + 0.5 * (now as f32 * 1.22 + idx as f32 * 0.74).sin();
            b * vis
        } else {
            0.0
        };
        let breathe_y = (now as f32 * 0.92 + idx as f32 * 0.64).sin() * 2.6 * breath;
        let cx = anchor_left + BASE_W * 0.5 + dist * 16.0 + entry * 24.0
            + s.parallax.0 * 6.0;
        let cy = cards_cy + off * SPACING + dist * 2.0 + (1.0 - reveal) * 12.0
            + breathe_y
            + s.parallax.1 * 4.6;
        let base = Rect::from_center_size(
            Pos2::new(cx, cy),
            Vec2::new(BASE_W * scale, BASE_H * scale),
        );

        // The hit rect ignores the hover lift so the pointer cannot chase the
        // card it is hovering.
        let resp = ui.interact(
            base.expand(6.0),
            egui::Id::new(("mineradio", "shelf-card", idx)),
            Sense::click(),
        );
        // Hover lift / fade eases in over .14s instead of popping.
        let hover = hover_amount(ui, &resp, HOVER_S);
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if resp.clicked() {
            if (idx as f32 - s.center).abs() < 0.5 {
                s.detail = Some(idx);
                s.selected_track = None;
                // Real playlist: ask the shell to fetch its songs.
                s.tracks.clear();
                s.detail_id = None;
                s.detail_error = false;
                if let Some(pl) = s.playlists.get(idx) {
                    if !pl.id.is_empty() {
                        s.detail_id = Some(pl.id.clone());
                        s.load_playlist = Some(pl.id.clone());
                    }
                }
            } else {
                s.center = idx as f32;
            }
        }
        if resp.secondary_clicked() {
            // Inlined instead of `s.toggle_pin()` so the immutable borrow of
            // `s.playlists` held via `pl` stays disjoint.
            s.pinned = !s.pinned;
        }
        let draw_rect = Rect::from_center_size(
            base.center() - Vec2::new(0.0, 10.5 * hover),
            base.size() * (1.0 + 0.075 * hover),
        );
        let art_tex = pl
            .cover_url
            .as_ref()
            .and_then(|u| s.covers.get(u))
            .map(|t| t.id());
        if let Some(url) = &pl.cover_url {
            if !s.covers.contains_key(url) && !s.cover_requests.iter().any(|u| u == url) {
                s.cover_requests.push(url.clone());
            }
        }
        draw_card(painter, draw_rect, pl, idx, dist, hover, vis * reveal, art_tex);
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
// second-level detail panel
// ---------------------------------------------------------------------------

fn draw_detail(
    ui: &mut egui::Ui,
    painter: &egui::Painter,
    s: &mut ShelfState,
    full: Rect,
    anchor_left: f32,
    vis: f32,
    now: f64,
    sel: usize,
) {
    let Some(pl) = s.playlists.get(sel) else {
        return;
    };
    let da = s.detail_anim.value().clamp(0.0, 1.0);
    if da < 0.01 {
        return;
    }
    let a = (da * vis).clamp(0.0, 1.0);
    // Cover art paints opaque gradients, so route it through an opacity
    // painter to fade with the rest of the panel.
    let art_painter = painter_alpha(painter, a);
    let w = 356.0f32.min(full.width() - 80.0).max(280.0);
    let h = (full.height() - 260.0).clamp(360.0, 500.0);
    let mut x = anchor_left - w - 24.0;
    if x < full.left() + 24.0 {
        x = full.left() + 24.0;
    }
    x += (1.0 - da) * 26.0;
    let rect = Rect::from_min_size(
        Pos2::new(x, full.center().y - h * 0.5 - 6.0),
        Vec2::new(w, h),
    );
    // Keep clicks on the detail panel from dismissing the whole shelf.
    let _absorb = interact(ui, rect, "shelf-detail-absorb", Sense::click());

    for i in 0..4 {
        painter.rect_filled(
            rect.expand(i as f32 * 3.0 + 2.0),
            corner(20),
            black_a((9.0 * a) as u8),
        );
    }
    painter.rect_filled(
        rect,
        corner(20),
        Color32::from_rgba_unmultiplied(8, 10, 14, (242.0 * a) as u8),
    );
    painter.rect_stroke(
        rect,
        corner(20),
        Stroke::new(1.0, white_a((22.0 * a) as u8)),
        StrokeKind::Inside,
    );
    painter.line_segment(
        [
            Pos2::new(rect.left() + 20.0, rect.top() + 1.0),
            Pos2::new(rect.right() - 20.0, rect.top() + 1.0),
        ],
        Stroke::new(1.0, white_a((16.0 * a) as u8)),
    );

    let ink_c = Color32::from_rgba_unmultiplied(232, 236, 239, (238.0 * a) as u8);
    let muted_c = Color32::from_rgba_unmultiplied(138, 144, 153, (220.0 * a) as u8);

    // Header.
    let close = Rect::from_center_size(
        Pos2::new(rect.right() - 26.0, rect.top() + 26.0),
        Vec2::splat(24.0),
    );
    let close_resp = interact(ui, close, "shelf-detail-close", Sense::click());
    let close_h = hover_amount(ui, &close_resp, ROW_HOVER_S);
    if close_h > 0.005 {
        painter.circle_filled(close.center(), 12.0, white_a((20.0 * a * close_h) as u8));
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    text_c(
        painter,
        close.center(),
        "×",
        14.0,
        lerp_color(muted_c, ink_c, close_h),
    );
    if close_resp.clicked() {
        s.detail = None;
        s.detail_id = None;
        s.detail_error = false;
    }
    text_l(
        painter,
        Pos2::new(rect.left() + 20.0, rect.top() + 26.0),
        truncate(&pl.name, w - 90.0, 15.0),
        15.0,
        ink_c,
    );
    text_l(
        painter,
        Pos2::new(rect.left() + 20.0, rect.top() + 47.0),
        format!("{} 首 · 来源 {}", pl.count, pl.source),
        9.5,
        muted_c,
    );

    // Play-all transport (demo: toggles the row equaliser, no audio).
    let play = Rect::from_min_size(
        Pos2::new(rect.left() + 20.0, rect.top() + 66.0),
        Vec2::new(116.0, 30.0),
    );
    let play_resp = interact(ui, play, "shelf-detail-play", Sense::click());
    let play_h = hover_amount(ui, &play_resp, HOVER_S);
    let fill = lerp_color(
        champagne_a((216.0 * a) as u8),
        Color32::from_rgba_unmultiplied(252, 228, 174, (240.0 * a) as u8),
        play_h,
    );
    painter.rect_filled(play, corner(15), fill);
    painter.rect_stroke(
        play,
        corner(15),
        Stroke::new(1.0, white_a((66.0 * a) as u8)),
        StrokeKind::Inside,
    );
    let icon_c = Pos2::new(play.left() + 19.0, play.center().y);
    let icon = Color32::from_rgba_unmultiplied(18, 16, 11, (240.0 * a) as u8);
    if s.preview_playing {
        for dx in [-3.5, 1.5] {
            painter.rect_filled(
                Rect::from_center_size(icon_c + Vec2::new(dx, 0.0), Vec2::new(2.6, 10.0)),
                corner(1),
                icon,
            );
        }
    } else {
        painter.add(egui::Shape::convex_polygon(
            vec![
                icon_c + Vec2::new(-3.0, -5.0),
                icon_c + Vec2::new(-3.0, 5.0),
                icon_c + Vec2::new(5.0, 0.0),
            ],
            icon,
            Stroke::NONE,
        ));
    }
    text_l(
        painter,
        Pos2::new(play.left() + 34.0, play.center().y),
        if s.preview_playing {
            "暂停试听"
        } else {
            "播放全部"
        },
        10.5,
        icon,
    );
    if play_resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if play_resp.clicked() {
        s.preview_playing = !s.preview_playing;
        if s.preview_playing && s.selected_track.is_none() {
            s.selected_track = Some(0);
        }
    }
    text_r(
        painter,
        Pos2::new(rect.right() - 20.0, play.center().y),
        if s.preview_playing { "试听中" } else { "演示音源" },
        9.5,
        if s.preview_playing {
            champagne_a((210.0 * a) as u8)
        } else {
            muted_c
        },
    );

    // Rows of the opened playlist, staggered in from the detail-open clock
    // (original `rowDuration .72s expo.out` with `absD * 0.040` per row).
    // Demo rows are only the offline placeholder when no real sheet is set.
    let detail_age = s.detail_anim.elapsed();
    let rows_owned: Vec<ShelfTrack>;
    let rows: &[ShelfTrack] = if s.tracks.is_empty() {
        if s.detail_id.is_some() {
            // A real sheet is open: never pass the demo rows off as its songs;
            // the fetch result replaces this empty state when it lands.
            rows_owned = Vec::new();
        } else {
            rows_owned = DEMO_TRACKS
                .iter()
                .map(|(t, a, d)| ShelfTrack {
                    title: (*t).to_string(),
                    artist: (*a).to_string(),
                    duration: *d,
                    cover_url: None,
                })
                .collect();
        }
        &rows_owned
    } else {
        &s.tracks
    };
    let mut y = play.bottom() + 14.0;
    for (i, row_track) in rows.iter().enumerate().take(8) {
        let title = row_track.title.as_str();
        let artist = row_track.artist.as_str();
        let dur = row_track.duration;
        let rt = if s.detail_anim.is_running() {
            ((detail_age - i as f32 * 0.040) / 0.72).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let row_st = anim::ease_out_expo(rt);
        let row = Rect::from_min_size(
            Pos2::new(rect.left() + 10.0, y + 14.0 * (1.0 - row_st)),
            Vec2::new(rect.width() - 20.0, 48.0),
        );
        let row_a = a * (0.25 + 0.75 * row_st);
        if row.bottom() > rect.bottom() - 34.0 {
            break;
        }
        let rr = interact(ui, row, &format!("shelf-track-{i}"), Sense::click());
        if rr.clicked() {
            s.selected_track = Some(i);
            s.play_track = Some(i);
        }
        let active = s.selected_track == Some(i) || (s.preview_playing && s.selected_track == Some(i));
        let row_h = hover_amount(ui, &rr, ROW_HOVER_S);
        if row_h > 0.005 {
            painter.rect_filled(row, corner(12), white_a((12.0 * row_a * row_h) as u8));
        }
        if active {
            painter.rect_filled(
                row,
                corner(12),
                Color32::from_rgba_unmultiplied(244, 210, 138, (20.0 * a) as u8),
            );
            painter.rect_filled(
                Rect::from_min_max(row.min, Pos2::new(row.left() + 2.0, row.bottom())),
                corner(1),
                champagne_a((190.0 * a) as u8),
            );
        }
        let hue = (pl.hue + i as f32 * 0.07).fract();
        let art = Rect::from_min_size(
            Pos2::new(row.left() + 8.0, row.center().y - 17.0),
            Vec2::splat(34.0),
        );
        let painted_cover = row_track
            .cover_url
            .as_ref()
            .and_then(|u| s.covers.get(u))
            .map(|tex| tex.id());
        match painted_cover {
            Some(tex_id) => {
                art_painter.image(
                    tex_id,
                    art,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
                );
            }
            None => shelf_cover(&art_painter, art, hue, 9),
        }
        if let Some(url) = &row_track.cover_url {
            if !s.covers.contains_key(url) && !s.cover_requests.iter().any(|u| u == url) {
                s.cover_requests.push(url.clone());
            }
        }
        text_l(
            painter,
            Pos2::new(art.right() + 10.0, row.center().y - 8.0),
            truncate(title, row.width() - 92.0, 12.0),
            12.0,
            ink_c,
        );
        text_l(
            painter,
            Pos2::new(art.right() + 10.0, row.center().y + 9.0),
            truncate(artist, row.width() - 92.0, 9.0),
            9.0,
            muted_c,
        );
        if active {
            let mut bx = row.right() - 30.0;
            for b in 0..3 {
                let phase = now * 6.5 + b as f64 * 1.9 + i as f64 * 0.7;
                let bh = 4.0 + (phase.sin().abs() as f32) * 8.0;
                painter.rect_filled(
                    Rect::from_min_max(
                        Pos2::new(bx, row.center().y + 5.0 - bh),
                        Pos2::new(bx + 2.5, row.center().y + 5.0),
                    ),
                    corner(1),
                    champagne_a((200.0 * a) as u8),
                );
                bx += 5.0;
            }
        } else {
            text_r(
                painter,
                Pos2::new(row.right() - 12.0, row.center().y),
                fmt_mmss(dur),
                9.0,
                muted_c,
            );
        }
        if rr.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if rr.clicked() {
            s.selected_track = Some(i);
            s.preview_playing = true;
        }
        y += 50.0;
    }

    if rows.is_empty() {
        text_c(
            painter,
            Pos2::new(rect.center().x, play.bottom() + 46.0),
            if s.detail_error {
                "歌单加载失败"
            } else if s.detail_id.is_some() {
                "正在加载歌单…"
            } else {
                "暂无歌曲"
            },
            10.0,
            Color32::from_rgba_unmultiplied(138, 144, 153, (190.0 * a) as u8),
        );
    }
    let footer = if s.detail_id.is_some() {
        "点击任意歌曲播放"
    } else {
        "演示歌单 · 点击任意歌曲试听"
    };
    text_c(
        painter,
        Pos2::new(rect.center().x, rect.bottom() - 18.0),
        footer,
        9.0,
        Color32::from_rgba_unmultiplied(138, 144, 153, (170.0 * a) as u8),
    );
}

// ---------------------------------------------------------------------------
// individual card
// ---------------------------------------------------------------------------

fn draw_card(
    painter: &egui::Painter,
    rect: Rect,
    pl: &ShelfPlaylist,
    index: usize,
    dist: f32,
    hover: f32,
    vis: f32,
    art_tex: Option<egui::TextureId>,
) {
    let is_center = dist < 0.45;
    let radius = (18.0 - dist * 1.6).max(14.0) as u8;
    let dim = (1.0 - dist * 0.18).clamp(0.45, 1.0) * vis;

    // Soft drop shadow.
    for i in 0..3 {
        painter.rect_filled(
            rect.expand(i as f32 * 2.0 + 1.0),
            corner(radius),
            black_a(((10.0 - dist * 1.5).max(4.0) * vis) as u8),
        );
    }
    let fill_a = if is_center {
        238.0
    } else {
        (224.0 - dist * 10.0).max(150.0)
    };
    painter.rect_filled(
        rect,
        corner(radius),
        Color32::from_rgba_unmultiplied(11, 13, 17, (fill_a * vis) as u8),
    );
    painter.line_segment(
        [
            Pos2::new(rect.left() + radius as f32, rect.top() + 1.0),
            Pos2::new(rect.right() - radius as f32, rect.top() + 1.0),
        ],
        Stroke::new(1.0, white_a((14.0 * vis) as u8)),
    );
    if is_center {
        // Champagne accent border + soft outer glow.
        painter.rect_stroke(
            rect,
            corner(radius),
            Stroke::new(1.6, champagne_a((215.0 * vis) as u8)),
            StrokeKind::Inside,
        );
        painter.rect_stroke(
            rect.expand(2.0),
            corner(radius + 2),
            Stroke::new(1.0, champagne_a((46.0 * vis) as u8)),
            StrokeKind::Outside,
        );
    } else {
        painter.rect_stroke(
            rect,
            corner(radius),
            Stroke::new(
                1.0,
                white_a(((22.0 - dist * 3.0).max(8.0) * vis) as u8),
            ),
            StrokeKind::Inside,
        );
    }

    // Cover art (the original card keeps a full-height square on the left).
    let pad = 12.0;
    let cs = (rect.height() - pad * 2.0).max(8.0);
    let cover = Rect::from_min_size(
        Pos2::new(rect.left() + pad, rect.top() + pad),
        Vec2::splat(cs),
    );
    // Cover art is painted opaque; fade it with the shelf's visibility.
    let art_painter = painter_alpha(painter, vis);
    match art_tex {
        Some(tex) => {
            art_painter.image(
                tex,
                cover,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        None => shelf_cover(&art_painter, cover, pl.hue, 12),
    }

    // "Visual preview" hover: play glyph over the cover.
    if hover > 0.02 {
        let ga = (hover * 0.72 * dim * 255.0) as u8;
        painter.circle_filled(cover.center(), cs * 0.24, black_a(ga));
        let c = cover.center();
        painter.add(egui::Shape::convex_polygon(
            vec![
                c + Vec2::new(-3.2, -6.0),
                c + Vec2::new(-3.2, 6.0),
                c + Vec2::new(5.6, 0.0),
            ],
            white_a(ga),
            Stroke::NONE,
        ));
    }

    let ink_c = Color32::from_rgba_unmultiplied(232, 236, 239, (236.0 * dim) as u8);
    let muted_c = Color32::from_rgba_unmultiplied(138, 144, 153, (225.0 * dim) as u8);
    let tx = cover.right() + 13.0;
    let text_w = (rect.right() - 12.0 - tx).max(20.0);

    // Source chip (NE / QQ / KG / QS / LOCAL).
    let src = source_color(pl.source);
    let chip_w = 14.0 + pl.source.chars().count() as f32 * 6.0;
    let chip = Rect::from_min_size(
        Pos2::new(tx, rect.top() + 13.0),
        Vec2::new(chip_w, 16.0),
    );
    painter.rect_filled(chip, corner(8), with_a(src, (46.0 * dim) as u8));
    text_c(painter, chip.center(), pl.source, 9.0, with_a(src, (240.0 * dim) as u8));

    text_l(
        painter,
        Pos2::new(tx, rect.top() + 41.0),
        truncate(&pl.name, text_w, 14.5),
        14.5,
        ink_c,
    );
    text_l(
        painter,
        Pos2::new(tx, rect.top() + 60.0),
        if pl.creator.is_empty() {
            format!("{} 首 · 歌单", pl.count)
        } else {
            format!("{} 首 · {}", pl.count, truncate(&pl.creator, text_w - 34.0, 10.0))
        },
        10.0,
        muted_c,
    );

    if is_center {
        // Centre card shows the "播放歌单 / 详情" affordances (the whole card
        // is the hit target and opens the detail panel).
        let btn = Rect::from_min_size(
            Pos2::new(tx, rect.bottom() - 34.0),
            Vec2::new(98.0, 22.0),
        );
        painter.rect_filled(btn, corner(11), champagne_a((226.0 * vis) as u8));
        painter.rect_stroke(
            btn,
            corner(11),
            Stroke::new(1.0, white_a((70.0 * vis) as u8)),
            StrokeKind::Inside,
        );
        let icon = Color32::from_rgba_unmultiplied(18, 16, 11, (240.0 * vis) as u8);
        let pc = Pos2::new(btn.left() + 14.0, btn.center().y);
        painter.add(egui::Shape::convex_polygon(
            vec![
                pc + Vec2::new(-2.6, -4.2),
                pc + Vec2::new(-2.6, 4.2),
                pc + Vec2::new(4.2, 0.0),
            ],
            icon,
            Stroke::NONE,
        ));
        text_l(
            painter,
            Pos2::new(pc.x + 9.0, btn.center().y),
            "播放歌单",
            10.0,
            icon,
        );
        if text_w > 132.0 {
            text_l(
                painter,
                Pos2::new(btn.right() + 10.0, btn.center().y),
                "详情 ›",
                9.5,
                muted_c,
            );
        }
    } else {
        // Side cards get a quiet "track bar" and their slot number.
        let line_y = rect.bottom() - 20.0;
        painter.line_segment(
            [
                Pos2::new(tx, line_y),
                Pos2::new(tx + text_w * 0.55, line_y),
            ],
            Stroke::new(2.5, white_a((26.0 * dim) as u8)),
        );
        if hover > 0.15 {
            painter.line_segment(
                [
                    Pos2::new(tx, line_y),
                    Pos2::new(tx + text_w * 0.55 * hover, line_y),
                ],
                Stroke::new(2.5, champagne_a((140.0 * dim * hover) as u8)),
            );
        }
        text_r(
            painter,
            Pos2::new(rect.right() - 14.0, line_y),
            format!("#{}", index + 1),
            9.0,
            white_a((72.0 * dim) as u8),
        );
    }

    // Distance dimming, applied last so cover, text and border all recede.
    if dist > 0.3 {
        let a = ((dist - 0.3) * 44.0 * vis).min(96.0) as u8;
        painter.rect_filled(rect, corner(radius), black_a(a));
    }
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
