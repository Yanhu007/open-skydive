//! Unified local/remote desktop execution abstraction (`RemoteInputExecutor`) with
//! SHA-256 TLS certificate-fingerprint pairing (`RemotePairingTicket` / `RemotePairingVerifier`).
//!
//! Implements [`InputInjector`] identically to native OS injectors so `ClientExecutor` can drive
//! remote VMs, OSWorld/WAA sandboxes, or secondary machines transparently over an authenticated
//! peer channel.

use std::fmt::{self, Write as _};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};

use ring::digest::{SHA256, digest};
use serde::{Deserialize, Serialize};
use skydive_proto::MouseButton;

use crate::magic_tag::SyntheticEventTag;
use crate::traits::{DragEvent, InputInjector, PlatformError};

/// Computes the canonical uppercase colon-hex SHA-256 fingerprint of a DER-encoded X.509 certificate.
pub fn compute_cert_sha256_fingerprint(cert_der: &[u8]) -> String {
    let d = digest(&SHA256, cert_der);
    let bytes = d.as_ref();
    let mut out = String::with_capacity(bytes.len() * 3 - 1);
    for (idx, b) in bytes.iter().enumerate() {
        if idx > 0 {
            out.push(':');
        }
        let _ = write!(out, "{b:02X}");
    }
    out
}

/// Signed pairing ticket establishing trust between a local controller and a remote desktop peer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemotePairingTicket {
    /// Stable remote peer identifier (e.g., `"win11-sandbox-01"`).
    pub peer_id: String,
    /// Remote `wss://` or TLS endpoint URI.
    pub endpoint: String,
    /// Expected SHA-256 certificate fingerprint (`AA:BB:...`) pinned at pairing time.
    pub cert_sha256: String,
    /// Expiration timestamp in Unix milliseconds.
    pub expires_at_unix_ms: u64,
}

/// Constant-time TLS certificate fingerprint verifier for [`RemoteInputExecutor`] pairing.
#[derive(Debug, Clone)]
pub struct RemotePairingVerifier {
    expected_fingerprint: String,
    expires_at_unix_ms: u64,
}

impl RemotePairingVerifier {
    /// Builds a verifier pinned to `ticket.cert_sha256`.
    pub fn from_ticket(ticket: &RemotePairingTicket) -> Self {
        Self {
            expected_fingerprint: normalize_fingerprint(&ticket.cert_sha256),
            expires_at_unix_ms: ticket.expires_at_unix_ms,
        }
    }

    /// Verifies that `peer_cert_der` matches the pinned SHA-256 fingerprint and that the pairing
    /// ticket has not expired at `now_unix_ms`.
    pub fn verify_peer_cert(
        &self,
        peer_cert_der: &[u8],
        now_unix_ms: u64,
    ) -> Result<(), PlatformError> {
        if now_unix_ms > self.expires_at_unix_ms {
            return Err(PlatformError::InputInjection(
                "remote desktop pairing ticket has expired".to_owned(),
            ));
        }
        let actual = normalize_fingerprint(&compute_cert_sha256_fingerprint(peer_cert_der));
        if constant_time_eq(actual.as_bytes(), self.expected_fingerprint.as_bytes()) {
            Ok(())
        } else {
            Err(PlatformError::InputInjection(
                "remote peer TLS certificate fingerprint mismatch".to_owned(),
            ))
        }
    }
}

/// Wire action envelope forwarded from [`RemoteInputExecutor`] to a paired remote peer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum RemoteControlAction {
    /// Move remote cursor to global logical `(x, y)`.
    MoveCursor {
        /// Target X coordinate.
        x: f32,
        /// Target Y coordinate.
        y: f32,
    },
    /// Click mouse button at optional `(x, y)`.
    Click {
        /// Mouse button kind.
        button: MouseButton,
        /// Optional target coordinate.
        at: Option<(f32, f32)>,
    },
    Drag {
        #[serde(flatten)]
        event: DragEvent,
    },
    /// Scroll wheel delta `(dy, dx)`.
    Scroll {
        /// Vertical scroll delta.
        dy: i32,
        /// Horizontal scroll delta.
        dx: i32,
    },
    /// Inject Unicode text remotely.
    UnicodeText {
        /// UTF-8 text payload.
        text: String,
    },
    /// Tap single normalized key.
    PressKey {
        /// Key name.
        key: String,
    },
    /// Hold one key on the peer until `ReleaseAll` or peer disconnect.
    HoldKey { key: String },
    /// Dispatch shortcut chord.
    Hotkey {
        /// Ordered chord key names.
        keys: Vec<String>,
    },
    /// Unconditionally release all remote held keys and mouse buttons.
    ReleaseAll,
}

/// Pluggable transport forwarding [`RemoteControlAction`] commands to a paired remote host.
pub trait RemoteActionTransport: Send + Sync + fmt::Debug {
    /// Dispatches one remote control action synchronously and awaits peer acceptance.
    fn send_action(&self, action: RemoteControlAction) -> Result<(), PlatformError>;
}

