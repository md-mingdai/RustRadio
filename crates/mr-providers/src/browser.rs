//! Chromium-backed login support.
//!
//! The Electron original opened one hidden `BrowserWindow` per platform and
//! polled `session.cookies` until the official login page produced the
//! playback ticket (`desktop/main.js:2633-2974`). Rust has no embedded
//! browser, so this module plays that role with a real Chromium:
//!
//! * [`probe`] enumerates system Chrome / Chromium / Edge / Brave builds
//!   (skipping snap-confined Chromium, whose profile access is blocked) plus
//!   the optional embedded Chrome for Testing package.
//! * [`download_embedded`] / [`delete_embedded`] manage that package under
//!   `<config>/browser/` (only offered when no system browser exists).
//! * [`login`] (feature `browser-login`) launches the chosen executable with
//!   a dedicated profile, opens the platform's official page and polls the
//!   cookie jar until the session is signed in. The browser always runs with
//!   `--no-sandbox` / `--disable-setuid-sandbox` (the user's requirement:
//!   sandbox setup must never block a login) and without
//!   `--enable-automation`, so `navigator.webdriver` stays false.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{anyhow, Context, Result};

use crate::Source;

/// One detected browser executable.
#[derive(Clone, Debug)]
pub struct BrowserCandidate {
    pub name: String,
    pub path: PathBuf,
    pub version: String,
}

/// The embedded Chrome for Testing package.
#[derive(Clone, Debug)]
pub struct EmbeddedBrowser {
    pub path: PathBuf,
    pub version: String,
    pub size_bytes: u64,
}

/// Detection result handed to the settings page.
#[derive(Clone, Debug, Default)]
pub struct BrowserProbe {
    pub system: Vec<BrowserCandidate>,
    pub embedded: Option<EmbeddedBrowser>,
}

impl BrowserProbe {
    /// Compact tuple form for the `ProviderEvent`.
    pub fn packed(&self) -> (Vec<(String, String, String)>, Option<String>, f32) {
        (
            self.system
                .iter()
                .map(|c| (c.name.clone(), c.version.clone(), c.path.display().to_string()))
                .collect(),
            self.embedded.as_ref().map(|e| e.version.clone()),
            self.embedded
                .as_ref()
                .map(|e| e.size_bytes as f32 / (1024.0 * 1024.0))
                .unwrap_or(0.0),
        )
    }
}

/// `<config>/browser` — the embedded package lives here.
pub fn embedded_dir() -> Option<PathBuf> {
    crate::config_dir().map(|dir| dir.join("browser"))
}

/// Dedicated profile dir for the login browser (never the user's own).
pub fn profile_dir() -> Option<PathBuf> {
    crate::config_dir().map(|dir| dir.join("browser-profile"))
}

const MANIFEST: &str = "manifest.json";

fn read_manifest(dir: &Path) -> Option<(String, String)> {
    let text = std::fs::read_to_string(dir.join(MANIFEST)).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    Some((
        v.get("version")?.as_str()?.to_string(),
        v.get("executable")?.as_str()?.to_string(),
    ))
}

/// Scans the embedded package.
pub fn embedded() -> Option<EmbeddedBrowser> {
    let dir = embedded_dir()?;
    let (version, exe) = read_manifest(&dir)?;
    let path = dir.join(exe);
    if !path.exists() {
        return None;
    }
    let size = walk_size(&dir);
    Some(EmbeddedBrowser {
        path,
        version,
        size_bytes: size,
    })
}

fn walk_size(dir: &Path) -> u64 {
    let mut total = 0u64;
    if let Ok(read) = std::fs::read_dir(dir) {
        for entry in read.flatten() {
            let path = entry.path();
            match entry.metadata() {
                Ok(meta) if meta.is_dir() => total += walk_size(&path),
                Ok(meta) => total += meta.len(),
                Err(_) => {}
            }
        }
    }
    total
}

