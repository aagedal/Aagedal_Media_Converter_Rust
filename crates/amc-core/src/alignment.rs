use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

/// A single word with forced-aligned start/end timestamps (seconds) and CTC confidence score.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AlignedWord {
    pub word: String,
    pub start_secs: f64,
    pub end_secs: f64,
    pub score: f32,
}

/// Character vocabulary loaded from a HuggingFace `wav2vec2` / `mms` `vocab.json`.
#[derive(Debug, Clone)]
pub struct Wav2Vec2Vocab {
    pub token_to_id: HashMap<String, usize>,
    pub blank_id: usize,
    pub word_delimiter_id: Option<usize>,
    pub unk_id: Option<usize>,
    pub prefer_uppercase: bool,
}

impl Wav2Vec2Vocab {
    pub fn from_json_str(raw: &str, pad_token_id_hint: Option<usize>) -> Result<Self, String> {
        let token_to_id: HashMap<String, usize> =
            serde_json::from_str(raw).map_err(|e| format!("Invalid vocab.json: {e}"))?;
        if token_to_id.is_empty() {
            return Err("vocab.json is empty".to_string());
        }

        let blank_id = pad_token_id_hint
            .or_else(|| token_to_id.get("<pad>").copied())
            .or_else(|| token_to_id.get("[PAD]").copied())
            .or_else(|| token_to_id.get("<blk>").copied())
            .unwrap_or(0);

        let word_delimiter_id = token_to_id
            .get("|")
            .or_else(|| token_to_id.get(" "))
            .or_else(|| token_to_id.get("▁"))
            .copied();

        let unk_id = token_to_id
            .get("<unk>")
            .or_else(|| token_to_id.get("[UNK]"))
            .copied();

        let upper_hits = ["A", "E", "T", "S"]
            .iter()
            .filter(|k| token_to_id.contains_key(**k))
            .count();
        let lower_hits = ["a", "e", "t", "s"]
            .iter()
            .filter(|k| token_to_id.contains_key(**k))
            .count();
        let prefer_uppercase = upper_hits > lower_hits;

        Ok(Self {
            token_to_id,
            blank_id,
            word_delimiter_id,
            unk_id,
            prefer_uppercase,
        })
    }

    pub fn from_file(path: &Path, pad_token_id_hint: Option<usize>) -> Result<Self, String> {
        let raw = std::fs::read_to_string(path)
            .map_err(|e| format!("Failed to read {}: {e}", path.display()))?;
        Self::from_json_str(&raw, pad_token_id_hint)
    }

    fn lookup_char(&self, ch: char) -> Option<usize> {
        let exact = ch.to_string();
        if let Some(&id) = self.token_to_id.get(&exact) {
            return Some(id);
        }
        if self.prefer_uppercase {
            let up: String = ch.to_uppercase().collect();
            if let Some(&id) = self.token_to_id.get(&up) {
                return Some(id);
            }
            let lo: String = ch.to_lowercase().collect();
            if let Some(&id) = self.token_to_id.get(&lo) {
                return Some(id);
            }
        } else {
            let lo: String = ch.to_lowercase().collect();
            if let Some(&id) = self.token_to_id.get(&lo) {
                return Some(id);
            }
            let up: String = ch.to_uppercase().collect();
            if let Some(&id) = self.token_to_id.get(&up) {
                return Some(id);
            }
        }
        None
    }

    /// Splits a transcript string into `(display_word, token_ids)` pairs.
    pub fn tokenize_words(&self, text: &str) -> Vec<(String, Vec<usize>)> {
        let mut out = Vec::new();
        for raw_word in text.split_whitespace() {
            let mut ids = Vec::new();
            for ch in raw_word.chars() {
                if let Some(id) = self.lookup_char(ch) {
                    if id != self.blank_id {
                        ids.push(id);
                    }
                } else if ch.is_alphanumeric()
                    && let Some(unk) = self.unk_id
                {
                    ids.push(unk);
                }
            }
            if !ids.is_empty() {
                out.push((raw_word.to_string(), ids));
            }
        }
        out
    }
}

