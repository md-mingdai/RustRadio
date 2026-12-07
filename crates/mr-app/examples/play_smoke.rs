//! CI smoke: search NetEase, resolve a stream, download it, decode with
//! symphonia and fetch lyrics. Run with:
//!   cargo run -p mr-app --example play_smoke

use std::time::{Duration, Instant};

fn main() {
    let handle = mr_providers::ProviderHandle::spawn(None);
    handle.search(mr_providers::Source::Netease, "周杰伦", 6);
    let started = Instant::now();
    let mut tracks = Vec::new();
    let mut tried = 0usize;
    let mut current: Option<mr_providers::Track> = None;
    let mut got_audio = false;
    let mut got_lyric = false;

    loop {
        for ev in handle.poll() {
            match ev {
                mr_providers::ProviderEvent::Search(list) => {
                    println!("SEARCH_OK count={}", list.len());
                    tracks = list;
                    if let Some(t) = tracks.first().cloned() {
                        println!("RESOLVE {}", t.title);
                        current = Some(t.clone());
                        handle.play(t, "exhigh");
                    } else {
                        eprintln!("NO_TRACKS");
                        std::process::exit(2);
                    }
                }
                mr_providers::ProviderEvent::Audio { track, bytes, .. } => {
                    match mr_audio::decode_bytes(bytes) {
                        Ok((samples, rate)) => {
                            let seconds = samples.len() as f64 / 2.0 / rate as f64;
                            println!(
                                "AUDIO_OK {} bytes_decoded={} rate={} duration={:.2}s",
                                track.title,
                                samples.len(),
                                rate,
                                seconds
                            );
                            got_audio = true;
                            handle.lyric_track(&track);
                        }
                        Err(e) => {
                            eprintln!("DECODE_ERROR {e}");
                            tried += 1;
                            if tried < tracks.len() {
                                let t = tracks[tried].clone();
                                println!("RETRY {}", t.title);
                                current = Some(t.clone());
                                handle.play(t, "exhigh");
                            } else {
                                std::process::exit(3);
                            }
                        }
                    }
                }
                mr_providers::ProviderEvent::Lyric { lrc, .. } => {
                    let parsed = mr_app::parse_lrc_public(&lrc);
                    println!("LYRIC_OK lines={}", parsed);
                    got_lyric = true;
                }
                mr_providers::ProviderEvent::Error(e) => {
                    eprintln!("PROVIDER_ERROR {e}");
                    tried += 1;
                    if tried < tracks.len() {
                        let t = tracks[tried].clone();
                        println!("RETRY {}", t.title);
                        current = Some(t.clone());
                        handle.play(t, "exhigh");
                    } else if !got_audio {
                        std::process::exit(4);
                    }
                }
                _ => {}
            }
        }
        if got_audio && got_lyric {
            println!("PLAY_SMOKE_OK");
            return;
        }
        if started.elapsed() > Duration::from_secs(90) {
            eprintln!("PLAY_SMOKE_TIMEOUT audio={got_audio} lyric={got_lyric}");
            std::process::exit(5);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}
