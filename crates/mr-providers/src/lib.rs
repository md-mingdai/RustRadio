//! NetEase Cloud Music provider.
//!
//! Uses the Rust-native `ncm-api-rs` port of NeteaseCloudMusicApi for request
//! encryption (weapi/eapi/linuxapi), plus a background worker so search and
//! audio downloads never block the UI thread.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use ncm_api_rs::{ApiClient, Query};
use reqwest::header::{REFERER, SET_COOKIE, USER_AGENT};
use serde_json::{json, Value};

pub mod accounts;
pub mod browser;
pub mod kugou;
pub mod qishui;
pub mod qishui_audio;
#[cfg(feature = "qishui-browser")]
pub mod qishui_browser;
pub mod qq;
pub mod song_match;

use kugou::{KugouProvider, KugouTrack};
use qishui::QishuiProvider;
use qq::{QqProvider, QqTrack};

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Netease,
    Qq,
    Kugou,
    Qishui,
}

impl Source {
    pub fn from_tag(tag: &str) -> Option<Self> {
        match tag {
            "NE" => Some(Self::Netease),
            "QQ" => Some(Self::Qq),
            "KG" => Some(Self::Kugou),
            "QS" => Some(Self::Qishui),
            _ => None,
        }
    }

    pub fn tag(self) -> &'static str {
        match self {
            Source::Netease => "NE",
            Source::Qq => "QQ",
            Source::Kugou => "KG",
            Source::Qishui => "QS",
        }
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Track {
    pub id: String,
    pub source: Source,
    pub media_mid: Option<String>,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_secs: u32,
    pub cover_url: Option<String>,
}

/// One playlist owned / collected by the signed-in account.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PlaylistSummary {
    pub id: String,
    pub name: String,
    pub count: u32,
    pub cover_url: Option<String>,
    /// Creator nickname (the original shelf shows it on the card).
    pub creator: String,
}

/// One remembered NetEase login (cookie snapshot + display name).
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct SavedAccount {
    #[serde(default)]
    pub user_id: String,
    #[serde(default)]
    pub nickname: String,
    #[serde(default)]
    pub cookie: String,
}

/// Account entry exposed to the shell for the switcher UI.
#[derive(Clone, Debug, Default)]
pub struct AccountSummary {
    pub user_id: String,
    pub nickname: String,
    pub current: bool,
}

/// Signed-in NetEase account profile (nickname + avatar bytes).
#[derive(Clone, Debug, Default)]
pub struct AccountInfo {
    pub nickname: String,
    pub user_id: String,
    pub vip: bool,
    /// Raw avatar image bytes (jpg/png) when the download succeeded.
    pub avatar: Option<Vec<u8>>,
}

#[derive(Debug)]
pub enum ProviderEvent {
    Search(Vec<Track>),
    /// Signed-in account profile; `None` when not logged in or the request
    /// failed.
    Account(Option<AccountInfo>),
    /// Remembered accounts for the switcher UI.
    Accounts(Vec<AccountSummary>),
    /// Daily recommendations (signed-in `/api/v3/discover/recommend`, guest
    /// fallback `/api/personalized/newsong`).
    Daily(Vec<Track>),
    /// Hot comment for the current track (`/api/v1/resource/comments/R_SO_4_`
    /// + track id): (content, nickname, liked count).
    HotComment(Option<(String, String, u64)>),
    Audio {
        track: Track,
        bytes: Vec<u8>,
        quality: String,
        cover: Option<Vec<u8>>,
        /// The provider only offers a preview clip (original `freeTrialInfo`);
        /// the UI shows the trial banner instead of pretending it is full.
        trial: bool,
    },
    Lyric {
        lrc: String,
        /// Time-aligned translation lines (`tlyric`), when the platform has
        /// one. Baked into a separate plane by the 3D lyric stage.
        translation: Option<String>,
    },
    /// Cover image bytes for a track card (fetched by URL, cached by the UI).
    Cover { url: String, bytes: Option<Vec<u8>> },
    /// Playlists of the signed-in account (my playlists / collected).
    Playlists(Vec<PlaylistSummary>),
    /// Songs of one playlist, plus the playlist id it belongs to.
    PlaylistSongs { id: String, tracks: Vec<Track> },
    QrCode(Vec<u8>),
    QrStatus(String),
    /// Browser probe result for the settings page: (name, version, path),
    /// embedded version, embedded size in MB.
    BrowserProbeResult {
        system: Vec<(String, String, String)>,
        embedded_version: Option<String>,
        embedded_mb: f32,
    },
    /// Embedded Chrome for Testing download progress (0..1).
    BrowserDownloadProgress(f32),
    BrowserDownloadDone {
        ok: bool,
        message: String,
    },
    /// The login browser window opened (`BrowserLogin` was accepted).
    BrowserLoginStarted(Source),
    /// Browser login finished; the worker already persisted the session.
    BrowserLoginDone {
        source: Source,
    },
    BrowserLoginFailed {
        source: Source,
        message: String,
    },
    /// No system/embedded/custom Chromium could be resolved.
    BrowserLoginUnavailable(Source),
    LoginOk,
    /// Audio resolved ahead of time for the next queue entry (Cuefield's
    /// post-switch preload / album gapless): the same payload as `Audio` but
    /// the app keeps it parked instead of switching tracks.
    Prefetched {
        track: Track,
        bytes: Vec<u8>,
        cover: Option<Vec<u8>>,
    },
    /// Status of a provider session, shaped like the original per-provider
    /// status object.
    ProviderStatus(accounts::ProviderLoginStatus),
    /// `/api/song/like` result: `ok` is false when the upstream call failed.
    LikeResult { id: String, ok: bool },
    /// A per-provider cookie was stored (`LoginOk` for that platform).
    ProviderLoginOk(Source),
    Error(String),
}

enum ProviderCmd {
    Search {
        source: Source,
        keywords: String,
        limit: u32,
    },
    Play {
        track: Track,
        quality: String,
    },
    Prefetch {
        track: Track,
        quality: String,
    },
    Lyric {
        track: Track,
    },
    Daily,
    Account,
    Accounts,
    SwitchAccount { user_id: String },
    HotComment { track_id: String },
    Cover { url: String },
    Playlists,
    PlaylistSongs { id: String },
    LoginQr,
    SetCookie(String),
    /// Per-provider cookie import (`ProviderCmd::SetProviderCookie`).
    SetProviderCookie {
        source: Source,
        cookie: String,
    },
    /// Status of one provider session (reads the per-provider cookie file).
    ProviderStatus(Source),
    /// Signs one provider out.
    ProviderLogout(Source),
    /// Toggles one NetEase song's like state on the account.
    Like { id: String, liked: bool },
    /// Settings page: rescan the system browsers + embedded package.
    BrowserProbe,
    /// Settings page: download the embedded Chrome for Testing package.
    BrowserDownload,
    /// Settings page: delete the embedded package.
    BrowserDelete,
    /// Settings page: wipe the login browser profiles.
    BrowserCleanProfile,
    /// Open the platform's official login page in Chromium and capture the
    /// session. `mode` is 0 system / 1 embedded / 2 custom path.
    BrowserLogin {
        source: Source,
        mode: u8,
        custom: String,
        headful: bool,
    },
    BrowserLoginCancel,
    /// Internal: the login thread captured a session (worker persists it).
    BrowserCaptured {
        source: Source,
        cookie: String,
        user_agent: String,
    },
    Logout,
}

/// Reads a cover from the disk cache (startup preload, no network).
pub fn cached_cover(url: &str) -> Option<Vec<u8>> {
    let path = cover_cache_path(url)?;
    std::fs::read(path).ok().filter(|b| !b.is_empty())
}

/// Network command source for the per-platform pacing (`None` = local /
/// browser commands that do not hit the platform HTTP APIs).
fn network_source_of(cmd: &ProviderCmd) -> Option<Source> {
    match cmd {
        ProviderCmd::Search { source, .. } => Some(*source),
        ProviderCmd::Play { track, .. } => Some(track.source),
        ProviderCmd::Prefetch { track, .. } => Some(track.source),
        ProviderCmd::Daily => Some(Source::Netease),
        ProviderCmd::Playlists => Some(Source::Netease),
        ProviderCmd::PlaylistSongs { .. } => Some(Source::Netease),
        ProviderCmd::Lyric { track } => Some(track.source),
        ProviderCmd::HotComment { .. } => Some(Source::Netease),
        ProviderCmd::ProviderStatus(source) => Some(*source),
        ProviderCmd::Account | ProviderCmd::Accounts => Some(Source::Netease),
        _ => None,
    }
}

pub struct ProviderHandle {
    tx: Sender<ProviderCmd>,
    rx: Receiver<ProviderEvent>,
}

