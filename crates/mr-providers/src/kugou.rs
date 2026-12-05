//! Kugou Music provider.
//!
//! Ports the unauthenticated search / play-url / lyric paths from the
//! original `kugou-api.js`. Search and play requests are guest requests; VIP
//! tracks return an empty `url` with an error message.
#![allow(dead_code)]

use anyhow::{anyhow, Context, Result};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use md5::{Digest, Md5};
use reqwest::header::{REFERER, USER_AGENT};
use serde_json::Value;

const KUGOU_SEARCH_URL: &str = "https://songsearch.kugou.com/song_search_v2";
const KUGOU_PLAY_MOBILE: &str = "https://m.kugou.com/app/i/getSongInfo.php";
const KUGOU_PLAY_WEB: &str = "https://wwwapi.kugou.com/play/songinfo";
const KUGOU_LYRIC_SEARCH: &str = "https://krcs.kugou.com/search";
const KUGOU_LYRIC_DOWNLOAD: &str = "https://krcs.kugou.com/download";
const KUGOU_H5_SALT: &str = "NVPh5oo715z5DIWAeQlhMDsWXXQV4hwt";
const KUGOU_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
                        (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36";
const KUGOU_REFERER: &str = "https://www.kugou.com/";
const KUGOU_MOBILE_REFERER: &str = "https://m.kugou.com/";

#[derive(Clone, Debug)]
pub struct KugouTrack {
    pub hash: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_secs: u32,
    pub cover_url: Option<String>,
}

pub struct KugouProvider {
    http: reqwest::Client,
}

impl KugouProvider {
    pub fn new() -> Self {
        Self {
            http: reqwest::Client::new(),
        }
    }

    /// Port of `kugouSearch` with the guest parameter set. Matches the
    /// original request exactly: `tag=em`, `filter_ver=2`, `appid=1014`, a
    /// deterministic guest `mid`, and an empty token.
    pub async fn search(&self, keywords: &str, limit: u32) -> Result<Vec<KugouTrack>> {
        let guest_mid = md5_hex(format!("mineradio-kugou:guest{}", keywords.len()));
        let query = [
            ("keyword", keywords.to_string()),
            ("page", "1".to_string()),
            ("pagesize", limit.clamp(1, 20).to_string()),
            ("userid", "-1".to_string()),
            ("clientver", "2000".to_string()),
            ("platform", "WebFilter".to_string()),
            ("tag", "em".to_string()),
            ("filter", "2".to_string()),
            ("iscorrection", "1".to_string()),
            ("privilege_filter", "0".to_string()),
            ("filter_ver", "2".to_string()),
            ("appid", "1014".to_string()),
            ("token", String::new()),
            ("mid", guest_mid),
        ];
        let resp = self.http.get(KUGOU_SEARCH_URL).query(&query)
            .header(USER_AGENT, KUGOU_UA)
            .header(REFERER, KUGOU_REFERER)
            .send().await.context("Kugou search request")?;
        let json = json_body(resp, "Kugou search").await?;
        let status = json.get("status").and_then(Value::as_i64).unwrap_or(0);
        let lists = json.pointer("/data/lists").and_then(Value::as_array);
        let Some(lists) = lists.filter(|_| status == 1) else {
            let message = ["error", "error_msg", "errmsg", "msg"].iter()
                .find_map(|key| json.get(*key).and_then(Value::as_str).filter(|s| !s.trim().is_empty()))
                .unwrap_or("酷狗搜索服务暂时不可用，请稍后重试");
            return Err(anyhow!("{message}（status={status}）"));
        };
        Ok(lists.iter().filter_map(parse_track).collect::<Vec<_>>())
    }

    /// Port of the mobile `getSongInfo.php` path from `handleKugouSongUrl`,
    /// falling back to the signed H5 `/play/songinfo` route used by the
    /// original when the mobile one refuses.
    pub async fn song_url(&self, track: &KugouTrack) -> Result<String> {
        let hash = track.hash.trim();
        if hash.is_empty() { return Err(anyhow!("酷狗歌曲缺少 hash")); }
        let query = [
            ("cmd", "playInfo".to_string()),
            ("hash", hash.to_string()),
            ("key", kugou_cloud_key(hash)),
            ("album_id", String::new()),
            ("pid", "1".to_string()),
            ("forceDown", "0".to_string()),
            ("vip", "65530".to_string()),
        ];
        let cookie = stored_cookie();
        let mut request = self.http.get(KUGOU_PLAY_MOBILE).query(&query)
            .header(USER_AGENT, KUGOU_UA)
            .header(REFERER, KUGOU_MOBILE_REFERER);
        if !cookie.trim().is_empty() {
            request = request.header("Cookie", cookie.clone());
        }
        let resp = request.send().await.context("Kugou playInfo request")?;
        let json = json_body(resp, "Kugou playInfo").await?;
        if let Some(url) = pick_play_url(&json) {
            return Ok(url);
        }

        // Signed web route: `kugouPlayViaWeb` in the original. Guest requests
        // with an H5 signature often unlock standard-quality streams.
        let guest_mid = md5_hex(format!("mineradio-kugou:gw{}", &hash[..hash.len().min(8)]));
        let clienttime = now_secs();
        let mut params: Vec<(String, String)> = vec![
            ("srcappid".to_string(), "2919".to_string()),
            ("clientver".to_string(), "20000".to_string()),
            ("clienttime".to_string(), clienttime.to_string()),
            ("mid".to_string(), guest_mid.clone()),
            ("uuid".to_string(), guest_mid.clone()),
            ("dfid".to_string(), "-".to_string()),
            ("appid".to_string(), "1014".to_string()),
            ("token".to_string(), String::new()),
            ("userid".to_string(), "0".to_string()),
            ("platid".to_string(), "4".to_string()),
            ("hash".to_string(), hash.to_string()),
            ("album_id".to_string(), "0".to_string()),
        ];
        params.push((
            "signature".to_string(),
            signature_h5(&params),
        ));
        let mut url = reqwest::Url::parse(KUGOU_PLAY_WEB).context("parse Kugou play web url")?;
        for (key, value) in &params {
            url.query_pairs_mut().append_pair(key, value);
        }
        let mut request = self.http.get(url)
            .header(USER_AGENT, KUGOU_UA)
            .header(REFERER, KUGOU_REFERER);
        if !cookie.trim().is_empty() {
            request = request.header("Cookie", cookie);
        }
        let resp = request.send().await.context("Kugou play web request")?;
        let json = json_body(resp, "Kugou play web").await?;
        if let Some(url) = pick_play_url(&json) {
            return Ok(url);
        }

        let detail = ["error", "errmsg", "msg", "show_tips"].iter()
            .find_map(|key| json.get(*key).and_then(Value::as_str).filter(|s| !s.trim().is_empty()))
            .unwrap_or("");
        Err(if detail.is_empty() {
            anyhow!("酷狗未返回播放地址（该歌曲可能需要登录或 VIP）")
        } else {
            anyhow!("酷狗未返回播放地址（该歌曲可能需要登录或 VIP）：{detail}")
        })
    }

    /// Port of `handleKugouLyric`: krcs search -> krcs download -> base64
    /// decode of `content`.
    pub async fn lyric(&self, track: &KugouTrack) -> Result<String> {
        let hash = track.hash.trim();
        if hash.is_empty() { return Err(anyhow!("酷狗歌曲缺少 hash")); }
        let query = [
            ("ver", "1".to_string()),
            ("man", "yes".to_string()),
            ("client", "mobi".to_string()),
            ("keyword", String::new()),
            ("duration", track.duration_secs.to_string()),
            ("hash", hash.to_string()),
        ];
        let resp = self.http.get(KUGOU_LYRIC_SEARCH).query(&query)
            .header(USER_AGENT, KUGOU_UA)
            .header(REFERER, KUGOU_REFERER)
            .send().await.context("Kugou lyric search request")?;
        let json = json_body(resp, "Kugou lyric search").await?;
        let candidate = json.get("candidates").and_then(Value::as_array).and_then(|list| list.first());
        let Some(candidate) = candidate else { return Err(anyhow!("酷狗未找到歌词")); };
        let id = candidate.get("id").map(value_to_string).unwrap_or_default();
        if id.is_empty() { return Err(anyhow!("酷狗未找到歌词")); }
        let accesskey = candidate.get("accesskey").and_then(Value::as_str).unwrap_or("").to_string();
        let query = [
            ("ver", "1".to_string()),
            ("client", "mobi".to_string()),
            ("id", id),
            ("accesskey", accesskey),
            ("fmt", "lrc".to_string()),
            ("charset", "utf8".to_string()),
        ];
        let resp = self.http.get(KUGOU_LYRIC_DOWNLOAD).query(&query)
            .header(USER_AGENT, KUGOU_UA)
            .header(REFERER, KUGOU_REFERER)
            .send().await.context("Kugou lyric download request")?;
        let json = json_body(resp, "Kugou lyric download").await?;
        let content = json.get("content").and_then(Value::as_str).unwrap_or("");
        let lyric = decode_kugou_lyric(content);
        if lyric.trim().is_empty() { return Err(anyhow!("酷狗未找到歌词")); }
        Ok(lyric)
    }
}

async fn json_body(resp: reqwest::Response, what: &str) -> Result<Value> {
    let status = resp.status();
    let text = resp.text().await.with_context(|| format!("read {what} body"))?;
    if !status.is_success() { return Err(anyhow!("{what} HTTP {status}: {}", snippet(&text))); }
    serde_json::from_str(&text).with_context(|| format!("parse {what} JSON"))
}

fn parse_track(item: &Value) -> Option<KugouTrack> {
    let hash = item.get("FileHash").and_then(Value::as_str).unwrap_or("").trim().to_string();
    let title = ["SongName", "FileName", "OriSongName"].iter()
        .find_map(|key| item.get(*key).and_then(Value::as_str))
        .map(strip_kugou_html).unwrap_or_default();
    if hash.is_empty() || title.is_empty() { return None; }
    let album = item.get("AlbumName").and_then(Value::as_str).map(strip_kugou_html).unwrap_or_default();
    let cover_url = ["Image", "AlbumImage"].iter()
        .find_map(|key| item.get(*key).and_then(Value::as_str))
        .map(str::trim).filter(|url| !url.is_empty())
        .map(|url| url.replace("{size}", "240"));
    Some(KugouTrack {
        hash,
        title,
        artist: kugou_artists(item),
        album,
        duration_secs: value_to_u32(item.get("Duration")),
        cover_url,
    })
}

fn kugou_artists(item: &Value) -> String {
    if let Some(singers) = item.get("Singers").and_then(Value::as_array) {
        let names: Vec<String> = singers.iter()
            .filter_map(|singer| singer.get("name").or_else(|| singer.get("SingerName")))
            .filter_map(Value::as_str).map(strip_kugou_html)
            .filter(|name| !name.is_empty()).collect();
        if !names.is_empty() { return names.join(" / "); }
    }
    let raw = item.get("SingerName").and_then(Value::as_str).map(strip_kugou_html).unwrap_or_default();
    raw.split(|ch| matches!(ch, '、' | '/' | ',')).map(str::trim)
        .filter(|name| !name.is_empty()).collect::<Vec<_>>().join(" / ")
}

fn strip_kugou_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_tag = false;
    for ch in input.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.replace("&quot;", "\"").replace("&apos;", "'").replace("&lt;", "<")
        .replace("&gt;", ">").replace("&nbsp;", " ").replace("&amp;", "&")
        .trim().to_string()
}

