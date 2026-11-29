//! CI smoke: obtain a NetEase login QR code (without scanning it).
use std::time::{Duration, Instant};

fn main() {
    let handle = mr_providers::ProviderHandle::spawn(None);
    handle.start_login_qr();
    let started = Instant::now();
    loop {
        for ev in handle.poll() {
            match ev {
                mr_providers::ProviderEvent::QrCode(png) => {
                    println!("QR_OK bytes={}", png.len());
                    if png.len() < 500 {
                        std::process::exit(2);
                    }
                    return;
                }
                mr_providers::ProviderEvent::QrStatus(s) => println!("QR_STATUS {s}"),
                mr_providers::ProviderEvent::Error(e) => {
                    eprintln!("QR_ERROR {e}");
                    std::process::exit(3);
                }
                _ => {}
            }
        }
        if started.elapsed() > Duration::from_secs(20) {
            eprintln!("QR_TIMEOUT");
            std::process::exit(4);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}
