//! Provider presets for the AI settings: each fills a base URL and a sensible
//! default model, and says how its chat-completions URL is built and how the
//! Settings "Test" button probes it. The webview reads this list over IPC
//! (`get_llm_presets`), so there is one copy of the URLs.
//!
//! "Local (downloaded)" is not an HTTP preset: it runs the on-device model
//! (`crate::local_llm`) and has no URL or key.

use serde::Serialize;

/// Provider id of a local llama.cpp router server.
pub const LLAMACPP: &str = "llamacpp";
/// Provider id of the on-device model.
pub const LOCAL: &str = "local";
/// Provider id for any other OpenAI-compatible endpoint.
pub const CUSTOM: &str = "custom";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UrlStyle {
    /// Normalize pasted URLs to `…/v1/chat/completions` (Ollama, OpenAI, Custom).
    V1,
    /// The base URL is exact; only `/chat/completions` is appended.
    Exact,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Probe {
    /// `GET …/models`.
    Models,
    /// A 1-token chat call, for providers without a models list.
    Chat,
}

#[derive(Debug)]
pub struct Preset {
    pub id: &'static str,
    pub label: &'static str,
    pub base_url: &'static str,
    pub default_model: &'static str,
    pub needs_key: bool,
    pub url_style: UrlStyle,
    pub probe: Probe,
}

pub static PRESETS: [Preset; 7] = [
    Preset {
        id: LLAMACPP,
        label: "llama.cpp on this computer",
        base_url: "http://127.0.0.1:8080",
        default_model: "qwen4-35b-a3b",
        needs_key: true,
        url_style: UrlStyle::V1,
        probe: Probe::Models,
    },
    Preset {
        id: "ollama",
        label: "Ollama (local)",
        base_url: "http://localhost:11434",
        default_model: "llama3.2",
        needs_key: false,
        url_style: UrlStyle::V1,
        probe: Probe::Models,
    },
    Preset {
        id: "openai",
        label: "OpenAI",
        base_url: "https://api.openai.com/v1",
        default_model: "gpt-4o-mini",
        needs_key: true,
        url_style: UrlStyle::V1,
        probe: Probe::Models,
    },
    Preset {
        id: "gemini",
        label: "Google Gemini",
        base_url: "https://generativelanguage.googleapis.com/v1beta/openai/",
        default_model: "gemini-2.5-flash",
        needs_key: true,
        url_style: UrlStyle::Exact,
        probe: Probe::Models,
    },
    Preset {
        id: "anthropic",
        label: "Anthropic Claude",
        base_url: "https://api.anthropic.com/v1/",
        default_model: "claude-haiku-5-5",
        needs_key: true,
        url_style: UrlStyle::Exact,
        probe: Probe::Chat,
    },
    Preset {
        id: "deepseek",
        label: "DeepSeek",
        base_url: "https://api.deepseek.com",
        default_model: "deepseek-chat",
        needs_key: true,
        url_style: UrlStyle::Exact,
        probe: Probe::Models,
    },
    Preset {
        id: "glm",
        label: "Zhipu GLM",
        base_url: "https://open.bigmodel.cn/api/paas/v4/",
        default_model: "glm-4.5-flash",
        needs_key: true,
        url_style: UrlStyle::Exact,
        probe: Probe::Chat,
    },
];

pub fn preset(id: &str) -> Option<&'static Preset> {
    PRESETS.iter().find(|p| p.id == id)
}

/// Whether `id` names a provider the app knows (a preset, Custom or Local).
pub fn is_known(id: &str) -> bool {
    id == LOCAL || id == CUSTOM || preset(id).is_some()
}

/// How a provider is probed by the Test button (Custom: the models list).
pub fn probe(id: &str) -> Probe {
    preset(id).map_or(Probe::Models, |p| p.probe)
}

/// One row of the provider picker, as sent to the webview.
#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PresetInfo {
    pub id: &'static str,
    pub label: &'static str,
    pub base_url: &'static str,
    pub default_model: &'static str,
    pub needs_key: bool,
    /// Runs on this machine with no URL or key.
    pub on_device: bool,
}

/// The picker list: presets, then Custom, then the on-device model.
pub fn list() -> Vec<PresetInfo> {
    let mut out: Vec<PresetInfo> = PRESETS
        .iter()
        .map(|p| PresetInfo {
            id: p.id,
            label: p.label,
            base_url: p.base_url,
            default_model: p.default_model,
            needs_key: p.needs_key,
            on_device: false,
        })
        .collect();
    out.push(PresetInfo {
        id: CUSTOM,
        label: "Custom (OpenAI-compatible)",
        base_url: "",
        default_model: "",
        needs_key: false,
        on_device: false,
    });
    out.push(PresetInfo {
        id: LOCAL,
        label: "Local (downloaded)",
        base_url: "",
        default_model: crate::local_llm::MODEL_ID,
        needs_key: false,
        on_device: true,
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_are_well_formed_and_the_list_ends_with_local() {
        for p in &PRESETS {
            assert!(
                p.base_url.starts_with("https://")
                    || p.base_url.starts_with("http://localhost")
                    || p.base_url.starts_with("http://127.0.0.1")
            );
            assert!(!p.default_model.is_empty(), "{}", p.id);
        }
        assert_eq!(list().last().unwrap().id, LOCAL);
        assert!(is_known("glm") && is_known("custom") && is_known("local"));
        assert!(!is_known("nope"));
    }
}
