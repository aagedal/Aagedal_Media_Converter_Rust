use crate::metadata::AudioStream;
use crate::mxf_broadcast::McaStandardAudioElement;
use crate::preset::ExportPreset;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ChannelDownmix {
    #[default]
    Original,
    Stereo,
    Mono,
}

impl ChannelDownmix {
    pub fn label(self) -> &'static str {
        match self {
            Self::Original => "Orig",
            Self::Stereo => "Stereo",
            Self::Mono => "Mono",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Original => Self::Stereo,
            Self::Stereo => Self::Mono,
            Self::Mono => Self::Original,
        }
    }

    pub fn channel_count(self) -> Option<u32> {
        match self {
            Self::Original => None,
            Self::Stereo => Some(2),
            Self::Mono => Some(1),
        }
    }
}

/// Per-track audio codec override (ported from Swift `AudioTrackEncoding`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum AudioTrackEncoding {
    #[default]
    Preset,
    Copy,
    Aac128,
    Aac192,
    Aac256,
    Aac320,
}

impl AudioTrackEncoding {
    pub const ALL: &'static [Self] = &[
        Self::Preset,
        Self::Copy,
        Self::Aac128,
        Self::Aac192,
        Self::Aac256,
        Self::Aac320,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Preset => "Preset",
            Self::Copy => "Copy",
            Self::Aac128 => "AAC 128k",
            Self::Aac192 => "AAC 192k",
            Self::Aac256 => "AAC 256k",
            Self::Aac320 => "AAC 320k",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Preset => Self::Copy,
            Self::Copy => Self::Aac128,
            Self::Aac128 => Self::Aac192,
            Self::Aac192 => Self::Aac256,
            Self::Aac256 => Self::Aac320,
            Self::Aac320 => Self::Preset,
        }
    }

    pub fn aac_bitrate_kbps(self) -> Option<u32> {
        match self {
            Self::Aac128 => Some(128),
            Self::Aac192 => Some(192),
            Self::Aac256 => Some(256),
            Self::Aac320 => Some(320),
            Self::Preset | Self::Copy => None,
        }
    }
}

/// Per-track broadcast MXF MCA soundfield label override
/// (ported from Swift `AudioRoutingView` MCA labels menu).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum AudioTrackMcaOverride {
    #[default]
    Auto,
    Mono,
    Stereo,
    DualMono,
    LtRt,
    Surround51,
    Surround71,
    Clear,
}

impl AudioTrackMcaOverride {
    pub const ALL: &'static [Self] = &[
        Self::Auto,
        Self::Mono,
        Self::Stereo,
        Self::DualMono,
        Self::LtRt,
        Self::Surround51,
        Self::Surround71,
        Self::Clear,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "MCA: Auto",
            Self::Mono => "MCA: Mono",
            Self::Stereo => "MCA: Stereo",
            Self::DualMono => "MCA: Dual Mono",
            Self::LtRt => "MCA: Lt-Rt",
            Self::Surround51 => "MCA: 5.1",
            Self::Surround71 => "MCA: 7.1",
            Self::Clear => "MCA: None",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Auto => Self::Mono,
            Self::Mono => Self::Stereo,
            Self::Stereo => Self::DualMono,
            Self::DualMono => Self::LtRt,
            Self::LtRt => Self::Surround51,
            Self::Surround51 => Self::Surround71,
            Self::Surround71 => Self::Clear,
            Self::Clear => Self::Auto,
        }
    }
}

/// Whole-graph channel transformation operation (ported from Swift `AudioChannelOperation`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AudioChannelOperation {
    /// Merge two (or more) mono tracks into a single stereo track via `amerge` + `pan=stereo`.
    MergeToStereo(Vec<usize>),
    /// Split one stereo track into two mono tracks (`L` and `R`) via `channelsplit`.
    SplitToMono {
        stream_index: usize,
        layout: String,
    },
    /// Swap Left and Right channels on a stereo track via `pan=stereo|c0=c1|c1=c0`.
    SwapChannels(usize),
    /// Extract a single channel index from a track into mono via `pan=mono|c0=cN`.
    ExtractChannel {
        stream_index: usize,
        channel_index: usize,
    },
}

