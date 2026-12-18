//! Window-anchored screen annotation tracker (`InkTracking`).
//!
//! Anchors overlay drawings (`box`, `circle`, `line`, `arrow`, `platter`, `label`, `ink`)
//! to a target window's geometry so annotations move and scale smoothly when the user drags
//! or resizes the target application window.

use std::collections::HashMap;

use skydive_proto::{CommandBody, Point, Rect, RectPx};

/// Annotation anchored to a target window's bounds at creation time.
#[derive(Debug, Clone, PartialEq)]
pub struct AnchoredAnnotation {
    /// Stable overlay annotation identifier.
    pub id: u64,
    /// Window identifier key (for example `"hwnd:12345"` or `"app:Excel"`).
    pub window_key: String,
    /// Target window bounds when the annotation was attached.
    pub initial_window: RectPx,
    /// Display bounds (`width`, `height`) used to convert between logical pixels and `[0, 1000]`.
    pub display_size: (u32, u32),
    /// Original model-space `[0, 1000]` command primitive.
    pub original_command: CommandBody,
}

/// Tracks active screen annotations anchored to target application windows.
#[derive(Debug, Default)]
pub struct InkTracker {
    next_id: u64,
    annotations: Vec<AnchoredAnnotation>,
    last_window_bounds: HashMap<String, RectPx>,
}

impl InkTracker {
    /// Creates an empty [`InkTracker`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Attaches a drawing `command` to `window_key` with `window_bounds` on `display_size`.
    ///
    /// Returns the assigned annotation ID.
    pub fn attach(
        &mut self,
        window_key: impl Into<String>,
        window_bounds: RectPx,
        display_size: (u32, u32),
        command: CommandBody,
    ) -> u64 {
        self.next_id += 1;
        let id = self.next_id;
        let key = window_key.into();
        self.last_window_bounds.insert(key.clone(), window_bounds);
        self.annotations.push(AnchoredAnnotation {
            id,
            window_key: key,
            initial_window: window_bounds,
            display_size,
            original_command: command,
        });
        id
    }

    /// Updates the live geometry of `window_key` and returns all transformed `(id, CommandBody)`
    /// annotations whose screen positions changed.
    pub fn update_window_bounds(
        &mut self,
        window_key: &str,
        new_bounds: RectPx,
    ) -> Vec<(u64, CommandBody)> {
        if self.last_window_bounds.get(window_key) == Some(&new_bounds) {
            return Vec::new();
        }
        self.last_window_bounds
            .insert(window_key.to_owned(), new_bounds);

        let mut updated = Vec::new();
        for ann in &self.annotations {
            if ann.window_key != window_key {
                continue;
            }
            let transformed = transform_command_for_window(
                &ann.original_command,
                ann.initial_window,
                new_bounds,
                ann.display_size,
            );
            updated.push((ann.id, transformed));
        }
        updated
    }

    /// Removes a single annotation by ID.
    pub fn dismiss(&mut self, id: u64) -> bool {
        let before = self.annotations.len();
        self.annotations.retain(|a| a.id != id);
        self.annotations.len() != before
    }

    /// Detaches all annotations anchored to `window_key` (for example when the window closes).
    pub fn detach_window(&mut self, window_key: &str) -> Vec<u64> {
        let mut removed = Vec::new();
        self.annotations.retain(|a| {
            if a.window_key == window_key {
                removed.push(a.id);
                false
            } else {
                true
            }
        });
        self.last_window_bounds.remove(window_key);
        removed
    }

    /// Clears all tracked annotations.
    pub fn clear(&mut self) {
        self.annotations.clear();
        self.last_window_bounds.clear();
    }

    /// Returns the number of active tracked annotations.
    pub fn len(&self) -> usize {
        self.annotations.len()
    }

    /// Returns `true` if no annotations are currently tracked.
    pub fn is_empty(&self) -> bool {
        self.annotations.is_empty()
    }
}

