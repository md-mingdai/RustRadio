//! Qishui signed-session capture through a system Chromium browser.
//!
//! The original Electron app performed the Qishui Passport login inside an
//! embedded anti-crawl SDK (`qishui-auth-v6/`), which signs each Passport
//! request with a per-request `a_bogus` derived from `msToken` plus page
//! state. A captured `a_bogus` cannot be replayed on later URLs, so this
//! module launches headless Chrome/Chromium/Edge against the Qishui web
//! player, captures the login cookies and `msToken`, and (for signed calls)
//! issues them from page context with `Runtime.evaluate` so the page's own
//! SDK performs the signing. The resulting [`QishuiSession`] is persisted
//! beside the NetEase cookie so the provider can resolve Luna PC streams.
//!
//! Only compiled with the `qishui-browser` feature; the default build never
//! links chromiumoxide. Set `RUST_RADIO_QISHUI_HEADFUL=1` to run headful when
//! the user needs to scan a login QR code first.

use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, bail, Context, Result};
use base64::engine::general_purpose::URL_SAFE_NO_PAD as BASE64_URL;
use base64::Engine as _;
use chromiumoxide::browser::{Browser, BrowserConfig};
use chromiumoxide::cdp::js_protocol::runtime::EvaluateParams;
use chromiumoxide::page::Page;
use futures::StreamExt;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::qishui::{self, QishuiMembership, QishuiStream};

const PLAYER_URL: &str = "https://www.qishui.com/";
const PC_API_BASE: &str = qishui::QISHUI_PC_API_BASE;
const SESSION_FILE: &str = "qishui-session.json";
const PROFILE_DIR: &str = "qishui-browser-profile";

/// Minimal web-player user agent (from `QISHUI_WEB_UA` in `qishui-api.js`).
const WEB_USER_AGENT: &str = qishui::QISHUI_WEB_UA;

/// Persisted Qishui web session captured from a real browser profile.
///
/// Serialized to `<config dir>/qishui-session.json` next to
/// `netease-cookie.txt`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct QishuiSession {
    /// Full `k=v; k=v` cookie header captured for qishui/douyin domains.
    pub cookies: String,
    /// `xmst`/`xmsty` msToken, or a locally generated stand-in.
    #[serde(default)]
    pub ms_token: Option<String>,
    /// Browser user agent used during capture.
    #[serde(default)]
    pub user_agent: String,
    /// Capture time (unix seconds).
    #[serde(default)]
    pub captured_at_unix: u64,
    /// Qishui device identity (used by the PC app API).
    #[serde(default)]
    pub device_id: Option<String>,
    /// Qishui install identity.
    #[serde(default)]
    pub install_id: Option<String>,
}

impl QishuiSession {
    /// True when the cookie header carries a Douyin Passport login cookie.
    pub fn cookie_has_login(&self) -> bool {
        qishui::cookie_has_login(&self.cookies)
    }
}

/// Path of the persisted session JSON.
pub fn session_path() -> Option<PathBuf> {
    crate::config_dir().map(|dir| dir.join(SESSION_FILE))
}

/// Load a previously captured session, if any.
pub fn load_session() -> Option<QishuiSession> {
    let path = session_path()?;
    let text = std::fs::read_to_string(path).ok()?;
    let session: QishuiSession = serde_json::from_str(&text).ok()?;
    if session.cookies.trim().is_empty() {
        return None;
    }
    Some(session)
}

/// Persist a captured session (config dir, next to the NetEase cookie).
pub fn save_session(session: &QishuiSession) -> Result<()> {
    let path = session_path().ok_or_else(|| anyhow!("无法定位汽水会话配置目录"))?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).context("创建汽水会话配置目录")?;
    }
    let json = serde_json::to_string_pretty(session).context("序列化汽水会话")?;
    std::fs::write(&path, json).context("写入汽水会话失败")?;
    Ok(())
}

/// Remove the persisted session (logout / re-capture).
pub fn clear_session() {
    if let Some(path) = session_path() {
        let _ = std::fs::remove_file(path);
    }
}

/// Resolve a Chrome/Chromium/Edge executable: the explicit path wins, then
/// `QISHUI_CHROME_PATH`/`CHROME_PATH`/`CHROME`/`CHROMIUM_PATH`, then the
/// platform's common install locations, then `PATH`.
pub fn resolve_chrome_executable(explicit: Option<PathBuf>) -> Result<PathBuf> {
    if let Some(path) = explicit {
        if path.is_file() {
            return Ok(path);
        }
        bail!("指定的浏览器不存在：{}", path.display());
    }
    for key in ["QISHUI_CHROME_PATH", "CHROME_PATH", "CHROME", "CHROMIUM_PATH"] {
        if let Ok(value) = std::env::var(key) {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                continue;
            }
            let path = PathBuf::from(trimmed);
            if path.is_file() {
                return Ok(path);
            }
        }
    }
    for candidate in common_chrome_paths() {
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    if let Some(found) = which_chrome() {
        return Ok(found);
    }
    bail!("未找到 Chrome/Chromium/Edge 浏览器，可传入路径或设置 QISHUI_CHROME_PATH")
}

