//! QQ Music provider.
//!
//! Ports the unauthenticated endpoints from the original JS server:
//! `qqSearchSign` / `qqFullSongSearch`, `handleQQSongUrl` and
//! `handleQQLyric`. Free tracks need no cookie; paid tracks return an empty
//! vkey purl and therefore surface as an error.
#![allow(dead_code)]

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, Context, Result};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use reqwest::header::{CONTENT_TYPE, REFERER, USER_AGENT};
use serde_json::{json, Value};
use sha1::{Digest, Sha1};

const QQ_SEARCH_URL: &str = "https://u.y.qq.com/cgi-bin/musics.fcg";
const QQ_MUSICU_URL: &str = "https://u.y.qq.com/cgi-bin/musicu.fcg";
const QQ_LEGACY_LYRIC_URL: &str = "https://c.y.qq.com/lyric/fcgi-bin/fcg_query_lyric_new.fcg";
const QQ_UA: &str = "QQMusic 14090508(android 12)";
const QQ_REFERER: &str = "https://y.qq.com/";
const QQ_LEGACY_LYRIC_REFERER: &str = "https://y.qq.com/portal/player.html";
const QQ_COVER_PREFIX: &str = "https://y.gtimg.cn/music/photo_new/T002R300x300M000";
const QQ_DEFAULT_SIP: &str = "https://ws.stream.qqmusic.qq.com/";
/// Quality probe order from the JS port (`server.js:1228-1234`): highest
/// quality first, degrading to the free 128k stream last.
const QQ_FILE_CANDIDATES: [(&str, &str); 5] = [
    ("RS01", ".flac"),
    ("F000", ".flac"),
    ("M800", ".mp3"),
    ("M500", ".mp3"),
    ("C400", ".m4a"),
];

#[derive(Clone, Debug)]
pub struct QqTrack {
    pub mid: String,
    pub media_mid: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_secs: u32,
    pub cover_url: Option<String>,
}

pub struct QqProvider {
    http: reqwest::Client,
}

impl QqProvider {
    pub fn new() -> Self {
        Self {
            http: reqwest::Client::new(),
        }
    }

    /// Port of `qqFullSongSearch`; the sign is computed over the exact JSON
    /// text that is sent.
    pub async fn search(&self, keywords: &str, limit: u32) -> Result<Vec<QqTrack>> {
        let limit = limit.clamp(1, 30);
        let payload = json!({
            "comm": {
                "ct": "11", "cv": "14090508", "v": "14090508", "tmeAppID": "qqmusic",
                "phonetype": "EBG-AN10", "os_ver": "12", "OpenUDID": "0", "QIMEI36": "0",
                "udid": "0", "chid": "0", "aid": "0", "oaid": "0", "taid": "0", "tid": "0",
                "wid": "0", "uid": "0", "sid": "0", "modeSwitch": "6", "teenMode": "0",
                "ui_mode": "2", "nettype": "1020",
            },
            "req": {
                "module": "music.search.SearchCgiService",
                "method": "DoSearchForQQMusicMobile",
                "param": {
                    "search_type": 0, "searchid": search_id(), "query": keywords,
                    "page_num": 1, "num_per_page": limit, "highlight": 0, "nqc_flag": 0,
                    "multi_zhida": 0, "cat": 2, "grp": 1, "sin": 0, "sem": 0,
                },
            },
        });
        let body = serde_json::to_string(&payload).context("serialize QQ search payload")?;
        let url = format!("{QQ_SEARCH_URL}?sign={}", qq_search_sign(&body));
        let text = self.post_text(&url, &body, "application/json", None).await.context("QQ search")?;
        let json: Value = serde_json::from_str(&text).context("parse QQ search JSON")?;
        let data = json.pointer("/req/data");
        let body = data.and_then(|value| value.get("body")).or(data);
        let items = body.and_then(|value| {
            value.get("item_song").and_then(Value::as_array)
                .or_else(|| value.pointer("/song/list").and_then(Value::as_array))
                .or_else(|| value.get("list").and_then(Value::as_array))
        });
        Ok(items.map(|list| list.iter().filter_map(parse_track).collect::<Vec<_>>()).unwrap_or_default())
    }