impl ProviderHandle {
    pub fn spawn(cookie: Option<String>) -> Self {
        let (tx, cmd_rx) = mpsc::channel::<ProviderCmd>();
        let (ev_tx, rx) = mpsc::channel::<ProviderEvent>();
        // Cloned before the worker moves `tx`: browser-login threads report
        // their capture back through the command channel so all session
        // persistence stays on the worker.
        let cmd_tx = tx.clone();
        std::thread::Builder::new()
            .name("mr-provider-netease".to_string())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_multi_thread()
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt,
                    Err(e) => {
                        let _ = ev_tx.send(ProviderEvent::Error(format!("音频源线程启动失败：{e}")));
                        return;
                    }
                };
                let mut provider = Netease::new(cookie);
                provider.events = Some(ev_tx.clone());
                // Per-provider pacing: the original runs inside Electron's
                // browser context, so its requests carry a full UA/Referer
                // and never burst. The Rust worker serializes network calls
                // per platform with a 280-360 ms gap to keep request shapes
                // inside what the platform risk-control expects.
                let mut last_net: [std::time::Instant; 4] = [
                    std::time::Instant::now(),
                    std::time::Instant::now(),
                    std::time::Instant::now(),
                    std::time::Instant::now(),
                ];
                let mut net_pace = 0u32;
                // Cancel flag shared with the (single) browser-login thread.
                let browser_cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(
                    false,
                ));
                while let Ok(cmd) = cmd_rx.recv() {
                    if let Some(source) = network_source_of(&cmd) {
                        let idx = match source {
                            Source::Netease => 0,
                            Source::Qq => 1,
                            Source::Kugou => 2,
                            Source::Qishui => 3,
                        };
                        let gap = std::time::Duration::from_millis(
                            280 + (net_pace % 3) as u64 * 40,
                        );
                        net_pace = net_pace.wrapping_add(1);
                        let elapsed = last_net[idx].elapsed();
                        if elapsed < gap {
                            std::thread::sleep(gap - elapsed);
                        }
                        last_net[idx] = std::time::Instant::now();
                    }
                    match cmd {
                        ProviderCmd::BrowserLoginCancel => {
                            browser_cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                            continue;
                        }
                        ProviderCmd::BrowserLogin {
                            source,
                            mode,
                            custom,
                            headful,
                        } => {
                            let Some(exe) = browser::resolve_login_browser(mode, &custom) else {
                                let _ =
                                    ev_tx.send(ProviderEvent::BrowserLoginUnavailable(source));
                                continue;
                            };
                            browser_cancel.store(false, std::sync::atomic::Ordering::Relaxed);
                            let cancel = browser_cancel.clone();
                            let ev = ev_tx.clone();
                            let tx = cmd_tx.clone();
                            let profile = browser::profile_dir();
                            std::thread::Builder::new()
                                .name("mr-browser-login".to_string())
                                .spawn(move || {
                                    let Some(profile) = profile else {
                                        let _ = ev.send(ProviderEvent::BrowserLoginFailed {
                                            source,
                                            message: "无法定位配置目录".to_string(),
                                        });
                                        return;
                                    };
                                    let rt = tokio::runtime::Builder::new_current_thread()
                                        .enable_all()
                                        .build();
                                    let Ok(rt) = rt else {
                                        let _ = ev.send(ProviderEvent::BrowserLoginFailed {
                                            source,
                                            message: "浏览器线程启动失败".to_string(),
                                        });
                                        return;
                                    };
                                    rt.block_on(async move {
                                        let _ = ev.send(ProviderEvent::BrowserLoginStarted(source));
                                        #[cfg(feature = "browser-login")]
                                        {
                                            match browser::LoginBrowser::launch(
                                                source, &exe, &profile, None, headful,
                                            )
                                            .await
                                            {
                                                Ok(mut login) => {
                                                    let outcome = login
                                                        .wait_for_login(
                                                            &cancel,
                                                            std::time::Duration::from_secs(300),
                                                            |_| {},
                                                        )
                                                        .await;
                                                    login.close().await;
                                                    match outcome {
                                                        Ok(outcome) => {
                                                            let _ = tx.send(
                                                                ProviderCmd::BrowserCaptured {
                                                                    source,
                                                                    cookie: outcome.cookie,
                                                                    user_agent: outcome.user_agent,
                                                                },
                                                            );
                                                        }
                                                        Err(err) => {
                                                            let _ = ev.send(
                                                                ProviderEvent::BrowserLoginFailed {
                                                                    source,
                                                                    message: format!("{err:#}"),
                                                                },
                                                            );
                                                        }
                                                    }
                                                }
                                                Err(err) => {
                                                    let _ = ev.send(
                                                        ProviderEvent::BrowserLoginFailed {
                                                            source,
                                                            message: format!("{err:#}"),
                                                        },
                                                    );
                                                }
                                            }
                                        }
                                        #[cfg(not(feature = "browser-login"))]
                                        {
                                            let _ = (exe, profile, headful, cancel, tx);
                                            let _ = ev.send(ProviderEvent::BrowserLoginUnavailable(
                                                source,
                                            ));
                                        }
                                    });
                                })
                                .ok();
                            continue;
                        }
                        _ => {}
                    }
                    let result = runtime.block_on(provider.dispatch(cmd));
                    if let Err(e) = result {
                        let _ = ev_tx.send(ProviderEvent::Error(format!("{e:#}")));
                    }
                }
            })
            .ok();
        Self { tx, rx }
    }

    pub fn search(&self, source: Source, keywords: &str, limit: u32) {
        let _ = self.tx.send(ProviderCmd::Search {
            source,
            keywords: keywords.to_string(),
            limit,
        });
    }

    pub fn play(&self, track: Track, quality: &str) {
        let _ = self.tx.send(ProviderCmd::Play {
            track,
            quality: quality.to_string(),
        });
    }

    /// Resolves the audio of the *next* queue entry ahead of time so Cuefield
    /// can plan its transition while the current track still plays (original
    /// `scheduleCuefieldAutoMixPrepare` after the 4.2 s post-switch delay).
    pub fn prefetch(&self, track: Track, quality: &str) {
        let _ = self.tx.send(ProviderCmd::Prefetch {
            track,
            quality: quality.to_string(),
        });
    }

    /// Downloads a cover image for a track card (home rows / search results).
    pub fn cover(&self, url: &str) {
        let _ = self.tx.send(ProviderCmd::Cover {
            url: url.to_string(),
        });
    }

    /// Requests the signed-in account's playlists (shelf cards).
    pub fn playlists(&self) {
        let _ = self.tx.send(ProviderCmd::Playlists);
    }

    /// Requests the songs of one playlist.
    pub fn playlist_songs(&self, id: &str) {
        let _ = self.tx.send(ProviderCmd::PlaylistSongs {
            id: id.to_string(),
        });
    }

    pub fn lyric_track(&self, track: &Track) {
        let _ = self.tx.send(ProviderCmd::Lyric {
            track: track.clone(),
        });
    }

    /// Requests the NetEase daily recommendations (guest fallback when no
    /// cookie is stored).
    pub fn daily(&self) {
        let _ = self.tx.send(ProviderCmd::Daily);
    }

    /// Requests the signed-in account profile (nickname/avatar).
    pub fn account(&self) {
        let _ = self.tx.send(ProviderCmd::Account);
    }

    /// Requests the remembered account list for the switcher.
    pub fn accounts(&self) {
        let _ = self.tx.send(ProviderCmd::Accounts);
    }

    /// Switches the active login to a remembered account.
    pub fn switch_account(&self, user_id: &str) {
        let _ = self.tx.send(ProviderCmd::SwitchAccount {
            user_id: user_id.to_string(),
        });
    }

    /// Requests the hot comment for a track (music.163.com style).
    pub fn hot_comment(&self, track_id: &str) {
        let _ = self.tx.send(ProviderCmd::HotComment {
            track_id: track_id.to_string(),
        });
    }

    pub fn start_login_qr(&self) {
        let _ = self.tx.send(ProviderCmd::LoginQr);
    }

    pub fn set_cookie(&self, cookie: String) {
        let _ = self.tx.send(ProviderCmd::SetCookie(cookie));
    }

    /// Imports a cookie for one platform (`/api/<provider>/login/cookie`).
    pub fn set_provider_cookie(&self, source: Source, cookie: String) {
        let _ = self.tx.send(ProviderCmd::SetProviderCookie { source, cookie });
    }

    /// Rescans the system browsers and the embedded package.
    pub fn browser_probe(&self) {
        let _ = self.tx.send(ProviderCmd::BrowserProbe);
    }

    /// Downloads the embedded Chrome for Testing package.
    pub fn browser_download(&self) {
        let _ = self.tx.send(ProviderCmd::BrowserDownload);
    }

    /// Deletes the embedded browser package.
    pub fn browser_delete(&self) {
        let _ = self.tx.send(ProviderCmd::BrowserDelete);
    }

    /// Wipes the login browser profiles.
    pub fn browser_clean_profile(&self) {
        let _ = self.tx.send(ProviderCmd::BrowserCleanProfile);
    }

    /// Opens the official login page in Chromium (`mode`: 0 system, 1
    /// embedded, 2 custom executable path).
    pub fn browser_login(&self, source: Source, mode: u8, custom: String, headful: bool) {
        let _ = self.tx.send(ProviderCmd::BrowserLogin {
            source,
            mode,
            custom,
            headful,
        });
    }

    /// Cancels the running browser login (closes the window).
    pub fn browser_login_cancel(&self) {
        let _ = self.tx.send(ProviderCmd::BrowserLoginCancel);
    }

    /// Requests one platform's login status.
    pub fn provider_status(&self, source: Source) {
        let _ = self.tx.send(ProviderCmd::ProviderStatus(source));
    }

    /// Signs one platform out (`/api/<provider>/logout`).
    pub fn provider_logout(&self, source: Source) {
        let _ = self.tx.send(ProviderCmd::ProviderLogout(source));
    }

    /// Sets (or clears) the account's like on a NetEase song.
    pub fn like(&self, id: String, liked: bool) {
        let _ = self.tx.send(ProviderCmd::Like { id, liked });
    }

    /// Signs out: clears the in-memory jar, the stored cookie file and the
    /// remembered-account list, then reports `LoginOk` (ui re-reads the
    /// signed-out profile).
    pub fn logout(&self) {
        let _ = self.tx.send(ProviderCmd::Logout);
    }

    pub fn poll(&self) -> Vec<ProviderEvent> {
        let mut out = Vec::new();
        while let Ok(ev) = self.rx.try_recv() {
            out.push(ev);
        }
        out
    }
}

struct Netease {
    client: ApiClient,
    http: reqwest::Client,
    cookie_jar: BTreeMap<String, String>,
    /// Cookie header last written to disk; `absorb_cookies` skips the write
    /// when a server rotation did not change anything we track.
    saved_cookie: String,
    events: Option<Sender<ProviderEvent>>,
    qq: QqProvider,
    kugou: KugouProvider,
    qishui: QishuiProvider,
    /// user id of the last fetched profile (playlist queries need it).
    last_user_id: Option<String>,
}

