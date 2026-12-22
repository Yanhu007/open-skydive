//! Opt-in local audio. The device thread owns the stream; the audio callback never
//! waits for recognition, a model, or an IPC receiver.

use std::sync::Mutex;
use std::time::Duration;

use cpal::traits::{DeviceTrait as _, HostTrait as _, StreamTrait as _};
use cpal::{FromSample, SampleFormat, SizedSample, Stream, StreamConfig};
use skydive_copilot::CopilotResponsesClient;
use skydive_desktop::{DesktopTasks, DesktopUiEvent};
use skydive_platform::speech::{
    FRAME_SAMPLES, RecognitionRequest, SpeechEvent, SpeechStream, Transcript,
};
use skydive_platform::{
    LocalSttClient, STT_SAMPLE_RATE_16K, SttBackend, current_unix_ms, redact_secrets,
    validate_loopback_stt_endpoint,
};
use tauri::{AppHandle, Emitter as _, Manager as _};
use tokio::runtime::Handle;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinSet;

use super::UI_EVENT_NAME;

type Packet = [i16; FRAME_SAMPLES];

pub struct Microphone {
    runtime: Handle,
    client: Option<CopilotResponsesClient>,
    stop: Mutex<Option<watch::Sender<bool>>>,
}

impl Microphone {
    pub fn new(runtime: Handle, client: Option<CopilotResponsesClient>) -> Self {
        Self {
            runtime,
            client,
            stop: Mutex::new(None),
        }
    }

    pub fn toggle(&self, app: &AppHandle) -> Result<(), String> {
        let tasks = app.state::<DesktopTasks>();
        let mut stop = self
            .stop
            .lock()
            .map_err(|_| "Microphone lock unavailable")?;
        if let Some(tx) = stop.as_ref()
            && !tx.is_closed()
        {
            tasks.invalidate_speech();
            tx.send_replace(true);
            return Ok(());
        }
        tasks.check_available()?;
        let endpoint = std::env::var("SKYDIVE_STT_ENDPOINT")
            .map_err(|_| "Configure a loopback SKYDIVE_STT_ENDPOINT to enable voice")?;
        let target = validate_loopback_stt_endpoint(&endpoint)
            .map_err(|_| "Voice requires a local HTTP whisper.cpp endpoint")?;
        let stt = LocalSttClient::new(SttBackend::WhisperCppLoopback {
            endpoint,
            model: "whisper.cpp".into(),
        })
        .map_err(|e| e.to_string())?;
        let (tx, mut rx) = watch::channel(false);
        let app = app.clone();
        let handle = self.runtime.clone();
        let client = self.client.clone();
        std::thread::Builder::new()
            .name("desktop-microphone".into())
            .spawn(move || {
                let result = (|| {
                    std::net::TcpStream::connect_timeout(&target.addr, Duration::from_secs(1))
                        .map_err(|_| "Local whisper.cpp server is unavailable".to_owned())?;
                    if *rx.borrow() {
                        return Ok(());
                    }
                    let (audio, packets) = mpsc::channel(16);
                    let (errors, error) = mpsc::channel(1);
                    let stream = open_stream(audio, errors)?;
                    if *rx.borrow() {
                        return Ok(());
                    }
                    stream
                        .play()
                        .map_err(|e| format!("Microphone start failed: {e}"))?;
                    app.emit(
                        UI_EVENT_NAME,
                        DesktopUiEvent::VoiceModeToggled { listening: true },
                    )
                    .map_err(|e| e.to_string())?;
                    handle.block_on(listen(
                        &app.state::<DesktopTasks>(),
                        |event| {
                            let _ = app.emit(UI_EVENT_NAME, event);
                        },
                        stt,
                        client,
                        packets,
                        error,
                        &mut rx,
                    ))
                })();
                let _ = app.emit(
                    UI_EVENT_NAME,
                    DesktopUiEvent::VoiceModeToggled { listening: false },
                );
                if let Err(message) = result {
                    let _ = app.emit(UI_EVENT_NAME, DesktopUiEvent::VoiceError { message });
                }
            })
            .map_err(|e| e.to_string())?;
        *stop = Some(tx);
        Ok(())
    }

    pub fn stop(&self) {
        if let Ok(guard) = self.stop.lock()
            && let Some(tx) = guard.as_ref()
        {
            tx.send_replace(true);
        }
    }
}

fn open_stream(
    audio: mpsc::Sender<Packet>,
    errors: mpsc::Sender<String>,
) -> Result<Stream, String> {
    let device = cpal::default_host()
        .default_input_device()
        .ok_or("No microphone available")?;
    let supported = device.default_input_config().map_err(|e| e.to_string())?;
    let config = supported.config();
    match supported.sample_format() {
        SampleFormat::F32 => build_stream::<f32>(&device, &config, audio, errors),
        SampleFormat::I16 => build_stream::<i16>(&device, &config, audio, errors),
        SampleFormat::U16 => build_stream::<u16>(&device, &config, audio, errors),
        SampleFormat::I32 => build_stream::<i32>(&device, &config, audio, errors),
        format => Err(format!("Unsupported microphone format: {format:?}")),
    }
}