    /// Port of the guest path of `handleQQSongUrl`: request vkeys for every
    /// candidate filename and return the first `sip + purl`.
    pub async fn song_url(&self, track: &QqTrack) -> Result<String> {
        self.song_url_with_cookie(track, "").await
    }

    /// `handleQQSongUrl` (`server.js:3622`): with a stored session the vkey
    /// request carries `uin`, `loginflag:1` and `authst` (the playback key),
    /// which is what unlocks VIP/high-quality purls.
    pub async fn song_url_with_cookie(&self, track: &QqTrack, cookie: &str) -> Result<String> {
        let map = parse_cookie_header(cookie);
        let uin = ["uin", "p_uin", "ptui_loginuin"]
            .iter()
            .find_map(|k| map.get(*k))
            .map(|v| v.trim_start_matches('o').to_string())
            .unwrap_or_else(|| "0".to_string());
        let authst = ["qm_keyst", "qqmusic_key", "music_key", "p_skey"]
            .iter()
            .find_map(|k| map.get(*k))
            .cloned()
            .unwrap_or_default();
        let mid = track.mid.trim();
        if mid.is_empty() { return Err(anyhow!("QQ 歌曲缺少 mid")); }
        let mut media_ids = Vec::new();
        let media_mid = track.media_mid.trim();
        if !media_mid.is_empty() { media_ids.push(media_mid); }
        if !media_ids.contains(&mid) { media_ids.push(mid); }
        let mut filenames = Vec::new();
        for media_id in &media_ids {
            for (prefix, ext) in QQ_FILE_CANDIDATES {
                filenames.push(format!("{prefix}{media_id}{ext}"));
            }
        }
        let count = filenames.len();
        let mut comm = json!({ "uin": uin, "format": "json", "ct": 24, "cv": 0 });
        if !authst.is_empty() {
            comm["authst"] = json!(authst);
            comm["ct"] = json!(19);
        }
        let payload = json!({
            "comm": comm,
            "req_0": {
                "module": "vkey.GetVkeyServer",
                "method": "CgiGetVkey",
                "param": {
                    "guid": qq_guid(), "songmid": vec![mid; count],
                    "songtype": vec![0; count], "uin": uin, "loginflag": 1,
                    "platform": "20", "filename": filenames,
                },
            },
        });
        let json = self.musicu_with_cookie(payload, cookie).await.context("QQ vkey")?;
        let data = json.pointer("/req_0/data");
        let infos = data.and_then(|v| v.get("midurlinfo")).and_then(Value::as_array);
        let purl = infos.and_then(|list| list.iter().find_map(|info| {
            info.get("purl").and_then(Value::as_str).filter(|purl| !purl.is_empty())
        }));
        let Some(purl) = purl else { return Err(qq_url_error(infos)); };
        let sip = data.and_then(|v| v.get("sip")).and_then(Value::as_array)
            .and_then(|list| list.iter().filter_map(Value::as_str).find(|sip| !sip.is_empty()))
            .unwrap_or(QQ_DEFAULT_SIP);
        Ok(format!("{sip}{purl}"))
    }

