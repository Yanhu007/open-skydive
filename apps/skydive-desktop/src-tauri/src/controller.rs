//! Dual-window desktop session controller bridging HUD commands, click-through overlay
//! rendering events, `< 5 ms` physical yield interrupts, and the embedded Sidecar `SessionActor`.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use skydive_platform::YieldAction;
use skydive_proto::{
    ApprovalScope, ClientEvent, CommandBody, CursorSpeed, ExecutionMode, Point, SafetyOutcome,
    ServerEvent,
};
use skydive_server::{SessionActor, SessionConfig, TurnRunner};
use skydive_transport::{
    ClientTransport, DEFAULT_CONTROL_CAPACITY, TaskControls, TaskLease, TransportError,
    in_memory_pair,
};
use tokio::sync::mpsc;

/// Events forwarded from the Rust desktop controller to `hud.js` and `overlay.js`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DesktopUiEvent {
    TaskStarted {
        task_id: String,
    },
    TaskFinished {
        task_id: String,
        title: String,
    },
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
        #[serde(default)]
        once_only: bool,
    },
    GuardianDismissed,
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
    VoicePreview {
        text: String,
    },
    VoiceError {
        message: String,
    },
}

/// The HUD, CLI goal and speech input all feed this single desktop owner.
#[derive(Clone, Debug)]
pub struct DesktopTasks {
    jobs: mpsc::Sender<DesktopGoal>,
    controls: TaskControls,
    next_id: Arc<AtomicU64>,
    speed: Arc<Mutex<CursorSpeed>>,
    interrupted: Arc<AtomicBool>,
    input_epoch: Arc<AtomicU64>,
    speech_hold: Arc<AtomicBool>,
    speech_end: Arc<AtomicU64>,
    approval: Arc<Mutex<Option<(String, String)>>>,
    unavailable: Option<String>,
}

#[derive(Debug)]
pub struct DesktopGoal {
    pub lease: TaskLease,
    pub text: String,
    pub onset: Option<skydive_proto::ContextFrame>,
}

#[derive(Debug)]
pub struct SpeechTarget {
    epoch: u64,
    task_id: Option<String>,
    pub onset: Option<skydive_proto::ContextFrame>,
}

impl DesktopTasks {
    pub fn new(unavailable: Option<String>) -> (Self, mpsc::Receiver<DesktopGoal>) {
        let (jobs, rx) = mpsc::channel(1);
        (
            Self {
                jobs,
                controls: TaskControls::default(),
                next_id: Arc::new(AtomicU64::new(1)),
                speed: Arc::new(Mutex::new(CursorSpeed::Balanced)),
                interrupted: Arc::new(AtomicBool::new(false)),
                input_epoch: Arc::new(AtomicU64::new(0)),
                speech_hold: Arc::new(AtomicBool::new(false)),
                speech_end: Arc::new(AtomicU64::new(0)),
                approval: Arc::new(Mutex::new(None)),
                unavailable,
            },
            rx,
        )
    }

