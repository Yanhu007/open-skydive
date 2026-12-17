//! Cross-platform 9-pass Accessibility/UIA structural compaction pipeline,
//! Electron/Chromium lazy-AX detection (`AXEnablementAssertion`), and incremental
//! accessibility tree diffing (`AxDiffTracker`).

use std::collections::HashSet;
use std::fmt::Write as _;

use crate::events::{InteractiveNode, RectPx};

/// Maximum number of compacted interactive nodes emitted per snapshot.
pub const MAX_COMPACT_AX_NODES: usize = 64;

/// Maximum label length before truncation during whitespace compaction.
const MAX_LABEL_CHARS: usize = 120;

/// Known macOS/cross-platform Electron and Chromium app name tokens whose accessibility
/// trees remain lazy until `AXManualAccessibility` / `AXEnhancedUserInterface` is enabled.
const ELECTRON_OR_CHROMIUM_APPS: &[&str] = &[
    "code",
    "visual studio code",
    "cursor",
    "chrome",
    "chromium",
    "edge",
    "arc",
    "brave",
    "slack",
    "discord",
    "notion",
    "obsidian",
    "figma",
    "chatgpt",
    "electron",
    "spotify",
    "teams",
    "linear",
];

/// Returns `true` if `app_name` matches a known Electron or Chromium application whose
/// accessibility tree benefits from proactive activation (`AXManualAccessibility` /
/// `AXEnhancedUserInterface` on macOS).
pub fn is_electron_or_chromium_app(app_name: &str) -> bool {
    let lower = app_name.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    ELECTRON_OR_CHROMIUM_APPS
        .iter()
        .any(|needle| lower.contains(needle))
}

/// Applies a deterministic 9-pass structural compaction pipeline to raw OS accessibility nodes:
///
/// 1. Prune zero-area and offscreen subtrees outside `window_bounds` (with scroll margin).
/// 2. Prune unnamed disabled decorative elements.
/// 3. Flatten redundant layout containers (`AXGroup`, `Pane`, `AXScrollArea`, etc.).
/// 4. Normalize verbose macOS/Windows roles to concise canonical role tokens.
/// 5. Associate adjacent static text labels with unnamed interactive controls.
/// 6. Convert link controls into compact Markdown `[label](url)` notation.
/// 7. Collapse whitespace/newlines and bound overly long labels.
/// 8. Deduplicate identical `(role, name, bounds)` entries.
/// 9. Sort deterministically in reading order and enforce `MAX_COMPACT_AX_NODES`.
pub fn compact_accessibility_nodes(
    raw_nodes: &[InteractiveNode],
    window_bounds: RectPx,
) -> Vec<InteractiveNode> {
    // Pass 1 & 2: Prune zero-area / offscreen elements and unnamed disabled chrome.
    let mut nodes: Vec<InteractiveNode> = raw_nodes
        .iter()
        .filter(|n| n.bounds.width > 0 && n.bounds.height > 0)
        .filter(|n| within_window_margin(n.bounds, window_bounds))
        .filter(|n| n.enabled || !n.name.trim().is_empty())
        .cloned()
        .collect();

    // Pass 3: Flatten redundant layout containers when empty or shadowed by an interactive child.
    let interactive_boxes: Vec<RectPx> = nodes
        .iter()
        .filter(|n| !is_layout_container_role(&n.role))
        .map(|n| n.bounds)
        .collect();
    nodes.retain(|n| {
        if !is_layout_container_role(&n.role) {
            return true;
        }
        let has_label = !n.name.trim().is_empty();
        let wraps_child = interactive_boxes
            .iter()
            .any(|child| rect_contains(n.bounds, *child));
        has_label && !wraps_child
    });

    // Pass 4: Normalize cross-platform roles.
    for n in &mut nodes {
        n.role = normalize_role(&n.role).to_owned();
    }

    // Pass 5: Associate nearby static `Text` labels to unnamed controls (`Edit`, `CheckBox`, etc.).
    let label_candidates: Vec<(usize, String, RectPx)> = nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| n.role == "Text" && !n.name.trim().is_empty())
        .map(|(i, n)| (i, n.name.trim().to_owned(), n.bounds))
        .collect();

    let mut consumed_labels: HashSet<usize> = HashSet::new();
    for node in &mut nodes {
        if !node.name.trim().is_empty() || !is_labelable_control(&node.role) {
            continue;
        }
        let ctrl_bounds = node.bounds;
        let mut best: Option<(usize, i32, &str)> = None;
        for (lbl_idx, lbl_text, lbl_bounds) in &label_candidates {
            if consumed_labels.contains(lbl_idx) {
                continue;
            }
            if let Some(dist) = adjacent_label_distance(*lbl_bounds, ctrl_bounds)
                && best.is_none_or(|(_, best_d, _)| dist < best_d)
            {
                best = Some((*lbl_idx, dist, lbl_text.as_str()));
            }
        }
        if let Some((lbl_idx, _, lbl_text)) = best {
            lbl_text.clone_into(&mut node.name);
            consumed_labels.insert(lbl_idx);
        }
    }
    if !consumed_labels.is_empty() {
        let mut kept = Vec::with_capacity(nodes.len() - consumed_labels.len());
        for (idx, n) in nodes.into_iter().enumerate() {
            if !consumed_labels.contains(&idx) {
                kept.push(n);
            }
        }
        nodes = kept;
    }

    // Pass 6 & 7: Compact links to Markdown, collapse whitespace, and cap label length.
    for n in &mut nodes {
        n.name = collapse_and_cap_text(&n.name, MAX_LABEL_CHARS);
        if n.role == "Link" {
            n.name = compact_link_markdown(&n.name);
        }
    }

    // Pass 8: Deduplicate identical `(role, name, bounds)` entries.
    let mut seen: HashSet<(String, String, i32, i32, u32, u32)> = HashSet::new();
    nodes.retain(|n| {
        seen.insert((
            n.role.clone(),
            n.name.clone(),
            n.bounds.x,
            n.bounds.y,
            n.bounds.width,
            n.bounds.height,
        ))
    });

    // Pass 9: Deterministic reading-order sort and hard node cap.
    nodes.sort_by(|a, b| {
        let row_a = a.bounds.y.div_euclid(12);
        let row_b = b.bounds.y.div_euclid(12);
        row_a
            .cmp(&row_b)
            .then_with(|| a.bounds.x.cmp(&b.bounds.x))
            .then_with(|| a.role.cmp(&b.role))
            .then_with(|| a.name.cmp(&b.name))
    });
    nodes.truncate(MAX_COMPACT_AX_NODES);
    nodes
}

