//! Zero-model `< 25 ms` deterministic command fast path (`InstantRouter`).
//!
//! Matches unambiguous single-intent requests (`scroll down`, `next tab`, `zoom in`,
//! `open Safari`, `press ctrl+t`, `click`, `again / a little more`, and browser-gated
//! navigation shortcuts) before invoking any LLM, routing every matched command through
//! the exact same `Guardian` safety gate and execution pipeline.

use std::time::{Duration, Instant};

use skydive_proto::{CommandBody, MouseButton};

/// Window during which `"again"` / `"a little more"` repeats or halves the previous scroll.
pub const REPEAT_SCROLL_WINDOW: Duration = Duration::from_secs(15);

/// Browser executable / application name tokens allowed to trigger browser-only shortcuts.
const BROWSER_TOKENS: &[&str] = &[
    "chrome",
    "chromium",
    "msedge",
    "edge",
    "firefox",
    "safari",
    "arc",
    "brave",
    "opera",
    "vivaldi",
    "zen",
    "orion",
    "waterfox",
    "floorp",
    "librewolf",
    "thorium",
    "dia",
];

/// Returns `true` when `app_name` corresponds to a known web browser so browser-only
/// shortcuts (`find`, `back`, `forward`, `reload`, `new_tab`) never misfire in IDEs or Mail.
pub fn is_browser(app_name: Option<&str>) -> bool {
    let Some(raw) = app_name else {
        return false;
    };
    let lower = raw
        .trim()
        .to_ascii_lowercase()
        .trim_end_matches(".exe")
        .to_owned();
    if lower.is_empty() {
        return false;
    }
    BROWSER_TOKENS.iter().any(|tok| lower.contains(tok))
}

/// Stateful pre-LLM instant command router.
#[derive(Debug, Default)]
pub struct InstantRouter {
    is_macos: bool,
    last_scroll: Option<(i32, Instant)>,
}

impl InstantRouter {
    /// Creates an [`InstantRouter`] configured for the current OS (`cfg!(target_os = "macos")`).
    pub const fn for_current_os() -> Self {
        Self {
            is_macos: cfg!(target_os = "macos"),
            last_scroll: None,
        }
    }

    /// Creates an [`InstantRouter`] with explicit OS modifier conventions (useful for cross-OS tests).
    pub const fn new(is_macos: bool) -> Self {
        Self {
            is_macos,
            last_scroll: None,
        }
    }

