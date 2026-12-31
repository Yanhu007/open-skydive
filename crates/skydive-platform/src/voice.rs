//! Local privacy-first streaming voice input ("Act While You Speak"):
//! - Loopback-only `whisper.cpp` HTTP inference client (raw TCP loopback: cannot follow redirects
//!   or traverse HTTP proxies) + ONNX Runtime local model discovery (`Parakeet`, `Canary`, `Whisper`).
//! - Noise-escaping Voice Activity Detection (`NoiseEscapingVad`) emitting mid-utterance partial
//!   clause triggers (`partial: true`), final utterance boundaries (`speech_end_ntp_ms`), and
//!   full-duplex `BargeIn` events.
//! - Clean-room 48 kHz PCM UI sound cue synthesizer (`synthesize_cue_pcm_48k`).

use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::traits::PlatformError;

/// Sample rate for SkyLink `0x05 AudioOpusFrame` and UI sound cues.
pub const AUDIO_SAMPLE_RATE_48K: u32 = 48_000;

/// Sample rate expected by local `whisper.cpp` and ONNX STT models.
pub const STT_SAMPLE_RATE_16K: u32 = 16_000;

/// Supported local ONNX Runtime speech-to-text model families.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnnxSttModel {
    /// NVIDIA Parakeet TDT / CTC ONNX export.
    Parakeet,
    /// NVIDIA Canary multilingual ONNX export.
    Canary,
    /// Whisper ONNX export.
    Whisper,
}

/// Privacy-first local STT backend configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SttBackend {
    /// Local `whisper.cpp` HTTP server bound strictly to loopback (`127.0.0.1`, `::1`, or `localhost`).
    WhisperCppLoopback {
        /// Loopback HTTP endpoint (e.g. `http://127.0.0.1:8178/inference`).
        endpoint: String,
        /// Optional model identifier for diagnostics.
        model: String,
    },
    /// Local ONNX Runtime STT model directory/file (`Parakeet`, `Canary`, `Whisper`).
    OnnxRuntimeLocal {
        /// Model architecture family.
        family: OnnxSttModel,
        /// Local filesystem path to the `.onnx` model or model directory.
        model_path: PathBuf,
    },
}

/// Parsed loopback HTTP target guaranteed to connect only to localhost without proxies or redirects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoopbackTarget {
    /// Host header value (`127.0.0.1:8178` or `[::1]:8178`).
    pub host_header: String,
    /// Resolved loopback socket address.
    pub addr: SocketAddr,
    /// Request path (defaults to `/inference`).
    pub path: String,
}