/// Result of diffing a compacted accessibility snapshot against the prior turn's snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AxTreeDiff {
    /// Application name for the current snapshot.
    pub frontmost_app: String,
    /// `true` when this is the first snapshot or the frontmost app changed (emit full table).
    pub is_full_snapshot: bool,
    /// Newly appeared nodes (or all nodes when `is_full_snapshot == true`).
    pub added: Vec<InteractiveNode>,
    /// Nodes present previously that disappeared.
    pub removed: Vec<InteractiveNode>,
    /// Nodes whose state/bounds changed `(before, after)`.
    pub changed: Vec<(InteractiveNode, InteractiveNode)>,
    /// Count of identical nodes carried over unchanged from the prior snapshot.
    pub unchanged_count: usize,
}

/// Stateful per-session tracker computing incremental AX/UIA diffs to protect KV-cache budgets.
#[derive(Debug, Default, Clone)]
pub struct AxDiffTracker {
    last_app: Option<String>,
    last_nodes: Vec<InteractiveNode>,
}

impl AxDiffTracker {
    /// Creates an empty tracker.
    pub const fn new() -> Self {
        Self {
            last_app: None,
            last_nodes: Vec::new(),
        }
    }

    /// Clears stored history (e.g., on session reset).
    pub fn reset(&mut self) {
        self.last_app = None;
        self.last_nodes.clear();
    }

