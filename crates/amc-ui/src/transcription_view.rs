use crate::design;
use amc_core::{
    BitmapSubtitleTrack, QueueItemId, SUBTITLE_LANGUAGES, SpeakerSegment, SubtitleCueBuilder,
    SubtitleOcrConfig, SubtitleSpeakerStyle, TranscriptFormat, TranscriptScript, TranscriptSegment,
    TrimPlan, WHISPER_LANGUAGES, WhisperConfig, WhisperModel, assign_speaker_segments_to_words,
    format_duration, format_txt, format_vtt, is_non_text_tesseract_model, iso_to_whisper_language,
    language_display_name, normalize_subtitle_language_iso639_2, parse_diarization_auto,
    tesseract_language_display_name, whisper_to_iso639_2, words_from_segments,
};
use amc_media::{
    CancelFlag, MediaBinaries, SubtitleEmbedTrack, SubtitleOcrError, TranscriptionError,
    align_segments_with_wav2vec2_track, embed_subtitles_into_video, ffmpeg_supports_whisper,
    find_local_wav2vec2_model, find_local_whisper_model, list_bitmap_subtitle_tracks,
    list_tesseract_languages, probe_file, resolve_silero_vad_model, run_bitmap_subtitle_ocr,
    run_transcription,
};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct TranscribeItemOption {
    pub id: QueueItemId,
    pub label: String,
    pub path: PathBuf,
    pub trim: TrimPlan,
}

#[derive(Debug, Clone)]
pub struct TranscribedSubtitleAttachment {
    pub srt_path: PathBuf,
    /// Normalized ISO 639-2 language code (e.g. `"eng"`, `"nor"`, `"und"`).
    pub language: String,
    /// Optional human-readable subtitle track title (e.g. `"English"`, `"Norwegian"`).
    pub title: Option<String>,
}

#[derive(Debug, Clone)]
pub enum TranscriptionEvent {
    AttachSubtitle {
        item_id: QueueItemId,
        srt_path: PathBuf,
    },
    /// Attach one or more language-tagged generated subtitle tracks into the clip's Subtitle Routing.
    AttachSubtitles {
        item_id: QueueItemId,
        tracks: Vec<TranscribedSubtitleAttachment>,
    },
    SeekPreview {
        item_id: QueueItemId,
        time_secs: f64,
    },
    ConfigChanged(Box<WhisperConfig>),
    OcrLanguageChanged(String),
    ModelPathChanged(Option<PathBuf>),
    Close,
}

