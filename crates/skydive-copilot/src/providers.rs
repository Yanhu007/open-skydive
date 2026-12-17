//! Zero-SDK multi-provider `vendor:model` adapters covering global and China-market backends:
//! - Primary default: `copilot:` (GitHub Copilot `ws:/responses` + HTTP/2 SSE)
//! - Global `OpenAI`-compatible & native: `openai:`, `openrouter:`, `anthropic:`, `gemini:`,
//!   `ollama:`, `lmstudio:`, `vllm:`, `openai-compatible:`
//! - China-market presets: `qwen:` (`DashScope`), `zhipu:` (`BigModel`), `kimi:` (Moonshot),
//!   `minimax:`, and `deepseek:`
//!
//! Includes automatic `WebP -> JPEG` image transcoding when a provider does not accept
//! `image/webp`, explicit vision-capability validation, and provider-specific non-thinking
//! fast-loop parameter presets.

use std::io::Cursor;
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use futures_util::StreamExt as _;
use image::ImageFormat;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use serde_json::{Value, json};
use skydive_proto::{DslLineStream, StageTimings};
use tokio::sync::mpsc;

use crate::client::{CopilotClientError, StreamedTurnItem};
use crate::kv_cache::{ConversationPrefix, TemporalVisionBundle};
use crate::sse::ResponseUsage;
use crate::stream_guard::StreamGuard;

/// Supported upstream provider families.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderKind {
    /// GitHub Copilot (`ws:/responses` + HTTP/2 `/responses`).
    Copilot,
    /// `OpenAI` API (`POST /v1/chat/completions`).
    OpenAi,
    /// `OpenRouter` unified gateway.
    OpenRouter,
    /// Anthropic Messages API (`POST /v1/messages`).
    Anthropic,
    /// Google Gemini REST SSE (`streamGenerateContent?alt=sse`).
    Gemini,
    /// Local Ollama `OpenAI`-compatible server.
    Ollama,
    /// Local LM Studio `OpenAI`-compatible server.
    LmStudio,
    /// Self-hosted vLLM `OpenAI`-compatible server.
    Vllm,
    /// Arbitrary `OpenAI`-compatible endpoint (`OPENAI_COMPAT_BASE_URL`).
    OpenAiCompatible,
    /// Alibaba Cloud `DashScope` / Qwen (`qwen:`).
    Qwen,
    /// Zhipu AI `BigModel` (`zhipu:`).
    Zhipu,
    /// Moonshot AI Kimi (`kimi:`).
    Kimi,
    /// `MiniMax` (`minimax:`).
    MiniMax,
    /// `DeepSeek` (`deepseek:`).
    DeepSeek,
}

/// Wire protocol family spoken by a [`ProviderKind`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WireApiStyle {
    /// GitHub Copilot `/responses` (`ws:/responses` + HTTP/2 SSE).
    CopilotResponses,
    /// `OpenAI` Chat Completions streaming SSE (`/chat/completions`).
    OpenAiChatCompletions,
    /// Anthropic Messages streaming SSE (`/v1/messages`).
    AnthropicMessages,
    /// Google Gemini streaming SSE (`:streamGenerateContent?alt=sse`).
    GeminiStreamGenerate,
}

/// Static capability and default endpoint preset for a [`ProviderKind`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProviderPreset {
    /// Provider kind.
    pub kind: ProviderKind,
    /// Canonical lowercase prefix (`"qwen"`, `"zhipu"`, `"copilot"`, etc.).
    pub prefix: &'static str,
    /// Wire protocol style.
    pub wire_style: WireApiStyle,
    /// Default API base URL (overridable via `base_url_env`).
    pub default_base_url: &'static str,
    /// Environment variable overriding `default_base_url`.
    pub base_url_env: &'static str,
    /// Environment variable supplying the API key (empty for keyless local servers).
    pub api_key_env: &'static str,
    /// Whether the gateway accepts `image/webp` directly (`false` triggers automatic JPEG transcode).
    pub supports_webp: bool,
    /// Whether `enable_thinking: false` should be attached for fast-loop desktop control.
    pub disable_thinking_flag: bool,
    /// Default same-provider fast model used by Tier-2 safety classification.
    pub fast_guardian_model: &'static str,
}

