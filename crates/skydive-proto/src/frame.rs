//! `SkyLink v1` 8-byte binary multiplexing envelope and structured media payload codecs.

use bytes::{Buf, BufMut, Bytes, BytesMut};
use thiserror::Error;

/// Leading magic byte (`'S'`) for `SkyLink v1` binary frames.
pub const SKYLINK_MAGIC: u8 = 0x53;

/// Protocol version byte for `SkyLink v1`.
pub const SKYLINK_VERSION: u8 = 0x01;

/// Fixed binary header length in bytes.
pub const ENVELOPE_HEADER_LEN: usize = 8;

/// Maximum allowed payload size (16 MiB).
pub const MAX_PAYLOAD_LEN: usize = 16 * 1024 * 1024;

/// Maximum allowed `ControlJson` payload size (64 KiB).
pub const MAX_CONTROL_JSON_LEN: usize = 64 * 1024;

/// Fixed header length inside a `ScreenFrameWebP` payload (legacy header without generation).
pub const SCREEN_FRAME_HEADER_LEN: usize = 8 + 2 + 2 + 2 + 32;

/// Extended header length inside a `ScreenFrameWebP` payload when `FrameFlags::HAS_FRAME_GENERATION` is set.
pub const SCREEN_FRAME_HEADER_WITH_GEN_LEN: usize = SCREEN_FRAME_HEADER_LEN + 8;

/// Fixed header length inside a `CursorCropWebP` payload.
pub const CURSOR_CROP_HEADER_LEN: usize = 8 + 2 + 2 + 2;

/// Fixed length of a `SharedMemoryDescriptor` payload.
pub const SHM_DESCRIPTOR_LEN: usize = 8 + 4 + 4;

/// Fixed header length inside an `AudioOpusFrame` payload.
pub const AUDIO_OPUS_HEADER_LEN: usize = 8;

/// Multiplexed frame type discriminants.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum FrameType {
    /// UTF-8 JSON `ClientEvent` or `ServerEvent` (`<= 64 KiB`).
    ControlJson = 0x01,
    /// Full-display WebP frame with `16x16` dirty-tile bitmask.
    ScreenFrameWebP = 0x02,
    /// Native-resolution `2x` cursor crop WebP frame.
    CursorCropWebP = 0x03,
    /// Local Sidecar shared-memory ring-buffer slot descriptor.
    SharedMemoryDescriptor = 0x04,
    /// Reserved Phase 2 48 kHz Opus voice packet.
    AudioOpusFrame = 0x05,
    /// Bounded temporal preview preceding its current screen; never a grounding frame.
    ContextFrameWebP = 0x06,
}

impl TryFrom<u8> for FrameType {
    type Error = FrameCodecError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0x01 => Ok(Self::ControlJson),
            0x02 => Ok(Self::ScreenFrameWebP),
            0x03 => Ok(Self::CursorCropWebP),
            0x04 => Ok(Self::SharedMemoryDescriptor),
            0x05 => Ok(Self::AudioOpusFrame),
            0x06 => Ok(Self::ContextFrameWebP),
            other => Err(FrameCodecError::UnknownFrameType(other)),
        }
    }
}

/// Bitflags carried in byte 3 of the `SkyLink v1` header.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FrameFlags(u8);

impl FrameFlags {
    /// No flags set.
    pub const NONE: Self = Self(0x00);
    /// Indicates a keyframe / full-screen refresh.
    pub const KEYFRAME: Self = Self(0x01);
    /// Indicates high-priority control/steering traffic.
    pub const PRIORITY: Self = Self(0x02);
    /// Indicates a `ScreenFrameWebP` payload carries an 8-byte `frame_generation` prefix after `dirty_grid_256bit`.
    pub const HAS_FRAME_GENERATION: Self = Self(0x04);
    /// `ContextFrameWebP` recorded when the current utterance began.
    pub const SPEECH_ONSET: Self = Self(0x08);

    /// Wraps a raw byte.
    pub const fn from_bits(bits: u8) -> Self {
        Self(bits)
    }

    /// Returns the raw flag byte.
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// Returns `true` if all bits in `other` are set.
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    /// Combines two flag sets.
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

/// A single `SkyLink v1` multiplexed binary frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Envelope {
    /// Multiplexed frame kind.
    pub frame_type: FrameType,
    /// Frame flags.
    pub flags: FrameFlags,
    /// Raw payload bytes.
    pub payload: Bytes,
}

