//! One task owns the receiver. Hosts only borrow its submission channel, never its event stream.

use std::sync::{Arc, Mutex};

use skydive_proto::{ClientEvent, ExecutionMode};
use tokio::sync::mpsc;

#[derive(Debug)]
struct ActiveTask {
    id: String,
    mode: ExecutionMode,
    sender: Option<mpsc::Sender<ClientEvent>>,
    stop_permit: Option<mpsc::OwnedPermit<ClientEvent>>,
    pending_interrupt: Option<ClientEvent>,
    revision: u64,
}

/// A host's single live desktop task. A fresh transport per task isolates late messages.
#[derive(Debug, Default, Clone)]
pub struct TaskControls(Arc<Mutex<Option<ActiveTask>>>);

/// Held by the task's sole event consumer, including during startup and teardown.
#[derive(Debug)]
pub struct TaskLease {
    controls: TaskControls,
    id: String,
}

impl TaskControls {
    pub fn claim(&self, id: String, mode: ExecutionMode) -> Result<TaskLease, &'static str> {
        let mut active = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if active.is_some() {
            return Err("another desktop task is already running");
        }
        *active = Some(ActiveTask {
            id: id.clone(),
            mode,
            sender: None,
            stop_permit: None,
            pending_interrupt: None,
            revision: 0,
        });
        Ok(TaskLease {
            controls: self.clone(),
            id,
        })
    }

    pub fn active_id(&self) -> Option<String> {
        let active = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        active
            .as_ref()
            .filter(|task| task.sender.is_some())
            .map(|task| task.id.clone())
    }

    pub fn send(&self, id: &str, event: ClientEvent) -> Result<(), &'static str> {
        self.submit(id, |_| event)
    }

    /// A physical stop can arrive while the initial screen is being encoded, before
    /// the host has a public task ID. Never replace a latched stop with a pause.
    pub fn interrupt(&self, stop: bool) -> Result<bool, &'static str> {
        let mut active = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(task) = active.as_mut() else {
            return Ok(false);
        };
        let event = if stop {
            ClientEvent::SessionStop
        } else {
            ClientEvent::SessionPause
        };
        if task.sender.is_some() {
            task.deliver(event)?;
        } else if !matches!(task.pending_interrupt, Some(ClientEvent::SessionStop)) {
            task.pending_interrupt = Some(event);
        }
        Ok(true)
    }

    pub fn steer(&self, id: &str, text: String) -> Result<(), &'static str> {
        if text.trim().is_empty() {
            return Err("steering instruction is empty");
        }
        self.submit(id, |task| ClientEvent::InputTextAppend {
            client_event_id: format!("{}-steer-{}", task.id, task.revision),
            submission_id: task.id.clone(),
            text,
            mode: task.mode,
            steer: true,
            partial: false,
            visual_control: false,
            target_os: None,
            desktop_state: None,
            max_steps: None,
        })
    }

    fn submit(
        &self,
        id: &str,
        build: impl FnOnce(&ActiveTask) -> ClientEvent,
    ) -> Result<(), &'static str> {
        let mut active = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let task = active
            .as_mut()
            .filter(|task| task.id == id)
            .ok_or("task is no longer active")?;
        task.revision += 1;
        task.deliver(build(task))
    }
}

impl ActiveTask {
    fn deliver(&mut self, event: ClientEvent) -> Result<(), &'static str> {
        let tx = self
            .sender
            .as_ref()
            .ok_or("task is not accepting controls")?;
        if tx.is_closed() {
            return Err("task has disconnected");
        }
        let stopping = matches!(event, ClientEvent::SessionStop);
        if stopping && let Some(permit) = self.stop_permit.take() {
            permit.send(event);
            self.sender = None;
            return Ok(());
        }
        tx.try_send(event).map_err(|e| match e {
            mpsc::error::TrySendError::Full(_) => "task control queue is full",
            mpsc::error::TrySendError::Closed(_) => "task has disconnected",
        })?;
        if stopping {
            self.sender = None;
        }
        Ok(())
    }
}

impl TaskLease {
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Publish only after the initial input is queued, so a steer cannot overtake it.
    pub fn connect(&self, sender: mpsc::Sender<ClientEvent>) {
        let mut active = self
            .controls
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let task = active.as_mut().expect("lease owns the active task");
        // A burst of ordinary steers must never consume the stop button's slot.
        if sender.max_capacity() > 1 {
            task.stop_permit = sender.clone().try_reserve_owned().ok();
        }
        task.sender = Some(sender);
        if let Some(event) = task.pending_interrupt.take()
            && let Err(err) = task.deliver(event)
        {
            tracing::warn!(%err, "startup interruption was not delivered");
        }
    }
}

impl Drop for TaskLease {
    fn drop(&mut self) {
        self.controls
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
    }
}
