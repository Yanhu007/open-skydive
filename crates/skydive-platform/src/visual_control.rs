//! Local, short-lived evidence from already authorized display thumbnails.

use std::sync::Arc;
use std::time::Duration;

use skydive_proto::{
    CommandBody, CueColor, DragFeedback, MAX_TRACK_AGE_MS, Point, TRACK_REST_MS, TrackedTarget,
    VisualBatch, VisualCue, VisualGesture,
};
use tokio::time::Instant;

use crate::observation::{CaptureScope, MotionWindow, changed_bands, thumbnail};
use crate::settlement::{FrameDiffReport, TILE_GRID_DIM};
use crate::{CapturedRgbaFrame, PlatformError, current_unix_ms};

pub(crate) const TRACK_POLL: Duration = Duration::from_millis(50);
pub(crate) const MAX_GAP_MS: u64 = 250;
pub(crate) const MAX_POINTER_AGE_MS: u64 = 120;
const RADIUS: u32 = 12;
const DRAG_RADIUS: u32 = 7;
const TRACK_TOLERANCE: f32 = 8.0;
const MATCH_MARGIN: u32 = 4;

#[derive(Default)]
pub(crate) struct VisualFeedback {
    pub sequence: VisualSequence,
    pub batch: VisualBatch,
    pub drag: Option<DragProbe>,
    pub miss: Option<CueMiss>,
}

impl VisualFeedback {
    /// The loss fence outlives a discarded sample window. Only a positioned
    /// click can keep the track for the fresh pixel check at injection.
    pub fn rejects_dispatch(
        &self,
        cmd: &CommandBody,
        motion: Option<&mut MotionWindow>,
        stale_track: &mut bool,
        same_frame: bool,
        first_in_batch: bool,
    ) -> bool {
        let follow = motion.as_ref().and_then(|w| w.target.as_ref());
        let tracked_click =
            follow.is_some() && matches!(cmd, CommandBody::Click { point: Some(_), .. });
        *stale_track |= motion.as_ref().is_some_and(|w| w.lost_target);
        *stale_track |= follow.is_some_and(|track| {
            track.moved_since_decision()
                || matches!(
                    cmd,
                    CommandBody::Click { point: None, .. }
                        | CommandBody::ClickElement { .. }
                        | CommandBody::Move { .. }
                )
                || track.pointer_expired(current_unix_ms())
        });
        let track = matches!(cmd, CommandBody::Track { .. });
        let acts = cmd.mutates_desktop() || track || matches!(cmd, CommandBody::Move { .. });
        if acts
            && !tracked_click
            && let Some(window) = motion
        {
            window.target = None;
        }
        let second_drag =
            matches!(cmd, CommandBody::Drag { .. }) && self.batch.gesture == VisualGesture::Dragged;
        let needs_frame = cmd.requires_visual_control() || second_drag || tracked_click;
        (needs_frame && !same_frame)
            || (track && !first_in_batch)
            || self.batch.needs_observation(cmd)
            || (*stale_track && acts)
    }

    pub fn applied(&mut self, cmd: &CommandBody) {
        self.miss = None;
        self.batch.record(cmd);
        if self.batch.last_drag.is_none() {
            self.drag = None;
        }
    }

    pub fn reset_batch(&mut self) {
        self.sequence = VisualSequence::Open;
        self.batch = VisualBatch::default();
        self.drag = None;
    }
}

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
#[derive(Clone)]
pub(crate) struct TargetTrack {
    template: Arc<[(usize, [u8; 3])]>,
    radius: u32,
    contrast: u32,
    dimensions: (u32, u32),
    started: u64,
    last_motion: u64,
    still_since: Option<u64>,
    tentative: Option<(u64, i64, i64)>,
    anchor: Point,
    moved: bool,
    pub measured: TrackedTarget,
}

/// Anonymous paths bridge the part of a decision interval that falls out of
/// the thumbnail ring. They never emit input or become model observations.
#[derive(Clone)]
pub(crate) struct PendingTracks {
    origin: u64,
    touched: [u8; 32],
    paths: Vec<TargetTrack>,
}

impl PendingTracks {
    const LIMIT: usize = 6;

