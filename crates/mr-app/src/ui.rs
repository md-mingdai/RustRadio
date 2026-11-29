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

use crate::shelf::{self, ShelfState};

const TITLEBAR_H: f32 = 44.0;
const SEARCH_W: f32 = 620.0;
const SEARCH_H: f32 = 58.0;
const PLAYER_H: f32 = 86.0;
const HOME_TOP: f32 = 150.0;
const HOME_BOTTOM: f32 = 118.0;

#[derive(Clone)]
pub struct DemoTrack {
    pub title: String,
    pub artist: String,
    pub duration: u32,
    pub hue: f32,
    pub source: &'static str,
}

impl DemoTrack {
    fn new(title: &str, artist: &str, duration: u32, hue: f32) -> Self {
        Self {
            title: title.to_string(),
            artist: artist.to_string(),
            duration,
            hue,
            source: "NE",
        }
    }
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
    pub playlist_open: bool,
    pub fx_open: bool,
    pub playlist_tab: usize,
    pub fx_tab: usize,
    pub selected_preset: u32,
    pub active: usize,
    pub queue: Vec<DemoTrack>,
    pub quote_index: usize,
    pub toast: Option<(String, f64)>,
    pub volume_open: bool,
    pub immersive: bool,
    pub fullscreen: bool,
    pub lyrics: Vec<String>,
    pub lyric_index: usize,
    pub lyrics_active: bool,
    pub seek_active: bool,
    pub search_submit: bool,
    pub search_loading: bool,
    pub search_tracks: Vec<DemoTrack>,
    pub play_request: Option<usize>,
    pub login_open: bool,
    pub login_requested: bool,
    pub login_status: String,
    pub login_tab: usize,
    pub qr_texture: Option<egui::TextureHandle>,
    pub cookie_input: String,
    pub cookie_submit: bool,
    pub cover_texture: Option<egui::TextureHandle>,
    pub shelf: ShelfState,
    now: f64,
}

impl Default for UiState {
    fn default() -> Self {
        Self::new()
    }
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
            playlist_open: false,
            fx_open: false,
            playlist_tab: 0,
            fx_tab: 0,
            selected_preset: 0,
            active: 0,
            queue: vec![
                DemoTrack::new("Burning Man", "Patterns", 230, 0.92),
                DemoTrack::new("城外月光", "蓝心慈Cariny", 254, 0.58),
                DemoTrack::new("01 No doubt", "Naoki Sato", 198, 0.72),
                DemoTrack::new("世纪末寂夜", "icyball 冰球乐团", 242, 0.63),
                DemoTrack::new("卸载", "杨默依Moi", 208, 0.80),
            ],
            quote_index: 0,
            toast: None,
            volume_open: false,
            immersive: false,
            fullscreen: false,
            lyrics: Vec::new(),
            lyric_index: 0,
            lyrics_active: false,
            seek_active: false,
            search_submit: false,
            search_loading: false,
            search_tracks: Vec::new(),
            play_request: None,
            login_open: false,
            login_requested: false,
            login_status: String::new(),
            login_tab: 0,
            qr_texture: None,
            cookie_input: String::new(),
            cookie_submit: false,
            cover_texture: None,
            shelf: ShelfState::new(),
            now: 0.0,
        }
    }

    pub fn set_now(&mut self, now: f64) {
        self.now = now;
    }

    pub fn toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), self.now + 2.6));
    }

    fn active_track(&self) -> &DemoTrack {
        &self.queue[self.active.min(self.queue.len() - 1)]
    }

    pub fn next_track(&mut self) {
        if !self.queue.is_empty() {
            self.active = (self.active + 1) % self.queue.len();
            self.progress = 0.0;
            self.playing = true;
            self.home = false;
        }
    }

    pub fn prev_track(&mut self) {
        if !self.queue.is_empty() {
            self.active = (self.active + self.queue.len() - 1) % self.queue.len();
            self.progress = 0.0;
            self.playing = true;
            self.home = false;
        }
    }
}

