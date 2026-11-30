//! Qishui music provider.
//!
//! Public catalogue search / covers use the api-vehicle bridge from the
//! original `qishui-api.js`. Playback needs a logged-in web session: the
//! original Electron app called the Luna PC API with the SodaMusic cookie,
//! then decrypted the returned MP4 with the bundled `qishui-audio-decryptor`
//! (see [`crate::qishui_audio`]). The signed-session capture lives behind the
//! `qishui-browser` feature in [`crate::qishui_browser`]; without a session,
//! Qishui playback falls back to a same-title NetEase match in the worker.
//!
//! The Luna PC endpoints themselves are authenticated only by the session
//! cookie (the `a_bogus`/`msToken` anti-crawl signing in the original app was
//! needed for the Passport login endpoints, handled by the browser module).

#![allow(dead_code)]

use anyhow::{anyhow, bail, Context, Result};
use reqwest::header::{ACCEPT, REFERER, USER_AGENT};
#[cfg(feature = "qishui-browser")]
use reqwest::header::{CONTENT_TYPE, COOKIE};
use serde_json::Value;

use crate::qishui_audio::DecryptedAudio;

const SEARCH_URL: &str = "https://api-vehicle.volcengine.com/v2/search/type";
const UA: &str = "Mineradio/2.1.0 (Qishui public catalog bridge)";

/// User agent of the official SodaMusic web player (`QISHUI_WEB_UA` in
/// `qishui-api.js`).
pub(crate) const QISHUI_WEB_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) SodaMusic/3.1.0 Chrome/136.0.7103.59 Electron/36.4.0-rs.22.release.main.1 TTElectron/36.4.0-rs.22.release.main.1 Safari/537.36";
/// User agent of the Luna PC app, required by `/luna/pc/*`
/// (`QISHUI_PC_APP_UA` in `qishui-api.js`).
pub(crate) const QISHUI_PC_APP_UA: &str = "LunaPC/3.3.0(359450208)";
/// PC API base (`QISHUI_WEB_PC_API_BASE` in `qishui-api.js`).
pub(crate) const QISHUI_PC_API_BASE: &str = "https://api.qishui.com";

#[derive(Clone, Debug)]
pub struct QishuiTrack {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_secs: u32,
    pub cover_url: Option<String>,
}

/// One candidate audio stream extracted from `/luna/pc/track_v2`, mirroring
/// the objects built by `qishuiStreamFromObject` in `qishui-api.js`.
#[derive(Clone, Debug, Default)]
pub struct QishuiStream {
    pub url: String,
    /// De-obfuscation token (`spade_a`); empty when the stream is plain.
    pub auth: String,
    pub size: u64,
    pub format: String,
    /// Raw bitrate as returned by the API (bits per second); the ranking
    /// helpers normalize to kbps exactly like `qishuiNormalizeBitrateKbps`.
    pub bitrate: u64,
    pub quality: String,
    pub duration: u64,
    /// Lowest membership tier allowed to play this stream: `free`, `vip` or
    /// `svip` (port of `qishuiStreamRequiredTier`).
    pub required_tier: String,
    /// True when the stream duration is shorter than the track (trial clip).
    pub trial: bool,
}

impl QishuiStream {
    /// Stream URL with the `#auth=` decryption fragment appended (port of
    /// `qishuiUrlWithAuth`).
    pub fn url_with_auth(&self) -> String {
        url_with_auth(&self.url, &self.auth)
    }

    /// UI playback level, port of `qishuiPlaybackLevel`.
    pub fn level(&self) -> &'static str {
        playback_level(&self.quality, &self.format, self.bitrate)
    }
}

/// Account membership as far as the PC API exposes it (port of the explicit
/// positive signals in `qishuiMembershipFromData`). `known == false` means the
/// account tier could not be verified and only `free` streams may play.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct QishuiMembership {
    pub known: bool,
    pub is_vip: bool,
    pub is_svip: bool,
}

pub struct QishuiProvider {
    http: reqwest::Client,
}

impl QishuiProvider {
    pub fn new() -> Self {
        Self {
            http: reqwest::Client::new(),
        }
    }

    pub async fn search(&self, keywords: &str, limit: u32) -> Result<Vec<QishuiTrack>> {
        let request_limit = (limit.saturating_mul(3)).max(36).min(100);
        let resp = self
            .http
            .get(SEARCH_URL)
            .query(&[
                ("keyword", keywords.to_string()),
                ("search_type", "music".to_string()),
                ("limit", request_limit.to_string()),
                ("real_offset", "0".to_string()),
                ("search_source", "qishui".to_string()),
            ])
            .header(USER_AGENT, UA)
            .header(ACCEPT, "application/json,text/plain,*/*")
            .send()
            .await
            .context("Qishui public search request")?;
        let json: Value = resp.json().await.context("Qishui public search JSON")?;
        let list = json
            .pointer("/data/list")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut out = Vec::new();
        for (idx, item) in list.iter().enumerate() {
            if let Some(track) = map_item(item, idx, keywords) {
                out.push(track);
                if out.len() >= limit as usize {
                    break;
                }
            }
        }
        Ok(out)
    }

    /// Fetch a Qishui stream URL that carries `#auth=<spade_a>` and decrypt
    /// it. Port of `getQishuiDecryptedAudio` in `server.js`.
    ///
    /// This is public so a future session-backed play path can call it
    /// directly; the worker uses it from the `qishui-browser` play branch.
    pub async fn download_decrypted(&self, url_with_auth: &str) -> Result<DecryptedAudio> {
        let (clean_url, auth) = split_auth_url(url_with_auth);
        let Some(auth) = auth.filter(|auth| !auth.is_empty()) else {
            bail!("汽水音频缺少 #auth 解密参数");
        };
        let resp = self
            .http
            .get(&clean_url)
            .header(USER_AGENT, QISHUI_WEB_UA)
            .header(REFERER, "https://www.qishui.com/")
            .send()
            .await
            .context("Qishui encrypted audio request")?
            .error_for_status()
            .context("Qishui encrypted audio HTTP status")?;
        let bytes = resp.bytes().await.context("Qishui encrypted audio body")?;
        crate::qishui_audio::decrypt_track(&bytes, &auth).context("汽水音频解密失败")
    }