    pub fn speed(&self) -> CursorSpeed {
        *self
            .speed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn set_speed(&self, speed: CursorSpeed) {
        *self
            .speed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = speed;
    }

    pub fn active_id(&self) -> Option<String> {
        self.controls.active_id()
    }

    pub fn interrupt_flag(&self) -> Arc<AtomicBool> {
        self.interrupted.clone()
    }

    pub fn speech_clock(&self) -> Arc<AtomicU64> {
        self.speech_end.clone()
    }

    pub fn invalidate_speech(&self) {
        self.input_epoch.fetch_add(1, Ordering::AcqRel);
        self.speech_hold.store(false, Ordering::Release);
        self.speech_end.store(0, Ordering::Release);
    }

    /// An interrupted utterance is not evidence of silence. Leave the goal
    /// explicitly paused for the user, rather than silently resuming it.
    pub fn end_listening(&self) -> Option<DesktopUiEvent> {
        if self.speech_hold.swap(false, Ordering::AcqRel) {
            return self.yield_to_human(YieldAction::PauseForHuman);
        }
        self.input_epoch.fetch_add(1, Ordering::AcqRel);
        None
    }

    pub fn speech_onset(&self, start_ms: u64) -> Result<Option<SpeechTarget>, String> {
        let epoch = self.input_epoch.fetch_add(1, Ordering::AcqRel) + 1;
        let task_id = self.active_id();
        if let Some(id) = &task_id {
            if self.interrupted.load(Ordering::Acquire) {
                return Ok(None);
            }
            self.send(
                id,
                ClientEvent::VoiceBargeIn {
                    speech_start_ntp_ms: start_ms,
                },
            )?;
            self.speech_hold.store(true, Ordering::Release);
        }
        Ok(Some(SpeechTarget {
            epoch,
            task_id,
            onset: None,
        }))
    }

    pub fn speech_is_current(&self, target: &SpeechTarget) -> bool {
        self.input_epoch.load(Ordering::Acquire) == target.epoch
            && self.active_id() == target.task_id
    }

    /// Consume the target exactly once. A later manual takeover invalidates even a
    /// correct ASR result; a false onset may resume only the same interrupted goal.
    pub fn finish_speech(
        &self,
        target: SpeechTarget,
        transcript: Option<(String, u64)>,
    ) -> Result<(), String> {
        if !self.speech_is_current(&target) {
            return Ok(());
        }
        match (target.task_id, transcript) {
            (Some(id), None) => self.send(&id, ClientEvent::SessionResume)?,
            (id, Some((text, _))) if skydive_platform::speech::is_stop_directive(&text) => {
                if let Some(id) = id {
                    self.stop(Some(&id))?;
                }
            }
            (Some(id), Some((text, end_ms))) => {
                self.speech_end.store(end_ms, Ordering::Release);
                self.controls.steer(&id, text)?;
            }
            (None, Some((text, end_ms))) => {
                self.start(text, target.onset, end_ms)?;
            }
            (None, None) => {}
        }
        self.speech_hold.store(false, Ordering::Release);
        Ok(())
    }

    pub fn check_available(&self) -> Result<(), String> {
        if let Some(error) = &self.unavailable {
            return Err(error.clone());
        }
        Ok(())
    }

    pub fn submit(&self, text: String, task_id: Option<&str>) -> Result<String, String> {
        self.check_available()?;
        if text.trim().is_empty() {
            return Err("Empty desktop instruction".into());
        }
        if let Some(id) = task_id {
            self.controls.steer(id, text)?;
            self.clear_approval();
            self.resume(id)?;
            return Ok(id.to_owned());
        }
        self.start(text, None, 0)
    }

    fn start(
        &self,
        text: String,
        onset: Option<skydive_proto::ContextFrame>,
        end_ms: u64,
    ) -> Result<String, String> {
        let id = format!("desktop-{}", self.next_id.fetch_add(1, Ordering::Relaxed));
        let lease = self.controls.claim(id.clone(), ExecutionMode::Act)?;
        self.clear_approval();
        self.invalidate_speech();
        self.speech_end.store(end_ms, Ordering::Release);
        self.interrupted.store(false, Ordering::Release);
        self.jobs
            .try_send(DesktopGoal { lease, text, onset })
            .map_err(|_| "Desktop worker is unavailable".to_owned())?;
        Ok(id)
    }

    pub fn send(&self, id: &str, event: ClientEvent) -> Result<(), String> {
        self.controls.send(id, event).map_err(str::to_owned)
    }

    fn check_task(&self, id: &str) -> Result<(), String> {
        if self.active_id().as_deref() != Some(id) {
            return Err("Task is no longer active".into());
        }
        Ok(())
    }

    pub fn pause(&self, id: &str) -> Result<(), String> {
        self.check_task(id)?;
        self.invalidate_speech();
        self.interrupted.store(true, Ordering::Release);
        self.send(id, ClientEvent::SessionPause)
    }

    pub fn stop(&self, id: Option<&str>) -> Result<(), String> {
        if id != self.active_id().as_deref() {
            return Err("Task is no longer active".into());
        }
        self.invalidate_speech();
        self.interrupted.store(true, Ordering::Release);
        if let Some(id) = id {
            self.send(id, ClientEvent::SessionStop)?;
        } else {
            self.controls.interrupt(true)?;
        }
        Ok(())
    }

    pub fn resume(&self, id: &str) -> Result<(), String> {
        self.check_task(id)?;
        if self
            .approval
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_some()
        {
            return Err("Resolve the approval before resuming".into());
        }
        self.invalidate_speech();
        self.interrupted.store(false, Ordering::Release);
        self.send(id, ClientEvent::SessionResume)
    }

    fn clear_approval(&self) {
        self.approval
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
    }

    pub fn on_control(&self, id: &str, event: &ServerEvent) -> Option<DesktopUiEvent> {
        if self.active_id().as_deref() != Some(id) {
            return None;
        }
        if event.cancelled_batch().is_some() {
            self.clear_approval();
            return Some(DesktopUiEvent::ClearOverlay);
        }
        if let ServerEvent::ComputerSafetyFinished {
            check_id,
            outcome: SafetyOutcome::ConfirmRequired,
            explanation,
            repeat_target,
            ..
        } = event
        {
            // The queue is held until an explicit decision. Moving to the
            // approval buttons must not cause an automatic resume.
            self.interrupted.store(true, Ordering::Release);
            *self
                .approval
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) =
                Some((id.to_owned(), check_id.clone()));
            return Some(DesktopUiEvent::GuardianPrompt {
                check_id: check_id.clone(),
                explanation: explanation.clone(),
                once_only: repeat_target.is_some(),
            });
        }
        None
    }