/// Candidate executable paths for the host platform.
fn system_paths() -> Vec<(&'static str, PathBuf)> {
    let mut out: Vec<(&'static str, PathBuf)> = Vec::new();
    if let Ok(path) = std::env::var("RUST_RADIO_BROWSER_PATH") {
        if !path.trim().is_empty() {
            out.push(("Custom", PathBuf::from(path)));
        }
    }
    #[cfg(target_os = "linux")]
    {
        for name in [
            "google-chrome",
            "google-chrome-stable",
            "chromium",
            "chromium-browser",
            "microsoft-edge",
            "microsoft-edge-stable",
            "brave-browser",
            "brave-browser-stable",
        ] {
            for dir in ["/usr/bin", "/usr/local/bin", "/opt/google/chrome", "/opt/microsoft/msedge"] {
                out.push(("Linux", PathBuf::from(dir).join(name)));
            }
        }
        if let Ok(home) = std::env::var("HOME") {
            out.push(("Brave", PathBuf::from(home).join(".local/bin/brave-browser")));
        }
    }
    #[cfg(target_os = "windows")]
    {
        let roots = [
            std::env::var("ProgramFiles").unwrap_or_default(),
            std::env::var("ProgramFiles(x86)").unwrap_or_default(),
            std::env::var("LocalAppData").unwrap_or_default(),
        ];
        for root in roots {
            if root.is_empty() {
                continue;
            }
            let root = PathBuf::from(root);
            out.push(("Chrome", root.join("Google/Chrome/Application/chrome.exe")));
            out.push(("Edge", root.join("Microsoft/Edge/Application/msedge.exe")));
            out.push(("Brave", root.join("BraveSoftware/Brave-Browser/Application/brave.exe")));
            out.push(("Chromium", root.join("Chromium/Application/chrome.exe")));
        }
    }
    #[cfg(target_os = "macos")]
    {
        for (name, path) in [
            ("Chrome", "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"),
            ("Edge", "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge"),
            ("Brave", "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser"),
            ("Chromium", "/Applications/Chromium.app/Contents/MacOS/Chromium"),
        ] {
            out.push((name, PathBuf::from(path)));
        }
    }
    out
}

fn browser_name(path: &Path) -> String {
    let file = path
        .file_name()
        .map(|s| s.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if file.contains("edge") {
        "Microsoft Edge".to_string()
    } else if file.contains("brave") {
        "Brave".to_string()
    } else if file.contains("chromium") {
        "Chromium".to_string()
    } else {
        "Google Chrome".to_string()
    }
}

fn version_of(path: &Path) -> String {
    std::process::Command::new(path)
        .arg("--version")
        .output()
        .ok()
        .and_then(|out| {
            let text = String::from_utf8_lossy(&out.stdout).to_string();
            let text = if text.trim().is_empty() {
                String::from_utf8_lossy(&out.stderr).to_string()
            } else {
                text
            };
            text.split_whitespace().last().map(|s| s.to_string())
        })
        .unwrap_or_else(|| "unknown".to_string())
}

/// Full probe: system candidates (deduped, snap-filtered, versioned) plus the
/// embedded package state.
pub fn probe() -> BrowserProbe {
    let mut system: Vec<BrowserCandidate> = Vec::new();
    let mut seen: Vec<PathBuf> = Vec::new();
    for (_, path) in system_paths() {
        if !path.is_file() {
            continue;
        }
        // snap-confined Chromium cannot read/write profiles under ~/.config.
        if path.to_string_lossy().contains("/snap/") {
            continue;
        }
        let canon = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if seen.contains(&canon) {
            continue;
        }
        seen.push(canon);
        system.push(BrowserCandidate {
            name: browser_name(&path),
            version: version_of(&path),
            path,
        });
    }
    BrowserProbe {
        system,
        embedded: embedded(),
    }
}

/// Resolves the executable for the selected backend (0 system, 1 embedded,
/// 2 custom). Falls back to any system browser when the chosen one is gone.
pub fn resolve_login_browser(mode: u8, custom: &str) -> Option<PathBuf> {
    if mode == 1 {
        if let Some(emb) = embedded() {
            return Some(emb.path);
        }
        return probe().system.first().map(|c| c.path.clone());
    }
    if mode == 2 {
        let path = PathBuf::from(custom.trim());
        if !custom.trim().is_empty() && path.is_file() {
            return Some(path);
        }
        return probe().system.first().map(|c| c.path.clone());
    }
    probe().system.first().map(|c| c.path.clone())
}

// ---------------------------------------------------------------------------
// embedded Chrome for Testing download
// ---------------------------------------------------------------------------

const CFT_MANIFEST_URL: &str =
    "https://googlechromelabs.github.io/chrome-for-testing/last-known-good-versions-with-downloads.json";

fn platform_key() -> Option<&'static str> {
    if cfg!(target_os = "linux") && cfg!(target_arch = "x86_64") {
        Some("linux64")
    } else if cfg!(target_os = "windows") && cfg!(target_arch = "x86_64") {
        Some("win64")
    } else if cfg!(target_os = "macos") && cfg!(target_arch = "aarch64") {
        Some("mac-arm64")
    } else if cfg!(target_os = "macos") {
        Some("mac-x64")
    } else {
        None
    }
}

fn exe_rel_path(platform: &str) -> &'static str {
    match platform {
        "linux64" => "chrome-linux64/chrome",
        "win64" => "chrome-win64/chrome.exe",
        "mac-arm64" => "chrome-mac-arm64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing",
        _ => "chrome-mac-x64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing",
    }
}

