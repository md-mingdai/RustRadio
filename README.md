# RustRadio

RustRadio is a **native Rust rewrite** of [Mineradio](https://github.com/XxHuberrr/Mineradio-paused) 2.2.0:
an immersive desktop music player built around a cinematic camera, GPU particles, a lyric
stage and a 3D playlist shelf.

The goal is a near pixel- and motion-identical port of the original experience using only
Rust: `winit`/`eframe` + `egui` for the shell and UI, `wgpu`/WGSL for the scene and glass
effects, `cpal`/`symphonia` for audio, and native HTTP clients for the domestic music
providers. Spotify and other non-domestic providers are intentionally not included.

## Status

Current build includes:

- Native splash shader, cinematic orbit/beat camera, 13 particle presets, the requiem skull
  point cloud, star field, cover crossfades and a 3D playlist shelf.
- Home dashboard, search with NetEase / QQ / Kugou / Qishui tabs, player bar, queue/playlist
  panel, FX console, login modal, toasts and desktop lyrics (`Alt+L`).
- Real playback through `symphonia` + `cpal` with soft gain fades and an FFT-driven analyser.
  Local files can be dragged into the window; `.lrc` sidecars are picked up automatically.
- NetEase search, QR/Cookie login, streaming and lyrics; QQ/Kugou guest catalog search and
  free-track playback; Qishui public catalog search with automatic NetEase cross-source
  fallback. Paid/VIP tracks require the corresponding account cookie.
- Global hotkeys (`Ctrl+Alt+Space/←/→/↑/↓/L`), single-instance lock, frameless window,
  embedded Noto Sans SC, and headless screenshots in CI.

Not yet ported: the Windows-only desktop embedding modes (WorkerW/Wallpaper Engine), tray
menu, in-app updater, and some advanced FX controls. The full roadmap is in the plan file.

## Build

There is no local toolchain requirement. Everything is built in GitHub Actions:

- `.github/workflows/ci.yml` — `cargo check` / clippy on every push, plus live NetEase/QQ/
  Kugou/Qishui smoke tests and QR generation checks.
- `.github/workflows/build.yml` — four-target release builds, headless screenshots, and
  GitHub Releases for `v*` tags. Trigger it manually from the Actions tab.
- `.github/workflows/shots.yml` — fast screenshot-only runs for visual iteration.

`Cargo.lock` is bootstrapped from the `bootstrap_lockfile` workflow input and committed.

## Layout

```
crates/mr-scene      wgpu scene runtime, WGSL shaders, particles/skull/shelf backdrop
crates/mr-audio      symphonia decode + cpal output + rustfft analyser
crates/mr-providers  NetEase / QQ / Kugou / Qishui clients and login
crates/mr-app        eframe window, app core, egui UI, lyrics, desktop shell
crates/mr-shot       headless screenshot tool (lavapipe-friendly)
```

## License

GPL-3.0-only, same as the original Mineradio. See [LICENSE](LICENSE) and [NOTICE.md](NOTICE.md).
This is an unofficial community rewrite and is not affiliated with the original author.