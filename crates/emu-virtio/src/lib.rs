pub mod input;
pub mod transport;

pub use input::{
    decode_input_event, encode_input_event, AbsAxisConfig, VirtioError, VirtioEventQueue,
    VirtioInputConfig, VIRTIO_INPUT_EVENT_SIZE,
};
pub use transport::{TcpVirtioInputSink, INPUT_STREAM_MAGIC};