/// Downloads, extracts and records the embedded Chrome for Testing package.
/// `progress` is called with 0..1 while the archive streams in.
pub fn download_embedded(
    progress: &mut dyn FnMut(f32),
    cancel: &AtomicBool,
) -> Result<EmbeddedBrowser> {
    let platform = platform_key().ok_or_else(|| anyhow!("当前平台无 Chrome for Testing 包"))?;
    let client = reqwest::blocking::Client::builder()
        .user_agent("RustRadio-browser-bootstrap/1.0")
        .timeout(Duration::from_secs(600))
        .build()
        .context("创建下载客户端失败")?;
    let manifest: serde_json::Value = client
        .get(CFT_MANIFEST_URL)
        .send()
        .context("获取 Chrome for Testing 版本清单失败")?
        .json()
        .context("解析版本清单失败")?;
    let version = manifest
        .pointer("/channels/Stable/version")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow!("版本清单缺少 Stable 版本号"))?;
    let url = manifest
        .pointer("/channels/Stable/downloads/chrome")
        .and_then(|v| v.as_array())
        .and_then(|list| {
            list.iter().find_map(|item| {
                if item.get("platform").and_then(|p| p.as_str()) == Some(platform) {
                    item.get("url").and_then(|u| u.as_str())
                } else {
                    None
                }
            })
        })
        .ok_or_else(|| anyhow!("版本清单缺少 {platform} 下载地址"))?;
    let dir = embedded_dir().ok_or_else(|| anyhow!("无法定位配置目录"))?;
    std::fs::create_dir_all(&dir).context("创建浏览器目录失败")?;
    let zip_path = dir.join("chrome-for-testing.zip");
    {
        use std::io::{Read as _, Write as _};
        let mut resp = client.get(url).send().context("下载 Chrome for Testing 失败")?;
        let total = resp.content_length().unwrap_or(0);
        let mut file = std::fs::File::create(&zip_path).context("创建下载文件失败")?;
        let mut buf = vec![0u8; 256 * 1024];
        let mut done = 0u64;
        loop {
            if cancel.load(Ordering::Relaxed) {
                let _ = std::fs::remove_file(&zip_path);
                return Err(anyhow!("下载已取消"));
            }
            let n = resp.read(&mut buf).context("读取下载流失败")?;
            if n == 0 {
                break;
            }
            file.write_all(&buf[..n]).context("写入下载文件失败")?;
            done += n as u64;
            if total > 0 {
                progress((done as f32 / total as f32).clamp(0.0, 1.0));
            }
        }
    }
    // Extract next to the archive, then swap into place.
    let stage = dir.join("stage");
    let _ = std::fs::remove_dir_all(&stage);
    std::fs::create_dir_all(&stage).context("创建解压目录失败")?;
    let file = std::fs::File::open(&zip_path).context("打开下载包失败")?;
    let mut archive = zip::ZipArchive::new(file).context("读取 zip 失败")?;
    for i in 0..archive.len() {
        if cancel.load(Ordering::Relaxed) {
            let _ = std::fs::remove_dir_all(&stage);
            let _ = std::fs::remove_file(&zip_path);
            return Err(anyhow!("下载已取消"));
        }
        let mut entry = archive.by_index(i).context("读取 zip 条目失败")?;
        let Some(rel) = entry.enclosed_name() else {
            continue;
        };
        let out = stage.join(&rel);
        if entry.is_dir() {
            std::fs::create_dir_all(&out).ok();
        } else {
            if let Some(parent) = out.parent() {
                std::fs::create_dir_all(parent).ok();
            }
            let mut out_file = std::fs::File::create(&out).context("解压文件失败")?;
            std::io::copy(&mut entry, &mut out_file).context("写入解压文件失败")?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                if let Ok(mut perms) = out_file.metadata().map(|m| m.permissions()) {
                    perms.set_mode(perms.mode() | 0o755);
                    let _ = std::fs::set_permissions(&out, perms);
                }
            }
        }
    }
    let exe_rel = exe_rel_path(platform);
    let staged_exe = stage.join(exe_rel);
    if !staged_exe.exists() {
        return Err(anyhow!("解压后未找到浏览器可执行文件"));
    }
    // Swap: move the staged tree into place, replacing the old package.
    let target = dir.join("chrome");
    let _ = std::fs::remove_dir_all(&target);
    let top = exe_rel.split('/').next().unwrap_or("chrome-linux64");
    let staged_top = stage.join(top);
    if std::fs::rename(&staged_top, &target).is_err() {
        // Cross-device fallback: copy.
        copy_tree(&staged_top, &target).context("安装浏览器失败")?;
    }
    let _ = std::fs::remove_dir_all(&stage);
    let _ = std::fs::remove_file(&zip_path);
    let rel_exe = exe_rel.trim_start_matches(top).trim_start_matches('/');
    let path = target.join(rel_exe);
    let manifest_json = serde_json::json!({
        "version": version,
        "platform": platform,
        "executable": format!("chrome/{rel_exe}"),
    });
    std::fs::write(
        dir.join(MANIFEST),
        serde_json::to_vec_pretty(&manifest_json).unwrap_or_default(),
    )
    .context("写入浏览器清单失败")?;
    let size = walk_size(&dir);
    progress(1.0);
    Ok(EmbeddedBrowser {
        path,
        version: version.to_string(),
        size_bytes: size,
    })
}

