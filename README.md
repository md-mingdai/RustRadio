# RustRadio

RustRadio is a **native Rust rewrite** of [Mineradio](https://github.com/XxHuberrr/Mineradio-paused) 2.2.0:
an immersive desktop music player built around a cinematic camera, GPU particles, a lyric
stage and a 3D playlist shelf.

The goal is a near pixel- and motion-identical port of the original experience using only
Rust: `winit`/`eframe` + `egui` for the shell and UI, `wgpu`/WGSL for the scene and glass
effects, `cpal`/`symphonia` for audio, and native HTTP clients for the domestic music
providers. Spotify and other non-domestic providers are intentionally not included.

## Status

Milestone **M0**: workspace scaffold, splash scene, headless screenshot harness, and a
four-target GitHub Actions build matrix (Windows/Linux × x86_64/aarch64).

## Build

There is no local toolchain requirement. Everything is built in GitHub Actions:

- `.github/workflows/ci.yml` — `cargo check` / clippy on every push.
- `.github/workflows/build.yml` — four-target release builds, splash screenshots, and
  GitHub Releases for `v*` tags. Trigger it manually from the Actions tab.

`Cargo.lock` is bootstrapped once by the `bootstrap_lockfile` workflow input and committed.

## Layout

```
crates/mr-scene   wgpu scene runtime, WGSL shaders, glass/blur (no eframe)
crates/mr-app     eframe window, app core, UI
crates/mr-shot    headless screenshot tool (lavapipe-friendly)
```

## License

GPL-3.0-only, same as the original Mineradio. See [LICENSE](LICENSE) and [NOTICE.md](NOTICE.md).
This is an unofficial community rewrite and is not affiliated with the original author.