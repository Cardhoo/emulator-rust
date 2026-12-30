pub mod app;
pub mod frame;
pub mod input_bridge;
pub mod renderer;
pub mod source;

pub use app::{run_preview_window, PreviewConfig};
pub use frame::{Frame, FrameMetrics, FrameRingBuffer, PixelFormat};
pub use input_bridge::{map_keycode, map_mouse_button, normalize_pointer};
pub use renderer::{compute_aspect_scale, GpuPresenter, PresentModePref};
pub use source::{
    encode_raw_frame, parse_adb_screencap, read_raw_frame, spawn_adb_screencap_source,
    spawn_raw_tcp_source, spawn_synthetic_source, write_raw_frame, GfxError,
    SyntheticFrameGenerator, MAX_FRAME_BYTES, RAW_FRAME_HEADER_LEN, RAW_FRAME_MAGIC,
};