fn copy_tree(src: &Path, dst: &Path) -> Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&from, &to)?;
        } else {
            std::fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

/// Deletes the embedded package (directory + manifest).
pub fn delete_embedded() -> Result<()> {
    if let Some(dir) = embedded_dir() {
        if dir.exists() {
            std::fs::remove_dir_all(&dir).context("删除内嵌浏览器失败")?;
        }
    }
    Ok(())
}

/// Deletes the login browser profiles (`browser-profile`, Qishui's profile).
pub fn clean_profile() -> Result<()> {
    if let Some(dir) = profile_dir() {
        let _ = std::fs::remove_dir_all(dir);
    }
    if let Some(dir) = crate::config_dir() {
        let _ = std::fs::remove_dir_all(dir.join("qishui-browser-profile"));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// cookie helpers
// ---------------------------------------------------------------------------

/// Cookie roots per login site (`desktop/main.js:2633-2974`).
pub fn cookie_roots(source: Source) -> &'static [&'static str] {
    match source {
        Source::Netease => &["music.163.com", "163.com", "126.net"],
        Source::Qq => &[
            "y.qq.com",
            "qqmusic.qq.com",
            "qq.com",
            "tencent.com",
            "gtimg.com",
            "qpic.cn",
            "weixin.qq.com",
        ],
        Source::Kugou => &["kugou.com"],
        Source::Qishui => &["qishui.com", "douyin.com", "iesdouyin.com", "zijieapi.com"],
    }
}

/// Official login page per platform (`desktop/main.js` BrowserWindow URLs).
pub fn login_url(source: Source) -> &'static str {
    match source {
        Source::Netease => "https://music.163.com/",
        Source::Qq => "https://y.qq.com/n/ryqq/profile",
        Source::Kugou => "https://www.kugou.com/",
        Source::Qishui => "https://www.qishui.com/",
    }
}

/// One cookie as captured from the browser.
#[derive(Clone, Debug)]
pub struct CapturedCookie {
    pub name: String,
    pub value: String,
    pub domain: String,
    pub expires: f64,
}

/// Builds the cookie header: keeps the platform roots, drops expired
/// cookies, dedupes by name preferring the more specific domain (the
/// original `pickBetterCookie` weight table).
pub fn cookie_header(source: Source, cookies: &[CapturedCookie]) -> String {
    let roots = cookie_roots(source);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);
    let weight = |domain: &str| -> i32 {
        // y.qq.com > qqmusic.qq.com > qq.com, music.163.com > 163.com, etc.
        let mut best = 0i32;
        for (i, root) in roots.iter().rev().enumerate() {
            if domain == *root || domain.ends_with(&format!(".{root}")) {
                best = best.max((i as i32 + 1) * 10 + i32::from(domain.starts_with('.')));
            }
        }
        best
    };
    let mut chosen: Vec<(String, i32, String)> = Vec::new();
    for c in cookies {
        if c.expires > 0.0 && c.expires < now {
            continue;
        }
        let w = weight(&c.domain);
        if w == 0 {
            continue;
        }
        if let Some(slot) = chosen.iter_mut().find(|(name, _, _)| *name == c.name) {
            if w > slot.1 {
                slot.1 = w;
                slot.2 = c.value.clone();
            }
        } else {
            chosen.push((c.name.clone(), w, c.value.clone()));
        }
    }
    chosen
        .iter()
        .map(|(name, _, value)| format!("{name}={value}"))
        .collect::<Vec<_>>()
        .join("; ")
}