/// In-memory / channel-backed [`RemoteActionTransport`] pairing a [`RemoteInputExecutor`] with
/// a [`RemotePeerDispatcher`] (used for tests, loopback bridges, and async WS forwarders).
#[derive(Debug)]
pub struct ChannelRemoteTransport {
    tx: Sender<RemoteControlAction>,
}

impl ChannelRemoteTransport {
    /// Creates a connected `(transport, peer_receiver)` channel pair.
    pub fn pair() -> (Self, Receiver<RemoteControlAction>) {
        let (tx, rx) = mpsc::channel();
        (Self { tx }, rx)
    }
}

impl RemoteActionTransport for ChannelRemoteTransport {
    fn send_action(&self, action: RemoteControlAction) -> Result<(), PlatformError> {
        self.tx
            .send(action)
            .map_err(|e| PlatformError::InputInjection(format!("remote peer closed: {e}")))
    }
}

/// Unified [`InputInjector`] forwarding local `ClientExecutor` calls to a TLS-fingerprint-paired
/// remote desktop peer.
#[derive(Debug, Clone)]
pub struct RemoteInputExecutor {
    peer_id: String,
    tag: SyntheticEventTag,
    transport: Arc<dyn RemoteActionTransport>,
}

impl RemoteInputExecutor {
    /// Constructs a paired [`RemoteInputExecutor`] after validating `peer_cert_der` against `ticket`.
    pub fn connect_verified(
        ticket: &RemotePairingTicket,
        peer_cert_der: &[u8],
        now_unix_ms: u64,
        tag: SyntheticEventTag,
        transport: Arc<dyn RemoteActionTransport>,
    ) -> Result<Self, PlatformError> {
        let verifier = RemotePairingVerifier::from_ticket(ticket);
        verifier.verify_peer_cert(peer_cert_der, now_unix_ms)?;
        Ok(Self {
            peer_id: ticket.peer_id.clone(),
            tag,
            transport,
        })
    }

    /// Returns the paired remote peer identifier.
    pub fn peer_id(&self) -> &str {
        &self.peer_id
    }
}

impl InputInjector for RemoteInputExecutor {
    fn event_tag(&self) -> SyntheticEventTag {
        self.tag
    }

    fn move_cursor(&self, x: f32, y: f32) -> Result<(), PlatformError> {
        self.transport
            .send_action(RemoteControlAction::MoveCursor { x, y })
    }

    fn click(&self, button: MouseButton, at: Option<(f32, f32)>) -> Result<(), PlatformError> {
        self.transport
            .send_action(RemoteControlAction::Click { button, at })
    }

    fn drag_event(&self, event: DragEvent) -> Result<(), PlatformError> {
        self.transport
            .send_action(RemoteControlAction::Drag { event })
    }

    fn scroll(&self, dy: i32, dx: i32) -> Result<(), PlatformError> {
        self.transport
            .send_action(RemoteControlAction::Scroll { dy, dx })
    }

    fn inject_unicode_text(&self, text: &str) -> Result<(), PlatformError> {
        self.transport
            .send_action(RemoteControlAction::UnicodeText {
                text: text.to_owned(),
            })
    }

    fn press_key(&self, key: &str) -> Result<(), PlatformError> {
        self.transport.send_action(RemoteControlAction::PressKey {
            key: key.to_owned(),
        })
    }

    fn hold_key(&self, key: &str) -> Result<(), PlatformError> {
        self.transport.send_action(RemoteControlAction::HoldKey {
            key: key.to_owned(),
        })
    }

    fn hotkey(&self, keys: &[String]) -> Result<(), PlatformError> {
        self.transport.send_action(RemoteControlAction::Hotkey {
            keys: keys.to_vec(),
        })
    }

    fn release_all(&self) -> Result<(), PlatformError> {
        self.transport.send_action(RemoteControlAction::ReleaseAll)
    }
}

/// Executes one received [`RemoteControlAction`] against any local OS [`InputInjector`] on the
/// remote target machine or VM sandbox.
pub fn dispatch_remote_action(
    action: &RemoteControlAction,
    local_injector: &dyn InputInjector,
) -> Result<(), PlatformError> {
    match action {
        RemoteControlAction::MoveCursor { x, y } => local_injector.move_cursor(*x, *y),
        RemoteControlAction::Click { button, at } => local_injector.click(*button, *at),
        RemoteControlAction::Drag { event } => local_injector.drag_event(*event),
        RemoteControlAction::Scroll { dy, dx } => local_injector.scroll(*dy, *dx),
        RemoteControlAction::UnicodeText { text } => local_injector.inject_unicode_text(text),
        RemoteControlAction::PressKey { key } => local_injector.press_key(key),
        RemoteControlAction::HoldKey { key } => local_injector.hold_key(key),
        RemoteControlAction::Hotkey { keys } => local_injector.hotkey(keys),
        RemoteControlAction::ReleaseAll => local_injector.release_all(),
    }
}