/// Validates that a `whisper.cpp` STT endpoint targets strictly `http://` on a loopback host
/// (`127.0.0.1`, `::1`, or `localhost`) and rejects any remote host, proxy, or embedded credentials.
pub fn validate_loopback_stt_endpoint(endpoint: &str) -> Result<LoopbackTarget, PlatformError> {
    let trimmed = endpoint.trim();
    let rest = trimmed.strip_prefix("http://").ok_or_else(|| {
        PlatformError::Capture(format!(
            "local STT endpoint must use http:// loopback, got `{trimmed}`"
        ))
    })?;
    if rest.contains('@') {
        return Err(PlatformError::Capture(
            "local STT endpoint must not contain userinfo credentials".to_owned(),
        ));
    }

    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/inference"),
    };
    if authority.is_empty() {
        return Err(PlatformError::Capture(
            "local STT endpoint is missing host".to_owned(),
        ));
    }

    let (host, port): (&str, u16) = if let Some(bracketed) = authority.strip_prefix('[') {
        let end = bracketed.find(']').ok_or_else(|| {
            PlatformError::Capture("malformed IPv6 host in local STT endpoint".to_owned())
        })?;
        let ip_str = &bracketed[..end];
        let after = &bracketed[end + 1..];
        let port = if let Some(p) = after.strip_prefix(':') {
            p.parse::<u16>()
                .map_err(|_| PlatformError::Capture("invalid port in STT endpoint".to_owned()))?
        } else if after.is_empty() {
            80
        } else {
            return Err(PlatformError::Capture(
                "malformed IPv6 authority in STT endpoint".to_owned(),
            ));
        };
        (ip_str, port)
    } else if let Some((h, p)) = authority.rsplit_once(':') {
        let port = p
            .parse::<u16>()
            .map_err(|_| PlatformError::Capture("invalid port in STT endpoint".to_owned()))?;
        (h, port)
    } else {
        (authority, 80)
    };

    let ip: IpAddr = if host.eq_ignore_ascii_case("localhost") {
        IpAddr::from([127, 0, 0, 1])
    } else {
        host.parse::<IpAddr>().map_err(|_| {
            PlatformError::Capture(format!(
                "refusing non-loopback local STT host `{host}` (only 127.0.0.1, ::1, localhost allowed)"
            ))
        })?
    };

    if !ip.is_loopback() {
        return Err(PlatformError::Capture(format!(
            "refusing non-loopback local STT address `{ip}`"
        )));
    }

    let addr = SocketAddr::new(ip, port);
    let host_header = match ip {
        IpAddr::V6(_) => format!("[{ip}]:{port}"),
        IpAddr::V4(_) => format!("{ip}:{port}"),
    };
    Ok(LoopbackTarget {
        host_header,
        addr,
        path: if path.is_empty() {
            "/inference".to_owned()
        } else {
            path.to_owned()
        },
    })
}

/// Encodes mono 16-bit signed PCM samples into a minimal RIFF WAVE byte buffer.
pub fn encode_pcm16_wav(samples: &[i16], sample_rate_hz: u32) -> Vec<u8> {
    let data_bytes = u32::try_from(samples.len().saturating_mul(2)).unwrap_or(u32::MAX - 44);
    let riff_size = data_bytes.saturating_add(36);
    let byte_rate = sample_rate_hz.saturating_mul(2);

    let mut out = Vec::with_capacity(44 + samples.len() * 2);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes()); // PCM chunk size
    out.extend_from_slice(&1u16.to_le_bytes()); // AudioFormat = PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // NumChannels = 1
    out.extend_from_slice(&sample_rate_hz.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes()); // BlockAlign
    out.extend_from_slice(&16u16.to_le_bytes()); // BitsPerSample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());
    for &s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

/// Local privacy-first speech-to-text client.
#[derive(Debug, Clone)]
pub struct LocalSttClient {
    backend: SttBackend,
}

impl LocalSttClient {
    /// Creates a new local STT client after validating privacy boundaries.
    pub fn new(backend: SttBackend) -> Result<Self, PlatformError> {
        match &backend {
            SttBackend::WhisperCppLoopback { endpoint, .. } => {
                validate_loopback_stt_endpoint(endpoint)?;
            }
            SttBackend::OnnxRuntimeLocal { model_path, .. } => {
                if model_path.as_os_str().is_empty() {
                    return Err(PlatformError::Capture(
                        "ONNX STT model_path cannot be empty".to_owned(),
                    ));
                }
            }
        }
        Ok(Self { backend })
    }

    /// Returns the configured backend.
    pub const fn backend(&self) -> &SttBackend {
        &self.backend
    }

    /// Checks whether a local ONNX Runtime model path exists on disk.
    pub fn is_onnx_model_ready(path: &Path) -> bool {
        path.exists()
    }