    /// Resolve a playable stream from a captured web session via the Luna PC
    /// `track_v2` API, mirroring `handleQishuiSongUrl` in `qishui-api.js`.
    #[cfg(feature = "qishui-browser")]
    pub async fn session_song_url(
        &self,
        track_id: &str,
        session: &crate::qishui_browser::QishuiSession,
    ) -> Result<QishuiStream> {
        let cookie = session.cookies.trim();
        if cookie.is_empty() {
            bail!("汽水音乐会话缺少 Cookie");
        }
        if !cookie_has_login(cookie) {
            bail!("汽水音乐会话未登录，请先完成扫码登录");
        }
        let payload = self.fetch_pc_track_v2(track_id, cookie).await?;
        let collected = collect_track_v2_streams(&payload);
        let mut streams = collected.streams;
        if collected.player_info_url.starts_with("http") {
            match self
                .fetch_player_info(&collected.player_info_url, cookie)
                .await
            {
                Ok(mut extra) => streams.append(&mut extra),
                Err(err) => tracing::warn!(?err, "qishui player_info fetch failed"),
            }
        }
        let mut membership = membership_from_payload(&payload);
        if !membership.known {
            membership = self.fetch_membership(cookie).await;
        }
        let mut best = best_stream_for_membership(&streams, membership)
            .or_else(|| best_stream_for_membership(&collected.fallback_streams, membership))
            .ok_or_else(|| {
                anyhow!(
                    "Qishui did not return a playable audio source (membership known={})",
                    membership.known
                )
            })?;
        best.trial = is_trial_stream(&best, collected.track_duration_secs);
        Ok(best)
    }

    /// Port of `fetchQishuiPcTrackV2`: POST first, then GET.
    #[cfg(feature = "qishui-browser")]
    async fn fetch_pc_track_v2(&self, track_id: &str, cookie: &str) -> Result<Value> {
        let url = format!(
            "{QISHUI_PC_API_BASE}/luna/pc/track_v2?{}",
            pc_app_query(&[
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
        let post_result: Result<Value> = async {
            let resp = apply_pc_headers(self.http.post(&url), cookie)
                .header(CONTENT_TYPE, "application/json; charset=utf-8")
                .body(body)
                .send()
                .await
                .context("Qishui PC track_v2 POST")?;
            let status = resp.status();
            let json: Value = resp.json().await.context("Qishui PC track_v2 POST JSON")?;
            if !status.is_success() {
                bail!("Qishui PC track_v2 POST HTTP {status}");
            }
            if let Some(err) = pc_status_error(&json) {
                return Err(err);
            }
            Ok(json)
        }
        .await;
        match post_result {
            Ok(json) => return Ok(json),
            Err(err) => tracing::warn!(?err, "qishui track_v2 POST failed; trying GET"),
        }
        let resp = apply_pc_headers(self.http.get(&url), cookie)
            .send()
            .await
            .context("Qishui PC track_v2 GET")?;
        let status = resp.status();
        let json: Value = resp.json().await.context("Qishui PC track_v2 GET JSON")?;
        if !status.is_success() {
            bail!("Qishui PC track_v2 GET HTTP {status}");
        }
        if let Some(err) = pc_status_error(&json) {
            return Err(err);
        }
        Ok(json)
    }

    /// Port of `fetchQishuiPlayerInfo`: an absolute `url_player_info` endpoint
    /// returning `PlayInfoList` entries.
    #[cfg(feature = "qishui-browser")]
    async fn fetch_player_info(&self, url: &str, cookie: &str) -> Result<Vec<QishuiStream>> {
        let resp = self
            .http
            .get(url)
            .header(ACCEPT, "application/json,text/plain,*/*")
            .header(USER_AGENT, QISHUI_WEB_UA)
            .header(REFERER, "https://api.qishui.com/")
            .header(COOKIE, cookie)
            .send()
            .await
            .context("Qishui player_info request")?
            .error_for_status()
            .context("Qishui player_info HTTP status")?;
        let json: Value = resp.json().await.context("Qishui player_info JSON")?;
        Ok(streams_from_player_info(&json))
    }

    /// Probe `/luna/pc/me` for the account tier. Failures leave the
    /// membership unknown so only free streams are allowed.
    #[cfg(feature = "qishui-browser")]
    async fn fetch_membership(&self, cookie: &str) -> QishuiMembership {
        let url = format!("{QISHUI_PC_API_BASE}/luna/pc/me?{}", pc_app_query(&[]));
        let result: Result<Value> = async {
            let resp = apply_pc_headers(self.http.get(&url), cookie)
                .send()
                .await
                .context("Qishui PC me request")?;
            let status = resp.status();
            let json: Value = resp.json().await.context("Qishui PC me JSON")?;
            if !status.is_success() {
                bail!("Qishui PC me HTTP {status}");
            }
            Ok(json)
        }
        .await;
        match result {
            Ok(json) => {
                let data = json
                    .get("data")
                    .filter(|value| value.is_object())
                    .cloned()
                    .unwrap_or(json);
                scan_membership(&data).unwrap_or_default()
            }
            Err(err) => {
                tracing::warn!(?err, "qishui membership probe failed");
                QishuiMembership::default()
            }
        }
    }
}

impl Default for QishuiProvider {
    fn default() -> Self {
        Self::new()
    }
}

/// `true` when the cookie header carries one of the Douyin Passport login
/// cookies (port of `qishuiCookieHasLogin`).
pub fn cookie_has_login(cookie: &str) -> bool {
    const NAMES: [&str; 6] = [
        "sessionid",
        "sessionid_ss",
        "sid_guard",
        "sid_tt",
        "uid_tt",
        "uid_tt_ss",
    ];
    cookie.split(';').any(|part| {
        let Some((name, value)) = part.split_once('=') else {
            return false;
        };
        !value.trim().is_empty()
            && NAMES
                .iter()
                .any(|candidate| name.trim().eq_ignore_ascii_case(candidate))
    })
}

/// Split `url#auth=<token>` into the fetchable URL and the decoded token
/// (port of `qishuiAudioAuthFromUrl` in `server.js`).
pub fn split_auth_url(url: &str) -> (String, Option<String>) {
    match url.find("#auth=") {
        Some(index) => {
            let auth = percent_decode(&url[index + 6..]);
            (url[..index].to_string(), Some(auth))
        }
        None => (url.to_string(), None),
    }
}

/// Append `#auth=<token>` unless it is already present (port of
/// `qishuiUrlWithAuth`).
pub fn url_with_auth(url: &str, auth: &str) -> String {
    if url.is_empty() || auth.is_empty() || url.contains("#auth=") {
        return url.to_string();
    }
    format!("{url}#auth={}", percent_encode_component(auth))
}

/// `encodeURIComponent` (all ASCII unreserved bytes pass through).
fn percent_encode_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        let keep = byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')'
            );
        if keep {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push_str(&format!("{byte:02X}"));
        }
    }
    out
}