fn build_stream<T: SizedSample>(
    device: &cpal::Device,
    config: &StreamConfig,
    audio: mpsc::Sender<Packet>,
    errors: mpsc::Sender<String>,
) -> Result<Stream, String>
where
    f32: FromSample<T>,
{
    let channels = usize::from(config.channels);
    let channel_count = f32::from(config.channels);
    let rate = config.sample_rate.0;
    if channels == 0 || rate < STT_SAMPLE_RATE_16K {
        return Err("Microphone requires at least 16 kHz input".into());
    }
    let mut resampler = Mono16k::default();
    let overrun = errors.clone();
    device
        .build_input_stream(
            config,
            move |data: &[T], _| {
                for frame in data.chunks_exact(channels) {
                    let mono =
                        frame.iter().map(|s| s.to_sample::<f32>()).sum::<f32>() / channel_count;
                    if let Some(packet) = resampler.push(mono, rate)
                        && audio.try_send(packet).is_err()
                    {
                        // Never act on an utterance with a missing chunk (e.g. a dropped negation).
                        let _ = overrun.try_send("Microphone overrun; voice stopped".into());
                        return;
                    }
                }
            },
            move |err| {
                let _ = errors.try_send(format!("Microphone disconnected: {err}"));
            },
            None,
        )
        .map_err(|err| format!("Microphone unavailable; check audio permissions: {err}"))
}

struct Mono16k {
    packet: Packet,
    used: usize,
    phase: u32,
    sum: f32,
    count: u16,
}

impl Default for Mono16k {
    fn default() -> Self {
        Self {
            packet: [0; FRAME_SAMPLES],
            used: 0,
            phase: 0,
            sum: 0.0,
            count: 0,
        }
    }
}

impl Mono16k {
    fn push(&mut self, sample: f32, rate: u32) -> Option<Packet> {
        self.sum += sample;
        self.count += 1;
        self.phase += STT_SAMPLE_RATE_16K;
        if self.phase < rate {
            return None;
        }
        self.phase -= rate;
        self.packet[self.used] =
            i16::from_sample_((self.sum / f32::from(self.count)).clamp(-1.0, 1.0));
        self.sum = 0.0;
        self.count = 0;
        self.used += 1;
        if self.used < FRAME_SAMPLES {
            return None;
        }
        self.used = 0;
        Some(self.packet)
    }
}

async fn capture_anchor() -> Result<skydive_proto::ContextFrame, &'static str> {
    let tag = skydive_platform::SyntheticEventTag::for_current_process();
    let (capture, a11y, _, mapper) =
        super::build_native_executor_deps(tag).ok_or("no native display")?;
    let display = mapper.display(0).copied().ok_or("no primary display")?;
    skydive_platform::speech_onset_preview(capture, a11y, display)
        .await
        .map_err(|_| "onset capture unavailable")
}

type Anchors = JoinSet<Result<skydive_proto::ContextFrame, &'static str>>;

fn take_anchor(anchors: &mut Anchors) -> Option<skydive_proto::ContextFrame> {
    match anchors.try_join_next() {
        Some(Ok(Ok(frame))) => Some(frame),
        Some(_) => {
            tracing::warn!("speech onset frame unavailable");
            None
        }
        None => None,
    }
}