/// Transforms a normalized `[0, 1000]` drawing command from `old_win` geometry into `new_win` geometry.
#[allow(clippy::cast_precision_loss)]
pub fn transform_command_for_window(
    cmd: &CommandBody,
    old_win: RectPx,
    new_win: RectPx,
    display_size: (u32, u32),
) -> CommandBody {
    if old_win.width == 0 || old_win.height == 0 || new_win.width == 0 || new_win.height == 0 {
        return cmd.clone();
    }
    let disp_w = display_size.0.max(1) as f32;
    let disp_h = display_size.1.max(1) as f32;
    let scale_x = new_win.width as f32 / old_win.width as f32;
    let scale_y = new_win.height as f32 / old_win.height as f32;

    let remap = |pt: Point| -> Point {
        let px = (pt.x / 1000.0) * disp_w;
        let py = (pt.y / 1000.0) * disp_h;
        let rel_x = (px - old_win.x as f32) / (old_win.width as f32);
        let rel_y = (py - old_win.y as f32) / (old_win.height as f32);
        let out_x = new_win.x as f32 + rel_x * (new_win.width as f32);
        let out_y = new_win.y as f32 + rel_y * (new_win.height as f32);
        Point::new(
            ((out_x / disp_w) * 1000.0).clamp(0.0, 1000.0),
            ((out_y / disp_h) * 1000.0).clamp(0.0, 1000.0),
        )
    };

    match cmd {
        CommandBody::Box { rect, color } => {
            let p1 = remap(Point::new(rect.x1, rect.y1));
            let p2 = remap(Point::new(rect.x2, rect.y2));
            CommandBody::Box {
                rect: Rect {
                    x1: p1.x,
                    y1: p1.y,
                    x2: p2.x,
                    y2: p2.y,
                },
                color: color.clone(),
            }
        }
        CommandBody::Circle {
            center,
            radius,
            color,
        } => CommandBody::Circle {
            center: remap(*center),
            radius: (*radius) * f32::midpoint(scale_x, scale_y),
            color: color.clone(),
        },
        CommandBody::Line { from, to, color } => CommandBody::Line {
            from: remap(*from),
            to: remap(*to),
            color: color.clone(),
        },
        CommandBody::Arrow { from, to, color } => CommandBody::Arrow {
            from: remap(*from),
            to: remap(*to),
            color: color.clone(),
        },
        CommandBody::Platter {
            at,
            markdown,
            bg_color,
            text_color,
        } => CommandBody::Platter {
            at: remap(*at),
            markdown: markdown.clone(),
            bg_color: bg_color.clone(),
            text_color: text_color.clone(),
        },
        CommandBody::Label { title, at } => CommandBody::Label {
            title: title.clone(),
            at: at.map(remap),
        },
        CommandBody::Ink {
            points,
            tool,
            color,
        } => CommandBody::Ink {
            points: points.iter().copied().map(remap).collect(),
            tool: *tool,
            color: color.clone(),
        },
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use skydive_proto::InkTool;

    use super::*;

    #[test]
    fn ink_tracker_translates_and_scales_box_and_ink_with_window_movement() {
        let mut tracker = InkTracker::new();
        let initial = RectPx {
            x: 100,
            y: 100,
            width: 400,
            height: 200,
        };
        let disp = (1000, 1000);
        // Box covering the center half of `initial`: x=[200..400], y=[150..250] => norm [200..400, 150..250]
        let id_box = tracker.attach(
            "win:editor",
            initial,
            disp,
            CommandBody::Box {
                rect: Rect {
                    x1: 200.0,
                    y1: 150.0,
                    x2: 400.0,
                    y2: 250.0,
                },
                color: Some("#22D3EE".to_owned()),
            },
        );
        let id_ink = tracker.attach(
            "win:editor",
            initial,
            disp,
            CommandBody::Ink {
                points: vec![Point::new(100.0, 100.0), Point::new(500.0, 300.0)],
                tool: InkTool::Pen,
                color: None,
            },
        );
        assert_eq!(tracker.len(), 2);

        // Move window by (+200, +300) without resizing.
        let moved = RectPx {
            x: 300,
            y: 400,
            width: 400,
            height: 200,
        };
        let updates = tracker.update_window_bounds("win:editor", moved);
        assert_eq!(updates.len(), 2);

        // Same bounds again yields empty delta.
        assert!(tracker.update_window_bounds("win:editor", moved).is_empty());

        let (_, updated_box) = updates.iter().find(|(id, _)| *id == id_box).unwrap();
        if let CommandBody::Box { rect, .. } = updated_box {
            assert!((rect.x1 - 400.0).abs() < 0.1);
            assert!((rect.y1 - 450.0).abs() < 0.1);
            assert!((rect.x2 - 600.0).abs() < 0.1);
            assert!((rect.y2 - 550.0).abs() < 0.1);
        } else {
            panic!("expected Box");
        }

        let (_, updated_ink) = updates.iter().find(|(id, _)| *id == id_ink).unwrap();
        if let CommandBody::Ink { points, .. } = updated_ink {
            assert!((points[0].x - 300.0).abs() < 0.1);
            assert!((points[0].y - 400.0).abs() < 0.1);
            assert!((points[1].x - 700.0).abs() < 0.1);
            assert!((points[1].y - 600.0).abs() < 0.1);
        } else {
            panic!("expected Ink");
        }

        assert_eq!(tracker.detach_window("win:editor").len(), 2);
        assert!(tracker.is_empty());
    }
}