/// `decodeURIComponent` with the JS `try/catch` fallback of keeping the raw
/// text when decoding fails.
fn percent_decode(input: &str) -> String {
    if !input.contains('%') {
        return input.to_string();
    }
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let hi = (bytes[index + 1] as char).to_digit(16);
            let lo = (bytes[index + 2] as char).to_digit(16);
            if let (Some(hi), Some(lo)) = (hi, lo) {
                out.push((hi * 16 + lo) as u8);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| input.to_string())
}

/// Port of `qishuiPcAppParams`: the only parameters the PC API needs
/// (device identity, app version, region). Empty values are dropped when the
/// query string is built, exactly like `urlWithParams`.
pub(crate) fn pc_app_params() -> Vec<(&'static str, String)> {
    let now = now_ms();
    let device_id = now.to_string();
    vec![
        ("aid", "386088".to_string()),
        ("app_name", "luna_pc".to_string()),
        ("region", "cn".to_string()),
        ("geo_region", "cn".to_string()),
        ("os_region", "cn".to_string()),
        ("sim_region", String::new()),
        ("device_id", device_id.clone()),
        ("cdid", String::new()),
        ("iid", (now + 1).to_string()),
        ("version_name", "3.3.0".to_string()),
        ("version_code", "30030000".to_string()),
        ("channel", "official".to_string()),
        ("build_mode", "master".to_string()),
        ("network_carrier", String::new()),
        ("ac", "wifi".to_string()),
        ("tz_name", "Asia/Shanghai".to_string()),
        ("resolution", String::new()),
        ("device_platform", "windows".to_string()),
        ("device_type", "Windows".to_string()),
        ("os_version", "Windows 11".to_string()),
        ("fp", device_id),
    ]
}

/// Builds a PC API query string with `pc_app_params` plus `extra`.
pub(crate) fn pc_app_query(extra: &[(&str, String)]) -> String {
    let mut pairs: Vec<(String, String)> = pc_app_params()
        .into_iter()
        .map(|(key, value)| (key.to_string(), value))
        .collect();
    for (key, value) in extra {
        pairs.push(((*key).to_string(), value.clone()));
    }
    pairs
        .into_iter()
        .filter(|(_, value)| !value.is_empty())
        .map(|(key, value)| {
            format!(
                "{}={}",
                percent_encode_component(&key),
                percent_encode_component(&value)
            )
        })
        .collect::<Vec<_>>()
        .join("&")
}

#[cfg(feature = "qishui-browser")]
fn apply_pc_headers(request: reqwest::RequestBuilder, cookie: &str) -> reqwest::RequestBuilder {
    request
        .header(ACCEPT, "application/json,text/plain,*/*")
        .header(USER_AGENT, QISHUI_PC_APP_UA)
        .header(REFERER, "https://www.qishui.com/")
        .header("x-luna-background-type", "foreground")
        .header("x-luna-is-background-req", "0")
        .header("x-luna-is-local-user", "1")
        .header(COOKIE, cookie)
}

/// Port of `qishuiPcStatusError`: a non-zero `status_code`/`error_code` is an
/// API-level error even when the HTTP request succeeded.
pub(crate) fn pc_status_error(payload: &Value) -> Option<anyhow::Error> {
    let code = payload
        .get("status_code")
        .or_else(|| payload.get("error_code"))
        .map(value_as_number)
        .unwrap_or(0.0);
    if !code.is_finite() || code == 0.0 {
        return None;
    }
    let message = payload
        .pointer("/status_info/status_msg")
        .and_then(Value::as_str)
        .or_else(|| payload.get("message").and_then(Value::as_str))
        .or_else(|| payload.get("status_msg").and_then(Value::as_str))
        .unwrap_or("QISHUI_PC_API_ERROR");
    Some(anyhow!("{message}（code={}）", code as i64))
}

fn map_item(raw: &Value, _index: usize, _query: &str) -> Option<QishuiTrack> {
    let id = text(raw, &["item_id", "id", "song_id", "music_id"])?;
    let title = text(raw, &["title", "name", "song_name"])?;
    if id.is_empty() || title.is_empty() {
        return None;
    }
    let artist = raw
        .pointer("/author_info/name")
        .and_then(Value::as_str)
        .or_else(|| raw.pointer("/author/name").and_then(Value::as_str))
        .or_else(|| raw.get("author_name").and_then(Value::as_str))
        .or_else(|| raw.get("artist_name").and_then(Value::as_str))
        .or_else(|| raw.get("singer").and_then(Value::as_str))
        .unwrap_or("")
        .to_string();
    let album = raw
        .pointer("/album_info/name")
        .and_then(Value::as_str)
        .or_else(|| raw.get("album_name").and_then(Value::as_str))
        .unwrap_or("")
        .to_string();
    let duration_raw = raw
        .get("duration")
        .and_then(Value::as_f64)
        .or_else(|| raw.get("duration_ms").and_then(Value::as_f64))
        .unwrap_or(0.0);
    let duration_secs = if duration_raw > 10_000.0 {
        (duration_raw / 1000.0).round() as u32
    } else {
        duration_raw.round() as u32
    };
    let cover_url = raw
        .get("cover_url")
        .and_then(Value::as_str)
        .or_else(|| raw.get("cover").and_then(Value::as_str))
        .or_else(|| raw.get("artwork").and_then(Value::as_str))
        .or_else(|| raw.pointer("/album_info/cover_url").and_then(Value::as_str))
        .map(|s| s.to_string());
    Some(QishuiTrack {
        id,
        title,
        artist,
        album,
        duration_secs,
        cover_url,
    })
}

fn text(raw: &Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| {
        raw.get(*key)
            .and_then(Value::as_str)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    })
}