/// Reads `kugou-cookie.txt` next to the other provider files. Defined here
/// (not via the crate root) so the `kugou_smoke` example can include this
/// module standalone.
fn stored_cookie() -> String {
    let Some(base) = std::env::var_os("APPDATA")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("XDG_CONFIG_HOME")
                .map(std::path::PathBuf::from)
                .or_else(|| {
                    std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config"))
                })
        })
    else {
        return String::new();
    };
    let dir = if cfg!(windows) {
        base.join("RustRadio")
    } else {
        base.join("RustRadio")
    };
    std::fs::read_to_string(dir.join("kugou-cookie.txt"))
        .ok()
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

fn kugou_cloud_key(hash: &str) -> String {
    hex::encode(Md5::digest(format!("{hash}kgcloud").as_bytes()))
}

fn md5_hex(text: String) -> String {
    hex::encode(Md5::digest(text.as_bytes()))
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Port of `signatureH5Params(params, null)`: sorted `key=value` pairs joined
/// without separators, wrapped in the H5 salt twice, then MD5'd.
fn signature_h5(params: &[(String, String)]) -> String {
    let mut sorted: Vec<(String, String)> = params.to_vec();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    let joined: String = sorted
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect();
    md5_hex(format!("{KUGOU_H5_SALT}{joined}{KUGOU_H5_SALT}"))
}

/// Port of `pickKugouPlayUrl`, including the nested `data` object.
fn pick_play_url(json: &Value) -> Option<String> {
    const KEYS: [&str; 6] = ["url", "play_url", "playUrl", "backupUrl", "backup_url", "play_backup_url"];
    for source in [Some(json), json.get("data")].into_iter().flatten() {
        for key in KEYS {
            if let Some(url) = source.get(key).and_then(clean_play_url) {
                return Some(url);
            }
        }
    }
    None
}

fn clean_play_url(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => {
            let url = text.replace("\\/", "/").trim().to_string();
            (url.starts_with("http://") || url.starts_with("https://")).then_some(url)
        }
        Value::Array(items) => items.iter().find_map(clean_play_url),
        _ => None,
    }
}

fn value_to_string(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        _ => String::new(),
    }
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

/// Port of `decodeKugouLyricContent`: base64 with a raw-text fallback.
fn decode_kugou_lyric(content: &str) -> String {
    let raw = content.trim();
    if raw.is_empty() { return String::new(); }
    let compact: String = raw.chars().filter(|ch| !ch.is_whitespace()).collect();
    if let Some(decoded) = BASE64.decode(compact.as_bytes()).ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
    {
        let decoded = decoded.trim_start_matches('\u{feff}');
        let has_cjk = decoded.chars().any(|ch| ('\u{4e00}'..='\u{9fa5}').contains(&ch));
        if decoded.contains('[') || has_cjk {
            return decoded.replace("\r\n", "\n").trim().to_string();
        }
    }
    raw.replace("\r\n", "\n")
}

fn snippet(text: &str) -> String {
    let trimmed = text.trim();
    let mut out: String = trimmed.chars().take(200).collect();
    if out.chars().count() < trimmed.chars().count() { out.push('…'); }
    out
}
