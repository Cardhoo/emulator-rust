# emulator-rust

A lightweight, modular, clean-room Android emulator host runtime built in **Rust**.

Designed as an efficient alternative to bloated commercial desktop Android emulators, `emulator-rust` eliminates embedded web engines, voice/streaming SDKs, ad frameworks, and background telemetry services in favor of a lean native architecture targeting low memory overhead, fast startup, and responsive input.

## Design Goals

- **Lean host footprint:** Target release host binary under **25 MiB** (vs. hundreds of MiB in typical browser-backed desktop emulators).
- **Low host RAM overhead:** Target **< 80–120 MiB** of host memory outside the allocated guest RAM.
- **Zero bloat & offline-first:** No embedded Chromium/WebEngine, no RTC/chat SDKs, no ads, and no telemetry.
- **No custom kernel drivers:** Uses official OS hypervisor APIs (Windows Hypervisor Platform / WHPX) with a clean `VmBackend` abstraction.
- **Modular workspace:** Clean separation between configuration/state, hypervisor management, pure-Rust ADB protocol, graphics, input/keymapping, and UI.

## Architecture Overview

See [ARCHITECTURE.md](ARCHITECTURE.md) for the complete technical design.

```text
crates/
├── emu-core/   # Instance configuration (TOML), validation, lifecycle state machine, errors
├── emu-vmm/    # VmBackend trait, host/WHPX capability probe, QEMU/AOSP runner backend
├── emu-adb/    # Pure-Rust async ADB TCP client (CNXN, OPEN, WRTE, OKAY, CLSE)
├── emu-ui/     # Minimal immediate-mode egui performance overlay
├── emu-gfx/    # Low-latency winit + wgpu framebuffer presenter & frame ring buffer
├── emu-input/  # Gaming keymapping engine, multi-touch slots & virtio-input encoder
├── emu-virtio/ # VirtIO 1.2 input event wire codec, bounded queue & EIN1 TCP sink
├── emu-audio/  # Low-latency PCM ring buffer, EAU1 TCP stream & cpal host output
└── emu-app/    # Minimal CLI entry point (probe, validate, run, preview, bench-input, audio, adb)
```

## Prerequisites

- **Rust toolchain** (1.78+ recommended, stable)
- **Windows 10/11 (x86_64)** for WHPX probing and hardware-accelerated guest execution (enable *Windows Hypervisor Platform* to run hardware-accelerated VMs)
- **Optional for running guests in Milestone 1:**
  - `qemu-system-x86_64` on `PATH` (or specified via `hypervisor.qemu_binary`)
  - A legal, user-supplied AOSP `x86_64` kernel / system image

## Quickstart

```bash
# Build and test the workspace
cargo check --workspace
cargo test --workspace

# Inspect host CPU, memory, and WHPX capability
cargo run -p emu-app -- probe

# Generate a starter instance config
cargo run -p emu-app -- init-config instance.toml

# Validate an instance config
cargo run -p emu-app -- validate instance.toml

# Launch a configured AOSP x86_64 instance (requires QEMU and user-supplied images)
cargo run -p emu-app -- run instance.toml

# Build optimized release binary
cargo build --release -p emu-app

# Detect local Android SDK and configured AVDs
cargo run --release -p emu-app -- avd-list

# List authenticated devices and adjust live guest display resolution/DPI
cargo run --release -p emu-app -- adb-devices
cargo run --release -p emu-app -- adb-display --addr 127.0.0.1:5555 --width 1600 --height 900 --dpi 240

# Install and launch an APK on a running Android guest via pure-Rust ADB
cargo run --release -p emu-app -- adb-install --addr 127.0.0.1:5555 path/to/app.apk
cargo run --release -p emu-app -- adb-launch --addr 127.0.0.1:5555 com.example.app

# Open the emulator window with the interactive dark Controls Editor (drag-and-drop buttons, D-pad, Aim, Swipe, Save/Reset TOML)
cargo run --release -p emu-app -- session configs/default-instance.toml --no-vm --keymap configs/default-keymap.toml --editor

# Open the preview window with live keymapping, visual touch dots, sidebar, and optional EIN1 virtio-input stream
cargo run --release -p emu-app -- preview --source synthetic --keymap configs/default-keymap.toml --sidebar --high-priority --pin-cores 0,1,2,3
# (add --input-addr 127.0.0.1:5577 to stream VirtIO 1.2 input events over TCP)

# Select a specific graphics backend when benchmarking (vulkan | dx12)
WGPU_BACKEND=dx12 cargo run --release -p emu-app -- preview --source synthetic --max-frames 180

# List host audio output devices and run a short tone test
cargo run --release -p emu-app -- audio-devices
cargo run --release -p emu-app -- audio-test --freq 440 --seconds 1 --volume 20

# Validate a keymapping profile and benchmark host dispatch latency
cargo run --release -p emu-app -- keymap-validate configs/default-keymap.toml
cargo run --release -p emu-app -- bench-input --profile configs/default-keymap.toml --events 100000

# Stream frames from an ADB endpoint (raw screencap fallback)
cargo run -p emu-app -- preview --source adb --addr 127.0.0.1:5555 --fps 10

# Talk directly to an ADB TCP endpoint using the pure-Rust client
cargo run -p emu-app -- adb-getprop --addr 127.0.0.1:5555 ro.build.version.release
cargo run -p emu-app -- adb-shell --addr 127.0.0.1:5555 "uname -a"
```