impl Netease {
    fn new(cookie: Option<String>) -> Self {
        let cookie = cookie.or_else(load_cookie);
        let mut cookie_jar = BTreeMap::new();
        if let Some(c) = &cookie {
            for part in c.split(';') {
                if let Some((k, v)) = part.trim().split_once('=') {
                    cookie_jar.insert(k.trim().to_string(), v.trim().to_string());
                }
            }
        }
        let saved_cookie = cookie_header_of(&cookie_jar);
        let http = reqwest::Client::builder()
            .user_agent(
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
                 (KHTML, like Gecko) Chrome/120.0 Safari/537.36",
            )
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            client: ApiClient::new(cookie),
            http,
            cookie_jar,
            saved_cookie,
            events: None,
            qq: QqProvider::new(),
            kugou: KugouProvider::new(),
            qishui: QishuiProvider::new(),
            last_user_id: None,
        }
    }

    async fn dispatch(&mut self, cmd: ProviderCmd) -> Result<()> {
        let ev = self.events.clone();
        match cmd {
            ProviderCmd::Search {
                source,
                keywords,
                limit,
            } => {
                let tracks = self.search_source(source, &keywords, limit).await?;
                if let Some(ev) = ev {
                    let _ = ev.send(ProviderEvent::Search(tracks));
                }
            }
            ProviderCmd::Play { track, quality } => {
                let (bytes, cover, out_track, granted, trial) =
                    self.resolve_audio(track, &quality).await?;
                if let Some(ev) = ev {
                    let _ = ev.send(ProviderEvent::Audio {
                        track: out_track,
                        bytes,
                        quality: granted,
                        cover,
                        trial,
                    });
                }
            }
            ProviderCmd::Prefetch { track, quality } => {
                // Same resolution as Play, but the result is parked for the
                // app's Cuefield planner instead of being switched to.
                let (bytes, cover, out_track, _granted, _trial) =
                    self.resolve_audio(track, &quality).await?;
                if let Some(ev) = ev {
                    let _ = ev.send(ProviderEvent::Prefetched {
                        track: out_track,
                        bytes,
                        cover,
                    });
                }
            }
            ProviderCmd::Lyric { track } => {
                let (lrc, translation) = match track.source {
                    Source::Netease => self.lyric_pair(&track.id).await?,
                    Source::Qq => self.qq.lyric_pair(&track.id).await?,
                    Source::Kugou => (self.kugou.lyric(&kugou_track_from(&track)).await?, None),
                    Source::Qishui => {
                        let candidates = self
                            .search_netease(&format!("{} {}", track.title, track.artist), 8)
                            .await?;
                        match candidates.into_iter().find(|c| {
                            song_match::reject_reason(
                                &track.title,
                                &track.artist,
                                &c.title,
                                &c.artist,
                                &c.album,
                            )
                            .is_none()
                        }) {
                            Some(best) => self.lyric_pair(&best.id).await?,
                            None => anyhow::bail!("汽水音乐暂无歌词"),
                        }
                    }
                };
                if let Some(ev) = ev {
                    let _ = ev.send(ProviderEvent::Lyric { lrc, translation });
                }
            }
            ProviderCmd::Daily => {
                let tracks = self.daily().await?;
                if let Some(ev) = ev {
                    let _ = ev.send(ProviderEvent::Daily(tracks));
                }
            }
            ProviderCmd::Account => {
                let info = self.account().await.unwrap_or_else(|err| {
                    tracing::debug!(?err, "account profile fetch failed");
                    None
                });
                if let Some(ev) = ev.clone() {
                    let _ = ev.send(ProviderEvent::Account(info));
                }
                if let Some(ev) = ev {
                    let _ = ev.send(ProviderEvent::Accounts(self.account_summaries()));
                }
            }
            ProviderCmd::Accounts => {
                if let Some(ev) = ev {
                    let _ = ev.send(ProviderEvent::Accounts(self.account_summaries()));
                }
            }
            ProviderCmd::SwitchAccount { user_id } => {
                if let Err(err) = self.switch_account(&user_id).await {
                    if let Some(ev) = ev {
                        let _ = ev.send(ProviderEvent::Error(format!("切换账号失败：{err}")));
                    }
                } else {
                    if let Some(ev) = ev.clone() {
                        let _ = ev.send(ProviderEvent::LoginOk);
                    }
                    let info = self.account().await.unwrap_or(None);
                    if let Some(ev) = ev.clone() {
                        let _ = ev.send(ProviderEvent::Account(info));
                    }
                    if let Some(ev) = ev {
                        let _ = ev.send(ProviderEvent::Accounts(self.account_summaries()));
                    }
                }
            }
            ProviderCmd::Playlists => {
                let list = self.user_playlists().await.unwrap_or_default();
                if let Some(ev) = ev {
                    let _ = ev.send(ProviderEvent::Playlists(list));
                }
            }
            ProviderCmd::PlaylistSongs { id } => {
                let tracks = self.playlist_songs(&id).await.unwrap_or_else(|err| {
                    tracing::warn!(?err, %id, "playlist songs fetch failed");
                    Vec::new()
                });
                if let Some(ev) = ev {
                    let _ = ev.send(ProviderEvent::PlaylistSongs { id, tracks });
                }
            }
            ProviderCmd::Cover { url } => {
                // Disk cache first: covers must survive restarts without a
                // network round-trip (and offline).
                let bytes = match cover_cache_path(&url) {
                    Some(path) if path.exists() => std::fs::read(&path).ok(),
                    _ => None,
                };
                let bytes = match bytes {
                    Some(b) if !b.is_empty() => Some(b),
                    _ => {
                        let fetched = self
                            .fetch_bytes(&url, "https://music.163.com/")
                            .await
                            .map(|(bytes, _)| bytes)
                            .ok();
                        if let (Some(b), Some(path)) = (&fetched, cover_cache_path(&url)) {
                            if let Some(dir) = path.parent() {
                                let _ = std::fs::create_dir_all(dir);
                            }
                            let _ = std::fs::write(&path, b);
                        }
                        fetched
                    }
                };
                if let Some(ev) = ev {
                    let _ = ev.send(ProviderEvent::Cover { url, bytes });
                }
            }
            ProviderCmd::HotComment { track_id } => {
                let comment = self.hot_comment(&track_id).await.unwrap_or_else(|err| {
                    tracing::debug!(?err, track_id = %track_id, "hot comment fetch failed");
                    None
                });
                if let Some(ev) = ev {
                    let _ = ev.send(ProviderEvent::HotComment(comment));
                }
            }
            ProviderCmd::LoginQr => {
                self.login_qr(ev).await?;
            }
            ProviderCmd::SetCookie(cookie) => {
                self.cookie_jar.clear();
                for part in cookie.split(';') {
                    if let Some((k, v)) = part.trim().split_once('=') {
                        self.cookie_jar.insert(k.trim().to_string(), v.trim().to_string());
                    }
                }
                if !self.cookie_jar.contains_key("MUSIC_U") {
                    if let Some(ev) = ev {
                        let _ = ev.send(ProviderEvent::Error(
                            "Cookie 缺少 MUSIC_U，请从 music.163.com 登录后复制完整 Cookie"
                                .to_string(),
                        ));
                    }
                    return Ok(());
                }
                let header = self.cookie_header();
                self.client.set_cookie(header.clone());
                save_cookie(&header);
                self.saved_cookie = header;
                if let Some(ev) = ev {
                    let _ = ev.send(ProviderEvent::LoginOk);
                }
            }
            ProviderCmd::SetProviderCookie { source, cookie } => {
                let header = cookie.trim().to_string();
                if !accounts::cookie_logged_in(source, &header) {
                    if let Some(ev) = ev {
                        let _ = ev.send(ProviderEvent::Error(match source {
                            Source::Netease => "Cookie 缺少 MUSIC_U，请从 music.163.com 登录后复制完整 Cookie".to_string(),
                            Source::Qq => "QQ Cookie 缺少 uin 或 qm_keyst，请从 y.qq.com 登录后复制完整 Cookie".to_string(),
                            Source::Kugou => "酷狗 Cookie 缺少 userid/token，请从 kugou.com 登录后复制完整 Cookie".to_string(),
                            Source::Qishui => "汽水 Cookie 缺少 sessionid，请从 qishui.com 登录后复制完整 Cookie".to_string(),
                        }));
                    }
                    return Ok(());
                }
                accounts::save_provider_cookie(source, &header);
                if source == Source::Qishui {
                    // Mirror the import into the session file the signed
                    // Qishui path reads (`qishui-session.json`); signing still
                    // needs the optional browser bridge, but the cookie and
                    // login state are now shared between both paths.
                    #[cfg(feature = "qishui-browser")]
                    {
                        let session = qishui_browser::QishuiSession {
                            cookies: header.clone(),
                            ms_token: Some(qishui_browser::generate_ms_token()),
                            user_agent: String::new(),
                            captured_at_unix: std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .map(|d| d.as_secs())
                                .unwrap_or(0),
                            device_id: None,
                            install_id: None,
                        };
                        if let Err(err) = qishui_browser::save_session(&session) {
                            tracing::warn!(?err, "qishui session write failed");
                        }
                    }
                }
                if source == Source::Netease {
                    // Keep the native client's jar in step with the file.
                    self.cookie_jar = accounts::parse_cookie(&header);
                    self.client.set_cookie(self.cookie_header());
                    save_cookie(&header);
                    self.saved_cookie = self.cookie_header();
                }
                let status = accounts::provider_status(&self.http, source).await;
                if let Some(ev) = ev {
                    let _ = ev.send(ProviderEvent::ProviderLoginOk(source));
                    let _ = ev.send(ProviderEvent::ProviderStatus(status));
                }
            }
            ProviderCmd::ProviderStatus(source) => {
                let status = accounts::provider_status(&self.http, source).await;
                if let Some(ev) = ev {
                    let _ = ev.send(ProviderEvent::ProviderStatus(status));
                }
            }
            ProviderCmd::BrowserProbe => {
                let probe = browser::probe();
                let (system, embedded_version, embedded_mb) = probe.packed();
                if let Some(ev) = ev {
                    let _ = ev.send(ProviderEvent::BrowserProbeResult {
                        system,
                        embedded_version,
                        embedded_mb,
                    });
                }
            }
            ProviderCmd::BrowserDownload => {
                if let Some(ev) = ev.clone() {
                std::thread::Builder::new()
                    .name("mr-browser-download".to_string())
                    .spawn(move || {
                        let cancel = std::sync::atomic::AtomicBool::new(false);
                        let mut last = -1.0f32;
                        let result = browser::download_embedded(
                            &mut |p| {
                                if p - last > 0.02 || p >= 1.0 {
                                    last = p;
                                    let _ = ev.send(ProviderEvent::BrowserDownloadProgress(p));
                                }
                            },
                            &cancel,
                        );
                        let (ok, message) = match result {
                            Ok(emb) => (
                                true,
                                format!("内嵌 Chromium {} 已就绪", emb.version),
                            ),
                            Err(err) => (false, format!("下载失败：{err:#}")),
                        };
                        let _ = ev.send(ProviderEvent::BrowserDownloadDone { ok, message });
                    })
                    .ok();
                }
            }
            ProviderCmd::BrowserDelete => {
                let _ = browser::delete_embedded();
                let probe = browser::probe();
                let (system, embedded_version, embedded_mb) = probe.packed();
                if let Some(ev) = ev {
                    let _ = ev.send(ProviderEvent::BrowserProbeResult {
                        system,
                        embedded_version,
                        embedded_mb,
                    });
                }
            }
            ProviderCmd::BrowserCleanProfile => {
                let _ = browser::clean_profile();
            }
            // Handled on the worker loop (they spawn / cancel the login
            // thread) before the command reaches `dispatch`.
            ProviderCmd::BrowserLogin { .. } | ProviderCmd::BrowserLoginCancel => {}
            ProviderCmd::BrowserCaptured {
                source,
                cookie,
                user_agent,
            } => {
                if !accounts::cookie_logged_in(source, &cookie) {
                    if let Some(ev) = ev.as_ref() {
                        let _ = ev.send(ProviderEvent::BrowserLoginFailed {
                            source,
                            message: "登录窗口已关闭，但未捕获到有效 Cookie".to_string(),
                        });
                    }
                    return Ok(());
                }
                accounts::save_provider_cookie(source, &cookie);
                if source == Source::Qishui {
                    // Mirror into the signed-Qishui session file, carrying
                    // the real browser UA captured alongside the cookies.
                    #[cfg(feature = "qishui-browser")]
                    {
                        let session = qishui_browser::QishuiSession {
                            cookies: cookie.clone(),
                            ms_token: Some(qishui_browser::generate_ms_token()),
                            user_agent,
                            captured_at_unix: std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .map(|d| d.as_secs())
                                .unwrap_or(0),
                            device_id: None,
                            install_id: None,
                        };
                        if let Err(err) = qishui_browser::save_session(&session) {
                            tracing::warn!(?err, "qishui session write failed");
                        }
                    }
                } else {
                    let _ = user_agent;
                }
                if source == Source::Netease {
                    self.cookie_jar = accounts::parse_cookie(&cookie);
                    self.client.set_cookie(self.cookie_header());
                    save_cookie(&self.cookie_header());
                    self.saved_cookie = self.cookie_header();
                }
                let status = accounts::provider_status(&self.http, source).await;
                if let Some(ev) = ev {
                    let _ = ev.send(ProviderEvent::ProviderLoginOk(source));
                    let _ = ev.send(ProviderEvent::ProviderStatus(status));
                    let _ = ev.send(ProviderEvent::BrowserLoginDone { source });
                }
            }
            ProviderCmd::Like { id, liked } => {
                let ok = self.like_song(&id, liked).await;
                if let Some(ev) = ev {
                    let _ = ev.send(ProviderEvent::LikeResult { id, ok });
                }
            }
            ProviderCmd::ProviderLogout(source) => {
                accounts::clear_provider_cookie(source);
                if source == Source::Netease {
                    self.cookie_jar.clear();
                    self.client.set_cookie(String::new());
                    self.saved_cookie.clear();
                    self.last_user_id = None;
                }
                let status = accounts::provider_status(&self.http, source).await;
                if let Some(ev) = ev {
                    let _ = ev.send(ProviderEvent::ProviderStatus(status));
                }
            }
            ProviderCmd::Logout => {
                self.cookie_jar.clear();
                self.client.set_cookie(String::new());
                self.saved_cookie.clear();
                if let Some(path) = config_dir().map(|d| d.join("netease-cookie.txt")) {
                    let _ = std::fs::remove_file(path);
                }
                if let Some(path) = config_dir().map(|d| d.join("netease-accounts.json")) {
                    let _ = std::fs::remove_file(path);
                }
                self.last_user_id = None;
                if let Some(ev) = ev {
                    let _ = ev.send(ProviderEvent::Accounts(Vec::new()));
                    let _ = ev.send(ProviderEvent::Account(None));
                }
            }
        }
        Ok(())
    }

    /// Resolves a track to (audio bytes, cover bytes, the track that actually
    /// plays, the quality level the provider granted). Shared by `Play` and
    /// `Prefetch`; Qishui prefers the signed browser session and otherwise
    /// matches the song on NetEase, mirroring the original cross-source
    /// fallback.
    async fn resolve_audio(
        &mut self,
        track: Track,
        quality: &str,
    ) -> Result<(Vec<u8>, Option<Vec<u8>>, Track, String, bool)> {
        #[cfg(feature = "qishui-browser")]
        if track.source == Source::Qishui {
            if let Some((bytes, cover)) = self.try_qishui_signed_play(&track).await {
                return Ok((bytes, cover, track, "standard".to_string(), false));
            }
        }
        let (url, referer, out_track, granted, trial) = match track.source {
            Source::Netease => {
                let (url, level, trial) = self.song_url(&track.id, quality).await?;
                (url, "https://music.163.com/", track.clone(), level, trial)
            }
            Source::Qq => {
                let qt = qq_track_from(&track);
                (
                    self.qq.song_url(&qt).await?,
                    "https://y.qq.com/",
                    track.clone(),
                    quality.to_string(),
                    false,
                )
            }
            Source::Kugou => {
                let kt = kugou_track_from(&track);
                (
                    self.kugou.song_url(&kt).await?,
                    "https://www.kugou.com/",
                    track.clone(),
                    quality.to_string(),
                    false,
                )
            }
            Source::Qishui => {
                // The public catalogue has no stream; match the same
                // title/artist on NetEase (original auto fallback) using the
                // same strict matcher the source switch uses, so a cover never
                // gets substituted for the real song.
                let query = format!("{} {}", track.title, track.artist);
                let candidates = self.search_netease(&query, 8).await?;
                let best = candidates
                    .into_iter()
                    .find(|c| {
                        song_match::reject_reason(
                            &track.title,
                            &track.artist,
                            &c.title,
                            &c.artist,
                            &c.album,
                        )
                        .is_none()
                    })
                    .ok_or_else(|| anyhow!("汽水音乐播放需登录，且未找到可替换的其他音源"))?;
                let (url, level, trial) = self.song_url(&best.id, quality).await?;
                (url, "https://music.163.com/", best, level, trial)
            }
        };
        tracing::info!(url = %url, source = ?out_track.source, quality = %granted, trial, "resolved stream");
        let bytes = self.download_with(&url, referer).await?;
        let cover = if let Some(cover_url) = &out_track.cover_url {
            self.fetch_bytes(cover_url, referer)
                .await
                .map(|(bytes, _)| bytes)
                .ok()
        } else {
            None
        };
        Ok((bytes, cover, out_track, granted, trial))
    }

    /// Qishui signed-session playback: resolve the Luna PC stream from the
    /// persisted session, fetch and decrypt it. `None` on any error so the
    /// caller keeps the existing NetEase cross-source fallback.
    #[cfg(feature = "qishui-browser")]
    async fn try_qishui_signed_play(&self, track: &Track) -> Option<(Vec<u8>, Option<Vec<u8>>)> {
        let session = qishui_browser::load_session()?;
        let stream = match self.qishui.session_song_url(&track.id, &session).await {
            Ok(stream) => stream,
            Err(err) => {
                tracing::warn!(
                    ?err,
                    "qishui signed song_url failed; using cross-source fallback"
                );
                return None;
            }
        };
        tracing::info!(
            quality = %stream.quality,
            level = stream.level(),
            trial = stream.trial,
            "qishui signed stream resolved"
        );
        let decrypted = match self
            .qishui
            .download_decrypted(&stream.url_with_auth())
            .await
        {
            Ok(audio) => audio,
            Err(err) => {
                tracing::warn!(
                    ?err,
                    "qishui encrypted audio fetch/decrypt failed; using cross-source fallback"
                );
                return None;
            }
        };
        tracing::info!(
            extension = %decrypted.extension,
            bytes = decrypted.buffer.len(),
            samples = decrypted.sample_count,
            "qishui signed stream decrypted"
        );
        let cover = match &track.cover_url {
            Some(url) => self
                .fetch_bytes(url, "https://www.qishui.com/")
                .await
                .map(|(bytes, _)| bytes)
                .ok(),
            None => None,
        };
        Some((decrypted.buffer, cover))
    }

    fn cookie_header(&self) -> String {
        cookie_header_of(&self.cookie_jar)
    }

    /// Plain (unencrypted) music.163.com JSON GET with the session cookie.
    /// The weapi signer intermittently trips risk control on the account
    /// routes (`code: -460`) while these public JSON endpoints answer fine,
    /// so the shelf prefers this and keeps weapi as the fallback.
    async fn get_json_plain(&mut self, url: &str) -> Result<Value> {
        let mut req = self
            .http
            .get(url)
            .header(REFERER, "https://music.163.com/")
            .header(
                USER_AGENT,
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0 Safari/537.36",
            );
        let cookie = self.cookie_header();
        if !cookie.is_empty() {
            req = req.header("Cookie", cookie);
        }
        let resp = req.send().await.context("netease plain GET")?;
        for sc in resp.headers().get_all(SET_COOKIE) {
            if let Ok(raw) = sc.to_str() {
                if let Some(first) = raw.split(';').next() {
                    if let Some((k, v)) = first.split_once('=') {
                        let k = k.trim();
                        if !k.is_empty() {
                            self.cookie_jar.insert(k.to_string(), v.trim().to_string());
                        }
                    }
                }
            }
        }
        let v: Value = resp.json().await.context("netease plain GET json")?;
        Ok(v)
    }

    async fn login_qr(&mut self, ev: Option<Sender<ProviderEvent>>) -> Result<()> {
        let send = |event: ProviderEvent| {
            if let Some(tx) = &ev {
                let _ = tx.send(event);
            }
        };
        let csrf = self.ensure_csrf();
        let mut key: Option<String> = None;
        let mut key_host = "music.163.com".to_string();
        let mut key_type = 3i64;
        let candidates: [(&str, i64); 3] = [
            ("interface.music.163.com", 3),
            ("music.163.com", 1),
            ("music.163.com", 3),
        ];
        let mut last_error = String::new();
        for (host, ty) in candidates {
            let ts = now_ms().to_string();
            let body = json!({ "type": ty, "csrf_token": csrf });
            match self
                .weapi_post_host(
                    host,
                    "/api/login/qrcode/unikey",
                    body,
                    &[("timestamp", ts)],
                )
                .await
            {
                Ok(v) => {
                    if let Some(k) = v
                        .pointer("/data/unikey")
                        .or_else(|| v.get("unikey"))
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    {
                        key = Some(k.to_string());
                        key_host = host.to_string();
                        key_type = ty;
                        break;
                    }
                    last_error = compact(&v);
                }
                Err(e) => last_error = format!("{e}"),
            }
        }
        if key.is_none() {
            let body = json!({
                "type": 3,
                "csrf_token": csrf,
            });
            match self.eapi_post("/api/login/qrcode/unikey", body).await {
                Ok(v) => {
                    if let Some(k) = v
                        .pointer("/data/unikey")
                        .or_else(|| v.get("unikey"))
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    {
                        key = Some(k.to_string());
                        key_host = "eapi".to_string();
                        key_type = 3;
                    } else {
                        last_error = compact(&v);
                    }
                }
                Err(e) => last_error = format!("{e}"),
            }
        }
        let key = key.ok_or_else(|| {
            let msg = format!("二维码 key 获取失败：{last_error}");
            send(ProviderEvent::QrStatus(msg.clone()));
            anyhow!(msg)
        })?;
        let qr_url = format!("https://music.163.com/login?codekey={key}");
        match render_qr_png(&qr_url) {
            Ok(png) => send(ProviderEvent::QrCode(png)),
            Err(e) => send(ProviderEvent::QrStatus(format!("二维码生成失败：{e}"))),
        }
        send(ProviderEvent::QrStatus(
            "请使用网易云音乐 App 扫码".to_string(),
        ));
        for _ in 0..60 {
            tokio::time::sleep(Duration::from_secs(2)).await;
            let ts3 = now_ms().to_string();
            let check = match if key_host == "eapi" {
                self.eapi_post(
                    "/api/login/qrcode/client/login",
                    json!({ "key": key, "type": key_type, "csrf_token": csrf }),
                )
                .await
            } else {
                self.weapi_post_host(
                    &key_host,
                    "/api/login/qrcode/client/login",
                    json!({ "key": key, "type": key_type, "csrf_token": csrf }),
                    &[("timestamp", ts3)],
                )
                .await
            }
            {
                Ok(v) => v,
                Err(e) => {
                    send(ProviderEvent::QrStatus(format!("轮询失败：{e}")));
                    continue;
                }
            };
            let code = check.get("code").and_then(Value::as_i64).unwrap_or(0);
            match code {
                800 => {
                    send(ProviderEvent::QrStatus("二维码已过期，请刷新".to_string()));
                    return Ok(());
                }
                801 => {}
                802 => send(ProviderEvent::QrStatus(
                    "已扫码，请在手机上确认".to_string(),
                )),
                803 => {
                    let header = self.cookie_header();
                    save_cookie(&header);
                    self.saved_cookie = header;
                    send(ProviderEvent::LoginOk);
                    return Ok(());
                }
                _ => {}
            }
        }
        send(ProviderEvent::QrStatus("登录超时，请重试".to_string()));
        Ok(())
    }

    fn absorb_cookies(&mut self, response: &ncm_api_rs::ApiResponse) {
        if response.cookie.is_empty() {
            return;
        }
        for raw in &response.cookie {
            if let Some(first) = raw.split(';').next() {
                if let Some((k, v)) = first.split_once('=') {
                    let k = k.trim();
                    if !k.is_empty() {
                        self.cookie_jar.insert(k.to_string(), v.trim().to_string());
                    }
                }
            }
        }
        let header = self.cookie_header();
        if !header.is_empty() {
            self.client.set_cookie(header.clone());
        }
        // NetEase rotates `MUSIC_U`/`MUSIC_A`/`__csrf` on some responses; keep
        // the persisted login Cookie in sync so a restart resumes the session
        // instead of the stale token. Only signed-in jars are persisted.
        if self.cookie_jar.contains_key("MUSIC_U") && header != self.saved_cookie {
            save_cookie(&header);
            self.saved_cookie = header;
        }
    }

    fn ensure_csrf(&mut self) -> String {
        if let Some(v) = self.cookie_jar.get("__csrf") {
            return v.clone();
        }
        let seed = now_ms() as u64 ^ 0x9e3779b97f4a7c15;
        let token = format!("{seed:016x}{:016x}", seed.rotate_left(17) ^ 0x5deece66d);
        self.cookie_jar.insert("__csrf".to_string(), token.clone());
        token
    }

    async fn eapi_post(&mut self, path: &str, body: Value) -> Result<Value> {
        let ts = now_ms().to_string();
        let device = format!("{:016x}", now_ms() ^ 0x1234_5678);
        let request_id = format!("{}_{}", ts, device);
        let mut body = body;
        if let Value::Object(map) = &mut body {
            map.insert(
                "header".to_string(),
                json!({
                    "osver": "10",
                    "deviceId": device,
                    "requestId": request_id,
                    "appver": "8.9.70",
                    "os": "pc",
                }),
            );
        }
        let form = ncm_api_rs::crypto::eapi(path, &body);
        let suffix = path.strip_prefix("/api").unwrap_or(path);
        let url = format!("https://interface.music.163.com/eapi{suffix}");
        let jar = self.cookie_header();
        let extra = format!(
            "os=pc; appver=8.9.70; osver=10; deviceId={device}; requestId={request_id};"
        );
        let cookie = if jar.is_empty() {
            extra
        } else {
            format!("{jar}; {extra}")
        };
        let resp = self
            .http
            .post(url)
            .form(&form)
            .header(REFERER, "https://music.163.com/")
            .header(
                USER_AGENT,
                "NeteaseMusic/8.9.70.240126152534(8009070);Dalvik/2.1.0",
            )
            .header("Cookie", cookie)
            .send()
            .await
            .context("netease eapi request")?;
        let status = resp.status();
        for sc in resp.headers().get_all(SET_COOKIE) {
            if let Ok(raw) = sc.to_str() {
                if let Some(first) = raw.split(';').next() {
                    if let Some((k, v)) = first.split_once('=') {
                        if !k.trim().is_empty() {
                            self.cookie_jar
                                .insert(k.trim().to_string(), v.trim().to_string());
                        }
                    }
                }
            }
        }
        let header = self.cookie_header();
        if !header.is_empty() {
            self.client.set_cookie(header);
        }
        let bytes = resp.bytes().await.context("netease eapi body")?;
        if !status.is_success() {
            return Err(anyhow!("网易云 eapi HTTP {status}"));
        }
        if let Ok(v) = serde_json::from_slice(&bytes) {
            return Ok(v);
        }
        let text = String::from_utf8_lossy(&bytes);
        if let Some(v) = ncm_api_rs::crypto::eapi_res_decrypt(text.trim()) {
            return Ok(v);
        }
        Err(anyhow!("网易云 eapi 返回无法解析：{}", compact(&Value::String(text.to_string()))))
    }

    async fn weapi_post(
        &mut self,
        path: &str,
        body: Value,
        query: &[(&str, String)],
    ) -> Result<Value> {
        self.weapi_post_host("music.163.com", path, body, query).await
    }

    async fn weapi_post_host(
        &mut self,
        host: &str,
        path: &str,
        body: Value,
        query: &[(&str, String)],
    ) -> Result<Value> {
        let form = ncm_api_rs::crypto::weapi(&body);
        let url = format!("https://{host}{path}");
        let mut req = self
            .http
            .post(url)
            .query(query)
            .form(&form)
            .header(REFERER, "https://music.163.com/")
            .header(USER_AGENT, "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0 Safari/537.36");
        let cookie = self.cookie_header();
        if !cookie.is_empty() {
            req = req.header("Cookie", cookie);
        }
        let resp = req.send().await.context("netease weapi request")?;
        let status = resp.status();
        for sc in resp.headers().get_all(SET_COOKIE) {
            if let Ok(raw) = sc.to_str() {
                if let Some(first) = raw.split(';').next() {
                    if let Some((k, v)) = first.split_once('=') {
                        if !k.trim().is_empty() {
                            self.cookie_jar.insert(k.trim().to_string(), v.trim().to_string());
                        }
                    }
                }
            }
        }
        let header = self.cookie_header();
        if !header.is_empty() {
            self.client.set_cookie(header);
        }
        let bytes = resp.bytes().await.context("netease weapi body")?;
        if !status.is_success() {
            return Err(anyhow!("网易云 HTTP {status}"));
        }
        serde_json::from_slice(&bytes)
            .with_context(|| format!("网易云返回非 JSON：{}", String::from_utf8_lossy(&bytes)))
    }

    async fn search_source(
        &mut self,
        source: Source,
        keywords: &str,
        limit: u32,
    ) -> Result<Vec<Track>> {
        match source {
            Source::Netease => self.search_netease(keywords, limit).await,
            Source::Qq => Ok(self
                .qq
                .search(keywords, limit)
                .await?
                .into_iter()
                .map(|t| Track {
                    id: t.mid.clone(),
                    source: Source::Qq,
                    media_mid: Some(t.media_mid),
                    title: t.title,
                    artist: t.artist,
                    album: t.album,
                    duration_secs: t.duration_secs,
                    cover_url: t.cover_url,
                })
                .collect()),
            Source::Kugou => Ok(self
                .kugou
                .search(keywords, limit)
                .await?
                .into_iter()
                .map(|t| Track {
                    id: t.hash,
                    source: Source::Kugou,
                    media_mid: None,
                    title: t.title,
                    artist: t.artist,
                    album: t.album,
                    duration_secs: t.duration_secs,
                    cover_url: t.cover_url,
                })
                .collect()),
            Source::Qishui => Ok(self
                .qishui
                .search(keywords, limit)
                .await?
                .into_iter()
                .map(|t| Track {
                    id: t.id,
                    source: Source::Qishui,
                    media_mid: None,
                    title: t.title,
                    artist: t.artist,
                    album: t.album,
                    duration_secs: t.duration_secs,
                    cover_url: t.cover_url,
                })
                .collect()),
        }
    }

    async fn search_netease(&mut self, keywords: &str, limit: u32) -> Result<Vec<Track>> {
        tracing::info!(keywords, limit, "netease search request");
        let query = Query::new()
            .param("keywords", keywords)
            .param("type", "1")
            .param("limit", &limit.to_string())
            .param("offset", "0");
        let resp = self
            .client
            .cloudsearch(&query)
            .await
            .context("NetEase cloudsearch")?;
        self.absorb_cookies(&resp);
        let songs = resp
            .body
            .pointer("/result/songs")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        Ok(songs.iter().filter_map(parse_track).collect())
    }

    /// Daily recommendations (the original's `recommend_songs` +
    /// `recommend_resource` pair): `/api/v3/discover/recommend` when signed
    /// in, guest fallback `/api/personalized/newsong`.
    async fn daily(&mut self) -> Result<Vec<Track>> {
        tracing::info!("netease daily recommendations request");
        let csrf = self.ensure_csrf();
        let v = self
            .weapi_post("/api/v3/discover/recommend", json!({ "csrf_token": csrf }), &[])
            .await?;
        let songs = v
            .pointer("/data/dailySongs")
            .or_else(|| v.pointer("/recommend"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let tracks: Vec<Track> = songs.iter().filter_map(parse_track).collect();
        if !tracks.is_empty() {
            return Ok(tracks);
        }
        // Guests have no daily mix; the personalized new-song feed is the
        // original's public substitute.
        let v2 = self
            .weapi_post(
                "/api/personalized/newsong",
                json!({ "type": "recommend" }),
                &[],
            )
            .await?;
        let list = v2
            .get("result")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        Ok(list
            .iter()
            .filter_map(|item| parse_track(item.get("song").unwrap_or(item)))
            .collect())
    }

    /// Playlists of the signed-in account (`/api/user/playlist`). Guests get
    /// the public personalized playlist feed so the shelf is never empty.
    async fn user_playlists(&mut self) -> Result<Vec<PlaylistSummary>> {
        let csrf = self.ensure_csrf();
        let mut uid = self.last_user_id.clone().unwrap_or_default();
        // The signed-in uid lives in the profile; fetch it first so the panel
        // lists the user's own playlists instead of the recommendation block.
        if uid.is_empty() && self.cookie_jar.contains_key("MUSIC_U") {
            if let Ok(Some(info)) = self.account().await {
                uid = info.user_id;
            }
        }
        let mut out: Vec<PlaylistSummary> = Vec::new();
        let mut push_list = |out: &mut Vec<PlaylistSummary>, list: &[Value]| {
            for pl in list {
                let id = pl["id"]
                    .as_u64()
                    .map(|n| n.to_string())
                    .or_else(|| pl["id"].as_str().map(str::to_string))
                    .unwrap_or_default();
                if id.is_empty() {
                    continue;
                }
                out.push(PlaylistSummary {
                    id,
                    name: pl["name"].as_str().unwrap_or("歌单").to_string(),
                    count: pl["trackCount"].as_u64().unwrap_or(0) as u32,
                    cover_url: pl["coverImgUrl"].as_str().map(str::to_string),
                    creator: pl
                        .pointer("/creator/nickname")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                });
            }
        };
        if !uid.is_empty() {
            // 1) Plain JSON route (no signing, works with the session cookie).
            let url = format!(
                "https://music.163.com/api/user/playlist?uid={uid}&limit=100&offset=0"
            );
            if let Ok(v) = self.get_json_plain(&url).await {
                if let Some(list) = v.get("playlist").and_then(Value::as_array) {
                    push_list(&mut out, list);
                }
            }
            // 2) weapi fallback.
            if out.is_empty() {
                if let Ok(v) = self
                    .weapi_post(
                        "/api/user/playlist",
                        json!({
                            "uid": uid,
                            "limit": 100,
                            "offset": 0,
                            "includeVideo": true,
                            "withCurrentUser": true,
                            "csrf_token": csrf
                        }),
                        &[],
                    )
                    .await
                {
                    if let Some(list) = v.pointer("/playlist").and_then(Value::as_array) {
                        push_list(&mut out, list);
                    }
                }
            }
        }
        // The recommendation block is a *guest* shelf; a signed-in account
        // must never be shown it as "我的歌单".
        if out.is_empty() && !self.cookie_jar.contains_key("MUSIC_U") {
            // Public fallback (original guest shelf shows recommendation lists).
            let v = self
                .weapi_post(
                    "/api/personalized/playlist",
                    json!({ "limit": 12, "csrf_token": csrf }),
                    &[],
                )
                .await?;
            for pl in v
                .get("result")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
            {
                let id = pl["id"].as_u64().map(|n| n.to_string()).unwrap_or_default();
                if id.is_empty() {
                    continue;
                }
                out.push(PlaylistSummary {
                    id,
                    name: pl["name"].as_str().unwrap_or("歌单").to_string(),
                    count: pl["trackCount"].as_u64().unwrap_or(0) as u32,
                    cover_url: pl["picUrl"]
                        .as_str()
                        .or_else(|| pl["coverImgUrl"].as_str())
                        .map(str::to_string),
                    creator: pl
                        .pointer("/creator/nickname")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                });
            }
        }
        Ok(out)
    }

    /// Songs of one playlist (`/api/v6/playlist/detail`).
    async fn playlist_songs(&mut self, id: &str) -> Result<Vec<Track>> {
        let csrf = self.ensure_csrf();
        // The plain JSON route answers without the weapi signature and is the
        // one the reference server ends up on; weapi below is the fallback.
        let url = format!("https://music.163.com/api/v6/playlist/detail?id={id}&n=1000");
        if let Ok(v) = self.get_json_plain(&url).await {
            let songs = v
                .pointer("/playlist/tracks")
                .or_else(|| v.pointer("/playlist/songs"))
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let tracks: Vec<Track> = songs.iter().filter_map(parse_track).collect();
            if !tracks.is_empty() {
                return Ok(tracks);
            }
        }
        // `/api/v6/playlist/detail` caps at `n` tracks; the v3 alias is a
        // fallback for lists the v6 route refuses while signed out.
        let mut last_err = None;
        for (path, payload) in [
            (
                "/api/v6/playlist/detail",
                json!({ "id": id, "n": 1000, "s": 8, "csrf_token": csrf.clone() }),
            ),
            (
                "/api/v3/playlist/detail",
                json!({ "id": id, "n": 1000, "s": 8 }),
            ),
        ] {
            match self.weapi_post(path, payload, &[]).await {
                Ok(v) => {
                    let songs = v
                        .pointer("/playlist/tracks")
                        .or_else(|| v.pointer("/playlist/songs"))
                        .and_then(Value::as_array)
                        .cloned()
                        .unwrap_or_default();
                    let tracks: Vec<Track> = songs.iter().filter_map(parse_track).collect();
                    if !tracks.is_empty() {
                        return Ok(tracks);
                    }
                    last_err = Some(anyhow!("{path} 返回空歌曲列表"));
                }
                Err(err) => last_err = Some(err),
            }
        }
        Err(last_err.unwrap_or_else(|| anyhow!("歌单歌曲获取失败")))
    }

    /// `/api/song/like` via weapi: true when the upstream code is 200.
    async fn like_song(&mut self, id: &str, liked: bool) -> bool {
        let csrf = self.ensure_csrf();
        let ok = self
            .weapi_post(
                "/api/song/like",
                json!({ "id": id, "like": liked, "csrf_token": csrf }),
                &[],
            )
            .await
            .map(|v| v.get("code").and_then(Value::as_i64) == Some(200))
            .unwrap_or(false);
        tracing::info!(%id, liked, ok, "netease like");
        ok
    }

    /// Signed-in account profile: `/api/nickname/get` first, then the
    /// `/api/w/nuser/account/get` fallback. Downloads the avatar so the shell
    /// can show it without a second network path.
    async fn account(&mut self) -> Result<Option<AccountInfo>> {
        let csrf = self.ensure_csrf();
        let mut profile: Option<Value> = None;
        if let Ok(v) = self
            .weapi_post(
                "/api/nickname/get",
                json!({ "csrf_token": csrf.clone() }),
                &[],
            )
            .await
        {
            if let Some(p) = v.get("profile").filter(|p| !p.is_null()) {
                profile = Some(p.clone());
            }
        }
        if profile.is_none() {
            let v = self
                .weapi_post(
                    "/api/w/nuser/account/get",
                    json!({ "csrf_token": csrf }),
                    &[],
                )
                .await?;
            profile = v.get("profile").filter(|p| !p.is_null()).cloned();
        }
        let Some(profile) = profile else {
            return Ok(None);
        };
        let nickname = profile
            .get("nickname")
            .and_then(Value::as_str)
            .unwrap_or("网易云用户")
            .to_string();
        let user_id = profile
            .get("userId")
            .map(|v| match v {
                Value::Number(n) => n.to_string(),
                Value::String(s) => s.clone(),
                _ => String::new(),
            })
            .unwrap_or_default();
        let vip = profile
            .get("vipType")
            .and_then(Value::as_u64)
            .map(|v| v > 0)
            .unwrap_or(false);
        let avatar_url = profile
            .get("avatarUrl")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string());
        let avatar = match avatar_url {
            Some(url) => self.download_avatar(&url).await.ok(),
            None => None,
        };
        tracing::info!(nickname = %nickname, vip, has_avatar = avatar.is_some(), "netease account profile");
        if !user_id.is_empty() {
            self.last_user_id = Some(user_id.clone());
        }
        if !user_id.is_empty() && self.cookie_jar.contains_key("MUSIC_U") {
            self.remember_current_account(&user_id, &nickname);
        }
        Ok(Some(AccountInfo {
            nickname,
            user_id,
            vip,
            avatar,
        }))
    }

    /// Upserts the current cookie snapshot into the remembered-account list.
    fn remember_current_account(&mut self, user_id: &str, nickname: &str) {
        let header = self.cookie_header();
        let mut list = load_accounts();
        match list.iter_mut().find(|a| a.user_id == user_id) {
            Some(entry) => {
                entry.nickname = nickname.to_string();
                entry.cookie = header;
            }
            None => list.push(SavedAccount {
                user_id: user_id.to_string(),
                nickname: nickname.to_string(),
                cookie: header,
            }),
        }
        store_accounts(&list);
    }

    fn account_summaries(&self) -> Vec<AccountSummary> {
        let current_u = cookie_value_of(&self.cookie_header(), "MUSIC_U");
        load_accounts()
            .into_iter()
            .map(|a| AccountSummary {
                current: match (&current_u, cookie_value_of(&a.cookie, "MUSIC_U")) {
                    (Some(cur), Some(saved)) => *cur == saved,
                    _ => false,
                },
                user_id: a.user_id,
                nickname: a.nickname,
            })
            .collect()
    }

    /// Replaces the active login with a remembered account's cookie.
    async fn switch_account(&mut self, user_id: &str) -> Result<()> {
        let list = load_accounts();
        let entry = list
            .iter()
            .find(|a| a.user_id == user_id)
            .ok_or_else(|| anyhow!("账号不在已保存列表中"))?;
        self.cookie_jar.clear();
        for part in entry.cookie.split(';') {
            if let Some((k, v)) = part.trim().split_once('=') {
                self.cookie_jar.insert(k.trim().to_string(), v.trim().to_string());
            }
        }
        let header = self.cookie_header();
        self.client.set_cookie(header.clone());
        save_cookie(&header);
        self.saved_cookie = header;
        tracing::info!(user_id, nickname = %entry.nickname, "switched netease account");
        Ok(())
    }

    /// Small avatar download (music.163.com referer, size-capped).
    async fn download_avatar(&self, url: &str) -> Result<Vec<u8>> {
        let resp = self
            .http
            .get(url)
            .header(REFERER, "https://music.163.com/")
            .header(USER_AGENT, "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0 Safari/537.36")
            .send()
            .await
            .context("avatar request")?
            .error_for_status()
            .context("avatar status")?;
        let bytes = resp.bytes().await.context("avatar body")?;
        if bytes.len() < 128 || bytes.len() > 4 * 1024 * 1024 {
            return Err(anyhow!("avatar size out of range"));
        }
        Ok(bytes.to_vec())
    }

    /// Hot comment for a NetEase song. Returns None when the request or
    /// payload fails (comment walls are best-effort decorations).
    async fn hot_comment(&mut self, track_id: &str) -> Result<Option<(String, String, u64)>> {
        let csrf = self.ensure_csrf();
        let path = format!("/api/v1/resource/comments/R_SO_4_{track_id}");
        let body = json!({
            "resourceId": format!("R_SO_4_{track_id}"),
            "limit": 20,
            "offset": 0,
            "beforeTime": 0,
            "csrf_token": csrf,
        });
        let v = self.weapi_post(&path, body, &[]).await?;
        let hot = v
            .pointer("/hotComments")
            .or_else(|| v.pointer("/comments"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        Ok(hot
            .iter()
            .filter_map(|c| {
                let content = c.get("content")?.as_str()?.trim().to_string();
                if content.is_empty() {
                    return None;
                }
                let nickname = c
                    .pointer("/user/nickname")
                    .and_then(Value::as_str)
                    .unwrap_or("网易云听众")
                    .to_string();
                let liked = c.get("likedCount").and_then(Value::as_u64).unwrap_or(0);
                Some((content, nickname, liked))
            })
            .max_by_key(|(_, _, liked)| *liked))
    }

    /// Resolves a NetEase stream: returns (url, level actually granted, trial)
    /// where `trial` mirrors the original's `freeTrialInfo` check — a
    /// non-null `freeTrialInfo` means only a preview clip is available.
    async fn song_url(&mut self, id: &str, quality: &str) -> Result<(String, String, bool)> {
        let mut last_error: Option<anyhow::Error> = None;
        // Original `qualityCandidatesFrom` (server.js:1217-1249): start at the
        // requested level and step *down* the ladder. `jymaster`/`hires` need
        // SVIP, so they are requested first and fall through to lossless.
        const LADDER: [&str; 5] = ["jymaster", "hires", "lossless", "exhigh", "standard"];
        let start = LADDER.iter().position(|l| *l == quality).unwrap_or(1);
        let levels = LADDER[start..].to_vec();
        for level in levels {
            let query = Query::new().param("id", id).param("level", level);
            match self.client.song_url_v1(&query).await {
                Ok(resp) => {
                    self.absorb_cookies(&resp);
                    let trial = resp
                        .body
                        .pointer("/data/0/freeTrialInfo")
                        .map(|v| !v.is_null())
                        .unwrap_or(false);
                    if let Some(url) = resp
                        .body
                        .pointer("/data/0/url")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    {
                        if level != quality {
                            tracing::info!(level, "netease quality fallback");
                        }
                        return Ok((url.to_string(), level.to_string(), trial));
                    }
                }
                Err(e) => last_error = Some(anyhow::Error::new(e)),
            }
        }
        // Legacy endpoint with an explicit bitrate.
        for br in ["320000", "128000"] {
            let query = Query::new().param("id", id).param("br", br);
            match self.client.song_url(&query).await {
                Ok(resp) => {
                    self.absorb_cookies(&resp);
                    let trial = resp
                        .body
                        .pointer("/data/0/freeTrialInfo")
                        .map(|v| !v.is_null())
                        .unwrap_or(false);
                    if let Some(url) = resp
                        .body
                        .pointer("/data/0/url")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    {
                        let level = if br == "320000" { "exhigh" } else { "standard" };
                        return Ok((url.to_string(), level.to_string(), trial));
                    }
                }
                Err(e) => last_error = Some(anyhow::Error::new(e)),
            }
        }
        if let Some(err) = last_error {
            tracing::warn!(?err, "netease song_url exhausted");
        }
        Err(anyhow!("该歌曲暂无可播放音源（可能需要登录或会员）"))
    }

    /// Downloads an audio stream, rejecting HTML/JSON error pages and anything
    /// without an audio magic number (original `probePlaybackAudioUrl`,
    /// server.js:3558-3617). Covers and other binary assets use
    /// [`Self::fetch_bytes`] instead.
    async fn download_with(&self, url: &str, referer: &str) -> Result<Vec<u8>> {
        let (bytes, content_type) = self.fetch_bytes(url, referer).await?;
        if bytes.len() < 1024 {
            return Err(anyhow!("音频响应过小（{} 字节）", bytes.len()));
        }
        let looks_text = ["text/html", "application/json", "application/xml", "text/plain"]
            .iter()
            .any(|m| content_type.contains(m));
        if looks_text || audio_magic(&bytes).is_none() {
            return Err(anyhow!(
                "音频响应不是可播放的音频（{content_type}, {} 字节）",
                bytes.len()
            ));
        }
        Ok(bytes)
    }

    /// Fetches any binary body (covers, images) with the referer; only the
    /// HTTP status is enforced.
    async fn fetch_bytes(&self, url: &str, referer: &str) -> Result<(Vec<u8>, String)> {
        let resp = self
            .http
            .get(url)
            .header("Referer", referer)
            .send()
            .await
            .context("download")?;
        let status = resp.status();
        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        let bytes = resp.bytes().await.context("read body")?;
        if !status.is_success() {
            return Err(anyhow!("下载失败（HTTP {status}）"));
        }
        Ok((bytes.to_vec(), content_type))
    }

    /// Lyric + translated lyric pair (`/api/song/lyric` returns `lrc` and
    /// `tlyric` together; the original `fetchLyrics` keeps both).
    async fn lyric_pair(&mut self, id: &str) -> Result<(String, Option<String>)> {
        let query = Query::new().param("id", id);
        let resp = self
            .client
            .lyric_new(&query)
            .await
            .context("NetEase lyric_new")?;
        self.absorb_cookies(&resp);
        if let Some(lrc) = resp
            .body
            .pointer("/lrc/lyric")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
        {
            let trans = resp
                .body
                .pointer("/tlyric/lyric")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty() && *s != lrc.trim())
                .map(lyric_to_lrc);
            return Ok((lyric_to_lrc(lrc), trans));
        }
        let resp = self
            .client
            .lyric(&query)
            .await
            .context("NetEase lyric")?;
        self.absorb_cookies(&resp);
        let lrc = resp
            .body
            .pointer("/lrc/lyric")
            .and_then(Value::as_str)
            .map(lyric_to_lrc)
            .ok_or_else(|| anyhow!("该歌曲暂无歌词"))?;
        Ok((lrc, None))
    }
}

fn parse_track(v: &Value) -> Option<Track> {
    let id = v["id"]
        .as_i64()
        .map(|x| x.to_string())
        .or_else(|| v["id"].as_str().map(|s| s.to_string()))?;
    let title = v["name"].as_str().unwrap_or("未知歌曲").to_string();
    let artist = v["ar"]
        .as_array()
        .or_else(|| v["artists"].as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|a| a["name"].as_str())
                .collect::<Vec<_>>()
                .join(" / ")
        })
        .unwrap_or_default();
    let album = v["al"]["name"]
        .as_str()
        .or_else(|| v["album"]["name"].as_str())
        .unwrap_or("")
        .to_string();
    let duration_secs = v["dt"]
        .as_u64()
        .or_else(|| v["duration"].as_u64())
        .unwrap_or(0)
        / 1000;
    let cover_url = v["al"]["picUrl"]
        .as_str()
        .or_else(|| v["album"]["picUrl"].as_str())
        .map(|s| s.to_string());
    Some(Track {
        id,
        source: Source::Netease,
        media_mid: None,
        title,
        artist,
        album,
        duration_secs: duration_secs as u32,
        cover_url,
    })
}