    /// Attempts to resolve `raw_input` into immediate atomic [`CommandBody`] items without any LLM call.
    ///
    /// Returns `None` for any multi-step or ambiguous task so it proceeds normally to the planner model.
    #[allow(clippy::too_many_lines)]
    pub fn try_route(
        &mut self,
        raw_input: &str,
        frontmost_app: Option<&str>,
        now: Instant,
    ) -> Option<Vec<CommandBody>> {
        let cleaned = strip_politeness(raw_input);
        if cleaned.is_empty() {
            return None;
        }
        let lower = cleaned.to_ascii_lowercase();

        // Reject multi-clause instructions immediately (except explicit `type "..."` / `open ...`).
        if !lower.starts_with("type ") && !lower.starts_with("open ") && looks_multi_step(&lower) {
            return None;
        }

        // 1. Repeat last scroll (`again`, `a little more`) within 15 s.
        if let Some((prev_dy, ts)) = self.last_scroll
            && now.saturating_duration_since(ts) <= REPEAT_SCROLL_WINDOW
        {
            if matches!(
                lower.as_str(),
                "again" | "once more" | "one more time" | "keep scrolling" | "scroll more" | "more"
            ) {
                self.last_scroll = Some((prev_dy, now));
                return Some(vec![
                    CommandBody::Scroll { dy: prev_dy, dx: 0 },
                    CommandBody::Done {
                        summary: "Repeated scroll".to_owned(),
                    },
                ]);
            }
            if matches!(
                lower.as_str(),
                "a little more" | "little more" | "a bit more" | "bit more"
            ) {
                let half = if prev_dy >= 0 {
                    (prev_dy / 2).max(1)
                } else {
                    (prev_dy / 2).min(-1)
                };
                self.last_scroll = Some((half, now));
                return Some(vec![
                    CommandBody::Scroll { dy: half, dx: 0 },
                    CommandBody::Done {
                        summary: "Scrolled a little more".to_owned(),
                    },
                ]);
            }
        }

        // 2. Scroll commands (Windows/unified convention: negative = down, positive = up).
        if let Some(dy) = parse_scroll_intent(&lower) {
            self.last_scroll = Some((dy, now));
            return Some(vec![
                CommandBody::Scroll { dy, dx: 0 },
                CommandBody::Done {
                    summary: if dy < 0 {
                        "Scrolled down".to_owned()
                    } else {
                        "Scrolled up".to_owned()
                    },
                },
            ]);
        }

        // 3. Tab navigation & zoom.
        if matches!(
            lower.as_str(),
            "next tab" | "switch to next tab" | "go to next tab"
        ) {
            return Some(vec![
                CommandBody::Hotkey {
                    keys: vec!["ctrl".to_owned(), "tab".to_owned()],
                },
                CommandBody::Done {
                    summary: "Switched to next tab".to_owned(),
                },
            ]);
        }
        if matches!(
            lower.as_str(),
            "previous tab" | "prev tab" | "switch to previous tab" | "go to previous tab"
        ) {
            return Some(vec![
                CommandBody::Hotkey {
                    keys: vec!["ctrl".to_owned(), "shift".to_owned(), "tab".to_owned()],
                },
                CommandBody::Done {
                    summary: "Switched to previous tab".to_owned(),
                },
            ]);
        }
        if lower == "zoom in" {
            return Some(vec![
                CommandBody::Hotkey {
                    keys: vec![self.primary_mod().to_owned(), "=".to_owned()],
                },
                CommandBody::Done {
                    summary: "Zoomed in".to_owned(),
                },
            ]);
        }
        if lower == "zoom out" {
            return Some(vec![
                CommandBody::Hotkey {
                    keys: vec![self.primary_mod().to_owned(), "-".to_owned()],
                },
                CommandBody::Done {
                    summary: "Zoomed out".to_owned(),
                },
            ]);
        }

        // 4. Undo (global) and browser-gated shortcuts (`find`, `back`, `forward`, `reload`, `new tab`).
        if matches!(lower.as_str(), "undo" | "undo that" | "undo it") {
            return Some(vec![
                CommandBody::Hotkey {
                    keys: vec![self.primary_mod().to_owned(), "z".to_owned()],
                },
                CommandBody::Done {
                    summary: "Undid last action".to_owned(),
                },
            ]);
        }
        if let Some((keys, summary)) = self.parse_browser_shortcut(&lower) {
            if is_browser(frontmost_app) {
                return Some(vec![
                    CommandBody::Hotkey { keys },
                    CommandBody::Done {
                        summary: summary.to_owned(),
                    },
                ]);
            }
            return None;
        }

        // 5. Direct click at current pointer.
        if matches!(lower.as_str(), "click" | "click here" | "left click") {
            return Some(vec![
                CommandBody::Click {
                    button: MouseButton::Left,
                    point: None,
                },
                CommandBody::Done {
                    summary: "Clicked".to_owned(),
                },
            ]);
        }
        if matches!(lower.as_str(), "double click" | "double-click") {
            return Some(vec![
                CommandBody::Click {
                    button: MouseButton::Double,
                    point: None,
                },
                CommandBody::Done {
                    summary: "Double-clicked".to_owned(),
                },
            ]);
        }
        if matches!(lower.as_str(), "right click" | "right-click") {
            return Some(vec![
                CommandBody::Click {
                    button: MouseButton::Right,
                    point: None,
                },
                CommandBody::Done {
                    summary: "Right-clicked".to_owned(),
                },
            ]);
        }

        // 6. Explicit `press <key|chord>`.
        if let Some(rest) = cleaned
            .strip_prefix("press ")
            .or_else(|| cleaned.strip_prefix("Press "))
        {
            let key = rest.trim();
            if !key.is_empty() && !key.contains(' ') && key.len() <= 32 {
                let cmd = if key.contains('+') {
                    let parts: Vec<String> = key
                        .split('+')
                        .map(|s| s.trim().to_ascii_lowercase())
                        .filter(|s| !s.is_empty())
                        .collect();
                    if parts.len() < 2 {
                        return None;
                    }
                    CommandBody::Hotkey { keys: parts }
                } else {
                    CommandBody::Press {
                        key: key.to_owned(),
                    }
                };
                return Some(vec![
                    cmd,
                    CommandBody::Done {
                        summary: format!("Pressed {key}"),
                    },
                ]);
            }
        }

        // 7. Explicit `type <text>`.
        if let Some(rest) = cleaned
            .strip_prefix("type ")
            .or_else(|| cleaned.strip_prefix("Type "))
        {
            let trimmed = rest.trim();
            if !trimmed.is_empty() {
                let content =
                    if trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2 {
                        trimmed[1..trimmed.len() - 1].to_owned()
                    } else if looks_multi_step(&trimmed.to_ascii_lowercase()) {
                        return None;
                    } else {
                        trimmed.to_owned()
                    };
                return Some(vec![
                    CommandBody::Text { content },
                    CommandBody::Done {
                        summary: "Typed text".to_owned(),
                    },
                ]);
            }
        }

        // 8. Explicit `open <app|url>`.
        if let Some(rest) = cleaned
            .strip_prefix("open ")
            .or_else(|| cleaned.strip_prefix("Open "))
        {
            let target = rest.trim().trim_end_matches('.');
            if !target.is_empty()
                && target.len() <= 120
                && !looks_multi_step(&target.to_ascii_lowercase())
            {
                if target.starts_with("http://")
                    || target.starts_with("https://")
                    || target.starts_with("ms-settings:")
                    || looks_like_bare_domain(target)
                {
                    let uri = if target.contains("://") || target.starts_with("ms-settings:") {
                        target.to_owned()
                    } else {
                        format!("https://{target}")
                    };
                    return Some(vec![
                        CommandBody::OpenUri { uri: uri.clone() },
                        CommandBody::Done {
                            summary: format!("Opened {uri}"),
                        },
                    ]);
                }
                if target.split_whitespace().count() <= 3 {
                    return Some(vec![
                        CommandBody::OpenApp {
                            target: target.to_owned(),
                        },
                        CommandBody::Done {
                            summary: format!("Opened {target}"),
                        },
                    ]);
                }
            }
        }

        None
    }

