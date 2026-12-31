use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use skydive_proto::CommandBody;
use tokio::time::Instant;

use crate::{DisplayFrameFence, InputInjector, PlatformError};

/// Owned by the goal future, not by the reusable executor. Dropping a request
/// while the model is still streaming must not leave the keyboard pressed.
pub(crate) struct HeldKey {
    injector: Arc<dyn InputInjector>,
    pub limit: HoldLimit,
    active: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct HoldLimit {
    generation: u64,
    deadline: Instant,
}

impl HeldKey {
    pub fn press(
        injector: &Arc<dyn InputInjector>,
        key: &str,
        generation: u64,
    ) -> Result<Self, PlatformError> {
        injector.hold_key(key)?;
        Ok(Self {
            injector: injector.clone(),
            limit: HoldLimit {
                generation,
                deadline: Instant::now() + Duration::from_secs(5),
            },
            active: true,
        })
    }

    pub fn release(mut self) -> Result<(), PlatformError> {
        self.injector.release_all()?;
        self.active = false;
        Ok(())
    }

    pub fn permits(cmd: &CommandBody) -> bool {
        // Never compose an unchecked shortcut from individually allowed keys.
        matches!(
            cmd,
            CommandBody::Release
                | CommandBody::Sleep { .. }
                | CommandBody::Move { .. }
                | CommandBody::Click { .. }
                | CommandBody::ClickElement { .. }
                | CommandBody::Drag { .. }
                | CommandBody::Scroll { .. }
        )
    }
}

impl HoldLimit {
    pub async fn interrupted(self, human: &AtomicBool, fence: &DisplayFrameFence) -> PlatformError {
        loop {
            if human.load(Ordering::Acquire) {
                return PlatformError::InputInjection("physical input during key hold".into());
            }
            if fence.current_generation() != self.generation {
                return PlatformError::StaleTarget;
            }
            if Instant::now() >= self.deadline {
                return PlatformError::InputInjection("key hold exceeded five seconds".into());
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    }
}

impl Drop for HeldKey {
    fn drop(&mut self) {
        if self.active
            && let Err(err) = self.injector.release_all()
        {
            tracing::error!(%err, "failed to release held key on interruption");
        }
    }
}

/// Cloned native injectors share the exact key code that was successfully
/// posted. If key-up fails, retain it for the emergency release path.
#[cfg(any(target_os = "macos", target_os = "windows"))]
#[derive(Debug, Default, Clone)]
pub(crate) struct KeyLatch(Arc<std::sync::Mutex<Option<u16>>>);

#[cfg(any(target_os = "macos", target_os = "windows"))]
impl KeyLatch {
    pub fn press(
        &self,
        code: u16,
        down: impl FnOnce() -> Result<(), PlatformError>,
    ) -> Result<(), PlatformError> {
        let mut held = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if held.is_some() {
            return Err(PlatformError::InputInjection(
                "a key is already held".into(),
            ));
        }
        down()?;
        *held = Some(code);
        Ok(())
    }

    pub fn release(
        &self,
        up: impl FnOnce(u16) -> Result<(), PlatformError>,
    ) -> Result<bool, PlatformError> {
        let mut held = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(code) = *held {
            up(code)?;
            *held = None;
            return Ok(true);
        }
        Ok(false)
    }
}
