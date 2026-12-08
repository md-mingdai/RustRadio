//! Per-provider login state.
//!
//! The Electron original kept one cookie file per platform in the app root
//! (`server.js:283-377`: `.cookie`, `.qq-cookie`, `.kugou-cookie`,
//! `.qishui-cookie`) and derived a status object per provider
//! (`getQQLoginInfo` / `getKugouLoginInfo` / `handleQishuiStatus`). This
//! module mirrors that: one file per provider, a tolerant cookie parser, and
//! a status struct the login modal renders.

use std::path::PathBuf;

use anyhow::{anyhow, Result};
use reqwest::header::{REFERER, USER_AGENT};
use serde::Serialize;
use serde_json::Value;

use crate::Source;

/// Status of one platform session, shaped like the original per-provider
/// objects (`loggedIn`, `nickname`, `avatar`, `vipLevel`, `playbackReady`).
#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct ProviderLoginStatus {
    pub provider: String,
    pub logged_in: bool,
    pub nickname: String,
    pub avatar: String,
    /// `none` / `vip` / `svip`.
    pub vip_level: String,
    pub has_cookie: bool,
    /// Playback credentials present (QQ playback key, Kugou token).
    pub playback_ready: bool,
    /// Signed in on the website but missing the playback ticket
    /// (`authorizationIncomplete`, `server.js:2561-2584`).
    pub authorization_incomplete: bool,
    pub user_id: String,
    pub message: String,
}

impl ProviderLoginStatus {
    fn new(source: Source) -> Self {
        Self {
            provider: provider_key(source).to_string(),
            vip_level: "none".to_string(),
            ..Default::default()
        }
    }
}

pub fn provider_key(source: Source) -> &'static str {
    match source {
        Source::Netease => "netease",
        Source::Qq => "qq",
        Source::Kugou => "kugou",
        Source::Qishui => "qishui",
    }
}

fn provider_file(source: Source) -> &'static str {
    match source {
        Source::Netease => "netease-cookie.txt",
        Source::Qq => "qq-cookie.txt",
        Source::Kugou => "kugou-cookie.txt",
        Source::Qishui => "qishui-cookie.txt",
    }
}

fn provider_path(source: Source) -> Option<PathBuf> {
    crate::config_dir().map(|dir| dir.join(provider_file(source)))
}

/// Reads the stored cookie header for a provider.
pub fn load_provider_cookie(source: Source) -> Option<String> {
    let path = provider_path(source)?;
    std::fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Atomically stores a provider cookie header (tmp + rename).
pub fn save_provider_cookie(source: Source, header: &str) {
    let Some(path) = provider_path(source) else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let tmp = path.with_extension("txt.tmp");
    if std::fs::write(&tmp, header).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

pub fn clear_provider_cookie(source: Source) {
    if let Some(path) = provider_path(source) {
        let _ = std::fs::remove_file(path);
    }
}

/// `k=v; k=v` → map (case preserved, trimmed).
pub fn parse_cookie(header: &str) -> std::collections::BTreeMap<String, String> {
    let mut map = std::collections::BTreeMap::new();
    for part in header.split(';') {
        if let Some((k, v)) = part.trim().split_once('=') {
            let k = k.trim();
            if !k.is_empty() {
                map.insert(k.to_string(), v.trim().to_string());
            }
        }
    }
    map
}

fn get<'a>(map: &'a std::collections::BTreeMap<String, String>, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|k| map.get(*k).map(|v| v.as_str()))
        .filter(|v| !v.is_empty())
}

