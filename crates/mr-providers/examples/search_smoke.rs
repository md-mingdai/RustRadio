//! CI smoke test: performs an unauthenticated NetEase search using the same
//! code path as the app. Run with:
//!   cargo run -p mr-providers --example search_smoke -- 周杰伦

use std::time::Duration;

fn main() {
    let keyword = std::env::args().nth(1).unwrap_or_else(|| "周杰伦".to_string());
    let handle = mr_providers::ProviderHandle::spawn(None);
    handle.search(mr_providers::Source::Netease, &keyword, 5);
    let started = std::time::Instant::now();
    loop {
        for ev in handle.poll() {
            match ev {
                mr_providers::ProviderEvent::Search(tracks) => {
                    println!("SEARCH_OK count={}", tracks.len());
                    for t in tracks.iter().take(5) {
                        println!("  {} - {} [{}s]", t.title, t.artist, t.duration_secs);
                    }
                    if tracks.is_empty() {
                        std::process::exit(2);
                    }
                    return;
                }
                mr_providers::ProviderEvent::Error(e) => {
                    eprintln!("SEARCH_ERROR {e}");
                    std::process::exit(3);
                }
                _ => {}
            }
        }
        if started.elapsed() > Duration::from_secs(30) {
            eprintln!("SEARCH_TIMEOUT");
            std::process::exit(4);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}