fn qq_track_from(track: &Track) -> QqTrack {
    QqTrack {
        mid: track.id.clone(),
        media_mid: track
            .media_mid
            .clone()
            .unwrap_or_else(|| track.id.clone()),
        title: track.title.clone(),
        artist: track.artist.clone(),
        album: track.album.clone(),
        duration_secs: track.duration_secs,
        cover_url: track.cover_url.clone(),
    }
}

fn kugou_track_from(track: &Track) -> KugouTrack {
    KugouTrack {
        hash: track.id.clone(),
        title: track.title.clone(),
        artist: track.artist.clone(),
        album: track.album.clone(),
        duration_secs: track.duration_secs,
        cover_url: track.cover_url.clone(),
    }
}

/// NetEase occasionally returns `[mm:ss.xx]` with `\r\n`; normalize for the
/// local LRC parser.
fn lyric_to_lrc(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

/// Magic-number sniffing, the Rust port of `audioProbeMagic`
/// (server.js:3558-3570). Returns the detected container or `None` when the
/// payload does not look like audio at all (e.g. an HTML error page).
pub(crate) fn audio_magic(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() >= 3 && &bytes[0..3] == b"ID3" {
        return Some("mp3-id3");
    }
    if bytes.len() >= 4 && &bytes[0..4] == b"fLaC" {
        return Some("flac");
    }
    if bytes.len() >= 4 && &bytes[0..4] == b"OggS" {
        return Some("ogg");
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WAVE" {
        return Some("wave");
    }
    if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
        return Some("mp4");
    }
    // A raw MPEG frame sync (0xFFE0) within the first 2 KiB.
    for i in 0..bytes.len().saturating_sub(1).min(2048) {
        if bytes[i] == 0xff && (bytes[i + 1] & 0xe0) == 0xe0 {
            return Some("mpeg-frame");
        }
    }
    None
}