/// True when a usable browser binary is present (used by the smoke example to
/// skip gracefully in CI).
pub fn browser_available() -> bool {
    resolve_chrome_executable(None).is_ok()
}

fn common_chrome_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if cfg!(windows) {
        let bases = [
            std::env::var("PROGRAMFILES").ok(),
            std::env::var("PROGRAMFILES(X86)").ok(),
            std::env::var("LOCALAPPDATA").ok(),
        ];
        for base in bases.into_iter().flatten() {
            let base = PathBuf::from(base);
            paths.push(base.join("Google").join("Chrome").join("Application").join("chrome.exe"));
            paths.push(base.join("Microsoft").join("Edge").join("Application").join("msedge.exe"));
            paths.push(base.join("Chromium").join("Application").join("chrome.exe"));
        }
    } else if cfg!(target_os = "macos") {
        paths.push(PathBuf::from(
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        ));
        paths.push(PathBuf::from(
            "/Applications/Chromium.app/Contents/MacOS/Chromium",
        ));
        paths.push(PathBuf::from(
            "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
        ));
    } else {
        for candidate in [
            "/usr/bin/google-chrome",
            "/usr/bin/google-chrome-stable",
            "/usr/bin/chromium",
            "/usr/bin/chromium-browser",
            "/snap/bin/chromium",
            "/opt/google/chrome/chrome",
            "/usr/bin/microsoft-edge",
            "/usr/bin/microsoft-edge-stable",
            "/usr/bin/microsoft-edge-beta",
            "/usr/bin/brave-browser",
        ] {
            paths.push(PathBuf::from(candidate));
        }
    }
    paths
}

