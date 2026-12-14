//! Native pure-Rust Wav2Vec2-CTC forced alignment engine built on HuggingFace `candle`.
//!
//! Loads standard HuggingFace Wav2Vec2ForCTC / MMS forced-aligner directories containing:
//! - `config.json`
//! - `vocab.json`
//! - `model.safetensors` (or sharded `model-00001-of-*.safetensors`)
//!
//! Supports both post-LayerNorm / GroupNorm models (`wav2vec2-base-960h`) and
//! pre-LayerNorm / LayerNorm models (`wav2vec2-large-xlsr-53`, `mms-300m-1130-forced-aligner`,
//! `nb-wav2vec2-300m-bokmaal`) with zero external C++ runtime dependencies.

use crate::converter::CancelFlag;
use amc_core::{AlignedWord, TranscriptSegment, Wav2Vec2Vocab, ctc_forced_align_words};
use candle_core::{D, DType, Device, Module, Tensor};
use candle_nn::{Conv1d, Conv1dConfig, GroupNorm, LayerNorm, Linear, VarBuilder, conv1d, conv1d_no_bias, group_norm, layer_norm, linear, ops};
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use thiserror::Error;

const SAMPLE_RATE: usize = 16_000;
/// Maximum audio window passed in one forward pass (30 s @ 16 kHz) to keep RAM bounded.
const MAX_CHUNK_SECS: f64 = 30.0;

