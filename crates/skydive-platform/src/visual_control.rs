//! Local, short-lived evidence from already authorized display thumbnails.

use std::time::Duration;

use skydive_proto::{CommandBody, CueColor, Point, TrackedTarget, VisualCue};
use tokio::time::Instant;

use crate::observation::{CaptureScope, thumbnail};
use crate::{CapturedRgbaFrame, PlatformError, current_unix_ms};

pub(crate) const TRACK_POLL: Duration = Duration::from_millis(50);
pub(crate) const MAX_GAP_MS: u64 = 250;
pub(crate) const MAX_TRACK_AGE_MS: u64 = 8_000;
pub(crate) const MAX_POINTER_AGE_MS: u64 = 120;
const RADIUS: u32 = 12;

/// A tap may authorize waiting for one *new* signal, never an unconditional
/// action. Keep the confirming pixels only until this batch ends.
#[derive(Default)]
pub(crate) enum VisualSequence {
    #[default]
    Open,
    Tapped(CapturedRgbaFrame),
    Closed,
}

impl VisualSequence {
    pub fn accepts(&self, cmd: &CommandBody) -> bool {
        match self {
            Self::Open => true,
            Self::Tapped(_) => matches!(
                cmd,
                CommandBody::KeyOnCue {
                    hold_ms: Some(_),
                    ..
                }
            ),
            Self::Closed => false,
        }
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]
fn pixel(frame: &CapturedRgbaFrame, point: Point) -> (u32, u32) {
    (
        (point.x * (frame.width - 1) as f32 / 1000.0).round() as u32,
        (point.y * (frame.height - 1) as f32 / 1000.0).round() as u32,
    )
}

fn rgb(frame: &CapturedRgbaFrame, offset: usize) -> [u8; 3] {
    let i = offset * 4;
    [frame.rgba[i], frame.rgba[i + 1], frame.rgba[i + 2]]
}

fn difference(a: [u8; 3], b: [u8; 3]) -> u32 {
    u32::from(a[0].abs_diff(b[0])) + u32::from(a[1].abs_diff(b[1])) + u32::from(a[2].abs_diff(b[2]))
}

/// Track one immutable template. Velocity guides the search, never an input
/// location: every reported position must match pixels in the new frame.
pub(crate) struct TargetTrack {
    template: Vec<(usize, [u8; 3])>,
    contrast: u32,
    dimensions: (u32, u32),
    started: u64,
    last_motion: u64,
    tentative: Option<(u64, i64, i64)>,
    anchor: Point,
    moved: bool,
    pub measured: TrackedTarget,
}

impl TargetTrack {
    pub fn new(
        frame: &CapturedRgbaFrame,
        point: Point,
        generation: u64,
    ) -> Result<Self, PlatformError> {
        if !(0.0..=1000.0).contains(&point.x) || !(0.0..=1000.0).contains(&point.y) {
            return Err(PlatformError::StaleTarget);
        }
        let (x, y) = pixel(frame, point);
        if x < RADIUS || y < RADIUS || x + RADIUS >= frame.width || y + RADIUS >= frame.height {
            return Err(PlatformError::StaleTarget);
        }
        let origin = ((y - RADIUS) * frame.width + x - RADIUS) as usize;
        let mut template = Vec::new();
        for dy in (0..=2 * RADIUS).step_by(2) {
            for dx in (0..=2 * RADIUS).step_by(2) {
                let offset = (dy * frame.width + dx) as usize;
                template.push((offset, rgb(frame, origin + offset)));
            }
        }
        // Compare the match to the best uniform background, not just an
        // absolute error bound: a small object disappearing must break lock.
        let median = std::array::from_fn(|i| {
            let mut values: Vec<_> = template.iter().map(|(_, c)| c[i]).collect();
            *values.select_nth_unstable(template.len() / 2).1
        });
        let contrast = template
            .iter()
            .map(|(_, c)| difference(*c, median).min(255))
            .sum::<u32>()
            / u32::try_from(template.len()).expect("bounded template");
        if contrast < 8 {
            return Err(PlatformError::StaleTarget);
        }
        Ok(Self {
            template,
            contrast,
            dimensions: (frame.width, frame.height),
            started: frame.capture_ntp_ms,
            last_motion: frame.capture_ntp_ms,
            tentative: None,
            anchor: point,
            moved: false,
            measured: TrackedTarget {
                point,
                velocity: Point::new(0.0, 0.0),
                capture_ntp_ms: frame.capture_ntp_ms,
                frame_generation: generation,
                display_id: frame.display_id,
            },
        })
    }

