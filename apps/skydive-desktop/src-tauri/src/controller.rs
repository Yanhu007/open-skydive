//! Dual-window desktop session controller bridging HUD commands, click-through overlay
//! rendering events, `< 5 ms` physical yield interrupts, and the embedded Sidecar `SessionActor`.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use skydive_platform::YieldAction;
use skydive_proto::{
    ApprovalScope, ClientEvent, CommandBody, CursorSpeed, ExecutionMode, Point, SafetyOutcome,
    ServerEvent,
};
use skydive_server::{SessionActor, SessionConfig, TurnRunner};
use skydive_transport::{
    ClientTransport, DEFAULT_CONTROL_CAPACITY, TransportError, in_memory_pair,
};
use tokio::sync::mpsc;

/// Events forwarded from the Rust desktop controller to `hud.js` and `overlay.js`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DesktopUiEvent {
    /// Updates the floating HUD status pill label.
    StatusLabel {
        /// Human-readable status text.
        title: String,
    },
    /// Moves the 60/120 fps spring-physics virtual cursor on the click-through overlay.
    MoveCursor {
        /// Target normalized point.
        point: Point,
        /// Active cursor animation speed.
        speed: CursorSpeed,
    },
    /// Pushes a visual annotation (`box`, `circle`, `line`, `arrow`, `platter`, `ink`, `label`).
    OverlayAnnotation {
        /// Serialized `CommandBody` primitive.
        command: CommandBody,
    },
    /// Updates window-anchored annotations (`InkTracking`) after a target window moved or resized.
    UpdateAnchoredAnnotations {
        /// Pairs of `(annotation_id, transformed_command)`.
        annotations: Vec<(u64, CommandBody)>,
    },
    /// Displays or clears a side-docked `SkyPermissions` onboarding guide arrow & callout.
    PermissionGuide {
        /// Active permission guide callout, or `None` to hide.
        callout: Option<skydive_platform::PermissionGuideCallout>,
    },
    /// Clears all active screen drawings on the overlay.
    ClearOverlay,
    /// Displays a near-cursor `GuardianCard` approval prompt.
    GuardianPrompt {
        /// Safety check ID to pass back in `approve_safety_check`.
        check_id: String,
        /// Human-readable policy explanation.
        explanation: String,
    },
    /// Displays a lightweight near-cursor `ClickPacing` countdown ring before committing a
    /// medium-risk click (physical pointer movement or `Esc` cancels immediately).
    ClickPacing {
        /// Target normalized point.
        point: Point,
        /// Concise target control label.
        label: String,
        /// Countdown duration in milliseconds.
        duration_ms: u32,
    },
    /// Reflects a human-priority pause or double-`Esc` hard stop in the HUD.
    HumanYield {
        /// `true` if hard-aborted via double-`Esc`; `false` if paused.
        aborted: bool,
    },
    /// Displays GitHub OAuth Device Code login instructions in standalone mode.
    DeviceCodePrompt {
        /// Short human-readable code to enter on GitHub.
        user_code: String,
        /// Verification URL.
        verification_uri: String,
    },
    /// Toggles streaming voice listening mode (`Cmd/Ctrl + D` or HUD mic button).
    VoiceModeToggled {
        /// `true` when voice capture/VAD is actively listening.
        listening: bool,
    },
}

/// Cloneable command handle for sending HUD / Guardian / yield commands without blocking event polling.
#[derive(Debug, Clone)]
pub struct DesktopCommandHandle {
    control_tx: mpsc::Sender<ClientEvent>,
    speed: Arc<Mutex<CursorSpeed>>,
    event_seq: Arc<AtomicU64>,
}

impl DesktopCommandHandle {
    /// Updates the decoupled virtual cursor animation speed.
    pub fn set_cursor_speed(&self, speed: CursorSpeed) {
        let mut guard = self
            .speed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard = speed;
    }