/// JS `normalizeText`: collapse whitespace and trim, stringifying scalars.
fn normalize_text_value(value: &Value) -> String {
    let raw = match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        Value::Bool(flag) => flag.to_string(),
        _ => return String::new(),
    };
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Port of `qishuiObjectString`: first non-empty scalar string among `keys`,
/// unwrapping one level of array.
fn object_string(value: &Value, keys: &[&str]) -> String {
    let Some(object) = value.as_object() else {
        return String::new();
    };
    for key in keys {
        let Some(item) = object.get(*key) else {
            continue;
        };
        if item.is_null() {
            continue;
        }
        if let Some(items) = item.as_array() {
            if let Some(text) = items
                .iter()
                .map(normalize_text_value)
                .find(|text| !text.is_empty())
            {
                return text;
            }
            continue;
        }
        if item.is_object() {
            continue;
        }
        let text = normalize_text_value(item);
        if !text.is_empty() {
            return text;
        }
    }
    String::new()
}

/// Port of `qishuiObjectNumber`.
fn object_number(value: &Value, keys: &[&str]) -> f64 {
    object_string(value, keys).parse::<f64>().unwrap_or(0.0)
}

fn optional_object_string(value: Option<&Value>, keys: &[&str]) -> String {
    value.map(|value| object_string(value, keys)).unwrap_or_default()
}

fn optional_object_number(value: Option<&Value>, keys: &[&str]) -> f64 {
    value.map(|value| object_number(value, keys)).unwrap_or(0.0)
}

/// Port of `pickObject`: first object-typed member among `keys`.
fn pick_object<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    keys.iter()
        .find_map(|key| value.get(*key).filter(|item| item.is_object()))
}

/// Port of `pickArray`: first array-typed member among `keys`.
fn pick_array<'a>(value: &'a Value, keys: &[&str]) -> &'a [Value] {
    for key in keys {
        if let Some(items) = value.get(*key).and_then(Value::as_array) {
            return items;
        }
    }
    &[]
}

/// JS `a || b` for the `video_model` object-or-string fields.
fn first_non_empty<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    for key in keys {
        if let Some(item) = value.get(*key) {
            let empty = match item {
                Value::Null => true,
                Value::String(text) => text.is_empty(),
                Value::Array(items) => items.is_empty(),
                _ => false,
            };
            if !empty {
                return Some(item);
            }
        }
    }
    None
}

/// JS `Number(value)` for JSON values.
fn value_as_number(value: &Value) -> f64 {
    match value {
        Value::Number(number) => number.as_f64().unwrap_or(0.0),
        Value::Bool(flag) => {
            if *flag {
                1.0
            } else {
                0.0
            }
        }
        Value::String(text) => text.trim().parse::<f64>().unwrap_or(0.0),
        _ => 0.0,
    }
}

/// Port of `qishuiMaybeParseJson`: video model payloads are JSON encoded up
/// to three times.
fn maybe_parse_json(value: &Value) -> Value {
    let mut current = value.clone();
    for _ in 0..3 {
        let Some(text) = current.as_str() else {
            break;
        };
        let trimmed = text.trim();
        if trimmed.is_empty() {
            break;
        }
        let Ok(parsed) = serde_json::from_str::<Value>(trimmed) else {
            break;
        };
        current = parsed;
    }
    current
}

/// Port of `qishuiVideoModelPlayAuth`: the `encrypt_info.spade_a` token.
fn video_model_play_auth(value: &Value) -> String {
    let Some(child) = pick_object(value, &["encrypt_info", "EncryptInfo", "encryptInfo"]) else {
        return String::new();
    };
    object_string(child, &["spade_a", "SpadeA", "spadeA", "play_auth", "PlayAuth"])
}

/// Port of `qishuiVideoModelQualityHint`.
fn quality_hint(key: &str) -> String {
    let normalized: String = key
        .to_lowercase()
        .chars()
        .filter(|ch| !matches!(ch, '-' | '_' | ' '))
        .collect();
    if normalized.is_empty() {
        return String::new();
    }
    const TOKENS: [&str; 8] = [
        "hires",
        "lossless",
        "sq",
        "flac",
        "highest",
        "higher",
        "standard",
        "normal",
    ];
    TOKENS
        .iter()
        .find(|token| normalized.contains(*token))
        .map(|token| (*token).to_string())
        .unwrap_or_default()
}

/// Port of `qishuiNormalizeDurationSeconds`.
fn normalize_duration(value: f64) -> u64 {
    if !value.is_finite() || value <= 0.0 {
        return 0;
    }
    let seconds = if value > 1000.0 {
        (value / 1000.0).round()
    } else {
        value.round()
    };
    seconds.max(0.0) as u64
}

/// Port of `qishuiNormalizeBitrateKbps`.
fn normalize_bitrate_kbps(value: u64) -> u64 {
    if value == 0 {
        0
    } else if value > 1000 {
        (value as f64 / 1000.0).round() as u64
    } else {
        value
    }
}

/// Port of `qishuiBitrateFromUrl`: `?br=`-style parameters or a
/// `320k`/`320kbps` path token.
fn bitrate_from_url(url: &str) -> u64 {
    if url.is_empty() {
        return 0;
    }
    if let Some((_, query)) = url.split_once('?') {
        for pair in query.split('&') {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            if matches!(key, "br" | "bitrate" | "bit_rate" | "real_bitrate") {
                if let Ok(number) = value.parse::<f64>() {
                    if number.is_finite() && number > 0.0 {
                        return number as u64;
                    }
                }
            }
        }
    }
    let bytes = url.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if !bytes[index].is_ascii_digit() {
            index += 1;
            continue;
        }
        let start = index;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
        }
        let digits_len = index - start;
        if !(2..=4).contains(&digits_len) || index >= bytes.len() {
            continue;
        }
        if bytes[index] != b'k' && bytes[index] != b'K' {
            continue;
        }
        let previous_ok = start == 0 || matches!(bytes[start - 1], b'/' | b'_' | b'.' | b'-');
        if !previous_ok {
            continue;
        }
        let kbps = bytes.len() >= index + 4 && bytes[index..index + 4].eq_ignore_ascii_case(b"kbps");
        let after = if kbps { index + 4 } else { index + 1 };
        let next_ok = after >= bytes.len() || matches!(bytes[after], b'/' | b'_' | b'.' | b'-');
        if !next_ok {
            continue;
        }
        if let Ok(number) = url[start..index].parse::<u64>() {
            if number > 0 {
                return number;
            }
        }
    }
    0
}