fn which_chrome() -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    let names: &[&str] = if cfg!(windows) {
        &["chrome.exe", "msedge.exe", "chromium.exe"]
    } else {
        &[
            "google-chrome",
            "google-chrome-stable",
            "chromium",
            "chromium-browser",
            "microsoft-edge",
            "microsoft-edge-stable",
            "brave-browser",
        ]
    };
    for dir in std::env::split_paths(&path_var) {
        for name in names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Live Qishui browser page used for session capture and page-signed API
/// calls. Keep the browser alive while issuing signed requests: the page's
/// SDK signs each fetch as it happens.
pub struct QishuiBrowser {
    browser: Browser,
    page: Page,
    handler: tokio::task::JoinHandle<()>,
    session: QishuiSession,
}

impl QishuiBrowser {
    /// Launch the system browser against the Qishui web player and capture
    /// the current session (may be anonymous when the profile has no login).
    pub async fn launch(chrome_path: Option<PathBuf>) -> Result<Self> {
        let executable = resolve_chrome_executable(chrome_path)?;
        let profile_dir = crate::config_dir()
            .ok_or_else(|| anyhow!("无法定位配置目录"))?
            .join(PROFILE_DIR);
        std::fs::create_dir_all(&profile_dir).context("创建汽水浏览器配置目录")?;
        let mut builder = BrowserConfig::builder()
            .chrome_executable(&executable)
            .user_data_dir(&profile_dir)
            .window_size(1280, 900)
            .launch_timeout(Duration::from_secs(60))
            .request_timeout(Duration::from_secs(60))
            .arg("--disable-blink-features=AutomationControlled")
            .arg("--disable-dev-shm-usage")
            .arg("--mute-audio")
            .arg("--no-first-run")
            .arg("--no-default-browser-check")
            .arg(format!("--user-agent={WEB_USER_AGENT}"));
        if !cfg!(windows) {
            builder = builder.no_sandbox();
        }
        let headful = std::env::var("RUST_RADIO_QISHUI_HEADFUL")
            .map(|value| value != "0")
            .unwrap_or(false);
        builder = if headful {
            builder.with_head()
        } else {
            builder.new_headless_mode()
        };
        let config = builder.build().map_err(|err| anyhow!("Chrome 启动参数无效：{err}"))?;
        let (browser, mut handler) = Browser::launch(config).await.context("启动 Chrome 失败")?;
        let handler_task = tokio::spawn(async move {
            while let Some(item) = handler.next().await {
                if item.is_err() {
                    break;
                }
            }
        });
        let page = browser
            .new_page("about:blank")
            .await
            .context("创建浏览器页面失败")?;
        let mut browser = Self {
            browser,
            page,
            handler: handler_task,
            session: QishuiSession::default(),
        };
        browser.open_player().await?;
        browser.session = browser.capture_from_page().await?;
        Ok(browser)
    }

    /// The session captured at launch (or by the last [`Self::capture`]).
    pub fn session(&self) -> &QishuiSession {
        &self.session
    }

    /// Re-read cookies + msToken from the live page and persist the result.
    pub async fn capture(&mut self) -> Result<QishuiSession> {
        self.session = self.capture_from_page().await?;
        save_session(&self.session)?;
        Ok(self.session.clone())
    }

    /// Fetch a URL from page context so the Qishui SDK signs it. The page
    /// origin is `www.qishui.com`, so `credentials: 'include'` carries the
    /// captured cookies; the response body is returned as parsed JSON.
    pub async fn signed_fetch_json(
        &self,
        method: &str,
        url: &str,
        body: Option<&str>,
    ) -> Result<Value> {
        let method_json = serde_json::to_string(method).context("序列化请求方法")?;
        let url_json = serde_json::to_string(url).context("序列化请求 URL")?;
        let body_json = match body {
            Some(text) => serde_json::to_string(text).context("序列化请求体")?,
            None => "null".to_string(),
        };
        let expression = format!(
            r#"(async () => {{
                try {{
                    const init = {{
                        method: {method_json},
                        credentials: 'include',
                        headers: {{ 'Accept': 'application/json,text/plain,*/*' }},
                    }};
                    const payload = {body_json};
                    if (payload !== null) {{
                        init.headers['Content-Type'] = 'application/json; charset=utf-8';
                        init.body = payload;
                    }}
                    const response = await fetch({url_json}, init);
                    const text = await response.text();
                    return JSON.stringify({{ status: response.status, body: text }});
                }} catch (error) {{
                    return JSON.stringify({{ status: 0, body: String((error && error.message) || error) }});
                }}
            }})()"#
        );
        let raw: String = self.evaluate(expression).await?;
        let envelope: Value = serde_json::from_str(&raw).context("汽水页面请求返回无效 JSON")?;
        let status = envelope.get("status").and_then(Value::as_i64).unwrap_or(0);
        let body = envelope.get("body").and_then(Value::as_str).unwrap_or("");
        if !(200..400).contains(&status) {
            bail!(
                "汽水页面请求 HTTP {status}：{}",
                body.chars().take(300).collect::<String>()
            );
        }
        serde_json::from_str(body).with_context(|| {
            format!(
                "汽水页面请求返回非 JSON：{}",
                body.chars().take(200).collect::<String>()
            )
        })
    }

    /// Page-signed `/luna/pc/track_v2` (POST first, then GET), port of
    /// `fetchQishuiPcTrackV2`.
    pub async fn track_v2(&self, track_id: &str) -> Result<Value> {
        let url = format!(
            "{PC_API_BASE}/luna/pc/track_v2?{}",
            qishui::pc_app_query(&[
                ("track_id", track_id.to_string()),
                ("media_type", "track".to_string()),
            ])
        );
        let body = serde_json::json!({
            "track_id": track_id,
            "media_type": "track",
            "queue_type": "favorite_track_playlist",
            "scene_name": "library",
        })
        .to_string();
        match self.signed_fetch_json("POST", &url, Some(&body)).await {
            Ok(json) => match qishui::pc_status_error(&json) {
                Some(err) => tracing::warn!(?err, "qishui page track_v2 POST status"),
                None => return Ok(json),
            },
            Err(err) => tracing::warn!(?err, "qishui page track_v2 POST failed; trying GET"),
        }
        let json = self.signed_fetch_json("GET", &url, None).await?;
        if let Some(err) = qishui::pc_status_error(&json) {
            return Err(err);
        }
        Ok(json)
    }

    /// Resolve a playable stream with page-signed calls, mirroring
    /// `handleQishuiSongUrl` in `qishui-api.js`.
    pub async fn resolve_song_url(&self, track_id: &str) -> Result<QishuiStream> {
        let payload = self.track_v2(track_id).await?;
        let collected = qishui::collect_track_v2_streams(&payload);
        let mut streams = collected.streams;
        if collected.player_info_url.starts_with("http") {
            match self.player_info(&collected.player_info_url).await {
                Ok(mut extra) => streams.append(&mut extra),
                Err(err) => tracing::warn!(?err, "qishui page player_info failed"),
            }
        }
        let mut membership = qishui::membership_from_payload(&payload);
        if !membership.known {
            membership = self.membership().await;
        }
        let mut best = qishui::best_stream_for_membership(&streams, membership)
            .or_else(|| qishui::best_stream_for_membership(&collected.fallback_streams, membership))
            .ok_or_else(|| anyhow!("Qishui did not return a playable audio source"))?;
        best.trial = qishui::is_trial_stream(&best, collected.track_duration_secs);
        Ok(best)
    }

    async fn player_info(&self, url: &str) -> Result<Vec<QishuiStream>> {
        let json = self.signed_fetch_json("GET", url, None).await?;
        Ok(qishui::streams_from_player_info(&json))
    }

    async fn membership(&self) -> QishuiMembership {
        let url = format!("{PC_API_BASE}/luna/pc/me?{}", qishui::pc_app_query(&[]));
        match self.signed_fetch_json("GET", &url, None).await {
            Ok(json) => {
                let data = json
                    .get("data")
                    .filter(|value| value.is_object())
                    .cloned()
                    .unwrap_or(json);
                qishui::scan_membership(&data).unwrap_or_default()
            }
            Err(err) => {
                tracing::warn!(?err, "qishui page membership probe failed");
                QishuiMembership::default()
            }
        }
    }

    /// Close the browser and stop the CDP event loop.
    pub async fn close(mut self) {
        let _ = self.browser.close().await;
        let _ = tokio::time::timeout(Duration::from_secs(10), self.browser.wait()).await;
        self.handler.abort();
        let _ = self.handler.await;
    }

    /// Navigate to the web player and wait (bounded) for the document to be
    /// interactive so the session SDK has installed its fetch hooks.
    async fn open_player(&self) -> Result<()> {
        self.page
            .goto(PLAYER_URL)
            .await
            .context("打开汽水音乐网页版")?;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(25);
        loop {
            match self.evaluate::<String>("document.readyState".to_string()).await {
                Ok(state) if state == "complete" || state == "interactive" => break,
                _ => {}
            }
            if tokio::time::Instant::now() >= deadline {
                break;
            }
            tokio::time::sleep(Duration::from_millis(400)).await;
        }
        // Give the player bundle time to install its request signing.
        tokio::time::sleep(Duration::from_millis(1500)).await;
        Ok(())
    }

    async fn capture_from_page(&self) -> Result<QishuiSession> {
        let cookies = self.collect_cookie_header().await?;
        if cookies.is_empty() {
            bail!("未能从汽水页面捕获 Cookie（可能被网络或风控拦截）");
        }
        let mut ms_token = self.read_ms_token().await.unwrap_or_default();
        if ms_token.is_empty() {
            ms_token = cookie_value(&cookies, "msToken")
                .or_else(|| cookie_value(&cookies, "ms_token"))
                .unwrap_or_default();
        }
        if ms_token.is_empty() {
            ms_token = generate_ms_token();
            let _ = self.store_ms_token(&ms_token).await;
        }
        let device_id = random_digits(16);
        let install_id = random_digits(15);
        Ok(QishuiSession {
            cookies,
            ms_token: if ms_token.is_empty() {
                None
            } else {
                Some(ms_token)
            },
            user_agent: WEB_USER_AGENT.to_string(),
            captured_at_unix: now_unix(),
            device_id: Some(device_id),
            install_id: Some(install_id),
        })
    }

    async fn collect_cookie_header(&self) -> Result<String> {
        let cookies = match self.browser.get_cookies().await {
            Ok(cookies) => cookies,
            Err(_) => self
                .page
                .get_cookies()
                .await
                .context("读取浏览器 Cookie 失败")?,
        };
        let mut jar: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
        for cookie in cookies {
            let domain = cookie.domain.trim_start_matches('.').to_ascii_lowercase();
            if !is_qishui_cookie_domain(&domain) || cookie.name.is_empty() {
                continue;
            }
            jar.insert(cookie.name, cookie.value);
        }
        Ok(jar
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect::<Vec<_>>()
            .join("; "))
    }

    async fn read_ms_token(&self) -> Result<String> {
        let expression = "(() => { try { return localStorage.getItem('xmst') || localStorage.getItem('xmsty') || ''; } catch (error) { return ''; } })()".to_string();
        self.evaluate(expression).await
    }

    async fn store_ms_token(&self, token: &str) -> Result<()> {
        let token_json = serde_json::to_string(token).context("序列化 msToken")?;
        let expression = format!(
            "(() => {{ try {{ localStorage.setItem('xmst', {token_json}); localStorage.setItem('xmsty', {token_json}); return true; }} catch (error) {{ return false; }} }})()"
        );
        self.evaluate::<bool>(expression).await?;
        Ok(())
    }

    async fn evaluate<T: DeserializeOwned>(&self, expression: String) -> Result<T> {
        let mut params = EvaluateParams::new(expression);
        params.await_promise = Some(true);
        params.return_by_value = Some(true);
        let result = self
            .page
            .evaluate(params)
            .await
            .context("执行汽水页面脚本失败")?;
        result.into_value::<T>().context("汽水页面脚本返回值无法解析")
    }
}