    /// Returns the currently selected cursor speed.
    pub fn cursor_speed(&self) -> CursorSpeed {
        *self
            .speed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Submits a new goal or mid-flight steering refinement.
    pub async fn submit_instruction(
        &self,
        text: String,
        mode: ExecutionMode,
        steer: bool,
    ) -> Result<(), TransportError> {
        let seq = self.event_seq.fetch_add(1, Ordering::Relaxed) + 1;
        self.control_tx
            .send(ClientEvent::InputTextAppend {
                client_event_id: format!("hud-ev-{seq}"),
                submission_id: format!("hud-sub-{seq}"),
                text,
                mode,
                steer,
                partial: false,
                target_os: Some(std::env::consts::OS.to_owned()),
                max_steps: None,
            })
            .await
            .map_err(|_| TransportError::Closed)
    }

    /// Pauses the active session.
    pub async fn pause_session(&self) -> Result<(), TransportError> {
        self.control_tx
            .send(ClientEvent::SessionPause)
            .await
            .map_err(|_| TransportError::Closed)
    }

    /// Resumes a paused session.
    pub async fn resume_session(&self) -> Result<(), TransportError> {
        self.control_tx
            .send(ClientEvent::SessionResume)
            .await
            .map_err(|_| TransportError::Closed)
    }

    /// Stops the active session unconditionally.
    pub async fn stop_session(&self) -> Result<(), TransportError> {
        self.control_tx
            .send(ClientEvent::SessionStop)
            .await
            .map_err(|_| TransportError::Closed)
    }

    /// Clears all screen annotations.
    pub async fn clear_annotations(&self) -> Result<(), TransportError> {
        self.control_tx
            .send(ClientEvent::AnnotationsClear)
            .await
            .map_err(|_| TransportError::Closed)
    }

    /// Forwards a `GuardianCard` approval decision back to `SessionActor`.
    pub async fn approve_safety_check(
        &self,
        check_id: String,
        approved: bool,
        scope: ApprovalScope,
    ) -> Result<(), TransportError> {
        self.control_tx
            .send(ClientEvent::ComputerSafetyDecision {
                check_id,
                approved,
                scope,
            })
            .await
            .map_err(|_| TransportError::Closed)
    }
}

/// Controller owned by the Tauri v2 desktop shell managing the embedded Sidecar session.
#[derive(Debug)]
pub struct DesktopSessionController {
    transport: ClientTransport,
    speed: Arc<Mutex<CursorSpeed>>,
    event_seq: Arc<AtomicU64>,
}

impl DesktopSessionController {
    /// Spawns an embedded local Sidecar [`SessionActor`] and completes its handshake.
    pub async fn spawn_sidecar(session_id: impl Into<String>, runner: Arc<dyn TurnRunner>) -> Self {
        let (mut client, server) = in_memory_pair(DEFAULT_CONTROL_CAPACITY);
        let actor = SessionActor::new(SessionConfig::sidecar(session_id), server, runner);
        tokio::spawn(async move {
            let _ = actor.run().await;
        });
        let _ = client.recv_event().await;
        Self {
            transport: client,
            speed: Arc::new(Mutex::new(CursorSpeed::Balanced)),
            event_seq: Arc::new(AtomicU64::new(0)),
        }
    }

    /// Returns a cloneable [`DesktopCommandHandle`] for concurrent Tauri command dispatch.
    pub fn command_handle(&self) -> DesktopCommandHandle {
        DesktopCommandHandle {
            control_tx: self.transport.control_sender(),
            speed: Arc::clone(&self.speed),
            event_seq: Arc::clone(&self.event_seq),
        }
    }

    /// Updates the decoupled virtual cursor animation speed (`Deliberate` / `Balanced` / `Fast`).
    pub fn set_cursor_speed(&self, speed: CursorSpeed) {
        let mut guard = self
            .speed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard = speed;
    }