const OCR_LANGUAGES: &[(&str, &str)] = &[
    ("eng", "English"),
    ("nor", "Norwegian"),
    ("swe", "Swedish"),
    ("dan", "Danish"),
    ("deu", "German"),
    ("fra", "French"),
    ("spa", "Spanish"),
    ("jpn", "Japanese"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SubtitleToolMode {
    Whisper,
    BitmapOcr,
}

#[derive(Debug, Clone)]
struct AudioTrackTarget {
    stream_index: usize,
    label: String,
    selected: bool,
    whisper_language: String,
    iso_language: String,
    title: String,
    translate_to_english: bool,
}

#[derive(Debug, Clone)]
struct MultiTrackTranscriptResult {
    audio_stream_index: Option<usize>,
    label: String,
    iso_language: String,
    title: Option<String>,
    srt_path: PathBuf,
    output_path: PathBuf,
    raw_segments: Vec<TranscriptSegment>,
    segments: Vec<TranscriptSegment>,
}

pub struct TranscriptionView {
    mode: SubtitleToolMode,
    binaries: MediaBinaries,
    ffmpeg_whisper_ok: bool,
    output_dir: PathBuf,
    items: Vec<TranscribeItemOption>,
    selected_item_id: Option<QueueItemId>,
    custom_file_path: Option<PathBuf>,
    config: WhisperConfig,
    vocab_input: Entity<InputState>,
    syncing_vocab_input: bool,
    pending_vocab_sync: bool,
    show_all_languages: bool,
    show_all_segments: bool,
    ocr_language: String,
    installed_ocr_langs: Vec<String>,
    bitmap_tracks: Vec<BitmapSubtitleTrack>,
    selected_bitmap_track: Option<usize>,
    audio_tracks: Vec<(usize, String)>,
    audio_track_targets: Vec<AudioTrackTarget>,
    expanded_track_lang_idx: Option<usize>,
    last_scanned_tracks_key: Option<(Option<PathBuf>, Option<PathBuf>)>,
    track_results: Vec<MultiTrackTranscriptResult>,
    active_result_idx: usize,
    diarization_segments: Vec<SpeakerSegment>,
    cached_model_path: Option<PathBuf>,
    cached_vad_path: Option<PathBuf>,
    cached_w2v_dir: Option<PathBuf>,

    is_running: bool,
    progress: f64,
    stage: String,
    cancel_flag: Option<CancelFlag>,
    generation: u64,
    result_source_path: Option<PathBuf>,
    raw_segments: Vec<TranscriptSegment>,
    segments: Vec<TranscriptSegment>,
    editing_cue_idx: Option<usize>,
    cue_edit_input: Entity<InputState>,
    last_srt_path: Option<PathBuf>,
    last_output_path: Option<PathBuf>,
    notice: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl Drop for TranscriptionView {
    fn drop(&mut self) {
        if let Some(flag) = &self.cancel_flag {
            flag.store(true, Ordering::Relaxed);
        }
    }
}

impl EventEmitter<TranscriptionEvent> for TranscriptionView {}

impl TranscriptionView {
    pub fn new(
        binaries: MediaBinaries,
        output_dir: PathBuf,
        config: WhisperConfig,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial_vocab = config.vocabulary.clone();
        let vocab_input = cx.new(|cx| {
            let mut st = InputState::new(window, cx)
                .placeholder("Comma-separated names, brands, or jargon (Whisper --prompt)…");
            st.set_value(initial_vocab, window, cx);
            st
        });
        let cue_edit_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Edit subtitle cue text…"));
        let sub_vocab = cx.subscribe_in(&vocab_input, window, |this, state, ev, _, cx| {
            if !this.syncing_vocab_input && matches!(ev, InputEvent::Change) {
                this.config.vocabulary = state.read(cx).value().to_string();
                cx.emit(TranscriptionEvent::ConfigChanged(Box::new(this.config.clone())));
                cx.notify();
            }
        });
        let cached_model_path = find_local_whisper_model(&config);
        let cached_vad_path = resolve_silero_vad_model(config.vad_model_path.as_deref());
        let cached_w2v_dir = find_local_wav2vec2_model(config.wav2vec2_model_dir.as_deref());
        let ff_probe = binaries.ffmpeg.clone();
        let tess_probe = binaries.tesseract.clone();
        cx.spawn(async move |this, cx| {
            let (ff_ok, tess_langs) = cx
                .background_executor()
                .spawn(async move {
                    let ff_ok = ff_probe.as_deref().is_some_and(ffmpeg_supports_whisper);
                    let langs = tess_probe
                        .as_deref()
                        .map(list_tesseract_languages)
                        .unwrap_or_default();
                    (ff_ok, langs)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.ffmpeg_whisper_ok = ff_ok;
                view.installed_ocr_langs = tess_langs;
                cx.notify();
            });
        })
        .detach();
        Self {
            mode: SubtitleToolMode::Whisper,
            binaries,
            ffmpeg_whisper_ok: false,
            output_dir,
            items: Vec::new(),
            selected_item_id: None,
            custom_file_path: None,
            config,
            vocab_input,
            syncing_vocab_input: false,
            pending_vocab_sync: false,
            show_all_languages: false,
            show_all_segments: false,
            ocr_language: "eng".to_string(),
            installed_ocr_langs: Vec::new(),
            bitmap_tracks: Vec::new(),
            selected_bitmap_track: None,
            audio_tracks: Vec::new(),
            audio_track_targets: Vec::new(),
            expanded_track_lang_idx: None,
            last_scanned_tracks_key: None,
            track_results: Vec::new(),
            active_result_idx: 0,
            diarization_segments: Vec::new(),
            cached_model_path,
            cached_vad_path,
            cached_w2v_dir,
            is_running: false,
            progress: 0.0,
            stage: String::new(),
            cancel_flag: None,
            generation: 0,
            result_source_path: None,
            raw_segments: Vec::new(),
            segments: Vec::new(),
            editing_cue_idx: None,
            cue_edit_input,
            last_srt_path: None,
            last_output_path: None,
            notice: None,
            _subscriptions: vec![sub_vocab],
        }
    }

    pub fn set_ocr_language(&mut self, lang: String, cx: &mut Context<Self>) {
        let trimmed = lang.trim();
        if !trimmed.is_empty() && self.ocr_language != trimmed {
            self.ocr_language = trimmed.to_string();
            cx.notify();
        }
    }

    fn refresh_model_cache(&mut self) {
        self.cached_model_path = find_local_whisper_model(&self.config);
        self.cached_vad_path = resolve_silero_vad_model(self.config.vad_model_path.as_deref());
        self.cached_w2v_dir = find_local_wav2vec2_model(self.config.wav2vec2_model_dir.as_deref());
    }

    fn clear_transcript_results(&mut self) {
        self.raw_segments.clear();
        self.segments.clear();
        self.track_results.clear();
        self.active_result_idx = 0;
        self.diarization_segments.clear();
        self.last_srt_path = None;
        self.last_output_path = None;
        self.result_source_path = None;
        self.editing_cue_idx = None;
        self.notice = None;
    }

    fn select_track_result(&mut self, idx: usize) {
        if let Some(res) = self.track_results.get(idx) {
            self.active_result_idx = idx;
            self.raw_segments = res.raw_segments.clone();
            self.segments = res.segments.clone();
            self.last_srt_path = Some(res.srt_path.clone());
            self.last_output_path = Some(res.output_path.clone());
            self.editing_cue_idx = None;
        }
    }

    fn sync_active_result_segments(&mut self) {
        if let Some(res) = self.track_results.get_mut(self.active_result_idx) {
            res.segments = self.segments.clone();
            res.raw_segments = self.raw_segments.clone();
        }
    }

    fn scan_bitmap_tracks(&mut self, cx: &mut Context<Self>) {
        let scan_key = (self.active_file(), self.binaries.ffprobe.clone());
        if self.last_scanned_tracks_key.as_ref() == Some(&scan_key) {
            return;
        }
        self.last_scanned_tracks_key = Some(scan_key);
        self.bitmap_tracks.clear();
        self.selected_bitmap_track = None;
        self.audio_tracks.clear();
        self.audio_track_targets.clear();
        self.expanded_track_lang_idx = None;
        let Some(input) = self.active_file() else {
            return;
        };
        let ext = input
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        if ext == "sup" || ext == "idx" {
            return;
        }
        let Some(ffprobe) = self.binaries.ffprobe.clone() else {
            return;
        };
        let fallback_whisper_lang = self.config.language.clone();
        let fallback_translate = self.config.translate_to_english;
        let scan_gen = self.generation;
        cx.spawn(async move |this, cx| {
            let (tracks, audio_tracks, audio_targets) = cx
                .background_executor()
                .spawn(async move {
                    let tracks = list_bitmap_subtitle_tracks(&ffprobe, &input).unwrap_or_default();
                    let probed = probe_file(&ffprobe, &input).ok();
                    let audio: Vec<(usize, String)> = probed
                        .as_ref()
                        .map(|meta| {
                            meta.audio_streams
                                .iter()
                                .enumerate()
                                .map(|(idx, s)| {
                                    let mut parts = vec![format!("Track {}", idx + 1)];
                                    if let Some(lang) = &s.language
                                        && !lang.trim().is_empty()
                                    {
                                        parts.push(lang.to_uppercase());
                                    }
                                    if let Some(title) = &s.title
                                        && !title.trim().is_empty()
                                    {
                                        parts.push(title.clone());
                                    }
                                    if let Some(ch) = s.channels {
                                        parts.push(format!("{ch}ch"));
                                    }
                                    if let Some(codec) = &s.codec {
                                        parts.push(codec.clone());
                                    }
                                    (idx, parts.join(" · "))
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    let targets: Vec<AudioTrackTarget> = probed
                        .as_ref()
                        .map(|meta| {
                            meta.audio_streams
                                .iter()
                                .enumerate()
                                .zip(audio.iter())
                                .map(|((idx, s), (_, label))| {
                                    let stream_iso = s
                                        .language
                                        .as_deref()
                                        .map(normalize_subtitle_language_iso639_2)
                                        .filter(|l| l != "und");
                                    let whisper_language = if let Some(iso) = &stream_iso {
                                        iso_to_whisper_language(iso).to_string()
                                    } else {
                                        fallback_whisper_lang.clone()
                                    };
                                    let iso_language = stream_iso.unwrap_or_else(|| {
                                        whisper_to_iso639_2(&whisper_language).to_string()
                                    });
                                    let title = s
                                        .title
                                        .as_deref()
                                        .map(str::trim)
                                        .filter(|t| !t.is_empty())
                                        .map(ToOwned::to_owned)
                                        .unwrap_or_else(|| {
                                            if iso_language != "und" {
                                                language_display_name(&iso_language).to_string()
                                            } else {
                                                format!("Track {}", idx + 1)
                                            }
                                        });
                                    AudioTrackTarget {
                                        stream_index: idx,
                                        label: label.clone(),
                                        selected: idx == 0,
                                        whisper_language,
                                        iso_language,
                                        title,
                                        translate_to_english: fallback_translate,
                                    }
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    (tracks, audio, targets)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.generation == scan_gen {
                    view.selected_bitmap_track = tracks.first().map(|t| t.subtitle_index);
                    view.bitmap_tracks = tracks;
                    if let Some(sel) = view.config.audio_stream_index
                        && sel >= audio_tracks.len()
                    {
                        view.config.audio_stream_index = None;
                    }
                    view.audio_tracks = audio_tracks;
                    view.audio_track_targets = audio_targets;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn pick_vad_model_file(&mut self, cx: &mut Context<Self>) {
        if self.is_running {
            return;
        }
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_title("Select Silero VAD Model (ggml-silero-v*.bin)")
                        .add_filter("GGML VAD Model", &["bin"])
                        .pick_file()
                })
                .await;
            if let Some(path) = picked {
                let _ = this.update(cx, |view, cx| {
                    view.config.vad_model_path = Some(path.clone());
                    view.config.vad_enabled = true;
                    view.refresh_model_cache();
                    view.notice = Some(format!("Selected Silero VAD model: {}", path.display()));
                    cx.emit(TranscriptionEvent::ConfigChanged(Box::new(view.config.clone())));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn pick_diarization_file(&mut self, cx: &mut Context<Self>) {
        if self.segments.is_empty() {
            return;
        }
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_title("Load Speaker Diarization (JSON or RTTM)")
                        .add_filter("Diarization (JSON / RTTM)", &["json", "rttm", "txt"])
                        .pick_file()
                })
                .await;
            if let Some(path) = picked {
                let path_bg = path.clone();
                let raw = cx
                    .background_executor()
                    .spawn(async move { std::fs::read_to_string(&path_bg) })
                    .await;
                let srt_write = this
                    .update(cx, |view, cx| match raw {
                        Ok(text) => match parse_diarization_auto(&text) {
                            Ok(segs) => {
                                let count = segs.len();
                                view.diarization_segments = segs;
                                if view.config.speaker_style == SubtitleSpeakerStyle::Off {
                                    view.config.speaker_style = SubtitleSpeakerStyle::Dashes;
                                }
                                let mut words = words_from_segments(&view.segments);
                                assign_speaker_segments_to_words(
                                    &mut words,
                                    &view.diarization_segments,
                                    0.5,
                                );
                                let sample: String = view
                                    .segments
                                    .iter()
                                    .take(20)
                                    .map(|s| s.text.as_str())
                                    .collect::<Vec<_>>()
                                    .join(" ");
                                let lang = (view.config.language != "auto")
                                    .then_some(view.config.language.as_str());
                                let builder = SubtitleCueBuilder {
                                    max_line_length: view.config.max_line_length,
                                    script: TranscriptScript::detect(lang, &sample),
                                    speaker_style: view.config.speaker_style,
                                    ..Default::default()
                                };
                                let cues = builder.build_cues(&words);
                                view.segments = cues
                                    .iter()
                                    .enumerate()
                                    .map(|(i, cue)| {
                                        let cue_words = words
                                            .iter()
                                            .filter(|w| {
                                                let mid = 0.5 * (w.start + w.end);
                                                mid >= cue.start - 0.02 && mid <= cue.end + 0.02
                                            })
                                            .map(|w| amc_core::AlignedWord {
                                                word: w.text.clone(),
                                                start_secs: w.start,
                                                end_secs: w.end,
                                                score: 1.0,
                                            })
                                            .collect();
                                        TranscriptSegment {
                                            index: i + 1,
                                            start_secs: cue.start,
                                            end_secs: cue.end,
                                            text: cue.lines.join("\n"),
                                            words: cue_words,
                                        }
                                    })
                                    .collect();
                                let srt_out = view
                                    .last_srt_path
                                    .clone()
                                    .map(|p| (p, builder.build_srt(&words)));
                                view.notice = Some(format!(
                                    "Applied {count} speaker turn(s) ({} dialogue cues built).",
                                    view.segments.len()
                                ));
                                cx.notify();
                                srt_out
                            }
                            Err(err) => {
                                view.notice = Some(err);
                                cx.notify();
                                None
                            }
                        },
                        Err(err) => {
                            view.notice = Some(format!("Failed to read diarization file: {err}"));
                            cx.notify();
                            None
                        }
                    })
                    .ok()
                    .flatten();
                if let Some((srt_path, content)) = srt_write {
                    let _ = cx
                        .background_executor()
                        .spawn(async move { std::fs::write(&srt_path, content) })
                        .await;
                }
            }
        })
        .detach();
    }

    fn start_bitmap_ocr(&mut self, cx: &mut Context<Self>) {
        if self.is_running {
            return;
        }
        let Some(input) = self.active_file() else {
            self.notice = Some("Select a queue clip or choose a .sup / .idx / .mkv file first.".into());
            cx.notify();
            return;
        };
        let Some(tesseract) = self.binaries.tesseract.clone() else {
            self.notice = Some(
                "Tesseract OCR binary not found on PATH (or configure it in Settings -> Tools)."
                    .into(),
            );
            cx.notify();
            return;
        };

        let stem = input
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("subtitles");
        // Route through `<output_dir>/<stem>.srt` so `SubtitleSrtOwnershipLedger` publishes
        // collision-safe SRTs instead of bypassing ownership tracking.
        let output_srt = self.output_dir.join(format!("{stem}.srt"));
        let ffmpeg = self.binaries.ffmpeg.clone();
        let ffprobe = self.binaries.ffprobe.clone();
        let track_idx = self.selected_bitmap_track;
        let active_trim = self
            .selected_item_id
            .and_then(|id| self.items.iter().find(|i| i.id == id))
            .map(|i| i.trim.clone())
            .unwrap_or_default();
        let ocr_cfg = SubtitleOcrConfig {
            language: self.ocr_language.clone(),
            trim_start: active_trim.start,
            trim_end: active_trim.end,
        };

        let cancel_flag = Arc::new(AtomicBool::new(false));
        self.cancel_flag = Some(cancel_flag.clone());
        self.is_running = true;
        self.progress = 0.02;
        self.stage = "Starting Tesseract bitmap subtitle OCR…".into();
        self.notice = None;
        self.generation = self.generation.wrapping_add(1);
        let run_gen = self.generation;
        cx.notify();

        let (tx, rx) = mpsc::channel();
        let source_for_result = input.clone();
        cx.spawn(async move |this, cx| {
            let worker = cx.background_executor().spawn(async move {
                run_bitmap_subtitle_ocr(
                    ffmpeg.as_deref(),
                    ffprobe.as_deref(),
                    &tesseract,
                    &input,
                    track_idx,
                    &ocr_cfg,
                    &output_srt,
                    cancel_flag,
                    |prog| {
                        let _ = tx.send(prog);
                    },
                )
            });

            let poll_this = this.clone();
            let poll_task = cx.spawn(async move |cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(120))
                        .await;
                    let mut latest = None;
                    while let Ok(p) = rx.try_recv() {
                        latest = Some(p);
                    }
                    if let Some(p) = latest {
                        let ok = poll_this.update(cx, |view, cx| {
                            if view.generation == run_gen {
                                view.progress = p.fraction;
                                view.stage = p.stage;
                                cx.notify();
                            }
                        });
                        if ok.is_err() {
                            break;
                        }
                    }
                }
            });

            let result = worker.await;
            drop(poll_task);

            let _ = this.update(cx, |view, cx| {
                if view.generation != run_gen {
                    return;
                }
                view.is_running = false;
                view.cancel_flag = None;
                match result {
                    Ok(res) => {
                        view.progress = 1.0;
                        view.stage = format!(
                            "OCR complete: {} cues from {} {} bitmaps",
                            res.segments.len(),
                            res.total_bitmap_frames,
                            res.format.label()
                        );
                        view.raw_segments = res.segments.clone();
                        view.segments = res.segments.clone();
                        view.last_srt_path = Some(res.srt_path.clone());
                        view.last_output_path = Some(res.srt_path.clone());
                        view.result_source_path = Some(source_for_result);
                        let iso = normalize_subtitle_language_iso639_2(&view.ocr_language);
                        let title = (iso != "und").then(|| language_display_name(&iso).to_string());
                        view.track_results = vec![MultiTrackTranscriptResult {
                            audio_stream_index: None,
                            label: format!("OCR ({})", iso.to_uppercase()),
                            iso_language: iso,
                            title,
                            srt_path: res.srt_path.clone(),
                            output_path: res.srt_path,
                            raw_segments: res.segments.clone(),
                            segments: res.segments,
                        }];
                        view.active_result_idx = 0;
                    }
                    Err(SubtitleOcrError::Cancelled) => {
                        view.notice = Some("Bitmap subtitle OCR cancelled.".into());
                    }
                    Err(err) => {
                        view.notice = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn sync_settings(
        &mut self,
        binaries: MediaBinaries,
        output_dir: PathBuf,
        config: WhisperConfig,
        cx: &mut Context<Self>,
    ) {
        let ff_changed = self.binaries.ffmpeg != binaries.ffmpeg;
        let tess_changed = self.binaries.tesseract != binaries.tesseract;
        self.binaries = binaries;
        if ff_changed || tess_changed {
            let ff_probe = self.binaries.ffmpeg.clone();
            let tess_probe = self.binaries.tesseract.clone();
            cx.spawn(async move |this, cx| {
                let (ff_ok, tess_langs) = cx
                    .background_executor()
                    .spawn(async move {
                        let ff_ok = ff_probe.as_deref().is_some_and(ffmpeg_supports_whisper);
                        let langs = tess_probe
                            .as_deref()
                            .map(list_tesseract_languages)
                            .unwrap_or_default();
                        (ff_ok, langs)
                    })
                    .await;
                let _ = this.update(cx, |view, cx| {
                    view.ffmpeg_whisper_ok = ff_ok;
                    view.installed_ocr_langs = tess_langs;
                    cx.notify();
                });
            })
            .detach();
        }
        self.output_dir = output_dir;
        if self.config.vocabulary != config.vocabulary {
            self.pending_vocab_sync = true;
        }
        let prev_track = self.config.audio_stream_index;
        self.config = config;
        self.config.audio_stream_index = prev_track;
        self.refresh_model_cache();
        self.scan_bitmap_tracks(cx);
        cx.notify();
    }

    pub fn sync_from_app(
        &mut self,
        binaries: MediaBinaries,
        output_dir: PathBuf,
        items: Vec<TranscribeItemOption>,
        focus_id: Option<QueueItemId>,
        cx: &mut Context<Self>,
    ) {
        let ff_changed = self.binaries.ffmpeg != binaries.ffmpeg;
        let tess_changed = self.binaries.tesseract != binaries.tesseract;
        self.binaries = binaries;
        if ff_changed || tess_changed {
            let ff_probe = self.binaries.ffmpeg.clone();
            let tess_probe = self.binaries.tesseract.clone();
            cx.spawn(async move |this, cx| {
                let (ff_ok, tess_langs) = cx
                    .background_executor()
                    .spawn(async move {
                        let ff_ok = ff_probe.as_deref().is_some_and(ffmpeg_supports_whisper);
                        let langs = tess_probe
                            .as_deref()
                            .map(list_tesseract_languages)
                            .unwrap_or_default();
                        (ff_ok, langs)
                    })
                    .await;
                let _ = this.update(cx, |view, cx| {
                    view.ffmpeg_whisper_ok = ff_ok;
                    view.installed_ocr_langs = tess_langs;
                    cx.notify();
                });
            })
            .detach();
        }
        self.output_dir = output_dir;
        self.items = items;
        if let Some(id) = focus_id
            && self.items.iter().any(|i| i.id == id)
        {
            if self.selected_item_id != Some(id) || self.custom_file_path.is_some() {
                if let Some(flag) = self.cancel_flag.take() {
                    flag.store(true, Ordering::Relaxed);
                }
                self.is_running = false;
                self.selected_item_id = Some(id);
                self.custom_file_path = None;
                self.generation = self.generation.wrapping_add(1);
                self.clear_transcript_results();
            }
        } else if self.custom_file_path.is_none()
            && self
                .selected_item_id
                .is_none_or(|id| !self.items.iter().any(|i| i.id == id))
        {
            let next = self.items.first().map(|i| i.id);
            if self.selected_item_id != next {
                if let Some(flag) = self.cancel_flag.take() {
                    flag.store(true, Ordering::Relaxed);
                }
                self.is_running = false;
                self.selected_item_id = next;
                self.generation = self.generation.wrapping_add(1);
                self.clear_transcript_results();
            }
        }
        self.refresh_model_cache();
        self.scan_bitmap_tracks(cx);
        cx.notify();
    }

    fn active_file(&self) -> Option<PathBuf> {
        if let Some(p) = &self.custom_file_path {
            return Some(p.clone());
        }
        let id = self.selected_item_id?;
        self.items.iter().find(|i| i.id == id).map(|i| i.path.clone())
    }

    fn pick_custom_file(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move { rfd::FileDialog::new().pick_file() })
                .await;
            if let Some(path) = picked {
                let _ = this.update(cx, |view, cx| {
                    view.custom_file_path = Some(path);
                    view.selected_item_id = None;
                    view.generation = view.generation.wrapping_add(1);
                    view.clear_transcript_results();
                    view.scan_bitmap_tracks(cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn pick_model_file(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_title("Select Whisper GGML Model (.bin)")
                        .add_filter("Whisper GGML Model", &["bin"])
                        .pick_file()
                })
                .await;
            if let Some(path) = picked {
                let _ = this.update(cx, |view, cx| {
                    view.config.model_path = Some(path.clone());
                    view.refresh_model_cache();
                    cx.emit(TranscriptionEvent::ModelPathChanged(Some(path)));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn pick_wav2vec2_dir(&mut self, cx: &mut Context<Self>) {
        let initial = self.config.wav2vec2_model_dir.clone();
        cx.spawn(async move |this, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    let mut d =
                        rfd::FileDialog::new().set_title("Select HuggingFace wav2vec2 Model Folder");
                    if let Some(dir) = initial
                        && dir.is_dir()
                    {
                        d = d.set_directory(&dir);
                    }
                    d.pick_folder()
                })
                .await;
            if let Some(dir) = picked {
                let _ = this.update(cx, |view, cx| {
                    view.config.wav2vec2_model_dir = Some(dir);
                    view.config.wav2vec2_enabled = true;
                    view.refresh_model_cache();
                    cx.emit(TranscriptionEvent::ConfigChanged(Box::new(view.config.clone())));
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn run_standalone_wav2vec2_align(&mut self, cx: &mut Context<Self>) {
        if self.is_running || self.segments.is_empty() {
            return;
        }
        let Some(ffmpeg) = self.binaries.ffmpeg.clone() else {
            self.notice = Some("FFmpeg binary not found.".into());
            cx.notify();
            return;
        };
        let Some(input) = self.active_file() else {
            self.notice = Some("Select a clip to align.".into());
            cx.notify();
            return;
        };
        let Some(model_dir) = find_local_wav2vec2_model(self.config.wav2vec2_model_dir.as_deref())
        else {
            self.notice = Some(
                "Choose a HuggingFace wav2vec2 / MMS model folder (config.json, vocab.json, *.safetensors)."
                    .into(),
            );
            cx.notify();
            return;
        };

        let mut segs = self.segments.clone();
        let srt_path = self.last_srt_path.clone();
        let output_path = self.last_output_path.clone();
        let format = self.config.format;
        let active_track = self.track_results.get(self.active_result_idx);
        let audio_track_idx = active_track
            .and_then(|t| t.audio_stream_index)
            .or(self.config.audio_stream_index);
        let max_line_len = self.config.max_line_length;
        let lang_opt = active_track
            .map(|t| t.iso_language.as_str())
            .filter(|l| *l != "und")
            .map(ToOwned::to_owned)
            .or_else(|| (self.config.language != "auto").then(|| self.config.language.clone()));
        let speaker_style = self.config.speaker_style;
        let diarization = self.diarization_segments.clone();
        let run_gen = self.generation;
        let cancel = Arc::new(AtomicBool::new(false));
        self.is_running = true;
        self.progress = 0.0;
        self.stage = "Loading wav2vec2 (Candle)…".into();
        self.cancel_flag = Some(cancel.clone());
        self.notice = None;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let (tx, rx) = mpsc::channel();
            let worker_cancel = cancel.clone();
            let worker = cx.background_executor().spawn(async move {
                let count = align_segments_with_wav2vec2_track(
                    &ffmpeg,
                    &model_dir,
                    &input,
                    audio_track_idx,
                    &mut segs,
                    worker_cancel,
                    |frac, stage| {
                        let _ = tx.send((frac, stage));
                    },
                )?;
                let sample: String = segs
                    .iter()
                    .take(20)
                    .map(|s| s.text.as_str())
                    .collect::<Vec<_>>()
                    .join(" ");
                let cue_builder = SubtitleCueBuilder {
                    max_line_length: max_line_len,
                    script: TranscriptScript::detect(lang_opt.as_deref(), &sample),
                    speaker_style,
                    ..Default::default()
                };
                let mut words = words_from_segments(&segs);
                if !diarization.is_empty() {
                    assign_speaker_segments_to_words(&mut words, &diarization, 0.5);
                }
                if let Some(p) = srt_path.as_deref() {
                    std::fs::write(p, cue_builder.build_srt(&words))?;
                }
                if let Some(out_p) = output_path.as_deref()
                    && srt_path.as_deref() != Some(out_p)
                {
                    match format {
                        TranscriptFormat::Vtt => {
                            std::fs::write(out_p, cue_builder.build_vtt(&words))?;
                        }
                        TranscriptFormat::Txt => {
                            std::fs::write(out_p, format_txt(&segs))?;
                        }
                        TranscriptFormat::Srt => {}
                    }
                }
                Ok::<(Vec<TranscriptSegment>, usize), amc_media::Wav2Vec2Error>((segs, count))
            });

            let poll_this = this.clone();
            let poll_task = cx.spawn(async move |cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(120))
                        .await;
                    let mut latest = None;
                    while let Ok(p) = rx.try_recv() {
                        latest = Some(p);
                    }
                    if let Some((frac, stage)) = latest {
                        let ok = poll_this.update(cx, |view, cx| {
                            if view.generation != run_gen {
                                return;
                            }
                            view.progress = frac;
                            view.stage = stage;
                            cx.notify();
                        });
                        if ok.is_err() {
                            break;
                        }
                    }
                }
            });

            let result = worker.await;
            drop(poll_task);

            let _ = this.update(cx, |view, cx| {
                if view.generation != run_gen {
                    return;
                }
                view.is_running = false;
                view.cancel_flag = None;
                match result {
                    Ok((aligned_segs, word_count)) => {
                        view.progress = 1.0;
                        view.raw_segments = aligned_segs.clone();
                        view.segments = aligned_segs;
                        view.sync_active_result_segments();
                        view.notice = Some(format!(
                            "wav2vec2 CTC alignment complete ({word_count} words aligned)."
                        ));
                    }
                    Err(amc_media::Wav2Vec2Error::Cancelled) => {
                        view.notice = Some("wav2vec2 alignment cancelled.".into());
                    }
                    Err(err) => {
                        view.notice = Some(format!("wav2vec2 alignment failed: {err}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn start_transcription(&mut self, cx: &mut Context<Self>) {
        if self.is_running {
            return;
        }
        let Some(ffmpeg) = self.binaries.ffmpeg.clone() else {
            self.notice = Some("FFmpeg binary not found.".into());
            cx.notify();
            return;
        };
        let whisper = self.binaries.whisper.clone();
        if whisper.is_none() && !self.ffmpeg_whisper_ok {
            self.notice = Some(
                "Whisper backend not found (use bundled FFmpeg with af_whisper or install whisper-cli / whisper)."
                    .into(),
            );
            cx.notify();
            return;
        }
        let Some(input) = self.active_file() else {
            self.notice = Some("Select a clip from the queue or choose a file to transcribe.".into());
            cx.notify();
            return;
        };

        let out_dir = self.output_dir.clone();
        let mut base_config = self.config.clone();
        if let Some(active_trim) = self
            .selected_item_id
            .and_then(|id| self.items.iter().find(|i| i.id == id))
            .map(|i| i.trim.clone())
        {
            base_config.trim_start = active_trim.start;
            base_config.trim_end = active_trim.end;
        }

        // Build list of transcription jobs: either all selected multi-track audio targets
        // (each with its own language & ISO metadata) or a single default job.
        let selected_targets: Vec<AudioTrackTarget> = self
            .audio_track_targets
            .iter()
            .filter(|t| t.selected)
            .cloned()
            .collect();
        let multi_mode = selected_targets.len() > 1;
        type TranscribeTrackJob = (Option<usize>, String, String, Option<String>, WhisperConfig);
        let mut jobs: Vec<TranscribeTrackJob> = Vec::new();
        if selected_targets.is_empty() {
            let iso = if base_config.translate_to_english {
                "eng".to_string()
            } else {
                whisper_to_iso639_2(&base_config.language).to_string()
            };
            let title = (iso != "und").then(|| language_display_name(&iso).to_string());
            let label = if iso != "und" {
                format!("Default ({})", iso.to_uppercase())
            } else {
                "Default Audio".to_string()
            };
            jobs.push((base_config.audio_stream_index, label, iso, title, base_config));
        } else {
            let mut used_suffixes: Vec<String> = Vec::new();
            for target in &selected_targets {
                let mut cfg = base_config.clone();
                cfg.audio_stream_index = Some(target.stream_index);
                cfg.language = target.whisper_language.clone();
                cfg.translate_to_english = target.translate_to_english;
                let out_iso = if target.translate_to_english {
                    "eng".to_string()
                } else {
                    normalize_subtitle_language_iso639_2(&target.iso_language)
                };
                if multi_mode {
                    let base_suf = if out_iso != "und" {
                        out_iso.clone()
                    } else {
                        format!("t{}", target.stream_index + 1)
                    };
                    let suffix = if used_suffixes.contains(&base_suf) {
                        format!("t{}.{base_suf}", target.stream_index + 1)
                    } else {
                        base_suf
                    };
                    used_suffixes.push(suffix.clone());
                    cfg.output_suffix = Some(suffix);
                } else if out_iso != "und" && self.audio_track_targets.len() > 1 {
                    cfg.output_suffix = Some(out_iso.clone());
                }
                let title = (!target.title.trim().is_empty()).then(|| target.title.trim().to_string());
                let lbl = format!(
                    "Track {} · {}",
                    target.stream_index + 1,
                    out_iso.to_uppercase()
                );
                jobs.push((Some(target.stream_index), lbl, out_iso, title, cfg));
            }
        }

        let total_jobs = jobs.len();
        let cancel = Arc::new(AtomicBool::new(false));
        self.generation = self.generation.wrapping_add(1);
        let run_gen = self.generation;
        let input_for_result = input.clone();

        self.is_running = true;
        self.progress = 0.0;
        self.stage = if total_jobs > 1 {
            format!("Starting Whisper ({total_jobs} audio tracks)…")
        } else {
            "Starting Whisper…".to_string()
        };
        self.cancel_flag = Some(cancel.clone());
        self.notice = None;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let (tx, rx) = mpsc::channel();
            let worker_cancel = cancel.clone();

            let worker = cx.background_executor().spawn(async move {
                let mut results: Vec<MultiTrackTranscriptResult> = Vec::with_capacity(total_jobs);
                for (job_idx, (stream_idx, label, iso_language, title, cfg)) in
                    jobs.into_iter().enumerate()
                {
                    if worker_cancel.load(Ordering::Relaxed) {
                        return Err(TranscriptionError::Cancelled);
                    }
                    let tx_job = tx.clone();
                    let prefix = if total_jobs > 1 {
                        format!("[{}/{} · {label}] ", job_idx + 1, total_jobs)
                    } else {
                        String::new()
                    };
                    let res = run_transcription(
                        &ffmpeg,
                        whisper.as_deref(),
                        &input,
                        &out_dir,
                        &cfg,
                        worker_cancel.clone(),
                        move |p| {
                            let overall = ((job_idx as f64) + p.fraction.clamp(0.0, 1.0))
                                / (total_jobs.max(1) as f64);
                            let _ = tx_job.send(amc_media::WhisperProgress {
                                fraction: overall,
                                stage: format!("{prefix}{}", p.stage),
                            });
                        },
                    )?;
                    results.push(MultiTrackTranscriptResult {
                        audio_stream_index: stream_idx,
                        label,
                        iso_language,
                        title,
                        srt_path: res.srt_path,
                        output_path: res.output_path,
                        raw_segments: res.segments.clone(),
                        segments: res.segments,
                    });
                }
                Ok::<Vec<MultiTrackTranscriptResult>, TranscriptionError>(results)
            });

            let poll_this = this.clone();
            let poll_task = cx.spawn(async move |cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(120))
                        .await;
                    let mut latest = None;
                    while let Ok(p) = rx.try_recv() {
                        latest = Some(p);
                    }
                    if let Some(p) = latest {
                        let ok = poll_this.update(cx, |view, cx| {
                            if view.generation != run_gen {
                                return;
                            }
                            view.progress = p.fraction;
                            view.stage = p.stage;
                            cx.notify();
                        });
                        if ok.is_err() {
                            break;
                        }
                    }
                }
            });

            let result = worker.await;
            drop(poll_task);

            let _ = this.update(cx, |view, cx| {
                if view.generation != run_gen {
                    return;
                }
                view.is_running = false;
                view.cancel_flag = None;
                match result {
                    Ok(results) => {
                        view.progress = 1.0;
                        let count = results.len();
                        let langs: Vec<String> = results
                            .iter()
                            .map(|r| r.iso_language.to_uppercase())
                            .collect();
                        view.track_results = results;
                        view.select_track_result(0);
                        view.result_source_path = Some(input_for_result);
                        view.notice = if count > 1 {
                            Some(format!(
                                "Transcribed {count} audio tracks into separate subtitle files ({}).",
                                langs.join(", ")
                            ))
                        } else {
                            None
                        };
                    }
                    Err(TranscriptionError::Cancelled) => {
                        view.notice = Some("Transcription cancelled.".into());
                    }
                    Err(err) => {
                        view.notice = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn cancel_transcription(&mut self, cx: &mut Context<Self>) {
        if let Some(flag) = &self.cancel_flag {
            flag.store(true, Ordering::Relaxed);
        }
        self.stage = "Cancelling…".into();
        cx.notify();
    }
}

impl Render for TranscriptionView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.pending_vocab_sync {
            self.pending_vocab_sync = false;
            self.syncing_vocab_input = true;
            let v = self.config.vocabulary.clone();
            self.vocab_input
                .update(cx, |inp, cx| inp.set_value(v, window, cx));
            self.syncing_vocab_input = false;
        }
        let theme_fg = cx.theme().foreground;
        let theme_muted = cx.theme().muted_foreground;

        let active_path = self.active_file();
        let active_name = active_path
            .as_ref()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .unwrap_or("No clip selected")
            .to_string();
        let whisper_label = self
            .binaries
            .whisper
            .as_ref()
            .map(|p| p.display().to_string())
            .or_else(|| {
                self.ffmpeg_whisper_ok
                    .then(|| "Built-in FFmpeg af_whisper".to_string())
            })
            .unwrap_or_else(|| "Not detected (install whisper-cli / whisper.cpp)".to_string());
        let resolved_model = self.cached_model_path.clone();
        let model_label = resolved_model
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| {
                format!(
                    "Not found locally ({})",
                    self.config.model.ggml_filename()
                )
            });
        let resolved_vad = self.cached_vad_path.clone();
        let resolved_w2v = self.cached_w2v_dir.clone();

        let selected_id = if self.custom_file_path.is_none() {
            self.selected_item_id
        } else {
            None
        };
        let results_match_active = active_path.is_some() && self.result_source_path == active_path;
        let can_attach = selected_id.is_some() && self.last_srt_path.is_some() && results_match_active;

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(design::surface::CANVAS)
            .text_color(theme_fg)
            // Top bar
            .child(
                div()
                    .w_full()
                    .px_5()
                    .py_3()
                    .bg(design::surface::CHROME)
                    .border_b(design::HAIRLINE)
                    .border_color(design::ring::DEFAULT)
                    .shadow(design::shadow::bar_bottom())
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_base()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(match self.mode {
                                        SubtitleToolMode::Whisper => {
                                            "Whisper Local Speech-to-Text Transcription"
                                        }
                                        SubtitleToolMode::BitmapOcr => {
                                            "Bitmap Subtitle OCR (Blu-ray PGS & DVD VOBSUB → SRT)"
                                        }
                                    }),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme_muted)
                                    .child(match self.mode {
                                        SubtitleToolMode::Whisper => format!(
                                            "Active clip: {active_name}  ·  Binary: {whisper_label}"
                                        ),
                                        SubtitleToolMode::BitmapOcr => format!(
                                            "Active file: {active_name}  ·  Tesseract: {}",
                                            self.binaries
                                                .tesseract
                                                .as_ref()
                                                .map(|p| p.display().to_string())
                                                .unwrap_or_else(|| "Not found on PATH".into())
                                        ),
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child({
                                let b = Button::new("tr-mode-whisper")
                                    .xsmall()
                                    .disabled(self.is_running)
                                    .label("Speech (Whisper)");
                                let b = if self.mode == SubtitleToolMode::Whisper {
                                    b.primary()
                                } else {
                                    b.ghost()
                                };
                                b.on_click(cx.listener(|this, _, _, cx| {
                                    this.mode = SubtitleToolMode::Whisper;
                                    cx.notify();
                                }))
                            })
                            .child({
                                let b = Button::new("tr-mode-ocr")
                                    .xsmall()
                                    .disabled(self.is_running)
                                    .label("Bitmap OCR (PGS/VOBSUB)");
                                let b = if self.mode == SubtitleToolMode::BitmapOcr {
                                    b.primary()
                                } else {
                                    b.ghost()
                                };
                                b.on_click(cx.listener(|this, _, _, cx| {
                                    this.mode = SubtitleToolMode::BitmapOcr;
                                    this.scan_bitmap_tracks(cx);
                                    cx.notify();
                                }))
                            })
                            .child(
                                Button::new("tr-pick-file")
                                    .outline()
                                    .small()
                                    .disabled(self.is_running)
                                    .label("Choose File…")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.pick_custom_file(cx);
                                    })),
                            )
                            .child(
                                Button::new("tr-close")
                                    .ghost()
                                    .small()
                                    .label("Back to Queue")
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.emit(TranscriptionEvent::Close);
                                    })),
                            ),
                    ),
            )
            // Queue clip selector strip
            .when(!self.items.is_empty(), |el| {
                el.child(
                    div()
                        .w_full()
                        .px_5()
                        .py_2()
                        .bg(design::surface::PANEL)
                        .border_b(design::HAIRLINE)
                        .border_color(design::ring::SUBTLE)
                        .flex()
                        .items_center()
                        .flex_wrap()
                        .gap_1()
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme_muted)
                                .mr_2()
                                .child("Queue Clip:"),
                        )
                        .children(self.items.iter().map(|item| {
                            let id = item.id;
                            let active =
                                self.custom_file_path.is_none() && selected_id == Some(id);
                            let btn = Button::new(SharedString::from(format!("tr-clip-{id}")))
                                .xsmall()
                                .disabled(self.is_running)
                                .label(item.label.clone());
                            let btn = if active { btn.primary() } else { btn.ghost() };
                            btn.on_click(cx.listener(move |this, _, _, cx| {
                                if this.selected_item_id != Some(id) || this.custom_file_path.is_some() {
                                    this.selected_item_id = Some(id);
                                    this.custom_file_path = None;
                                    this.generation = this.generation.wrapping_add(1);
                                    this.clear_transcript_results();
                                    this.scan_bitmap_tracks(cx);
                                }
                                cx.notify();
                            }))
                        })),
                )
            })
            .when_some(self.notice.clone(), |el, msg| {
                el.child(
                    div()
                        .w_full()
                        .px_5()
                        .py_2()
                        .bg(design::banner::WARNING.bg)
                        .border_b(design::HAIRLINE)
                        .border_color(design::banner::WARNING.border)
                        .text_xs()
                        .text_color(design::banner::WARNING.fg)
                        .child(msg),
                )
            })
            // Main workspace
            .child(
                div()
                    .id("transcription-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_5()
                    .flex()
                    .flex_col()
                    .gap_4()
                    // Bitmap OCR settings card (when in Bitmap OCR mode)
                    .when(self.mode == SubtitleToolMode::BitmapOcr, |el| {
                        let tesseract_ok = self.binaries.tesseract.is_some();
                        let ext = active_path
                            .as_ref()
                            .and_then(|p| p.extension())
                            .and_then(|e| e.to_str())
                            .map(|s| s.to_ascii_lowercase())
                            .unwrap_or_default();
                        let is_standalone = ext == "sup" || ext == "idx";
                        el.child(
                            div()
                                .w_full()
                                .p_4()
                                .rounded(design::radius::XL)
                                .bg(design::surface::CARD)
                                .border(design::HAIRLINE)
                                .border_color(design::ring::DEFAULT)
                                .shadow(design::shadow::card())
                                .flex()
                                .flex_col()
                                .gap_3()
                                // Track result tabs when multiple audio tracks were transcribed
                                .when(self.track_results.len() > 1, |card| {
                                    card.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .flex_wrap()
                                            .gap_1p5()
                                            .pb_2()
                                            .border_b(design::HAIRLINE)
                                            .border_color(design::ring::SUBTLE)
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(theme_muted)
                                                    .mr_1()
                                                    .child("Generated Tracks:"),
                                            )
                                            .children(self.track_results.iter().enumerate().map(
                                                |(r_idx, res)| {
                                                    let active = r_idx == self.active_result_idx;
                                                    let b = Button::new(SharedString::from(
                                                        format!("tr-res-tab-{r_idx}"),
                                                    ))
                                                    .xsmall()
                                                    .label(format!(
                                                        "{} ({} cues)",
                                                        res.label,
                                                        res.segments.len()
                                                    ));
                                                    let b =
                                                        if active { b.primary() } else { b.outline() };
                                                    b.on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            this.sync_active_result_segments();
                                                            this.select_track_result(r_idx);
                                                            cx.notify();
                                                        },
                                                    ))
                                                },
                                            )),
                                    )
                                })
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .flex_wrap()
                                        .gap_1()
                                        .child(
                                            div()
                                                .w(px(105.0))
                                                .text_xs()
                                                .text_color(theme_muted)
                                                .child("OCR Language:"),
                                        )
                                        .children({
                                            let mut langs: Vec<(String, String)> = OCR_LANGUAGES
                                                .iter()
                                                .map(|(c, l)| ((*c).to_string(), (*l).to_string()))
                                                .collect();
                                            for installed in &self.installed_ocr_langs {
                                                if is_non_text_tesseract_model(installed) {
                                                    continue;
                                                }
                                                if !langs.iter().any(|(c, _)| c == installed) {
                                                    langs.push((
                                                        installed.clone(),
                                                        tesseract_language_display_name(installed),
                                                    ));
                                                }
                                            }
                                            langs.into_iter().take(18).map(|(code, label)| {
                                                let active = self.ocr_language == code;
                                                let installed = self.installed_ocr_langs.is_empty()
                                                    || self.installed_ocr_langs.iter().any(|l| l == &code);
                                                let display = if installed {
                                                    label
                                                } else {
                                                    format!("{label} (missing)")
                                                };
                                                let b = Button::new(SharedString::from(format!(
                                                    "ocr-lang-{code}"
                                                )))
                                                .xsmall()
                                                .disabled(self.is_running)
                                                .label(display);
                                                let b = if active { b.primary() } else { b.ghost() };
                                                b.on_click(cx.listener(move |this, _, _, cx| {
                                                    this.ocr_language = code.clone();
                                                    cx.emit(TranscriptionEvent::OcrLanguageChanged(
                                                        code.clone(),
                                                    ));
                                                    cx.notify();
                                                }))
                                            })
                                        }),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .flex_wrap()
                                        .gap_1()
                                        .child(
                                            div()
                                                .w(px(105.0))
                                                .text_xs()
                                                .text_color(theme_muted)
                                                .child("Bitmap Track:"),
                                        )
                                        .when(is_standalone, |row| {
                                            row.child(
                                                div()
                                                    .text_xs()
                                                    .text_color(rgb(0x86efac))
                                                    .child(format!(
                                                        "Standalone .{ext} subtitle file ready"
                                                    )),
                                            )
                                        })
                                        .when(!is_standalone && self.bitmap_tracks.is_empty(), |row| {
                                            row.child(
                                                div()
                                                    .text_xs()
                                                    .text_color(theme_muted)
                                                    .child("No embedded PGS/VOBSUB tracks found (choose a Blu-ray/DVD MKV or standalone .sup / .idx file)"),
                                            )
                                        })
                                        .when(!is_standalone && !self.bitmap_tracks.is_empty(), |row| {
                                            row.children(self.bitmap_tracks.iter().map(|t| {
                                                let sidx = t.subtitle_index;
                                                let active = self.selected_bitmap_track == Some(sidx);
                                                let b = Button::new(SharedString::from(format!(
                                                    "ocr-trk-{sidx}"
                                                )))
                                                .xsmall()
                                                .disabled(self.is_running)
                                                .label(t.display_label());
                                                let b = if active { b.primary() } else { b.ghost() };
                                                b.on_click(cx.listener(move |this, _, _, cx| {
                                                    this.selected_bitmap_track = Some(sidx);
                                                    cx.notify();
                                                }))
                                            }))
                                        }),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            Button::new("ocr-start")
                                                .primary()
                                                .small()
                                                .disabled(
                                                    self.is_running
                                                        || !tesseract_ok
                                                        || active_path.is_none()
                                                        || (!is_standalone
                                                            && self.bitmap_tracks.is_empty()),
                                                )
                                                .label("Run Bitmap Subtitle OCR → SRT")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.start_bitmap_ocr(cx);
                                                })),
                                        )
                                        .when(self.is_running, |row| {
                                            row.child(
                                                Button::new("ocr-cancel")
                                                    .danger()
                                                    .small()
                                                    .label("Cancel")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.cancel_transcription(cx);
                                                    })),
                                            )
                                        }),
                                )
                                .when(self.is_running || self.progress > 0.0, |card| {
                                    card.child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap_1()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(theme_muted)
                                                    .child(self.stage.clone()),
                                            )
                                            .child(Progress::new("ocr-progress").value(
                                                (self.progress * 100.0).clamp(0.0, 100.0) as f32,
                                            )),
                                    )
                                }),
                        )
                    })
                    // Settings card (Whisper mode)
                    .when(self.mode == SubtitleToolMode::Whisper, |el| {
                        el.child(
                        div()
                            .w_full()
                            .p_4()
                            .rounded(design::radius::XL)
                            .bg(design::surface::CARD)
                            .border(design::HAIRLINE)
                            .border_color(design::ring::DEFAULT)
                            .shadow(design::shadow::card())
                            .flex()
                            .flex_col()
                            .gap_3()
                            // Multi-track Audio selector with per-track Whisper & ISO language metadata
                            .when(!self.audio_track_targets.is_empty(), |card| {
                                let selected_count = self
                                    .audio_track_targets
                                    .iter()
                                    .filter(|t| t.selected)
                                    .count();
                                let multi_streams = self.audio_track_targets.len() > 1;
                                card.child(
                                    div()
                                        .w_full()
                                        .p_2p5()
                                        .rounded(design::radius::LG)
                                        .bg(design::surface::SUBSURFACE)
                                        .border(design::HAIRLINE)
                                        .border_color(design::ring::SUBTLE)
                                        .flex()
                                        .flex_col()
                                        .gap_2()
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .gap_2()
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(theme_fg)
                                                        .child(if multi_streams {
                                                            format!(
                                                                "Audio Tracks to Transcribe ({selected_count}/{} selected — each creates a subtitle track with language metadata)",
                                                                self.audio_track_targets.len()
                                                            )
                                                        } else {
                                                            "Audio Track & Output Subtitle Language Metadata".to_string()
                                                        }),
                                                )
                                                .when(multi_streams, |hdr| {
                                                    hdr.child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap_1()
                                                            .child(
                                                                Button::new("wa-select-all")
                                                                    .outline()
                                                                    .xsmall()
                                                                    .disabled(self.is_running)
                                                                    .label("Select All")
                                                                    .on_click(cx.listener(
                                                                        |this, _, _, cx| {
                                                                            for t in &mut this
                                                                                .audio_track_targets
                                                                            {
                                                                                t.selected = true;
                                                                            }
                                                                            cx.notify();
                                                                        },
                                                                    )),
                                                            )
                                                            .child(
                                                                Button::new("wa-select-first")
                                                                    .ghost()
                                                                    .xsmall()
                                                                    .disabled(self.is_running)
                                                                    .label("Only #1")
                                                                    .on_click(cx.listener(
                                                                        |this, _, _, cx| {
                                                                            for (i, t) in this
                                                                                .audio_track_targets
                                                                                .iter_mut()
                                                                                .enumerate()
                                                                            {
                                                                                t.selected = i == 0;
                                                                            }
                                                                            cx.notify();
                                                                        },
                                                                    )),
                                                            ),
                                                    )
                                                }),
                                        )
                                        .children(self.audio_track_targets.iter().enumerate().map(
                                            |(t_idx, target)| {
                                                let is_sel = target.selected;
                                                let is_lang_open =
                                                    self.expanded_track_lang_idx == Some(t_idx);
                                                let lang_name =
                                                    if target.whisper_language == "auto" {
                                                        "Auto".to_string()
                                                    } else {
                                                        format!(
                                                            "{} ({})",
                                                            language_display_name(
                                                                &target.iso_language
                                                            ),
                                                            target.iso_language.to_uppercase()
                                                        )
                                                    };
                                                let tr_en = target.translate_to_english;
                                                let cur_wlang = target.whisper_language.clone();
                                                div()
                                                    .w_full()
                                                    .px_2p5()
                                                    .py_1p5()
                                                    .rounded(design::radius::MD)
                                                    .bg(if is_sel {
                                                        design::surface::CARD_SELECTED
                                                    } else {
                                                        design::surface::CARD
                                                    })
                                                    .border(design::HAIRLINE)
                                                    .border_color(if is_sel {
                                                        design::ring::SELECTED
                                                    } else {
                                                        design::ring::SUBTLE
                                                    })
                                                    .flex()
                                                    .flex_col()
                                                    .gap_1p5()
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .justify_between()
                                                            .gap_2()
                                                            .child(
                                                                div()
                                                                    .flex()
                                                                    .items_center()
                                                                    .gap_2()
                                                                    .min_w_0()
                                                                    .child({
                                                                        let b = Button::new(
                                                                            SharedString::from(
                                                                                format!(
                                                                                    "wa-sel-{t_idx}"
                                                                                ),
                                                                            ),
                                                                        )
                                                                        .xsmall()
                                                                        .disabled(self.is_running)
                                                                        .label(if is_sel {
                                                                            "✓"
                                                                        } else {
                                                                            "○"
                                                                        });
                                                                        let b = if is_sel {
                                                                            b.primary()
                                                                        } else {
                                                                            b.ghost()
                                                                        };
                                                                        b.on_click(cx.listener(
                                                                            move |this, _, _, cx| {
                                                                                if let Some(t) = this
                                                                                    .audio_track_targets
                                                                                    .get_mut(t_idx)
                                                                                {
                                                                                    t.selected =
                                                                                        !t.selected;
                                                                                }
                                                                                cx.notify();
                                                                            },
                                                                        ))
                                                                    })
                                                                    .child(
                                                                        div()
                                                                            .text_xs()
                                                                            .font_weight(
                                                                                FontWeight::MEDIUM,
                                                                            )
                                                                            .text_color(theme_fg)
                                                                            .truncate()
                                                                            .child(
                                                                                target.label.clone(),
                                                                            ),
                                                                    ),
                                                            )
                                                            .child(
                                                                div()
                                                                    .flex()
                                                                    .items_center()
                                                                    .gap_1()
                                                                    .flex_shrink_0()
                                                                    .child({
                                                                        let b = Button::new(
                                                                            SharedString::from(
                                                                                format!(
                                                                                    "wa-lang-btn-{t_idx}"
                                                                                ),
                                                                            ),
                                                                        )
                                                                        .xsmall()
                                                                        .disabled(self.is_running)
                                                                        .label(format!(
                                                                            "Lang: {lang_name} ▾"
                                                                        ));
                                                                        let b = if is_lang_open {
                                                                            b.primary()
                                                                        } else {
                                                                            b.outline()
                                                                        };
                                                                        b.on_click(cx.listener(
                                                                            move |this, _, _, cx| {
                                                                                this.expanded_track_lang_idx =
                                                                                    if this.expanded_track_lang_idx == Some(t_idx) {
                                                                                        None
                                                                                    } else {
                                                                                        Some(t_idx)
                                                                                    };
                                                                                cx.notify();
                                                                            },
                                                                        ))
                                                                    })
                                                                    .child({
                                                                        let b = Button::new(
                                                                            SharedString::from(
                                                                                format!(
                                                                                    "wa-tr-en-{t_idx}"
                                                                                ),
                                                                            ),
                                                                        )
                                                                        .xsmall()
                                                                        .disabled(self.is_running)
                                                                        .label("→ EN");
                                                                        let b = if tr_en {
                                                                            b.primary()
                                                                        } else {
                                                                            b.ghost()
                                                                        };
                                                                        b.on_click(cx.listener(
                                                                            move |this, _, _, cx| {
                                                                                if let Some(t) = this
                                                                                    .audio_track_targets
                                                                                    .get_mut(t_idx)
                                                                                {
                                                                                    t.translate_to_english =
                                                                                        !t.translate_to_english;
                                                                                }
                                                                                cx.notify();
                                                                            },
                                                                        ))
                                                                    }),
                                                            ),
                                                    )
                                                    .when(is_lang_open, |row| {
                                                        row.child(
                                                            div()
                                                                .pt_1()
                                                                .border_t(design::HAIRLINE)
                                                                .border_color(design::ring::SUBTLE)
                                                                .flex()
                                                                .items_center()
                                                                .flex_wrap()
                                                                .gap_1()
                                                                .children(
                                                                    SUBTITLE_LANGUAGES.iter().map(
                                                                        |(iso, wcode, name)| {
                                                                            let active =
                                                                                cur_wlang == *wcode;
                                                                            let iso_s =
                                                                                (*iso).to_string();
                                                                            let w_s = (*wcode)
                                                                                .to_string();
                                                                            let name_s =
                                                                                (*name).to_string();
                                                                            let b = Button::new(
                                                                                SharedString::from(
                                                                                    format!(
                                                                                        "wa-lp-{t_idx}-{iso}"
                                                                                    ),
                                                                                ),
                                                                            )
                                                                            .xsmall()
                                                                            .label(if *iso == "und" {
                                                                                "Auto".to_string()
                                                                            } else {
                                                                                format!(
                                                                                    "{name} ({})",
                                                                                    iso.to_uppercase()
                                                                                )
                                                                            });
                                                                            let b = if active {
                                                                                b.primary()
                                                                            } else {
                                                                                b.ghost()
                                                                            };
                                                                            b.on_click(cx.listener(
                                                                                move |this, _, _, cx| {
                                                                                    if let Some(t) = this
                                                                                        .audio_track_targets
                                                                                        .get_mut(t_idx)
                                                                                    {
                                                                                        let prev_auto =
                                                                                            language_display_name(
                                                                                                &t.iso_language,
                                                                                            );
                                                                                        t.whisper_language =
                                                                                            w_s.clone();
                                                                                        t.iso_language =
                                                                                            iso_s.clone();
                                                                                        if t.title.is_empty()
                                                                                            || t.title.eq_ignore_ascii_case(prev_auto)
                                                                                            || t.title.starts_with("Track ")
                                                                                        {
                                                                                            t.title = if iso_s == "und" {
                                                                                                format!("Track {}", t.stream_index + 1)
                                                                                            } else {
                                                                                                name_s.clone()
                                                                                            };
                                                                                        }
                                                                                        t.selected = true;
                                                                                    }
                                                                                    this.expanded_track_lang_idx = None;
                                                                                    cx.notify();
                                                                                },
                                                                            ))
                                                                        },
                                                                    ),
                                                                ),
                                                        )
                                                    })
                                            },
                                        )),
                                )
                            })
                            // Model pills
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .flex_wrap()
                                    .gap_1()
                                    .child(
                                        div()
                                            .w(px(90.0))
                                            .text_xs()
                                            .text_color(theme_muted)
                                            .child("Model:"),
                                    )
                                    .children(WhisperModel::ALL.iter().copied().map(|m| {
                                        let active = self.config.model == m
                                            && self.config.model_path.is_none();
                                        let btn = Button::new(SharedString::from(format!(
                                            "wm-{m:?}"
                                        )))
                                        .xsmall()
                                        .disabled(self.is_running)
                                        .label(m.label());
                                        let btn = if active { btn.primary() } else { btn.ghost() };
                                        btn.on_click(cx.listener(move |this, _, _, cx| {
                                            this.config.model = m;
                                            this.config.model_path = None;
                                            this.refresh_model_cache();
                                            cx.emit(TranscriptionEvent::ConfigChanged(Box::new(
                                                this.config.clone(),
                                            )));
                                            cx.notify();
                                        }))
                                    }))
                                    .child(
                                        Button::new("wm-pick-bin")
                                            .outline()
                                            .xsmall()
                                            .disabled(self.is_running)
                                            .label("Pick .bin Model…")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.pick_model_file(cx);
                                            })),
                                    )
                                    .when(self.config.model_path.is_some(), |el| {
                                        el.child(
                                            Button::new("wm-clear-bin")
                                                .ghost()
                                                .xsmall()
                                                .disabled(self.is_running)
                                                .label("Clear Custom")
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.config.model_path = None;
                                                    this.refresh_model_cache();
                                                    cx.emit(TranscriptionEvent::ModelPathChanged(
                                                        None,
                                                    ));
                                                    cx.notify();
                                                })),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .w(px(90.0))
                                            .text_xs()
                                            .text_color(theme_muted)
                                            .child("Model File:"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(if resolved_model.is_some() {
                                                rgb(0x86efac)
                                            } else {
                                                rgb(0xfcd34d)
                                            })
                                            .truncate()
                                            .child(format!(
                                                "{model_label}  ·  {}",
                                                self.config.model.size_and_ram_label()
                                            )),
                                    ),
                            )
                            // Language pills (all 30 SwiftUI languages with compact/expanded toggle)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .flex_wrap()
                                    .gap_1()
                                    .child(
                                        div()
                                            .w(px(90.0))
                                            .text_xs()
                                            .text_color(theme_muted)
                                            .child("Language:"),
                                    )
                                    .children(
                                        WHISPER_LANGUAGES
                                            .iter()
                                            .copied()
                                            .enumerate()
                                            .filter(|(idx, (code, _))| {
                                                self.show_all_languages
                                                    || *idx < 10
                                                    || self.config.language == *code
                                            })
                                            .map(|(_, (code, lbl))| {
                                                let active = self.config.language == code;
                                                let btn = Button::new(SharedString::from(format!(
                                                    "wl-{code}"
                                                )))
                                                .xsmall()
                                                .label(lbl);
                                                let btn = if active {
                                                    btn.primary()
                                                } else {
                                                    btn.ghost()
                                                };
                                                btn.on_click(cx.listener(move |this, _, _, cx| {
                                                    this.config.language = code.to_string();
                                                    let iso = whisper_to_iso639_2(code).to_string();
                                                    for target in &mut this.audio_track_targets {
                                                        target.whisper_language = code.to_string();
                                                        if target.translate_to_english {
                                                            target.iso_language = "eng".to_string();
                                                        } else {
                                                            target.iso_language = iso.clone();
                                                        }
                                                    }
                                                    cx.emit(TranscriptionEvent::ConfigChanged(Box::new(
                                                        this.config.clone(),
                                                    )));
                                                    cx.notify();
                                                }))
                                            }),
                                    )
                                    .child(
                                        Button::new("wl-more-langs")
                                            .outline()
                                            .xsmall()
                                            .label(if self.show_all_languages {
                                                "Fewer…"
                                            } else {
                                                "All 30 Languages…"
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.show_all_languages = !this.show_all_languages;
                                                cx.notify();
                                            })),
                                    )
                                    .child({
                                        let tr = self.config.translate_to_english;
                                        let btn = Button::new("wl-translate")
                                            .xsmall()
                                            .label("Translate → EN");
                                        let btn = if tr { btn.primary() } else { btn.ghost() };
                                        btn.on_click(cx.listener(|this, _, _, cx| {
                                            this.config.translate_to_english =
                                                !this.config.translate_to_english;
                                            let tr_now = this.config.translate_to_english;
                                            for target in &mut this.audio_track_targets {
                                                target.translate_to_english = tr_now;
                                                if tr_now {
                                                    target.iso_language = "eng".to_string();
                                                } else {
                                                    target.iso_language = whisper_to_iso639_2(
                                                        &target.whisper_language,
                                                    )
                                                    .to_string();
                                                }
                                            }
                                            cx.emit(TranscriptionEvent::ConfigChanged(Box::new(
                                                this.config.clone(),
                                            )));
                                            cx.notify();
                                        }))
                                    })
                                    .child({
                                        let fast = self.config.faster_transcription;
                                        let btn = Button::new("wl-faster")
                                            .xsmall()
                                            .label(if fast {
                                                "Faster 30s Chunks: On"
                                            } else {
                                                "Faster 30s Chunks: Off"
                                            });
                                        let btn = if fast { btn.primary() } else { btn.ghost() };
                                        btn.on_click(cx.listener(|this, _, _, cx| {
                                            this.config.faster_transcription =
                                                !this.config.faster_transcription;
                                            cx.emit(TranscriptionEvent::ConfigChanged(Box::new(
                                                this.config.clone(),
                                            )));
                                            cx.notify();
                                        }))
                                    }),
                            )
                            // Custom Vocabulary / Initial Prompt row
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .w(px(90.0))
                                            .text_xs()
                                            .text_color(theme_muted)
                                            .child("Vocabulary:"),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .child(Input::new(&self.vocab_input).small()),
                                    ),
                            )
                            // Silero VAD + wav2vec2 Forced Alignment row
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .flex_wrap()
                                    .gap_2()
                                    .child(
                                        div()
                                            .w(px(90.0))
                                            .text_xs()
                                            .text_color(theme_muted)
                                            .child("VAD / Align:"),
                                    )
                                    .child({
                                        let en = self.config.vad_enabled;
                                        let vad_ok = resolved_vad.is_some();
                                        let label = if en && vad_ok {
                                            "Silero VAD: On"
                                        } else if en {
                                            "Silero VAD: Missing"
                                        } else {
                                            "Silero VAD: Off"
                                        };
                                        let btn = Button::new("tr-vad-toggle")
                                            .xsmall()
                                            .disabled(self.is_running)
                                            .label(label);
                                        let btn = if en && vad_ok {
                                            btn.primary()
                                        } else {
                                            btn.outline()
                                        };
                                        btn.on_click(cx.listener(|this, _, _, cx| {
                                            this.config.vad_enabled = !this.config.vad_enabled;
                                            cx.emit(TranscriptionEvent::ConfigChanged(Box::new(
                                                this.config.clone(),
                                            )));
                                            cx.notify();
                                        }))
                                    })
                                    .child(
                                        Button::new("tr-vad-pick")
                                            .ghost()
                                            .xsmall()
                                            .disabled(self.is_running)
                                            .label("VAD Model…")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.pick_vad_model_file(cx);
                                            })),
                                    )
                                    .child({
                                        let en = self.config.wav2vec2_enabled;
                                        let w2v_ok = resolved_w2v.is_some();
                                        let label = if en && w2v_ok {
                                            "wav2vec2 Align: On"
                                        } else if en {
                                            "wav2vec2: Pick Model"
                                        } else {
                                            "wav2vec2 Align: Off"
                                        };
                                        let btn = Button::new("tr-w2v-toggle")
                                            .xsmall()
                                            .label(label);
                                        let btn = if en && w2v_ok {
                                            btn.primary()
                                        } else {
                                            btn.outline()
                                        };
                                        btn.on_click(cx.listener(|this, _, _, cx| {
                                            this.config.wav2vec2_enabled =
                                                !this.config.wav2vec2_enabled;
                                            cx.emit(TranscriptionEvent::ConfigChanged(Box::new(
                                                this.config.clone(),
                                            )));
                                            cx.notify();
                                        }))
                                    })
                                    .child(
                                        Button::new("tr-w2v-pick")
                                            .outline()
                                            .xsmall()
                                            .label("wav2vec2 Model Folder…")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.pick_wav2vec2_dir(cx);
                                            })),
                                    )
                                    .when_some(resolved_w2v.as_ref(), |el, p| {
                                        el.child(
                                            div()
                                                .text_xs()
                                                .text_color(rgb(0x86efac))
                                                .truncate()
                                                .child(
                                                    p.file_name()
                                                        .and_then(|n| n.to_str())
                                                        .unwrap_or("wav2vec2")
                                                        .to_string(),
                                                ),
                                        )
                                    }),
                            )
                            // Format & Run row
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_3()
                                    .pt_2()
                                    .border_t(design::HAIRLINE)
                                    .border_color(design::ring::SUBTLE)
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .child(
                                                div()
                                                    .w(px(90.0))
                                                    .text_xs()
                                                    .text_color(theme_muted)
                                                    .child("Output Format:"),
                                            )
                                            .children(TranscriptFormat::ALL.iter().copied().map(
                                                |fmt| {
                                                    let active = self.config.format == fmt;
                                                    let btn = Button::new(SharedString::from(
                                                        format!("wf-{fmt:?}"),
                                                    ))
                                                    .xsmall()
                                                    .disabled(self.is_running)
                                                    .label(fmt.label());
                                                    let btn = if active {
                                                        btn.primary()
                                                    } else {
                                                        btn.ghost()
                                                    };
                                                    btn.on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            this.config.format = fmt;
                                                            cx.emit(
                                                                TranscriptionEvent::ConfigChanged(
                                                                    Box::new(this.config.clone()),
                                                                ),
                                                            );
                                                            cx.notify();
                                                        },
                                                    ))
                                                },
                                            )),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1()
                                            .child(
                                                div()
                                                    .w(px(90.0))
                                                    .text_xs()
                                                    .text_color(theme_muted)
                                                    .child("Speaker Style:"),
                                            )
                                            .children(SubtitleSpeakerStyle::ALL.iter().copied().map(
                                                |style| {
                                                    let active = self.config.speaker_style == style;
                                                    let btn = Button::new(SharedString::from(
                                                        format!("wsp-{style:?}"),
                                                    ))
                                                    .xsmall()
                                                    .disabled(self.is_running)
                                                    .label(style.label());
                                                    let btn = if active {
                                                        btn.primary()
                                                    } else {
                                                        btn.ghost()
                                                    };
                                                    btn.on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            this.config.speaker_style = style;
                                                            let source_segs = if !this.raw_segments.is_empty() {
                                                                &this.raw_segments
                                                            } else {
                                                                &this.segments
                                                            };
                                                            if !this.diarization_segments.is_empty()
                                                                && !source_segs.is_empty()
                                                            {
                                                                let mut words = words_from_segments(source_segs);
                                                                assign_speaker_segments_to_words(
                                                                    &mut words,
                                                                    &this.diarization_segments,
                                                                    0.5,
                                                                );
                                                                let sample: String = source_segs
                                                                    .iter()
                                                                    .take(20)
                                                                    .map(|s| s.text.as_str())
                                                                    .collect::<Vec<_>>()
                                                                    .join(" ");
                                                                let lang = (this.config.language != "auto")
                                                                    .then_some(this.config.language.as_str());
                                                                let builder = SubtitleCueBuilder {
                                                                    max_line_length: this.config.max_line_length,
                                                                    script: TranscriptScript::detect(lang, &sample),
                                                                    speaker_style: style,
                                                                    ..Default::default()
                                                                };
                                                                let cues = builder.build_cues(&words);
                                                                this.segments = cues
                                                                    .iter()
                                                                    .enumerate()
                                                                    .map(|(i, cue)| TranscriptSegment {
                                                                        index: i + 1,
                                                                        start_secs: cue.start,
                                                                        end_secs: cue.end,
                                                                        text: cue.lines.join("\n"),
                                                                        words: Vec::new(),
                                                                    })
                                                                    .collect();
                                                                this.sync_active_result_segments();
                                                                if let Some(srt_path) = this.last_srt_path.clone() {
                                                                    let srt_body = amc_core::format_srt(&this.segments);
                                                                    cx.background_executor()
                                                                        .spawn(async move {
                                                                            let _ = amc_core::atomic_write_string(&srt_path, &srt_body);
                                                                        })
                                                                        .detach();
                                                                }
                                                            }
                                                            cx.emit(
                                                                TranscriptionEvent::ConfigChanged(
                                                                    Box::new(this.config.clone()),
                                                                ),
                                                            );
                                                            cx.notify();
                                                        },
                                                    ))
                                                },
                                            )),
                                    )
                                    .child(if self.is_running {
                                        Button::new("tr-cancel")
                                            .danger()
                                            .small()
                                            .label("Cancel")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.cancel_transcription(cx);
                                            }))
                                    } else {
                                        let sel_n = self
                                            .audio_track_targets
                                            .iter()
                                            .filter(|t| t.selected)
                                            .count();
                                        let start_label = if sel_n > 1 {
                                            format!("Transcribe {sel_n} Tracks")
                                        } else {
                                            "Transcribe Clip".to_string()
                                        };
                                        Button::new("tr-start")
                                            .primary()
                                            .small()
                                            .disabled(active_path.is_none())
                                            .label(start_label)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.start_transcription(cx);
                                            }))
                                    }),
                            )
                            .when(self.is_running, |el| {
                                el.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_3()
                                        .child(
                                            div().flex_1().child(
                                                Progress::new("tr-progress").value(
                                                    (self.progress * 100.0).clamp(0.0, 100.0) as f32,
                                                ),
                                            ),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(rgb(0x93c5fd))
                                                .child(self.stage.clone()),
                                        ),
                                )
                            }),
                        )
                    })
                    // Results card
                    .when(!self.segments.is_empty() || self.last_output_path.is_some(), |el| {
                        let out_lbl = self
                            .last_output_path
                            .as_ref()
                            .map(|p| p.display().to_string())
                            .unwrap_or_default();
                        el.child(
                            div()
                                .w_full()
                                .p_4()
                                .rounded(design::radius::XL)
                                .bg(design::surface::CARD)
                                .border(design::HAIRLINE)
                                .border_color(design::ring::DEFAULT)
                                .shadow(design::shadow::card())
                                .flex()
                                .flex_col()
                                .gap_3()
                                // Track result tabs when multiple audio tracks were transcribed
                                .when(self.track_results.len() > 1, |card| {
                                    card.child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .flex_wrap()
                                            .gap_1p5()
                                            .pb_2()
                                            .border_b(design::HAIRLINE)
                                            .border_color(design::ring::SUBTLE)
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(theme_muted)
                                                    .mr_1()
                                                    .child("Generated Tracks:"),
                                            )
                                            .children(self.track_results.iter().enumerate().map(
                                                |(r_idx, res)| {
                                                    let active = r_idx == self.active_result_idx;
                                                    let b = Button::new(SharedString::from(
                                                        format!("tr-res-tab-{r_idx}"),
                                                    ))
                                                    .xsmall()
                                                    .label(format!(
                                                        "{} ({} cues)",
                                                        res.label,
                                                        res.segments.len()
                                                    ));
                                                    let b =
                                                        if active { b.primary() } else { b.outline() };
                                                    b.on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            this.sync_active_result_segments();
                                                            this.select_track_result(r_idx);
                                                            cx.notify();
                                                        },
                                                    ))
                                                },
                                            )),
                                    )
                                })
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap_2()
                                        .child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .child(
                                                    div()
                                                        .text_sm()
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .child(if self.segments.len() > 60 {
                                                            format!(
                                                                "Transcript ({} segments — showing first 60)",
                                                                self.segments.len()
                                                            )
                                                        } else {
                                                            format!(
                                                                "Transcript ({} segments)",
                                                                self.segments.len()
                                                            )
                                                        }),
                                                )
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .text_color(rgb(0x86efac))
                                                        .truncate()
                                                        .child(format!("Saved → {out_lbl}")),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_2()
                                                .when(
                                                    !self.segments.is_empty()
                                                        && !self.is_running
                                                        && results_match_active
                                                        && resolved_w2v.is_some(),
                                                    |el| {
                                                        el.child(
                                                            Button::new("tr-run-align")
                                                                .outline()
                                                                .xsmall()
                                                                .label("Align Words (wav2vec2)")
                                                                .on_click(cx.listener(
                                                                    |this, _, _, cx| {
                                                                        this.run_standalone_wav2vec2_align(cx);
                                                                    },
                                                                )),
                                                        )
                                                    },
                                                )
                                                .child(
                                                    Button::new("tr-copy-txt")
                                                        .outline()
                                                        .xsmall()
                                                        .label("Copy Text")
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            let text = format_txt(&this.segments);
                                                            cx.write_to_clipboard(
                                                                ClipboardItem::new_string(text),
                                                            );
                                                            this.notice = Some(
                                                                "Copied transcript to clipboard."
                                                                    .into(),
                                                            );
                                                            cx.notify();
                                                        })),
                                                )
                                                .child(
                                                    Button::new("tr-load-diarization")
                                                        .outline()
                                                        .xsmall()
                                                        .disabled(self.segments.is_empty() || self.is_running)
                                                        .label(if self.diarization_segments.is_empty() {
                                                            "Load Diarization…"
                                                        } else {
                                                            "Diarization Loaded…"
                                                        })
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.pick_diarization_file(cx);
                                                        })),
                                                )
                                                .child(
                                                    Button::new("tr-embed-srt-now")
                                                        .outline()
                                                        .xsmall()
                                                        .disabled(self.is_running || self.result_source_path.is_none())
                                                        .label(if self.track_results.len() > 1 {
                                                            format!(
                                                                "Embed All {} Tracks",
                                                                self.track_results.len()
                                                            )
                                                        } else {
                                                            "Embed SRT into Video".to_string()
                                                        })
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            let Some(ffmpeg) = this.binaries.ffmpeg.clone() else {
                                                                this.notice = Some("FFmpeg binary not found.".into());
                                                                cx.notify();
                                                                return;
                                                            };
                                                            let Some(video_path) = this.result_source_path.clone() else {
                                                                return;
                                                            };
                                                            this.sync_active_result_segments();
                                                            let mut embed_tracks: Vec<SubtitleEmbedTrack> = Vec::new();
                                                            if !this.track_results.is_empty() {
                                                                for (idx, tr) in this.track_results.iter().enumerate() {
                                                                    let srt_content = amc_core::format_srt(&tr.segments);
                                                                    if let Err(e) = std::fs::write(&tr.srt_path, &srt_content) {
                                                                        this.notice = Some(format!("Failed to write SRT: {e}"));
                                                                        cx.notify();
                                                                        return;
                                                                    }
                                                                    embed_tracks.push(SubtitleEmbedTrack {
                                                                        srt_path: tr.srt_path.clone(),
                                                                        language: (tr.iso_language != "und")
                                                                            .then(|| tr.iso_language.clone()),
                                                                        title: tr.title.clone(),
                                                                        is_default: idx == 0,
                                                                        is_forced: false,
                                                                    });
                                                                }
                                                            } else {
                                                                let srt_content = amc_core::format_srt(&this.segments);
                                                                let srt_path = this
                                                                    .last_srt_path
                                                                    .clone()
                                                                    .unwrap_or_else(|| video_path.with_extension("srt"));
                                                                if let Err(e) = std::fs::write(&srt_path, &srt_content) {
                                                                    this.notice = Some(format!("Failed to write SRT: {e}"));
                                                                    cx.notify();
                                                                    return;
                                                                }
                                                                let lang = (this.config.language != "auto")
                                                                    .then(|| this.config.language.clone());
                                                                embed_tracks.push(SubtitleEmbedTrack {
                                                                    srt_path,
                                                                    language: lang,
                                                                    title: None,
                                                                    is_default: false,
                                                                    is_forced: false,
                                                                });
                                                            }
                                                            let track_count = embed_tracks.len();
                                                            let cancel = Arc::new(AtomicBool::new(false));
                                                            this.notice = Some(format!(
                                                                "Embedding {track_count} subtitle track(s) with language metadata…"
                                                            ));
                                                            cx.notify();
                                                            cx.spawn(async move |this, cx| {
                                                                let res = cx
                                                                    .background_executor()
                                                                    .spawn(async move {
                                                                        embed_subtitles_into_video(
                                                                            &ffmpeg,
                                                                            &video_path,
                                                                            &embed_tracks,
                                                                            cancel,
                                                                        )
                                                                    })
                                                                    .await;
                                                                let _ = this.update(cx, |v, cx| {
                                                                    v.notice = Some(match res {
                                                                        Ok(codec) => format!(
                                                                            "Embedded {track_count} subtitle track(s) ({codec}) with language metadata into video container."
                                                                        ),
                                                                        Err(e) => format!("Subtitle embed failed: {e}"),
                                                                    });
                                                                    cx.notify();
                                                                });
                                                            })
                                                            .detach();
                                                        })),
                                                )
                                                .child(
                                                    Button::new("tr-copy-broadcast-srt")
                                                        .outline()
                                                        .xsmall()
                                                        .label("Copy Broadcast SRT")
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            let sample: String = this
                                                                .segments
                                                                .iter()
                                                                .take(20)
                                                                .map(|s| s.text.as_str())
                                                                .collect::<Vec<_>>()
                                                                .join(" ");
                                                            let lang = (this.config.language != "auto")
                                                                .then_some(this.config.language.as_str());
                                                            let builder = SubtitleCueBuilder {
                                                                max_line_length: this.config.max_line_length,
                                                                script: TranscriptScript::detect(lang, &sample),
                                                                speaker_style: this.config.speaker_style,
                                                                ..Default::default()
                                                            };
                                                            let mut words = words_from_segments(&this.segments);
                                                            if !this.diarization_segments.is_empty() {
                                                                assign_speaker_segments_to_words(
                                                                    &mut words,
                                                                    &this.diarization_segments,
                                                                    0.5,
                                                                );
                                                            }
                                                            let srt = builder.build_srt(&words);
                                                            cx.write_to_clipboard(
                                                                ClipboardItem::new_string(srt),
                                                            );
                                                            this.notice = Some(
                                                                "Copied broadcast-timed SRT to clipboard."
                                                                    .into(),
                                                            );
                                                            cx.notify();
                                                        })),
                                                )
                                                .child(
                                                    Button::new("tr-save-broadcast-srt")
                                                        .outline()
                                                        .xsmall()
                                                        .label("Save Updated SRT")
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            let sample: String = this
                                                                .segments
                                                                .iter()
                                                                .take(20)
                                                                .map(|s| s.text.as_str())
                                                                .collect::<Vec<_>>()
                                                                .join(" ");
                                                            let lang = (this.config.language != "auto")
                                                                .then_some(this.config.language.as_str());
                                                            let builder = SubtitleCueBuilder {
                                                                max_line_length: this.config.max_line_length,
                                                                script: TranscriptScript::detect(lang, &sample),
                                                                speaker_style: this.config.speaker_style,
                                                                ..Default::default()
                                                            };
                                                            let mut words = words_from_segments(&this.segments);
                                                            if !this.diarization_segments.is_empty() {
                                                                assign_speaker_segments_to_words(
                                                                    &mut words,
                                                                    &this.diarization_segments,
                                                                    0.5,
                                                                );
                                                            }
                                                            let srt = builder.build_srt(&words);
                                                            let dest = this.last_srt_path.clone().or_else(|| {
                                                                this.result_source_path
                                                                    .as_ref()
                                                                    .map(|p| p.with_extension("srt"))
                                                            });
                                                            if let Some(path) = dest {
                                                                match std::fs::write(&path, &srt) {
                                                                    Ok(()) => {
                                                                        this.last_srt_path = Some(path.clone());
                                                                        this.notice = Some(format!(
                                                                            "Saved broadcast-formatted SRT to {}",
                                                                            path.display()
                                                                        ));
                                                                    }
                                                                    Err(e) => {
                                                                        this.notice = Some(format!(
                                                                            "Failed to save SRT: {e}"
                                                                        ));
                                                                    }
                                                                }
                                                                cx.notify();
                                                            }
                                                        })),
                                                )
                                                .child(
                                                    Button::new("tr-copy-vtt")
                                                        .outline()
                                                        .xsmall()
                                                        .label("Copy WebVTT")
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            let vtt = format_vtt(&this.segments);
                                                            cx.write_to_clipboard(
                                                                ClipboardItem::new_string(vtt),
                                                            );
                                                            this.notice = Some(
                                                                "Copied WebVTT to clipboard.".into(),
                                                            );
                                                            cx.notify();
                                                        })),
                                                )
                                                .when(can_attach, |el| {
                                                    let id = selected_id.unwrap();
                                                    let srt =
                                                        self.last_srt_path.clone().unwrap();
                                                    let count = self.track_results.len().max(1);
                                                    let attach_lbl = if count > 1 {
                                                        format!("Attach All {count} Tracks to Clip")
                                                    } else {
                                                        "Attach Subtitles to Clip".to_string()
                                                    };
                                                    el.child(
                                                        Button::new("tr-attach-sub")
                                                            .primary()
                                                            .xsmall()
                                                            .label(attach_lbl)
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    this.sync_active_result_segments();
                                                                    let tracks: Vec<TranscribedSubtitleAttachment> =
                                                                        if !this.track_results.is_empty() {
                                                                            this.track_results
                                                                                .iter()
                                                                                .map(|tr| {
                                                                                    let _ = std::fs::write(
                                                                                        &tr.srt_path,
                                                                                        amc_core::format_srt(&tr.segments),
                                                                                    );
                                                                                    TranscribedSubtitleAttachment {
                                                                                        srt_path: tr.srt_path.clone(),
                                                                                        language: tr.iso_language.clone(),
                                                                                        title: tr.title.clone(),
                                                                                    }
                                                                                })
                                                                                .collect()
                                                                        } else {
                                                                            let iso = whisper_to_iso639_2(&this.config.language).to_string();
                                                                            let title = (iso != "und")
                                                                                .then(|| language_display_name(&iso).to_string());
                                                                            vec![TranscribedSubtitleAttachment {
                                                                                srt_path: srt.clone(),
                                                                                language: iso,
                                                                                title,
                                                                            }]
                                                                        };
                                                                    let n = tracks.len();
                                                                    cx.emit(
                                                                        TranscriptionEvent::AttachSubtitles {
                                                                            item_id: id,
                                                                            tracks,
                                                                        },
                                                                    );
                                                                    this.notice = Some(if n > 1 {
                                                                        format!("Attached {n} language-tagged subtitle tracks to clip's Subtitle Routing.")
                                                                    } else {
                                                                        "Attached SRT subtitle track with language metadata to clip.".into()
                                                                    });
                                                                    cx.notify();
                                                                },
                                                            )),
                                                    )
                                                }),
                                        ),
                                )
                                .child({
                                    let visible_limit = if self.show_all_segments {
                                        self.segments.len()
                                    } else {
                                        60
                                    };
                                    let remaining = self.segments.len().saturating_sub(visible_limit);
                                    let seek_item_id = self.selected_item_id;
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap_1()
                                        .children(self.segments.iter().take(visible_limit).enumerate().map(
                                            |(seg_idx, seg)| {
                                                let seek_secs = seg.start_secs;
                                                div()
                                                    .id(SharedString::from(format!("tr-cue-{seg_idx}")))
                                                    .px_3()
                                                    .py(px(5.0))
                                                    .rounded(px(6.0))
                                                    .bg(design::surface::SUBSURFACE)
                                                    .hover(|s| s.bg(design::surface::CAPSULE))
                                                    .cursor_pointer()
                                                    .on_click(cx.listener(move |_, _, _, cx| {
                                                        if let Some(id) = seek_item_id {
                                                            cx.emit(TranscriptionEvent::SeekPreview {
                                                                item_id: id,
                                                                time_secs: seek_secs,
                                                            });
                                                        }
                                                    }))
                                                    .flex()
                                                    .items_start()
                                                    .gap_3()
                                                    .child(
                                                        div()
                                                            .w(px(120.0))
                                                            .flex_shrink_0()
                                                            .text_xs()
                                                            .text_color(rgb(0x93c5fd))
                                                            .child(format!(
                                                                "{} → {}",
                                                                format_duration(seg.start_secs),
                                                                format_duration(seg.end_secs)
                                                            )),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex_1()
                                                            .flex()
                                                            .flex_col()
                                                            .gap(px(4.0))
                                                            .child(if self.editing_cue_idx == Some(seg_idx) {
                                                                div()
                                                                    .flex()
                                                                    .items_center()
                                                                    .gap_1p5()
                                                                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                                                    .child(div().flex_1().child(Input::new(&self.cue_edit_input).xsmall()))
                                                                    .child(
                                                                        Button::new(SharedString::from(format!("tr-cue-save-{seg_idx}")))
                                                                            .primary()
                                                                            .xsmall()
                                                                            .label("Save")
                                                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                                                let val = this.cue_edit_input.read(cx).value().trim().to_string();
                                                                                if !val.is_empty() && seg_idx < this.segments.len() {
                                                                                    this.segments[seg_idx].text = val;
                                                                                    this.sync_active_result_segments();
                                                                                }
                                                                                this.editing_cue_idx = None;
                                                                                cx.notify();
                                                                            })),
                                                                    )
                                                                    .child(
                                                                        Button::new(SharedString::from(format!("tr-cue-cancel-{seg_idx}")))
                                                                            .ghost()
                                                                            .xsmall()
                                                                            .label("Cancel")
                                                                            .on_click(cx.listener(|this, _, _, cx| {
                                                                                this.editing_cue_idx = None;
                                                                                cx.notify();
                                                                            })),
                                                                    )
                                                                    .into_any_element()
                                                            } else {
                                                                let cur_text = seg.text.clone();
                                                                div()
                                                                    .flex()
                                                                    .items_center()
                                                                    .justify_between()
                                                                    .gap_2()
                                                                    .child(
                                                                        div()
                                                                            .flex_1()
                                                                            .text_xs()
                                                                            .text_color(theme_fg)
                                                                            .child(seg.text.clone()),
                                                                    )
                                                                    .child(
                                                                        Button::new(SharedString::from(format!("tr-cue-edit-{seg_idx}")))
                                                                            .ghost()
                                                                            .xsmall()
                                                                            .label("Edit")
                                                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                                                cx.stop_propagation();
                                                                                this.editing_cue_idx = Some(seg_idx);
                                                                                let txt = cur_text.clone();
                                                                                this.cue_edit_input.update(cx, |inp, cx| {
                                                                                    inp.set_value(txt, window, cx);
                                                                                    inp.focus(window, cx);
                                                                                });
                                                                                cx.notify();
                                                                            })),
                                                                    )
                                                                    .into_any_element()
                                                            })
                                                            .when(!seg.words.is_empty(), |el| {
                                                                el.child(
                                                                    div()
                                                                        .flex()
                                                                        .flex_wrap()
                                                                        .gap(px(4.0))
                                                                        .children(seg.words.iter().map(|w| {
                                                                            div()
                                                                                .px(px(5.0))
                                                                                .py(px(1.0))
                                                                                .rounded(px(4.0))
                                                                                .bg(rgba(0x3b82f624))
                                                                                .text_xs()
                                                                                .text_color(rgb(0x93c5fd))
                                                                                .child(format!(
                                                                                    "{} ({:.2}s)",
                                                                                    w.word, w.start_secs
                                                                                ))
                                                                        })),
                                                                )
                                                            }),
                                                    )
                                            },
                                        ))
                                        .when(self.segments.len() > 60, |el| {
                                            el.child(
                                                div().pt_1().child(
                                                    Button::new("tr-toggle-show-all-cues")
                                                        .outline()
                                                        .xsmall()
                                                        .label(if self.show_all_segments {
                                                            "Show First 60 Cues".to_string()
                                                        } else {
                                                            format!("Show All {} Cues (+{remaining} more)", self.segments.len())
                                                        })
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.show_all_segments = !this.show_all_segments;
                                                            cx.notify();
                                                        })),
                                                ),
                                            )
                                        })
                                }),
                        )
                    }),
            )
    }
}