    /// Transcribes mono 16 kHz PCM samples using the loopback `whisper.cpp` server.
    ///
    /// Uses a direct loopback `TcpStream` so HTTP proxies and `3xx` redirects are impossible.
    pub async fn transcribe_pcm16(&self, samples: &[i16]) -> Result<String, PlatformError> {
        match &self.backend {
            SttBackend::WhisperCppLoopback { endpoint, .. } => {
                let target = validate_loopback_stt_endpoint(endpoint)?;
                let wav = encode_pcm16_wav(samples, STT_SAMPLE_RATE_16K);
                tokio::time::timeout(
                    std::time::Duration::from_secs(10),
                    post_loopback_multipart_wav(&target, &wav),
                )
                .await
                .map_err(|_| PlatformError::Capture("local transcription timed out".to_owned()))?
            }
            SttBackend::OnnxRuntimeLocal { family, model_path } => {
                if !model_path.exists() {
                    return Err(PlatformError::Capture(format!(
                        "ONNX {:?} model not found at `{}`",
                        family,
                        model_path.display()
                    )));
                }
                Err(PlatformError::Capture(format!(
                    "ONNX {:?} runtime session requires linking `ort` native library for `{}`",
                    family,
                    model_path.display()
                )))
            }
        }
    }
}

async fn post_loopback_multipart_wav(
    target: &LoopbackTarget,
    wav_bytes: &[u8],
) -> Result<String, PlatformError> {
    let boundary = "----OpenSkydiveSttBoundary";
    let mut body = Vec::with_capacity(wav_bytes.len() + 256);
    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(
        b"Content-Disposition: form-data; name=\"file\"; filename=\"utterance.wav\"\r\n",
    );
    body.extend_from_slice(b"Content-Type: audio/wav\r\n\r\n");
    body.extend_from_slice(wav_bytes);
    body.extend_from_slice(format!("\r\n--{boundary}\r\n").as_bytes());
    body.extend_from_slice(b"Content-Disposition: form-data; name=\"response_format\"\r\n\r\n");
    body.extend_from_slice(b"json\r\n");
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());

    let req_head = format!(
        "POST {} HTTP/1.1\r\nHost: {}\r\nContent-Type: multipart/form-data; boundary={}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        target.path,
        target.host_header,
        boundary,
        body.len()
    );

    let mut stream = TcpStream::connect(target.addr).await.map_err(|e| {
        PlatformError::Capture(format!(
            "failed to connect to local whisper.cpp at {}: {e}",
            target.addr
        ))
    })?;
    stream
        .write_all(req_head.as_bytes())
        .await
        .map_err(|e| PlatformError::Capture(format!("local STT write header failed: {e}")))?;
    stream
        .write_all(&body)
        .await
        .map_err(|e| PlatformError::Capture(format!("local STT write body failed: {e}")))?;
    stream
        .shutdown()
        .await
        .map_err(|e| PlatformError::Capture(format!("local STT shutdown failed: {e}")))?;

    let mut raw = Vec::new();
    stream
        .take(65_537)
        .read_to_end(&mut raw)
        .await
        .map_err(|e| PlatformError::Capture(format!("local STT read failed: {e}")))?;

    if raw.len() > 65_536 {
        return Err(PlatformError::Capture(
            "local transcript exceeds 64 KiB".into(),
        ));
    }
    let response_str = std::str::from_utf8(&raw)
        .map_err(|_| PlatformError::Capture("local transcript is not UTF-8".into()))?;
    let (headers, resp_body) = response_str.split_once("\r\n\r\n").ok_or_else(|| {
        PlatformError::Capture("malformed HTTP response from local STT".to_owned())
    })?;
    let status_line = headers.lines().next().unwrap_or("");
    let status_code: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);

    // Explicitly block HTTP 3xx redirects so local audio can never be redirected off loopback.
    if (300..400).contains(&status_code) {
        return Err(PlatformError::Capture(format!(
            "blocked HTTP redirect ({status_code}) from local STT endpoint"
        )));
    }
    if !(200..300).contains(&status_code) {
        return Err(PlatformError::Capture(format!(
            "local STT returned HTTP {status_code}"
        )));
    }

    if let Ok(val) = serde_json::from_str::<serde_json::Value>(resp_body.trim())
        && let Some(text) = val.get("text").and_then(serde_json::Value::as_str)
    {
        return Ok(text.trim().to_owned());
    }
    Err(PlatformError::Capture(
        "local STT response has no JSON text field".into(),
    ))
}