/// Per-user config directory (`%APPDATA%/RustRadio`, macOS Application
/// Support, or `$XDG_CONFIG_HOME/RustRadio`). Shared by the NetEase cookie
/// and the persisted Qishui session.
/// Stable on-disk file name for a cover URL (FNV-1a hash + extension).
pub fn cover_cache_path(url: &str) -> Option<PathBuf> {
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in url.as_bytes() {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    let ext = if url.contains(".png") {
        "png"
    } else if url.contains(".webp") {
        "webp"
    } else {
        "jpg"
    };
    config_dir().map(|dir| {
        dir.join("covers")
            .join(format!("{hash:016x}.{ext}"))
    })
}

pub(crate) fn config_dir() -> Option<PathBuf> {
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
            .or_else(|| std::env::var("HOME").ok().map(|p| PathBuf::from(p).join(".config")))?;
        Some(base.join("RustRadio"))
    }
}

fn cookie_header_of(jar: &BTreeMap<String, String>) -> String {
    jar.iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("; ")
}

fn cookie_path() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("MINERADIO_NETEASE_COOKIE") {
        return Some(PathBuf::from(p));
    }
    config_dir().map(|dir| dir.join("netease-cookie.txt"))
}

fn load_cookie() -> Option<String> {
    let path = cookie_path()?;
    std::fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Value of `name` inside a `k=v; k=v` cookie header.
fn cookie_value_of(header: &str, name: &str) -> Option<String> {
    header.split(';').find_map(|part| {
        let (key, value) = part.trim().split_once('=')?;
        if key.eq_ignore_ascii_case(name) && !value.trim().is_empty() {
            Some(value.trim().to_string())
        } else {
            None
        }
    })
}

fn accounts_path() -> Option<PathBuf> {
    config_dir().map(|dir| dir.join("netease-accounts.json"))
}

fn load_accounts() -> Vec<SavedAccount> {
    let Some(path) = accounts_path() else {
        return Vec::new();
    };
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    serde_json::from_str(&text).unwrap_or_default()
}

fn store_accounts(list: &[SavedAccount]) {
    let Some(path) = accounts_path() else {
        return;
    };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(json) = serde_json::to_vec_pretty(list) {
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, json).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }
}