/// Parsed `vendor:model` specification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderSpec {
    /// Selected provider preset.
    pub preset: ProviderPreset,
    /// Model identifier inside that provider.
    pub model: String,
    /// Effective API base URL (honoring `*_BASE_URL` env override).
    pub base_url: String,
}

impl ProviderKind {
    /// Returns the built-in [`ProviderPreset`] for this provider.
    #[allow(clippy::too_many_lines)]
    pub const fn preset(self) -> ProviderPreset {
        match self {
            Self::Copilot => ProviderPreset {
                kind: Self::Copilot,
                prefix: "copilot",
                wire_style: WireApiStyle::CopilotResponses,
                default_base_url: "https://api.githubcopilot.com",
                base_url_env: "SKYDIVE_COPILOT_ENDPOINT",
                api_key_env: "SKYDIVE_COPILOT_TOKEN",
                supports_webp: true,
                disable_thinking_flag: false,
                fast_guardian_model: "gpt-5.4-nano",
            },
            Self::OpenAi => ProviderPreset {
                kind: Self::OpenAi,
                prefix: "openai",
                wire_style: WireApiStyle::OpenAiChatCompletions,
                default_base_url: "https://api.openai.com/v1",
                base_url_env: "OPENAI_BASE_URL",
                api_key_env: "OPENAI_API_KEY",
                supports_webp: true,
                disable_thinking_flag: false,
                fast_guardian_model: "gpt-5.4-nano",
            },
            Self::OpenRouter => ProviderPreset {
                kind: Self::OpenRouter,
                prefix: "openrouter",
                wire_style: WireApiStyle::OpenAiChatCompletions,
                default_base_url: "https://openrouter.ai/api/v1",
                base_url_env: "OPENROUTER_BASE_URL",
                api_key_env: "OPENROUTER_API_KEY",
                supports_webp: false,
                disable_thinking_flag: false,
                fast_guardian_model: "openai/gpt-5.4-nano",
            },
            Self::Anthropic => ProviderPreset {
                kind: Self::Anthropic,
                prefix: "anthropic",
                wire_style: WireApiStyle::AnthropicMessages,
                default_base_url: "https://api.anthropic.com",
                base_url_env: "ANTHROPIC_BASE_URL",
                api_key_env: "ANTHROPIC_API_KEY",
                supports_webp: true,
                disable_thinking_flag: false,
                fast_guardian_model: "claude-haiku-4.5",
            },
            Self::Gemini => ProviderPreset {
                kind: Self::Gemini,
                prefix: "gemini",
                wire_style: WireApiStyle::GeminiStreamGenerate,
                default_base_url: "https://generativelanguage.googleapis.com/v1beta",
                base_url_env: "GEMINI_BASE_URL",
                api_key_env: "GEMINI_API_KEY",
                supports_webp: true,
                disable_thinking_flag: false,
                fast_guardian_model: "gemini-2.5-flash-lite",
            },
            Self::Ollama => ProviderPreset {
                kind: Self::Ollama,
                prefix: "ollama",
                wire_style: WireApiStyle::OpenAiChatCompletions,
                default_base_url: "http://127.0.0.1:11434/v1",
                base_url_env: "OLLAMA_BASE_URL",
                api_key_env: "",
                supports_webp: false,
                disable_thinking_flag: false,
                fast_guardian_model: "",
            },
            Self::LmStudio => ProviderPreset {
                kind: Self::LmStudio,
                prefix: "lmstudio",
                wire_style: WireApiStyle::OpenAiChatCompletions,
                default_base_url: "http://127.0.0.1:1234/v1",
                base_url_env: "LMSTUDIO_BASE_URL",
                api_key_env: "",
                supports_webp: false,
                disable_thinking_flag: false,
                fast_guardian_model: "",
            },
            Self::Vllm => ProviderPreset {
                kind: Self::Vllm,
                prefix: "vllm",
                wire_style: WireApiStyle::OpenAiChatCompletions,
                default_base_url: "http://127.0.0.1:8000/v1",
                base_url_env: "VLLM_BASE_URL",
                api_key_env: "VLLM_API_KEY",
                supports_webp: false,
                disable_thinking_flag: false,
                fast_guardian_model: "",
            },
            Self::OpenAiCompatible => ProviderPreset {
                kind: Self::OpenAiCompatible,
                prefix: "openai-compatible",
                wire_style: WireApiStyle::OpenAiChatCompletions,
                default_base_url: "http://127.0.0.1:8000/v1",
                base_url_env: "OPENAI_COMPAT_BASE_URL",
                api_key_env: "OPENAI_COMPAT_API_KEY",
                supports_webp: false,
                disable_thinking_flag: false,
                fast_guardian_model: "",
            },
            Self::Qwen => ProviderPreset {
                kind: Self::Qwen,
                prefix: "qwen",
                wire_style: WireApiStyle::OpenAiChatCompletions,
                default_base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1",
                base_url_env: "DASHSCOPE_BASE_URL",
                api_key_env: "DASHSCOPE_API_KEY",
                supports_webp: false,
                disable_thinking_flag: true,
                fast_guardian_model: "qwen-flash",
            },
            Self::Zhipu => ProviderPreset {
                kind: Self::Zhipu,
                prefix: "zhipu",
                wire_style: WireApiStyle::OpenAiChatCompletions,
                default_base_url: "https://open.bigmodel.cn/api/paas/v4",
                base_url_env: "ZHIPU_BASE_URL",
                api_key_env: "ZHIPU_API_KEY",
                supports_webp: false,
                disable_thinking_flag: false,
                fast_guardian_model: "glm-4-flash",
            },
            Self::Kimi => ProviderPreset {
                kind: Self::Kimi,
                prefix: "kimi",
                wire_style: WireApiStyle::OpenAiChatCompletions,
                default_base_url: "https://api.moonshot.cn/v1",
                base_url_env: "MOONSHOT_BASE_URL",
                api_key_env: "MOONSHOT_API_KEY",
                supports_webp: false,
                disable_thinking_flag: false,
                fast_guardian_model: "moonshot-v1-8k",
            },
            Self::MiniMax => ProviderPreset {
                kind: Self::MiniMax,
                prefix: "minimax",
                wire_style: WireApiStyle::OpenAiChatCompletions,
                default_base_url: "https://api.minimax.chat/v1",
                base_url_env: "MINIMAX_BASE_URL",
                api_key_env: "MINIMAX_API_KEY",
                supports_webp: false,
                disable_thinking_flag: false,
                fast_guardian_model: "MiniMax-Text-01",
            },
            Self::DeepSeek => ProviderPreset {
                kind: Self::DeepSeek,
                prefix: "deepseek",
                wire_style: WireApiStyle::OpenAiChatCompletions,
                default_base_url: "https://api.deepseek.com/v1",
                base_url_env: "DEEPSEEK_BASE_URL",
                api_key_env: "DEEPSEEK_API_KEY",
                supports_webp: false,
                disable_thinking_flag: false,
                fast_guardian_model: "deepseek-chat",
            },
        }
    }
}