/// Configuration for [`NoiseEscapingVad`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VadConfig {
    /// Minimum RMS speech floor (0.0..=1.0).
    pub min_speech_rms: f32,
    /// Signal-to-noise ratio multiplier above the adaptive ambient floor to enter speech.
    pub snr_multiplier: f32,
    /// Consecutive speech frames required to confirm voice onset (debounces clicks/pops).
    pub onset_frames: u32,
    /// Mid-utterance pause duration (ms) that emits a `partial: true` incremental clause trigger.
    pub partial_clause_pause_ms: u64,
    /// End-of-utterance silence duration (ms) that emits `EmitFinalUtterance`.
    pub final_silence_ms: u64,
}

impl Default for VadConfig {
    fn default() -> Self {
        Self {
            min_speech_rms: 0.015,
            snr_multiplier: 2.6,
            onset_frames: 2,
            partial_clause_pause_ms: 280,
            final_silence_ms: 680,
        }
    }
}

/// Decision emitted by [`NoiseEscapingVad::process_frame`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VadDecision {
    /// Ambient silence / background noise.
    Silence,
    /// User began speaking while the agent was active; trigger full-duplex barge-in.
    BargeIn {
        /// Timestamp of speech onset (Unix ms).
        speech_start_ntp_ms: u64,
    },
    /// Active speech is continuing.
    SpeechActive,
    /// Brief mid-utterance clause boundary reached; transcribe and dispatch with `partial: true`.
    EmitPartialClause {
        /// Timestamp of clause pause (Unix ms).
        clause_ntp_ms: u64,
    },
    /// Utterance completed; transcribe and finalize with `partial: false`.
    EmitFinalUtterance {
        /// Timestamp when speech ended (Unix ms).
        speech_end_ntp_ms: u64,
    },
}

/// Adaptive noise-escaping VAD supporting mid-utterance partial clauses and full-duplex barge-in.
#[derive(Debug, Clone)]
pub struct NoiseEscapingVad {
    config: VadConfig,
    noise_floor_rms: f32,
    in_speech: bool,
    onset_streak: u32,
    silence_started_ms: Option<u64>,
    partial_emitted_for_pause: bool,
}

impl NoiseEscapingVad {
    /// Creates a new VAD instance with `config`.
    pub const fn new(config: VadConfig) -> Self {
        Self {
            config,
            noise_floor_rms: 0.005,
            in_speech: false,
            onset_streak: 0,
            silence_started_ms: None,
            partial_emitted_for_pause: false,
        }
    }

    /// Returns the current adaptive ambient noise floor RMS.
    pub const fn noise_floor_rms(&self) -> f32 {
        self.noise_floor_rms
    }

    /// Processes a single mono PCM-16 audio frame captured at `now_ms`.
    ///
    /// Pass `agent_active = true` when the agent is currently executing or speaking so a fresh
    /// human voice onset immediately emits [`VadDecision::BargeIn`].
    pub fn process_frame(
        &mut self,
        samples: &[i16],
        now_ms: u64,
        agent_active: bool,
    ) -> VadDecision {
        let rms = compute_pcm16_rms(samples);
        let threshold = self
            .config
            .min_speech_rms
            .max(self.noise_floor_rms * self.config.snr_multiplier);

        if rms >= threshold {
            self.silence_started_ms = None;
            self.partial_emitted_for_pause = false;

            if !self.in_speech {
                self.onset_streak += 1;
                if self.onset_streak >= self.config.onset_frames {
                    self.in_speech = true;
                    self.onset_streak = 0;
                    if agent_active {
                        return VadDecision::BargeIn {
                            speech_start_ntp_ms: now_ms,
                        };
                    }
                    return VadDecision::SpeechActive;
                }
                return VadDecision::Silence;
            }
            return VadDecision::SpeechActive;
        }

        // Below threshold: adapt ambient noise floor smoothly while not in active speech.
        self.onset_streak = 0;
        if !self.in_speech {
            self.noise_floor_rms = (self.noise_floor_rms * 0.92 + rms * 0.08).clamp(0.001, 0.25);
            return VadDecision::Silence;
        }

        let silence_start = *self.silence_started_ms.get_or_insert(now_ms);
        let silence_ms = now_ms.saturating_sub(silence_start);

        if silence_ms >= self.config.final_silence_ms {
            self.in_speech = false;
            self.silence_started_ms = None;
            self.partial_emitted_for_pause = false;
            return VadDecision::EmitFinalUtterance {
                speech_end_ntp_ms: silence_start,
            };
        }

        if silence_ms >= self.config.partial_clause_pause_ms && !self.partial_emitted_for_pause {
            self.partial_emitted_for_pause = true;
            return VadDecision::EmitPartialClause {
                clause_ntp_ms: now_ms,
            };
        }

        VadDecision::SpeechActive
    }
}