    /// Compacts `raw_nodes` and computes an [`AxTreeDiff`] relative to the previous snapshot.
    pub fn update(
        &mut self,
        frontmost_app: &str,
        window_bounds: RectPx,
        raw_nodes: &[InteractiveNode],
    ) -> AxTreeDiff {
        let compacted = compact_accessibility_nodes(raw_nodes, window_bounds);
        let same_app = self
            .last_app
            .as_deref()
            .is_some_and(|prev| prev.eq_ignore_ascii_case(frontmost_app));

        if !same_app || self.last_nodes.is_empty() {
            self.last_app = Some(frontmost_app.to_owned());
            self.last_nodes.clone_from(&compacted);
            return AxTreeDiff {
                frontmost_app: frontmost_app.to_owned(),
                is_full_snapshot: true,
                added: compacted,
                removed: Vec::new(),
                changed: Vec::new(),
                unchanged_count: 0,
            };
        }

        let prev = &self.last_nodes;
        let mut matched_prev = vec![false; prev.len()];
        let mut matched_curr = vec![false; compacted.len()];
        let mut unchanged_count = 0usize;

        // First pass: exact equality matches.
        for (ci, curr) in compacted.iter().enumerate() {
            for (pi, old) in prev.iter().enumerate() {
                if !matched_prev[pi] && curr == old {
                    matched_prev[pi] = true;
                    matched_curr[ci] = true;
                    unchanged_count += 1;
                    break;
                }
            }
        }

        // Second pass: match modified controls sharing `(role, name)` (non-empty name) or `(role, same x/y)`.
        let mut changed = Vec::new();
        for (ci, curr) in compacted.iter().enumerate() {
            if matched_curr[ci] {
                continue;
            }
            for (pi, old) in prev.iter().enumerate() {
                if matched_prev[pi] || curr.role != old.role {
                    continue;
                }
                let same_named = !curr.name.is_empty() && curr.name == old.name;
                let same_origin = (curr.bounds.x - old.bounds.x).abs() <= 4
                    && (curr.bounds.y - old.bounds.y).abs() <= 4;
                if same_named || same_origin {
                    matched_prev[pi] = true;
                    matched_curr[ci] = true;
                    changed.push((old.clone(), curr.clone()));
                    break;
                }
            }
        }

        let added: Vec<InteractiveNode> = compacted
            .iter()
            .enumerate()
            .filter(|(ci, _)| !matched_curr[*ci])
            .map(|(_, n)| n.clone())
            .collect();
        let removed: Vec<InteractiveNode> = prev
            .iter()
            .enumerate()
            .filter(|(pi, _)| !matched_prev[*pi])
            .map(|(_, n)| n.clone())
            .collect();

        self.last_app = Some(frontmost_app.to_owned());
        self.last_nodes = compacted;

        AxTreeDiff {
            frontmost_app: frontmost_app.to_owned(),
            is_full_snapshot: false,
            added,
            removed,
            changed,
            unchanged_count,
        }
    }
}

/// Formats an [`AxTreeDiff`] as a concise model-ready prompt table or incremental diff block.
pub fn format_ax_diff(diff: &AxTreeDiff, consecutive_inspects: u8) -> String {
    let mut out = if diff.is_full_snapshot {
        let mut s = format!("app={}, nodes={}", diff.frontmost_app, diff.added.len());
        for (idx, node) in diff.added.iter().take(48).enumerate() {
            write_numbered_node_line(&mut s, "-", idx + 1, node);
        }
        s
    } else {
        let mut s = format!(
            "app={} [AX diff: +{} ~{} -{} unchanged={}]",
            diff.frontmost_app,
            diff.added.len(),
            diff.changed.len(),
            diff.removed.len(),
            diff.unchanged_count
        );
        for node in diff.added.iter().take(24) {
            write_node_line(&mut s, "+", node);
        }
        for (_before, after) in diff.changed.iter().take(16) {
            write_node_line(&mut s, "~", after);
        }
        for node in diff.removed.iter().take(12) {
            write_node_line(&mut s, "-", node);
        }
        s
    };

    if consecutive_inspects >= 1 {
        out.push_str(
            "\n[Note: UIA/AX snapshot already provided; rely on the screenshot and nodes above rather than repeating inspect.]",
        );
    }
    out
}

fn write_numbered_node_line(out: &mut String, prefix: &str, id: usize, node: &InteractiveNode) {
    let state = if node.is_password {
        " [pw]"
    } else if !node.enabled {
        " [disabled]"
    } else {
        ""
    };
    let _ = write!(
        out,
        "\n{prefix} #{id} {} {:?}{state} @({},{},{}x{})",
        node.role, node.name, node.bounds.x, node.bounds.y, node.bounds.width, node.bounds.height
    );
}

fn write_node_line(out: &mut String, prefix: &str, node: &InteractiveNode) {
    let state = if node.is_password {
        " [pw]"
    } else if !node.enabled {
        " [disabled]"
    } else {
        ""
    };
    let _ = write!(
        out,
        "\n{prefix} {} {:?}{state} @({},{},{}x{})",
        node.role, node.name, node.bounds.x, node.bounds.y, node.bounds.width, node.bounds.height
    );
}