    /// Port of `handleQQLyric`: musicu first, then the legacy `c.y.qq.com`
    /// endpoint when the first attempt yields no text. `trans` carries the
    /// time-aligned translation when the payload has one.
    pub async fn lyric_pair(&self, mid: &str) -> Result<(String, Option<String>)> {
        let mid = mid.trim();
        if mid.is_empty() {
            return Err(anyhow!("QQ 歌曲缺少 mid"));
        }
        let payload = json!({
            "comm": { "ct": 24, "cv": 0 },
            "lyric": {
                "module": "music.musichallSong.PlayLyricInfo",
                "method": "GetPlayLyricInfo",
                "param": { "songMID": mid },
            },
        });
        let mut primary_error: Option<anyhow::Error> = None;
        match self.musicu(payload).await {
            Ok(json) => {
                let raw = json.pointer("/lyric/data/lyric").and_then(Value::as_str).unwrap_or("");
                let decoded = decode_qq_lyric(raw);
                if !decoded.is_empty() {
                    let trans = json
                        .pointer("/lyric/data/trans")
                        .and_then(Value::as_str)
                        .map(decode_qq_lyric)
                        .filter(|t| !t.trim().is_empty() && t.trim() != decoded.trim());
                    return Ok((decoded, trans));
                }
            }
            Err(err) => primary_error = Some(err),
        }
        match self.legacy_lyric(mid).await {
            Ok(text) if !text.trim().is_empty() => Ok((text, None)),
            Ok(_) => match primary_error {
                Some(err) => Err(err.context("QQ 音乐未找到歌词")),
                None => Err(anyhow!("QQ 音乐未找到歌词")),
            },
            Err(err) => Err(err.context("QQ 音乐未找到歌词")),
        }
    }

    async fn legacy_lyric(&self, mid: &str) -> Result<String> {
        let resp = self.http.get(QQ_LEGACY_LYRIC_URL)
            .query(&[
                ("songmid", mid), ("songtype", "0"), ("format", "json"), ("nobase64", "1"),
                ("g_tk", "5381"), ("loginUin", "0"), ("hostUin", "0"), ("inCharset", "utf8"),
                ("outCharset", "utf-8"), ("notice", "0"), ("platform", "yqq.json"),
                ("needNewCode", "0"),
            ])
            .header(USER_AGENT, QQ_UA)
            .header(REFERER, QQ_LEGACY_LYRIC_REFERER)
            .send().await.context("QQ legacy lyric request")?;
        let status = resp.status();
        let text = resp.text().await.context("read QQ legacy lyric body")?;
        if !status.is_success() { return Err(anyhow!("HTTP {status}: {}", snippet(&text))); }
        let json: Value = serde_json::from_str(strip_jsonp(&text)).context("parse QQ legacy lyric JSON")?;
        let raw = json.get("lyric").and_then(Value::as_str).unwrap_or("");
        Ok(decode_qq_lyric(raw))
    }

    async fn musicu_with_cookie(&self, payload: Value, cookie: &str) -> Result<Value> {
        let body = serde_json::to_string(&payload).context("serialize QQ musicu payload")?;
        let mut request = self
            .http
            .post(QQ_MUSICU_URL)
            .header(USER_AGENT, QQ_UA)
            .header(CONTENT_TYPE, "application/json;charset=UTF-8")
            .header(REFERER, QQ_REFERER)
            .body(body);
        if !cookie.trim().is_empty() {
            request = request.header("Cookie", cookie);
        }
        let text = request.send().await.context("request failed")?.text().await?;
        serde_json::from_str(&text).context("parse QQ musicu JSON")
    }

    async fn musicu(&self, payload: Value) -> Result<Value> {
        let body = serde_json::to_string(&payload).context("serialize QQ musicu payload")?;
        let text = self.post_text(QQ_MUSICU_URL, &body, "application/json;charset=UTF-8", Some(QQ_REFERER)).await?;
        serde_json::from_str(&text).context("parse QQ musicu JSON")
    }

    async fn post_text(&self, url: &str, body: &str, content_type: &str, referer: Option<&str>) -> Result<String> {
        let mut request = self.http.post(url).header(USER_AGENT, QQ_UA)
            .header(CONTENT_TYPE, content_type).body(body.to_string());
        if let Some(referer) = referer { request = request.header(REFERER, referer); }
        let resp = request.send().await.context("request failed")?;
        let status = resp.status();
        let text = resp.text().await.context("read body")?;
        if !status.is_success() { return Err(anyhow!("HTTP {status}: {}", snippet(&text))); }
        Ok(text)
    }
}