/// Whether the platform needs the playback ticket beyond the web login
/// (`desktop/main.js:2760-2800` for QQ, `kugou-api.js:650` for Kugou).
pub fn login_waits_for_playback(source: Source) -> bool {
    matches!(source, Source::Qq | Source::Kugou)
}

// ---------------------------------------------------------------------------
// browser login session (feature `browser-login`)
// ---------------------------------------------------------------------------

#[cfg(feature = "browser-login")]
pub use login::{LoginBrowser, LoginOutcome};

#[cfg(feature = "browser-login")]
mod login {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    use anyhow::{anyhow, Context, Result};
    use chromiumoxide::browser::{Browser, BrowserConfig};
    use chromiumoxide::cdp::js_protocol::runtime::EvaluateParams;
    use chromiumoxide::page::Page;
    use futures::StreamExt;

    use super::{cookie_header, login_url, login_waits_for_playback, CapturedCookie};
    use crate::{accounts, Source};

    /// Result of one successful browser login.
    #[derive(Clone, Debug)]
    pub struct LoginOutcome {
        pub cookie: String,
        pub user_agent: String,
    }

    /// One live browser login. Dropping it without `close` closes Chrome.
    pub struct LoginBrowser {
        browser: Browser,
        handler: tokio::task::JoinHandle<()>,
        page: Page,
        source: Source,
    }

    impl LoginBrowser {
        /// Launches Chromium for `source`. `headful` shows the window (the
        /// default; the QR code must be scannable), headless is the fallback
        /// for automated smoke tests.
        pub async fn launch(
            source: Source,
            executable: &PathBuf,
            profile: &PathBuf,
            user_agent: Option<&str>,
            headful: bool,
        ) -> Result<Self> {
            std::fs::create_dir_all(profile).context("创建登录浏览器配置目录失败")?;
            let mut builder = BrowserConfig::builder()
                .chrome_executable(executable)
                .user_data_dir(profile)
                .window_size(980, 760)
                .launch_timeout(Duration::from_secs(60))
                .request_timeout(Duration::from_secs(60))
                // The user's requirement: never trip over Chromium's sandbox
                // setup (chrome-sandbox ownership / AppArmor confinement).
                .no_sandbox()
                .arg("--disable-setuid-sandbox")
                // Never advertise automation (no `--enable-automation`).
                .arg("--disable-blink-features=AutomationControlled")
                .arg("--no-first-run")
                .arg("--no-default-browser-check")
                .arg("--mute-audio")
                .arg("--disable-dev-shm-usage")
                .arg("--lang=zh-CN");
            if let Some(ua) = user_agent {
                builder = builder.arg(format!("--user-agent={ua}"));
            }
            builder = if headful {
                builder.with_head()
            } else {
                builder.new_headless_mode()
            };
            let config = builder
                .build()
                .map_err(|err| anyhow!("Chromium 启动参数无效：{err}"))?;
            let (browser, mut handler) = Browser::launch(config)
                .await
                .context("启动 Chromium 失败")?;
            let handler_task = tokio::spawn(async move {
                while let Some(item) = handler.next().await {
                    if item.is_err() {
                        break;
                    }
                }
            });
            let page = browser
                .new_page(login_url(source))
                .await
                .context("打开官方登录页失败")?;
            Ok(Self {
                browser,
                handler: handler_task,
                page,
                source,
            })
        }