    const fn primary_mod(&self) -> &'static str {
        if self.is_macos { "cmd" } else { "ctrl" }
    }

    fn parse_browser_shortcut(&self, lower: &str) -> Option<(Vec<String>, &'static str)> {
        let primary = self.primary_mod().to_owned();
        match lower {
            "find" | "find on page" | "open find" | "open the find bar" => {
                Some((vec![primary, "f".to_owned()], "Opened find bar"))
            }
            "go back" | "back" => {
                let keys = if self.is_macos {
                    vec!["cmd".to_owned(), "[".to_owned()]
                } else {
                    vec!["alt".to_owned(), "ArrowLeft".to_owned()]
                };
                Some((keys, "Navigated back"))
            }
            "go forward" => {
                let keys = if self.is_macos {
                    vec!["cmd".to_owned(), "]".to_owned()]
                } else {
                    vec!["alt".to_owned(), "ArrowRight".to_owned()]
                };
                Some((keys, "Navigated forward"))
            }
            "reload" | "refresh" | "reload page" | "refresh page" => {
                Some((vec![primary, "r".to_owned()], "Reloaded page"))
            }
            "new tab" | "open new tab" | "open a new tab" => {
                Some((vec![primary, "t".to_owned()], "Opened new tab"))
            }
            _ => None,
        }
    }
}

fn strip_politeness(raw: &str) -> String {
    let mut s = raw.trim().to_owned();
    let prefixes = [
        "please ",
        "can you ",
        "could you ",
        "hey skydive, ",
        "skydive, ",
    ];
    loop {
        let lower = s.to_ascii_lowercase();
        let mut stripped = false;
        for p in prefixes {
            if lower.starts_with(p) {
                s = s[p.len()..].trim().to_owned();
                stripped = true;
                break;
            }
        }
        if !stripped {
            break;
        }
    }
    let lower = s.to_ascii_lowercase();
    if lower.ends_with(" please") {
        s.truncate(s.len() - " please".len());
    }
    s.trim().trim_end_matches(&['!', '.'][..]).trim().to_owned()
}