/// Capture a Qishui session from a fresh browser launch and persist it.
pub async fn capture_session(chrome_path: Option<PathBuf>) -> Result<QishuiSession> {
    let browser = QishuiBrowser::launch(chrome_path).await?;
    let session = browser.session().clone();
    browser.close().await;
    save_session(&session)?;
    Ok(session)
}

/// Cookie domains that carry the Qishui login / anti-crawl state.
fn is_qishui_cookie_domain(domain: &str) -> bool {
    const ROOTS: [&str; 4] = ["qishui.com", "douyin.com", "iesdouyin.com", "zijieapi.com"];
    ROOTS
        .iter()
        .any(|root| domain == *root || domain.ends_with(&format!(".{root}")))
}

fn cookie_value(cookie_header: &str, name: &str) -> Option<String> {
    cookie_header.split(';').find_map(|part| {
        let (key, value) = part.trim().split_once('=')?;
        if key.eq_ignore_ascii_case(name) && !value.trim().is_empty() {
            Some(value.trim().to_string())
        } else {
            None
        }
    })
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

/// Deterministic-enough xorshift used for generated tokens / device ids.
fn random_state() -> u64 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0x9e37_79b9_7f4a_7c15);
    nanos ^ ((std::process::id() as u64) << 32) ^ 0x2545_f491_4f6c_dd1d
}