impl Envelope {
    /// Constructs a new `SkyLink v1` envelope after validating payload size limits.
    pub fn new(
        frame_type: FrameType,
        flags: FrameFlags,
        payload: impl Into<Bytes>,
    ) -> Result<Self, FrameCodecError> {
        let payload = payload.into();
        validate_payload_len(frame_type, payload.len())?;
        Ok(Self {
            frame_type,
            flags,
            payload,
        })
    }

    /// Encodes this envelope into a newly allocated `Bytes` buffer.
    pub fn encode(&self) -> Result<Bytes, FrameCodecError> {
        let mut buf = BytesMut::with_capacity(ENVELOPE_HEADER_LEN + self.payload.len());
        self.encode_into(&mut buf)?;
        Ok(buf.freeze())
    }

    /// Encodes this envelope directly into `dst`.
    pub fn encode_into(&self, dst: &mut BytesMut) -> Result<(), FrameCodecError> {
        validate_payload_len(self.frame_type, self.payload.len())?;
        let payload_len = u32::try_from(self.payload.len())
            .map_err(|_| FrameCodecError::PayloadTooLarge(self.payload.len()))?;
        dst.reserve(ENVELOPE_HEADER_LEN + self.payload.len());
        dst.put_u8(SKYLINK_MAGIC);
        dst.put_u8(SKYLINK_VERSION);
        dst.put_u8(self.frame_type as u8);
        dst.put_u8(self.flags.bits());
        dst.put_u32_le(payload_len);
        dst.put_slice(&self.payload);
        Ok(())
    }

    /// Decodes a complete envelope from a single byte slice (e.g., one WebSocket binary message).
    pub fn decode(mut src: Bytes) -> Result<Self, FrameCodecError> {
        if src.len() < ENVELOPE_HEADER_LEN {
            return Err(FrameCodecError::Truncated {
                expected: ENVELOPE_HEADER_LEN,
                actual: src.len(),
            });
        }
        let (frame_type, flags, payload_len) = parse_header(&src[..ENVELOPE_HEADER_LEN])?;
        src.advance(ENVELOPE_HEADER_LEN);
        if src.len() != payload_len {
            return Err(FrameCodecError::Truncated {
                expected: payload_len,
                actual: src.len(),
            });
        }
        Ok(Self {
            frame_type,
            flags,
            payload: src,
        })
    }

    /// Attempts to decode one frame from a streaming `BytesMut` buffer (e.g., UDS / `NamedPipe`).
    ///
    /// Returns `Ok(None)` if more bytes are needed without consuming partial input.
    pub fn try_decode_from_buf(src: &mut BytesMut) -> Result<Option<Self>, FrameCodecError> {
        if src.len() < ENVELOPE_HEADER_LEN {
            return Ok(None);
        }
        let (frame_type, flags, payload_len) = parse_header(&src[..ENVELOPE_HEADER_LEN])?;
        let total_len = ENVELOPE_HEADER_LEN + payload_len;
        if src.len() < total_len {
            return Ok(None);
        }
        src.advance(ENVELOPE_HEADER_LEN);
        let payload = src.split_to(payload_len).freeze();
        Ok(Some(Self {
            frame_type,
            flags,
            payload,
        }))
    }
}

/// Decoded payload of a `ScreenFrameWebP` (`0x02`) frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenFramePayload {
    /// Capture timestamp in milliseconds.
    pub capture_ntp_ms: u64,
    /// Display identifier.
    pub display_id: u16,
    /// Frame width in pixels.
    pub width: u16,
    /// Frame height in pixels.
    pub height: u16,
    /// 256-bit `16x16` dirty-tile bitmask.
    pub dirty_grid_256bit: [u8; 32],
    /// Monotonic display/topology frame generation (`DisplayFrameFence`; `0` = legacy/unversioned).
    pub frame_generation: u64,
    /// Encoded WebP image bytes.
    pub webp_bytes: Bytes,
}

/// One onset anchor and up to two intermediate motion samples per observation.
pub const MAX_CONTEXT_FRAMES: usize = 3;

/// Local thumbnail retention and the useful age of motion previews.
pub const MOTION_HORIZON_MS: u64 = 3_000;
/// Maximum age of a visual tracking or cue reference, including inference.
pub const MAX_TRACK_AGE_MS: u64 = 8_000;

#[derive(Debug, Clone)]
pub struct ContextFrame {
    pub frame: ScreenFramePayload,
    pub speech_onset: bool,
}

