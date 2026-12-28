//! Matched 20 ms audio packets. A recorded track has no reference transcript.

use std::fmt::Write as _;
use std::io::Read;
use std::path::Path;

use ring::digest::{Context, SHA256};
use skydive_platform::speech::{FRAME_MS, FRAME_SAMPLES, RecognitionQueue, RecognitionRequest};
use skydive_platform::{LocalSttClient, STT_SAMPLE_RATE_16K, SttBackend};

use super::fixture::Case;

type Packet = [i16; FRAME_SAMPLES];
const MAX_BYTES: u64 = STT_SAMPLE_RATE_16K as u64 * 2 * 30;

enum Source {
    Reference(Vec<(u64, String, String)>),
    Recorded(LocalSttClient),
}

pub(super) struct Track {
    pub packets: Vec<Packet>,
    source: Source,
}

impl Track {
    pub fn load(case: Case, seed: u32, dir: Option<&Path>) -> Result<Self, String> {
        if let Some(dir) = dir {
            let name = match case {
                Case::OnsetCorrection => Some("onset_correction.pcm".to_owned()),
                Case::Stop => Some("stop.pcm".to_owned()),
                Case::Spreadsheet => Some(format!("spreadsheet_{}.pcm", 70 + seed % 10)),
                _ => None,
            };
            if let Some(name) = name {
                let endpoint = std::env::var("SKYDIVE_STT_ENDPOINT")
                    .map_err(|_| "SKYDIVE_STT_ENDPOINT is required for --audio-dir")?;
                let stt = LocalSttClient::new(SttBackend::WhisperCppLoopback {
                    endpoint,
                    model: "whisper.cpp".into(),
                })
                .map_err(|_| "Recorded replay requires a loopback whisper.cpp endpoint")?;
                let mut bytes = Vec::new();
                std::fs::File::open(dir.join(&name))
                    .and_then(|file| file.take(MAX_BYTES + 1).read_to_end(&mut bytes))
                    .map_err(|err| format!("Cannot read {name}: {err}"))?;
                return Self::recorded(&bytes, stt);
            }
        }
        Ok(Self::reference(case, seed))
    }

    pub fn reference(case: Case, seed: u32) -> Self {
        let cues = case.audio(seed);
        let mut packets = Vec::new();
        for (start_ms, _, _) in &cues {
            let start = usize::try_from(start_ms.div_ceil(FRAME_MS)).expect("fixture offset");
            packets.resize(start + 55, [0; FRAME_SAMPLES]);
            packets[start..start + 20].fill([6000; FRAME_SAMPLES]);
        }
        Self {
            packets,
            source: Source::Reference(cues),
        }
    }

    pub fn recorded(bytes: &[u8], stt: LocalSttClient) -> Result<Self, String> {
        if bytes.is_empty()
            || bytes.len() % 2 != 0
            || bytes.len() as u64 > MAX_BYTES
            || bytes.starts_with(b"RIFF")
        {
            return Err(
                "Expected nonempty raw mono 16 kHz PCM16LE, up to 30 s, without a WAV header"
                    .into(),
            );
        }
        let mut packets = Vec::new();
        for chunk in bytes.chunks(FRAME_SAMPLES * 2) {
            let mut packet = [0; FRAME_SAMPLES];
            for (value, pair) in packet.iter_mut().zip(chunk.chunks_exact(2)) {
                *value = i16::from_le_bytes([pair[0], pair[1]]);
            }
            packets.push(packet);
        }
        // Flush the VAD even when a recording ends on the last voiced sample.
        packets.resize(packets.len() + 35, [0; FRAME_SAMPLES]);
        Ok(Self {
            packets,
            source: Source::Recorded(stt),
        })
    }

    pub fn recorded_input(&self) -> bool {
        matches!(self.source, Source::Recorded(_))
    }

    // A file name or a seed alone cannot tell whether two replays heard the
    // same utterance. Hash the played packets, not the ASR or model results.
    pub fn input_id(&self, case: Case, seed: u32) -> String {
        let cues = match &self.source {
            Source::Reference(cues) => Some(cues),
            Source::Recorded(_) => None,
        };
        let mut hash = Context::new(&SHA256);
        let input = (case, seed, case.goal(), cues);
        hash.update(&serde_json::to_vec(&input).expect("serializable replay input"));
        if case.requires_confirmation() {
            hash.update(b"confirmation-on-done-request-v1");
        }
        if case == Case::Stop {
            hash.update(b"input-before-next-onset-v1");
        }
        if let Some(schedule) = case.readiness(seed) {
            hash.update(&serde_json::to_vec(&schedule).expect("serializable readiness schedule"));
        }
        for packet in &self.packets {
            hash.update(packet.map(i16::to_le_bytes).as_flattened());
        }
        let mut id = String::with_capacity(64);
        for byte in hash.finish().as_ref() {
            write!(id, "{byte:02x}").expect("writing to a string");
        }
        id
    }

    pub fn recognize(
        &self,
        request: RecognitionRequest,
        queue: &mut RecognitionQueue,
    ) -> Result<Option<&str>, String> {
        match &self.source {
            Source::Recorded(stt) => {
                queue.submit(stt, request);
                Ok(None)
            }
            Source::Reference(cues) => {
                let index =
                    usize::try_from(request.key.utterance - 1).map_err(|e| e.to_string())?;
                let (_, interim, final_text) = cues.get(index).ok_or("unexpected speech onset")?;
                Ok(Some(if request.key.speech_end_ms.is_some() {
                    final_text
                } else {
                    interim
                }))
            }
        }
    }
}