    pub fn begin_turn(&mut self) {
        self.anchor = self.measured.point;
        self.moved = false;
    }

    pub fn moved_since_decision(&self) -> bool {
        self.moved
    }

    fn stationary(&self) -> bool {
        self.measured.capture_ntp_ms - self.last_motion >= 200
    }

    fn confirm_departure(&mut self, at: u64, dx: i64, dy: i64) -> bool {
        // A single displacement from rest can be an occluder. Require a
        // second distinct frame with a consistent direction before following.
        let tentative = self.tentative.replace((at, dx, dy));
        tentative.is_some_and(|(before, ax, ay)| {
            let dot = ax * dx + ay * dy;
            at > before && dot > 0 && (ax * dy - ay * dx).abs() * 2 <= dot
        })
    }

    fn patch_error(&self, frame: &CapturedRgbaFrame, x: u32, y: u32) -> u32 {
        let origin = ((y - RADIUS) * frame.width + x - RADIUS) as usize;
        let error: u32 = self
            .template
            .iter()
            .map(|&(offset, color)| difference(rgb(frame, origin + offset), color).min(255))
            .sum();
        error / u32::try_from(self.template.len()).expect("bounded template")
    }

    /// A brief occlusion can expose a look-alike moving in the other direction.
    /// Keep the last confirmed trajectory, but never move or publish a prediction.
    pub fn sample(&mut self, frame: &CapturedRgbaFrame) -> Result<bool, PlatformError> {
        let last = self.measured;
        match self.advance(frame) {
            Ok(()) => Ok(self.measured.point != last.point),
            Err(PlatformError::StaleTarget)
                if frame.display_id == last.display_id
                    && (frame.width, frame.height) == self.dimensions
                    && (1..=150)
                        .contains(&frame.capture_ntp_ms.saturating_sub(last.capture_ntp_ms))
                    && frame.capture_ntp_ms - self.started <= MAX_TRACK_AGE_MS
                    && (self.stationary() || last.velocity.x.hypot(last.velocity.y) >= 100.0) =>
            {
                self.moved = true;
                Ok(false)
            }
            Err(err) => Err(err),
        }
    }