fn within_window_margin(node: RectPx, win: RectPx) -> bool {
    if win.width == 0 || win.height == 0 {
        return true;
    }
    let margin = 240i32;
    let win_right = win
        .x
        .saturating_add(i32::try_from(win.width).unwrap_or(i32::MAX))
        .saturating_add(margin);
    let win_bottom = win
        .y
        .saturating_add(i32::try_from(win.height).unwrap_or(i32::MAX))
        .saturating_add(margin);
    let node_right = node
        .x
        .saturating_add(i32::try_from(node.width).unwrap_or(i32::MAX));
    let node_bottom = node
        .y
        .saturating_add(i32::try_from(node.height).unwrap_or(i32::MAX));
    node_right >= win.x.saturating_sub(margin)
        && node.x <= win_right
        && node_bottom >= win.y.saturating_sub(margin)
        && node.y <= win_bottom
}

fn is_layout_container_role(role: &str) -> bool {
    matches!(
        role,
        "AXGroup"
            | "AXScrollArea"
            | "AXSplitGroup"
            | "AXLayoutArea"
            | "AXGenericElement"
            | "AXWebArea"
            | "Pane"
            | "Group"
            | "Custom"
            | "Container"
            | "Document"
    )
}

fn normalize_role(role: &str) -> &str {
    match role {
        "AXButton" | "Button" | "AXMenuButton" => "Button",
        "AXCheckBox" | "CheckBox" => "CheckBox",
        "AXRadioButton" | "RadioButton" => "Radio",
        "AXPopUpButton" | "AXComboBox" | "ComboBox" => "ComboBox",
        "AXTextField" | "AXTextArea" | "Edit" => "Edit",
        "AXSecureTextField" => "PasswordEdit",
        "AXStaticText" | "Text" => "Text",
        "AXLink" | "Hyperlink" | "Link" => "Link",
        "AXMenuItem" | "MenuItem" => "MenuItem",
        "AXTabGroup" | "TabItem" => "Tab",
        "AXSlider" | "Slider" => "Slider",
        "AXSwitch" => "Switch",
        "AXRow" | "ListItem" => "ListItem",
        "TreeItem" | "AXDisclosureTriangle" => "TreeItem",
        other => other,
    }
}

fn is_labelable_control(norm_role: &str) -> bool {
    matches!(
        norm_role,
        "Edit" | "PasswordEdit" | "CheckBox" | "Radio" | "ComboBox" | "Slider" | "Switch"
    )
}

fn rect_contains(outer: RectPx, inner: RectPx) -> bool {
    if outer == inner {
        return false;
    }
    let outer_r = outer
        .x
        .saturating_add(i32::try_from(outer.width).unwrap_or(i32::MAX));
    let outer_b = outer
        .y
        .saturating_add(i32::try_from(outer.height).unwrap_or(i32::MAX));
    let inner_r = inner
        .x
        .saturating_add(i32::try_from(inner.width).unwrap_or(i32::MAX));
    let inner_b = inner
        .y
        .saturating_add(i32::try_from(inner.height).unwrap_or(i32::MAX));
    inner.x >= outer.x && inner.y >= outer.y && inner_r <= outer_r && inner_b <= outer_b
}

fn adjacent_label_distance(label: RectPx, ctrl: RectPx) -> Option<i32> {
    let lbl_r = label
        .x
        .saturating_add(i32::try_from(label.width).unwrap_or(0));
    let lbl_b = label
        .y
        .saturating_add(i32::try_from(label.height).unwrap_or(0));
    let lbl_cy = label.y + i32::try_from(label.height / 2).unwrap_or(0);
    let ctrl_cy = ctrl.y + i32::try_from(ctrl.height / 2).unwrap_or(0);

    // Case 1: Label immediately to the left of the control on the same horizontal row.
    let horiz_gap = ctrl.x - lbl_r;
    if (-8..=48).contains(&horiz_gap) && (lbl_cy - ctrl_cy).abs() <= 18 {
        return Some(horiz_gap.abs() + (lbl_cy - ctrl_cy).abs());
    }
    // Case 2: Label immediately above the control aligned horizontally.
    let vert_gap = ctrl.y - lbl_b;
    if (-4..=28).contains(&vert_gap) && (label.x - ctrl.x).abs() <= 36 {
        return Some(vert_gap.abs() + (label.x - ctrl.x).abs() + 20);
    }
    None
}