    pub fn new(origin: u64) -> Self {
        Self {
            origin,
            touched: [0; 32],
            paths: Vec::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.paths.is_empty()
    }

    fn touched_patch(&self, frame: &CapturedRgbaFrame, x: u32, y: u32) -> bool {
        let cols = (x - RADIUS) as usize * TILE_GRID_DIM / frame.width as usize
            ..=(x + RADIUS) as usize * TILE_GRID_DIM / frame.width as usize;
        let rows = (y - RADIUS) as usize * TILE_GRID_DIM / frame.height as usize
            ..=(y + RADIUS) as usize * TILE_GRID_DIM / frame.height as usize;
        for row in rows {
            for col in cols.clone() {
                let tile = row * TILE_GRID_DIM + col;
                if self.touched[tile / 8] & (1 << (tile % 8)) != 0 {
                    return true;
                }
            }
        }
        false
    }

    #[allow(clippy::cast_precision_loss)]
    pub fn seed(
        &mut self,
        before: &CapturedRgbaFrame,
        after: &CapturedRgbaFrame,
        diff: &FrameDiffReport,
        generation: u64,
    ) {
        // Seed only a patch that has been stationary since the decision.
        // Never replace a lost path with an object that entered the same tile.
        let side = u32::try_from(TILE_GRID_DIM).expect("tile grid fits u32");
        let mut seeds = Vec::new();
        if self.paths.len() < Self::LIMIT {
            for (byte, &mask) in diff.dirty_grid_256bit.iter().enumerate() {
                let mut new = mask & !self.touched[byte];
                while new != 0 {
                    let tile = u32::try_from(byte * 8).expect("tile index") + new.trailing_zeros();
                    new &= new - 1;
                    let x = (2 * (tile % side) + 1) * before.width / (2 * side);
                    let y = (2 * (tile / side) + 1) * before.height / (2 * side);
                    if x < RADIUS
                        || y < RADIUS
                        || x + RADIUS >= before.width
                        || y + RADIUS >= before.height
                        || self.touched_patch(before, x, y)
                    {
                        continue;
                    }
                    let point = Point::new(
                        x as f32 * 1000.0 / (before.width - 1) as f32,
                        y as f32 * 1000.0 / (before.height - 1) as f32,
                    );
                    let Ok(mut path) =
                        TargetTrack::from_patch(before, point, generation, RADIUS, 3)
                    else {
                        continue;
                    };
                    // Delayed seeding must not reset the lifetime or erase a
                    // stationary interval that requires departure confirmation.
                    path.started = self.origin;
                    path.last_motion = self.origin;
                    let score = path.patch_error(after, x, y).min(path.contrast);
                    if score >= 8 {
                        seeds.push((score, x, y, path));
                    }
                }
            }
        }
        for (seen, dirty) in self.touched.iter_mut().zip(diff.dirty_grid_256bit) {
            *seen |= dirty;
        }
        seeds.sort_unstable_by_key(|s| std::cmp::Reverse(s.0));
        for (_, x, y, path) in seeds {
            if self.paths.len() == Self::LIMIT {
                break;
            }
            if self.paths.iter().all(|p| {
                let (u, v) = pixel(before, p.anchor);
                x.abs_diff(u).max(y.abs_diff(v)) >= RADIUS
            }) {
                self.paths.push(path);
            }
        }
    }

    pub fn advance(&mut self, sample: &CapturedRgbaFrame) {
        self.paths.retain_mut(|path| path.sample(sample).is_ok());
    }

    /// A path proposes only a displacement. Verify the *requested* template
    /// at that offset, then let the caller verify it again on a fresh pull.
    #[allow(clippy::cast_precision_loss)]
    pub fn bind(
        &self,
        track: &mut TargetTrack,
        reference: &CapturedRgbaFrame,
        last: &CapturedRgbaFrame,
    ) -> Result<(), PlatformError> {
        if self.origin != reference.capture_ntp_ms
            || self.origin != track.started
            || (last.width, last.height) != track.dimensions
            || last.display_id != reference.display_id
            || !(1..=MAX_TRACK_AGE_MS).contains(&last.capture_ntp_ms.saturating_sub(track.started))
        {
            return Err(PlatformError::StaleTarget);
        }
        let (anchor_x, anchor_y) = pixel(reference, track.anchor);
        let mut selected = None;
        for path in &self.paths {
            if path.measured.capture_ntp_ms != last.capture_ntp_ms
                || path.measured.frame_generation != track.measured.frame_generation
                || path.measured.display_id != reference.display_id
                || path.dimensions != track.dimensions
                || path.last_motion == path.started
            {
                continue;
            }
            let (start_x, start_y) = pixel(reference, path.anchor);
            if start_x.abs_diff(anchor_x).max(start_y.abs_diff(anchor_y)) > RADIUS
                || path.patch_error(reference, start_x, start_y) != 0
            {
                continue;
            }
            let (end_x, end_y) = pixel(last, path.measured.point);
            let px = end_x + anchor_x - start_x;
            let py = end_y + anchor_y - start_y;
            let (mx, my) = track.locate(last, (px, py), RADIUS, |_, _| 0)?;
            if mx.abs_diff(px).max(my.abs_diff(py)) > 2
                || selected.is_some_and(|(pos, _)| pos != (mx, my))
            {
                return Err(PlatformError::StaleTarget);
            }
            selected = Some(((mx, my), path));
        }
        let ((mx, my), path) = selected.ok_or(PlatformError::StaleTarget)?;
        track.measured = TrackedTarget {
            point: Point::new(
                mx as f32 * 1000.0 / (last.width - 1) as f32,
                my as f32 * 1000.0 / (last.height - 1) as f32,
            ),
            stationary_ms: None,
            ..path.measured
        };
        track.last_motion = path.last_motion;
        // A nearby anonymous patch establishes displacement, not rest of the
        // exact requested point. Confirm that independently on later samples.
        track.still_since = Some(last.capture_ntp_ms);
        track.moved = true;
        Ok(())
    }
}

impl TargetTrack {
    pub fn new(
        frame: &CapturedRgbaFrame,
        point: Point,
        generation: u64,
    ) -> Result<Self, PlatformError> {
        Self::from_patch(frame, point, generation, RADIUS, 2)
    }

