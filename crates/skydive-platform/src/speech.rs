//! Bounded, utterance-scoped PCM windowing and transcript reconciliation.

use tokio::task::JoinSet;

use crate::traits::PlatformError;
use crate::voice::{LocalSttClient, NoiseEscapingVad, STT_SAMPLE_RATE_16K, VadConfig, VadDecision};

pub const FRAME_SAMPLES: usize = STT_SAMPLE_RATE_16K as usize / 50;
pub const FRAME_MS: u64 = 20;
const PARTIAL_MS: u64 = 320;
const MAX_SAMPLES: usize = STT_SAMPLE_RATE_16K as usize * 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpeechRevision {
    pub utterance: u64,
    pub revision: u32,
    pub speech_end_ms: Option<u64>,
}

#[derive(Debug)]
pub struct RecognitionRequest {
    pub key: SpeechRevision,
    pub samples: Vec<i16>,
}

/// The microphone and recorded replay use the same bounded recognition queue:
/// one running request, one replaceable prefix, and no wait behind a stale partial.
#[derive(Debug, Default)]
pub struct RecognitionQueue {
    jobs: JoinSet<(SpeechRevision, Result<String, PlatformError>)>,
    pending: Option<(LocalSttClient, RecognitionRequest)>,
}

impl RecognitionQueue {
    pub fn clear(&mut self) {
        self.jobs = JoinSet::new();
        self.pending = None;
    }

    pub fn is_empty(&self) -> bool {
        self.jobs.is_empty()
    }

    pub fn submit(&mut self, stt: &LocalSttClient, request: RecognitionRequest) {
        if request.key.speech_end_ms.is_some() {
            self.clear();
        }
        if self.jobs.is_empty() {
            self.start(stt.clone(), request);
        } else {
            self.pending = Some((stt.clone(), request));
        }
    }

    fn start(&mut self, stt: LocalSttClient, request: RecognitionRequest) {
        self.jobs.spawn(async move {
            let result = stt.transcribe_pcm16(&request.samples).await;
            (request.key, result)
        });
    }

    pub async fn receive(&mut self) -> Result<(SpeechRevision, String), String> {
        let (key, text) = self
            .jobs
            .join_next()
            .await
            .ok_or("No pending recognition request")?
            .map_err(|err| format!("Speech worker failed: {err}"))?;
        let text = text.map_err(|err| err.to_string())?;
        if let Some((stt, request)) = self.pending.take() {
            self.start(stt, request);
        }
        Ok((key, text))
    }
}

#[derive(Debug)]
pub enum SpeechEvent {
    Onset { utterance: u64, start_ms: u64 },
    Recognize(RecognitionRequest),
    Noise,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Transcript {
    Preview(String),
    Final { text: String, end_ms: u64 },
    Noise,
}

/// Only an explicit, complete stop directive is a hard stop. Substrings inside
/// corrections, quotes or negations are ordinary instructions.
pub fn is_stop_directive(text: &str) -> bool {
    matches!(
        text.trim()
            .trim_end_matches(['.', '!'])
            .to_ascii_lowercase()
            .as_str(),
        "stop" | "stop now" | "cancel" | "cancel task"
    )
}

#[derive(Debug)]
pub struct SpeechStream {
    vad: NoiseEscapingVad,
    utterance: u64,
    revision: u32,
    accepted: u32,
    start_ms: u64,
    next_partial_ms: u64,
    onset: [i16; FRAME_SAMPLES],
    samples: Vec<i16>,
    preview: String,
    finalizing: bool,
    committed: bool,
}

impl Default for SpeechStream {
    fn default() -> Self {
        Self {
            vad: NoiseEscapingVad::new(VadConfig::default()),
            utterance: 0,
            revision: 0,
            accepted: 0,
            start_ms: 0,
            next_partial_ms: 0,
            onset: [0; FRAME_SAMPLES],
            samples: Vec::new(),
            preview: String::new(),
            finalizing: false,
            committed: false,
        }
    }
}

impl SpeechStream {
    /// `at_ms` is the start of this 20 ms PCM frame, not the time an ASR job completed.
    pub fn feed(
        &mut self,
        pcm: &[i16; FRAME_SAMPLES],
        at_ms: u64,
    ) -> Result<Option<SpeechEvent>, &'static str> {
        let decision = self.vad.process_frame(pcm, at_ms, true);
        if decision == VadDecision::Silence {
            self.onset = *pcm;
            return Ok(None);
        }
        if matches!(decision, VadDecision::BargeIn { .. }) {
            self.utterance += 1;
            self.start_ms = at_ms.saturating_sub(FRAME_MS);
            self.next_partial_ms = self.start_ms + PARTIAL_MS;
            self.committed = false;
            self.finalizing = false;
            self.revision = 0;
            self.accepted = 0;
            self.preview.clear();
            self.samples.clear();
            self.samples.extend_from_slice(&self.onset);
            self.samples.extend_from_slice(pcm);
            return Ok(Some(SpeechEvent::Onset {
                utterance: self.utterance,
                start_ms: self.start_ms,
            }));
        }
        if self.samples.len() + pcm.len() > MAX_SAMPLES {
            return Err("Voice instruction exceeded 30 seconds; please try a shorter instruction");
        }
        self.samples.extend_from_slice(pcm);
        let (samples, speech_end_ms) = match decision {
            VadDecision::EmitFinalUtterance { speech_end_ntp_ms } => {
                self.finalizing = true;
                if speech_end_ntp_ms.saturating_sub(self.start_ms) < 120 {
                    self.samples.clear();
                    self.committed = true;
                    return Ok(Some(SpeechEvent::Noise));
                }
                (std::mem::take(&mut self.samples), Some(speech_end_ntp_ms))
            }
            _ if at_ms + FRAME_MS >= self.next_partial_ms
                || matches!(decision, VadDecision::EmitPartialClause { .. }) =>
            {
                self.next_partial_ms = at_ms + FRAME_MS + PARTIAL_MS;
                (self.samples.clone(), None)
            }
            _ => return Ok(None),
        };
        self.revision += 1;
        Ok(Some(SpeechEvent::Recognize(RecognitionRequest {
            key: SpeechRevision {
                utterance: self.utterance,
                revision: self.revision,
                speech_end_ms,
            },
            samples,
        })))
    }