    #[allow(clippy::cast_precision_loss)]
    pub fn advance(&mut self, frame: &CapturedRgbaFrame) -> Result<(), PlatformError> {
        let last = self.measured;
        let dt = frame.capture_ntp_ms.saturating_sub(last.capture_ntp_ms);
        if frame.display_id != last.display_id
            || (frame.width, frame.height) != self.dimensions
            || !(1..=MAX_GAP_MS).contains(&dt)
            || frame.capture_ntp_ms - self.started > MAX_TRACK_AGE_MS
        {
            return Err(PlatformError::StaleTarget);
        }
        let seconds = dt as f32 / 1000.0;
        let predicted = Point::new(
            (last.point.x + last.velocity.x * seconds).clamp(0.0, 1000.0),
            (last.point.y + last.velocity.y * seconds).clamp(0.0, 1000.0),
        );
        let (px, py) = pixel(frame, predicted);
        let (lx, ly) = pixel(frame, last.point);
        let dx = i64::from(px) - i64::from(lx);
        let dy = i64::from(py) - i64::from(ly);
        let travel = (dx * dx + dy * dy).isqrt();
        let reach = (u32::try_from(dt).expect("bounded sample gap") / 3 + 7).min(48);
        let x0 = px.saturating_sub(reach).max(RADIUS);
        let y0 = py.saturating_sub(reach).max(RADIUS);
        let x1 = (px + reach).min(frame.width - RADIUS - 1);
        let y1 = (py + reach).min(frame.height - RADIUS - 1);
        // Timing jitter shifts a moving patch along its path. An equally
        // similar patch across that path is more likely a different object.
        let lateral = |x: u32, y: u32| {
            if travel < 5 {
                return 0;
            }
            let cross = (i64::from(x) - i64::from(lx)) * dy - (i64::from(y) - i64::from(ly)) * dx;
            u32::try_from((cross.abs() + travel / 2) / travel).expect("thumbnail offset")
        };
        let distance = |x: u32, y: u32| x.abs_diff(px) + y.abs_diff(py) + 4 * lateral(x, y);
        let cost = |x: u32, y: u32| self.patch_error(frame, x, y) + distance(x, y);
        // Coarse search, then refine at sensor resolution. Competing matches
        // outside the winning neighborhood are not interchangeable targets.
        let mut candidates = Vec::new();
        for y in (y0..=y1).step_by(2) {
            for x in (x0..=x1).step_by(2) {
                candidates.push((cost(x, y), x, y));
            }
        }
        let refine = |&(score, bx, by): &(u32, u32, u32)| {
            let mut best = (score, bx, by);
            for y in (by - 1).max(y0)..=(by + 1).min(y1) {
                for x in (bx - 1).max(x0)..=(bx + 1).min(x1) {
                    best = best.min((cost(x, y), x, y));
                }
            }
            best
        };
        let (error, x, y) = refine(candidates.iter().min().ok_or(PlatformError::StaleTarget)?);
        let rival = candidates
            .iter()
            .filter(|&&(_, cx, cy)| cx.abs_diff(x).max(cy.abs_diff(y)) >= 8)
            .min()
            .map(refine);
        let residual = error - distance(x, y);
        let along = (i64::from(x) - i64::from(lx)) * dx + (i64::from(y) - i64::from(ly)) * dy;
        if residual > 76
            || lateral(x, y) > 8
            || residual * 5 >= self.contrast * 4
            || (travel > 6 && along < -2 * travel)
            || rival.is_some_and(|(score, _, _)| score <= error + 4)
        {
            return Err(PlatformError::StaleTarget);
        }
        if self.stationary()
            && distance(x, y) > RADIUS / 2
            && !self.confirm_departure(
                frame.capture_ntp_ms,
                i64::from(x) - i64::from(lx),
                i64::from(y) - i64::from(ly),
            )
        {
            return Err(PlatformError::StaleTarget);
        }
        self.tentative = None;
        let point = Point::new(
            x as f32 * 1000.0 / (frame.width - 1) as f32,
            y as f32 * 1000.0 / (frame.height - 1) as f32,
        );
        self.moved |= (point.x - self.anchor.x).hypot(point.y - self.anchor.y) > 8.0;
        if (x, y) != (lx, ly) {
            self.last_motion = frame.capture_ntp_ms;
        }
        self.measured = TrackedTarget {
            point,
            velocity: Point::new(
                0.3 * last.velocity.x + 0.7 * (point.x - last.point.x) / seconds,
                0.3 * last.velocity.y + 0.7 * (point.y - last.point.y) / seconds,
            ),
            capture_ntp_ms: frame.capture_ntp_ms,
            ..last
        };
        Ok(())
    }
}

fn matches_color([r, g, b]: [u8; 3], color: CueColor) -> bool {
    let high = r.max(g).max(b);
    let low = r.min(g).min(b);
    if high < 96 || high - low < 48 {
        return false;
    }
    let mid = low.midpoint(high);
    let hue = match (r > mid, g > mid, b > mid) {
        (true, false, false) => CueColor::Red,
        (true, true, false) => CueColor::Yellow,
        (false, true, false) => CueColor::Green,
        (false, true, true) => CueColor::Cyan,
        (false, false, true) => CueColor::Blue,
        (true, false, true) => CueColor::Magenta,
        _ => return false,
    };
    hue == color
}

/// Require the same changed pixels in two distinct post-command observations.
/// Return the confirming thumbnail as the reference for a dependent cue.
pub(crate) async fn wait_for_cue(
    scope: &CaptureScope,
    reference: &CapturedRgbaFrame,
    cue: VisualCue,
    check: impl Fn() -> Result<(), PlatformError>,
) -> Result<CapturedRgbaFrame, PlatformError> {
    if !cue.valid() {
        return Err(PlatformError::InputInjection("invalid visual cue".into()));
    }
    if current_unix_ms().abs_diff(reference.capture_ntp_ms) > MAX_TRACK_AGE_MS {
        return Err(PlatformError::StaleTarget);
    }
    let deadline = Instant::now() + Duration::from_millis(u64::from(cue.timeout_ms));
    let r = cue.region;
    let (x0, y0) = pixel(reference, Point::new(r.x1, r.y1));
    let (x1, y1) = pixel(reference, Point::new(r.x2, r.y2));
    let mut eligible = Vec::new();
    for y in y0..=y1 {
        for x in x0..=x1 {
            let offset = (y * reference.width + x) as usize;
            if !matches_color(rgb(reference, offset), cue.color) {
                eligible.push((offset, false));
            }
        }
    }
    let required = eligible.len().div_ceil(50).max(3);
    let mut last = current_unix_ms().max(reference.capture_ntp_ms);
    let wait = async {
        loop {
            check()?;
            let frame = thumbnail(&scope.sample(true).await?);
            check()?;
            let now = current_unix_ms();
            if (frame.width, frame.height, frame.display_id)
                != (reference.width, reference.height, reference.display_id)
                || frame.capture_ntp_ms > now
            {
                return Err(PlatformError::StaleTarget);
            }
            if frame.capture_ntp_ms > last && now - frame.capture_ntp_ms <= 100 {
                let mut confirmed = 0;
                for (offset, prior) in &mut eligible {
                    let hit = matches_color(rgb(&frame, *offset), cue.color);
                    confirmed += usize::from(hit && *prior);
                    *prior = hit;
                }
                if confirmed >= required
                    && frame.capture_ntp_ms - last <= 150
                    && Instant::now() < deadline
                {
                    return Ok(frame);
                }
                last = frame.capture_ntp_ms;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    };
    tokio::time::timeout_at(deadline, wait).await.map_err(|_| {
        PlatformError::InputInjection(
            "visual cue not confirmed before timeout; key not pressed".into(),
        )
    })?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scene(at: u64, centers: &[(usize, usize)]) -> CapturedRgbaFrame {
        let mut rgba = vec![0; 161 * 97 * 4];
        for &(cx, cy) in centers {
            for y in cy - 6..=cy + 6 {
                for x in cx - 6..=cx + 6 {
                    let p = (y * 161 + x) * 4;
                    rgba[p..p + 4].copy_from_slice(&[230, 160, 60, 255]);
                }
            }
        }
        CapturedRgbaFrame {
            display_id: 1,
            width: 161,
            height: 97,
            rgba,
            capture_ntp_ms: at,
        }
    }

    #[test]
    fn motion_keeps_identity_across_a_crossing_and_never_coasts_through_a_loss() {
        let mut target = TargetTrack::new(
            &scene(100, &[(40, 48), (120, 72)]),
            Point::new(250.0, 500.0),
            3,
        )
        .unwrap();
        for i in 1..=8 {
            target
                .advance(&scene(
                    100 + 50 * u64::try_from(i).unwrap(),
                    &[(40 + i * 10, 48), (120 - i * 10, 72)],
                ))
                .unwrap();
        }
        assert_eq!(target.measured.point, Point::new(750.0, 500.0));
        assert!(target.measured.velocity.x > 1000.0);
        assert!(target.advance(&scene(550, &[])).is_err());
        assert_eq!(target.measured.capture_ntp_ms, 500);
    }

    #[test]
    fn a_distractor_crossing_a_stationary_patch_does_not_drag_it_away() {
        let mut track =
            TargetTrack::new(&scene(100, &[(80, 48)]), Point::new(500.0, 500.0), 1).unwrap();
        for at in [150, 200, 250, 300] {
            assert!(!track.sample(&scene(at, &[(80, 48)])).unwrap());
        }
        assert!(!track.sample(&scene(350, &[(88, 52)])).unwrap());
        assert_eq!(track.measured.capture_ntp_ms, 300);
        assert!(!track.sample(&scene(400, &[(80, 48)])).unwrap());
        assert_eq!(track.measured.capture_ntp_ms, 400);
        assert!(track.moved_since_decision());
        assert!(!track.sample(&scene(450, &[(80, 60)])).unwrap());
        assert!(track.sample(&scene(500, &[(80, 68)])).unwrap());
        assert_eq!(track.measured.capture_ntp_ms, 500);
    }

    #[test]
    fn crossing_lookalike_does_not_pull_the_track_off_course() {
        let mut track =
            TargetTrack::new(&scene(100, &[(40, 48)]), Point::new(250.0, 500.0), 1).unwrap();
        track.advance(&scene(150, &[(50, 48)])).unwrap();
        track.advance(&scene(200, &[(60, 48)])).unwrap();
        // The original accelerates and dims a little, while the distractor
        // exactly matches the original appearance but is off the trajectory.
        let mut crossed = scene(250, &[(85, 48), (70, 59)]);
        for row in 42..=54 {
            for col in 79..=91 {
                crossed.rgba[(row * 161 + col) * 4] -= 48;
            }
        }
        track.advance(&crossed).unwrap();
        assert_eq!(track.measured.point, Point::new(531.25, 500.0));
    }

    #[test]
    fn short_occlusion_does_not_switch_to_an_opposing_distractor() {
        let mut track =
            TargetTrack::new(&scene(100, &[(40, 48)]), Point::new(250.0, 500.0), 1).unwrap();
        assert!(track.sample(&scene(150, &[(50, 48)])).unwrap());
        assert!(track.sample(&scene(200, &[(60, 48)])).unwrap());
        let confirmed = track.measured;
        assert!(!track.sample(&scene(250, &[(55, 48)])).unwrap());
        assert_eq!(track.measured, confirmed);
        assert!(track.sample(&scene(300, &[(45, 48), (80, 48)])).unwrap());
        assert_eq!(track.measured.point, Point::new(500.0, 500.0));
        assert!(!track.sample(&scene(350, &[])).unwrap());
        assert!(track.sample(&scene(500, &[])).is_err());
    }

    #[test]
    fn uncertain_or_discontinuous_tracks_are_not_reported() {
        let anchor = Point::new(500.0, 500.0);
        assert!(TargetTrack::new(&scene(100, &[]), anchor, 1).is_err());
        let seed = scene(100, &[(80, 48)]);
        let mut other_display = scene(150, &[(80, 48)]);
        other_display.display_id = 2;
        for frame in [
            scene(160, &[(64, 48), (96, 48)]),
            scene(100, &[(80, 48)]),
            scene(500, &[(80, 48)]),
            other_display,
        ] {
            let mut target = TargetTrack::new(&seed, anchor, 1).unwrap();
            assert!(
                target.advance(&frame).is_err(),
                "accepted frame at {} ms",
                frame.capture_ntp_ms
            );
        }
        let mut target = TargetTrack::new(&seed, anchor, 1).unwrap();
        target.advance(&scene(150, &[(88, 48)])).unwrap();
        target.advance(&scene(200, &[(80, 48)])).unwrap();
        assert!(target.moved_since_decision());
        target.begin_turn();
        assert!(!target.moved_since_decision());
    }
}
