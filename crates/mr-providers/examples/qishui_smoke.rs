use std::time::Duration;
fn main() {
    let handle = mr_providers::ProviderHandle::spawn(None);
    handle.search(mr_providers::Source::Qishui, "周杰伦", 5);
    let started = std::time::Instant::now();
    loop {
        for ev in handle.poll() {
            match ev {
                mr_providers::ProviderEvent::Search(tracks) => {
                    println!("QISHUI_OK count={}", tracks.len());
                    for t in tracks.iter().take(5) {
                        println!("  {} - {} [{}s]", t.title, t.artist, t.duration_secs);
                    }
                    return;
                }
                mr_providers::ProviderEvent::Error(e) => {
                    eprintln!("QISHUI_ERROR {e}");
                    std::process::exit(3);
                }
                _ => {}
            }
        }
        if started.elapsed() > Duration::from_secs(30) {
            std::process::exit(4);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}
