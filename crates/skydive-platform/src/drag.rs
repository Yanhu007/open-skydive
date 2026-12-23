use std::time::Duration;

use crate::{DragPhase, InputInjector, PlatformError};

// Dropping the in-flight command (including a losing select! branch) must
// release at the last position, never finish the drag at the old destination.
struct Pressed<'a> {
    injector: &'a dyn InputInjector,
    at: (f32, f32),
    held: bool,
}

impl Pressed<'_> {
    fn release(&mut self) -> Result<(), PlatformError> {
        self.injector.drag_event(DragPhase::Up, self.at)?;
        self.held = false;
        Ok(())
    }
}

impl Drop for Pressed<'_> {
    fn drop(&mut self) {
        if self.held {
            match self.injector.cursor_position() {
                Ok(Some(at)) => self.at = at,
                Ok(None) => {}
                Err(err) => tracing::warn!(%err, "releasing drag at last injected position"),
            }
            if let Err(err) = self.release() {
                tracing::error!(%err, "failed to release drag");
                if let Err(err) = self.injector.release_all() {
                    tracing::error!(%err, "emergency input release failed");
                }
            }
        }
    }
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub(crate) async fn execute(
    injector: &dyn InputInjector,
    from: (f32, f32),
    to: (f32, f32),
    cursor: &mut (f32, f32),
    check: impl Fn() -> Result<(), PlatformError>,
) -> Result<(), PlatformError> {
    let dx = to.0 - from.0;
    let dy = to.1 - from.1;
    let distance = dx.hypot(dy);
    if !distance.is_finite() || distance < 1.0 {
        return Err(PlatformError::InputInjection(
            "invalid or empty drag path".into(),
        ));
    }
    let steps = (distance / 10.0).ceil().clamp(6.0, 48.0) as u16;
    check()?;
    injector.drag_event(DragPhase::Down, from)?;
    let mut pressed = Pressed {
        injector,
        at: from,
        held: true,
    };
    *cursor = from;
    for step in 1..=steps {
        tokio::time::sleep(Duration::from_millis(2)).await;
        check()?;
        let t = f32::from(step) / f32::from(steps);
        let at = if step == steps {
            to
        } else {
            (from.0 + dx * t, from.1 + dy * t)
        };
        injector.drag_event(DragPhase::Move, at)?;
        pressed.at = at;
        *cursor = at;
    }
    check()?;
    pressed.release()
}
