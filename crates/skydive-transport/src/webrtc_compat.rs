//! Feature-gated (`webrtc-compat`) adapter mapping `SkyLink v1` control JSON and `0x05 AudioOpusFrame`
//! payloads onto WebRTC `DataChannel` / RTP Opus track envelopes for browser or peer-to-peer hosts.

use bytes::Bytes;
use serde::{Deserialize, Serialize};
use skydive_proto::{AudioOpusPayload, Envelope, FrameFlags, FrameType};

use crate::error::TransportError;

/// WebRTC media / data channel label conventions for `SkyLink v1` interop.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebRtcCompatConfig {
    /// Ordered, reliable `DataChannel` label carrying `0x01 ControlJson` events.
    pub control_channel_label: String,
    /// Unordered, zero-retransmit `DataChannel` label carrying latest `0x02 ScreenFrameWebP` frames.
    pub video_channel_label: String,
    /// Opus RTP payload type (`111` by WebRTC convention, 48 kHz stereo/mono).
    pub opus_payload_type: u8,
}

impl Default for WebRtcCompatConfig {
    fn default() -> Self {
        Self {
            control_channel_label: "skylink-control".to_owned(),
            video_channel_label: "skylink-video-latest".to_owned(),
            opus_payload_type: 111,
        }
    }
}

/// Outbound WebRTC packet mapped from a `SkyLink v1` [`Envelope`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebRtcPacket {
    /// Reliable ordered `DataChannel` message (`ControlJson`).
    ControlDataChannel {
        /// Channel label.
        label: String,
        /// UTF-8 JSON payload.
        json_bytes: Bytes,
    },
    /// Unreliable latest-frame `DataChannel` message (`ScreenFrameWebP` / `CursorCropWebP`).
    MediaDataChannel {
        /// Channel label.
        label: String,
        /// Raw `SkyLink v1` encoded envelope.
        frame_bytes: Bytes,
    },
    /// 48 kHz Opus RTP packet (`0x05 AudioOpusFrame`).
    OpusRtpPacket {
        /// RTP payload type (default `111`).
        payload_type: u8,
        /// Capture timestamp in milliseconds (mapped to 48 kHz RTP clock ticks).
        rtp_timestamp_48k: u32,
        /// Raw Opus packet bytes.
        opus_packet: Bytes,
    },
}

/// Stateless adapter translating between `SkyLink v1` [`Envelope`] frames and [`WebRtcPacket`]s.
#[derive(Debug, Clone)]
pub struct WebRtcCompatAdapter {
    config: WebRtcCompatConfig,
}

impl WebRtcCompatAdapter {
    /// Creates a new WebRTC compatibility adapter.
    pub const fn new(config: WebRtcCompatConfig) -> Self {
        Self { config }
    }

    /// Converts a `SkyLink v1` [`Envelope`] into its corresponding [`WebRtcPacket`].
    pub fn envelope_to_webrtc(&self, envelope: &Envelope) -> Result<WebRtcPacket, TransportError> {
        match envelope.frame_type {
            FrameType::ControlJson => Ok(WebRtcPacket::ControlDataChannel {
                label: self.config.control_channel_label.clone(),
                json_bytes: envelope.payload.clone(),
            }),
            FrameType::AudioOpusFrame => {
                let audio = AudioOpusPayload::decode(envelope.payload.clone())?;
                #[allow(clippy::cast_possible_truncation)]
                let rtp_ts = audio.capture_ntp_ms.wrapping_mul(48) as u32;
                Ok(WebRtcPacket::OpusRtpPacket {
                    payload_type: self.config.opus_payload_type,
                    rtp_timestamp_48k: rtp_ts,
                    opus_packet: audio.opus_packet,
                })
            }
            _ => Ok(WebRtcPacket::MediaDataChannel {
                label: self.config.video_channel_label.clone(),
                frame_bytes: envelope.encode()?,
            }),
        }
    }

    /// Converts an inbound [`WebRtcPacket`] back into a `SkyLink v1` [`Envelope`].
    pub fn webrtc_to_envelope(&self, packet: WebRtcPacket) -> Result<Envelope, TransportError> {
        match packet {
            WebRtcPacket::ControlDataChannel { json_bytes, .. } => Ok(Envelope::new(
                FrameType::ControlJson,
                FrameFlags::PRIORITY,
                json_bytes,
            )?),
            WebRtcPacket::MediaDataChannel { frame_bytes, .. } => {
                Ok(Envelope::decode(frame_bytes)?)
            }
            WebRtcPacket::OpusRtpPacket {
                rtp_timestamp_48k,
                opus_packet,
                ..
            } => {
                let payload = AudioOpusPayload {
                    capture_ntp_ms: u64::from(rtp_timestamp_48k) / 48,
                    opus_packet,
                };
                Ok(Envelope::new(
                    FrameType::AudioOpusFrame,
                    FrameFlags::NONE,
                    payload.encode(),
                )?)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn webrtc_compat_roundtrips_opus_audio_and_control_envelopes() {
        let adapter = WebRtcCompatAdapter::new(WebRtcCompatConfig::default());
        let audio = AudioOpusPayload {
            capture_ntp_ms: 1_200,
            opus_packet: Bytes::from_static(b"\xFC\x01\x02\x03"),
        };
        let env =
            Envelope::new(FrameType::AudioOpusFrame, FrameFlags::NONE, audio.encode()).unwrap();
        let pkt = adapter.envelope_to_webrtc(&env).unwrap();
        assert!(matches!(
            pkt,
            WebRtcPacket::OpusRtpPacket {
                payload_type: 111,
                rtp_timestamp_48k: 57_600,
                ..
            }
        ));
        let back = adapter.webrtc_to_envelope(pkt).unwrap();
        assert_eq!(back.frame_type, FrameType::AudioOpusFrame);
        let decoded = AudioOpusPayload::decode(back.payload).unwrap();
        assert_eq!(decoded.capture_ntp_ms, 1_200);
        assert_eq!(decoded.opus_packet, Bytes::from_static(b"\xFC\x01\x02\x03"));
    }
}