/// Returns all built-in provider presets (global + China-market).
pub const fn all_provider_presets() -> [ProviderPreset; 14] {
    [
        ProviderKind::Copilot.preset(),
        ProviderKind::OpenAi.preset(),
        ProviderKind::OpenRouter.preset(),
        ProviderKind::Anthropic.preset(),
        ProviderKind::Gemini.preset(),
        ProviderKind::Ollama.preset(),
        ProviderKind::LmStudio.preset(),
        ProviderKind::Vllm.preset(),
        ProviderKind::OpenAiCompatible.preset(),
        ProviderKind::Qwen.preset(),
        ProviderKind::Zhipu.preset(),
        ProviderKind::Kimi.preset(),
        ProviderKind::MiniMax.preset(),
        ProviderKind::DeepSeek.preset(),
    ]
}

impl ProviderSpec {
    /// Parses `"vendor:model"` (or bare `"model"` defaulting to `copilot:<model>`).
    pub fn parse(raw: &str) -> Result<Self, CopilotClientError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(CopilotClientError::StreamError(
                "empty provider:model specification".to_owned(),
            ));
        }
        let (kind, model) = if let Some((prefix, rest)) = trimmed.split_once(':') {
            let kind = match prefix.trim().to_ascii_lowercase().as_str() {
                "copilot" => ProviderKind::Copilot,
                "openai" => ProviderKind::OpenAi,
                "openrouter" => ProviderKind::OpenRouter,
                "anthropic" | "claude" => ProviderKind::Anthropic,
                "gemini" | "google" => ProviderKind::Gemini,
                "ollama" => ProviderKind::Ollama,
                "lmstudio" => ProviderKind::LmStudio,
                "vllm" => ProviderKind::Vllm,
                "openai-compatible" | "openai-compat" => ProviderKind::OpenAiCompatible,
                "qwen" | "dashscope" => ProviderKind::Qwen,
                "zhipu" | "glm" | "bigmodel" => ProviderKind::Zhipu,
                "kimi" | "moonshot" => ProviderKind::Kimi,
                "minimax" => ProviderKind::MiniMax,
                "deepseek" => ProviderKind::DeepSeek,
                other => {
                    return Err(CopilotClientError::StreamError(format!(
                        "unknown provider prefix `{other}` in `{raw}`"
                    )));
                }
            };
            (kind, rest.trim())
        } else {
            (ProviderKind::Copilot, trimmed)
        };

        if model.is_empty() {
            return Err(CopilotClientError::StreamError(format!(
                "missing model name in `{raw}`"
            )));
        }

        let preset = kind.preset();
        let base_url = std::env::var(preset.base_url_env)
            .ok()
            .filter(|v| !v.trim().is_empty())
            .unwrap_or_else(|| preset.default_base_url.to_owned());

        Ok(Self {
            preset,
            model: model.to_owned(),
            base_url,
        })
    }

    /// Returns `false` when the selected model is known to be text-only (e.g., `deepseek:deepseek-chat`
    /// / `deepseek-reasoner` or `qwen-turbo`) so callers can surface a clear diagnostic instead of
    /// failing with an opaque HTTP 400 on vision payloads.
    pub fn supports_vision(&self) -> bool {
        let lower = self.model.to_ascii_lowercase();
        if self.preset.kind == ProviderKind::DeepSeek
            && !lower.contains("vl")
            && !lower.contains("vision")
        {
            return false;
        }
        if self.preset.kind == ProviderKind::Qwen
            && !lower.contains("vl")
            && !lower.contains("omni")
            && !lower.contains("gui")
            && !lower.contains("qwen3.5")
        {
            return false;
        }
        true
    }
}