impl ScreenFramePayload {
    /// Serializes into raw payload bytes without the optional `frame_generation` extension
    /// (preserving legacy 46-byte wire compatibility when `frame_generation == 0`).
    pub fn encode(&self) -> Bytes {
        self.encode_with_flags().1
    }

    /// Serializes into `(FrameFlags, payload_bytes)`, setting `FrameFlags::HAS_FRAME_GENERATION`
    /// whenever `self.frame_generation > 0`.
    pub fn encode_with_flags(&self) -> (FrameFlags, Bytes) {
        let has_gen = self.frame_generation > 0;
        let header_len = if has_gen {
            SCREEN_FRAME_HEADER_WITH_GEN_LEN
        } else {
            SCREEN_FRAME_HEADER_LEN
        };
        let mut buf = BytesMut::with_capacity(header_len + self.webp_bytes.len());
        buf.put_u64_le(self.capture_ntp_ms);
        buf.put_u16_le(self.display_id);
        buf.put_u16_le(self.width);
        buf.put_u16_le(self.height);
        buf.put_slice(&self.dirty_grid_256bit);
        let flags = if has_gen {
            buf.put_u64_le(self.frame_generation);
            FrameFlags::KEYFRAME.union(FrameFlags::HAS_FRAME_GENERATION)
        } else {
            FrameFlags::KEYFRAME
        };
        buf.put_slice(&self.webp_bytes);
        (flags, buf.freeze())
    }

    /// Deserializes from raw payload bytes assuming the legacy 46-byte header (`frame_generation = 0`).
    pub fn decode(src: Bytes) -> Result<Self, FrameCodecError> {
        Self::decode_with_flags(src, FrameFlags::NONE)
    }

    /// Deserializes from raw payload bytes using envelope `flags` to detect the `frame_generation` extension.
    pub fn decode_with_flags(mut src: Bytes, flags: FrameFlags) -> Result<Self, FrameCodecError> {
        let has_gen = flags.contains(FrameFlags::HAS_FRAME_GENERATION);
        let expected_header = if has_gen {
            SCREEN_FRAME_HEADER_WITH_GEN_LEN
        } else {
            SCREEN_FRAME_HEADER_LEN
        };
        if src.len() < expected_header {
            return Err(FrameCodecError::Truncated {
                expected: expected_header,
                actual: src.len(),
            });
        }
        let capture_ntp_ms = src.get_u64_le();
        let display_id = src.get_u16_le();
        let width = src.get_u16_le();
        let height = src.get_u16_le();
        let mut dirty_grid_256bit = [0u8; 32];
        src.copy_to_slice(&mut dirty_grid_256bit);
        let frame_generation = if has_gen { src.get_u64_le() } else { 0 };
        Ok(Self {
            capture_ntp_ms,
            display_id,
            width,
            height,
            dirty_grid_256bit,
            frame_generation,
            webp_bytes: src,
        })
    }
}

/// Decoded payload of a `CursorCropWebP` (`0x03`) frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CursorCropPayload {
    /// Capture timestamp in milliseconds.
    pub capture_ntp_ms: u64,
    /// Crop center X in normalized or display coordinates.
    pub center_x: u16,
    /// Crop center Y in normalized or display coordinates.
    pub center_y: u16,
    /// Square crop edge length in pixels (e.g. `256`).
    pub crop_px: u16,
    /// Encoded WebP crop bytes.
    pub webp_bytes: Bytes,
}

impl CursorCropPayload {
    /// Serializes into raw payload bytes.
    pub fn encode(&self) -> Bytes {
        let mut buf = BytesMut::with_capacity(CURSOR_CROP_HEADER_LEN + self.webp_bytes.len());
        buf.put_u64_le(self.capture_ntp_ms);
        buf.put_u16_le(self.center_x);
        buf.put_u16_le(self.center_y);
        buf.put_u16_le(self.crop_px);
        buf.put_slice(&self.webp_bytes);
        buf.freeze()
    }

    /// Deserializes from raw payload bytes.
    pub fn decode(mut src: Bytes) -> Result<Self, FrameCodecError> {
        if src.len() < CURSOR_CROP_HEADER_LEN {
            return Err(FrameCodecError::Truncated {
                expected: CURSOR_CROP_HEADER_LEN,
                actual: src.len(),
            });
        }
        let capture_ntp_ms = src.get_u64_le();
        let center_x = src.get_u16_le();
        let center_y = src.get_u16_le();
        let crop_px = src.get_u16_le();
        Ok(Self {
            capture_ntp_ms,
            center_x,
            center_y,
            crop_px,
            webp_bytes: src,
        })
    }
}