/// Port of `qishuiBitrateFromSize`.
fn bitrate_from_size(size: u64, duration_secs: u64) -> u64 {
    if size == 0 || duration_secs == 0 {
        return 0;
    }
    let bitrate = (size as f64 * 8.0 / duration_secs as f64).round();
    if (32_000.0..=12_000_000.0).contains(&bitrate) {
        bitrate as u64
    } else {
        0
    }
}

/// Port of `qishuiStreamUrlFrom`: direct URL keys, then backup URLs.
fn stream_url_from(value: &Value) -> String {
    let direct = object_string(
        value,
        &[
            "main_play_url",
            "MainPlayUrl",
            "main_url",
            "MainUrl",
            "url",
            "URL",
            "play_url",
            "PlayURL",
            "playable_url",
            "PlayableUrl",
            "playableUrl",
        ],
    );
    if !direct.is_empty() {
        return direct;
    }
    let backup = object_string(
        value,
        &[
            "backup_play_url",
            "BackupPlayUrl",
            "backup_url",
            "BackupUrl",
            "backup_url_1",
            "backup_url_2",
            "backup_url_3",
        ],
    );
    if !backup.is_empty() {
        return backup;
    }
    for key in ["backup_urls", "backupUrls", "url_list", "UrlList"] {
        if let Some(item) = value.get(key) {
            let found = first_url(item);
            if !found.is_empty() {
                return found;
            }
        }
    }
    String::new()
}

/// Port of `firstUrl`.
fn first_url(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Array(items) => items
            .iter()
            .map(first_url)
            .find(|item| !item.is_empty())
            .unwrap_or_default(),
        Value::Object(map) => {
            for key in [
                "url_list",
                "urls",
                "url",
                "uri",
                "main_url",
                "cover_url",
                "download_url",
            ] {
                if let Some(item) = map.get(key) {
                    let found = first_url(item);
                    if !found.is_empty() {
                        return found;
                    }
                }
            }
            String::new()
        }
        _ => String::new(),
    }
}

/// Inherited fields passed down `qishuiCollectVideoModelStreams`.
#[derive(Clone, Debug, Default)]
struct StreamInherited {
    auth: String,
    duration: u64,
    key_hint: String,
}

/// Port of `qishuiStreamFromObject`.
fn stream_from_object(value: &Value, inherited: &StreamInherited) -> Option<QishuiStream> {
    if !value.is_object() {
        return None;
    }
    let url = stream_url_from(value);
    if url.is_empty() {
        return None;
    }
    let meta = pick_object(value, &["video_meta", "VideoMeta", "meta", "Meta"]);
    let raw_size = {
        let own = object_number(
            value,
            &["size", "Size", "file_size", "FileSize", "data_size", "DataSize"],
        );
        if own != 0.0 {
            own
        } else {
            optional_object_number(meta, &["size", "Size", "file_size", "FileSize"])
        }
    };
    let size = raw_size.max(0.0) as u64;
    let duration = {
        let own = object_number(value, &["duration", "Duration"]);
        if own != 0.0 {
            normalize_duration(own)
        } else {
            inherited.duration
        }
    };
    let raw_bitrate = {
        let own = object_number(
            value,
            &[
                "bitrate",
                "Bitrate",
                "real_bitrate",
                "RealBitrate",
                "br",
                "BR",
                "bit_rate",
                "BitRate",
            ],
        );
        if own != 0.0 {
            own
        } else {
            let from_meta = optional_object_number(
                meta,
                &[
                    "bitrate",
                    "Bitrate",
                    "real_bitrate",
                    "RealBitrate",
                    "bit_rate",
                    "BitRate",
                ],
            );
            if from_meta != 0.0 {
                from_meta
            } else {
                let from_url = bitrate_from_url(&url);
                if from_url != 0 {
                    from_url as f64
                } else {
                    bitrate_from_size(size, duration) as f64
                }
            }
        }
    };
    let bitrate = raw_bitrate.max(0.0) as u64;
    let auth = {
        let direct = object_string(value, &["play_auth", "PlayAuth", "spade_a", "SpadeA"]);
        if !direct.is_empty() {
            direct
        } else {
            let model = video_model_play_auth(value);
            if !model.is_empty() {
                model
            } else {
                inherited.auth.clone()
            }
        }
    };
    let format = {
        let direct = object_string(
            value,
            &["format", "Format", "vtype", "VType", "file_format", "FileFormat"],
        );
        if !direct.is_empty() {
            direct
        } else {
            optional_object_string(meta, &["format", "Format", "vtype", "VType", "codec_type", "CodecType"])
        }
    };
    let quality = {
        let direct = object_string(
            value,
            &[
                "quality",
                "Quality",
                "definition",
                "Definition",
                "quality_type",
                "QualityType",
            ],
        );
        if !direct.is_empty() {
            direct
        } else {
            let gear = object_string(value, &["gear_des_key", "GearDesKey"]);
            let hint = if !gear.is_empty() {
                gear
            } else {
                inherited.key_hint.clone()
            };
            quality_hint(&hint)
        }
    };
    let required_tier = stream_required_tier(&quality, &format, bitrate);
    Some(QishuiStream {
        url,
        auth,
        size,
        format,
        bitrate,
        quality,
        duration,
        required_tier,
        trial: false,
    })
}

/// Port of `qishuiCollectVideoModelStreams`: recursive scan of an embedded
/// `video_model` blob, inheriting `spade_a` and duration from parents.
fn collect_video_model_streams(
    value: &Value,
    key_hint: &str,
    inherited: &StreamInherited,
    out: &mut Vec<QishuiStream>,
) {
    let parsed = maybe_parse_json(value);
    match &parsed {
        Value::Array(items) => {
            for item in items {
                collect_video_model_streams(item, key_hint, inherited, out);
            }
        }
        Value::Object(map) => {
            let own_auth = {
                let auth = video_model_play_auth(&parsed);
                if auth.is_empty() {
                    inherited.auth.clone()
                } else {
                    auth
                }
            };
            let own_duration = {
                let duration = normalize_duration(object_number(
                    &parsed,
                    &["video_duration", "duration", "Duration"],
                ));
                if duration == 0 {
                    inherited.duration
                } else {
                    duration
                }
            };
            let next = StreamInherited {
                auth: own_auth,
                duration: own_duration,
                key_hint: key_hint.to_string(),
            };
            if let Some(stream) = stream_from_object(&parsed, &next) {
                out.push(stream);
            }
            for (key, child) in map {
                collect_video_model_streams(child, key, &next, out);
            }
        }
        _ => {}
    }
}

