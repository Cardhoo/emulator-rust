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
└── emu-app/    # Minimal CLI entry point (probe, validate, run, preview, bench-input, adb)
```

Planned crates for upcoming milestones: `emu-virtio` and `emu-audio` (`cpal`).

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

# Open the low-latency wgpu framebuffer preview window (synthetic 120 FPS test source)
cargo run -p emu-app -- preview --source synthetic --width 1280 --height 720 --fps 120

# Validate a keymapping profile and benchmark host dispatch latency
cargo run -p emu-app -- keymap-validate configs/default-keymap.toml
cargo run -p emu-app -- bench-input --profile configs/default-keymap.toml --events 50000

# Stream frames from an ADB endpoint (raw screencap fallback)
cargo run -p emu-app -- preview --source adb --addr 127.0.0.1:5555 --fps 10

# Talk directly to an ADB TCP endpoint using the pure-Rust client
cargo run -p emu-app -- adb-getprop --addr 127.0.0.1:5555 ro.build.version.release
cargo run -p emu-app -- adb-shell --addr 127.0.0.1:5555 "uname -a"
```

## Roadmap

- **Milestone 1 (Done):** Cargo workspace skeleton, core config/state machine, `VmBackend` trait + Windows WHPX capability probe + external QEMU/AOSP `x86_64` runner, pure-Rust async ADB TCP client, and CLI (`emu-app`).
- **Milestone 2 (Done):** Minimal low-latency `winit` + `wgpu` framebuffer window (`emu-gfx`) with reusable latest-frame ring buffer, synthetic/TCP/ADB frame sources, and a single-pass `egui` performance overlay (`emu-ui`).
- **Milestone 3 (Done):** Gaming keymapping and input injection engine (`emu-input`) with TOML profiles, 10-slot multi-touch allocator, diagonal-normalized WASD D-pad, auto-recentering FPS mouse aim, `virtio-input` multi-touch protocol B encoder, and latency benchmark CLI (`bench-input`).
- **Milestone 4:** Memory allocator tuning, CPU core pinning / thread priority, minimal `egui` control sidebar, and release benchmarking.

## Disclaimer

This project is an **independent clean-room implementation** written from scratch in Rust. It is **not** affiliated with, endorsed by, or derived from any commercial Android emulator vendor.

`emulator-rust` **does not** distribute Android OS system images, proprietary ARM binary translators, third-party vendor binaries, or copyrighted assets. Users must supply their own legally obtained AOSP `x86_64` images (or compatible open-source builds) to boot a guest environment.

## License

Dual-licensed under either of:

- **MIT License** ([LICENSE-MIT](LICENSE-MIT))
- **Apache License, Version 2.0** ([LICENSE-APACHE](LICENSE-APACHE))

at your option. Copyright © 2026 Cardhoo.