/// Minimal `k=v; k=v` parser (the module is also included standalone by the
/// `qq_smoke` example, so it must not depend on the crate root).
fn parse_cookie_header(header: &str) -> std::collections::BTreeMap<String, String> {
    let mut map = std::collections::BTreeMap::new();
    for part in header.split(';') {
        if let Some((k, v)) = part.trim().split_once('=') {
            if !k.trim().is_empty() {
                map.insert(k.trim().to_string(), v.trim().to_string());
            }
        }
    }
    map
}

/// Port of `qqSearchSign`. JS `hash[40]` is out of range and joins as an
/// empty string, which `filter_map` reproduces.
fn qq_search_sign(text: &str) -> String {
    let hash = hex::encode(Sha1::digest(text.as_bytes()));
    let pick = |indices: [usize; 8]| -> String {
        indices
            .iter()
            .filter_map(|&index| hash.as_bytes().get(index))
            .map(|&byte| byte as char)
            .collect()
    };
    let part1 = pick([23, 14, 6, 36, 16, 40, 7, 19]);
    let part2 = pick([16, 1, 32, 12, 19, 27, 8, 5]);
    const SCRAMBLE: [u8; 20] = [
        89, 39, 179, 150, 218, 82, 58, 252, 177, 52, 186, 123, 120, 64, 242, 133, 143, 161,
        121, 179,
    ];
    let mut bytes = [0u8; 20];
    for (index, mask) in SCRAMBLE.iter().enumerate() {
        bytes[index] = *mask ^ u8::from_str_radix(&hash[index * 2..index * 2 + 2], 16).unwrap_or(0);
    }
    let middle: String = BASE64
        .encode(bytes)
        .chars()
        .filter(|ch| !matches!(*ch, '/' | '+' | '=' | '\\'))
        .collect();
    format!("zzc{part1}{middle}{part2}").to_lowercase()
}

fn parse_track(item: &Value) -> Option<QqTrack> {
    let track = ["track_info", "songInfo", "songinfo", "song"].iter()
        .find_map(|key| item.get(*key)).unwrap_or(item);
    let mid = string_at(track, &["mid", "songmid"]);
    let title = string_at(track, &["name", "title"]);
    if mid.is_empty() || title.is_empty() { return None; }
    let media_mid = track.pointer("/file/media_mid").and_then(value_as_string).unwrap_or_default();
    let album = track.get("album");
    let album_name = album.map(|v| string_at(v, &["name", "title"])).unwrap_or_default();
    let album_mid = album.map(|v| string_at(v, &["mid", "pmid"])).unwrap_or_default();
    let cover_url = (!album_mid.is_empty()).then(|| format!("{QQ_COVER_PREFIX}{album_mid}.jpg"));
    Some(QqTrack {
        mid, media_mid, title, artist: join_artists(track), album: album_name,
        duration_secs: value_to_u32(track.get("interval")), cover_url,
    })
}

fn join_artists(track: &Value) -> String {
    if let Some(singers) = track.get("singer").and_then(Value::as_array) {
        let names: Vec<String> = singers.iter()
            .filter_map(|s| s.get("name").or_else(|| s.get("title")))
            .filter_map(value_as_string).map(|n| n.trim().to_string())
            .filter(|n| !n.is_empty()).collect();
        if !names.is_empty() { return names.join(" / "); }
    }
    string_at(track, &["singer"])
}

