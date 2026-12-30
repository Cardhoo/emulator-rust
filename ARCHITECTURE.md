# Architecture Specification

## 1. Overview & Motivation

Desktop Android emulators often carry substantial overhead unrelated to running Android applications: embedded browser engines (Chromium/Qt WebEngine) inside the player shell, bundled voice/streaming/chat SDKs, background update/notification daemons, telemetry pipelines, and legacy emulated storage/bus controllers. These choices commonly inflate disk footprint to several hundred megabytes, increase idle host memory usage, and add startup latency and frame-time jitter.

`emulator-rust` is a clean-room redesign focused exclusively on the essential host runtime required to run an Android `x86_64` guest efficiently:

- Native Rust host runtime with minimal dependencies and no embedded browser engines.
- Official OS hypervisor interfaces (WHPX on Windows) with no custom kernel-mode drivers.
- Modular trait-based boundaries so individual subsystems (VMM backend, rendering, input, ADB, UI) can be tested independently and swapped cleanly.
- Zero telemetry, zero ad integrations, and offline-first execution.

## 2. Core System Layers

```mermaid
flowchart LR
    subgraph Host["emu-app (Single Lightweight Host Process)"]
        CFG["emu-core (Config, State, Metrics)"]
        VMM["emu-vmm (VmBackend Trait & WHPX Probe)"]
        ADB["emu-adb (Pure-Rust Async TCP Client)"]
        GFX["emu-gfx (Planned M2: winit + wgpu)"]
        INP["emu-input (Planned M3: Keymap Engine)"]
        UI["emu-ui (Planned M4: egui Overlay)"]
    end

    subgraph Guest["User-Supplied AOSP x86_64 Guest"]
        KERNEL["Linux Kernel"]
        SF["SurfaceFlinger / Display"]
        ADBD["adbd (:5555)"]
        EV["/dev/input/event*"]
    end

    CFG --> VMM
    VMM --- KERNEL
    ADB <-->|"TCP 5555"| ADBD
    INP -.->|"Lock-free channel"| VMM
    VMM -.->|"virtio-input"| EV
    SF -.->|"Framebuffer / virtio-gpu"| GFX
    UI -.->|"Shared RenderPass"| GFX
```

### 2.1 Virtualization & Hypervisor Layer (`emu-vmm`)
- Defines the `VmBackend` trait (`start`, `stop`, `is_running`, `backend_name`) to decouple instance lifecycle management from the underlying hypervisor implementation.
- **Host Capability Probing:** Dynamically probes `WinHvPlatform.dll` (`WHvGetCapability` with `WHvCapabilityCodeHypervisorPresent`) on Windows so the binary starts cleanly even when Windows Hypervisor Platform is disabled or unavailable. Also reports logical CPU count and host physical memory.
- **Milestone 1 Execution Backend:** `QemuBackend` manages an external `qemu-system-x86_64` process with user-supplied AOSP `x86_64` kernel/disk images, automatically selecting `-accel whpx` (when enabled and available) or falling back to `-accel tcg`, wiring `virtio-blk` / `virtio-net` user-mode networking with ADB port forwarding (`127.0.0.1:<adb_port> -> guest:5555`), and ensuring graceful shutdown.
- **Future Native Backend:** A pure-Rust WHPX VMM using `windows-sys` / `windows` and `rust-vmm` (`virtio-queue`, `vm-memory`) can plug directly into `VmBackend` without changing upper layers.

### 2.2 Core Configuration & Lifecycle (`emu-core`)
- `InstanceConfig`: TOML-serializable schema covering instance identity, target ABI (`x86_64`), vCPU count, memory allocation, display geometry/DPI/FPS cap, ADB port, and hypervisor backend settings.
- Strict validation (`validate()`) checks bounds (non-empty name, `cpus >= 1`, `memory_mb >= 512`, sensible resolution/DPI/FPS, non-zero ADB port, and file path sanity when provided).
- `InstanceState` & `InstanceStateMachine`: explicit state transitions (`Stopped -> Starting -> Running -> Stopping -> Stopped`, plus `Error` recovery to `Stopped`), preventing invalid double-starts or inconsistent state.
- Typed errors via `thiserror` and lightweight startup timing metrics.

### 2.3 Pure-Rust ADB Bridge (`emu-adb`)
- Implements the Android Debug Bridge TCP wire protocol directly over `tokio::net::TcpStream`, avoiding reliance on large external ADB binaries:
  - 24-byte packet header encoding/decoding (`command`, `arg0`, `arg1`, `data_length`, `data_checksum`, `magic = command ^ 0xFFFF_FFFF`).
  - Handshake (`CNXN`), stream lifecycle (`OPEN`, `OKAY`, `WRTE`, `CLSE`), and explicit error reporting when the peer requires RSA `AUTH`.
- Provides high-level async helpers: `shell`, `getprop`, and `screencap` (raw stream).
- Tested against an in-process mock ADB TCP server for deterministic CI verification.