/// Streams collected from a `/luna/pc/track_v2` payload (port of
/// `collectQishuiTrackV2Streams`).
#[derive(Clone, Debug, Default)]
pub(crate) struct TrackV2Streams {
    pub streams: Vec<QishuiStream>,
    pub fallback_streams: Vec<QishuiStream>,
    pub player_info_url: String,
    pub track_duration_secs: u64,
}

pub(crate) fn collect_track_v2_streams(payload: &Value) -> TrackV2Streams {
    let data = payload
        .get("data")
        .filter(|value| value.is_object())
        .unwrap_or(payload);
    let track = pick_object(data, &["track", "track_info", "trackInfo"])
        .or_else(|| pick_object(payload, &["track", "track_info", "trackInfo"]));
    let player = pick_object(data, &["track_player", "trackPlayer"])
        .or_else(|| pick_object(payload, &["track_player", "trackPlayer"]))
        .or_else(|| track.and_then(|value| pick_object(value, &["track_player", "trackPlayer"])));
    let audio_info = track
        .and_then(|value| pick_object(value, &["audio_info", "audioInfo"]))
        .or_else(|| pick_object(payload, &["audio_info", "audioInfo"]));

    let mut streams = Vec::new();
    if let Some(info) = audio_info {
        for item in pick_array(info, &["play_info_list", "PlayInfoList", "playInfoList"]) {
            if let Some(stream) = stream_from_object(item, &StreamInherited::default()) {
                streams.push(stream);
            }
        }
    }
    if let Some(model) = player
        .and_then(|value| first_non_empty(value, &["video_model", "VideoModel", "videoModel"]))
        .or_else(|| {
            track.and_then(|value| first_non_empty(value, &["video_model", "VideoModel"]))
        })
    {
        collect_video_model_streams(model, "", &StreamInherited::default(), &mut streams);
    }

    let candidates: [Option<&[Value]>; 3] = [
        track.map(|value| pick_array(value, &["bit_rates", "bitRates"])),
        audio_info.map(|value| pick_array(value, &["bit_rates", "bitRates"])),
        Some(pick_array(payload, &["bit_rates", "bitRates"])),
    ];
    let mut bit_rates: &[Value] = &[];
    for candidate in candidates.into_iter().flatten() {
        if !candidate.is_empty() {
            bit_rates = candidate;
            break;
        }
    }
    let fallback_streams = bit_rates
        .iter()
        .filter_map(|item| stream_from_object(item, &StreamInherited::default()))
        .collect();

    TrackV2Streams {
        streams,
        fallback_streams,
        player_info_url: player
            .map(|value| object_string(value, &["url_player_info", "URLPlayerInfo", "urlPlayerInfo"]))
            .unwrap_or_default(),
        track_duration_secs: track
            .map(|value| normalize_duration(object_number(value, &["duration_ms", "duration"])))
            .unwrap_or(0),
    }
}

/// Port of `fetchQishuiPlayerInfo` parsing: `Result.Data.PlayInfoList`.
pub(crate) fn streams_from_player_info(json: &Value) -> Vec<QishuiStream> {
    let result = pick_object(json, &["Result", "result"]);
    let data = result
        .and_then(|value| pick_object(value, &["Data", "data"]))
        .or_else(|| pick_object(json, &["Data", "data"]));
    let mut list: &[Value] = &[];
    if let Some(data) = data {
        let items = pick_array(data, &["PlayInfoList", "playInfoList", "play_info_list"]);
        if !items.is_empty() {
            list = items;
        }
    }
    if list.is_empty() {
        let items = pick_array(json, &["PlayInfoList"]);
        if !items.is_empty() {
            list = items;
        }
    }
    list.iter()
        .filter_map(|item| stream_from_object(item, &StreamInherited::default()))
        .collect()
}

fn contains_any(text: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| text.contains(needle))
}

/// Port of `qishuiStreamRequiredTier`.
fn stream_required_tier(quality: &str, format: &str, bitrate: u64) -> String {
    let q: String = quality
        .to_lowercase()
        .chars()
        .filter(|ch| !matches!(ch, '-' | '_' | ' '))
        .collect();
    let f = format.to_lowercase();
    let kbps = normalize_bitrate_kbps(bitrate);
    if contains_any(
        &q,
        &[
            "svip",
            "supervip",
            "hires",
            "highres",
            "highresolution",
            "master",
            "atmos",
            "dolby",
            "spatial",
        ],
    ) {
        return "svip".to_string();
    }
    if contains_any(&q, &["lossless", "flac", "sq"])
        || contains_any(&f, &["flac", "alac", "wav"])
        || kbps >= 900
        || contains_any(
            &q,
            &[
                "highest",
                "excellent",
                "superhigh",
                "higher",
                "high",
                "hq",
                "exhigh",
                "320",
            ],
        )
        || kbps > 192
    {
        return "vip".to_string();
    }
    "free".to_string()
}

/// Port of `qishuiQualityRank`.
fn quality_rank(quality: &str, format: &str, bitrate: u64) -> i32 {
    let q: String = quality
        .to_lowercase()
        .chars()
        .filter(|ch| !matches!(ch, '-' | '_' | ' '))
        .collect();
    let f = format.to_lowercase();
    let kbps = normalize_bitrate_kbps(bitrate);
    let lossless_format = contains_any(&f, &["flac", "alac", "wav"]);
    let lossless_label = contains_any(&q, &["lossless", "flac", "sq", "svip"]);
    let hires_label = contains_any(&q, &["hires", "master"]);
    if hires_label && (lossless_format || kbps >= 900) {
        return 110;
    }
    if lossless_label || lossless_format || kbps >= 900 {
        return 100;
    }
    if hires_label {
        return 90;
    }
    if contains_any(&q, &["atmos", "dolby", "spatial"]) {
        return 88;
    }
    if contains_any(&q, &["highest", "excellent", "superhigh", "hq"]) {
        return 80;
    }
    if contains_any(&q, &["higher", "high", "320"]) || kbps >= 320 {
        return 70;
    }
    if contains_any(&q, &["standard", "medium", "normal", "128"]) || kbps >= 128 {
        return 50;
    }
    if contains_any(&q, &["low", "preview"]) {
        return 10;
    }
    if kbps > 0 {
        20
    } else {
        0
    }
}

