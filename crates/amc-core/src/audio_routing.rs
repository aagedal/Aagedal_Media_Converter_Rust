use crate::metadata::AudioStream;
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioTrackRoute {
    /// 0-based index among audio streams (`0:a:{source_audio_index}`).
    pub source_audio_index: usize,
    pub enabled: bool,
    pub downmix: ChannelDownmix,
    pub custom_title: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioRoutingConfig {
    pub mute_all: bool,
    pub mixdown_to_stereo: bool,
    pub tracks: Vec<AudioTrackRoute>,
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
                })
                .collect(),
        }
    }

    pub fn enabled_tracks(&self) -> Vec<&AudioTrackRoute> {
        if self.mute_all {
            return Vec::new();
        }
        self.tracks.iter().filter(|t| t.enabled).collect()
    }

    pub fn is_custom(&self) -> bool {
        if self.mute_all || self.mixdown_to_stereo {
            return true;
        }
        for (pos, track) in self.tracks.iter().enumerate() {
            if !track.enabled
                || track.source_audio_index != pos
                || track.downmix != ChannelDownmix::Original
                || track.custom_title.is_some()
            {
                return true;
            }
        }
        false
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

    pub fn short_badge(&self) -> Option<String> {
        if !self.is_custom() {
            return None;
        }
        if self.mute_all || self.enabled_tracks().is_empty() {
            return Some("Audio: Muted".to_string());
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
            Some("Audio: Downmix".to_string())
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
}