### 2.4 Graphics & Rendering Pipeline (`emu-gfx`, Milestone 2)
- Single `winit` window backed by a `wgpu` swapchain (Vulkan / Direct3D 12 auto-selection).
- Low-latency presentation modes (`Mailbox` / `Immediate` / `Fifo` fallback) with a reusable latest-frame ring buffer (`FrameRingBuffer`) that keeps only the freshest image and recycles pixel buffers to avoid steady-state heap allocations.
- Single fullscreen-triangle WGSL shader (`present.wgsl`) with aspect-ratio-preserving scaling and GPU-side BGRA/RGBA handling.
- Frame ingestion sources: animated `SyntheticFrameGenerator` (for local pacing/latency testing), length-prefixed `EFR1` raw TCP stream (`spawn_raw_tcp_source`), and raw Android `screencap` v1/v2 fallback over `emu-adb`.
- Rolling fixed-window `FrameMetrics` tracker computing FPS, last frame time, and `p95`/`p99` percentiles without per-frame allocations.

### 2.5 Performance Overlay (`emu-ui`, Milestone 2)
- Lightweight immediate-mode `egui` overlay rendered inside the same `wgpu` render pass as the guest framebuffer (zero extra window layers or frame copies).
- Toggleable live via `F1` (`Esc` closes cleanly).

### 2.6 Input & Keymapping Engine (`emu-input`, Milestone 3)
- Clean-room TOML keymapping profiles (`KeymapProfile`) mapping keyboard, mouse, and aim toggles to normalized `0.0..=1.0` guest coordinates.
- Deterministic 10-slot multi-touch allocator with zero-allocation hot-path latency histogram (`LatencyHistogram`).
- Core gaming primitives: multi-touch tap slots, unit-vector normalized WASD virtual D-pad, FPS relative mouse-lock camera drag with automatic bound recentering, and `F2` Game/Cursor mode toggle releasing all active slots cleanly.
- `InputSink` trait and `encode_virtio_touch` encoding to Linux multi-touch protocol B (`EV_ABS` / `ABS_MT_*`, `SYN_REPORT`) ready for `virtio-input`.

### 2.7 UI Controls, CPU Pinning & Host Metrics (Milestone 4)
- Collapsible right-hand `egui` control sidebar (`draw_control_sidebar`, toggled via `F4`) exposing runtime metrics, live FPS preset switching (`60/90/120/144/240` via lock-free `AtomicU32`), overlay toggle (`F1`), Game/Cursor indicator (`F2`), and clean quit (`Esc`).
- `emu-core::perf` provides core list parsing (`"0,1,2,3"`), OS affinity bitmask conversion, Windows thread/process CPU pinning (`SetThreadAffinityMask` / `SetProcessAffinityMask`), above-normal render thread priority (`SetThreadPriority`), and live working-set RSS reporting (`K32GetProcessMemoryInfo`).
- `emu-gfx` honors `WGPU_BACKEND` via `wgpu::util::backend_bits_from_env()` for reproducible backend benchmarking (e.g., `dx12` vs `vulkan`).
- Release profile uses `opt-level = 3`, `lto = "thin"`, `codegen-units = 1`, `strip = true`, and `panic = "abort"`.

### 2.8 VirtIO Input Transport & Live Host Bridge (`emu-virtio`, Milestone 5)
- Exact 8-byte VirtIO 1.2 `virtio_input_event` wire codec (`encode_input_event` / `decode_input_event`), multi-touch axis descriptor (`VirtioInputConfig`), and bounded drop-counting queue (`VirtioEventQueue`).
- Non-blocking `TcpVirtioInputSink` streaming framed `EIN1` batches on a dedicated writer thread so network backpressure never stalls frame pacing.
- `emu-gfx::input_bridge` maps `winit` keys, buttons, raw mouse deltas, and letterboxed pointer coordinates directly into `KeymapEngine`, with translucent touch-point indicators rendered inside the same `wgpu` pass.

### 2.9 Low-Latency Audio Subsystem (`emu-audio`, Milestone 6)
- Lock-free `AudioControl` (atomic mute and `0..=200%` volume gain) readable directly from real-time audio callbacks.
- Bounded interleaved PCM `AudioRingBuffer` (`try_lock()` consumer prevents OS audio thread blocking and zero-fills silence on underrun).
- Compact 16-byte `EAU1` TCP PCM stream decoder (`i16` / `f32`) matching `EFR1` (video) and `EIN1` (input).
- Cross-platform host output via `cpal` supporting `F32`, `I16`, and `U16` device formats.

### 2.10 Unified Session Runner (Milestone 7)
- `emu-app session` coordinates `InstanceController` (`emu-vmm`), video ingestion (`EFR1` / synthetic / ADB fallback), live `KeymapEngine` + `TcpVirtioInputSink` (`EIN1`), host audio output (`EAU1` + `AudioControl` mute/volume in the sidebar via `F5`), and coordinated shutdown on window close.

### 2.11 Official AOSP / Android SDK Backend & APK Management (Milestone 8)
- `emu-vmm::avd` (`AvdBackend`) discovers locally installed Android SDKs and AVDs, launching the official AOSP/gfxstream emulator with lean flags (`-gpu host`, `-no-boot-anim`, `-no-snapshot-save`, `-no-metrics`).
- `emu-adb` implements the ADB `sync:` wire protocol (`SEND` / `DATA` / `DONE` / `OKAY`) for pure-Rust APK upload and installation (`install_apk`), launcher execution (`launch_package`), and touch input fallback (`input_tap` / `input_swipe`).