async fn listen(
    tasks: &DesktopTasks,
    emit: impl Fn(DesktopUiEvent),
    stt: LocalSttClient,
    client: Option<CopilotResponsesClient>,
    mut packets: mpsc::Receiver<Packet>,
    mut error: mpsc::Receiver<String>,
    stop: &mut watch::Receiver<bool>,
) -> Result<(), String> {
    let mut speech = SpeechStream::default();
    let mut jobs: JoinSet<(
        skydive_platform::speech::SpeechRevision,
        Result<String, skydive_platform::PlatformError>,
    )> = JoinSet::new();
    let mut prewarm = JoinSet::new();
    let mut anchors = JoinSet::new();
    let mut pending: Option<RecognitionRequest> = None;
    let mut target = None;
    let mut clock = current_unix_ms();
    loop {
        tokio::select! {
            biased;
            _ = stop.changed() => return Ok(()),
            fault = error.recv() => return Err(fault.unwrap_or_else(|| "Microphone closed".into())),
            packet = packets.recv() => {
                let pcm = packet.ok_or("Microphone stopped sending audio")?;
                let event = speech.feed(&pcm, clock)?;
                clock += 20;
                match event {
                    Some(SpeechEvent::Onset { start_ms, .. }) => {
                        jobs.abort_all();
                        anchors = JoinSet::new();
                        pending = None;
                        target = tasks.speech_onset(start_ms)?;
                        if client.is_some() && target.is_some() && tasks.active_id().is_none() {
                            anchors.spawn(capture_anchor());
                        }
                        if let Some(client) = client.clone() && prewarm.is_empty() {
                            prewarm.spawn(async move { client.prewarm_ws().await });
                        }
                    }
                    Some(SpeechEvent::Recognize(request)) if target.is_some() => {
                        if request.key.speech_end_ms.is_some() {
                            jobs.abort_all();
                        }
                        pending = Some(request);
                    }
                    Some(SpeechEvent::Noise) => {
                        jobs.abort_all();
                        anchors = JoinSet::new();
                        pending = None;
                        if let Some(t) = target.take() {
                            tasks.finish_speech(t, None)?;
                        }
                    }
                    _ => {}
                }
            }
            Some(result) = jobs.join_next(), if !jobs.is_empty() => {
                match result {
                    Err(e) if e.is_cancelled() => {}
                    Err(e) => return Err(format!("Speech worker failed: {e}")),
                    Ok((key, result)) => {
                        if let Some(t) = &target && tasks.speech_is_current(t) {
                            let text: String = result.map_err(|e: skydive_platform::PlatformError| e.to_string())?;
                            if let Some(transcript) = speech.resolve(key, &text) {
                                match transcript {
                                    Transcript::Preview(text) => {
                                        let text = redact_secrets(&text).chars().take(160).collect();
                                        emit(DesktopUiEvent::VoicePreview { text });
                                    }
                                    Transcript::Final { text, end_ms } => {
                                        if let Some(mut t) = target.take() {
                                            t.onset = take_anchor(&mut anchors);
                                            anchors = JoinSet::new();
                                            tasks.finish_speech(t, Some((text, end_ms)))?;
                                        }
                                    }
                                    Transcript::Noise => {
                                        anchors = JoinSet::new();
                                        if let Some(t) = target.take() {
                                            tasks.finish_speech(t, None)?;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            Some(result) = prewarm.join_next(), if !prewarm.is_empty() => {
                if !matches!(result, Ok(Ok(_))) {
                    tracing::warn!("Speech prewarm unavailable; normal request transport will retry");
                }
            }
        }
        if jobs.is_empty()
            && let Some(request) = pending.take()
        {
            let recognizer = stt.clone();
            jobs.spawn(async move {
                let result = recognizer.transcribe_pcm16(&request.samples).await;
                (request.key, result)
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resampling_preserves_frame_cadence_across_fractional_rates() {
        for rate in [16_000, 44_100, 48_000] {
            let mut sampler = Mono16k::default();
            let packets: Vec<_> = (0..rate).filter_map(|_| sampler.push(0.25, rate)).collect();
            assert_eq!(packets.len(), 50);
            assert!(packets.iter().flatten().all(|s| *s == 8192));
        }
    }

    #[tokio::test]
    async fn loopback_speech_previews_then_submits_only_the_corrected_final() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let stt = LocalSttClient::new(SttBackend::WhisperCppLoopback {
            endpoint: format!("http://{}/inference", server.local_addr().unwrap()),
            model: "test".into(),
        })
        .unwrap();
        let mock = tokio::spawn(async move {
            loop {
                let (mut socket, _) = server.accept().await.unwrap();
                let mut body = Vec::new();
                socket.read_to_end(&mut body).await.unwrap();
                let text = if body.len() < 26_000 {
                    "Click"
                } else {
                    "Press Tab instead"
                };
                let reply =
                    format!("HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{{\"text\":\"{text}\"}}");
                let _ = socket.write_all(reply.as_bytes()).await;
            }
        });
        let (tasks, mut goals) = DesktopTasks::new(None);
        let (tx, rx) = mpsc::channel(16);
        let (_error, error) = mpsc::channel(1);
        let (stop, mut stopped) = watch::channel(false);
        let (ui, mut events) = mpsc::unbounded_channel();
        let worker = tokio::spawn(async move {
            listen(
                &tasks,
                |e| ui.send(e).unwrap(),
                stt,
                None,
                rx,
                error,
                &mut stopped,
            )
            .await
        });
        tokio::time::timeout(Duration::from_secs(3), async {
                for _ in 0..16 { tx.send([7000; FRAME_SAMPLES]).await.unwrap(); }
                assert!(matches!(events.recv().await, Some(DesktopUiEvent::VoicePreview { text }) if text == "Click"));
                assert!(goals.try_recv().is_err());
                for _ in 0..35 { tx.send([0; FRAME_SAMPLES]).await.unwrap(); }
                let goal = goals.recv().await.unwrap();
                assert_eq!(goal.text, "Press Tab instead");
                stop.send_replace(true);
                worker.await.unwrap().unwrap();
                assert!(goals.try_recv().is_err());
            }).await.unwrap();
        mock.abort();
    }
}
