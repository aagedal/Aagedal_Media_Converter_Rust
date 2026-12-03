pub mod analytics;
pub mod binaries;
pub mod cinema;
pub mod converter;
pub mod filmstrip;
pub mod merge;
pub mod mpv;
pub mod probe;
pub mod thumbnail;
pub mod transcription;
pub mod upload;
pub mod watch_folder;
pub mod waveform;
pub mod ytdlp;

pub use analytics::{
    AnalyticsError, analyze_loudness, detect_silence, ffmpeg_supports_filter, measure_video_quality,
};
pub use binaries::{MediaBinaries, probe_tool_version};
pub use cinema::{run_dcp_package, run_image_sequence_export, run_imf_package};
pub use converter::{CancelFlag, ConversionError, ConversionEvent, run_conversion};
pub use filmstrip::{FilmstripError, extract_filmstrip_png};
pub use merge::{MergeError, run_merge};
pub use mpv::{MpvError, MpvFrame, MpvPlayer, MpvState};
pub use probe::{ProbeError, detect_c2pa_presence, probe_file};
pub use thumbnail::{ThumbnailError, extract_thumbnail_png};
pub use transcription::{
    TranscriptionError, TranscriptionResult, WhisperProgress, extract_whisper_wav,
    find_local_whisper_model, parse_whisper_progress_line, run_transcription,
};
pub use upload::{
    RcloneProgress, UploadError, list_rclone_remotes, parse_rclone_stats_line, run_rclone_upload,
};
pub use watch_folder::{WatchFolderScanner, is_supported_media_file};
pub use waveform::{WaveformError, extract_waveform_png};
pub use ytdlp::{YtDlpError, YtDlpProgress, build_ytdlp_args, parse_ytdlp_progress_line, run_download};
