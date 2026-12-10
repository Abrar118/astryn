//! Qwen2.5-1.5B-Instruct (GGUF Q4_K_M) run in-process with candle's quantized
//! qwen2. Metal on Apple GPUs (checked with a trial run), else the CPU with a
//! capped thread pool. Prompts use Qwen's ChatML template.

use std::path::Path;

use candle_core::quantized::gguf_file;
use candle_core::{Device, Tensor};
use candle_transformers::generation::{LogitsProcessor, Sampling};
use candle_transformers::models::quantized_qwen2::ModelWeights;
use candle_transformers::utils::apply_repeat_penalty;
use tokenizers::Tokenizer;

use super::{ChatModel, GGUF_FILE, TOKENIZER_FILE};
use crate::doc_search::embedder::{cpu_threads, pick_device};
use crate::generators::llm::LlmError;

/// Longest prompt accepted, well inside the model's 32k context.
const MAX_PROMPT_TOKENS: usize = 16_000;
const MAX_NEW_TOKENS: usize = 1_200;
/// The prompt is read in slices so the attention matrices stay small.
const PREFILL_CHUNK: usize = 512;
const REPEAT_PENALTY: f32 = 1.1;
const REPEAT_WINDOW: usize = 64;

/// Qwen ChatML: `<|im_start|>role\n…<|im_end|>\n` turns, ending on an open
/// assistant turn for the model to continue.
pub fn chatml_prompt(system: &str, user: &str) -> String {
    format!(
        "<|im_start|>system\n{system}<|im_end|>\n<|im_start|>user\n{user}<|im_end|>\n<|im_start|>assistant\n"
    )
}

pub struct QwenModel {
    weights: ModelWeights,
    tokenizer: Tokenizer,
    device: Device,
    /// CPU only: a bounded thread pool, so generation leaves cores free.
    pool: Option<rayon::ThreadPool>,
    /// `<|im_end|>` and `<|endoftext|>`.
    stop: Vec<u32>,
}

impl QwenModel {
    /// Loads the GGUF and tokenizer from `dir`: onto the GPU when there is one
    /// (verified with a trial run), else the CPU.
    pub fn load(dir: &Path) -> Result<Self, String> {
        let (device, gpu) = pick_device();
        if gpu {
            if let Ok(m) = Self::build(dir, device, true).and_then(Self::warm_up) {
                return Ok(m);
            }
        }
        Self::build(dir, Device::Cpu, false)
    }

    fn build(dir: &Path, device: Device, gpu: bool) -> Result<Self, String> {
        let err = |what: &str, e: &dyn std::fmt::Display| format!("{what}: {e}");
        let tokenizer = Tokenizer::from_file(dir.join(TOKENIZER_FILE))
            .map_err(|e| err("tokenizer.json", &e))?;
        let mut file =
            std::fs::File::open(dir.join(GGUF_FILE)).map_err(|e| err("model file", &e))?;
        let content = gguf_file::Content::read(&mut file).map_err(|e| err("model file", &e))?;
        let weights =
            ModelWeights::from_gguf(content, &mut file, &device).map_err(|e| err("model", &e))?;
        let stop = ["<|im_end|>", "<|endoftext|>"]
            .iter()
            .filter_map(|t| tokenizer.token_to_id(t))
            .collect();
        let pool = if gpu {
            None
        } else {
            Some(
                rayon::ThreadPoolBuilder::new()
                    .num_threads(cpu_threads())
                    .thread_name(|i| format!("local-llm-{i}"))
                    .build()
                    .map_err(|e| err("thread pool", &e))?,
            )
        };
        Ok(Self {
            weights,
            tokenizer,
            device,
            pool,
            stop,
        })
    }

    /// One trial forward pass, to find out early that a GPU can't run the model.
    fn warm_up(mut self) -> Result<Self, String> {
        let ids = self
            .tokenizer
            .encode("Hi", false)
            .map_err(|e| e.to_string())?
            .get_ids()
            .to_vec();
        let logits =
            forward(&mut self.weights, &self.device, &ids, 0).map_err(|e| e.to_string())?;
        let finite = logits
            .to_vec1::<f32>()
            .map_err(|e| e.to_string())?
            .iter()
            .all(|x| x.is_finite());
        self.weights.clear_kv_cache();
        if finite {
            Ok(self)
        } else {
            Err("non-finite output".into())
        }
    }
}