    /// Returns the currently selected cursor speed.
    pub fn cursor_speed(&self) -> CursorSpeed {
        *self
            .speed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Submits a new user goal or mid-flight steering instruction from the non-activating HUD pill.
    pub async fn submit_instruction(
        &self,
        text: String,
        mode: ExecutionMode,
        steer: bool,
    ) -> Result<(), TransportError> {
        let seq = self.event_seq.fetch_add(1, Ordering::Relaxed) + 1;
        self.transport
            .send_event(ClientEvent::InputTextAppend {
                client_event_id: format!("hud-ev-{seq}"),
                submission_id: format!("hud-sub-{seq}"),
                text,
                mode,
                steer,
                partial: false,
                target_os: Some(std::env::consts::OS.to_owned()),
                max_steps: None,
            })
            .await
    }

    /// Pauses the active session.
    pub async fn pause_session(&self) -> Result<(), TransportError> {
        self.transport.send_event(ClientEvent::SessionPause).await
    }

    /// Resumes a paused session.
    pub async fn resume_session(&self) -> Result<(), TransportError> {
        self.transport.send_event(ClientEvent::SessionResume).await
    }

    /// Stops the active session unconditionally.
    pub async fn stop_session(&self) -> Result<(), TransportError> {
        self.transport.send_event(ClientEvent::SessionStop).await
    }

    /// Clears all screen annotations.
    pub async fn clear_annotations(&self) -> Result<(), TransportError> {
        self.transport
            .send_event(ClientEvent::AnnotationsClear)
            .await
    }

    /// Forwards a `GuardianCard` user approval decision back to `SessionActor`.
    pub async fn approve_safety_check(
        &self,
        check_id: String,
        approved: bool,
        scope: ApprovalScope,
    ) -> Result<(), TransportError> {
        self.transport
            .send_event(ClientEvent::ComputerSafetyDecision {
                check_id,
                approved,
                scope,
            })
            .await
    }

    /// Handles a low-level physical input yield signal (`PauseForHuman` or `AbortDoubleEsc`).
    pub async fn handle_yield_action(
        &self,
        action: YieldAction,
    ) -> Result<Option<DesktopUiEvent>, TransportError> {
        match action {
            YieldAction::IgnoreSynthetic => Ok(None),
            YieldAction::PauseForHuman => {
                self.pause_session().await?;
                Ok(Some(DesktopUiEvent::HumanYield { aborted: false }))
            }
            YieldAction::AbortDoubleEsc => {
                self.stop_session().await?;
                Ok(Some(DesktopUiEvent::HumanYield { aborted: true }))
            }
        }
    }

    /// Receives the next [`ServerEvent`] and translates it into zero or more [`DesktopUiEvent`]s.
    pub async fn poll_ui_events(&mut self) -> Option<Vec<DesktopUiEvent>> {
        let ev = self.transport.recv_event().await?;
        let speed = self.cursor_speed();
        let mut out = Vec::new();
        match ev {
            ServerEvent::ComputerLabelUpdated { title, .. } => {
                out.push(DesktopUiEvent::StatusLabel { title });
            }
            ServerEvent::ComputerCommands { updates, .. } => {
                for upd in updates {
                    let Some(cmd) = upd.command else {
                        continue;
                    };
                    match cmd {
                        CommandBody::Move { point } => {
                            out.push(DesktopUiEvent::MoveCursor { point, speed });
                        }
                        CommandBody::Clear => {
                            out.push(DesktopUiEvent::ClearOverlay);
                        }
                        CommandBody::Box { .. }
                        | CommandBody::Circle { .. }
                        | CommandBody::Line { .. }
                        | CommandBody::Arrow { .. }
                        | CommandBody::Platter { .. }
                        | CommandBody::Ink { .. }
                        | CommandBody::Label { at: Some(_), .. } => {
                            out.push(DesktopUiEvent::OverlayAnnotation { command: cmd });
                        }
                        _ => {}
                    }
                }
            }
            ServerEvent::ComputerSafetyFinished {
                check_id,
                outcome: SafetyOutcome::ConfirmRequired,
                explanation,
                ..
            } => {
                out.push(DesktopUiEvent::GuardianPrompt {
                    check_id,
                    explanation,
                });
            }
            _ => {}
        }
        Some(out)
    }
}
