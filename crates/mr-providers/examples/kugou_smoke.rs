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
    let keyword = std::env::args().nth(1).unwrap_or_else(|| "周杰伦".to_string());
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("build tokio runtime");
    runtime.block_on(async move {
        let provider = kugou::KugouProvider::new();
        let tracks = match provider.search(&keyword, 10).await {
            Ok(tracks) => tracks,
            Err(err) => {
                eprintln!("SEARCH_ERROR {err:#}");
                std::process::exit(2);
            }
        };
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
        let mut playable = None;
        for track in &tracks {
            match provider.song_url(track).await {
                Ok(url) if !url.is_empty() => {
                    println!("URL_OK empty=false url={url}");
                    playable = Some(track);
                    break;
                }
                Ok(_) => eprintln!("URL_EMPTY hash={}", track.hash),
                Err(err) => eprintln!("URL_ERROR hash={} {err:#}", track.hash),
            }
        }
        let Some(track) = playable else {
            eprintln!("NO_PLAYABLE_URL");
            std::process::exit(4);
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