impl AudioChannelOperation {
    pub fn label(&self) -> String {
        match self {
            Self::MergeToStereo(idxs) => {
                let list = idxs
                    .iter()
                    .map(|i| format!("#{}", i + 1))
                    .collect::<Vec<_>>()
                    .join("+");
                format!("Merge {list} → Stereo")
            }
            Self::SplitToMono { stream_index, .. } => {
                format!("Split #{} → 2× Mono", stream_index + 1)
            }
            Self::SwapChannels(idx) => format!("Swap L/R (#{})", idx + 1),
            Self::ExtractChannel {
                stream_index,
                channel_index,
            } => format!("Extract #{} Ch{}", stream_index + 1, channel_index + 1),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioTrackRoute {
    /// 0-based index among audio streams (`0:a:{source_audio_index}`).
    pub source_audio_index: usize,
    pub enabled: bool,
    pub downmix: ChannelDownmix,
    pub custom_title: Option<String>,
    #[serde(default)]
    pub encoding: AudioTrackEncoding,
    #[serde(default)]
    pub mca_override: AudioTrackMcaOverride,
    #[serde(default)]
    pub mca_audio_element: Option<McaStandardAudioElement>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioRoutingConfig {
    pub mute_all: bool,
    pub mixdown_to_stereo: bool,
    pub tracks: Vec<AudioTrackRoute>,
    #[serde(default)]
    pub channel_operation: Option<AudioChannelOperation>,
}

impl AudioRoutingConfig {
    pub fn from_streams(streams: &[AudioStream]) -> Self {
        Self {
            mute_all: false,
            mixdown_to_stereo: false,
            tracks: streams
                .iter()
                .enumerate()
                .map(|(idx, _)| AudioTrackRoute {
                    source_audio_index: idx,
                    enabled: true,
                    downmix: ChannelDownmix::Original,
                    custom_title: None,
                    encoding: AudioTrackEncoding::Preset,
                    mca_override: AudioTrackMcaOverride::Auto,
                    mca_audio_element: None,
                })
                .collect(),
            channel_operation: None,
        }
    }

    pub fn enabled_tracks(&self) -> Vec<&AudioTrackRoute> {
        if self.mute_all {
            return Vec::new();
        }
        self.tracks.iter().filter(|t| t.enabled).collect()
    }

    pub fn is_custom(&self) -> bool {
        if self.mute_all || self.mixdown_to_stereo || self.channel_operation.is_some() {
            return true;
        }
        for (pos, track) in self.tracks.iter().enumerate() {
            if !track.enabled
                || track.source_audio_index != pos
                || track.downmix != ChannelDownmix::Original
                || track.custom_title.is_some()
                || track.encoding != AudioTrackEncoding::Preset
                || track.mca_override != AudioTrackMcaOverride::Auto
                || track.mca_audio_element.is_some()
            {
                return true;
            }
        }
        false
    }

    pub fn has_encoding_overrides(&self) -> bool {
        self.tracks
            .iter()
            .any(|t| t.enabled && t.encoding != AudioTrackEncoding::Preset)
    }

    pub fn toggle_track(&mut self, pos: usize) {
        if let Some(track) = self.tracks.get_mut(pos) {
            track.enabled = !track.enabled;
            if track.enabled {
                self.mute_all = false;
            }
        }
    }

    pub fn cycle_downmix(&mut self, pos: usize) {
        if let Some(track) = self.tracks.get_mut(pos) {
            track.downmix = track.downmix.next();
        }
    }

    pub fn cycle_encoding(&mut self, pos: usize) {
        if let Some(track) = self.tracks.get_mut(pos) {
            track.encoding = track.encoding.next();
        }
    }

    pub fn cycle_mca_override(&mut self, pos: usize) {
        if let Some(track) = self.tracks.get_mut(pos) {
            track.mca_override = track.mca_override.next();
        }
    }

    pub fn move_up(&mut self, pos: usize) {
        if pos > 0 && pos < self.tracks.len() {
            self.tracks.swap(pos - 1, pos);
        }
    }

    pub fn move_down(&mut self, pos: usize) {
        if pos + 1 < self.tracks.len() {
            self.tracks.swap(pos, pos + 1);
        }
    }

    /// Counts enabled source tracks with > 2 channels that do not have stereo/mono downmix enabled.
    pub fn surround_tracks_without_downmix(&self, streams: &[AudioStream]) -> usize {
        if self.mute_all || self.mixdown_to_stereo || self.channel_operation.is_some() {
            return 0;
        }
        self.tracks
            .iter()
            .filter(|t| {
                t.enabled
                    && t.downmix == ChannelDownmix::Original
                    && streams
                        .get(t.source_audio_index)
                        .and_then(|s| s.channels)
                        .is_some_and(|ch| ch > 2)
            })
            .count()
    }

    /// Toggles stereo downmix for all surround (> 2 ch) source tracks.
    pub fn toggle_all_surround_downmix(&mut self, streams: &[AudioStream]) {
        let should_downmix = self.surround_tracks_without_downmix(streams) > 0;
        for track in &mut self.tracks {
            let is_surround = streams
                .get(track.source_audio_index)
                .and_then(|s| s.channels)
                .is_some_and(|ch| ch > 2);
            if is_surround {
                track.downmix = if should_downmix {
                    ChannelDownmix::Stereo
                } else {
                    ChannelDownmix::Original
                };
            }
        }
    }

    /// Validates routing configuration against the active preset & source streams
    /// (ported from Swift `AudioRoutingService.validateRoutingConfig`).
    pub fn validate_for_preset(
        &self,
        preset: ExportPreset,
        streams: &[AudioStream],
    ) -> Vec<String> {
        let mut messages = Vec::new();
        if matches!(preset, ExportPreset::VideoLoop | ExportPreset::AnimatedStill | ExportPreset::ImageSequence) {
            messages.push(format!(
                "Note: {} preset omits audio. Routing settings will not affect output.",
                preset.display_name()
            ));
            return messages;
        }
        if matches!(preset, ExportPreset::WaveformVideo) {
            messages.push(
                "Warning: Audio routing is not compatible with Waveform Video and will be ignored."
                    .into(),
            );
            return messages;
        }
        if self.mute_all || self.enabled_tracks().is_empty() {
            messages.push("Warning: No audio tracks enabled. Output will contain no audio.".into());
            return messages;
        }
        if preset == ExportPreset::StreamCopy {
            let has_filtered = self.channel_operation.is_some()
                || self.mixdown_to_stereo
                || self.enabled_tracks().iter().any(|t| {
                    t.downmix != ChannelDownmix::Original
                        && t.encoding.aac_bitrate_kbps().is_none()
                });
            if has_filtered {
                messages.push(
                    "Note: Stream Copy cannot copy filtered audio. Downmixed or channel-processed tracks will encode to AAC 256k."
                        .into(),
                );
            }
        } else if self.enabled_tracks().iter().any(|t| {
            t.downmix != ChannelDownmix::Original && t.encoding == AudioTrackEncoding::Copy
        }) {
            messages.push(
                "Note: Downmixed tracks cannot be stream-copied and will use the preset audio codec."
                    .into(),
            );
        }
        let surround = self.surround_tracks_without_downmix(streams);
        if surround > 0 {
            let noun = if surround == 1 { "track has" } else { "tracks have" };
            messages.push(format!(
                "Warning: {surround} {noun} surround audio (>2ch). Consider Stereo downmix for broad player compatibility."
            ));
        }
        messages
    }

    pub fn short_badge(&self) -> Option<String> {
        if !self.is_custom() {
            return None;
        }
        if self.mute_all || self.enabled_tracks().is_empty() {
            return Some("Audio: Muted".to_string());
        }
        if let Some(op) = &self.channel_operation {
            return Some(format!("Audio: {}", op.label()));
        }
        let enabled = self.enabled_tracks().len();
        let total = self.tracks.len();
        if self.mixdown_to_stereo && enabled >= 2 {
            return Some(format!("Audio: Mix {enabled}→Stereo"));
        }
        let has_downmix = self
            .tracks
            .iter()
            .any(|t| t.enabled && t.downmix != ChannelDownmix::Original);
        let reordered = self
            .tracks
            .iter()
            .enumerate()
            .any(|(i, t)| t.source_audio_index != i);
        if enabled < total {
            Some(format!("Audio: {enabled}/{total} tracks"))
        } else if reordered {
            Some("Audio: Reordered".to_string())
        } else if has_downmix {
            Some("Audio: →2ch".to_string())
        } else if self.has_encoding_overrides() {
            Some("Audio: Codec".to_string())
        } else {
            Some("Audio: Custom".to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_routing_is_not_custom_until_modified() {
        let streams = vec![AudioStream::default(), AudioStream::default()];
        let mut cfg = AudioRoutingConfig::from_streams(&streams);
        assert!(!cfg.is_custom());
        assert!(cfg.short_badge().is_none());

        cfg.toggle_track(1);
        assert!(cfg.is_custom());
        assert_eq!(cfg.short_badge().as_deref(), Some("Audio: 1/2 tracks"));

        cfg.toggle_track(1);
        assert!(!cfg.is_custom());

        cfg.move_up(1);
        assert!(cfg.is_custom());
        assert_eq!(cfg.short_badge().as_deref(), Some("Audio: Reordered"));
    }

    #[test]
    fn surround_detection_and_channel_operations_work() {
        let streams = vec![
            AudioStream {
                channels: Some(6),
                ..Default::default()
            },
            AudioStream {
                channels: Some(2),
                ..Default::default()
            },
        ];
        let mut cfg = AudioRoutingConfig::from_streams(&streams);
        assert_eq!(cfg.surround_tracks_without_downmix(&streams), 1);
        let warnings = cfg.validate_for_preset(ExportPreset::H264, &streams);
        assert!(warnings.iter().any(|w| w.contains("surround audio")));

        cfg.toggle_all_surround_downmix(&streams);
        assert_eq!(cfg.surround_tracks_without_downmix(&streams), 0);
        assert_eq!(cfg.tracks[0].downmix, ChannelDownmix::Stereo);
        assert_eq!(cfg.tracks[1].downmix, ChannelDownmix::Original);

        cfg.channel_operation = Some(AudioChannelOperation::SwapChannels(1));
        assert!(cfg.is_custom());
        assert_eq!(cfg.short_badge().as_deref(), Some("Audio: Swap L/R (#2)"));
    }
}