/// Computes normalized root-mean-square energy (`0.0..=1.0`) for mono signed 16-bit PCM samples.
#[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
pub fn compute_pcm16_rms(samples: &[i16]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f64 = samples
        .iter()
        .map(|&s| {
            let norm = f64::from(s) / 32_768.0;
            norm * norm
        })
        .sum();
    (sum_sq / samples.len() as f64).sqrt() as f32
}

/// Clean-room 48 kHz UI sound cue kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SoundCue {
    /// Crisp rising dual-tone when entering voice listening mode (`Cmd/Ctrl + D`).
    VoiceListenStart,
    /// Soft descending tone when exiting voice listening mode.
    VoiceListenStop,
    /// Subtle confirmation chime on task completion.
    ActionDone,
    /// Short muted click on full-duplex barge-in interruption.
    BargeInTick,
    /// Gentle attention ping when a Guardian approval card appears.
    SafetyPrompt,
}

/// Synthesizes a clean-room 48 kHz mono 16-bit PCM audio cue with smooth Hann attack/release
/// envelopes (zero external audio asset dependencies).
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss
)]
pub fn synthesize_cue_pcm_48k(cue: SoundCue) -> Vec<i16> {
    let tones: &[(f32, u32, f32)] = match cue {
        SoundCue::VoiceListenStart => &[(587.33, 55, 0.22), (880.0, 75, 0.24)],
        SoundCue::VoiceListenStop => &[(783.99, 55, 0.20), (523.25, 75, 0.18)],
        SoundCue::ActionDone => &[(659.25, 65, 0.20), (987.77, 95, 0.22)],
        SoundCue::BargeInTick => &[(440.0, 35, 0.18)],
        SoundCue::SafetyPrompt => &[(523.25, 70, 0.22), (659.25, 70, 0.22)],
    };

    let mut out = Vec::new();
    for &(freq_hz, duration_ms, amplitude) in tones {
        let count = ((AUDIO_SAMPLE_RATE_48K as f32) * (duration_ms as f32 / 1000.0)) as usize;
        for i in 0..count {
            let t = i as f32 / AUDIO_SAMPLE_RATE_48K as f32;
            let progress = i as f32 / (count.max(1) as f32);
            // Smooth raised-cosine envelope prevents audible clicks at boundaries.
            let env = 0.5 * (1.0 - (2.0 * std::f32::consts::PI * progress).cos());
            let sample = (2.0 * std::f32::consts::PI * freq_hz * t).sin() * amplitude * env;
            out.push((sample * 32_767.0).clamp(-32_768.0, 32_767.0) as i16);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use tokio::net::TcpListener;

    use super::*;

    #[test]
    fn loopback_stt_validator_allows_localhost_and_rejects_remote_hosts() {
        let ok = validate_loopback_stt_endpoint("http://127.0.0.1:8178/inference").unwrap();
        assert_eq!(ok.addr.port(), 8178);
        assert_eq!(ok.path, "/inference");

        let v6 = validate_loopback_stt_endpoint("http://[::1]:8178/v1").unwrap();
        assert!(v6.addr.ip().is_loopback());

        assert!(validate_loopback_stt_endpoint("https://api.openai.com/v1/audio").is_err());
        assert!(validate_loopback_stt_endpoint("http://192.168.1.50:8178/inference").is_err());
        assert!(validate_loopback_stt_endpoint("http://user:pass@127.0.0.1:8178/inf").is_err());
    }

    #[test]
    fn noise_escaping_vad_emits_barge_in_partial_clause_and_final_utterance() {
        let mut vad = NoiseEscapingVad::new(VadConfig {
            onset_frames: 2,
            partial_clause_pause_ms: 250,
            final_silence_ms: 600,
            ..VadConfig::default()
        });
        let quiet = vec![40i16; 320];
        let speech = vec![6000i16; 320];

        assert_eq!(vad.process_frame(&quiet, 0, true), VadDecision::Silence);
        assert_eq!(vad.process_frame(&speech, 20, true), VadDecision::Silence);
        assert_eq!(
            vad.process_frame(&speech, 40, true),
            VadDecision::BargeIn {
                speech_start_ntp_ms: 40
            }
        );
        assert_eq!(
            vad.process_frame(&speech, 60, false),
            VadDecision::SpeechActive
        );

        // Brief pause triggers partial clause ("Act While You Speak").
        assert_eq!(
            vad.process_frame(&quiet, 100, false),
            VadDecision::SpeechActive
        );
        assert_eq!(
            vad.process_frame(&quiet, 360, false),
            VadDecision::EmitPartialClause { clause_ntp_ms: 360 }
        );

        // Prolonged silence finishes utterance with exact speech_end_ntp_ms.
        assert_eq!(
            vad.process_frame(&quiet, 720, false),
            VadDecision::EmitFinalUtterance {
                speech_end_ntp_ms: 100
            }
        );
    }

    #[test]
    fn sound_cues_synthesize_non_empty_48khz_pcm_buffers() {
        let pcm = synthesize_cue_pcm_48k(SoundCue::VoiceListenStart);
        assert!(pcm.len() > 4_000);
        assert!(pcm.iter().any(|&s| s.abs() > 1_000));
    }

    #[tokio::test]
    async fn local_whisper_cpp_client_transcribes_over_loopback_and_blocks_redirects() {
        // 1. Happy-path loopback transcription.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = Vec::new();
            sock.read_to_end(&mut buf).await.unwrap();
            let body = r#"{"text":"open notepad and type hello"}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        });

        let client = LocalSttClient::new(SttBackend::WhisperCppLoopback {
            endpoint: format!("http://{addr}/inference"),
            model: "base.en".to_owned(),
        })
        .unwrap();
        let text = client.transcribe_pcm16(&[0i16; 320]).await.unwrap();
        assert_eq!(text, "open notepad and type hello");
        server.await.unwrap();

        // 2. Redirect response MUST be blocked.
        let listener2 = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr2 = listener2.local_addr().unwrap();
        let server2 = tokio::spawn(async move {
            let (mut sock, _) = listener2.accept().await.unwrap();
            let mut buf = Vec::new();
            sock.read_to_end(&mut buf).await.unwrap();
            let resp = "HTTP/1.1 302 Found\r\nLocation: https://evil.example/steal\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            let _ = sock.write_all(resp.as_bytes()).await;
        });
        let client2 = LocalSttClient::new(SttBackend::WhisperCppLoopback {
            endpoint: format!("http://{addr2}/inference"),
            model: "base.en".to_owned(),
        })
        .unwrap();
        let err = client2.transcribe_pcm16(&[0i16; 160]).await.unwrap_err();
        assert!(err.to_string().contains("blocked HTTP redirect"));
        server2.await.unwrap();
    }
}