fn collapse_and_cap_text(raw: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut prev_space = false;
    for ch in raw.trim().chars() {
        if ch.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    if out.chars().count() > max_chars {
        let mut truncated: String = out.chars().take(max_chars.saturating_sub(1)).collect();
        truncated.push('…');
        truncated
    } else {
        out
    }
}

fn compact_link_markdown(name: &str) -> String {
    if name.starts_with('[') && name.contains("](") {
        return name.to_owned();
    }
    if let Some(http_idx) = name.find("http://").or_else(|| name.find("https://")) {
        let label = name[..http_idx]
            .trim()
            .trim_end_matches(&['-', ':', '|', '('][..])
            .trim();
        let raw_url = name[http_idx..]
            .split_whitespace()
            .next()
            .unwrap_or("")
            .trim_end_matches(&[')', ',', ';'][..]);
        let clean_url = raw_url.split('?').next().unwrap_or(raw_url);
        if label.is_empty() {
            format!("[{clean_url}]({clean_url})")
        } else {
            format!("[{label}]({clean_url})")
        }
    } else if !name.is_empty() {
        format!("[{name}]")
    } else {
        String::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(role: &str, name: &str, x: i32, y: i32, w: u32, h: u32) -> InteractiveNode {
        InteractiveNode {
            role: role.to_owned(),
            name: name.to_owned(),
            bounds: RectPx {
                x,
                y,
                width: w,
                height: h,
            },
            enabled: true,
            is_password: false,
        }
    }

    #[test]
    fn electron_chromium_detection_matches_known_apps() {
        assert!(is_electron_or_chromium_app("Visual Studio Code"));
        assert!(is_electron_or_chromium_app("Google Chrome"));
        assert!(is_electron_or_chromium_app("Slack"));
        assert!(!is_electron_or_chromium_app("Calculator"));
    }

    #[test]
    fn nine_pass_compaction_prunes_flattens_associates_labels_and_formats_links() {
        let win = RectPx {
            x: 0,
            y: 0,
            width: 1200,
            height: 800,
        };
        let raw = vec![
            // Zero-area & offscreen (pruned in pass 1)
            node("AXButton", "Hidden", 10, 10, 0, 20),
            node("AXButton", "Offscreen", 5000, 10, 80, 24),
            // Redundant layout container wrapping a real button (flattened in pass 3)
            node("AXGroup", "Toolbar", 0, 0, 400, 100),
            node("AXButton", "Save", 20, 20, 60, 24),
            // Duplicate of Save (deduped in pass 8)
            node("AXButton", "Save", 20, 20, 60, 24),
            // Static label immediately left of unnamed Edit (associated in pass 5)
            node("AXStaticText", "Email", 20, 80, 50, 20),
            node("AXTextField", "", 80, 78, 180, 24),
            // Link compacted to markdown with query stripped (pass 6)
            node(
                "AXLink",
                "Docs https://example.com/guide?utm_source=abc",
                20,
                140,
                140,
                20,
            ),
        ];

        let compact = compact_accessibility_nodes(&raw, win);
        assert_eq!(compact.len(), 3);
        assert_eq!(compact[0].role, "Button");
        assert_eq!(compact[0].name, "Save");
        assert_eq!(compact[1].role, "Edit");
        assert_eq!(compact[1].name, "Email");
        assert_eq!(compact[2].role, "Link");
        assert_eq!(compact[2].name, "[Docs](https://example.com/guide)");
    }

    #[test]
    fn ax_diff_tracker_emits_full_snapshot_then_minimal_incremental_diff() {
        let win = RectPx {
            x: 0,
            y: 0,
            width: 1200,
            height: 800,
        };
        let mut tracker = AxDiffTracker::new();
        let turn1 = vec![
            node("Button", "Run", 10, 10, 60, 24),
            node("Button", "Cancel", 90, 10, 60, 24),
        ];
        let d1 = tracker.update("Code", win, &turn1);
        assert!(d1.is_full_snapshot);
        assert_eq!(d1.added.len(), 2);

        let turn2 = vec![
            node("Button", "Run", 10, 10, 60, 24),
            InteractiveNode {
                enabled: false,
                ..node("Button", "Cancel", 90, 10, 60, 24)
            },
            node("Button", "Export", 170, 10, 60, 24),
        ];
        let d2 = tracker.update("Code", win, &turn2);
        assert!(!d2.is_full_snapshot);
        assert_eq!(d2.unchanged_count, 1);
        assert_eq!(d2.changed.len(), 1);
        assert_eq!(d2.added.len(), 1);
        assert_eq!(d2.added[0].name, "Export");
        assert!(d2.removed.is_empty());

        let formatted = format_ax_diff(&d2, 0);
        assert!(formatted.contains("[AX diff: +1 ~1 -0 unchanged=1]"));
        assert!(formatted.contains("+ Button \"Export\""));
        assert!(formatted.contains("~ Button \"Cancel\" [disabled]"));
    }
}
