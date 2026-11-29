//! Qishui Music public catalogue provider.
//!
//! Playback needs a logged-in web session and anti-bot signing, so the public
//! catalogue is used for search / metadata only. Playback falls back to a
//! same-title NetEase match in the worker.

#![allow(dead_code)]

use anyhow::{Context, Result};
use reqwest::header::{ACCEPT, USER_AGENT};
use serde_json::Value;

const SEARCH_URL: &str = "https://api-vehicle.volcengine.com/v2/search/type";
const UA: &str = "Mineradio/2.1.0 (Qishui public catalog bridge)";

#[derive(Clone, Debug)]
pub struct QishuiTrack {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_secs: u32,
    pub cover_url: Option<String>,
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