/// True when a signed-in NetEase cookie (`MUSIC_U`) is stored on disk. The
/// shell uses this at startup to restore the visible login state without
/// waiting for a provider round-trip.
pub fn has_stored_cookie() -> bool {
    accounts::load_provider_cookie(Source::Netease)
        .map(|c| c.contains("MUSIC_U="))
        .unwrap_or(false)
}

/// Which providers have a cookie file that carries a signed-in session
/// (startup restore of the login graph / capsule).
pub fn stored_logins() -> [bool; 4] {
    [
        has_stored_cookie(),
        accounts::load_provider_cookie(Source::Qq)
            .map(|c| accounts::cookie_logged_in(Source::Qq, &c))
            .unwrap_or(false),
        accounts::load_provider_cookie(Source::Kugou)
            .map(|c| accounts::cookie_logged_in(Source::Kugou, &c))
            .unwrap_or(false),
        accounts::load_provider_cookie(Source::Qishui)
            .map(|c| accounts::cookie_logged_in(Source::Qishui, &c))
            .unwrap_or(false),
    ]
}

/// Persists the Cookie header atomically (tmp + rename) so an interrupted
/// write never leaves a truncated file the next launch would fail to parse.
fn save_cookie(header: &str) {
    let Some(path) = cookie_path() else {
        tracing::warn!("no config directory available; netease cookie not persisted");
        return;
    };
    if let Some(parent) = path.parent() {
        if let Err(err) = std::fs::create_dir_all(parent) {
            tracing::warn!(?err, path = %parent.display(), "cookie dir create failed");
            return;
        }
    }
    let tmp = path.with_extension("txt.tmp");
    if let Err(err) = std::fs::write(&tmp, header) {
        tracing::warn!(?err, path = %tmp.display(), "cookie write failed");
        return;
    }
    match std::fs::rename(&tmp, &path) {
        Ok(()) => tracing::info!(path = %path.display(), bytes = header.len(), "netease cookie persisted"),
        Err(err) => tracing::warn!(?err, path = %path.display(), "cookie rename failed"),
    }
}