fn looks_multi_step(lower: &str) -> bool {
    const TASK_WORDS: &[&str] = &[
        "and",
        "then",
        "into",
        "onto",
        "with",
        "for",
        "from",
        "about",
        "after",
        "before",
        "until",
        "containing",
        "calculate",
        "compute",
        "create",
        "write",
        "update",
        "save",
        "sort",
        "rename",
        "copy",
        "delete",
    ];
    if lower.contains([',', ';', '?', '\n']) {
        return true;
    }
    lower.split_whitespace().any(|w| TASK_WORDS.contains(&w))
}

fn parse_scroll_intent(lower: &str) -> Option<i32> {
    match lower {
        "scroll down" | "scroll down a bit" | "scroll down a little" => Some(-3),
        "scroll up" | "scroll up a bit" | "scroll up a little" => Some(3),
        "scroll down a lot" | "page down" | "scroll down a page" => Some(-10),
        "scroll up a lot" | "page up" | "scroll up a page" => Some(10),
        "scroll down half a page" => Some(-5),
        "scroll up half a page" => Some(5),
        _ => {
            let parts: Vec<&str> = lower.split_whitespace().collect();
            if parts.len() == 3 && parts[0] == "scroll" {
                let sign = match parts[1] {
                    "down" => -1,
                    "up" => 1,
                    _ => return None,
                };
                let n: i32 = parts[2].parse().ok()?;
                if (1..=30).contains(&n) {
                    return Some(sign * n);
                }
            }
            None
        }
    }
}

fn looks_like_bare_domain(s: &str) -> bool {
    if s.contains(' ') || !s.contains('.') {
        return false;
    }
    let host = s.split('/').next().unwrap_or(s);
    matches!(
        host.rsplit('.').next(),
        Some("com" | "org" | "net" | "io" | "dev" | "ai" | "edu" | "gov" | "cn" | "app")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instant_router_matches_common_commands_gates_browsers_and_skips_multi_step_tasks() {
        let mut router = InstantRouter::new(false);
        let t0 = Instant::now();

        // Scroll + repeat within 15 s
        let s1 = router.try_route("please scroll down", None, t0).unwrap();
        assert_eq!(s1[0], CommandBody::Scroll { dy: -3, dx: 0 });
        let s2 = router
            .try_route("a little more", None, t0 + Duration::from_secs(3))
            .unwrap();
        assert_eq!(s2[0], CommandBody::Scroll { dy: -1, dx: 0 });
        // Expired repeat (> 15s) falls through to model.
        assert!(
            router
                .try_route("again", None, t0 + Duration::from_secs(20))
                .is_none()
        );

        // Browser-only shortcut gated by `is_browser`
        assert!(router.try_route("new tab", Some("Code"), t0).is_none());
        let nt = router
            .try_route("new tab", Some("Microsoft Edge"), t0)
            .unwrap();
        assert_eq!(
            nt[0],
            CommandBody::Hotkey {
                keys: vec!["ctrl".to_owned(), "t".to_owned()]
            }
        );

        // Open domain vs app
        let url_cmd = router
            .try_route("open github.com/trending", None, t0)
            .unwrap();
        assert_eq!(
            url_cmd[0],
            CommandBody::OpenUri {
                uri: "https://github.com/trending".to_owned()
            }
        );
        let app_cmd = router.try_route("open Calculator", None, t0).unwrap();
        assert_eq!(
            app_cmd[0],
            CommandBody::OpenApp {
                target: "Calculator".to_owned()
            }
        );

        // Multi-step goal MUST go to the planner model, never matched by InstantRouter.
        assert!(
            router
                .try_route("Open Calculator and compute 15 * 24", None, t0)
                .is_none()
        );
        assert!(
            router
                .try_route("Create a text file at C:\\note.txt containing ok", None, t0)
                .is_none()
        );
    }
}