#[derive(Debug, Error)]
pub enum Wav2Vec2Error {
    #[error("Wav2Vec2 model directory not found or incomplete (expected config.json, vocab.json, and *.safetensors)")]
    MissingModelDir,
    #[error("Failed to read model config or vocab: {0}")]
    Config(String),
    #[error("Failed to extract 16 kHz audio via FFmpeg: {0}")]
    AudioExtract(String),
    #[error("Alignment cancelled")]
    Cancelled,
    #[error("Candle inference error: {0}")]
    Candle(#[from] candle_core::Error),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

/// Subset of HuggingFace `Wav2Vec2Config` needed for inference.
#[derive(Debug, Clone, Deserialize)]
pub struct Wav2Vec2ModelConfig {
    #[serde(default = "default_vocab_size")]
    pub vocab_size: usize,
    #[serde(default = "default_hidden_size")]
    pub hidden_size: usize,
    #[serde(default = "default_num_hidden_layers")]
    pub num_hidden_layers: usize,
    #[serde(default = "default_num_attention_heads")]
    pub num_attention_heads: usize,
    #[serde(default = "default_intermediate_size")]
    pub intermediate_size: usize,
    #[serde(default = "default_layer_norm_eps")]
    pub layer_norm_eps: f64,
    #[serde(default = "default_feat_extract_norm")]
    pub feat_extract_norm: String,
    #[serde(default = "default_conv_dim")]
    pub conv_dim: Vec<usize>,
    #[serde(default = "default_conv_stride")]
    pub conv_stride: Vec<usize>,
    #[serde(default = "default_conv_kernel")]
    pub conv_kernel: Vec<usize>,
    #[serde(default)]
    pub conv_bias: bool,
    #[serde(default = "default_num_conv_pos_embeddings")]
    pub num_conv_pos_embeddings: usize,
    #[serde(default = "default_num_conv_pos_embedding_groups")]
    pub num_conv_pos_embedding_groups: usize,
    #[serde(default)]
    pub do_stable_layer_norm: bool,
    #[serde(default)]
    pub pad_token_id: Option<usize>,
}

fn default_vocab_size() -> usize {
    32
}
fn default_hidden_size() -> usize {
    768
}
fn default_num_hidden_layers() -> usize {
    12
}
fn default_num_attention_heads() -> usize {
    12
}
fn default_intermediate_size() -> usize {
    3072
}
fn default_layer_norm_eps() -> f64 {
    1e-5
}
fn default_feat_extract_norm() -> String {
    "group".to_string()
}
fn default_conv_dim() -> Vec<usize> {
    vec![512; 7]
}
fn default_conv_stride() -> Vec<usize> {
    vec![5, 2, 2, 2, 2, 2, 2]
}
fn default_conv_kernel() -> Vec<usize> {
    vec![10, 3, 3, 3, 3, 2, 2]
}
fn default_num_conv_pos_embeddings() -> usize {
    128
}
fn default_num_conv_pos_embedding_groups() -> usize {
    16
}

impl Wav2Vec2ModelConfig {
    pub fn total_conv_stride(&self) -> usize {
        self.conv_stride.iter().copied().product::<usize>().max(1)
    }

    pub fn frame_duration_secs(&self) -> f64 {
        self.total_conv_stride() as f64 / SAMPLE_RATE as f64
    }
}

enum ConvNorm {
    None,
    Group(GroupNorm),
    Layer(LayerNorm),
}

struct FeatureConvLayer {
    conv: Conv1d,
    norm: ConvNorm,
}

impl FeatureConvLayer {
    #[allow(clippy::too_many_arguments)]
    fn load(
        vb: VarBuilder,
        in_ch: usize,
        out_ch: usize,
        kernel: usize,
        stride: usize,
        bias: bool,
        norm_kind: &str,
        layer_idx: usize,
        eps: f64,
    ) -> candle_core::Result<Self> {
        let cfg = Conv1dConfig {
            stride,
            ..Default::default()
        };
        let conv = if bias {
            conv1d(in_ch, out_ch, kernel, cfg, vb.pp("conv"))?
        } else {
            conv1d_no_bias(in_ch, out_ch, kernel, cfg, vb.pp("conv"))?
        };
        let norm = if norm_kind == "layer" {
            ConvNorm::Layer(layer_norm(out_ch, eps, vb.pp("layer_norm"))?)
        } else if norm_kind == "group" && layer_idx == 0 {
            ConvNorm::Group(group_norm(out_ch, out_ch, eps, vb.pp("layer_norm"))?)
        } else {
            ConvNorm::None
        };
        Ok(Self { conv, norm })
    }

    fn forward(&self, xs: &Tensor) -> candle_core::Result<Tensor> {
        let mut x = self.conv.forward(xs)?;
        x = match &self.norm {
            ConvNorm::None => x,
            ConvNorm::Group(gn) => gn.forward(&x)?,
            ConvNorm::Layer(ln) => {
                let t = x.transpose(1, 2)?;
                ln.forward(&t)?.transpose(1, 2)?
            }
        };
        x.gelu_erf()
    }
}

struct FeatureProjection {
    layer_norm: LayerNorm,
    projection: Linear,
}

impl FeatureProjection {
    fn load(vb: VarBuilder, in_dim: usize, hidden: usize, eps: f64) -> candle_core::Result<Self> {
        Ok(Self {
            layer_norm: layer_norm(in_dim, eps, vb.pp("layer_norm"))?,
            projection: linear(in_dim, hidden, vb.pp("projection"))?,
        })
    }

    fn forward(&self, xs: &Tensor) -> candle_core::Result<Tensor> {
        let normed = self.layer_norm.forward(xs)?;
        self.projection.forward(&normed)
    }
}

struct PositionalConvEmbedding {
    conv: Conv1d,
    remove_last: bool,
}

impl PositionalConvEmbedding {
    fn load(
        vb: VarBuilder,
        hidden: usize,
        kernel: usize,
        groups: usize,
    ) -> candle_core::Result<Self> {
        let conv_vb = vb.pp("conv");
        let in_per_group = hidden / groups.max(1);
        let bias = conv_vb.get(hidden, "bias")?;

        // Reconstruct PyTorch weight-normalized conv weights across both PyTorch 1.x and 2.x naming
        let weight = if let (Ok(g), Ok(v)) = (
            conv_vb.get((1, 1, kernel), "parametrizations.weight.original0"),
            conv_vb.get(
                (hidden, in_per_group, kernel),
                "parametrizations.weight.original1",
            ),
        ) {
            reconstruct_weight_norm(&g, &v)?
        } else if let (Ok(g), Ok(v)) = (
            conv_vb.get((1, 1, kernel), "weight_g"),
            conv_vb.get((hidden, in_per_group, kernel), "weight_v"),
        ) {
            reconstruct_weight_norm(&g, &v)?
        } else {
            conv_vb.get((hidden, in_per_group, kernel), "weight")?
        };

        let cfg = Conv1dConfig {
            padding: kernel / 2,
            groups: groups.max(1),
            ..Default::default()
        };
        Ok(Self {
            conv: Conv1d::new(weight, Some(bias), cfg),
            remove_last: kernel.is_multiple_of(2),
        })
    }

    fn forward(&self, hidden_states: &Tensor) -> candle_core::Result<Tensor> {
        let mut x = hidden_states.transpose(1, 2)?;
        x = self.conv.forward(&x)?;
        if self.remove_last {
            let t = x.dim(2)?;
            if t > 1 {
                x = x.narrow(2, 0, t - 1)?;
            }
        }
        x = x.gelu_erf()?;
        x.transpose(1, 2)
    }
}

fn reconstruct_weight_norm(g: &Tensor, v: &Tensor) -> candle_core::Result<Tensor> {
    // Normalize `v` over dims (0, 1) keeping kernel dim (2) to match `g` shape [1, 1, K]
    let norm = (v.sqr()?.sum_keepdim(0)?.sum_keepdim(1)? + 1e-12)?.sqrt()?;
    let scale = g.broadcast_div(&norm)?;
    v.broadcast_mul(&scale)
}

struct MultiHeadAttention {
    q_proj: Linear,
    k_proj: Linear,
    v_proj: Linear,
    out_proj: Linear,
    num_heads: usize,
    head_dim: usize,
}

impl MultiHeadAttention {
    fn load(vb: VarBuilder, hidden: usize, num_heads: usize) -> candle_core::Result<Self> {
        let head_dim = hidden / num_heads.max(1);
        Ok(Self {
            q_proj: linear(hidden, hidden, vb.pp("q_proj"))?,
            k_proj: linear(hidden, hidden, vb.pp("k_proj"))?,
            v_proj: linear(hidden, hidden, vb.pp("v_proj"))?,
            out_proj: linear(hidden, hidden, vb.pp("out_proj"))?,
            num_heads: num_heads.max(1),
            head_dim,
        })
    }

    fn forward(&self, xs: &Tensor) -> candle_core::Result<Tensor> {
        let (b, t, c) = xs.dims3()?;
        let scale = 1.0 / (self.head_dim as f64).sqrt();

        let q = self
            .q_proj
            .forward(xs)?
            .reshape((b, t, self.num_heads, self.head_dim))?
            .transpose(1, 2)?
            .contiguous()?;
        let k = self
            .k_proj
            .forward(xs)?
            .reshape((b, t, self.num_heads, self.head_dim))?
            .transpose(1, 2)?
            .contiguous()?;
        let v = self
            .v_proj
            .forward(xs)?
            .reshape((b, t, self.num_heads, self.head_dim))?
            .transpose(1, 2)?
            .contiguous()?;

        let scores = (q.matmul(&k.transpose(2, 3)?.contiguous()?)? * scale)?;
        let probs = ops::softmax(&scores, D::Minus1)?;
        let ctx = probs
            .matmul(&v)?
            .transpose(1, 2)?
            .contiguous()?
            .reshape((b, t, c))?;
        self.out_proj.forward(&ctx)
    }
}

struct EncoderLayer {
    attention: MultiHeadAttention,
    layer_norm: LayerNorm,
    intermediate_dense: Linear,
    output_dense: Linear,
    final_layer_norm: LayerNorm,
    pre_ln: bool,
}

impl EncoderLayer {
    fn load(
        vb: VarBuilder,
        hidden: usize,
        num_heads: usize,
        intermediate: usize,
        eps: f64,
        pre_ln: bool,
    ) -> candle_core::Result<Self> {
        Ok(Self {
            attention: MultiHeadAttention::load(vb.pp("attention"), hidden, num_heads)?,
            layer_norm: layer_norm(hidden, eps, vb.pp("layer_norm"))?,
            intermediate_dense: linear(
                hidden,
                intermediate,
                vb.pp("feed_forward").pp("intermediate_dense"),
            )?,
            output_dense: linear(
                intermediate,
                hidden,
                vb.pp("feed_forward").pp("output_dense"),
            )?,
            final_layer_norm: layer_norm(hidden, eps, vb.pp("final_layer_norm"))?,
            pre_ln,
        })
    }

    fn forward(&self, xs: &Tensor) -> candle_core::Result<Tensor> {
        if self.pre_ln {
            let attn_in = self.layer_norm.forward(xs)?;
            let hidden = (xs + self.attention.forward(&attn_in)?)?;
            let ffn_in = self.final_layer_norm.forward(&hidden)?;
            let ffn_out = self
                .output_dense
                .forward(&self.intermediate_dense.forward(&ffn_in)?.gelu_erf()?)?;
            &hidden + ffn_out
        } else {
            let hidden = self.layer_norm.forward(&(xs + self.attention.forward(xs)?)?)?;
            let ffn_out = self
                .output_dense
                .forward(&self.intermediate_dense.forward(&hidden)?.gelu_erf()?)?;
            self.final_layer_norm.forward(&(hidden + ffn_out)?)
        }
    }
}

/// Pure-Rust `Wav2Vec2ForCTC` acoustic model running on `candle`.
pub struct Wav2Vec2ForCtc {
    pub config: Wav2Vec2ModelConfig,
    pub vocab: Wav2Vec2Vocab,
    conv_layers: Vec<FeatureConvLayer>,
    feature_projection: FeatureProjection,
    pos_conv_embed: PositionalConvEmbedding,
    encoder_layer_norm: LayerNorm,
    layers: Vec<EncoderLayer>,
    lm_head: Linear,
    device: Device,
}

impl Wav2Vec2ForCtc {
    pub fn load_from_dir(model_dir: &Path) -> Result<Self, Wav2Vec2Error> {
        let cfg_path = model_dir.join("config.json");
        let vocab_path = model_dir.join("vocab.json");
        if !cfg_path.is_file() || !vocab_path.is_file() {
            return Err(Wav2Vec2Error::MissingModelDir);
        }

        let safetensors_files = collect_safetensors(model_dir)?;
        if safetensors_files.is_empty() {
            return Err(Wav2Vec2Error::MissingModelDir);
        }

        let cfg_raw = std::fs::read_to_string(&cfg_path)
            .map_err(|e| Wav2Vec2Error::Config(format!("config.json: {e}")))?;
        let config: Wav2Vec2ModelConfig = serde_json::from_str(&cfg_raw)
            .map_err(|e| Wav2Vec2Error::Config(format!("config.json parse: {e}")))?;
        let vocab = Wav2Vec2Vocab::from_file(&vocab_path, config.pad_token_id)
            .map_err(Wav2Vec2Error::Config)?;

        let device = Device::Cpu;
        // SAFETY: safetensors files remain immutable on disk during model lifetime.
        let vb = unsafe {
            VarBuilder::from_mmaped_safetensors(&safetensors_files, DType::F32, &device)?
        };

        Self::from_varbuilder(config, vocab, vb, device)
    }

    pub fn from_varbuilder(
        config: Wav2Vec2ModelConfig,
        vocab: Wav2Vec2Vocab,
        vb: VarBuilder,
        device: Device,
    ) -> Result<Self, Wav2Vec2Error> {
        if config.hidden_size == 0
            || config.num_attention_heads == 0
            || !config.hidden_size.is_multiple_of(config.num_attention_heads)
            || config.num_conv_pos_embedding_groups == 0
            || !config
                .hidden_size
                .is_multiple_of(config.num_conv_pos_embedding_groups)
            || config.conv_dim.is_empty()
            || config.conv_stride.contains(&0)
            || config.conv_kernel.contains(&0)
            || config.vocab_size == 0
        {
            return Err(Wav2Vec2Error::Config(
                "Invalid wav2vec2 config.json dimensions or zero stride/kernel".to_string(),
            ));
        }

        let w2v = vb.pp("wav2vec2");
        let fe = w2v.pp("feature_extractor").pp("conv_layers");

        let mut conv_layers = Vec::with_capacity(config.conv_dim.len());
        let mut in_ch = 1usize;
        for i in 0..config.conv_dim.len() {
            let out_ch = config.conv_dim[i];
            let kernel = *config.conv_kernel.get(i).unwrap_or(&2);
            let stride = *config.conv_stride.get(i).unwrap_or(&2);
            conv_layers.push(FeatureConvLayer::load(
                fe.pp(i),
                in_ch,
                out_ch,
                kernel,
                stride,
                config.conv_bias,
                &config.feat_extract_norm,
                i,
                config.layer_norm_eps,
            )?);
            in_ch = out_ch;
        }

        let last_conv_dim = *config.conv_dim.last().unwrap_or(&512);
        let feature_projection = FeatureProjection::load(
            w2v.pp("feature_projection"),
            last_conv_dim,
            config.hidden_size,
            config.layer_norm_eps,
        )?;

        let enc = w2v.pp("encoder");
        let pos_conv_embed = PositionalConvEmbedding::load(
            enc.pp("pos_conv_embed"),
            config.hidden_size,
            config.num_conv_pos_embeddings,
            config.num_conv_pos_embedding_groups,
        )?;
        let encoder_layer_norm =
            layer_norm(config.hidden_size, config.layer_norm_eps, enc.pp("layer_norm"))?;

        let mut layers = Vec::with_capacity(config.num_hidden_layers);
        for i in 0..config.num_hidden_layers {
            layers.push(EncoderLayer::load(
                enc.pp("layers").pp(i),
                config.hidden_size,
                config.num_attention_heads,
                config.intermediate_size,
                config.layer_norm_eps,
                config.do_stable_layer_norm,
            )?);
        }

        let lm_head = linear(config.hidden_size, config.vocab_size, vb.pp("lm_head"))?;

        Ok(Self {
            config,
            vocab,
            conv_layers,
            feature_projection,
            pos_conv_embed,
            encoder_layer_norm,
            layers,
            lm_head,
            device,
        })
    }

    /// Runs a forward pass on 16 kHz mono f32 samples and returns flattened
    /// `(log_probs, num_frames, vocab_size)` for CTC forced alignment.
    pub fn forward_log_probs(&self, samples: &[f32]) -> Result<(Vec<f32>, usize, usize), Wav2Vec2Error> {
        if samples.len() < self.config.total_conv_stride().max(400) {
            return Ok((Vec::new(), 0, self.config.vocab_size));
        }

        // Zero-mean, unit-variance normalization (matches HuggingFace Wav2Vec2FeatureExtractor)
        let n = samples.len() as f64;
        let mean = samples.iter().map(|&s| s as f64).sum::<f64>() / n;
        let var = samples
            .iter()
            .map(|&s| {
                let d = s as f64 - mean;
                d * d
            })
            .sum::<f64>()
            / n;
        let inv_std = 1.0 / (var + 1e-7).sqrt();
        let normalized: Vec<f32> = samples
            .iter()
            .map(|&s| ((s as f64 - mean) * inv_std) as f32)
            .collect();

        let mut x = Tensor::from_vec(normalized, (1, 1, samples.len()), &self.device)?;
        for conv in &self.conv_layers {
            x = conv.forward(&x)?;
        }
        // [1, C, T] -> [1, T, C]
        let mut hidden = self.feature_projection.forward(&x.transpose(1, 2)?)?;
        let pos = self.pos_conv_embed.forward(&hidden)?;
        hidden = (hidden + pos)?;

        if !self.config.do_stable_layer_norm {
            hidden = self.encoder_layer_norm.forward(&hidden)?;
        }
        for layer in &self.layers {
            hidden = layer.forward(&hidden)?;
        }
        if self.config.do_stable_layer_norm {
            hidden = self.encoder_layer_norm.forward(&hidden)?;
        }

        let logits = self.lm_head.forward(&hidden)?;
        let log_probs = ops::log_softmax(&logits, D::Minus1)?;
        let (_, num_frames, vocab_size) = log_probs.dims3()?;
        let flat = log_probs.squeeze(0)?.flatten_all()?.to_vec1::<f32>()?;
        Ok((flat, num_frames, vocab_size))
    }
}

fn collect_safetensors(model_dir: &Path) -> Result<Vec<PathBuf>, Wav2Vec2Error> {
    let single = model_dir.join("model.safetensors");
    if single.is_file() {
        return Ok(vec![single]);
    }
    let mut shards: Vec<PathBuf> = std::fs::read_dir(model_dir)?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("safetensors"))
        })
        .collect();
    shards.sort();
    Ok(shards)
}