/// Transcodes a WebP image buffer into JPEG (`quality = 85`) for gateways that reject `image/webp`.
pub fn transcode_webp_to_jpeg(webp_bytes: &[u8]) -> Result<Vec<u8>, CopilotClientError> {
    let img = image::load_from_memory_with_format(webp_bytes, ImageFormat::WebP).map_err(|e| {
        CopilotClientError::StreamError(format!("decode WebP for JPEG transcode failed: {e}"))
    })?;
    let mut out = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(Cursor::new(&mut out), 85);
    encoder
        .encode_image(&img.to_rgb8())
        .map_err(|e| CopilotClientError::StreamError(format!("JPEG encode failed: {e}")))?;
    Ok(out)
}

/// Zero-SDK streaming HTTP/SSE client supporting OpenAI-compatible, Anthropic, and Gemini backends.
#[derive(Clone)]
pub struct MultiProviderClient {
    http: reqwest::Client,
    spec: ProviderSpec,
    api_key: String,
}

impl std::fmt::Debug for MultiProviderClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MultiProviderClient")
            .field("provider", &self.spec.preset.prefix)
            .field("model", &self.spec.model)
            .field("base_url", &self.spec.base_url)
            .field("api_key", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

impl MultiProviderClient {
    /// Builds a [`MultiProviderClient`] from `spec` and an explicit `api_key` (or empty for local servers).
    pub fn new(spec: ProviderSpec, api_key: impl Into<String>) -> Result<Self, CopilotClientError> {
        let http = reqwest::Client::builder()
            .http2_adaptive_window(true)
            .pool_idle_timeout(Duration::from_secs(90))
            .build()?;
        Ok(Self {
            http,
            spec,
            api_key: api_key.into(),
        })
    }

    /// Builds a [`MultiProviderClient`] reading its API key from `spec.preset.api_key_env`.
    pub fn from_env(spec: ProviderSpec) -> Result<Self, CopilotClientError> {
        let key = if spec.preset.api_key_env.is_empty() {
            String::new()
        } else {
            std::env::var(spec.preset.api_key_env).unwrap_or_default()
        };
        Self::new(spec, key)
    }

    /// Returns the parsed [`ProviderSpec`].
    pub const fn spec(&self) -> &ProviderSpec {
        &self.spec
    }

    /// Streams one desktop turn from the configured provider into `tx` as parsed DSL commands.
    pub async fn stream_turn(
        &self,
        prefix: &ConversationPrefix,
        tail: &TemporalVisionBundle,
        tx: mpsc::Sender<StreamedTurnItem>,
    ) -> Result<(), CopilotClientError> {
        if !tail.curr_screen_webp.is_empty() && !self.spec.supports_vision() {
            return Err(CopilotClientError::StreamError(format!(
                "model `{}:{}` does not support vision image input; choose a vision-capable model or AX-only mode",
                self.spec.preset.prefix, self.spec.model
            )));
        }

        match self.spec.preset.wire_style {
            WireApiStyle::OpenAiChatCompletions | WireApiStyle::CopilotResponses => {
                self.stream_openai_chat(prefix, tail, &tx).await
            }
            WireApiStyle::AnthropicMessages => self.stream_anthropic(prefix, tail, &tx).await,
            WireApiStyle::GeminiStreamGenerate => self.stream_gemini(prefix, tail, &tx).await,
        }
    }

    fn encode_image_data_url(&self, webp: &[u8]) -> Result<(String, String), CopilotClientError> {
        if self.spec.preset.supports_webp {
            let b64 = BASE64_STANDARD.encode(webp);
            Ok(("image/webp".to_owned(), b64))
        } else {
            let jpeg = transcode_webp_to_jpeg(webp)?;
            let b64 = BASE64_STANDARD.encode(jpeg);
            Ok(("image/jpeg".to_owned(), b64))
        }
    }

    #[allow(clippy::too_many_lines)]
    async fn stream_openai_chat(
        &self,
        prefix: &ConversationPrefix,
        tail: &TemporalVisionBundle,
        tx: &mpsc::Sender<StreamedTurnItem>,
    ) -> Result<(), CopilotClientError> {
        let (resp_payload, _) = prefix.build_responses_payload(tail);
        let mut messages = Vec::new();
        if let Some(items) = resp_payload.get("input").and_then(Value::as_array) {
            for item in items {
                let role = item.get("role").and_then(Value::as_str).unwrap_or("user");
                let mut parts = Vec::new();
                if let Some(content) = item.get("content").and_then(Value::as_array) {
                    for c in content {
                        match c.get("type").and_then(Value::as_str) {
                            Some("input_text") => {
                                if let Some(t) = c.get("text").and_then(Value::as_str) {
                                    parts.push(json!({ "type": "text", "text": t }));
                                }
                            }
                            Some("input_image") => {
                                if let Some(url) = c.get("image_url").and_then(Value::as_str) {
                                    let final_url = if !self.spec.preset.supports_webp
                                        && let Some(b64) =
                                            url.strip_prefix("data:image/webp;base64,")
                                        && let Ok(raw) = BASE64_STANDARD.decode(b64)
                                        && let Ok((mime, new_b64)) =
                                            self.encode_image_data_url(&raw)
                                    {
                                        format!("data:{mime};base64,{new_b64}")
                                    } else {
                                        url.to_owned()
                                    };
                                    parts.push(json!({
                                        "type": "image_url",
                                        "image_url": { "url": final_url }
                                    }));
                                }
                            }
                            _ => {}
                        }
                    }
                }
                if parts.len() == 1 && parts[0].get("type").and_then(Value::as_str) == Some("text")
                {
                    messages.push(json!({ "role": role, "content": parts[0]["text"] }));
                } else {
                    messages.push(json!({ "role": role, "content": parts }));
                }
            }
        }

        let mut body = json!({
            "model": self.spec.model,
            "stream": true,
            "messages": messages,
        });
        if self.spec.preset.disable_thinking_flag
            && let Some(obj) = body.as_object_mut()
        {
            obj.insert("enable_thinking".to_owned(), Value::Bool(false));
        }

        let url = format!(
            "{}/chat/completions",
            self.spec.base_url.trim_end_matches('/')
        );
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        if !self.api_key.is_empty()
            && let Ok(val) = HeaderValue::from_str(&format!("Bearer {}", self.api_key))
        {
            headers.insert(AUTHORIZATION, val);
        }

        let started = Instant::now();
        let resp = self
            .http
            .post(&url)
            .headers(headers)
            .json(&body)
            .send()
            .await?;
        if !resp.status().is_success() {
            let status = resp.status().as_u16();
            let err_body = resp.text().await.unwrap_or_default();
            return Err(CopilotClientError::ApiStatus {
                status,
                body: err_body,
            });
        }

        stream_sse_lines(resp, started, tx, |data| {
            let Ok(val) = serde_json::from_str::<Value>(data) else {
                return None;
            };
            val.get("choices")
                .and_then(|c| c.get(0))
                .and_then(|c| c.get("delta"))
                .and_then(|d| d.get("content"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .await
    }

    async fn stream_anthropic(
        &self,
        prefix: &ConversationPrefix,
        tail: &TemporalVisionBundle,
        tx: &mpsc::Sender<StreamedTurnItem>,
    ) -> Result<(), CopilotClientError> {
        let (resp_payload, _) = prefix.build_responses_payload(tail);
        let mut system_text = String::new();
        let mut messages = Vec::new();
        if let Some(items) = resp_payload.get("input").and_then(Value::as_array) {
            for item in items {
                let role = item.get("role").and_then(Value::as_str).unwrap_or("user");
                let mut blocks = Vec::new();
                if let Some(content) = item.get("content").and_then(Value::as_array) {
                    for c in content {
                        match c.get("type").and_then(Value::as_str) {
                            Some("input_text") => {
                                if let Some(t) = c.get("text").and_then(Value::as_str) {
                                    if role == "system" {
                                        system_text.push_str(t);
                                    } else {
                                        blocks.push(json!({ "type": "text", "text": t }));
                                    }
                                }
                            }
                            Some("input_image") => {
                                if let Some(url) = c.get("image_url").and_then(Value::as_str)
                                    && let Some(b64) = url.strip_prefix("data:image/webp;base64,")
                                {
                                    blocks.push(json!({
                                        "type": "image",
                                        "source": {
                                            "type": "base64",
                                            "media_type": "image/webp",
                                            "data": b64,
                                        }
                                    }));
                                }
                            }
                            _ => {}
                        }
                    }
                }
                if role != "system" && !blocks.is_empty() {
                    messages.push(json!({ "role": role, "content": blocks }));
                }
            }
        }

        let body = json!({
            "model": self.spec.model,
            "max_tokens": 1024,
            "stream": true,
            "system": system_text,
            "messages": messages,
        });
        let url = format!("{}/v1/messages", self.spec.base_url.trim_end_matches('/'));
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        headers.insert(
            HeaderName::from_static("anthropic-version"),
            HeaderValue::from_static("2023-06-01"),
        );
        if !self.api_key.is_empty()
            && let Ok(val) = HeaderValue::from_str(&self.api_key)
        {
            headers.insert(HeaderName::from_static("x-api-key"), val);
        }

        let started = Instant::now();
        let resp = self
            .http
            .post(&url)
            .headers(headers)
            .json(&body)
            .send()
            .await?;
        if !resp.status().is_success() {
            let status = resp.status().as_u16();
            let err_body = resp.text().await.unwrap_or_default();
            return Err(CopilotClientError::ApiStatus {
                status,
                body: err_body,
            });
        }

        stream_sse_lines(resp, started, tx, |data| {
            let Ok(val) = serde_json::from_str::<Value>(data) else {
                return None;
            };
            if val.get("type").and_then(Value::as_str) == Some("content_block_delta") {
                val.get("delta")
                    .and_then(|d| d.get("text"))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            } else {
                None
            }
        })
        .await
    }

    async fn stream_gemini(
        &self,
        prefix: &ConversationPrefix,
        tail: &TemporalVisionBundle,
        tx: &mpsc::Sender<StreamedTurnItem>,
    ) -> Result<(), CopilotClientError> {
        let (resp_payload, _) = prefix.build_responses_payload(tail);
        let mut system_text = String::new();
        let mut contents = Vec::new();
        if let Some(items) = resp_payload.get("input").and_then(Value::as_array) {
            for item in items {
                let role = item.get("role").and_then(Value::as_str).unwrap_or("user");
                let mut parts = Vec::new();
                if let Some(content) = item.get("content").and_then(Value::as_array) {
                    for c in content {
                        match c.get("type").and_then(Value::as_str) {
                            Some("input_text") => {
                                if let Some(t) = c.get("text").and_then(Value::as_str) {
                                    if role == "system" {
                                        system_text.push_str(t);
                                    } else {
                                        parts.push(json!({ "text": t }));
                                    }
                                }
                            }
                            Some("input_image") => {
                                if let Some(url) = c.get("image_url").and_then(Value::as_str)
                                    && let Some(b64) = url.strip_prefix("data:image/webp;base64,")
                                {
                                    parts.push(json!({
                                        "inlineData": {
                                            "mimeType": "image/webp",
                                            "data": b64,
                                        }
                                    }));
                                }
                            }
                            _ => {}
                        }
                    }
                }
                if role != "system" && !parts.is_empty() {
                    let g_role = if role == "assistant" { "model" } else { "user" };
                    contents.push(json!({ "role": g_role, "parts": parts }));
                }
            }
        }

        let body = json!({
            "systemInstruction": { "parts": [{ "text": system_text }] },
            "contents": contents,
        });
        let url = format!(
            "{}/models/{}:streamGenerateContent?alt=sse&key={}",
            self.spec.base_url.trim_end_matches('/'),
            self.spec.model,
            self.api_key
        );

        let started = Instant::now();
        let resp = self.http.post(&url).json(&body).send().await?;
        if !resp.status().is_success() {
            let status = resp.status().as_u16();
            let err_body = resp.text().await.unwrap_or_default();
            return Err(CopilotClientError::ApiStatus {
                status,
                body: err_body,
            });
        }

        stream_sse_lines(resp, started, tx, |data| {
            let Ok(val) = serde_json::from_str::<Value>(data) else {
                return None;
            };
            val.get("candidates")
                .and_then(|c| c.get(0))
                .and_then(|c| c.get("content"))
                .and_then(|c| c.get("parts"))
                .and_then(|p| p.get(0))
                .and_then(|p| p.get("text"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .await
    }
}

async fn stream_sse_lines<F>(
    resp: reqwest::Response,
    started: Instant,
    tx: &mpsc::Sender<StreamedTurnItem>,
    extract_delta: F,
) -> Result<(), CopilotClientError>
where
    F: Fn(&str) -> Option<String>,
{
    let mut dsl = DslLineStream::new();
    let mut guard = StreamGuard::new();
    let mut buf = String::new();
    let mut ttft_ms: Option<u64> = None;
    let mut first_token_at: Option<Instant> = None;
    let mut first_line_ms: Option<u32> = None;
    let mut byte_stream = resp.bytes_stream();

    while let Some(chunk_res) = byte_stream.next().await {
        let chunk = chunk_res?;
        buf.push_str(&String::from_utf8_lossy(&chunk));
        while let Some(nl) = buf.find('\n') {
            let line = buf[..nl].trim().to_owned();
            buf.drain(..=nl);
            let Some(data) = line.strip_prefix("data:").map(str::trim) else {
                continue;
            };
            if data.is_empty() || data == "[DONE]" {
                continue;
            }
            if let Some(delta) = extract_delta(data) {
                let verified = guard.feed_plain(&delta);
                if verified.is_empty() {
                    continue;
                }
                if ttft_ms.is_none() {
                    ttft_ms =
                        Some(u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX));
                    first_token_at = Some(Instant::now());
                }
                for parsed in dsl.push_chunk(&verified) {
                    if first_line_ms.is_none() {
                        first_line_ms =
                            Some(u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX));
                    }
                    let item = match parsed {
                        Ok(cmd) => StreamedTurnItem::Command(cmd),
                        Err(e) => StreamedTurnItem::ParseError(e),
                    };
                    if tx.send(item).await.is_err() {
                        return Ok(());
                    }
                }
            }
        }
    }

    if let Some(tail_cmd) = dsl.finish() {
        let item = match tail_cmd {
            Ok(cmd) => StreamedTurnItem::Command(cmd),
            Err(e) => StreamedTurnItem::ParseError(e),
        };
        let _ = tx.send(item).await;
    }

    let ttft_val = ttft_ms.unwrap_or(0);
    let between_tokens_ms = first_token_at.map_or(0, |t| {
        u32::try_from(t.elapsed().as_millis()).unwrap_or(u32::MAX)
    });
    let stage_timings = StageTimings {
        send_to_first_token_ms: u32::try_from(ttft_val).unwrap_or(u32::MAX),
        between_tokens_ms,
        line_ready_ms: first_line_ms.unwrap_or_else(|| u32::try_from(ttft_val).unwrap_or(u32::MAX)),
        ..StageTimings::default()
    };
    let _ = tx
        .send(StreamedTurnItem::Completed {
            ttft_ms: ttft_val,
            usage: ResponseUsage::default(),
            stage_timings,
        })
        .await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_global_and_china_market_provider_specs_and_vision_capabilities() {
        let cop = ProviderSpec::parse("gpt-6.1-terra").unwrap();
        assert_eq!(cop.preset.kind, ProviderKind::Copilot);
        assert!(cop.supports_vision());
        assert!(cop.preset.supports_webp);

        let qwen = ProviderSpec::parse("qwen:qwen-vl-max").unwrap();
        assert_eq!(qwen.preset.kind, ProviderKind::Qwen);
        assert!(qwen.supports_vision());
        assert!(qwen.preset.disable_thinking_flag);
        assert!(!qwen.preset.supports_webp);
        assert_eq!(qwen.preset.api_key_env, "DASHSCOPE_API_KEY");

        let zhipu = ProviderSpec::parse("zhipu:glm-4v-plus").unwrap();
        assert_eq!(zhipu.preset.kind, ProviderKind::Zhipu);
        assert!(zhipu.supports_vision());
        assert_eq!(zhipu.preset.fast_guardian_model, "glm-4-flash");

        let kimi = ProviderSpec::parse("kimi:moonshot-v1-32k-vision-preview").unwrap();
        assert_eq!(kimi.preset.kind, ProviderKind::Kimi);
        assert!(kimi.supports_vision());

        let minimax = ProviderSpec::parse("minimax:MiniMax-VL-01").unwrap();
        assert_eq!(minimax.preset.kind, ProviderKind::MiniMax);
        assert!(minimax.supports_vision());

        let ds_text = ProviderSpec::parse("deepseek:deepseek-chat").unwrap();
        assert_eq!(ds_text.preset.kind, ProviderKind::DeepSeek);
        assert!(!ds_text.supports_vision());

        let anthro = ProviderSpec::parse("anthropic:claude-sonnet-4.5").unwrap();
        assert_eq!(anthro.preset.wire_style, WireApiStyle::AnthropicMessages);

        let gem = ProviderSpec::parse("gemini:gemini-2.5-flash").unwrap();
        assert_eq!(gem.preset.wire_style, WireApiStyle::GeminiStreamGenerate);
    }

    #[test]
    fn transcodes_webp_to_valid_jpeg_for_non_webp_gateways() {
        let mut webp_buf = Vec::new();
        let img = image::RgbaImage::from_pixel(8, 8, image::Rgba([34, 211, 238, 255]));
        img.write_to(&mut Cursor::new(&mut webp_buf), ImageFormat::WebP)
            .unwrap();
        let jpeg = transcode_webp_to_jpeg(&webp_buf).unwrap();
        // JPEG SOI marker `0xFF 0xD8`.
        assert!(jpeg.len() > 16);
        assert_eq!(&jpeg[..2], &[0xFF, 0xD8]);
    }
}