fn xorshift64(state: &mut u64) -> u64 {
    let mut value = *state;
    value ^= value << 13;
    value ^= value >> 7;
    value ^= value << 17;
    *state = value;
    value
}

/// 88 random bytes base64url + `==`, matching the 120-char msToken shape the
/// original Electron app generated (`/^[A-Za-z0-9_-]{118}==$/`).
pub fn generate_ms_token() -> String {
    let mut state = random_state();
    let mut bytes = [0u8; 88];
    for chunk in bytes.chunks_mut(8) {
        let value = xorshift64(&mut state).to_le_bytes();
        for (slot, byte) in chunk.iter_mut().zip(value) {
            *slot = byte;
        }
    }
    let mut token = BASE64_URL.encode(bytes);
    token.push_str("==");
    token
}

fn random_digits(length: usize) -> String {
    let mut state = random_state() ^ ((length as u64) << 48);
    let mut out = String::with_capacity(length);
    for index in 0..length {
        let digit = if index == 0 {
            1 + xorshift64(&mut state) % 9
        } else {
            xorshift64(&mut state) % 10
        };
        out.push(char::from(b'0' + digit as u8));
    }
    out
}

/// Helper for callers that only need the session file path.
pub fn session_present() -> bool {
    load_session().is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_ms_token_has_the_expected_shape() {
        let token = generate_ms_token();
        assert_eq!(token.len(), 120);
        assert!(token.ends_with("=="));
        assert!(token[..118]
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_'));
        assert_ne!(token, generate_ms_token());
    }

    #[test]
    fn random_digits_shapes_match_the_electron_identity() {
        let device = random_digits(16);
        assert_eq!(device.len(), 16);
        assert!(!device.starts_with('0'));
        assert!(device.chars().all(|ch| ch.is_ascii_digit()));
        assert_eq!(random_digits(15).len(), 15);
    }

    #[test]
    fn cookie_domain_filter_accepts_qishui_and_douyin() {
        assert!(is_qishui_cookie_domain("qishui.com"));
        assert!(is_qishui_cookie_domain("api.qishui.com"));
        assert!(is_qishui_cookie_domain("douyin.com"));
        assert!(is_qishui_cookie_domain("iesdouyin.com"));
        assert!(!is_qishui_cookie_domain("evilqishui.com"));
        assert!(!is_qishui_cookie_domain("example.com"));
    }

    #[test]
    fn cookie_value_reads_named_pairs() {
        let header = "sid_guard=abc; msToken=xyz==; other=1";
        assert_eq!(cookie_value(header, "mstoken").as_deref(), Some("xyz=="));
        assert!(cookie_value(header, "missing").is_none());
    }
}