    pub fn decide(
        &self,
        id: &str,
        check_id: String,
        approved: bool,
        scope: ApprovalScope,
    ) -> Result<(), String> {
        self.check_task(id)?;
        let mut pending = self
            .approval
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !pending
            .as_ref()
            .is_some_and(|(task, check)| task == id && check == &check_id)
        {
            return Err("Approval is no longer active".into());
        }
        self.interrupted.store(!approved, Ordering::Release);
        if let Err(err) = self.send(
            id,
            ClientEvent::ComputerSafetyDecision {
                check_id,
                approved,
                scope,
            },
        ) {
            self.interrupted.store(true, Ordering::Release);
            return Err(err);
        }
        pending.take();
        Ok(())
    }

    pub fn yield_to_human(&self, action: YieldAction) -> Option<DesktopUiEvent> {
        if action == YieldAction::IgnoreSynthetic {
            return None;
        }
        let aborted = action == YieldAction::AbortDoubleEsc;
        self.invalidate_speech();
        if self.interrupted.swap(true, Ordering::AcqRel) && !aborted {
            return None;
        }
        match self.controls.interrupt(aborted) {
            Ok(false) => return None,
            Ok(true) => {}
            Err(err) => tracing::warn!(%err, "desktop control was not delivered"),
        }
        Some(DesktopUiEvent::HumanYield { aborted })
    }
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
                visual_control: false,
                target_os: Some(std::env::consts::OS.to_owned()),
                desktop_state: None,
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
        let actor = SessionActor::new(SessionConfig::sidecar(session_id), server, runner)
            .with_interactive_approvals();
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

    pub fn into_transport(self) -> ClientTransport {
        self.transport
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
                visual_control: false,
                target_os: Some(std::env::consts::OS.to_owned()),
                desktop_state: None,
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
                repeat_target,
                ..
            } => {
                out.push(DesktopUiEvent::GuardianPrompt {
                    check_id,
                    explanation,
                    once_only: repeat_target.is_some(),
                });
            }
            _ => {}
        }
        Some(out)
    }
}