    /// An interim hypothesis replaces its predecessor, never appends to a goal.
    pub fn resolve(&mut self, key: SpeechRevision, text: &str) -> Option<Transcript> {
        if key.utterance != self.utterance
            || self.committed
            || key.revision <= self.accepted
            || key.revision > self.revision
            || self.finalizing != key.speech_end_ms.is_some()
        {
            return None;
        }
        self.accepted = key.revision;
        let text = text.trim();
        if let Some(end_ms) = key.speech_end_ms {
            self.committed = true;
            self.preview.clear();
            if text.is_empty() || matches!(text, "[BLANK_AUDIO]" | "[silence]") {
                return Some(Transcript::Noise);
            }
            return Some(Transcript::Final {
                text: text.to_owned(),
                end_ms,
            });
        }
        if text.is_empty() || text == self.preview {
            return None;
        }
        text.clone_into(&mut self.preview);
        Some(Transcript::Preview(self.preview.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn continuous_speech_revises_without_committing_and_rejects_late_finals() {
        let mut stream = SpeechStream::default();
        let mut keys = Vec::new();
        for i in 0..50 {
            if let Some(SpeechEvent::Recognize(req)) =
                stream.feed(&[8000; FRAME_SAMPLES], i * FRAME_MS).unwrap()
            {
                assert_eq!(
                    req.samples.len(),
                    (usize::try_from(i).unwrap() + 1) * FRAME_SAMPLES
                );
                keys.push(req.key);
            }
        }
        assert_eq!(keys.len(), 3);
        assert_eq!(
            stream.resolve(keys[1], "Open Notes"),
            Some(Transcript::Preview("Open Notes".into()))
        );
        assert!(stream.resolve(keys[0], "Open").is_none());
        assert!(stream.resolve(keys[2], "Open Notes").is_none());
        let mut last = None;
        for i in 50..90 {
            if let Some(SpeechEvent::Recognize(req)) =
                stream.feed(&[0; FRAME_SAMPLES], i * FRAME_MS).unwrap()
            {
                last = Some(req.key);
            }
        }
        let key = last.unwrap();
        assert_eq!(
            stream.resolve(key, "Open Calendar"),
            Some(Transcript::Final {
                text: "Open Calendar".into(),
                end_ms: 1000
            })
        );
        assert!(stream.resolve(key, "Open Calendar").is_none());
        for i in 90..92 {
            stream.feed(&[8000; FRAME_SAMPLES], i * FRAME_MS).unwrap();
        }
        assert!(stream.resolve(key, "late").is_none());
    }

    #[test]
    fn short_false_onset_does_not_create_a_final_goal() {
        let mut stream = SpeechStream::default();
        let mut noise = 0;
        for i in 0..42 {
            let level = if i < 3 { 8000 } else { 0 };
            match stream.feed(&[level; FRAME_SAMPLES], i * FRAME_MS).unwrap() {
                Some(SpeechEvent::Noise) => noise += 1,
                Some(SpeechEvent::Recognize(req)) => assert!(req.key.speech_end_ms.is_none()),
                _ => {}
            }
        }
        assert_eq!(noise, 1);
    }
}