fn normalize_fingerprint(fp: &str) -> String {
    fp.chars()
        .filter(char::is_ascii_hexdigit)
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    struct LocalRecorder(Mutex<Vec<String>>);
    impl InputInjector for LocalRecorder {
        fn event_tag(&self) -> SyntheticEventTag {
            SyntheticEventTag::from_nonce(77)
        }
        fn move_cursor(&self, x: f32, y: f32) -> Result<(), PlatformError> {
            self.0.lock().unwrap().push(format!("move({x},{y})"));
            Ok(())
        }
        fn click(&self, btn: MouseButton, at: Option<(f32, f32)>) -> Result<(), PlatformError> {
            self.0
                .lock()
                .unwrap()
                .push(format!("click({btn:?},{at:?})"));
            Ok(())
        }
        fn drag_event(&self, event: DragEvent) -> Result<(), PlatformError> {
            self.0.lock().unwrap().push(format!("drag({event:?})"));
            Ok(())
        }
        fn scroll(&self, dy: i32, dx: i32) -> Result<(), PlatformError> {
            self.0.lock().unwrap().push(format!("scroll({dy},{dx})"));
            Ok(())
        }
        fn inject_unicode_text(&self, text: &str) -> Result<(), PlatformError> {
            self.0.lock().unwrap().push(format!("text({text})"));
            Ok(())
        }
        fn press_key(&self, key: &str) -> Result<(), PlatformError> {
            self.0.lock().unwrap().push(format!("press({key})"));
            Ok(())
        }
        fn hold_key(&self, key: &str) -> Result<(), PlatformError> {
            self.0.lock().unwrap().push(format!("hold({key})"));
            Ok(())
        }
        fn hotkey(&self, keys: &[String]) -> Result<(), PlatformError> {
            self.0.lock().unwrap().push(format!("hotkey({keys:?})"));
            Ok(())
        }
        fn release_all(&self) -> Result<(), PlatformError> {
            self.0.lock().unwrap().push("release".to_owned());
            Ok(())
        }
    }

    #[test]
    fn remote_input_executor_verifies_tls_fingerprint_and_forwards_actions() {
        let cert_der = b"synthetic-x509-certificate-bytes-for-remote-vm";
        let fp = compute_cert_sha256_fingerprint(cert_der);
        let ticket = RemotePairingTicket {
            peer_id: "ubuntu-vm-1".to_owned(),
            endpoint: "wss://10.0.0.5:19430/remote".to_owned(),
            cert_sha256: fp,
            expires_at_unix_ms: 2_000_000,
        };

        let (tx_bad, _rx_bad) = ChannelRemoteTransport::pair();
        // Wrong cert fails fingerprint pinning.
        assert!(
            RemoteInputExecutor::connect_verified(
                &ticket,
                b"tampered-cert",
                1_000_000,
                SyntheticEventTag::from_nonce(5),
                Arc::new(tx_bad),
            )
            .is_err()
        );

        let (tx_exp, _rx_exp) = ChannelRemoteTransport::pair();
        // Expired ticket is rejected.
        assert!(
            RemoteInputExecutor::connect_verified(
                &ticket,
                cert_der,
                2_500_000,
                SyntheticEventTag::from_nonce(5),
                Arc::new(tx_exp),
            )
            .is_err()
        );

        let (transport, rx) = ChannelRemoteTransport::pair();
        let remote = RemoteInputExecutor::connect_verified(
            &ticket,
            cert_der,
            1_500_000,
            SyntheticEventTag::from_nonce(5),
            Arc::new(transport),
        )
        .unwrap();
        assert_eq!(remote.peer_id(), "ubuntu-vm-1");

        remote.move_cursor(120.0, 240.0).unwrap();
        remote
            .click(MouseButton::Left, Some((120.0, 240.0)))
            .unwrap();
        remote.drag_event(DragEvent::Press(10.0, 20.0)).unwrap();
        remote.drag_event(DragEvent::Move(30.0, 40.0)).unwrap();
        remote.drag_event(DragEvent::Release(None)).unwrap();
        remote.inject_unicode_text("hello remote").unwrap();
        remote.hold_key("S").unwrap();
        remote.release_all().unwrap();

        let recorder = LocalRecorder(Mutex::new(Vec::new()));
        while let Ok(action) = rx.try_recv() {
            let json = serde_json::to_value(&action).unwrap();
            if let RemoteControlAction::Drag {
                event: DragEvent::Press(..),
            } = action
            {
                assert_eq!(
                    json,
                    serde_json::json!({"op":"drag","phase":"down","at":[10.0,20.0]})
                );
            }
            dispatch_remote_action(&serde_json::from_value(json).unwrap(), &recorder).unwrap();
        }
        assert_eq!(
            *recorder.0.lock().unwrap(),
            vec![
                "move(120,240)",
                "click(Left,Some((120.0, 240.0)))",
                "drag(Press(10.0, 20.0))",
                "drag(Move(30.0, 40.0))",
                "drag(Release(None))",
                "text(hello remote)",
                "hold(S)",
                "release"
            ]
        );
    }
}