/// Port of `qishuiPlaybackLevel`.
fn playback_level(quality: &str, format: &str, bitrate: u64) -> &'static str {
    let rank = quality_rank(quality, format, bitrate);
    if rank >= 100 {
        "lossless"
    } else if rank >= 80 {
        "hires"
    } else if rank >= 65 {
        "exhigh"
    } else {
        "standard"
    }
}

/// Port of `qishuiBetterStreamCandidate`.
fn better_stream_candidate(candidate: &QishuiStream, best: Option<&QishuiStream>) -> bool {
    let Some(best) = best else {
        return true;
    };
    let candidate_duration = candidate.duration as i64;
    let best_duration = best.duration as i64;
    if candidate_duration > 0 || best_duration > 0 {
        if candidate_duration > best_duration + 1 {
            return true;
        }
        if best_duration > candidate_duration + 1 {
            return false;
        }
    }
    let candidate_rank = quality_rank(&candidate.quality, &candidate.format, candidate.bitrate);
    let best_rank = quality_rank(&best.quality, &best.format, best.bitrate);
    if candidate_rank != best_rank {
        return candidate_rank > best_rank;
    }
    let candidate_kbps = normalize_bitrate_kbps(candidate.bitrate);
    let best_kbps = normalize_bitrate_kbps(best.bitrate);
    if candidate_kbps != best_kbps {
        return candidate_kbps > best_kbps;
    }
    candidate.size > best.size
}

/// Port of `qishuiBestStreamCandidate`.
fn best_stream_candidate(streams: &[QishuiStream]) -> Option<QishuiStream> {
    let mut best: Option<&QishuiStream> = None;
    for stream in streams.iter().filter(|stream| !stream.url.is_empty()) {
        if better_stream_candidate(stream, best) {
            best = Some(stream);
        }
    }
    best.cloned()
}

fn stream_allowed_for_membership(stream: &QishuiStream, membership: QishuiMembership) -> bool {
    if stream.url.is_empty() {
        return false;
    }
    match stream.required_tier.as_str() {
        "free" => true,
        "vip" => membership.known && membership.is_vip,
        "svip" => membership.known && membership.is_svip,
        _ => false,
    }
}

/// Port of `qishuiBestStreamCandidateForMembership`.
pub(crate) fn best_stream_for_membership(
    streams: &[QishuiStream],
    membership: QishuiMembership,
) -> Option<QishuiStream> {
    let allowed = streams
        .iter()
        .filter(|stream| stream_allowed_for_membership(stream, membership))
        .cloned()
        .collect::<Vec<_>>();
    best_stream_candidate(&allowed)
}

/// Trial detection from `handleQishuiSongUrl`: a stream noticeably shorter
/// than the full track is a preview clip.
pub(crate) fn is_trial_stream(stream: &QishuiStream, full_duration_secs: u64) -> bool {
    stream.duration > 0 && full_duration_secs > 0 && stream.duration + 5 < full_duration_secs
}

/// Port of `qishuiNormalizedFieldKey`.
fn normalized_field_key(value: &str) -> String {
    value
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || ('\u{4e00}'..='\u{9fff}').contains(ch))
        .flat_map(|ch| ch.to_lowercase())
        .collect()
}

/// Port of `qishuiExplicitPositive`.
fn explicit_positive(value: &Value) -> bool {
    match value {
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().map(|number| number > 0.0).unwrap_or(false),
        Value::String(text) => {
            let normalized = text.trim().to_lowercase();
            if normalized.is_empty() {
                return false;
            }
            if normalized
                .chars()
                .all(|ch| ch.is_ascii_digit() || ch == '.')
            {
                return normalized
                    .parse::<f64>()
                    .map(|number| number > 0.0)
                    .unwrap_or(false);
            }
            matches!(
                normalized.as_str(),
                "true"
                    | "yes"
                    | "active"
                    | "valid"
                    | "enabled"
                    | "opened"
                    | "vip"
                    | "svip"
                    | "premium"
                    | "member"
                    | "会员"
                    | "已开通"
                    | "有效"
            )
        }
        _ => false,
    }
}

/// Port of `qishuiMembershipLevelValue`.
fn membership_level_value(value: &Value) -> &'static str {
    let compact: String = normalize_text_value(value)
        .to_lowercase()
        .chars()
        .filter(|ch| !matches!(ch, ' ' | '_' | '-'))
        .collect();
    match compact.as_str() {
        "svip" | "supervip" | "超级会员" | "超级vip" | "豪华会员" => "svip",
        "vip" | "premium" | "member" | "会员" | "普通会员" => "vip",
        _ => "",
    }
}