pub fn draw(ui: &mut egui::Ui, s: &mut UiState) {
    s.set_now(ui.input(|i| i.time));
    let full = ui.max_rect();
    let painter = ui.painter().clone();

    // Right-click on the empty canvas toggles the playlist shelf. Registered
    // before every other widget so controls keep priority for the click.
    if !s.login_open && interact(ui, full, "canvas", Sense::click()).secondary_clicked() {
        s.shelf.toggle();
    }

    if s.home {
        draw_home(ui, &painter, s, full);
    } else if s.lyrics_active {
        draw_lyrics(&painter, s, full);
    }

    draw_search(ui, &painter, s, full);
    draw_top_right(ui, &painter, s, full);
    draw_titlebar(ui, &painter, s, full);
    draw_player(ui, &painter, s, full);

    if s.playlist_open {
        draw_playlist_panel(ui, &painter, s, full);
    }
    if s.fx_open {
        draw_fx_panel(ui, &painter, s, full);
    }
    shelf::draw(ui, &painter, &mut s.shelf, full);
    if s.login_open {
        draw_login_modal(ui, &painter, s, full);
    }

    draw_toast(ui, &painter, s, full);

    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
        if s.shelf.on_escape() {
            // The shelf eats Escape to close its detail panel first, then
            // the shelf itself.
        } else if s.fx_open {
            s.fx_open = false;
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

fn glass_fill() -> Color32 {
    Color32::from_rgba_unmultiplied(7, 9, 12, 214)
}

fn interact(ui: &mut egui::Ui, rect: Rect, id: &str, sense: Sense) -> egui::Response {
    ui.interact(rect, egui::Id::new(("mineradio", id)), sense)
}

fn hover_bg(ui: &egui::Ui, painter: &egui::Painter, rect: Rect, radius: u8, resp: &egui::Response) {
    if resp.hovered() {
        painter.rect_filled(rect, corner(radius), white_a(16));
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
) -> egui::Response {
    let resp = interact(ui, rect, id, Sense::click());
    let fill = if active {
        Color32::from_rgba_unmultiplied(255, 255, 255, 30)
    } else if resp.hovered() {
        white_a(16)
    } else {
        white_a(9)
    };
    painter.rect_filled(rect, corner(9), fill);
    if active {
        painter.rect_stroke(
            rect,
            corner(9),
            Stroke::new(1.0, white_a(40)),
            StrokeKind::Inside,
        );
    }
    text_c(painter, rect.center(), label, 11.0, if active { ink() } else { muted() });
    resp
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
    if resp.hovered() {
        let fill = if danger {
            Color32::from_rgb(220, 70, 84)
        } else {
            white_a(20)
        };
        painter.rect_filled(rect, corner(9), fill);
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let c = rect.center();
    let col = if danger && resp.hovered() { Color32::WHITE } else { white_a(150) };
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
    painter.circle_stroke(update.center(), 9.0, Stroke::new(1.3, white_a(120)));
    painter.line_segment(
        [update.center() + Vec2::new(0.0, 5.0), update.center() + Vec2::new(0.0, -4.0)],
        Stroke::new(1.3, white_a(120)),
    );
    painter.line_segment(
        [update.center() + Vec2::new(-3.0, -1.0), update.center() + Vec2::new(0.0, -4.0)],
        Stroke::new(1.3, white_a(120)),
    );
    painter.line_segment(
        [update.center() + Vec2::new(3.0, -1.0), update.center() + Vec2::new(0.0, -4.0)],
        Stroke::new(1.3, white_a(120)),
    );
    if upd_resp.clicked() {
        s.toast("已是最新版本");
    }

    let help_resp = interact(ui, help, "help", Sense::click());
    painter.circle_stroke(help.center(), 9.0, Stroke::new(1.1, white_a(110)));
    text_c(painter, help.center(), "?", 11.0, white_a(150));
    if help_resp.clicked() {
        s.toast("引导将在后续版本接入");
    }
}

// ---------------------------------------------------------------------------
// search
// ---------------------------------------------------------------------------

fn search_modes() -> [&'static str; 6] {
    ["All", "NE", "QQ", "KG", "QS", "Podcast"]
}

fn draw_search(ui: &mut egui::Ui, painter: &egui::Painter, s: &mut UiState, full: Rect) {
    if s.immersive {
        return;
    }
    let w = SEARCH_W.min(full.width() - 56.0);
    let rect = Rect::from_min_size(
        Pos2::new(full.center().x - w * 0.5, full.top() + 24.0),
        Vec2::new(w, SEARCH_H),
    );
    for i in 0..5 {
        painter.rect_filled(rect.expand(i as f32 * 2.5), corner(22), black_a(8));
    }
    painter.rect_filled(rect, corner(22), Color32::from_rgba_unmultiplied(4, 6, 9, 190));
    painter.rect_stroke(rect, corner(22), Stroke::new(1.0, white_a(34)), StrokeKind::Inside);

    let icon_c = Pos2::new(rect.left() + 24.0, rect.center().y);
    painter.circle_stroke(icon_c + Vec2::new(-1.0, -1.0), 6.0, Stroke::new(1.5, white_a(130)));
    painter.line_segment(
        [icon_c + Vec2::new(3.4, 3.4), icon_c + Vec2::new(8.0, 8.0)],
        Stroke::new(1.5, white_a(130)),
    );

    let edit_rect = Rect::from_min_max(
        Pos2::new(rect.left() + 46.0, rect.top() + 10.0),
        Pos2::new(rect.right() - 16.0, rect.bottom() - 10.0),
    );
    let edit = egui::TextEdit::singleline(&mut s.search)
        .frame(
            egui::Frame::default()
                .fill(Color32::TRANSPARENT)
                .inner_margin(egui::Margin::ZERO),
        )
        .hint_text("搜索歌曲、歌手...")
        .text_color(ink())
        .font(FontId::proportional(15.0))
        .desired_width(edit_rect.width());
    let resp = ui.put(edit_rect, edit);
    s.search_focus = resp.has_focus();
    if resp.changed() {
        s.search_results = !s.search.trim().is_empty();
    }
    if resp.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
        if !s.search.trim().is_empty() {
            s.search_results = true;
            s.search_submit = true;
        }
    }

    // upload button
    let up = Rect::from_min_size(
        Pos2::new(rect.right() + 12.0, rect.top()),
        Vec2::new(SEARCH_H, SEARCH_H),
    );
    let up_resp = interact(ui, up, "upload", Sense::click());
    painter.rect_filled(up, corner(22), Color32::from_rgba_unmultiplied(4, 6, 9, 190));
    painter.rect_stroke(up, corner(22), Stroke::new(1.0, white_a(30)), StrokeKind::Inside);
    if up_resp.hovered() {
        painter.rect_filled(up, corner(22), white_a(10));
    }
    let uc = up.center();
    painter.line_segment([uc + Vec2::new(0.0, 7.0), uc + Vec2::new(0.0, -6.0)], Stroke::new(1.4, white_a(160)));
    painter.line_segment([uc + Vec2::new(-4.5, -1.5), uc + Vec2::new(0.0, -6.0)], Stroke::new(1.4, white_a(160)));
    painter.line_segment([uc + Vec2::new(4.5, -1.5), uc + Vec2::new(0.0, -6.0)], Stroke::new(1.4, white_a(160)));
    painter.line_segment([uc + Vec2::new(-8.0, 5.0), uc + Vec2::new(8.0, 5.0)], Stroke::new(1.2, white_a(90)));
    if up_resp.clicked() {
        s.toast("请拖入音频或封面文件");
    }

    if s.search_focus || s.search_results || s.diy {
        let modes = search_modes();
        let tab_w = 54.0;
        let gap = 6.0;
        let total = tab_w * modes.len() as f32 + gap * (modes.len() - 1) as f32;
        let mut x = rect.center().x - total * 0.5;
        let y = rect.bottom() + 9.0;
        for (i, mode) in modes.iter().enumerate() {
            let r = Rect::from_min_size(Pos2::new(x, y), Vec2::new(tab_w, 24.0));
            if pill(ui, painter, r, mode, &format!("search-mode-{i}"), s.search_mode == i).clicked() {
                s.search_mode = i;
            }
            x += tab_w + gap;
        }
    }

    if s.search_results {
        draw_search_results(ui, painter, s, rect);
    }
}

fn draw_search_results(ui: &mut egui::Ui, painter: &egui::Painter, s: &mut UiState, search: Rect) {
    if s.search_loading {
        let rect = Rect::from_min_size(
            Pos2::new(search.left(), search.bottom() + 42.0),
            Vec2::new(search.width(), 58.0),
        );
        panel(painter, rect, 18, Color32::from_rgba_unmultiplied(10, 12, 17, 238));
        text_c(painter, rect.center(), "正在搜索…", 12.0, muted());
        return;
    }
    let provider_results = !s.search_tracks.is_empty();
    let q = s.search.trim().to_lowercase();
    let matches: Vec<usize> = if provider_results {
        (0..s.search_tracks.len()).collect()
    } else {
        s.queue
            .iter()
            .enumerate()
            .filter(|(_, t)| {
                q.is_empty()
                    || t.title.to_lowercase().contains(&q)
                    || t.artist.to_lowercase().contains(&q)
            })
            .map(|(i, _)| i)
            .collect()
    };
    let rows = matches.len().max(1).min(5);
    let rect = Rect::from_min_size(
        Pos2::new(search.left(), search.bottom() + 42.0),
        Vec2::new(search.width(), 18.0 + rows as f32 * 54.0),
    );
    panel(painter, rect, 18, Color32::from_rgba_unmultiplied(10, 12, 17, 238));
    if matches.is_empty() {
        text_c(painter, rect.center(), "没有找到相关歌曲", 12.0, muted());
        return;
    }
    let mut y = rect.top() + 12.0;
    for idx in matches {
        let row = Rect::from_min_size(Pos2::new(rect.left() + 8.0, y), Vec2::new(rect.width() - 16.0, 50.0));
        let resp = interact(ui, row, &format!("search-row-{idx}"), Sense::click());
        if resp.hovered() {
            painter.rect_filled(row, corner(12), white_a(12));
        }
        let track = if provider_results {
            s.search_tracks[idx].clone()
        } else {
            s.queue[idx].clone()
        };
        let art = Rect::from_min_size(Pos2::new(row.left() + 6.0, row.center().y - 19.0), Vec2::splat(38.0));
        cover_art(painter, art, track.hue, 10);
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
            if provider_results {
                s.play_request = Some(idx);
            } else {
                s.active = idx;
                s.playing = true;
                s.home = false;
            }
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

    let home_resp = interact(ui, home, "go-home", Sense::click());
    painter.circle_filled(home.center(), 19.0, Color32::from_rgba_unmultiplied(8, 10, 13, 180));
    painter.circle_stroke(home.center(), 19.0, Stroke::new(1.0, white_a(28)));
    if home_resp.hovered() {
        painter.circle_filled(home.center(), 19.0, white_a(16));
    }
    let c = home.center();
    painter.line_segment([c + Vec2::new(-7.0, -1.0), c + Vec2::new(0.0, -8.0)], Stroke::new(1.3, white_a(170)));
    painter.line_segment([c + Vec2::new(0.0, -8.0), c + Vec2::new(7.0, -1.0)], Stroke::new(1.3, white_a(170)));
    painter.line_segment([c + Vec2::new(-5.0, 0.0), c + Vec2::new(-5.0, 7.0)], Stroke::new(1.3, white_a(170)));
    painter.line_segment([c + Vec2::new(5.0, 0.0), c + Vec2::new(5.0, 7.0)], Stroke::new(1.3, white_a(170)));
    painter.line_segment([c + Vec2::new(-5.0, 7.0), c + Vec2::new(5.0, 7.0)], Stroke::new(1.3, white_a(170)));
    if home_resp.clicked() {
        s.home = true;
        s.playing = false;
    }

    let user_resp = interact(ui, user, "user", Sense::click());
    painter.rect_filled(user, corner(19), Color32::from_rgba_unmultiplied(8, 10, 13, 180));
    painter.rect_stroke(user, corner(19), Stroke::new(1.0, white_a(26)), StrokeKind::Inside);
    if user_resp.hovered() {
        painter.rect_filled(user, corner(19), white_a(12));
    }
    let av = Pos2::new(user.left() + 20.0, user.center().y);
    painter.circle_filled(av, 13.0, hsv(0.55, 0.55, 0.55));
    painter.circle_filled(av + Vec2::new(-3.0, -4.0), 5.0, white_a(170));
    painter.circle_filled(av + Vec2::new(2.0, 5.0), 7.0, white_a(120));
    text_l(painter, Pos2::new(user.left() + 40.0, user.center().y - 8.0), "Mineradio", 12.0, ink());
    text_l(painter, Pos2::new(user.left() + 40.0, user.center().y + 8.0), "未登录", 10.0, muted());
    let vip = Rect::from_min_size(Pos2::new(user.right() - 38.0, user.center().y - 8.0), Vec2::new(28.0, 16.0));
    painter.rect_filled(vip, corner(5), Color32::from_rgba_unmultiplied(244, 210, 138, 36));
    text_c(painter, vip.center(), "VIP", 9.0, champagne());
    if user_resp.clicked() {
        s.login_open = true;
        s.login_requested = true;
        s.login_status = "正在获取二维码…".to_string();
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

fn draw_home(ui: &mut egui::Ui, painter: &egui::Painter, s: &mut UiState, full: Rect) {
    let cw = (full.width() - 72.0).min(1240.0);
    let top = full.top() + HOME_TOP;
    let bottom = full.bottom() - HOME_BOTTOM;
    let container = Rect::from_min_size(
        Pos2::new(full.center().x - cw * 0.5, top),
        Vec2::new(cw, (bottom - top).max(240.0)),
    );
    let gap = 14.0;
    let hero_w = (cw * 0.37).max(330.0);
    let hero = Rect::from_min_size(container.min, Vec2::new(hero_w, container.height()));
    let right_x = hero.right() + gap;
    let right_w = container.right() - right_x;

    draw_home_hero(ui, painter, s, hero);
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
        draw_home_card(painter, r, labels[i], titles[i], subs[i], hues[i], i);
        if interact(ui, r, &format!("home-card-{i}"), Sense::click()).clicked() {
            match i {
                0 | 2 => {
                    s.playing = true;
                    s.home = false;
                    s.toast("演示播放已开始；音频将在 M2 接入");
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
    draw_listening_card(ui, painter, s, listen);
    let next = Rect::from_min_size(
        Pos2::new(right_x + listen_w + gap, y2),
        Vec2::new(right_w - listen_w - gap, row_h),
    );
    draw_next_card(ui, painter, s, next);

    let y3 = y2 + row_h + gap;
    let foryou = Rect::from_min_size(Pos2::new(right_x, y3), Vec2::new(right_w, row_h));
    draw_for_you(ui, painter, s, foryou);

    let y4 = y3 + row_h + gap;
    let half = (right_w - gap) * 0.5;
    let discover = Rect::from_min_size(Pos2::new(right_x, y4), Vec2::new(half, row_h));
    let picks = Rect::from_min_size(Pos2::new(right_x + half + gap, y4), Vec2::new(half, row_h));
    draw_entry_card(ui, painter, s, discover, "DISCOVER · 音乐发现", "平台热歌与个人偏好", "打开平台推荐中心", 81);
    draw_entry_card(ui, painter, s, picks, "PLATFORM PICKS · 平台推荐", "推荐电台 / 歌单", "读取每日歌曲、推荐歌单", 98);
}

fn draw_home_hero(ui: &mut egui::Ui, painter: &egui::Painter, s: &mut UiState, rect: Rect) {
    panel(painter, rect, 28, Color32::from_rgba_unmultiplied(12, 14, 19, 230));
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
    let q = QUOTES[(quote_idx + s.quote_index) % QUOTES.len()];
    text_l(
        painter,
        Pos2::new(rect.left() + 28.0, rect.top() + 46.0),
        date,
        12.0,
        white_a(170),
    );
    painter.text(
        Pos2::new(rect.left() + 26.0, rect.top() + 92.0),
        Align2::LEFT_TOP,
        time,
        FontId::proportional(64.0),
        ink(),
    );
    let quote_y = rect.top() + 186.0;
    painter.text(
        Pos2::new(rect.left() + 28.0, quote_y),
        Align2::LEFT_TOP,
        format!("“{}”", q.0),
        FontId::proportional(26.0),
        ink(),
    );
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
    if pill(ui, painter, b1, "换一条", "quote-next", false).clicked() {
        s.quote_index = (s.quote_index + 1) % QUOTES.len();
    }
    if pill(ui, painter, b2, "选择 MP4", "hero-mp4", false).clicked() {
        s.toast("背景视频将在后续版本接入");
    }
    if pill(ui, painter, b3, "展开播放器控制台", "hero-console", false).clicked() {
        s.home = false;
        s.toast("播放器控制台已展开");
    }
}

fn draw_home_card(
    painter: &egui::Painter,
    rect: Rect,
    label: &str,
    title: &str,
    sub: &str,
    hue: f32,
    variant: usize,
) {
    painter.rect_filled(rect, corner(20), Color32::from_rgba_unmultiplied(12, 14, 19, 216));
    painter.rect_stroke(rect, corner(20), Stroke::new(1.0, white_a(18)), StrokeKind::Inside);
    let art_sz = (rect.height() * 0.50).clamp(54.0, 74.0);
    let art = Rect::from_min_size(
        Pos2::new(rect.right() - art_sz - 10.0, rect.top() + 14.0),
        Vec2::splat(art_sz),
    );
    cover_art(painter, art, hue, 16);
    if variant == 2 {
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

fn draw_listening_card(ui: &mut egui::Ui, painter: &egui::Painter, s: &mut UiState, rect: Rect) {
    panel(painter, rect, 20, Color32::from_rgba_unmultiplied(12, 14, 19, 216));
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
        muted(),
    );
    let metrics = [("0 分钟", "聆听时长"), ("0 首", "今日歌曲"), ("等待记录", "开始播放后生成")];
    let col_w = (rect.width() - 32.0) / 3.0;
    for (i, (v, l)) in metrics.iter().enumerate() {
        let x = rect.left() + 16.0 + i as f32 * col_w;
        painter.text(
            Pos2::new(x, rect.top() + 48.0),
            Align2::LEFT_TOP,
            *v,
            FontId::proportional(20.0),
            if i == 2 { muted() } else { ink() },
        );
        text_l(painter, Pos2::new(x, rect.top() + 78.0), *l, 9.5, muted());
    }
    if interact(ui, rect, "listening-card", Sense::click()).clicked() {
        s.toast("听歌画像将在播放后生成");
    }
}

fn draw_next_card(ui: &mut egui::Ui, painter: &egui::Painter, s: &mut UiState, rect: Rect) {
    panel(painter, rect, 20, Color32::from_rgba_unmultiplied(12, 14, 19, 216));
    let art = Rect::from_min_size(
        Pos2::new(rect.left() + 16.0, rect.center().y - 30.0),
        Vec2::splat(60.0),
    );
    cover_art(painter, art, 0.55, 14);
    text_l(painter, Pos2::new(art.right() + 12.0, rect.top() + 22.0), "NEXT UP · 接下来播放", 9.5, white_a(150));
    text_l(painter, Pos2::new(art.right() + 12.0, rect.top() + 44.0), "队列里还没有歌曲", 14.0, ink());
    text_l(painter, Pos2::new(art.right() + 12.0, rect.top() + 64.0), "点击打开音乐库", 10.0, muted());
    let c = Pos2::new(rect.right() - 22.0, rect.center().y);
    painter.circle_stroke(c, 14.0, Stroke::new(1.0, white_a(40)));
    text_c(painter, c, "›", 16.0, white_a(130));
    if interact(ui, rect, "next-card", Sense::click()).clicked() {
        s.playlist_open = true;
        s.playlist_tab = 0;
    }
}

fn draw_for_you(ui: &mut egui::Ui, painter: &egui::Painter, s: &mut UiState, rect: Rect) {
    panel(painter, rect, 20, Color32::from_rgba_unmultiplied(12, 14, 19, 216));
    text_l(painter, Pos2::new(rect.left() + 16.0, rect.top() + 20.0), "FOR YOU · 为你挑选", 9.5, white_a(150));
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
    text_l(painter, Pos2::new(note.left() + 14.0, note.top() + 22.0), "等待你的音乐", 12.0, ink());
    text_l(painter, Pos2::new(note.left() + 14.0, note.top() + 42.0), "登录平台或导入本地音乐后生成推荐。", 9.5, muted());
    let items = [("Old School", "Oily James / Sky Lilights", 0.58), ("How Long", "Charlie Puth", 0.92), ("瞬其自然", "颜人中", 0.42)];
    let item_w = (rect.width() * 0.40 - 46.0) / 3.0;
    for (i, (title, artist, hue)) in items.iter().enumerate() {
        let x = rect.left() + 16.0 + i as f32 * (item_w + 8.0);
        let r = Rect::from_min_size(Pos2::new(x, rect.top() + 66.0), Vec2::new(item_w, rect.height() - 96.0));
        if r.width() < 70.0 {
            break;
        }
        cover_art(painter, r, *hue, 12);
        painter.rect_filled(
            Rect::from_min_size(Pos2::new(r.left(), r.bottom() - 30.0), Vec2::new(r.width(), 30.0)),
            corner(0),
            black_a(110),
        );
        text_l(painter, Pos2::new(r.left() + 6.0, r.bottom() - 20.0), truncate(title, r.width() - 12.0, 9.5), 9.5, ink());
        text_l(painter, Pos2::new(r.left() + 6.0, r.bottom() - 9.0), truncate(artist, r.width() - 12.0, 8.0), 8.0, muted());
        if interact(ui, r, &format!("foryou-{i}"), Sense::click()).clicked() {
            s.active = i % s.queue.len();
            s.playing = true;
            s.home = false;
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
) {
    panel(painter, rect, 20, Color32::from_rgba_unmultiplied(12, 14, 19, 216));
    text_l(painter, Pos2::new(rect.left() + 16.0, rect.top() + 20.0), label, 9.5, white_a(150));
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
        let h = 10.0 + ((icon as f32 * 7.0 + i as f32 * 11.0) % 26.0);
        let x = ic.left() + i as f32 * 15.0;
        painter.rect_filled(
            Rect::from_min_max(Pos2::new(x, ic.bottom() - h), Pos2::new(x + 8.0, ic.bottom())),
            corner(2),
            white_a(40 + i as u8 * 18),
        );
    }
    let c = Pos2::new(rect.right() - 22.0, rect.center().y);
    painter.circle_stroke(c, 14.0, Stroke::new(1.0, white_a(40)));
    text_c(painter, c, "›", 16.0, white_a(130));
    if interact(ui, rect, label, Sense::click()).clicked() {
        s.toast("平台推荐将在 M4 接入");
    }
}

// ---------------------------------------------------------------------------
// player bar
// ---------------------------------------------------------------------------

fn fmt_time(secs: f32) -> String {
    let secs = secs.max(0.0) as u32;
    format!("{}:{:02}", secs / 60, secs % 60)
}

fn draw_player(ui: &mut egui::Ui, painter: &egui::Painter, s: &mut UiState, full: Rect) {
    let w = if s.immersive {
        620.0
    } else {
        1080.0f32.min(full.width() - 56.0)
    };
    let rect = Rect::from_min_size(
        Pos2::new(full.center().x - w * 0.5, full.bottom() - PLAYER_H - 16.0),
        Vec2::new(w, PLAYER_H),
    );
    for i in 0..6 {
        painter.rect_filled(rect.expand(i as f32 * 3.0), corner(50), black_a(9));
    }
    painter.rect_filled(rect, corner(50), Color32::from_rgba_unmultiplied(6, 8, 11, 200));
    painter.rect_stroke(rect, corner(50), Stroke::new(1.0, white_a(24)), StrokeKind::Inside);

    let track = s.active_track().clone();
    let dur = track.duration as f32;

    // progress line
    let pg = Rect::from_min_max(
        Pos2::new(rect.left() + 40.0, rect.top() + 10.0),
        Pos2::new(rect.right() - 40.0, rect.top() + 14.0),
    );
    let pg_resp = interact(ui, pg.expand2(Vec2::new(0.0, 8.0)), "progress", Sense::click_and_drag());
    if pg_resp.dragged() || pg_resp.clicked() {
        if let Some(p) = ui.input(|i| i.pointer.interact_pos()) {
            s.progress = ((p.x - pg.left()) / pg.width().max(1.0)).clamp(0.0, 1.0);
            s.seek_active = true;
        }
    }
    painter.rect_filled(pg, corner(2), white_a(28));
    let fill = Rect::from_min_max(pg.min, Pos2::new(pg.left() + pg.width() * s.progress, pg.bottom()));
    painter.rect_filled(fill, corner(2), white_a(225));
    if pg_resp.hovered() || pg_resp.dragged() {
        painter.circle_filled(
            Pos2::new(pg.left() + pg.width() * s.progress, pg.center().y),
            6.0,
            Color32::WHITE,
        );
    }

    // left cluster
    let art = Rect::from_min_size(
        Pos2::new(rect.left() + 20.0, rect.center().y - 26.0 + 2.0),
        Vec2::splat(52.0),
    );
    if let Some(tex) = &s.cover_texture {
        painter.image(
            tex.id(),
            art,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
        painter.rect_stroke(art, corner(12), Stroke::new(1.0, white_a(26)), StrokeKind::Inside);
    } else {
        cover_art(painter, art, track.hue, 12);
    }
    text_l(
        painter,
        Pos2::new(art.right() + 12.0, rect.center().y - 12.0),
        truncate(&track.title, 130.0, 13.0),
        13.0,
        ink(),
    );
    text_l(painter, Pos2::new(art.right() + 12.0, rect.center().y + 10.0), truncate(&track.artist, 130.0, 10.0), 10.0, muted());
    let q = Rect::from_min_size(Pos2::new(art.right() + 150.0, rect.center().y - 10.0), Vec2::new(32.0, 18.0));
    painter.rect_filled(q, corner(5), white_a(20));
    text_c(painter, q.center(), "母带", 9.0, white_a(190));

    // center cluster
    let center = Pos2::new(rect.center().x, rect.center().y);
    let order = ["heart", "plus", "shuffle", "repeat", "prev", "play", "next", "list"];
    let btn = 36.0;
    let gap = 8.0;
    let total = order.len() as f32 * btn + (order.len() - 1) as f32 * gap;
    let mut x = center.x - total * 0.5;
    for name in order.iter() {
        let is_play = *name == "play";
        let sz = if is_play { 48.0 } else { btn };
        let r = Rect::from_center_size(Pos2::new(x + sz * 0.5, center.y), Vec2::splat(sz));
        x += sz + gap;
        let resp = interact(ui, r, &format!("player-{name}"), Sense::click());
        if is_play {
            painter.circle_filled(r.center(), sz * 0.5, if resp.hovered() { Color32::WHITE } else { white_a(238) });
            let col = Color32::from_rgb(10, 12, 14);
            if s.playing {
                painter.rect_filled(
                    Rect::from_center_size(r.center() + Vec2::new(-4.0, 0.0), Vec2::new(3.0, 14.0)),
                    corner(1),
                    col,
                );
                painter.rect_filled(
                    Rect::from_center_size(r.center() + Vec2::new(4.0, 0.0), Vec2::new(3.0, 14.0)),
                    corner(1),
                    col,
                );
            } else {
                let c = r.center() + Vec2::new(1.5, 0.0);
                painter.add(egui::Shape::convex_polygon(
                    vec![c + Vec2::new(-4.0, -6.0), c + Vec2::new(-4.0, 6.0), c + Vec2::new(6.0, 0.0)],
                    col,
                    Stroke::NONE,
                ));
            }
            if resp.clicked() {
                s.playing = !s.playing;
                if s.playing {
                    s.home = false;
                }
            }
        } else if resp.hovered() {
            painter.circle_filled(r.center(), r.width() * 0.38, white_a(14));
        }
        let col = if resp.hovered() { ink() } else { white_a(190) };
        match *name {
            "heart" => {
                let c = r.center();
                let hc = if s.liked { Color32::from_rgb(255, 120, 140) } else { col };
                text_c(painter, c, "♥", 16.0, hc);
                if resp.clicked() {
                    s.liked = !s.liked;
                    s.toast(if s.liked { "已喜欢" } else { "已取消喜欢" });
                }
            }
            "plus" => {
                let c = r.center();
                painter.line_segment([c + Vec2::new(-6.0, 0.0), c + Vec2::new(6.0, 0.0)], Stroke::new(1.4, col));
                painter.line_segment([c + Vec2::new(0.0, -6.0), c + Vec2::new(0.0, 6.0)], Stroke::new(1.4, col));
                if resp.clicked() {
                    s.toast("已加入下一个播放");
                }
            }
            "shuffle" => {
                let c = r.center();
                painter.line_segment([c + Vec2::new(-7.0, 4.0), c + Vec2::new(7.0, -4.0)], Stroke::new(1.3, col));
                painter.line_segment([c + Vec2::new(-7.0, -4.0), c + Vec2::new(7.0, 4.0)], Stroke::new(1.3, col));
                if resp.clicked() {
                    s.toast("随机播放");
                }
            }
            "repeat" => {
                let c = r.center();
                painter.line_segment([c + Vec2::new(-7.0, 0.0), c + Vec2::new(7.0, 0.0)], Stroke::new(1.3, col));
                painter.line_segment([c + Vec2::new(-7.0, 0.0), c + Vec2::new(-3.0, -4.0)], Stroke::new(1.3, col));
                painter.line_segment([c + Vec2::new(7.0, 0.0), c + Vec2::new(3.0, 4.0)], Stroke::new(1.3, col));
                if resp.clicked() {
                    s.toast("列表循环");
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
            "list" => {
                let c = r.center();
                for i in -1..=1 {
                    painter.line_segment(
                        [c + Vec2::new(-7.0, i as f32 * 4.5), c + Vec2::new(7.0, i as f32 * 4.5)],
                        Stroke::new(1.3, col),
                    );
                }
                if resp.clicked() {
                    s.playlist_open = !s.playlist_open;
                }
            }
            _ => {}
        }
    }

    // right cluster
    let mut x = rect.right() - 18.0;
    let time_w = 76.0;
    let total_secs = dur * s.progress;
    text_r(
        painter,
        Pos2::new(x, rect.center().y + 2.0),
        format!("{} / {}", fmt_time(total_secs), fmt_time(dur)),
        10.0,
        white_a(160),
    );
    x -= time_w;
    let buttons = ["fullscreen", "immersive", "hide", "volume", "lyrics"];
    for name in buttons {
        let r = Rect::from_center_size(Pos2::new(x - 18.0, rect.center().y), Vec2::new(30.0, 30.0));
        x -= 36.0;
        let resp = interact(ui, r, &format!("right-{name}"), Sense::click());
        if resp.hovered() {
            painter.circle_filled(r.center(), 14.0, white_a(14));
        }
        let c = r.center();
        let col = if resp.hovered() { ink() } else { white_a(180) };
        match name {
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
                    s.toast("控制台自动隐藏");
                }
            }
            "volume" => {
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
            "lyrics" => {
                text_c(painter, c, "词", 12.0, col);
                if resp.clicked() {
                    s.toast("歌词舞台将在 M2 接入");
                }
            }
            _ => {}
        }
    }

    if s.volume_open {
        let pop = Rect::from_min_size(
            Pos2::new(rect.right() - 230.0, rect.top() - 54.0),
            Vec2::new(190.0, 40.0),
        );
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

fn draw_lyrics(painter: &egui::Painter, s: &UiState, full: Rect) {
    if s.lyrics.is_empty() {
        return;
    }
    let idx = s.lyric_index.min(s.lyrics.len() - 1);
    let center = Pos2::new(full.center().x, full.center().y - 30.0);
    let gap = if s.immersive { 62.0 } else { 52.0 };
    let active_size = if s.immersive { 46.0 } else { 38.0 };
    for off in -2i32..=2 {
        let i = idx as i32 + off;
        if i < 0 || i as usize >= s.lyrics.len() {
            continue;
        }
        let text = &s.lyrics[i as usize];
        if text.trim().is_empty() {
            continue;
        }
        let y = center.y + off as f32 * gap;
        if off == 0 {
            // soft glow layers
            painter.text(
                Pos2::new(center.x, y),
                Align2::CENTER_CENTER,
                text,
                FontId::proportional(active_size + 4.0),
                Color32::from_rgba_unmultiplied(255, 240, 184, 22),
            );
            painter.text(
                Pos2::new(center.x, y),
                Align2::CENTER_CENTER,
                text,
                FontId::proportional(active_size + 1.0),
                Color32::from_rgba_unmultiplied(255, 240, 184, 40),
            );
            painter.text(
                Pos2::new(center.x, y),
                Align2::CENTER_CENTER,
                text,
                FontId::proportional(active_size),
                Color32::from_rgb(255, 248, 226),
            );
        } else {
            let a = if off.abs() == 1 { 120 } else { 54 };
            painter.text(
                Pos2::new(center.x, y),
                Align2::CENTER_CENTER,
                text,
                FontId::proportional(active_size * 0.58),
                Color32::from_rgba_unmultiplied(232, 236, 239, a),
            );
        }
    }
    // Fine accent line under the active row.
    let line_w = 54.0;
    painter.line_segment(
        [
            Pos2::new(center.x - line_w * 0.5, center.y + active_size * 0.8),
            Pos2::new(center.x + line_w * 0.5, center.y + active_size * 0.8),
        ],
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 240, 184, 80)),
    );
}

// ---------------------------------------------------------------------------
// playlist panel
// ---------------------------------------------------------------------------

fn draw_playlist_panel(ui: &mut egui::Ui, painter: &egui::Painter, s: &mut UiState, full: Rect) {
    let rect = Rect::from_min_size(
        Pos2::new(full.left() + 32.0, full.top() + 78.0),
        Vec2::new(340.0, (full.height() - 120.0).min(720.0)),
    );
    panel(painter, rect, 20, Color32::from_rgba_unmultiplied(8, 10, 14, 238));
    text_l(painter, Pos2::new(rect.left() + 18.0, rect.top() + 26.0), "歌单 / 队列", 14.0, ink());
    text_l(painter, Pos2::new(rect.left() + 18.0, rect.top() + 46.0), "QUEUE · 鼠标移开自动隐藏", 9.0, muted());
    let shuffle = Rect::from_min_size(Pos2::new(rect.right() - 76.0, rect.top() + 16.0), Vec2::new(58.0, 24.0));
    if pill(ui, painter, shuffle, "随机", "playlist-shuffle", false).clicked() {
        s.toast("已随机排序队列");
    }
    let tabs = ["当前队列", "我的歌单", "我的播客"];
    let tab_w = 82.0;
    for (i, tab) in tabs.iter().enumerate() {
        let r = Rect::from_min_size(
            Pos2::new(rect.left() + 14.0 + i as f32 * (tab_w + 6.0), rect.top() + 62.0),
            Vec2::new(tab_w, 24.0),
        );
        if pill(ui, painter, r, tab, &format!("playlist-tab-{i}"), s.playlist_tab == i).clicked() {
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
        let mut y = list_top;
        for (i, track) in s.queue.clone().iter().enumerate() {
            let row = Rect::from_min_size(Pos2::new(rect.left() + 10.0, y), Vec2::new(rect.width() - 20.0, 58.0));
            let resp = interact(ui, row, &format!("queue-row-{i}"), Sense::click());
            if s.active == i {
                painter.rect_filled(row, corner(12), white_a(18));
            } else if resp.hovered() {
                painter.rect_filled(row, corner(12), white_a(10));
            }
            let art = Rect::from_min_size(Pos2::new(row.left() + 6.0, row.center().y - 21.0), Vec2::splat(42.0));
            cover_art(painter, art, track.hue, 10);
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
            if resp.hovered() {
                painter.rect_filled(row, corner(12), white_a(10));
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

fn draw_fx_panel(ui: &mut egui::Ui, painter: &egui::Painter, s: &mut UiState, full: Rect) {
    let w = 444.0f32.min(full.width() - 48.0);
    let h = (full.height() - 132.0).min(650.0);
    let rect = Rect::from_min_size(Pos2::new(full.right() - w - 24.0, full.bottom() - 92.0 - h), Vec2::new(w, h));
    panel(painter, rect, 20, Color32::from_rgba_unmultiplied(6, 8, 10, 244));
    text_l(painter, Pos2::new(rect.left() + 18.0, rect.top() + 26.0), "视觉控制台", 14.0, ink());
    text_l(painter, Pos2::new(rect.left() + 18.0, rect.top() + 46.0), "MINERADIO VISUALS · 鼠标移开自动隐藏", 9.0, muted());
    let close = Rect::from_min_size(Pos2::new(rect.right() - 34.0, rect.top() + 14.0), Vec2::new(20.0, 20.0));
    if interact(ui, close, "fx-close", Sense::click()).clicked() {
        s.fx_open = false;
    }
    text_c(painter, close.center(), "×", 13.0, muted());

    let tabs = ["常用", "界面", "歌词", "动效", "歌单架", "系统"];
    let tab_w = 54.0;
    for (i, tab) in tabs.iter().enumerate() {
        let r = Rect::from_min_size(
            Pos2::new(rect.left() + 18.0 + i as f32 * (tab_w + 5.0), rect.top() + 66.0),
            Vec2::new(tab_w, 24.0),
        );
        if pill(ui, painter, r, tab, &format!("fx-tab-{i}"), s.fx_tab == i).clicked() {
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
        painter.rect_filled(r, corner(12), Color32::from_rgba_unmultiplied(16, 19, 24, 230));
        if resp.hovered() || s.selected_preset == preset_id {
            painter.rect_stroke(r, corner(12), Stroke::new(1.0, white_a(44)), StrokeKind::Inside);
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

    // A few real controls below the preset grid (approximate FX console).
    let controls_top = (y + 16.0).min(content.bottom() - 120.0);
    if controls_top < content.bottom() - 40.0 {
        let labels = [("强度", 0.85), ("深度", 0.20)];
        let mut cy = controls_top;
        for (label, value) in labels {
            if cy + 28.0 > content.bottom() {
                break;
            }
            text_l(painter, Pos2::new(content.left(), cy + 12.0), label, 10.5, white_a(180));
            let slider = Rect::from_min_max(
                Pos2::new(content.left() + 74.0, cy + 9.0),
                Pos2::new(content.right() - 44.0, cy + 15.0),
            );
            painter.rect_filled(slider, corner(3), white_a(24));
            let fill = Rect::from_min_max(slider.min, Pos2::new(slider.left() + slider.width() * value, slider.bottom()));
            painter.rect_filled(fill, corner(3), white_a(200));
            painter.circle_filled(Pos2::new(fill.right(), slider.center().y), 5.0, Color32::WHITE);
            text_r(painter, Pos2::new(content.right(), cy + 12.0), format!("{value:.2}"), 9.5, muted());
            cy += 32.0;
        }
    }
}

// ---------------------------------------------------------------------------
// login modal
// ---------------------------------------------------------------------------

fn draw_login_modal(ui: &mut egui::Ui, painter: &egui::Painter, s: &mut UiState, full: Rect) {
    painter.rect_filled(full, corner(0), black_a(150));
    let rect = Rect::from_center_size(full.center(), Vec2::new(400.0, 500.0));
    panel(painter, rect, 20, Color32::from_rgba_unmultiplied(10, 12, 16, 250));
    text_l(painter, Pos2::new(rect.left() + 24.0, rect.top() + 30.0), "登录网易云音乐", 16.0, ink());
    text_l(
        painter,
        Pos2::new(rect.left() + 24.0, rect.top() + 52.0),
        "登录后解锁歌单同步、搜索与更高音质",
        9.5,
        muted(),
    );
    let close = Rect::from_min_size(Pos2::new(rect.right() - 38.0, rect.top() + 18.0), Vec2::new(22.0, 22.0));
    if interact(ui, close, "login-close", Sense::click()).clicked() {
        s.login_open = false;
    }
    text_c(painter, close.center(), "×", 15.0, muted());

    let tabs = ["扫码登录", "Cookie"];
    let tab_w = 96.0;
    for (i, tab) in tabs.iter().enumerate() {
        let r = Rect::from_min_size(
            Pos2::new(rect.left() + 24.0 + i as f32 * (tab_w + 8.0), rect.top() + 74.0),
            Vec2::new(tab_w, 30.0),
        );
        if pill(ui, painter, r, tab, &format!("login-tab-{i}"), s.login_tab == i).clicked() {
            s.login_tab = i;
        }
    }

    if s.login_tab == 0 {
        let qr = Rect::from_center_size(
            Pos2::new(rect.center().x, rect.top() + 216.0),
            Vec2::splat(190.0),
        );
        painter.rect_filled(qr, corner(16), Color32::from_rgba_unmultiplied(24, 28, 34, 230));
        painter.rect_stroke(qr, corner(16), Stroke::new(1.0, white_a(18)), StrokeKind::Inside);
        if let Some(tex) = &s.qr_texture {
            painter.image(
                tex.id(),
                qr.shrink(10.0),
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        } else {
            text_c(painter, qr.center(), "二维码加载中…", 12.0, muted());
        }
        let status = if s.login_status.is_empty() {
            "打开网易云音乐 App，扫描二维码登录"
        } else {
            s.login_status.as_str()
        };
        painter.text(
            Pos2::new(rect.center().x, qr.bottom() + 26.0),
            Align2::CENTER_CENTER,
            status,
            FontId::proportional(11.0),
            white_a(170),
        );
        let refresh = Rect::from_center_size(
            Pos2::new(rect.center().x, qr.bottom() + 62.0),
            Vec2::new(108.0, 30.0),
        );
        if pill(ui, painter, refresh, "刷新二维码", "login-refresh", false).clicked() {
            s.login_requested = true;
            s.login_status = "正在获取二维码…".to_string();
        }
    } else {
        let box_rect = Rect::from_min_size(
            Pos2::new(rect.left() + 24.0, rect.top() + 120.0),
            Vec2::new(rect.width() - 48.0, 210.0),
        );
        painter.rect_filled(box_rect, corner(14), Color32::from_rgba_unmultiplied(16, 19, 24, 230));
        painter.rect_stroke(box_rect, corner(14), Stroke::new(1.0, white_a(20)), StrokeKind::Inside);
        let edit_rect = box_rect.shrink(12.0);
        let edit = egui::TextEdit::multiline(&mut s.cookie_input)
            .frame(
                egui::Frame::default()
                    .fill(Color32::TRANSPARENT)
                    .inner_margin(egui::Margin::ZERO),
            )
            .hint_text("粘贴 music.163.com 的 Cookie（需包含 MUSIC_U）")
            .text_color(ink())
            .font(FontId::proportional(11.0))
            .desired_width(edit_rect.width());
        ui.put(edit_rect, edit);
        let submit = Rect::from_center_size(
            Pos2::new(rect.center().x, box_rect.bottom() + 42.0),
            Vec2::new(120.0, 32.0),
        );
        if pill(ui, painter, submit, "保存 Cookie", "login-cookie", false).clicked()
            && !s.cookie_input.trim().is_empty()
        {
            s.cookie_submit = true;
            s.login_status = "正在验证 Cookie…".to_string();
        }
        text_c(
            painter,
            Pos2::new(rect.center().x, box_rect.bottom() + 82.0),
            "Cookie 只保存在本机",
            9.5,
            muted(),
        );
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
        return;
    }
    let _ = ui;
    let w = (msg.len() as f32 * 14.0 + 40.0).clamp(120.0, 520.0);
    let rect = Rect::from_center_size(Pos2::new(full.center().x, full.top() + 84.0), Vec2::new(w, 34.0));
    panel(painter, rect, 17, Color32::from_rgba_unmultiplied(14, 17, 22, 242));
    text_c(painter, rect.center(), msg, 11.5, ink());
}
