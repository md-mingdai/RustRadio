//! NetEase Cloud Music provider.
//!
//! Uses the Rust-native `ncm-api-rs` port of NeteaseCloudMusicApi for request
//! encryption (weapi/eapi/linuxapi), plus a background worker so search and
//! audio downloads never block the UI thread.

use std::collections::BTreeMap;
use std::sync::mpsc::{self, Receiver, Sender};

use anyhow::{anyhow, Context, Result};
use ncm_api_rs::{ApiClient, Query};
use serde_json::Value;

#[derive(Clone, Debug)]
pub struct Track {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_secs: u32,
    pub cover_url: Option<String>,
}

#[derive(Debug)]
pub enum ProviderEvent {
    Search(Vec<Track>),
    Audio {
        track: Track,
        bytes: Vec<u8>,
        quality: String,
    },
    Lyric(String),
    Error(String),
}

enum ProviderCmd {
    Search {
        keywords: String,
        limit: u32,
    },
    Play {
        track: Track,
        quality: String,
    },
    Lyric {
        id: String,
    },
}

pub struct ProviderHandle {
    tx: Sender<ProviderCmd>,
    rx: Receiver<ProviderEvent>,
}

impl ProviderHandle {
    pub fn spawn(cookie: Option<String>) -> Self {
        let (tx, cmd_rx) = mpsc::channel::<ProviderCmd>();
        let (ev_tx, rx) = mpsc::channel::<ProviderEvent>();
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
                while let Ok(cmd) = cmd_rx.recv() {
                    let result = runtime.block_on(provider.dispatch(cmd));
                    if let Err(e) = result {
                        let _ = ev_tx.send(ProviderEvent::Error(format!("{e:#}")));
                    }
                }
            })
            .ok();
        Self { tx, rx }
    }

    pub fn search(&self, keywords: &str, limit: u32) {
        let _ = self.tx.send(ProviderCmd::Search {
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

    pub fn lyric(&self, id: &str) {
        let _ = self.tx.send(ProviderCmd::Lyric {
            id: id.to_string(),
        });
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
    events: Option<Sender<ProviderEvent>>,
}

impl Netease {
    fn new(cookie: Option<String>) -> Self {
        let mut cookie_jar = BTreeMap::new();
        if let Some(c) = &cookie {
            for part in c.split(';') {
                if let Some((k, v)) = part.trim().split_once('=') {
                    cookie_jar.insert(k.trim().to_string(), v.trim().to_string());
                }
            }
        }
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
            events: None,
        }
    }

    async fn dispatch(&mut self, cmd: ProviderCmd) -> Result<()> {
        let ev = self.events.clone();
        match cmd {
            ProviderCmd::Search { keywords, limit } => {
                let tracks = self.search(&keywords, limit).await?;
                if let Some(ev) = ev {
                    let _ = ev.send(ProviderEvent::Search(tracks));
                }
            }
            ProviderCmd::Play { track, quality } => {
                let url = self.song_url(&track.id, &quality).await?;
                tracing::info!(url = %url, "resolved netease stream");
                let bytes = self.download(&url).await?;
                if let Some(ev) = ev {
                    let _ = ev.send(ProviderEvent::Audio {
                        track,
                        bytes,
                        quality,
                    });
                }
            }
            ProviderCmd::Lyric { id } => {
                let lrc = self.lyric(&id).await?;
                if let Some(ev) = ev {
                    let _ = ev.send(ProviderEvent::Lyric(lrc));
                }
            }
        }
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
        let header = self
            .cookie_jar
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("; ");
        if !header.is_empty() {
            self.client.set_cookie(header);
        }
    }

    async fn search(&mut self, keywords: &str, limit: u32) -> Result<Vec<Track>> {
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

    async fn song_url(&mut self, id: &str, quality: &str) -> Result<String> {
        let mut last_error: Option<anyhow::Error> = None;
        let mut levels = vec![quality];
        for fallback in ["standard", "higher", "exhigh", "lossless"] {
            if !levels.iter().any(|l| *l == fallback) {
                levels.push(fallback);
            }
        }
        for level in levels {
            let query = Query::new().param("id", id).param("level", level);
            match self.client.song_url_v1(&query).await {
                Ok(resp) => {
                    self.absorb_cookies(&resp);
                    if let Some(url) = resp
                        .body
                        .pointer("/data/0/url")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    {
                        if level != quality {
                            tracing::info!(level, "netease quality fallback");
                        }
                        return Ok(url.to_string());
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
                    if let Some(url) = resp
                        .body
                        .pointer("/data/0/url")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    {
                        return Ok(url.to_string());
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

    async fn download(&self, url: &str) -> Result<Vec<u8>> {
        let resp = self
            .http
            .get(url)
            .header("Referer", "https://music.163.com/")
            .send()
            .await
            .context("download audio")?
            .error_for_status()
            .context("audio HTTP status")?;
        let bytes = resp.bytes().await.context("read audio body")?;
        if bytes.len() < 1024 {
            return Err(anyhow!("音频响应过小（{} 字节）", bytes.len()));
        }
        Ok(bytes.to_vec())
    }

    async fn lyric(&mut self, id: &str) -> Result<String> {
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
            return Ok(lyric_to_lrc(lrc));
        }
        let resp = self
            .client
            .lyric(&query)
            .await
            .context("NetEase lyric")?;
        self.absorb_cookies(&resp);
        resp.body
            .pointer("/lrc/lyric")
            .and_then(Value::as_str)
            .map(lyric_to_lrc)
            .ok_or_else(|| anyhow!("该歌曲暂无歌词"))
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
        title,
        artist,
        album,
        duration_secs: duration_secs as u32,
        cover_url,
    })
}

/// NetEase occasionally returns `[mm:ss.xx]` with `\r\n`; normalize for the
/// local LRC parser.
fn lyric_to_lrc(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}