        /// Polls the cookie jar until the platform session is signed in (and,
        /// for QQ/Kugou, carries the playback ticket). `on_tick` runs between
        /// polls; `cancel` aborts with an error.
        pub async fn wait_for_login(
            &mut self,
            cancel: &AtomicBool,
            timeout: Duration,
            mut on_tick: impl FnMut(u32),
        ) -> Result<LoginOutcome> {
            let started = Instant::now();
            let mut ticks = 0u32;
            let mut player_opened = false;
            let mut kugou_settled = false;
            loop {
                if cancel.load(Ordering::Relaxed) {
                    return Err(anyhow!("登录已取消"));
                }
                if started.elapsed() > timeout {
                    return Err(anyhow!("等待登录超时"));
                }
                let cookies = self.cookies().await?;
                if accounts::cookie_logged_in(self.source, &cookies) {
                    // Two-tier platforms: a web session alone cannot play.
                    if login_waits_for_playback(self.source)
                        && !accounts::cookie_playback_ready(self.source, &cookies)
                    {
                        if !player_opened {
                            // QQ: the OAuth callback inside the player page
                            // exchanges the web key for `qm_keyst`
                            // (`desktop/main.js:2760-2800`). Kugou settles on
                            // the account page (`:2895`).
                            let url = match self.source {
                                Source::Qq => "https://y.qq.com/n/ryqq/player",
                                _ => "https://www.kugou.com/newuc/user/uc/type=edit",
                            };
                            let _ = self.page.goto(url).await;
                            player_opened = true;
                        }
                    } else {
                        if self.source == Source::Kugou && !kugou_settled {
                            let _ = self
                                .page
                                .goto("https://www.kugou.com/newuc/user/uc/type=edit")
                                .await;
                            tokio::time::sleep(Duration::from_millis(900)).await;
                            kugou_settled = true;
                            continue;
                        }
                        let cookie = self.cookies().await?;
                        let user_agent = self.user_agent().await.unwrap_or_default();
                        return Ok(LoginOutcome { cookie, user_agent });
                    }
                }
                ticks += 1;
                on_tick(ticks);
                tokio::time::sleep(Duration::from_millis(1200)).await;
            }
        }

        async fn cookies(&self) -> Result<String> {
            let list = self
                .page
                .get_cookies()
                .await
                .context("读取浏览器 Cookie 失败")?;
            let captured: Vec<CapturedCookie> = list
                .into_iter()
                .map(|c| CapturedCookie {
                    name: c.name,
                    value: c.value,
                    domain: c.domain,
                    // chromiumoxide exposes the CDP `expires` as f64
                    // (-1 / 0 = session cookie).
                    expires: c.expires,
                })
                .collect();
            Ok(cookie_header(self.source, &captured))
        }

        async fn user_agent(&self) -> Result<String> {
            let mut params = EvaluateParams::new("navigator.userAgent");
            params.await_promise = Some(true);
            params.return_by_value = Some(true);
            let raw = self
                .page
                .evaluate(params)
                .await
                .context("读取浏览器 UA 失败")?;
            raw.into_value::<String>().context("UA 取值失败")
        }

        /// Closes the browser and stops the CDP event loop.
        pub async fn close(mut self) {
            let _ = self.page.close().await;
            let _ = self.browser.close().await;
            self.handler.abort();
        }
    }
}
