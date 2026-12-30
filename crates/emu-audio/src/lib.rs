pub mod control;
pub mod output;
pub mod protocol;
pub mod ring;

pub use control::AudioControl;
pub use output::{list_output_devices, AudioError, AudioOutput};
pub use protocol::{
    encode_pcm_i16_packet, read_audio_packet, spawn_tcp_audio_source, spawn_test_tone_source,
    AudioPacket, AUDIO_HEADER_LEN, AUDIO_MAGIC, MAX_AUDIO_PACKET_BYTES,
};
pub use ring::{AudioRingBuffer, PcmFormat};