/// `KuGoo=KugooID=123&NickName=%E5%B0%8F%E6%98%8E&...` compound field
/// (`kugou-api.js:621-651`).
fn parse_kugoo_compound(raw: &str) -> std::collections::BTreeMap<String, String> {
    let mut map = std::collections::BTreeMap::new();
    for part in raw.split('&') {
        if let Some((k, v)) = part.split_once('=') {
            map.insert(k.to_string(), percent_decode(v));
        }
    }
    map
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(v) = u8::from_str_radix(&input[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

/// QQ identity per `desktop/main.js:2372-2382`: WeChat logins
/// (`login_type=2` / `wxopenid`) switch to `wxuin`.
fn qq_uin(map: &std::collections::BTreeMap<String, String>) -> Option<&str> {
    let wx = map.get("login_type").map(|v| v == "2").unwrap_or(false)
        || map.contains_key("wxopenid");
    let keys: &[&str] = if wx {
        &["wxuin", "uin", "p_uin"]
    } else {
        &["uin", "qqmusic_uin", "wxuin", "p_uin"]
    };
    get(map, keys)
}

/// Keys that only prove a website login (not playback).
fn qq_login_key(map: &std::collections::BTreeMap<String, String>) -> Option<&str> {
    get(
        map,
        &[
            "qm_keyst",
            "qqmusic_key",
            "music_key",
            "wxskey",
            "p_skey",
            "skey",
            "psrf_qqaccess_token",
            "psrf_qqrefresh_token",
            "wxrefresh_token",
        ],
    )
}

/// On-disk cookie file for one platform (settings page display).
pub fn provider_cookie_path(source: Source) -> Option<PathBuf> {
    crate::config_dir().map(|dir| dir.join(provider_file(source)))
}

/// `server.js:1059-1062`: the playback ticket keys.
fn qq_playback_key(map: &std::collections::BTreeMap<String, String>) -> Option<&str> {
    get(map, &["qm_keyst", "qqmusic_key", "music_key", "wxskey"])
}

/// True when a cookie string carries a signed-in session for the provider.
pub fn cookie_logged_in(source: Source, header: &str) -> bool {
    let map = parse_cookie(header);
    match source {
        Source::Netease => map.contains_key("MUSIC_U"),
        Source::Qq => qq_uin(&map).is_some() && qq_login_key(&map).is_some(),
        Source::Kugou => {
            let kugoo = get(&map, &["KuGoo", "kugou", "Kugou"]).unwrap_or("");
            let compound = parse_kugoo_compound(kugoo);
            let userid = get(&map, &["userid", "UserId", "KugooID", "kugouID"])
                .or_else(|| compound.get("KugooID").map(|s| s.as_str()))
                .or_else(|| compound.get("userid").map(|s| s.as_str()))
                .unwrap_or("");
            let token = get(&map, &["token", "Token", "t", "T"])
                .or_else(|| compound.get("t").map(|s| s.as_str()))
                .or_else(|| compound.get("token").map(|s| s.as_str()))
                .unwrap_or("");
            // `kugou-api.js:650-651`: a userid (not "0") or a `KuGoo`
            // compound means signed in; the token is only needed to play.
            (!userid.is_empty() && userid != "0") || !kugoo.is_empty()
        }
        Source::Qishui => ["sessionid", "sessionid_ss", "sid_guard", "sid_tt"]
            .iter()
            .any(|k| map.contains_key(*k)),
    }
}

/// True when the cookie carries the playback ticket a platform needs beyond
/// the web login (QQ `qm_keyst`, Kugou userid+token). Mirrors the
/// `playbackReady` rules in [`provider_status`] without any network I/O.
pub fn cookie_playback_ready(source: Source, header: &str) -> bool {
    let map = parse_cookie(header);
    match source {
        Source::Qq => qq_uin(&map).is_some() && qq_playback_key(&map).is_some(),
        Source::Kugou => {
            let kugoo = get(&map, &["KuGoo", "kugou", "Kugou"]).unwrap_or("");
            let compound = parse_kugoo_compound(kugoo);
            let userid = get(&map, &["userid", "UserId", "KugooID", "kugouID"])
                .or_else(|| compound.get("KugooID").map(|s| s.as_str()))
                .or_else(|| compound.get("userid").map(|s| s.as_str()))
                .unwrap_or("");
            let token = get(&map, &["token", "Token", "t", "T"])
                .or_else(|| compound.get("t").map(|s| s.as_str()))
                .or_else(|| compound.get("token").map(|s| s.as_str()))
                .unwrap_or("");
            !userid.is_empty() && userid != "0" && !token.is_empty()
        }
        _ => cookie_logged_in(source, header),
    }
}

/// Parses whatever profile data the cookie carries, then (QQ) probes the
/// public profile endpoint for nickname/avatar.
pub async fn provider_status(http: &reqwest::Client, source: Source) -> ProviderLoginStatus {
    let mut status = ProviderLoginStatus::new(source);
    let Some(header) = load_provider_cookie(source) else {
        status.message = "未登录".to_string();
        return status;
    };
    status.has_cookie = true;
    status.logged_in = cookie_logged_in(source, &header);
    let map = parse_cookie(&header);
    match source {
        Source::Netease => {
            status.playback_ready = status.logged_in;
            status.nickname = "网易云用户".to_string();
        }
        Source::Qq => {
            let uin = qq_uin(&map).unwrap_or("").to_string();
            status.user_id = uin
                .trim_start_matches('o')
                .trim_start_matches('0')
                .to_string();
            // `desktop/main.js:2384-2393`: only qm_keyst/qqmusic_key/
            // music_key/wxskey unlock playback; p_skey is a web-login key.
            status.playback_ready = qq_uin(&map).is_some() && qq_playback_key(&map).is_some();
            status.nickname = if status.user_id.is_empty() {
                "QQ 音乐用户".to_string()
            } else {
                format!("QQ {}", status.user_id)
            };
            if status.logged_in {
                match qq_profile(http, &header, &status.user_id).await {
                    Ok((nick, avatar)) => {
                        if !nick.is_empty() {
                            status.nickname = nick;
                        }
                        status.avatar = avatar;
                    }
                    Err(err) => tracing::debug!(?err, "qq profile probe failed"),
                }
            }
        }
        Source::Kugou => {
            let kugoo = get(&map, &["KuGoo", "kugou", "Kugou"]).unwrap_or("");
            let compound = parse_kugoo_compound(kugoo);
            status.user_id = get(&map, &["userid", "UserId", "KugooID", "kugouID"])
                .or_else(|| compound.get("KugooID").map(|s| s.as_str()))
                .unwrap_or("")
                .to_string();
            status.nickname = compound
                .get("NickName")
                .or_else(|| compound.get("nickname"))
                .cloned()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    if status.user_id.is_empty() {
                        "酷狗音乐用户".to_string()
                    } else {
                        format!("酷狗 {}", status.user_id)
                    }
                });
            status.avatar = compound
                .get("Pic")
                .or_else(|| compound.get("pic"))
                .cloned()
                .unwrap_or_default();
            let token = get(&map, &["token", "Token", "t", "T"])
                .or_else(|| compound.get("t").map(|s| s.as_str()))
                .unwrap_or("");
            // `kugou-api.js:650-651`: playback needs userid + token.
            let userid_ok = !status.user_id.is_empty() && status.user_id != "0";
            status.playback_ready = userid_ok && !token.is_empty();
        }
        Source::Qishui => {
            status.nickname = "汽水音乐用户".to_string();
            status.playback_ready = status.logged_in;
        }
    }
    status.authorization_incomplete = status.logged_in && !status.playback_ready;
    if !status.logged_in {
        status.message = "Cookie 无效或已过期".to_string();
    } else if status.authorization_incomplete {
        status.message = "网页登录已同步，播放授权尚未完成，请重新打开官方登录窗口".to_string();
    }
    status
}

/// `getQQLoginInfo` (`server.js:2770`): the public profile endpoint returns
/// `nick`/`figureurl_qq_1`; failures keep the cookie-derived name.
async fn qq_profile(http: &reqwest::Client, cookie: &str, uin: &str) -> Result<(String, String)> {
    if uin.is_empty() {
        return Err(anyhow!("missing uin"));
    }
    let url = format!(
        "https://c.y.qq.com/rsc/fcgi-bin/fcg_get_profile_homepage.fcg?cid=205360838&userid={uin}\
         &reqfrom=1&g_tk=5381&loginUin={uin}&hostUin=0&format=json&inCharset=utf8\
         &outCharset=utf-8&notice=0&platform=yqq.json&needNewCode=0"
    );
    let text = http
        .get(url)
        .header(USER_AGENT, "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0 Safari/537.36")
        .header(REFERER, "https://y.qq.com/")
        .header("Cookie", cookie)
        .timeout(std::time::Duration::from_secs(8))
        .send()
        .await?
        .text()
        .await?;
    let json: Value = serde_json::from_str(&text)?;
    let nick = json
        .pointer("/data/nick")
        .or_else(|| json.pointer("/data/nickname"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let avatar = json
        .pointer("/data/headurl")
        .or_else(|| json.pointer("/data/figureurl_qq_1"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    Ok((nick, avatar))
}