/// Decoded payload of a `SharedMemoryDescriptor` (`0x04`) frame (Local Sidecar mode).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SharedMemoryDescriptorPayload {
    /// Monotonic generation counter to guard against slot reuse races.
    pub slot_generation: u64,
    /// Index inside the pre-mapped shared-memory ring buffer.
    pub ring_slot_index: u32,
    /// Valid byte length written into the slot.
    pub byte_len: u32,
}

impl SharedMemoryDescriptorPayload {
    /// Serializes into raw payload bytes.
    pub fn encode(self) -> Bytes {
        let mut buf = BytesMut::with_capacity(SHM_DESCRIPTOR_LEN);
        buf.put_u64_le(self.slot_generation);
        buf.put_u32_le(self.ring_slot_index);
        buf.put_u32_le(self.byte_len);
        buf.freeze()
    }

    /// Deserializes from raw payload bytes.
    pub fn decode(mut src: Bytes) -> Result<Self, FrameCodecError> {
        if src.len() != SHM_DESCRIPTOR_LEN {
            return Err(FrameCodecError::Truncated {
                expected: SHM_DESCRIPTOR_LEN,
                actual: src.len(),
            });
        }
        Ok(Self {
            slot_generation: src.get_u64_le(),
            ring_slot_index: src.get_u32_le(),
            byte_len: src.get_u32_le(),
        })
    }
}

/// Decoded payload of an `AudioOpusFrame` (`0x05`) frame (Phase 2 Voice).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioOpusPayload {
    /// Capture timestamp in milliseconds.
    pub capture_ntp_ms: u64,
    /// Raw 48 kHz Opus packet bytes.
    pub opus_packet: Bytes,
}

impl AudioOpusPayload {
    /// Serializes into raw payload bytes.
    pub fn encode(&self) -> Bytes {
        let mut buf = BytesMut::with_capacity(AUDIO_OPUS_HEADER_LEN + self.opus_packet.len());
        buf.put_u64_le(self.capture_ntp_ms);
        buf.put_slice(&self.opus_packet);
        buf.freeze()
    }

    /// Deserializes from raw payload bytes.
    pub fn decode(mut src: Bytes) -> Result<Self, FrameCodecError> {
        if src.len() < AUDIO_OPUS_HEADER_LEN {
            return Err(FrameCodecError::Truncated {
                expected: AUDIO_OPUS_HEADER_LEN,
                actual: src.len(),
            });
        }
        let capture_ntp_ms = src.get_u64_le();
        Ok(Self {
            capture_ntp_ms,
            opus_packet: src,
        })
    }
}

/// Errors returned while encoding or decoding `SkyLink v1` binary frames.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum FrameCodecError {
    /// First header byte did not equal `SKYLINK_MAGIC` (`0x53`).
    #[error("invalid SkyLink magic byte: 0x{0:02X}")]
    InvalidMagic(u8),
    /// Version byte did not equal `SKYLINK_VERSION` (`0x01`).
    #[error("unsupported SkyLink version: {0}")]
    UnsupportedVersion(u8),
    /// Frame type byte is not defined in `SkyLink v1`.
    #[error("unknown SkyLink frame type: 0x{0:02X}")]
    UnknownFrameType(u8),
    /// Payload exceeded the configured frame limit.
    #[error("SkyLink payload too large: {0} bytes")]
    PayloadTooLarge(usize),
    /// Buffer did not contain the expected number of bytes.
    #[error("truncated SkyLink frame: expected {expected} bytes, got {actual}")]
    Truncated {
        /// Minimum or exact expected byte count.
        expected: usize,
        /// Actual byte count received.
        actual: usize,
    },
}

fn validate_payload_len(frame_type: FrameType, len: usize) -> Result<(), FrameCodecError> {
    let limit = match frame_type {
        FrameType::ControlJson => MAX_CONTROL_JSON_LEN,
        FrameType::ContextFrameWebP => 1024 * 1024,
        _ => MAX_PAYLOAD_LEN,
    };
    if len > limit {
        return Err(FrameCodecError::PayloadTooLarge(len));
    }
    Ok(())
}