/// Runs log-space CTC Viterbi forced alignment over frame log-probabilities (`[num_frames, vocab_size]`)
/// and returns word-level timestamps and geometric-mean confidence scores.
#[allow(clippy::too_many_arguments)]
pub fn ctc_forced_align_words(
    log_probs: &[f32],
    num_frames: usize,
    vocab_size: usize,
    words: &[(String, Vec<usize>)],
    blank_id: usize,
    word_delimiter_id: Option<usize>,
    frame_duration_secs: f64,
    time_offset_secs: f64,
) -> Vec<AlignedWord> {
    let Some(expected_probs) = num_frames.checked_mul(vocab_size) else {
        return Vec::new();
    };
    if num_frames == 0 || vocab_size == 0 || words.is_empty() || log_probs.len() < expected_probs {
        return Vec::new();
    }

    // Flatten token IDs across words while tracking each word's slice in `tokens`
    let mut tokens: Vec<usize> = Vec::new();
    let mut word_ranges: Vec<(String, usize, usize)> = Vec::with_capacity(words.len());

    for (idx, (word_str, char_ids)) in words.iter().enumerate() {
        if idx > 0
            && let Some(delim) = word_delimiter_id
            && delim < vocab_size
            && delim != blank_id
        {
            tokens.push(delim);
        }
        let start = tokens.len();
        for &id in char_ids {
            if id < vocab_size && id != blank_id {
                tokens.push(id);
            }
        }
        let end = tokens.len();
        if end > start {
            word_ranges.push((word_str.clone(), start, end));
        }
    }

    if tokens.is_empty() || word_ranges.is_empty() {
        return Vec::new();
    }

    // Minimum number of frames required to emit `tokens` (repeated consecutive tokens need a blank between them)
    let min_frames = 1
        + tokens
            .windows(2)
            .map(|w| if w[0] == w[1] { 2 } else { 1 })
            .sum::<usize>();
    if num_frames < min_frames {
        // Fallback: distribute words evenly across the window when the clip is too short for CTC trellis
        let total_dur = (num_frames as f64) * frame_duration_secs;
        let total_chars: usize = word_ranges.iter().map(|(_, s, e)| e - s).sum::<usize>().max(1);
        let mut cursor = time_offset_secs;
        return word_ranges
            .into_iter()
            .map(|(w, s, e)| {
                let frac = (e - s) as f64 / total_chars as f64;
                let w_start = cursor;
                let w_end = cursor + total_dur * frac;
                cursor = w_end;
                AlignedWord {
                    word: w,
                    start_secs: w_start,
                    end_secs: w_end,
                    score: 0.0,
                }
            })
            .collect();
    }

    let num_tokens = tokens.len();
    let Some(num_states) = num_tokens.checked_mul(2).and_then(|v| v.checked_add(1)) else {
        return Vec::new();
    };
    let Some(backptr_len) = num_frames.checked_mul(num_states) else {
        return Vec::new();
    };
    let safe_blank_id = blank_id.min(vocab_size - 1);
    let state_token = |s: usize| -> usize {
        if s.is_multiple_of(2) {
            safe_blank_id
        } else {
            tokens[s / 2].min(vocab_size - 1)
        }
    };

    let neg_inf = f32::NEG_INFINITY;
    let mut prev_dp = vec![neg_inf; num_states];
    let mut curr_dp = vec![neg_inf; num_states];
    // Backpointer encodes predecessor delta: 0 => stay (s), 1 => s-1, 2 => s-2
    let mut backptr = vec![0u8; backptr_len];

    prev_dp[0] = log_probs[safe_blank_id];
    if num_states > 1 {
        prev_dp[1] = log_probs[tokens[0].min(vocab_size - 1)];
    }

    for t in 1..num_frames {
        let row_off = t * vocab_size;
        let bp_off = t * num_states;
        curr_dp.fill(neg_inf);

        for s in 0..num_states {
            let emit = log_probs[row_off + state_token(s)];
            let mut best = prev_dp[s];
            let mut best_step = 0u8;

            if s >= 1 && prev_dp[s - 1] > best {
                best = prev_dp[s - 1];
                best_step = 1;
            }
            if s >= 2 && s % 2 == 1 {
                // Can skip the blank between two DISTINCT tokens
                let cur_tok = tokens[s / 2];
                let prev_tok = tokens[(s - 2) / 2];
                if cur_tok != prev_tok && prev_dp[s - 2] > best {
                    best = prev_dp[s - 2];
                    best_step = 2;
                }
            }

            if best.is_finite() {
                curr_dp[s] = best + emit;
                backptr[bp_off + s] = best_step;
            }
        }
        std::mem::swap(&mut prev_dp, &mut curr_dp);
    }

    // Pick best final state (final blank or final token)
    let mut s = if prev_dp[num_states - 1] >= prev_dp[num_states - 2] {
        num_states - 1
    } else {
        num_states - 2
    };

    if !prev_dp[s].is_finite() {
        return Vec::new();
    }

    // Backtrack state sequence
    let mut path = vec![0usize; num_frames];
    for t in (0..num_frames).rev() {
        path[t] = s;
        if t > 0 {
            let step = backptr[t * num_states + s] as usize;
            s = s.saturating_sub(step);
        }
    }

    // Extract per-token [start_frame, end_frame_exclusive] and mean log-prob
    let mut tok_start = vec![None::<usize>; num_tokens];
    let mut tok_end = vec![0usize; num_tokens];
    let mut tok_logp_sum = vec![0.0f64; num_tokens];
    let mut tok_frame_cnt = vec![0usize; num_tokens];

    for (t, &state) in path.iter().enumerate() {
        if state % 2 == 1 {
            let idx = state / 2;
            if tok_start[idx].is_none() {
                tok_start[idx] = Some(t);
            }
            tok_end[idx] = t + 1;
            let lp = log_probs[t * vocab_size + tokens[idx]] as f64;
            tok_logp_sum[idx] += lp;
            tok_frame_cnt[idx] += 1;
        }
    }

    let mut aligned = Vec::with_capacity(word_ranges.len());
    for (word, start_tok, end_tok) in word_ranges {
        let mut first_f: Option<usize> = None;
        let mut last_f: usize = 0;
        let mut lp_sum = 0.0f64;
        let mut f_cnt = 0usize;

        for idx in start_tok..end_tok {
            if let Some(st) = tok_start[idx] {
                first_f = Some(first_f.map_or(st, |prev| prev.min(st)));
                last_f = last_f.max(tok_end[idx]);
                lp_sum += tok_logp_sum[idx];
                f_cnt += tok_frame_cnt[idx];
            }
        }

        if let Some(sf) = first_f {
            let ef = last_f.max(sf + 1);
            let mean_lp = if f_cnt > 0 {
                lp_sum / (f_cnt as f64)
            } else {
                -10.0
            };
            let score = (mean_lp.exp().clamp(0.0, 1.0)) as f32;
            aligned.push(AlignedWord {
                word,
                start_secs: time_offset_secs + (sf as f64) * frame_duration_secs,
                end_secs: time_offset_secs + (ef as f64) * frame_duration_secs,
                score,
            });
        }
    }

    aligned
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_vocab_and_tokenizes_mixed_case_words() {
        let json = r#"{"<pad>": 0, "|": 4, "H": 5, "E": 6, "L": 7, "O": 8, "W": 9, "R": 10, "D": 11}"#;
        let vocab = Wav2Vec2Vocab::from_json_str(json, None).unwrap();
        assert_eq!(vocab.blank_id, 0);
        assert_eq!(vocab.word_delimiter_id, Some(4));
        assert!(vocab.prefer_uppercase);

        let words = vocab.tokenize_words("Hello, world!");
        assert_eq!(words.len(), 2);
        assert_eq!(words[0].0, "Hello,");
        assert_eq!(words[0].1, vec![5, 6, 7, 7, 8]);
        assert_eq!(words[1].0, "world!");
        assert_eq!(words[1].1, vec![9, 8, 10, 7, 11]);
    }

    #[test]
    fn aligns_repeated_characters_and_words_precisely_via_ctc_viterbi() {
        // Vocab: 0=blank, 1=|, 2=H, 3=E, 4=L, 5=O, 6=G, 7=O
        // Sequence: "HELLO GO" across 12 frames (each frame = 0.02s):
        // frames 0..1: blank
        // frame 1: H (2)
        // frame 2: E (3)
        // frame 3: L (4)
        // frame 4: blank (0)  <-- required between repeated L and L
        // frame 5: L (4)
        // frame 6: O (5)
        // frame 7: | (1)
        // frame 8: G (6)
        // frame 9: O (5)
        // frames 10..12: blank
        let vocab_size = 7;
        let num_frames = 12;
        let expected_seq = [0, 2, 3, 4, 0, 4, 5, 1, 6, 5, 0, 0];

        let mut log_probs = vec![-10.0f32; num_frames * vocab_size];
        for (t, &tok) in expected_seq.iter().enumerate() {
            log_probs[t * vocab_size + tok] = -0.05;
        }

        let words = vec![
            ("HELLO".to_string(), vec![2, 3, 4, 4, 5]),
            ("GO".to_string(), vec![6, 5]),
        ];

        let aligned = ctc_forced_align_words(
            &log_probs,
            num_frames,
            vocab_size,
            &words,
            0,
            Some(1),
            0.02,
            1.0,
        );

        assert_eq!(aligned.len(), 2);
        assert_eq!(aligned[0].word, "HELLO");
        // HELLO spans frames 1..7 -> 1.02s .. 1.14s
        assert!((aligned[0].start_secs - 1.02).abs() < 1e-6);
        assert!((aligned[0].end_secs - 1.14).abs() < 1e-6);
        assert!(aligned[0].score > 0.9);

        assert_eq!(aligned[1].word, "GO");
        // GO spans frames 8..10 -> 1.16s .. 1.20s
        assert!((aligned[1].start_secs - 1.16).abs() < 1e-6);
        assert!((aligned[1].end_secs - 1.20).abs() < 1e-6);
        assert!(aligned[1].score > 0.9);
    }
}
