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
  point cloud, star field, cover crossfades and the 3D playlist shelf rendered inside the
  scene (world-space cards, the tilted detail panel and its row planes).
- Cinematic beat analysis: the 4-band offline map (WebAudio-Q band renders, onset peak
  picking, the vendored music-tempo agent tracker, phase scan, local ghost grid, the
  sunset-boulevard soft-groove profile) and the DJ low-only map, cached as v1 tuples under
  `<config>/beatmaps/`, plus a live sonic monitor (8 bands, 6 kick windows, drum gate,
  noise-floor kick envelope) that schedules the beat camera in realtime.
- Home dashboard, search with NetEase / QQ / Kugou / Qishui tabs, player bar, queue/playlist
  panel, FX console, login modal, toasts and desktop lyrics (`Alt+L`).
- Real playback through `symphonia` + `cpal` with soft gain fades and an FFT-driven analyser.
  Local files can be dragged into the window; `.lrc` sidecars are picked up automatically.
- NetEase search, QR/Cookie login, streaming and lyrics; QQ/Kugou guest catalog search and
  free-track playback; Qishui public catalog search with automatic NetEase cross-source
  fallback. Paid/VIP tracks require the corresponding account cookie.
- Multi-platform login through a real Chromium bridge: system Chrome/Chromium/Edge/Brave
  detection (snap skipped), an optional embedded Chrome for Testing package, and the
  official login page of QQ / Kugou / Qishui opened in a dedicated profile with
  `--no-sandbox` and without `--enable-automation`, polling the cookie jar for the
  web-login + playback keys. Login traffic is serialized per platform (280-360 ms gaps).
- RustRadio's own settings page (titlebar gear): playback/tray/pointer behaviour, browser
  detection + embedded Chromium download/delete/custom path/profile cleanup, per-platform
  sessions with cookie paths, and an about tab documenting the browser policy.
- Global hotkeys (`Ctrl+Alt+Space/←/→/↑/↓/L`), single-instance lock, frameless window,
  embedded Noto Sans SC, and headless screenshots in CI.

Not yet ported: the Windows-only desktop embedding modes (WorkerW/Wallpaper Engine), the
self-updater install step, and some advanced FX controls. Qishui login drives the official
web player in a headful Chromium window (the reference's embedded bdms security host is
closed source); the captured cookie + page UA drive subsequent HTTP playback. The full
roadmap is in the plan file.

## Troubleshooting

- `wgpu error: Out of Memory` at launch: the scene renders into 4× MSAA HDR
  attachments. The renderer now caps the offscreen resolution at ~3.7 MP
  (`RUST_RADIO_SCENE_MAX_PIXELS`, default `3686400`) and automatically retries
  at a smaller size when the driver reports OutOfMemory. For very small GPUs
  also lower the multisampling: `RUST_RADIO_SCENE_MSAA=2` (or `1`).
  Example: `RUST_RADIO_SCENE_MSAA=2 RUST_RADIO_SCENE_MAX_PIXELS=1500000 ./mineradio`.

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