/// Accepts strings and numbers, mirroring JS' loose string coercion.
fn value_as_string(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

fn string_at(value: &Value, keys: &[&str]) -> String {
    keys.iter().find_map(|key| value.get(*key).and_then(value_as_string)).unwrap_or_default()
}

fn value_to_u32(value: Option<&Value>) -> u32 {
    match value {
        Some(Value::Number(n)) => n.as_u64().map(|v| v.min(u32::MAX as u64) as u32)
            .or_else(|| n.as_f64().map(|v| v.max(0.0) as u32)).unwrap_or(0),
        Some(Value::String(s)) => s.trim().parse::<f64>().ok()
            .map(|v| v.max(0.0) as u32).unwrap_or(0),
        _ => 0,
    }
}

fn qq_url_error(infos: Option<&Vec<Value>>) -> anyhow::Error {
    let detail = infos
        .into_iter()
        .flatten()
        .flat_map(|info| ["msg", "tips", "errmsg"].map(|key| info.get(key)))
        .flatten()
        .filter_map(Value::as_str)
        .find(|text| !text.trim().is_empty())
        .unwrap_or("");
    if detail.is_empty() {
        anyhow!("QQ 音乐未返回播放地址（该歌曲可能需要登录或 VIP）")
    } else {
        anyhow!("QQ 音乐未返回播放地址（该歌曲可能需要登录或 VIP）：{detail}")
    }
}

/// Port of `decodeQQLyricText`: decode HTML entities and base64 payloads,
/// then normalize line endings.
fn decode_qq_lyric(text: &str) -> String {
    let mut raw = decode_html_entities(text.trim());
    if raw.is_empty() { return raw; }
    let compact: String = raw.chars().filter(|ch| !ch.is_whitespace()).collect();
    let base64_like = compact.len() >= 8 && compact.len() % 4 == 0
        && compact.chars().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '/' | '='));
    if base64_like && !raw.trim_start().starts_with('[') {
        if let Some(decoded) = BASE64.decode(compact.as_bytes()).ok()
            .and_then(|bytes| String::from_utf8(bytes).ok())
        {
            let decoded = decoded.trim_start_matches('\u{feff}');
            if decoded.contains('[') || has_cjk(decoded) { raw = decoded.to_string(); }
        }
    }
    decode_html_entities(&raw).replace("\r\n", "\n").replace('\r', "\n").trim().to_string()
}

fn decode_html_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(index) = rest.find('&') {
        out.push_str(&rest[..index]);
        let tail = &rest[index + 1..];
        let Some(end) = tail.find(';').filter(|&end| end <= 10) else {
            out.push('&');
            rest = tail;
            continue;
        };
        let entity = &tail[..end];
        let decoded = match entity {
            "quot" => Some('"'),
            "apos" => Some('\''),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "amp" => Some('&'),
            "nbsp" => Some(' '),
            _ => entity.strip_prefix('#').and_then(|body| {
                let code = match body.strip_prefix('x').or_else(|| body.strip_prefix('X')) {
                    Some(hex) => u32::from_str_radix(hex, 16).ok(),
                    None => body.parse().ok(),
                };
                code.and_then(char::from_u32)
            }),
        };
        match decoded {
            Some(ch) => {
                out.push(ch);
                rest = &tail[end + 1..];
            }
            None => {
                out.push('&');
                rest = tail;
            }
        }
    }
    out.push_str(rest);
    out
}

fn has_cjk(text: &str) -> bool {
    text.chars().any(|ch| ('\u{4e00}'..='\u{9fa5}').contains(&ch))
}

/// The legacy endpoint sometimes wraps JSON in `MusicJsonCallback(...)`.
fn strip_jsonp(text: &str) -> &str {
    let trimmed = text.trim();
    if let Some(open) = trimmed.find('(') {
        let name = &trimmed[..open];
        if !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
            && trimmed.ends_with(')')
        {
            let inner = trimmed[open + 1..trimmed.len() - 1].trim();
            return inner.strip_suffix(';').map(str::trim).unwrap_or(inner);
        }
    }
    trimmed
}

fn now_epoch() -> Duration { SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default() }

fn search_id() -> String {
    let now = now_epoch();
    format!("{}{:06}", now.as_millis(), now.subsec_nanos() % 1_000_000)
}

fn qq_guid() -> String {
    let now = now_epoch();
    (10_000_000 + (now.subsec_nanos() as u64 * 31 + now.as_secs()) % 90_000_000).to_string()
}

fn snippet(text: &str) -> String {
    let trimmed = text.trim();
    let mut out: String = trimmed.chars().take(200).collect();
    if out.chars().count() < trimmed.chars().count() { out.push('…'); }
    out
}