### 2.12 Authenticated ADB Server Client & Display Scaling (Milestone 9)
- `emu-adb::server` (`AdbServerClient`) implements the standard 4-hex-prefixed smart-socket protocol (`127.0.0.1:5037`) so authenticated Play Store AVDs and USB/Wi-Fi devices work seamlessly with automatic fallback when direct TCP `adbd` requests `A_AUTH`.
- `AvdBackend` passes `-dpi-device` and `-prop qemu.sf.lcd_density` alongside `-skin <width>x<height>` to avoid oversized mobile density on landscape desktop displays.

### 2.13 Interactive Controls Editor & Keymap Hints (Milestone 10)
- `emu-ui::editor` adds a dark right-hand Controls Editor panel (`F6` / `--editor`) with `Keyboard & Mouse` / `Gamepad` tabs, drag-and-drop viewport handles for `Tap`, `RepeatedTap`, `D-Pad`, `Aim`, and `Swipe` bindings, an inline inspector (key, coordinates, radius, sensitivity, interval, delete), and TOML Save/Reset with live `KeymapEngine::replace_profile` hot-reload.
- `draw_keymap_hints` (`F7`) renders semi-transparent on-screen control badges over the guest viewport during play.

## 3. Workspace Layout

```text
emulator-rust/
├── Cargo.toml                  # Virtual workspace + shared dependencies & release profile
├── ARCHITECTURE.md             # This technical specification
├── README.md                   # Project overview, quickstart, and disclaimer
├── LICENSE-MIT                 # MIT license
├── LICENSE-APACHE              # Apache 2.0 license
├── configs/
│   └── default-instance.toml   # Sample AOSP x86_64 instance configuration
└── crates/
    ├── emu-core/               # Domain config, validation, state machine, error types
    ├── emu-vmm/                # VmBackend trait, host/WHPX probe, QEMU/AOSP runner
    ├── emu-adb/                # Pure-Rust async ADB TCP client & protocol codec
    ├── emu-ui/                 # Minimal immediate-mode egui performance overlay
    ├── emu-gfx/                # Low-latency winit + wgpu presenter & frame ring buffer
    ├── emu-input/              # Gaming keymapping engine & virtio-input encoder
    ├── emu-virtio/             # VirtIO 1.2 input wire codec, queue & EIN1 TCP sink
    ├── emu-audio/              # Low-latency PCM ring buffer, EAU1 stream & cpal output
    └── emu-app/                # Lean CLI entry point
```

## 4. Clean-Room & Legal Boundaries

| Area | Approach | Rationale |
|---|---|---|
| Host controller, config, CLI, ADB client, UI, keymapper | 100% pure Rust | Maximizes performance, memory safety, and minimal footprint. |
| Hypervisor kernel interface | Reuse OS API (WHPX on Windows) | Eliminates custom kernel-mode drivers and signing overhead. |
| Guest OS (`kernel`, `system.img`, `userdata.img`) | User-supplied legal AOSP `x86_64` images | Never bundled in this repository; avoids licensing and distribution issues. |
| ARM / ARM64 binary translation | Out of scope for MVP | Focuses on native `x86_64` ABI; proprietary binary translators are never used or bundled. |
| 3D API translation (future) | Evaluate standard open-source stacks (e.g., `virtio-gpu` + Apache 2.0 pipelines) | Avoids reimplementing full shader compilers and graphics drivers from scratch unnecessarily. |

## 5. Resource Budget Targets (Host Overhead Excluding Guest RAM)

| Metric | Target | Measured (v0.1.0 Release) |
|---|---|---|
| Release host binary size | < 25 MiB (LTO, stripped) | **9.56 MiB** (`10,021,376` bytes) |
| Headless host RSS (no GPU driver) | < 80–120 MiB | **12.89 MiB** |
| Preview RSS (incl. GPU driver ICD) | — | **197.2 MiB** (DX12) / **292.2 MiB** (Vulkan) |
| Custom kernel drivers | None | None |
| Telemetry / ad / RTC services | None (0 MiB, 0 background connections) | None |
| Host input-to-enqueue latency (p99) | < 1 ms | **0.100 µs** |

## 6. Milestone Roadmap

1. **Milestone 1:** Workspace skeleton, `emu-core`, `emu-vmm` (`VmBackend` + WHPX probe + external QEMU/AOSP runner), `emu-adb` pure-Rust TCP client, and `emu-app` CLI.
2. **Milestone 2:** `emu-gfx` minimal low-latency `winit` + `wgpu` framebuffer window and `emu-ui` basic performance overlay.
3. **Milestone 3:** `emu-input` gaming keymapping engine, multi-touch/D-pad/aim state machines, and latency benchmarking.
4. **Milestone 4:** Memory/allocator tuning, CPU pinning, minimal control sidebar, and comparative release benchmarks.
