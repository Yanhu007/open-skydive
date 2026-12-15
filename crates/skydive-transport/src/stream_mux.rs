//! Async `SkyLink v1` binary frame multiplexer over any `AsyncRead + AsyncWrite` byte stream
//! (Windows `NamedPipe`, macOS `UnixStream`, or TCP/TLS).

use bytes::BytesMut;
use serde::Serialize;
use serde::de::DeserializeOwned;
use skydive_proto::{Envelope, FrameFlags, FrameType};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::error::TransportError;

/// Framed binary reader/writer for `SkyLink v1` streams.
#[derive(Debug)]
pub struct StreamMux<S> {
    stream: S,
    read_buf: BytesMut,
    write_buf: BytesMut,
}

impl<S> StreamMux<S> {
    /// Wraps an async byte stream with `SkyLink v1` framing buffers.
    pub fn new(stream: S) -> Self {
        Self {
            stream,
            read_buf: BytesMut::with_capacity(64 * 1024),
            write_buf: BytesMut::with_capacity(64 * 1024),
        }
    }

    /// Consumes the multiplexer and returns the underlying stream.
    pub fn into_inner(self) -> S {
        self.stream
    }
}

impl<S: AsyncWrite + Unpin> StreamMux<S> {
    /// Writes a raw `SkyLink v1` [`Envelope`] and flushes it.
    pub async fn write_envelope(&mut self, envelope: &Envelope) -> Result<(), TransportError> {
        self.write_buf.clear();
        envelope.encode_into(&mut self.write_buf)?;
        self.stream.write_all(&self.write_buf).await?;
        self.stream.flush().await?;
        Ok(())
    }

    /// Serializes a control-plane JSON event and sends it as a `ControlJson` frame.
    pub async fn write_control_json<T: Serialize>(
        &mut self,
        event: &T,
        priority: bool,
    ) -> Result<(), TransportError> {
        let json = serde_json::to_vec(event)?;
        let flags = if priority {
            FrameFlags::PRIORITY
        } else {
            FrameFlags::NONE
        };
        let env = Envelope::new(FrameType::ControlJson, flags, json)?;
        self.write_envelope(&env).await
    }
}

impl<S: AsyncRead + Unpin> StreamMux<S> {
    /// Reads the next complete [`Envelope`], returning `Ok(None)` on clean EOF.
    pub async fn read_envelope(&mut self) -> Result<Option<Envelope>, TransportError> {
        loop {
            if let Some(env) = Envelope::try_decode_from_buf(&mut self.read_buf)? {
                return Ok(Some(env));
            }
            let n = self.stream.read_buf(&mut self.read_buf).await?;
            if n == 0 {
                if self.read_buf.is_empty() {
                    return Ok(None);
                }
                return Err(TransportError::Closed);
            }
        }
    }

    /// Decodes a `ControlJson` envelope payload into `T`.
    pub fn decode_control_json<T: DeserializeOwned>(
        envelope: &Envelope,
    ) -> Result<T, TransportError> {
        let value = serde_json::from_slice(&envelope.payload)?;
        Ok(value)
    }
}
