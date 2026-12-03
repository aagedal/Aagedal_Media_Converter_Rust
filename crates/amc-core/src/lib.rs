pub mod audio_routing;
pub mod command;
pub mod crop;
pub mod metadata;
pub mod preset;
pub mod progress;
pub mod queue;
pub mod settings;

pub use audio_routing::{AudioRoutingConfig, AudioTrackRoute, ChannelDownmix};
pub use command::{FfmpegCommand, FfmpegCommandBuilder, TrimPlan, resolve_output_path};
pub use crop::{CropAspectPreset, CropRect};
pub use metadata::{
    AudioStream, C2paStatus, Chapter, DataStream, FrameRate, HdrInfo, MediaMetadata,
    MetadataDiffRow, Ratio, SubtitleStream, VideoStream, format_bitrate, format_bytes,
    format_duration, format_timecode,
};
pub use preset::{
    AnimatedStillFormat, AudioBitrate, AudioOnlyFormat, CodecAudioFormat, CodecContainer,
    CodecQualityLevel, CodecResolutionLimit, DnxHrContainer, DnxHrProfile, EncodingSpeed,
    ExportPreset, HardwareAccel, PresetOptions, ProResProfile, ProxyCodec, ProxyResolutionLimit,
    StreamCopyContainer, TvFramerateMode, TvResolutionLimit,
};
pub use progress::{FfmpegProgress, FfmpegProgressParser};
pub use queue::{ConversionStatus, QueueItem, QueueItemId, QueueState};
pub use settings::AppSettings;
