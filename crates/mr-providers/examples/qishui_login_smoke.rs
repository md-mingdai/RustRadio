//! Qishui signed-session capture smoke test.
//!
//! Run with:
//!   cargo run -p mr-providers --features qishui-browser --example qishui_login_smoke [chrome-path]
//!
//! Launches a headless Chrome/Chromium/Edge against the Qishui web player,
//! captures the login cookies + msToken, and persists them to
//! `<config dir>/qishui-session.json`. Cookie values are never printed.
//! When no browser binary exists (CI) it prints a skip line and exits 0.
//! Use `RUST_RADIO_QISHUI_HEADFUL=1` to run headful and scan a login QR code.

#[cfg(feature = "qishui-browser")]
fn main() {
    use std::path::PathBuf;

    let chrome_path = std::env::args().nth(1).map(PathBuf::from);
    if !mr_providers::qishui_browser::browser_available() {
        println!(
            "QISHUI_BROWSER_SKIPPED 未找到 Chrome/Chromium/Edge；\
             设置 QISHUI_CHROME_PATH 或传入浏览器路径后重试"
        );
        return;
    }
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(err) => {
            eprintln!("QISHUI_BROWSER_ERROR 无法创建 tokio 运行时：{err}");
            std::process::exit(2);
        }
    };
    let result = runtime.block_on(mr_providers::qishui_browser::capture_session(chrome_path));
    match result {
        Ok(session) => {
            let names: Vec<&str> = session
                .cookies
                .split(';')
                .filter_map(|part| part.split_once('=').map(|(name, _)| name.trim()))
                .filter(|name| !name.is_empty())
                .collect();
            println!(
                "QISHUI_SESSION_OK cookies={} names={} ms_token_len={} logged_in={}",
                session.cookies.len(),
                names.join(","),
                session.ms_token.as_deref().map(str::len).unwrap_or(0),
                session.cookie_has_login()
            );
            if let Some(path) = mr_providers::qishui_browser::session_path() {
                println!("QISHUI_SESSION_PATH {}", path.display());
            }
            if !session.cookie_has_login() {
                println!(
                    "QISHUI_SESSION_ANONYMOUS 未检测到登录 Cookie；\
                     请以 RUST_RADIO_QISHUI_HEADFUL=1 运行并在窗口中扫码登录"
                );
            }
        }
        Err(err) => {
            eprintln!("QISHUI_BROWSER_ERROR {err:#}");
            std::process::exit(3);
        }
    }
}

#[cfg(not(feature = "qishui-browser"))]
fn main() {
    println!(
        "QISHUI_BROWSER_SKIPPED 未启用 qishui-browser feature；\
         使用 cargo run -p mr-providers --features qishui-browser --example qishui_login_smoke"
    );
}