/// Conservative port of `qishuiMembershipFromData`: any explicit vip/svip
/// signal marks the tier as known; unknown tiers only allow free streams.
pub(crate) fn scan_membership(value: &Value) -> Option<QishuiMembership> {
    fn visit(
        node: &Value,
        depth: usize,
        visited: &mut usize,
        known: &mut bool,
        vip: &mut bool,
        svip: &mut bool,
    ) {
        if depth > 6 || *visited > 600 {
            return;
        }
        *visited += 1;
        match node {
            Value::Array(items) => {
                for item in items.iter().take(120) {
                    visit(item, depth + 1, visited, known, vip, svip);
                }
            }
            Value::Object(map) => {
                for (key, item) in map.iter().take(160) {
                    match normalized_field_key(key).as_str() {
                        "sviptype" | "sviplevel" | "superviptype" | "superviplevel" => {
                            *known = true;
                            if value_as_number(item) > 0.0 {
                                *svip = true;
                                *vip = true;
                            }
                        }
                        "viptype" | "viplevel" | "membertype" | "memberlevel"
                        | "musicviptype" | "musicviplevel" => {
                            *known = true;
                            if value_as_number(item) > 0.0 {
                                *vip = true;
                            }
                        }
                        "issvip" | "issupervip" | "hassvip" | "hassupervip" | "svipactive"
                        | "svipenabled" => {
                            *known = true;
                            if explicit_positive(item) {
                                *svip = true;
                                *vip = true;
                            }
                        }
                        "isvip" | "ismember" | "hasvip" | "hasmembership" | "vipactive"
                        | "vipenabled" => {
                            *known = true;
                            if explicit_positive(item) {
                                *vip = true;
                            }
                        }
                        "viplevelname" | "vipname" | "memberlevelname" | "membername"
                        | "membershiplevel" | "membershiptype" => {
                            *known = true;
                            match membership_level_value(item) {
                                "svip" => {
                                    *svip = true;
                                    *vip = true;
                                }
                                "vip" => {
                                    *vip = true;
                                }
                                _ => {}
                            }
                        }
                        _ => {}
                    }
                    if item.is_object() || item.is_array() {
                        visit(item, depth + 1, visited, known, vip, svip);
                    }
                }
            }
            _ => {}
        }
    }
    let mut known = false;
    let mut vip = false;
    let mut svip = false;
    let mut visited = 0usize;
    visit(value, 0, &mut visited, &mut known, &mut vip, &mut svip);
    if known {
        Some(QishuiMembership {
            known,
            is_vip: vip || svip,
            is_svip: svip,
        })
    } else {
        None
    }
}

/// Port of `qishuiPlaybackMembershipFromPayload`: only the trusted
/// `*_membership` candidates on the payload are consulted.
pub(crate) fn membership_from_payload(payload: &Value) -> QishuiMembership {
    let data = payload
        .get("data")
        .filter(|value| value.is_object())
        .unwrap_or(payload);
    let paths: [&[&str]; 7] = [
        &["user_membership"],
        &["userMembership"],
        &["account_membership"],
        &["accountMembership"],
        &["user", "membership"],
        &["account", "membership"],
        &["me", "membership"],
    ];
    let mut membership = QishuiMembership::default();
    for path in paths {
        let mut node = data;
        let mut valid = true;
        for key in path {
            match node.get(*key) {
                Some(item) if item.is_object() => node = item,
                _ => {
                    valid = false;
                    break;
                }
            }
        }
        if !valid {
            continue;
        }
        if let Some(found) = scan_membership(node) {
            membership.known |= found.known;
            membership.is_vip |= found.is_vip;
            membership.is_svip |= found.is_svip;
        }
    }
    if membership.is_svip {
        membership.is_vip = true;
    }
    membership
}

fn now_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_auth_roundtrip() {
        let url = url_with_auth("https://cdn.example/a.mp4", "abc+/=");
        assert_eq!(url, "https://cdn.example/a.mp4#auth=abc%2B%2F%3D");
        let (clean, auth) = split_auth_url(&url);
        assert_eq!(clean, "https://cdn.example/a.mp4");
        assert_eq!(auth.as_deref(), Some("abc+/="));
        // A URL that already carries the fragment is left untouched.
        assert_eq!(url_with_auth(&url, "other"), url);
        // Plain URLs stay untouched.
        let (clean, auth) = split_auth_url("https://cdn.example/a.mp4");
        assert_eq!(clean, "https://cdn.example/a.mp4");
        assert!(auth.is_none());
    }

    #[test]
    fn cookie_login_detection() {
        assert!(cookie_has_login("sid_guard=1|2|3; sessionid=abc"));
        assert!(cookie_has_login("sessionid_ss=xyz"));
        assert!(!cookie_has_login("ttwid=abc; passport_csrf_token=def"));
        assert!(!cookie_has_login("sessionid=; sid_tt = "));
    }

    #[test]
    fn quality_rank_orders_tiers() {
        assert!(quality_rank("lossless", "flac", 1_411_200) >= 100);
        assert!(quality_rank("hires", "flac", 0) >= 110);
        assert!(quality_rank("highest", "", 320_000) >= 80);
        assert!(quality_rank("standard", "", 128_000) >= 50);
        assert_eq!(quality_rank("", "", 0), 0);
        assert_eq!(playback_level("flac", "flac", 0), "lossless");
        assert_eq!(playback_level("standard", "", 128_000), "standard");
        assert_eq!(stream_required_tier("hires", "flac", 0), "svip");
        assert_eq!(stream_required_tier("lossless", "flac", 0), "vip");
        assert_eq!(stream_required_tier("standard", "", 128_000), "free");
    }

    #[test]
    fn stream_extraction_reads_play_info_list() {
        let payload = serde_json::json!({
            "data": {
                "track": {
                    "duration_ms": 240000,
                    "audio_info": {
                        "play_info_list": [
                            {
                                "main_play_url": "https://cdn.example/a.m4a",
                                "play_auth": "token-a",
                                "quality": "standard",
                                "bitrate": 128000,
                                "size": 3840000
                            },
                            {
                                "main_play_url": "https://cdn.example/b.m4a",
                                "play_auth": "token-b",
                                "quality": "lossless",
                                "format": "flac",
                                "bitrate": 1411200
                            }
                        ]
                    }
                },
                "track_player": {
                    "url_player_info": "https://api.qishui.com/player_info"
                }
            }
        });
        let collected = collect_track_v2_streams(&payload);
        assert_eq!(collected.streams.len(), 2);
        assert_eq!(collected.player_info_url, "https://api.qishui.com/player_info");
        assert_eq!(collected.track_duration_secs, 240);
        assert_eq!(collected.streams[0].auth, "token-a");
        assert_eq!(collected.streams[0].url_with_auth(), "https://cdn.example/a.m4a#auth=token-a");
        assert_eq!(collected.streams[1].required_tier, "vip");
        let best = best_stream_for_membership(&collected.streams, QishuiMembership::default())
            .expect("free stream");
        assert_eq!(best.quality, "standard");
        let premium = best_stream_for_membership(
            &collected.streams,
            QishuiMembership {
                known: true,
                is_vip: true,
                is_svip: false,
            },
        )
        .expect("vip stream");
        assert_eq!(premium.quality, "lossless");
        assert_eq!(premium.level(), "lossless");
    }
}