## Measured Release Benchmarks (v0.1.0)

Measured on Windows `x86_64` (8 logical CPUs, 16 GiB RAM, NVIDIA GeForce GTX 1650):

| Metric | Measured Result |
|---|---|
| Release host binary (`emu-app`, LTO + strip + `panic=abort`) | **9.56 MiB** (`10,021,376` bytes) |
| Headless host RSS (`bench-input`, 100,000 events) | **12.89 MiB** |
| Input dispatch latency (`p50` / `p95` / `p99`) | **0.100 µs / 0.100 µs / 0.100 µs** |
| Preview 1280×720 (`WGPU_BACKEND=vulkan`, Mailbox, 180 frames) | **101.4 FPS**, `p95 16.81 ms`, **292.2 MiB** RSS *(incl. GPU driver)* |
| Preview 1280×720 (`WGPU_BACKEND=dx12`, Mailbox, 180 frames) | **69.2 FPS**, `p95 16.93 ms`, **197.2 MiB** RSS *(incl. GPU driver)* |

*Note: GPU preview working set includes the OS graphics runtime and GPU driver ICD loaded into the process address space; headless Rust runtime overhead without a GPU driver is ~13 MiB.*

## Roadmap

- **Milestone 1 (Done):** Cargo workspace skeleton, core config/state machine, `VmBackend` trait + Windows WHPX capability probe + external QEMU/AOSP `x86_64` runner, pure-Rust async ADB TCP client, and CLI (`emu-app`).
- **Milestone 2 (Done):** Minimal low-latency `winit` + `wgpu` framebuffer window (`emu-gfx`) with reusable latest-frame ring buffer, synthetic/TCP/ADB frame sources, and a single-pass `egui` performance overlay (`emu-ui`).
- **Milestone 3 (Done):** Gaming keymapping and input injection engine (`emu-input`) with TOML profiles, 10-slot multi-touch allocator, diagonal-normalized WASD D-pad, auto-recentering FPS mouse aim, `virtio-input` multi-touch protocol B encoder, and latency benchmark CLI (`bench-input`).
- **Milestone 4 (Done):** Windows CPU affinity/pinning and thread priority controls (`emu-core::perf`), live host RSS reporting, collapsible `egui` control sidebar (`F4`, live target FPS presets & mode toggle), `WGPU_BACKEND` override, lean release profile (`panic = "abort"`, thin LTO, stripped), and measured release benchmarks.
- **Milestone 5 (Done):** VirtIO 1.2 input wire codec, bounded event queue, and non-blocking `EIN1` TCP sink (`emu-virtio`); live `winit` keyboard/mouse bridge with letterboxed viewport normalization, `KeymapEngine` integration, and translucent multi-touch indicators inside `emu-gfx` / `emu-ui`.
- **Milestone 6 (Done):** Low-latency PCM audio subsystem (`emu-audio`) with lock-free mute/volume controls, non-blocking `try_lock` ring buffer, `EAU1` TCP audio framing, `cpal` host output, and CLI commands (`audio-devices`, `audio-test`).
- **Milestone 7 (Done):** Unified `session` runner tying together `InstanceController`, `EFR1` video, `EIN1` input, `EAU1` audio, live `F5` mute / `0..=200%` volume slider controls in the `egui` sidebar, and clean coordinated shutdown.
- **Milestone 8 (Done):** Official Android SDK / AOSP (`gfxstream`) `AvdBackend` with auto-detection (`avd-list`, `-gpu host`, `-no-metrics`, `-no-boot-anim`), pure-Rust ADB `sync:` file push, `adb-install`, `adb-launch`, and `adb-tap` commands.
- **Milestone 9 (Done):** Pure-Rust ADB host-server smart-socket client (`127.0.0.1:5037`) with automatic fallback on `A_AUTH` for authenticated Google Play AVDs, `A_VERSION_SKIP_CHECKSUM` (`checksum = 0`) support verified live against Android 17 (`x86_64,arm64-v8a`), AVD boot DPI alignment (`-dpi-device` + `qemu.sf.lcd_density`), and `adb-devices` / `adb-display` commands.
- **Milestone 10 (Done):** Interactive dark **Controls Editor** (`emu-ui::editor`, toggle `F6`) with drag-and-drop placement on the game viewport, `Tap spot`, `Repeated tap`, `D-pad (WASD)`, `Aim / pan`, and `Swipe` controls, inline key/sensitivity inspector, live `F7` on-screen keymap hints, and TOML Save/Reset with hot-reload into `KeymapEngine`.

## Disclaimer

This project is an **independent clean-room implementation** written from scratch in Rust. It is **not** affiliated with, endorsed by, or derived from any commercial Android emulator vendor.

`emulator-rust` **does not** distribute Android OS system images, proprietary ARM binary translators, third-party vendor binaries, or copyrighted assets. Users must supply their own legally obtained AOSP `x86_64` images (or compatible open-source builds) to boot a guest environment.

## License

Dual-licensed under either of:

- **MIT License** ([LICENSE-MIT](LICENSE-MIT))
- **Apache License, Version 2.0** ([LICENSE-APACHE](LICENSE-APACHE))

at your option. Copyright © 2026 Cardhoo.