fn render_qr_png(url: &str) -> anyhow::Result<Vec<u8>> {
    let code = qrcode::QrCode::new(url.as_bytes()).context("build QR")?;
    let width = code.width();
    let colors = code.to_colors();
    let scale = 10u32;
    let quiet = 4u32;
    let dim = (width as u32 + quiet * 2) * scale;
    let mut rgba = vec![255u8; (dim * dim * 4) as usize];
    for y in 0..width {
        for x in 0..width {
            if colors[y * width + x] == qrcode::Color::Dark {
                for yy in 0..scale {
                    for xx in 0..scale {
                        let px = (quiet + x as u32) * scale + xx;
                        let py = (quiet + y as u32) * scale + yy;
                        let i = ((py * dim + px) * 4) as usize;
                        rgba[i] = 0;
                        rgba[i + 1] = 0;
                        rgba[i + 2] = 0;
                        rgba[i + 3] = 255;
                    }
                }
            }
        }
    }
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(std::io::Cursor::new(&mut out), dim, dim);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc.write_header()?;
        writer.write_image_data(&rgba)?;
    }
    Ok(out)
}


fn now_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

fn compact(value: &Value) -> String {
    let text = value.to_string();
    let mut out: String = text.chars().take(300).collect();
    if out.len() < text.len() {
        out.push('…');
    }
    out
}