/// Returns `true` when `dir` contains a valid HuggingFace wav2vec2 safetensors checkpoint.
pub fn is_valid_wav2vec2_model_dir(dir: &Path) -> bool {
    dir.is_dir()
        && dir.join("config.json").is_file()
        && dir.join("vocab.json").is_file()
        && collect_safetensors(dir).is_ok_and(|v| !v.is_empty())
}

/// Searches explicit override, `AMC_WAV2VEC2_MODEL_DIR`, bundled `models/wav2vec2`, and standard user cache dirs.
pub fn find_local_wav2vec2_model(explicit_dir: Option<&Path>) -> Option<PathBuf> {
    if let Some(dir) = explicit_dir
        && is_valid_wav2vec2_model_dir(dir)
    {
        return Some(dir.to_path_buf());
    }
    if let Ok(env_dir) = std::env::var("AMC_WAV2VEC2_MODEL_DIR") {
        let p = PathBuf::from(env_dir);
        if is_valid_wav2vec2_model_dir(&p) {
            return Some(p);
        }
    }
    if let Some(exe) = crate::binaries::current_exe_resolved()
        && let Some(dir) = exe.parent()
    {
        for candidate in [
            dir.join("models").join("wav2vec2"),
            dir.join("..").join("models").join("wav2vec2"),
            dir.join("..")
                .join("share")
                .join("aagedal-media-converter")
                .join("models")
                .join("wav2vec2"),
            dir.join("..").join("Resources").join("models").join("wav2vec2"),
        ] {
            if is_valid_wav2vec2_model_dir(&candidate) {
                return Some(candidate);
            }
        }
    }
    if let Some(home) = directories::UserDirs::new().map(|u| u.home_dir().to_path_buf()) {
        for candidate in [
            home.join("Library/Application Support/AagedalMediaConverter/wav2vec2"),
            home.join("Library/Application Support/Aagedal Media Converter/wav2vec2"),
            home.join(".local/share/aagedal-media-converter/wav2vec2"),
            home.join(".local/share/wav2vec2"),
            home.join(".cache/wav2vec2"),
            home.join("Models/wav2vec2"),
        ] {
            if is_valid_wav2vec2_model_dir(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

/// Extracts raw 16 kHz mono f32le PCM samples from any media file via FFmpeg, streaming stdout
/// directly into `Vec<f32>` with cooperative cancellation (halving peak RAM vs `.output()`).
pub fn extract_f32_mono_16k(
    ffmpeg_path: &Path,
    input: &Path,
    cancel: CancelFlag,
) -> Result<Vec<f32>, Wav2Vec2Error> {
    extract_f32_mono_16k_track(ffmpeg_path, input, None, cancel)
}

/// Extracts raw 16 kHz mono f32le PCM samples from an optional audio track (`0:a:<idx>`).
pub fn extract_f32_mono_16k_track(
    ffmpeg_path: &Path,
    input: &Path,
    audio_stream_index: Option<usize>,
    cancel: CancelFlag,
) -> Result<Vec<f32>, Wav2Vec2Error> {
    use std::io::Read as _;
    if cancel.load(Ordering::Relaxed) {
        return Err(Wav2Vec2Error::Cancelled);
    }
    let mut cmd = Command::new(ffmpeg_path);
    cmd.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-nostdin",
        "-i",
    ])
    .arg(input);
    if let Some(idx) = audio_stream_index {
        cmd.args(["-map", &format!("0:a:{idx}")]);
    }
    let mut child = cmd
        .args(["-vn", "-ac", "1", "-ar", "16000", "-f", "f32le", "pipe:1"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;

    let stderr = child.stderr.take();
    let stderr_handle = std::thread::spawn(move || {
        let mut buf = String::new();
        if let Some(mut err) = stderr {
            let _ = err.read_to_string(&mut buf);
        }
        buf
    });

    let (finished, watchdog) =
        crate::converter::spawn_cancel_watchdog(child.id(), std::sync::Arc::clone(&cancel));

    let mut samples = Vec::new();
    let mut read_err: Option<std::io::Error> = None;
    if let Some(mut stdout) = child.stdout.take() {
        let mut buf = vec![0u8; 64 * 1024];
        let mut carry = [0u8; 4];
        let mut carry_len = 0usize;
        loop {
            if cancel.load(Ordering::Relaxed) {
                let _ = child.kill();
                break;
            }
            let n = match stdout.read(&mut buf) {
                Ok(n) => n,
                Err(e) => {
                    read_err = Some(e);
                    let _ = child.kill();
                    break;
                }
            };
            if n == 0 {
                break;
            }
            let mut slice = &buf[..n];
            if carry_len > 0 {
                let need = 4 - carry_len;
                let take = need.min(slice.len());
                carry[carry_len..carry_len + take].copy_from_slice(&slice[..take]);
                carry_len += take;
                slice = &slice[take..];
                if carry_len == 4 {
                    samples.push(f32::from_le_bytes(carry));
                    carry_len = 0;
                }
            }
            let (chunks, rem) = slice.as_chunks::<4>();
            samples.reserve(chunks.len());
            for chunk in chunks {
                samples.push(f32::from_le_bytes(*chunk));
            }
            if !rem.is_empty() {
                carry[..rem.len()].copy_from_slice(rem);
                carry_len = rem.len();
            }
        }
    }

    finished.store(true, Ordering::Release);
    let _ = watchdog.join();
    if cancel.load(Ordering::Relaxed) {
        let _ = child.kill();
    }
    let status = child.wait()?;
    let stderr_text = stderr_handle.join().unwrap_or_default();
    if let Some(e) = read_err
        && !cancel.load(Ordering::Relaxed)
    {
        return Err(e.into());
    }

    if cancel.load(Ordering::Relaxed) {
        return Err(Wav2Vec2Error::Cancelled);
    }
    if !status.success() {
        return Err(Wav2Vec2Error::AudioExtract(stderr_text.trim().to_string()));
    }

    Ok(samples)
}

/// Performs wav2vec2 CTC forced alignment over existing transcript segments, updating each
/// segment's start/end boundaries and attaching millisecond-accurate word timestamps.
pub fn align_segments_with_wav2vec2<F>(
    ffmpeg_path: &Path,
    model_dir: &Path,
    audio_input: &Path,
    segments: &mut [TranscriptSegment],
    cancel: CancelFlag,
    on_progress: F,
) -> Result<usize, Wav2Vec2Error>
where
    F: FnMut(f64, String),
{
    align_segments_with_wav2vec2_track(
        ffmpeg_path,
        model_dir,
        audio_input,
        None,
        segments,
        cancel,
        on_progress,
    )
}

/// Performs wav2vec2 CTC forced alignment against a specific audio stream (`0:a:<idx>`).
pub fn align_segments_with_wav2vec2_track<F>(
    ffmpeg_path: &Path,
    model_dir: &Path,
    audio_input: &Path,
    audio_stream_index: Option<usize>,
    segments: &mut [TranscriptSegment],
    cancel: CancelFlag,
    mut on_progress: F,
) -> Result<usize, Wav2Vec2Error>
where
    F: FnMut(f64, String),
{
    if segments.is_empty() {
        return Ok(0);
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(Wav2Vec2Error::Cancelled);
    }
    on_progress(0.05, "Loading wav2vec2 model (Candle)…".to_string());
    let model = Wav2Vec2ForCtc::load_from_dir(model_dir)?;

    on_progress(0.15, "Decoding 16 kHz mono audio for alignment…".to_string());
    let samples =
        extract_f32_mono_16k_track(ffmpeg_path, audio_input, audio_stream_index, cancel.clone())?;
    if samples.is_empty() {
        return Ok(0);
    }

    let total_secs = samples.len() as f64 / SAMPLE_RATE as f64;
    let frame_dur = model.config.frame_duration_secs();
    let total_segs = segments.len();
    let mut aligned_words_total = 0usize;

    for (idx, seg) in segments.iter_mut().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return Err(Wav2Vec2Error::Cancelled);
        }
        let words = model.vocab.tokenize_words(&seg.text);
        if words.is_empty() {
            continue;
        }

        if !seg.start_secs.is_finite() || !seg.end_secs.is_finite() {
            continue;
        }
        // Pad segment window by ±0.25s so speech slightly outside Whisper's segment boundaries still aligns
        let win_start = (seg.start_secs - 0.25).clamp(0.0, total_secs);
        let win_end = (seg.end_secs + 0.25)
            .min(win_start + MAX_CHUNK_SECS)
            .clamp(win_start, total_secs);
        let s0 = (win_start * SAMPLE_RATE as f64).floor() as usize;
        let s1 = ((win_end * SAMPLE_RATE as f64).ceil() as usize).min(samples.len());
        if s1 <= s0 {
            continue;
        }

        let (log_probs, num_frames, vocab_size) = model.forward_log_probs(&samples[s0..s1])?;
        let aligned: Vec<AlignedWord> = ctc_forced_align_words(
            &log_probs,
            num_frames,
            vocab_size,
            &words,
            model.vocab.blank_id,
            model.vocab.word_delimiter_id,
            frame_dur,
            win_start,
        );

        if let (Some(first), Some(last)) = (aligned.first(), aligned.last()) {
            seg.start_secs = first.start_secs;
            seg.end_secs = last.end_secs.max(first.start_secs + 0.02);
            aligned_words_total += aligned.len();
            seg.words = aligned;
        }

        let frac = 0.15 + 0.85 * ((idx + 1) as f64 / total_segs as f64);
        on_progress(
            frac,
            format!("Aligning words with wav2vec2 ({}/{total_segs})…", idx + 1),
        );
    }

    // Enforce monotonic non-overlapping SRT boundaries across adjacent segments after ±0.25s padding.
    for i in 1..segments.len() {
        let prev_end = segments[i - 1].end_secs;
        let curr_start = segments[i].start_secs;
        if prev_end > curr_start {
            let midpoint = (prev_end + curr_start) * 0.5;
            let clamped_prev_end = midpoint.max(segments[i - 1].start_secs + 0.01);
            segments[i - 1].end_secs = clamped_prev_end;
            for w in &mut segments[i - 1].words {
                w.end_secs = w.end_secs.min(clamped_prev_end);
                w.start_secs = w.start_secs.min(w.end_secs);
            }
            segments[i].start_secs = clamped_prev_end;
            if segments[i].end_secs < segments[i].start_secs + 0.02 {
                segments[i].end_secs = segments[i].start_secs + 0.02;
            }
            let curr_min = segments[i].start_secs;
            let curr_max = segments[i].end_secs;
            for w in &mut segments[i].words {
                w.start_secs = w.start_secs.clamp(curr_min, curr_max);
                w.end_secs = w.end_secs.clamp(w.start_secs, curr_max);
            }
        }
    }

    Ok(aligned_words_total)
}

#[cfg(test)]
mod tests {
    use super::*;
    use candle_nn::VarMap;

    fn run_tiny_model_variant(feat_extract_norm: &str, do_stable_layer_norm: bool) {
        let cfg = Wav2Vec2ModelConfig {
            vocab_size: 10,
            hidden_size: 16,
            num_hidden_layers: 1,
            num_attention_heads: 2,
            intermediate_size: 32,
            layer_norm_eps: 1e-5,
            feat_extract_norm: feat_extract_norm.to_string(),
            conv_dim: vec![8, 8],
            conv_stride: vec![5, 2],
            conv_kernel: vec![10, 3],
            conv_bias: true,
            num_conv_pos_embeddings: 8,
            num_conv_pos_embedding_groups: 2,
            do_stable_layer_norm,
            pad_token_id: Some(0),
        };
        let vocab = Wav2Vec2Vocab::from_json_str(
            r#"{"<pad>": 0, "|": 1, "H": 2, "I": 3, "T": 4, "E": 5, "S": 6}"#,
            Some(0),
        )
        .unwrap();

        let device = Device::Cpu;
        let varmap = VarMap::new();
        let vb = VarBuilder::from_varmap(&varmap, DType::F32, &device);
        let model = Wav2Vec2ForCtc::from_varbuilder(cfg, vocab, vb, device).unwrap();

        // 0.1s of synthetic 440Hz sine wave @ 16kHz -> 1600 samples -> ~158 frames at stride 10
        let audio: Vec<f32> = (0..1600)
            .map(|i| (2.0 * std::f32::consts::PI * 440.0 * (i as f32) / 16000.0).sin())
            .collect();

        let (log_probs, num_frames, vocab_size) = model.forward_log_probs(&audio).unwrap();
        assert_eq!(vocab_size, 10);
        assert!(num_frames >= 100);
        assert_eq!(log_probs.len(), num_frames * vocab_size);
        assert!(log_probs.iter().all(|v| v.is_finite() && *v <= 1e-4));

        let words = model.vocab.tokenize_words("HI TEST");
        let aligned = ctc_forced_align_words(
            &log_probs,
            num_frames,
            vocab_size,
            &words,
            model.vocab.blank_id,
            model.vocab.word_delimiter_id,
            model.config.frame_duration_secs(),
            0.0,
        );
        assert_eq!(aligned.len(), 2);
        assert_eq!(aligned[0].word, "HI");
        assert_eq!(aligned[1].word, "TEST");
        assert!(aligned[0].end_secs <= aligned[1].start_secs + 1e-6);
    }

    #[test]
    fn runs_candle_wav2vec2_post_ln_and_pre_ln_forward_and_ctc_alignment() {
        // Exercises both wav2vec2-base (group + post-LN) and XLS-R / MMS-300M (layer + pre-LN)
        run_tiny_model_variant("group", false);
        run_tiny_model_variant("layer", true);
    }
}