fn parse_header(header: &[u8]) -> Result<(FrameType, FrameFlags, usize), FrameCodecError> {
    if header[0] != SKYLINK_MAGIC {
        return Err(FrameCodecError::InvalidMagic(header[0]));
    }
    if header[1] != SKYLINK_VERSION {
        return Err(FrameCodecError::UnsupportedVersion(header[1]));
    }
    let frame_type = FrameType::try_from(header[2])?;
    let flags = FrameFlags::from_bits(header[3]);
    let payload_len = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
    validate_payload_len(frame_type, payload_len)?;
    Ok((frame_type, flags, payload_len))
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn streaming_decoder_handles_split_and_coalesced_frames() {
        let e1 = Envelope::new(
            FrameType::ControlJson,
            FrameFlags::PRIORITY,
            Bytes::from_static(br#"{"type":"session.pause"}"#),
        )
        .unwrap();
        let e2 = Envelope::new(
            FrameType::SharedMemoryDescriptor,
            FrameFlags::NONE,
            SharedMemoryDescriptorPayload {
                slot_generation: 42,
                ring_slot_index: 3,
                byte_len: 128_000,
            }
            .encode(),
        )
        .unwrap();

        let b1 = e1.encode().unwrap();
        let b2 = e2.encode().unwrap();

        let mut stream_buf = BytesMut::new();
        stream_buf.extend_from_slice(&b1[..5]);
        assert_eq!(
            Envelope::try_decode_from_buf(&mut stream_buf).unwrap(),
            None
        );

        stream_buf.extend_from_slice(&b1[5..]);
        stream_buf.extend_from_slice(&b2);

        let d1 = Envelope::try_decode_from_buf(&mut stream_buf)
            .unwrap()
            .unwrap();
        let d2 = Envelope::try_decode_from_buf(&mut stream_buf)
            .unwrap()
            .unwrap();
        assert_eq!(d1, e1);
        assert_eq!(d2, e2);
        assert!(stream_buf.is_empty());
    }

    #[test]
    fn screen_frame_and_cursor_crop_payloads_roundtrip() {
        let sf = ScreenFramePayload {
            capture_ntp_ms: 1_765_800_000_123,
            display_id: 2,
            width: 1440,
            height: 900,
            dirty_grid_256bit: [0xAA; 32],
            frame_generation: 0,
            webp_bytes: Bytes::from_static(b"RIFF\x00\x00\x00\x00WEBP"),
        };
        assert_eq!(ScreenFramePayload::decode(sf.encode()).unwrap(), sf);

        let sf_gen = ScreenFramePayload {
            frame_generation: 7,
            ..sf.clone()
        };
        let (flags, encoded) = sf_gen.encode_with_flags();
        assert!(flags.contains(FrameFlags::HAS_FRAME_GENERATION));
        assert_eq!(
            ScreenFramePayload::decode_with_flags(encoded, flags).unwrap(),
            sf_gen
        );

        let cc = CursorCropPayload {
            capture_ntp_ms: 1_765_800_000_124,
            center_x: 512,
            center_y: 340,
            crop_px: 256,
            webp_bytes: Bytes::from_static(b"RIFF\x00\x00\x00\x00WEBP"),
        };
        assert_eq!(CursorCropPayload::decode(cc.encode()).unwrap(), cc);
    }

    #[test]
    fn rejects_oversized_control_json() {
        let oversized = vec![b'a'; MAX_CONTROL_JSON_LEN + 1];
        assert!(matches!(
            Envelope::new(FrameType::ControlJson, FrameFlags::NONE, oversized),
            Err(FrameCodecError::PayloadTooLarge(_))
        ));
    }

    proptest! {
        #[test]
        fn envelope_roundtrip(
            frame_type in prop_oneof![
                Just(FrameType::ControlJson),
                Just(FrameType::ScreenFrameWebP),
                Just(FrameType::CursorCropWebP),
                Just(FrameType::SharedMemoryDescriptor),
                Just(FrameType::AudioOpusFrame),
                Just(FrameType::ContextFrameWebP),
            ],
            flags in any::<u8>(),
            payload in proptest::collection::vec(any::<u8>(), 0..=2048),
        ) {
            let env = Envelope::new(frame_type, FrameFlags::from_bits(flags), payload).unwrap();
            let encoded = env.encode().unwrap();
            let decoded = Envelope::decode(encoded).unwrap();
            prop_assert_eq!(decoded, env);
        }
    }
}