/// Logits for the last position of `ids`, whose first token sits at `pos`.
fn forward(
    weights: &mut ModelWeights,
    device: &Device,
    ids: &[u32],
    pos: usize,
) -> candle_core::Result<Tensor> {
    let x = Tensor::new(ids, device)?.unsqueeze(0)?;
    weights.forward(&x, pos)?.squeeze(0)
}

impl ChatModel for QwenModel {
    fn generate(
        &mut self,
        prompt: &str,
        keep_going: &mut (dyn FnMut() -> bool + Send),
        on_token: &mut (dyn FnMut(&str) + Send),
    ) -> Result<(), LlmError> {
        let prompt_ids = self
            .tokenizer
            .encode(prompt, false)
            .map_err(|_| LlmError::LocalModel)?
            .get_ids()
            .to_vec();
        if prompt_ids.is_empty() || prompt_ids.len() > MAX_PROMPT_TOKENS {
            return Err(LlmError::LocalModel);
        }
        self.weights.clear_kv_cache();
        let Self {
            weights,
            tokenizer,
            device,
            pool,
            stop,
        } = self;
        let mut run = || {
            decode_loop(
                weights,
                tokenizer,
                device,
                stop,
                &prompt_ids,
                keep_going,
                on_token,
            )
        };
        match pool {
            Some(pool) => pool.install(run),
            None => run(),
        }
    }
}

fn decode_loop(
    weights: &mut ModelWeights,
    tokenizer: &Tokenizer,
    device: &Device,
    stop: &[u32],
    prompt: &[u32],
    keep_going: &mut (dyn FnMut() -> bool + Send),
    on_token: &mut (dyn FnMut(&str) + Send),
) -> Result<(), LlmError> {
    let fail = |_: candle_core::Error| LlmError::LocalModel;
    let mut sampler = LogitsProcessor::from_sampling(
        299_792_458,
        Sampling::TopP {
            p: 0.9,
            temperature: 0.3,
        },
    );
    let mut pos = 0;
    let mut logits = None;
    for chunk in prompt.chunks(PREFILL_CHUNK) {
        if !keep_going() {
            return Err(LlmError::Canceled);
        }
        logits = Some(forward(weights, device, chunk, pos).map_err(fail)?);
        pos += chunk.len();
    }
    let mut logits = logits.ok_or(LlmError::LocalModel)?;

    let mut generated: Vec<u32> = Vec::new();
    let mut emitted = 0; // bytes of decoded text already sent
    for _ in 0..MAX_NEW_TOKENS {
        if !keep_going() {
            return Err(LlmError::Canceled);
        }
        let recent = &generated[generated.len().saturating_sub(REPEAT_WINDOW)..];
        let penalized = apply_repeat_penalty(&logits, REPEAT_PENALTY, recent).map_err(fail)?;
        let next = sampler.sample(&penalized).map_err(fail)?;
        if stop.contains(&next) {
            break;
        }
        generated.push(next);
        // Decode everything so far: a token can be half a UTF-8 character, so
        // only text that doesn't end in a replacement character is released.
        let text = tokenizer
            .decode(&generated, true)
            .map_err(|_| LlmError::LocalModel)?;
        if !text.ends_with('\u{FFFD}') {
            if let Some(new) = text.get(emitted..).filter(|n| !n.is_empty()) {
                on_token(new);
                emitted = text.len();
            }
        }
        logits = forward(weights, device, &[next], pos).map_err(fail)?;
        pos += 1;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chatml_wraps_system_and_user_and_opens_the_assistant_turn() {
        assert_eq!(
            chatml_prompt("Be brief.", "Facts: AST-1"),
            "<|im_start|>system\nBe brief.<|im_end|>\n\
             <|im_start|>user\nFacts: AST-1<|im_end|>\n\
             <|im_start|>assistant\n"
        );
    }

    /// Needs the real files (~1.1 GB): download them in the app, then
    /// `ASTRYN_LOCAL_MODEL_DIR=<dir> cargo test --manifest-path src-tauri/Cargo.toml real_model -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn real_model_answers() {
        let dir = std::env::var("ASTRYN_LOCAL_MODEL_DIR").expect("ASTRYN_LOCAL_MODEL_DIR");
        let mut m = QwenModel::load(Path::new(&dir)).unwrap();
        let mut out = String::new();
        m.generate(
            &chatml_prompt(
                "Answer in one short sentence.",
                "What is the capital of France?",
            ),
            &mut || true,
            &mut |t| out.push_str(t),
        )
        .unwrap();
        println!("{out}");
        assert!(out.contains("Paris"));
    }
}
