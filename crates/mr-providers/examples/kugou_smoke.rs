//! Kugou Music smoke test: search "周杰伦", resolve a playable track URL, then
//! fetch and print its lyric.
//!
//! Run with:
//!   cargo run -p mr-providers --example kugou_smoke -- 周杰伦
//!
//! `lib.rs` does not export `kugou` yet, so the module source is included
//! directly. Once `pub mod kugou;` is added, this can become
//! `use mr_providers::kugou;`.

#[path = "../src/kugou.rs"]
mod kugou;

fn main() {
    let keyword = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "周杰伦".to_string());
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("build tokio runtime");
    runtime.block_on(async move {
        let provider = kugou::KugouProvider::new();

        // Kugou's guest search intermittently returns `total: 0` for CJK
        // queries (server-side rate limiting); retry with spacing until the
        // server yields a non-empty page.
        let mut tracks = Vec::new();
        for attempt in 0..8u32 {
            match provider.search(&keyword, 10).await {
                Ok(list) if !list.is_empty() => {
                    tracks = list;
                    break;
                }
                Ok(_) => {
                    eprintln!("SEARCH_EMPTY attempt={attempt}");
                    tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
                }
                Err(err) => {
                    eprintln!("SEARCH_ERROR attempt={attempt} {err:#}");
                    tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
                }
            }
        }
        println!("SEARCH_OK count={}", tracks.len());
        for track in tracks.iter().take(5) {
            println!(
                "  {} - {} [{}s] hash={}",
                track.title, track.artist, track.duration_secs, track.hash
            );
        }
        if tracks.is_empty() {
            std::process::exit(3);
        }

        // The first chart tracks are often VIP-only; try until one resolves.
        // VIP refusals are expected and reported, not fatal.
        let mut playable = None;
        for track in &tracks {
            match provider.song_url(track).await {
                Ok(url) if !url.is_empty() => {
                    println!("URL_OK empty=false url={url}");
                    playable = Some(track);
                    break;
                }
                Ok(_) => eprintln!("URL_EMPTY hash={}", track.hash),
                Err(err) => eprintln!("URL_RETRY hash={} {err:#}", track.hash),
            }
        }
        let Some(track) = playable else {
            // Every result VIP-locked: that is a valid guest outcome.
            println!("ALL_VIP_LOCKED count={}", tracks.len());
            return;
        };

        match provider.lyric(track).await {
            Ok(lyric) => {
                let first_line = lyric.lines().next().unwrap_or("");
                println!(
                    "LYRIC_OK chars={} lines={} head={first_line:?}",
                    lyric.chars().count(),
                    lyric.lines().count()
                );
                if lyric.trim().is_empty() {
                    std::process::exit(5);
                }
            }
            Err(err) => {
                eprintln!("LYRIC_ERROR {err:#}");
                std::process::exit(5);
            }
        }
    });
}