    fn from_patch(
        frame: &CapturedRgbaFrame,
        point: Point,
        generation: u64,
        radius: u32,
        stride: usize,
    ) -> Result<Self, PlatformError> {
        if !(0.0..=1000.0).contains(&point.x) || !(0.0..=1000.0).contains(&point.y) {
            return Err(PlatformError::StaleTarget);
        }
        let (x, y) = pixel(frame, point);
        if x < radius || y < radius || x + radius >= frame.width || y + radius >= frame.height {
            return Err(PlatformError::StaleTarget);
        }
        let origin = ((y - radius) * frame.width + x - radius) as usize;
        let mut template = Vec::new();
        for dy in (0..=2 * radius).step_by(stride) {
            for dx in (0..=2 * radius).step_by(stride) {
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
            template: template.into(),
            radius,
            contrast,
            dimensions: (frame.width, frame.height),
            started: frame.capture_ntp_ms,
            last_motion: frame.capture_ntp_ms,
            still_since: None,
            tentative: None,
            anchor: point,
            moved: false,
            measured: TrackedTarget {
                point,
                velocity: Point::new(0.0, 0.0),
                capture_ntp_ms: frame.capture_ntp_ms,
                frame_generation: generation,
                display_id: frame.display_id,
                stationary_ms: None,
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

    pub fn pointer_expired(&self, at: u64) -> bool {
        at.saturating_sub(self.started) > MAX_TRACK_AGE_MS
    }

    fn stationary(&self) -> bool {
        self.measured.capture_ntp_ms - self.last_motion >= TRACK_REST_MS
    }

    fn rest_duration(&self, at: u64) -> Option<u32> {
        let ms = at.saturating_sub(self.still_since?);
        (self.last_motion > self.started && (TRACK_REST_MS..=MAX_TRACK_AGE_MS).contains(&ms))
            .then(|| u32::try_from(ms).expect("bounded observation lifetime"))
    }

    /// Once the pointer lease expires, keep only a fixed endpoint. No
    /// prediction, occlusion tolerance, reacquisition or movement is allowed.
    pub fn observe(&mut self, frame: &CapturedRgbaFrame) -> Result<bool, PlatformError> {
        let at = frame.capture_ntp_ms;
        if !self.pointer_expired(at) {
            return self.sample(frame);
        }
        let last = self.measured;
        if last.stationary_ms.is_none()
            || frame.display_id != last.display_id
            || (frame.width, frame.height) != self.dimensions
            || !(1..=MAX_GAP_MS).contains(&at.saturating_sub(last.capture_ntp_ms))
            || at.saturating_sub(self.last_motion) > MAX_TRACK_AGE_MS
        {
            return Err(PlatformError::StaleTarget);
        }
        let position = pixel(frame, last.point);
        if self.locate(frame, position, RADIUS, |_, _| 0)? != position {
            return Err(PlatformError::StaleTarget);
        }
        self.measured.capture_ntp_ms = at;
        self.measured.stationary_ms = self.rest_duration(at);
        self.measured.velocity = Point::new(0.0, 0.0);
        Ok(false)
    }

    pub fn verify_click(
        &mut self,
        decision: &CapturedRgbaFrame,
        frame: &CapturedRgbaFrame,
        point: Point,
    ) -> Result<(), PlatformError> {
        // Unlike observation, dispatch cannot coast through a gap or outlive the track.
        self.advance(frame)?;
        let on_target = |p: Point| (point.x - p.x).hypot(point.y - p.y) <= TRACK_TOLERANCE;
        if self.moved_since_decision()
            || !on_target(self.anchor)
            || !on_target(self.measured.point)
            || (decision.width, decision.height) != self.dimensions
            || decision.display_id != frame.display_id
            || self.context_changed(decision, frame)
        {
            return Err(PlatformError::StaleTarget);
        }
        Ok(())
    }

    fn context_changed(&self, decision: &CapturedRgbaFrame, current: &CapturedRgbaFrame) -> bool {
        if decision.rgba == current.rgba {
            return false;
        }
        let (x, y) = pixel(decision, self.anchor);
        let (row, column) = changed_bands(decision, current, (x, y));
        if row == column {
            return row;
        }
        // Identical controls stacked vertically belong to different rows,
        // and vice versa. If the layout is ambiguous check both bands.
        let r = self.radius;
        let reference_error = self.patch_error(decision, x, y);
        let repeated = |u: u32, v: u32| {
            x.abs_diff(u).max(y.abs_diff(v)) > 2 * r
                && self.patch_error(decision, u, v) <= reference_error + MATCH_MARGIN
        };
        let stacked = (r..decision.height - r).any(|v| repeated(x, v));
        let side_by_side = (r..decision.width - r).any(|u| repeated(u, y));
        stacked == side_by_side || (stacked && row) || (side_by_side && column)
    }

    fn confirm_departure(&mut self, at: u64, dx: i64, dy: i64) -> bool {
        // Both offsets start at the last confirmed position. Compare the
        // successive steps: seeing a stationary lookalike twice is not motion.
        let tentative = self.tentative.replace((at, dx, dy));
        tentative.is_some_and(|(before, ax, ay)| {
            let (bx, by) = (dx - ax, dy - ay);
            let dot = ax * bx + ay * by;
            at > before && dot > 0 && (ax * by - ay * bx).abs() * 2 <= dot
        })
    }

    fn patch_error(&self, frame: &CapturedRgbaFrame, x: u32, y: u32) -> u32 {
        let origin = ((y - self.radius) * frame.width + x - self.radius) as usize;
        let error: u32 = self
            .template
            .iter()
            .map(|&(offset, color)| difference(rgb(frame, origin + offset), color).min(255))
            .sum();
        error / u32::try_from(self.template.len()).expect("bounded template")
    }

    fn locate(
        &self,
        frame: &CapturedRgbaFrame,
        (px, py): (u32, u32),
        reach: u32,
        penalty: impl Fn(u32, u32) -> u32,
    ) -> Result<(u32, u32), PlatformError> {
        let x0 = px.saturating_sub(reach).max(self.radius);
        let y0 = py.saturating_sub(reach).max(self.radius);
        let x1 = (px + reach).min(frame.width - self.radius - 1);
        let y1 = (py + reach).min(frame.height - self.radius - 1);
        let cost = |x: u32, y: u32| self.patch_error(frame, x, y) + penalty(x, y);
        // Coarse search, then refine both candidates at thumbnail resolution.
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
        let residual = error - penalty(x, y);
        if residual > 76
            || residual * 5 >= self.contrast * 4
            || rival.is_some_and(|(score, _, _)| score <= error + MATCH_MARGIN)
        {
            return Err(PlatformError::StaleTarget);
        }
        Ok((x, y))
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
                self.still_since = None;
                self.measured.stationary_ms = None;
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
        let (x, y) = self.locate(frame, (px, py), reach, distance)?;
        let along = (i64::from(x) - i64::from(lx)) * dx + (i64::from(y) - i64::from(ly)) * dy;
        if lateral(x, y) > 8 || (travel > 6 && along < -2 * travel) {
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
        self.moved |= (point.x - self.anchor.x).hypot(point.y - self.anchor.y) > TRACK_TOLERANCE;
        if (x, y) == (lx, ly) {
            self.still_since.get_or_insert(frame.capture_ntp_ms);
        } else {
            self.last_motion = frame.capture_ntp_ms;
            self.still_since = Some(frame.capture_ntp_ms);
        }
        self.measured = TrackedTarget {
            point,
            velocity: Point::new(
                0.3 * last.velocity.x + 0.7 * (point.x - last.point.x) / seconds,
                0.3 * last.velocity.y + 0.7 * (point.y - last.point.y) / seconds,
            ),
            capture_ntp_ms: frame.capture_ntp_ms,
            stationary_ms: self.rest_duration(frame.capture_ntp_ms),
            ..last
        };
        Ok(())
    }
}

/// A small local positioning gesture can move a handle by much less than
/// the pointer. Measure it from the preflight and settled pixels, not the HID path.
pub(crate) struct DragProbe {
    source: TargetTrack,
    center: Option<TargetTrack>,
    destination: Option<TargetTrack>,
    to: Point,
}

impl DragProbe {
    pub fn new(
        before: &CapturedRgbaFrame,
        from: Point,
        to: Point,
        generation: u64,
    ) -> Option<Self> {
        let a = pixel(before, from);
        let b = pixel(before, to);
        let span = a.0.abs_diff(b.0).max(a.1.abs_diff(b.1));
        if !(2..=64).contains(&span) {
            return None;
        }
        // Dense sampling near the grab point prevents a stationary track or
        // bezel from dominating the motion of a small handle.
        let patch = |point| TargetTrack::from_patch(before, point, generation, DRAG_RADIUS, 1).ok();
        let source = patch(from)?;
        let center = TargetTrack::from_patch(before, from, generation, 3, 1).ok();
        let destination = (span > 2 * DRAG_RADIUS).then(|| patch(to)).flatten();
        Some(Self {
            source,
            center,
            destination,
            to,
        })
    }

    /// A stationary rail can dominate the larger template on one axis. Refine
    /// only around an already unambiguous match, never search for a new object.
    fn refine_grip(&self, frame: &CapturedRgbaFrame, coarse: (u32, u32)) -> (u32, u32) {
        let Some(center) = &self.center else {
            return coarse;
        };
        let r = center.radius;
        let error = |(x, y): (u32, u32)| {
            let origin = ((y - r) * frame.width + x - r) as usize;
            let mut total = 0;
            for &(offset, a) in center.template.iter() {
                let b = rgb(frame, origin + offset);
                // Channel spread ignores a common brightness shift and gives
                // a small colored handle more weight than a gray border.
                let [dr, dg, db] = std::array::from_fn(|i| i16::from(a[i]) - i16::from(b[i]));
                let spread = dr.max(dg).max(db).abs_diff(dr.min(dg).min(db));
                total += difference(a, b).min(255) + 2 * u32::from(spread);
            }
            total / u32::try_from(center.template.len()).expect("bounded template")
        };
        let (cx, cy) = coarse;
        let mut best = (u32::MAX, coarse);
        let mut second = u32::MAX;
        for y in cy - r..=cy + r {
            for x in cx - r..=cx + r {
                let cost = error((x, y));
                if cost < best.0 {
                    second = best.0;
                    best = (cost, (x, y));
                } else {
                    second = second.min(cost);
                }
            }
        }
        // Apply the same 80% contrast ceiling as `locate` to three units
        // of error (one RGB and two channel-spread terms).
        if best.0 + 4 < second && best.0 + 8 < error(coarse) && best.0 * 5 < 12 * center.contrast {
            best.1
        } else {
            coarse
        }
    }

    #[allow(clippy::cast_precision_loss)]
    pub fn measure(self, after: &CapturedRgbaFrame, generation: u64) -> Option<DragFeedback> {
        let initial = self.source.measured;
        if generation != initial.frame_generation
            || after.display_id != initial.display_id
            || (after.width, after.height) != self.source.dimensions
            || !(1..=2_000).contains(&after.capture_ntp_ms.saturating_sub(initial.capture_ntp_ms))
        {
            return None;
        }
        let (x, y) = pixel(after, initial.point);
        let (u, v) = pixel(after, self.to);
        let span = x.abs_diff(u).max(y.abs_diff(v));
        let center = (x.midpoint(u), y.midpoint(v));
        let coarse = self
            .source
            .locate(after, center, span / 2 + RADIUS, |_, _| 0)
            .ok()?;
        let (mx, my) = self.refine_grip(after, coarse);
        let displaced = |p: Point, dx: i64, dy: i64| {
            Point::new(
                p.x + dx as f32 * 1000.0 / (after.width - 1) as f32,
                p.y + dy as f32 * 1000.0 / (after.height - 1) as f32,
            )
        };
        let observed = displaced(
            initial.point,
            i64::from(mx) - i64::from(x),
            i64::from(my) - i64::from(y),
        );
        let destination = self.destination.and_then(|patch| {
            let (dx, dy) = patch.locate(after, (u, v), 2 * RADIUS, |_, _| 0).ok()?;
            (dx.abs_diff(mx).max(dy.abs_diff(my)) > DRAG_RADIUS).then(|| {
                displaced(
                    self.to,
                    i64::from(dx) - i64::from(u),
                    i64::from(dy) - i64::from(v),
                )
            })
        });
        Some(DragFeedback {
            display_id: after.display_id,
            frame_generation: generation,
            capture_ntp_ms: after.capture_ntp_ms,
            from: initial.point,
            to: self.to,
            observed,
            destination,
        })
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

/// Only the small region that timed out, not the full decision image.
pub(crate) struct CueMiss {
    generation: u64,
    display_id: u16,
    size: (u32, u32),
    at: u64,
    cue: VisualCue,
    pixels: Vec<(usize, [u8; 3])>,
}

impl CueMiss {
    fn record(frame: &CapturedRgbaFrame, generation: u64, cue: VisualCue) -> Self {
        let r = cue.region;
        let (x0, y0) = pixel(frame, Point::new(r.x1, r.y1));
        let (x1, y1) = pixel(frame, Point::new(r.x2, r.y2));
        let mut pixels = Vec::new();
        for y in y0..=y1 {
            for x in x0..=x1 {
                let offset = (y * frame.width + x) as usize;
                pixels.push((offset, rgb(frame, offset)));
            }
        }
        Self {
            generation,
            display_id: frame.display_id,
            size: (frame.width, frame.height),
            at: frame.capture_ntp_ms,
            cue,
            pixels,
        }
    }

    fn unchanged(&self, frame: &CapturedRgbaFrame, generation: u64, cue: VisualCue) -> bool {
        let a = self.cue.region;
        let b = cue.region;
        let width = a.x2.min(b.x2) - a.x1.max(b.x1);
        let height = a.y2.min(b.y2) - a.y1.max(b.y1);
        let area = ((a.x2 - a.x1) * (a.y2 - a.y1)).max((b.x2 - b.x1) * (b.y2 - b.y1));
        self.generation == generation
            && self.display_id == frame.display_id
            && self.size == (frame.width, frame.height)
            && frame.capture_ntp_ms >= self.at
            && frame.capture_ntp_ms - self.at <= 15_000
            && self.cue.color == cue.color
            && width > 0.0
            && height > 0.0
            && width * height >= 0.5 * area
            && self
                .pixels
                .iter()
                .filter(|&&(offset, c)| difference(rgb(frame, offset), c) > 64)
                .count()
                * 20
                <= self.pixels.len()
    }
}

/// Require the same changed pixels in two distinct post-command observations.
/// Return the confirming thumbnail as the reference for a dependent cue.
pub(crate) async fn wait_for_cue(
    scope: &CaptureScope,
    reference: &CapturedRgbaFrame,
    cue: VisualCue,
    miss: &mut Option<CueMiss>,
    check: impl Fn() -> Result<(), PlatformError>,
) -> Result<CapturedRgbaFrame, PlatformError> {
    if !cue.valid() {
        return Err(PlatformError::InputInjection("invalid visual cue".into()));
    }
    if current_unix_ms().abs_diff(reference.capture_ntp_ms) > MAX_TRACK_AGE_MS {
        return Err(PlatformError::StaleTarget);
    }
    let started = Instant::now();
    let deadline = started + Duration::from_millis(u64::from(cue.timeout_ms));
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
    if eligible.len() < required {
        return Err(PlatformError::InputInjection(
            "visual cue has too few eligible pixels for a new transition; key not pressed".into(),
        ));
    }
    if miss
        .as_ref()
        .is_some_and(|m| !m.unchanged(reference, scope.generation, cue))
    {
        *miss = None;
    }
    let mut latest = None;
    let mut peak = 0;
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
                let mut hits = 0;
                let adjacent = frame.capture_ntp_ms - last <= 150;
                for (offset, prior) in &mut eligible {
                    let hit = matches_color(rgb(&frame, *offset), cue.color);
                    hits += usize::from(hit);
                    confirmed += usize::from(adjacent && hit && *prior);
                    *prior = hit;
                }
                if confirmed >= required && Instant::now() < deadline {
                    return Ok(frame);
                }
                peak = peak.max(confirmed);
                // A possible first hit still needs its second frame, even in a
                // large region whose overall appearance has barely changed.
                if hits >= required
                    || miss
                        .as_ref()
                        .is_some_and(|m| !m.unchanged(&frame, scope.generation, cue))
                {
                    *miss = None;
                }
                if miss.is_some()
                    && latest.is_some()
                    && started.elapsed() >= Duration::from_millis(350)
                {
                    return Err(PlatformError::InputInjection(format!(
                        "repeated {} cue region is unchanged after timeout; key not pressed. Reposition before another wait.",
                        cue.color.name()
                    )));
                }
                last = frame.capture_ntp_ms;
                latest = Some(frame);
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    };
    if let Ok(result) = tokio::time::timeout_at(deadline, wait).await {
        return result;
    }
    *miss = latest
        .as_ref()
        .map(|f| CueMiss::record(f, scope.generation, cue));
    Err(PlatformError::InputInjection(format!(
        "visual cue not confirmed before timeout; key not pressed. Peak consecutive {} pixels: {peak} (need {required}). Check alignment before waiting again.",
        cue.color.name()
    )))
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
    fn drag_feedback_measures_partial_motion_and_a_separate_moving_destination() {
        let marker = |at, x, goal| {
            let mut frame = scene(at, &[(x, 48)]);
            for row in 43..=53 {
                for col in goal - 5..=goal + 5 {
                    let offset = (row * 161 + col) * 4;
                    frame.rgba[offset..offset + 4].copy_from_slice(&[20, 185, 245, 255]);
                }
            }
            frame
        };
        let seed = marker(100, 40, 88_usize);
        let probe = || {
            DragProbe::new(&seed, Point::new(250.0, 500.0), Point::new(550.0, 500.0), 9).unwrap()
        };
        let after = marker(510, 52, 96);
        let result = probe().measure(&after, 9).unwrap();
        assert_eq!(result.observed, Point::new(325.0, 500.0));
        assert_eq!(result.destination, Some(Point::new(600.0, 500.0)));
        assert!(probe().measure(&after, 10).is_none());
        assert!(probe().measure(&marker(3000, 52, 96), 9).is_none());
        assert!(probe().measure(&scene(510, &[]), 9).is_none());
        assert!(probe().measure(&seed, 9).is_none());
        assert!(
            probe()
                .measure(&scene(510, &[(40, 48), (80, 48)]), 9)
                .is_none()
        );
    }

    #[test]
    fn drag_feedback_follows_a_small_handle_not_its_stationary_frame() {
        let handle = |at, center: usize| {
            let mut frame = scene(at, &[]);
            for y in 36..=60_usize {
                for x in 28..=52_usize {
                    let edge = x.abs_diff(40).max(y.abs_diff(48));
                    if edge >= 10 || x.abs_diff(center) <= 2 && y.abs_diff(48) <= 2 {
                        let index = (y * 161 + x) * 4;
                        frame.rgba[index..index + 4].copy_from_slice(&[230, 230, 255, 255]);
                    }
                }
            }
            frame
        };
        let probe = DragProbe::new(
            &handle(100, 40),
            Point::new(250.0, 500.0),
            Point::new(350.0, 500.0),
            1,
        )
        .unwrap();
        let feedback = probe.measure(&handle(250, 42), 1).unwrap();
        assert_eq!(feedback.observed, Point::new(262.5, 500.0));
    }

    #[test]
    fn drag_feedback_does_not_snap_a_moving_handle_to_a_fixed_rail() {
        let handle = |at, cx: usize, cy: usize| {
            let mut frame = scene(at, &[]);
            for y in 40..=56_usize {
                for x in 16..=118_usize {
                    let color = if x.abs_diff(cx).max(y.abs_diff(cy)) <= 2 {
                        [60, 200, 245, 255]
                    } else if y.abs_diff(48) >= 6 {
                        [230, 230, 230, 255]
                    } else {
                        [35, 35, 35, 255]
                    };
                    let i = (y * 161 + x) * 4;
                    frame.rgba[i..i + 4].copy_from_slice(&color);
                }
            }
            frame
        };
        let before = handle(100, 40, 48);
        for (y, expected) in [(50, 520.833_3), (48, 500.0), (46, 479.166_7)] {
            let drag = DragProbe::new(
                &before,
                Point::new(250.0, 500.0),
                Point::new(375.0, 625.0),
                1,
            )
            .unwrap();
            let result = drag.measure(&handle(260, 44, y), 1).unwrap();
            assert!((result.observed.x - 275.0).abs() < 0.01);
            assert!((result.observed.y - expected).abs() < 0.01, "{result:?}");
        }
    }

    #[test]
    fn tracked_click_checks_the_item_not_just_the_glyph() {
        let point = Point::new(500.0, 500.0);
        let decision = scene(100, &[(80, 48), (80, 80), (16, 48), (32, 48)]);
        let track = TargetTrack::new(&decision, point, 1).unwrap();
        for (label, markers, allowed) in [
            ("unchanged", vec![(16, 48), (32, 48)], true),
            (
                "unrelated activity",
                vec![(16, 48), (32, 48), (130, 10)],
                true,
            ),
            ("row replaced", vec![(16, 48)], false),
            ("scrolled", vec![(16, 80), (32, 80)], false),
            (
                "other item updated",
                vec![(16, 48), (32, 48), (80, 16)],
                true,
            ),
        ] {
            let mut centers = vec![(80, 48), (80, 80)];
            centers.extend(markers);
            let after = scene(170, &centers);
            assert!(!crate::observation::target_changed(
                &decision, &after, point
            ));
            assert_eq!(
                track.clone().verify_click(&decision, &after, point).is_ok(),
                allowed,
                "{label}"
            );
        }
        let cards = scene(100, &[(80, 48), (120, 48), (80, 16)]);
        let scrolled = scene(170, &[(80, 48), (120, 48), (120, 16)]);
        assert!(
            TargetTrack::new(&cards, point, 1)
                .unwrap()
                .verify_click(&cards, &scrolled, point)
                .is_err()
        );
    }

    #[test]
    fn a_settled_endpoint_can_be_rechecked_but_never_extends_pointer_motion() {
        let now = 10_000;
        let start = now - MAX_TRACK_AGE_MS - 400;
        let mut track =
            TargetTrack::new(&scene(start, &[(40, 48)]), Point::new(250.0, 500.0), 1).unwrap();
        for i in 1..=6 {
            track
                .observe(&scene(
                    start + i * 100,
                    &[(40 + 5 * usize::try_from(i).unwrap(), 48)],
                ))
                .unwrap();
        }
        track.begin_turn();
        for dt in (700..=8_300).step_by(100) {
            assert!(!track.observe(&scene(start + dt, &[(70, 48)])).unwrap());
            if dt == 800 {
                assert_eq!(track.measured.stationary_ms, Some(200));
                track.begin_turn();
                let decision = scene(start + dt, &[(70, 48)]);
                let next = scene(start + dt + 50, &[(70, 48)]);
                assert!(
                    track
                        .clone()
                        .verify_click(&decision, &next, track.anchor)
                        .is_ok()
                );
                assert!(
                    track
                        .clone()
                        .verify_click(&decision, &next, Point::new(490.0, 500.0))
                        .is_err()
                );
            }
        }
        let point = track.measured.point;
        let decision = scene(now - 100, &[(70, 48)]);
        let still = scene(now, &[(70, 48)]);
        assert!(
            track
                .clone()
                .verify_click(&decision, &still, point)
                .is_err()
        );
        track.begin_turn();
        assert!(
            track
                .clone()
                .verify_click(&decision, &still, point)
                .is_err(),
            "a fresh measurement cannot renew the original input lease"
        );
        for changed in [
            scene(now, &[(72, 48)]),
            scene(now, &[]),
            scene(now + 180, &[(70, 48)]),
        ] {
            assert!(track.clone().observe(&changed).is_err());
        }
        assert!(!track.observe(&still).unwrap());
        assert!(track.observe(&scene(now + 201, &[(70, 48)])).is_err());
        assert_eq!(track.measured.capture_ntp_ms, now);
    }

    #[test]
    fn missed_cues_expire_and_require_the_same_unchanged_neighborhood() {
        let mut cue = VisualCue {
            color: CueColor::Green,
            region: skydive_proto::Rect::new(400.0, 400.0, 590.0, 590.0),
            timeout_ms: 5000,
        };
        let miss = CueMiss::record(&scene(200, &[]), 1, cue);
        cue.region.x1 += 20.0;
        assert!(miss.unchanged(&scene(800, &[(30, 30)]), 1, cue));
        assert!(!miss.unchanged(&scene(800, &[(80, 48)]), 1, cue));
        assert!(!miss.unchanged(&scene(800, &[]), 2, cue));
        assert!(!miss.unchanged(&scene(16_000, &[]), 1, cue));
        cue.color = CueColor::Blue;
        assert!(!miss.unchanged(&scene(800, &[]), 1, cue));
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
    fn a_stationary_neighbor_cannot_inherit_a_removed_track() {
        let mut track = TargetTrack::new(
            &scene(100, &[(80, 48), (80, 80)]),
            Point::new(500.0, 500.0),
            1,
        )
        .unwrap();
        for at in [150, 200, 250, 300] {
            assert!(!track.sample(&scene(at, &[(80, 48), (80, 80)])).unwrap());
        }
        let last = track.measured;
        for at in [350, 400, 450] {
            assert!(!track.sample(&scene(at, &[(80, 80)])).unwrap());
        }
        assert!(track.sample(&scene(500, &[(80, 80)])).is_err());
        assert_eq!(track.measured, last);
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

    #[test]
    fn prepared_paths_need_the_original_patch_and_a_recent_unambiguous_match() {
        let start = scene(100, &[(40, 48)]);
        let point = Point::new(250.0, 500.0);
        let mut pending = PendingTracks::new(start.capture_ntp_ms);
        let mut detector = crate::SettlementDetector::default();
        detector.push_rgba_frame(161, 97, &start.rgba);
        let mut prev = start.clone();
        for (at, x) in [(150, 50), (200, 60), (250, 70), (300, 80)] {
            let current = scene(at, &[(x, 48)]);
            let diff = detector.push_rgba_frame(161, 97, &current.rgba);
            pending.seed(&prev, &current, &diff, 1);
            pending.advance(&current);
            prev = current;
        }
        let build = || TargetTrack::new(&start, point, 1).unwrap();
        let mut bound = build();
        pending.bind(&mut bound, &start, &prev).unwrap();
        assert_eq!(bound.measured.point, Point::new(500.0, 500.0));
        assert!(
            pending
                .bind(&mut build(), &scene(100, &[(46, 48)]), &prev)
                .is_err()
        );
        assert!(
            pending
                .bind(&mut build(), &start, &scene(300, &[(64, 48), (96, 48)]))
                .is_err()
        );
        assert!(
            pending
                .bind(
                    &mut TargetTrack::new(&start, point, 2).unwrap(),
                    &start,
                    &prev
                )
                .is_err()
        );
        let gap = scene(601, &[(80, 48)]);
        pending.advance(&gap);
        assert!(pending.bind(&mut build(), &start, &gap).is_err());
    }
}
