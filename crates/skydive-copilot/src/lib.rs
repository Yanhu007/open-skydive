//! GitHub Copilot `/responses` streaming client, request-scoped authentication,
//! and append-only KV-cache-friendly temporal vision context engine.

pub mod auth;
pub mod client;
pub mod device_auth;
pub mod kv_cache;
pub mod progress;
pub mod providers;
pub mod sse;
pub mod standalone;
pub mod stream_guard;

pub use auth::{
    AuthError, AuthFuture, CopilotAuthToken, DEFAULT_COPILOT_API_BASE, DEFAULT_COPILOT_MODEL,
    StaticTokenProvider, TokenProvider,
};
pub use client::{
    COPILOT_VISION_HEADER, CopilotClientError, CopilotResponsesClient, InputTiming,
    InputTimingObserver, InputTransport, RequestEnd, RequestTiming, RequestTimingObserver,
    StreamedTurnItem, WS_IDLE_KEEPALIVE_SECS, WS_MAX_IDLE_SECS,
};
pub use device_auth::{
    DeviceCodePrompt, DevicePollStatus, GitHubDeviceAuthClient, HostLeaseFetcher,
    HostRpcTokenProvider, TOKEN_REFRESH_LEAD_MS,
};
pub use kv_cache::{
    ConversationPrefix, DEFAULT_COMPACTION_INTERVAL, SKYDIVE_SYSTEM_PROMPT,
    SKYDIVE_SYSTEM_PROMPT_LINUX, SKYDIVE_SYSTEM_PROMPT_MACOS, SKYDIVE_SYSTEM_PROMPT_WINDOWS,
    TemporalVisionBundle, VisualWarning, system_prompt_for_os,
};
pub use providers::{
    MultiProviderClient, ProviderKind, ProviderPreset, ProviderSpec, WireApiStyle,
    all_provider_presets, transcode_webp_to_jpeg,
};
pub use sse::{ResponseUsage, SseEventParser, SseResponseEvent};
pub use stream_guard::{IndexedDelta, MAX_PENDING_CHUNKS, StreamGuard};

#[cfg(test)]
mod tests {
    use bytes::Bytes;
    use skydive_proto::{ExecutionMode, HostAuthLease, ReasoningEffort};

    use super::*;

    #[test]
    fn kv_cache_prefix_is_strictly_append_only_and_evicts_historical_images() {
        let mut prefix = ConversationPrefix::new(
            DEFAULT_COPILOT_MODEL,
            "Create a bar chart in Excel",
            ExecutionMode::Act,
        );
        let bundle = TemporalVisionBundle {
            context_frames: vec![],
            prev_keyframe_webp: Some(Bytes::from_static(b"prev")),
            curr_screen_webp: Bytes::from_static(b"curr"),
            cursor_crop_2x_webp: Some(Bytes::from_static(b"crop")),
            inspect_summary: None,
            ..TemporalVisionBundle::default()
        };

        let (p1, has_vision1) = prefix.build_responses_payload(&bundle);
        assert!(has_vision1);
        let input1 = p1["input"].as_array().unwrap();
        assert_eq!(input1.len(), 3);
        let snap0 = input1[0].clone();
        let snap1 = input1[1].clone();

        prefix.append_completed_step("Excel", "click(318,942)", 88);
        assert_eq!(prefix.reasoning_effort(), ReasoningEffort::Low);
        prefix.append_nack("modal_detected", "cmd-4");
        assert_eq!(prefix.reasoning_effort(), ReasoningEffort::Medium);

        let (p2, _) = prefix.build_responses_payload(&bundle);
        let input2 = p2["input"].as_array().unwrap();
        assert_eq!(input2.len(), 5);
        // Historical prefix items must be byte-identical.
        assert_eq!(input2[0], snap0);
        assert_eq!(input2[1], snap1);
        // Historical step items must never contain `input_image`.
        for hist in &input2[..4] {
            let serialized = serde_json::to_string(hist).unwrap();
            assert!(!serialized.contains("input_image"));
        }
        // Only the final tail item contains the 3-image temporal bundle.
        let tail_str = serde_json::to_string(&input2[4]).unwrap();
        assert!(tail_str.contains("input_image"));
        assert_eq!(p2["reasoning"]["effort"], "medium");

        // Empty image buffers must never produce invalid `data:image/webp;base64,` URLs.
        let empty_bundle = TemporalVisionBundle {
            context_frames: vec![],
            prev_keyframe_webp: Some(Bytes::new()),
            curr_screen_webp: Bytes::new(),
            cursor_crop_2x_webp: None,
            inspect_summary: None,
            ..TemporalVisionBundle::default()
        };
        let (p_empty, has_vision_empty) = prefix.build_responses_payload(&empty_bundle);
        assert!(!has_vision_empty);
        assert!(
            serde_json::to_string(&p_empty)
                .unwrap()
                .contains("input_text")
        );

        // Dynamic target_os prompt dispatch must work independent of host compilation OS.
        assert_eq!(
            system_prompt_for_os(Some("windows")),
            SKYDIVE_SYSTEM_PROMPT_WINDOWS
        );
        assert_eq!(
            system_prompt_for_os(Some("linux")),
            SKYDIVE_SYSTEM_PROMPT_LINUX
        );
        assert_eq!(
            system_prompt_for_os(Some("macos")),
            SKYDIVE_SYSTEM_PROMPT_MACOS
        );
        assert!(SKYDIVE_SYSTEM_PROMPT_WINDOWS.contains("Windows"));
        assert!(SKYDIVE_SYSTEM_PROMPT_LINUX.contains("Linux"));
        assert!(SKYDIVE_SYSTEM_PROMPT_MACOS.contains("macOS"));
        assert!(
            !serde_json::to_string(&p_empty)
                .unwrap()
                .contains("input_image")
        );
    }

    #[test]
    fn motion_and_onset_previews_only_live_in_the_current_observation() {
        use skydive_proto::{ContextFrame, ScreenFramePayload};
        let mut prefix = ConversationPrefix::new(
            DEFAULT_COPILOT_MODEL,
            "Follow the target",
            ExecutionMode::Act,
        );
        let mut tail = TemporalVisionBundle {
            capture_ntp_ms: 1_092,
            prev_capture_ntp_ms: Some(12),
            prev_keyframe_webp: Some(Bytes::from_static(b"prior")),
            curr_screen_webp: Bytes::from_static(b"current"),
            context_frames: vec![ContextFrame {
                speech_onset: true,
                frame: ScreenFramePayload {
                    capture_ntp_ms: 92,
                    display_id: 0,
                    width: 32,
                    height: 32,
                    dirty_grid_256bit: [0; 32],
                    frame_generation: 1,
                    webp_bytes: Bytes::from_static(b"onset"),
                },
            }],
            ..TemporalVisionBundle::default()
        };
        let (first, vision) = prefix.build_responses_payload(&tail);
        assert!(vision);
        let parts = &first["input"][2]["content"];
        assert!(
            parts[0]["text"]
                .as_str()
                .unwrap()
                .contains("Previous screen preview (1080 ms before current)")
        );
        assert_eq!(parts[1]["detail"], "low");
        assert!(
            parts[2]["text"]
                .as_str()
                .unwrap()
                .contains("Speech onset preview (1000 ms before current)")
        );
        assert_eq!(parts[3]["detail"], "low");
        assert!(
            parts[4]["text"]
                .as_str()
                .unwrap()
                .contains("Current screen (0 ms)")
        );
        assert_eq!(parts[5]["detail"], "high");
        assert!(!first.to_string().contains("For a tracking task"));
        tail.context_frames[0].speech_onset = false;
        let (moving, _) = prefix.build_responses_payload(&tail);
        assert!(moving.to_string().contains("For a tracking task"));
        assert!(!moving.to_string().contains("track x,y"));
        tail.visual_control = true;
        tail.tracked_target = Some(skydive_proto::TrackedTarget {
            capture_ntp_ms: 1_092,
            frame_generation: 1,
            display_id: 0,
            point: skydive_proto::Point::new(245.0, 382.0),
            velocity: skydive_proto::Point::new(-125.0, 0.0),
            stationary_ms: None,
        });
        let (tracking, _) = prefix.build_responses_payload(&tail);
        assert!(
            tracking
                .to_string()
                .contains("CURRENT screen: 245,382; recent velocity -125,0")
        );
        tail.tracked_target.as_mut().unwrap().stationary_ms = Some(450);
        assert!(
            prefix
                .build_responses_payload(&tail)
                .0
                .to_string()
                .contains("stationary for 450 ms")
        );
        tail.tracked_target = None;
        tail.visual_warning = Some(VisualWarning::TrackLost);
        let lost = prefix.build_responses_payload(&tail).0.to_string();
        assert!(lost.contains("Track lost") && !lost.contains("245,382"));
        prefix.append_completed_step("Editor", "Tab", 23);
        let (next, _) = prefix.build_responses_payload(&TemporalVisionBundle::default());
        assert!(!next.to_string().contains("Speech onset preview"));
        assert!(!next.to_string().contains("For a tracking task"));
        assert!(!next.to_string().contains("recent velocity"));
        assert!(!next.to_string().contains("input_image"));
    }

    #[test]
    fn watch_request_and_drag_measurement_do_not_change_primary_history() {
        use skydive_proto::{DragFeedback, Point, VisualGesture};
        let mut primary = ConversationPrefix::new(
            DEFAULT_COPILOT_MODEL,
            "Position a marker",
            ExecutionMode::Act,
        );
        primary.append_completed_step("Editor", "drag 100,200 200,200", 90);
        let mut tail = TemporalVisionBundle {
            visual_control: true,
            capture_ntp_ms: 400,
            curr_screen_webp: Bytes::from_static(b"current"),
            ..Default::default()
        };
        let before = primary.build_responses_payload(&tail).0;
        let watch = primary.for_fast_watch("gpt-6-sol");
        tail.fast_watch = true;
        let request = watch.build_responses_payload(&tail).0;
        assert_eq!(request["model"], "gpt-6-sol");
        assert_eq!(request["reasoning"]["effort"], "none");
        assert!(request.to_string().contains("ONE watch step"));
        for i in 0..primary.prefix_len() {
            assert_eq!(before["input"][i], request["input"][i]);
        }
        tail.fast_watch = false;
        tail.gesture = VisualGesture::Positioned;
        tail.visual_warning = Some(VisualWarning::LimitedVertical);
        tail.drag_feedback = Some(DragFeedback {
            capture_ntp_ms: 400,
            frame_generation: 1,
            display_id: 0,
            from: Point::new(100.0, 200.0),
            to: Point::new(200.0, 200.0),
            observed: Point::new(140.0, 200.0),
            destination: Some(Point::new(240.0, 200.0)),
        });
        let request = primary.build_responses_payload(&tail).0;
        assert!(request.to_string().contains("source patch moved +40,+0"));
        assert!(request.to_string().contains("destination patch: +100,+0"));
        assert!(request.to_string().contains("continued attachment"));
        assert!(request.to_string().contains("large vertical gap"));
        tail.drag_feedback = None;
        tail.visual_warning = None;
        tail.gesture = VisualGesture::Activated;
        let released = primary.build_responses_payload(&tail).0;
        assert!(released.to_string().contains("settled placement"));
        assert!(!released.to_string().contains("source patch moved"));
        tail.gesture = VisualGesture::Idle;
        assert_eq!(primary.build_responses_payload(&tail).0, before);
    }

    #[test]
    fn review_and_actor_request_efforts_are_independent_across_retries() {
        let tail = TemporalVisionBundle {
            curr_screen_webp: Bytes::from_static(b"current"),
            ..TemporalVisionBundle::default()
        };
        let payload = |p: &ConversationPrefix| p.build_responses_payload(&tail).0;
        let mut actor = ConversationPrefix::new("candidate", "Edit", ExecutionMode::Act);
        actor.set_efforts(ReasoningEffort::Low, ReasoningEffort::High);
        assert_eq!(payload(&actor)["reasoning"]["effort"], "low");
        actor.escalate_effort();
        let review = payload(&actor.review_view("Inspect independently"));
        assert_eq!(review["model"], "candidate");
        assert_eq!(review["reasoning"]["effort"], "high");
        assert_eq!(
            payload(&actor.replan_view())["reasoning"]["effort"],
            "medium"
        );
        actor.reset_effort();
        assert_eq!(payload(&actor)["reasoning"]["effort"], "low");
        actor.set_efforts(ReasoningEffort::High, ReasoningEffort::Low);
        actor.escalate_effort();
        assert_eq!(payload(&actor)["reasoning"]["effort"], "high");
        actor.reset_effort();
        assert_eq!(payload(&actor)["reasoning"]["effort"], "high");
        assert_eq!(
            payload(&actor.review_view("Inspect"))["reasoning"]["effort"],
            "low"
        );
    }

    #[test]
    fn alternating_click_hint_requires_uninterrupted_successful_pairs() {
        let mut prefix = ConversationPrefix::new("test", "edit sheet", ExecutionMode::Act);
        let a = "click left 161,717 (1/1 ok)";
        let b = "click left 221,717 (1/1 ok)";
        for step in [a, b, a, "click left 221,717 [FAILED]", a, b, a] {
            prefix.append_completed_step("Calc", step, 10);
        }
        let bundle = TemporalVisionBundle {
            curr_screen_webp: Bytes::from_static(b"curr"),
            ..TemporalVisionBundle::default()
        };
        let before = prefix.build_responses_payload(&bundle).0;
        assert!(!before.to_string().contains("Alternating clicks"));
        prefix.append_completed_step("Calc", b, 20);
        let after = prefix.build_responses_payload(&bundle).0;
        assert_eq!(after.to_string().matches("Alternating clicks").count(), 1);
        assert_eq!(prefix.reasoning_effort(), ReasoningEffort::Low);
    }

    #[test]
    fn sse_parser_extracts_deltas_and_cached_token_usage() {
        let mut parser = SseEventParser::new();
        let evs1 = parser.push_chunk(
            "event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"move 10,20\\n\"}\n\n",
        );
        assert_eq!(
            evs1,
            vec![SseResponseEvent::TextDelta("move 10,20\n".to_owned())]
        );

        let evs2 = parser.push_chunk(
            "data: {\"type\":\"response.completed\",\"response\":{\"usage\":{\"input_tokens\":1000,\"input_tokens_details\":{\"cached_tokens\":950},\"output_tokens\":42}}}\n\n",
        );
        assert_eq!(
            evs2,
            vec![SseResponseEvent::Completed(ResponseUsage {
                input_tokens: 1000,
                cached_input_tokens: 950,
                output_tokens: 42,
            })]
        );
    }

    #[tokio::test]
    async fn token_provider_honors_generation_revocation_and_redacts_debug() {
        let provider = StaticTokenProvider::from_lease(HostAuthLease {
            bearer_token: "gho_secret_xyz".to_owned(),
            profile_generation: 3,
            expires_at_unix_ms: 9_999_999_999_999,
            endpoint: None,
        });
        assert!(!format!("{provider:?}").contains("gho_secret_xyz"));

        let tok = provider.acquire_for_request().await.unwrap();
        assert!(!format!("{tok:?}").contains("gho_secret_xyz"));
        assert_eq!(tok.bearer_secret(), "gho_secret_xyz");

        provider.revoke_generation(3);
        assert!(matches!(
            provider.acquire_for_request().await,
            Err(AuthError::Revoked(3))
        ));
    }

    #[tokio::test]
    async fn device_login_requires_a_usable_lease_and_refreshes_before_expiry() {
        use std::sync::Arc;
        use std::time::{SystemTime, UNIX_EPOCH};
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let api = GitHubDeviceAuthClient::with_bases(&base, &base).unwrap();
        let server = tokio::spawn(async move {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs();
            for (token, expiry) in [
                ("", now + 600),
                ("expired", now - 1),
                ("first", now + 30),
                ("renewed", now + 600),
            ] {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    request.push(stream.read_u8().await.unwrap());
                }
                assert!(request.starts_with(b"GET /copilot_internal/v2/token "));
                let body = format!(r#"{{"token":"{token}","expires_at":{expiry}}}"#);
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(reply.as_bytes()).await.unwrap();
            }
        });
        assert!(matches!(
            api.exchange_copilot_token("fixture", 1).await,
            Err(AuthError::AcquisitionFailed(_))
        ));
        assert!(matches!(
            api.exchange_copilot_token("fixture", 1).await,
            Err(AuthError::Expired)
        ));
        let provider = HostRpcTokenProvider::new(Arc::new(move || {
            let api = api.clone();
            Box::pin(async move { api.exchange_copilot_token("fixture", 1).await })
        }));
        for expected in ["first", "renewed", "renewed"] {
            let token = provider.acquire_for_request().await.unwrap();
            assert_eq!(token.bearer_secret(), expected);
        }
        server.await.unwrap();
    }

    #[tokio::test]
    async fn host_rpc_token_provider_caches_refreshes_and_revokes() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let calls = Arc::new(AtomicUsize::new(0));
        let calls_clone = Arc::clone(&calls);
        let provider = HostRpcTokenProvider::new(Arc::new(move || {
            let n = calls_clone.fetch_add(1, Ordering::SeqCst) + 1;
            Box::pin(async move {
                tokio::task::yield_now().await;
                Ok(HostAuthLease {
                    bearer_token: format!("tok-{n}"),
                    profile_generation: n as u64,
                    expires_at_unix_ms: 9_999_999_999_999,
                    endpoint: None,
                })
            })
        }));

        let (t1, t2) = tokio::join!(
            provider.acquire_for_request(),
            provider.acquire_for_request()
        );
        assert_eq!(t1.unwrap().bearer_secret(), "tok-1");
        assert_eq!(t2.unwrap().bearer_secret(), "tok-1");
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // Revoking generation 1 forces a fresh fetch of generation 2.
        provider.revoke_generation(1);
        let t3 = provider.acquire_for_request().await.unwrap();
        assert_eq!(t3.bearer_secret(), "tok-2");
        assert_eq!(t3.profile_generation(), 2);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn revocation_during_a_refresh_fences_the_pending_lease() {
        use std::sync::Arc;
        let provider = HostRpcTokenProvider::new(Arc::new(|| {
            Box::pin(async {
                tokio::task::yield_now().await;
                Ok(HostAuthLease {
                    bearer_token: "fixture".into(),
                    profile_generation: 1,
                    expires_at_unix_ms: u64::MAX,
                    endpoint: None,
                })
            })
        }));
        let (lease, ()) = tokio::join!(biased;
            provider.acquire_for_request(),
            async { provider.revoke_generation(1) },
        );
        assert!(matches!(lease, Err(AuthError::Revoked(1))));
    }

    #[test]
    fn review_is_isolated_and_recovery_does_not_rewrite_history() {
        use std::io::Cursor;
        let mut bytes = Vec::new();
        image::DynamicImage::new_rgb8(1200, 900)
            .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::WebP)
            .unwrap();
        let strip = kv_cache::initial_header(&bytes).unwrap();
        let decoded = image::load_from_memory(&strip).unwrap();
        assert!(decoded.width() <= 1024 && decoded.height() <= 150);
        assert!(kv_cache::initial_header(b"invalid image").is_err());
        let mut prefix = ConversationPrefix::new("test", "Edit the draft", ExecutionMode::Act);
        prefix.append_steer("Leave the original unchanged");
        prefix.append_completed_step("Editor", "repeated input", 42);
        for _ in 0..3 {
            prefix.append_completed_step("Editor", "untrusted history", 1);
        }
        let bundle = TemporalVisionBundle::default();
        let before = prefix.build_responses_payload(&bundle).0;
        let review = prefix
            .review_view("Check")
            .build_responses_payload(&bundle)
            .0
            .to_string();
        let recovery = prefix
            .replan_view()
            .build_responses_payload(&bundle)
            .0
            .to_string();
        assert!(!review.contains("untrusted history"));
        assert!(recovery.contains("untrusted history"));
        for request in [review, recovery] {
            assert!(
                request.contains("Edit the draft")
                    && request.contains("Leave the original unchanged")
            );
            assert!(!request.contains("repeated input"));
        }
        assert_eq!(before, prefix.build_responses_payload(&bundle).0);
    }

    #[test]
    fn a_keyboard_or_toolbar_edit_keeps_visible_layout_not_just_the_title() {
        use skydive_proto::Point;
        use std::io::Cursor;

        let screen = |left| {
            let mut frame = image::RgbImage::from_pixel(1600, 1000, image::Rgb([250; 3]));
            for x in left..left + 360 {
                for y in 355..780 {
                    frame.put_pixel(x, y, image::Rgb([20, 60, 170]));
                }
            }
            let mut webp = Vec::new();
            frame
                .write_to(&mut Cursor::new(&mut webp), image::ImageFormat::WebP)
                .unwrap();
            webp
        };
        let original = screen(240);
        let shifted = screen(120);
        assert_eq!(
            kv_cache::initial_header(&original).unwrap(),
            kv_cache::initial_header(&shifted).unwrap()
        );
        for contact in [None, Some(Point::new(75.0, 40.0))] {
            let left_edge = |bytes: &[u8]| {
                let reference = kv_cache::initial_reference(bytes, contact).unwrap();
                let image = image::load_from_memory(&reference).unwrap().to_rgb8();
                assert!(image.width() * image.height() <= 1024 * 386);
                assert!(image.width().abs_diff(image.height() * 8 / 5) <= 1);
                image
                    .enumerate_pixels()
                    .filter(|(_, _, p)| p[2] > 140 && p[0] < 50)
                    .map(|(x, _, _)| x)
                    .min()
                    .expect("original work area was lost")
            };
            assert!(left_edge(&original) > left_edge(&shifted));
        }
    }

    #[test]
    fn review_can_compare_the_initial_work_area_without_retaining_the_full_screen() {
        use std::io::Cursor;

        let mut frame = image::RgbImage::new(1600, 1000);
        let mark = image::Rgb([16, 80, 144]);
        frame.put_pixel(1439, 699, mark);
        let mut webp = Vec::new();
        frame
            .write_to(&mut Cursor::new(&mut webp), image::ImageFormat::WebP)
            .unwrap();
        let reference =
            kv_cache::initial_reference(&webp, Some(skydive_proto::Point::new(900.0, 700.0)))
                .unwrap();
        let cropped = image::load_from_memory(&reference).unwrap().to_rgb8();
        assert!(cropped.width() <= 1024 && cropped.height() < 400);
        assert!(cropped.pixels().any(|p| *p == mark));
        let title = kv_cache::initial_header(&webp).unwrap();
        assert!(
            !image::load_from_memory(&title)
                .unwrap()
                .to_rgb8()
                .pixels()
                .any(|p| *p == mark)
        );
        let actor = ConversationPrefix::new("test", "Rearrange items", ExecutionMode::Act);
        let bundle = TemporalVisionBundle {
            prev_keyframe_webp: Some(reference),
            curr_screen_webp: Bytes::from_static(b"current"),
            ..TemporalVisionBundle::default()
        };
        let (payload, vision) = actor
            .review_view("Compare")
            .build_responses_payload(&bundle);
        assert!(vision);
        let items = payload["input"].as_array().unwrap();
        assert!(
            items[..2]
                .iter()
                .all(|entry| !entry.to_string().contains("input_image"))
        );
        let parts = &items.last().unwrap()["content"];
        assert_eq!(parts[0]["detail"], "high");
        assert_eq!(parts[1]["detail"], "high");
        assert_eq!(
            actor.build_responses_payload(&bundle).0["input"][2]["content"][0]["detail"],
            "low"
        );
    }

    #[test]
    fn recovery_keeps_only_the_latest_delivery_through_both_history_windows() {
        let mut prefix = ConversationPrefix::new("test", "Navigate the form", ExecutionMode::Act);
        let payload = |p: &ConversationPrefix| {
            p.build_responses_payload(&TemporalVisionBundle::default())
                .0
        };
        prefix.append_steer("Use the other view");
        for step in 1..=DEFAULT_COMPACTION_INTERVAL {
            if step == 10 || step == 46 {
                prefix.append_input_step(step as u64, "Form", &format!("input {step} (1/1 ok)"), 4);
            } else {
                prefix.append_completed_step("Form", "inspect (1/1 ok)", 5);
            }
        }
        let receipt = payload(&prefix)["input"][48].clone();
        assert!(receipt.to_string().contains("input 46"));
        for _ in 0..2 {
            assert!(prefix.compact_if_due(16));
            let primary = payload(&prefix);
            let recovery = prefix.replan_view().replan_view();
            let shortened = payload(&recovery);
            assert_eq!(recovery.acknowledged_input_batch(), Some(46));
            assert_eq!(
                shortened["input"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|v| **v == receipt)
                    .count(),
                1
            );
            assert!(!shortened.to_string().contains("input 10"));
            assert_eq!(payload(&prefix), primary);
            for _ in 0..DEFAULT_COMPACTION_INTERVAL {
                prefix.append_completed_step("Form", "No commands dispatched", 1);
            }
        }
        prefix.append_steer("Start a different operation");
        let recovery = prefix.replan_view();
        assert_eq!(recovery.acknowledged_input_batch(), None);
        assert!(!payload(&recovery).to_string().contains("input 46"));
    }

    #[test]
    fn compaction_retains_steering_and_save_evidence_across_windows() {
        let mut prefix = ConversationPrefix::new(DEFAULT_COPILOT_MODEL, "Edit", ExecutionMode::Act);
        prefix.append_steer("Keep the original");
        let bundle = TemporalVisionBundle::default();
        for window in 0..2 {
            for step in 1..=DEFAULT_COMPACTION_INTERVAL {
                if window == 0 && step == 29 {
                    prefix.note_save_attempt();
                    prefix.append_completed_step("Writer", "hotkey ctrl+s (1/1 ok)", 20);
                } else {
                    prefix.append_completed_step("Writer", "click left 1,1 (1/1 ok)", 20);
                }
            }
            assert!(prefix.compact_if_due(16));
            let payload = prefix.build_responses_payload(&bundle).0.to_string();
            assert_eq!(payload.matches("[Steer] Keep the original").count(), 1);
            assert_eq!(
                payload
                    .matches("Save shortcut attempted at step 29")
                    .count(),
                1
            );
            assert!(payload.contains("persistence is unverified"));
            assert!(!prefix.compact_if_due(16));
        }
    }

    #[test]
    fn kv_cache_compacts_at_k_turns_while_preserving_header_and_recent_items() {
        let mut prefix = ConversationPrefix::new(DEFAULT_COPILOT_MODEL, "Goal", ExecutionMode::Act);
        for i in 0..DEFAULT_COMPACTION_INTERVAL {
            prefix.append_completed_step("Excel", &format!("step-{i}"), 50);
        }
        assert!(prefix.should_compact());
        let before = prefix.prefix_len();
        assert!(prefix.compact_if_due(6));
        assert!(prefix.prefix_len() < before);
        // Header (2) + compacted summary (1) + recent (6) = 9 items.
        assert_eq!(prefix.prefix_len(), 9);
    }

    #[tokio::test]
    async fn ws_prewarm_reuses_socket_and_recovers_after_server_close() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        use futures_util::{SinkExt as _, StreamExt as _};
        use tokio::net::TcpListener;
        use tokio_tungstenite::accept_async;
        use tokio_tungstenite::tungstenite::Message;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let accepts = Arc::new(AtomicUsize::new(0));
        let accepts_srv = Arc::clone(&accepts);

        let srv = tokio::spawn(async move {
            // A partial delta from the expired socket must not time the replacement command.
            if let Ok((stream, _)) = listener.accept().await {
                accepts_srv.fetch_add(1, Ordering::SeqCst);
                let mut ws = accept_async(stream).await.unwrap();
                let _ = ws.next().await;
                ws.send(Message::Text(
                    r#"{"type":"response.output_text.delta","delta":"press "}"#.into(),
                ))
                .await
                .unwrap();
                let _ = ws.close(None).await;
            }
            // Connection 2: serves the retried turn cleanly with DSL delta + completed usage.
            if let Ok((stream, _)) = listener.accept().await {
                accepts_srv.fetch_add(1, Ordering::SeqCst);
                let mut ws = accept_async(stream).await.unwrap();
                let _ = ws.next().await;
                ws.send(Message::Text(
                    r#"{"type":"response.output_text.delta","delta":"move 100,200\npress Tab\npress Return\n"}"#.into(),
                ))
                .await
                .unwrap();
                ws.send(Message::Text(
                    r#"{"type":"response.completed","response":{"usage":{"input_tokens":50,"output_tokens":5,"input_tokens_details":{"cached_tokens":40}}}}"#.into(),
                ))
                .await
                .unwrap();
            }
        });

        let provider = Arc::new(StaticTokenProvider::from_lease(HostAuthLease {
            bearer_token: "test-tok".to_owned(),
            profile_generation: 1,
            expires_at_unix_ms: u64::MAX,
            endpoint: Some(format!("http://{addr}")),
        }));
        let (observed, mut inputs) = tokio::sync::mpsc::unbounded_channel();
        let client = CopilotResponsesClient::new(provider)
            .unwrap()
            .with_input_observer(Arc::new(move |t| observed.send(t).unwrap()));
        assert!(client.prewarm_ws().await.unwrap());
        assert!(client.is_ws_warm().await);

        let prefix = ConversationPrefix::new(DEFAULT_COPILOT_MODEL, "Move", ExecutionMode::Act);
        let bundle = TemporalVisionBundle::default();
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        client.stream_turn(&prefix, &bundle, tx).await.unwrap();

        let mut saw_cmd = false;
        let mut saw_completed = false;
        while let Some(item) = rx.recv().await {
            match item {
                StreamedTurnItem::Command(_) => saw_cmd = true,
                StreamedTurnItem::Completed {
                    usage,
                    stage_timings,
                    ..
                } => {
                    assert_eq!(usage.cached_input_tokens, 40);
                    assert!(stage_timings.line_ready_ms >= stage_timings.send_to_first_token_ms);
                    saw_completed = true;
                }
                StreamedTurnItem::ParseError(_) | StreamedTurnItem::Progress(_) => {}
            }
        }
        assert!(saw_cmd);
        assert!(saw_completed);
        assert_eq!(accepts.load(Ordering::SeqCst), 2);
        let t = inputs.try_recv().unwrap();
        assert_eq!(t.transport, InputTransport::NewWs);
        assert_eq!(t.attempts, 2);
        assert!(t.first_attempt < t.attempt && t.attempt <= t.first_text);
        assert!(!t.from_tail);
        assert!(inputs.try_recv().is_err());
        let _ = srv.await;
    }

    #[tokio::test]
    async fn image_turn_after_text_requires_a_vision_handshake() {
        use futures_util::{SinkExt as _, StreamExt as _};
        use std::sync::Arc;
        use std::time::Duration;
        use tokio_tungstenite::tungstenite::{
            Message,
            handshake::server::{Request, Response},
        };
        use tokio_tungstenite::{accept_async, accept_hdr_async};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let provider = Arc::new(StaticTokenProvider::from_lease(HostAuthLease {
            bearer_token: "test-lease".to_owned(),
            profile_generation: 1,
            expires_at_unix_ms: u64::MAX,
            endpoint: Some(format!("http://{}", listener.local_addr().unwrap())),
        }));
        let client = CopilotResponsesClient::new(provider).unwrap();
        let server = tokio::spawn(async move {
            let complete = Message::Text(r#"{"type":"response.completed"}"#.into());
            let mut text = accept_async(listener.accept().await.unwrap().0)
                .await
                .unwrap();
            text.next().await.unwrap().unwrap();
            text.send(complete.clone()).await.unwrap();
            let mut image = accept_hdr_async(
                listener.accept().await.unwrap().0,
                |req: &Request, response: Response| {
                    assert_eq!(req.headers()[COPILOT_VISION_HEADER], "true");
                    Ok(response)
                },
            )
            .await
            .unwrap();
            let wire = image.next().await.unwrap().unwrap().into_text().unwrap();
            let body: serde_json::Value = serde_json::from_str(&wire).unwrap();
            assert_eq!(body["type"], "response.create");
            assert!(body.get("stream").is_none());
            assert_eq!(
                body["input"][2]["content"][0]["image_url"],
                "data:image/webp;base64,Y3Vycg=="
            );
            image.send(complete).await.unwrap();
        });
        let prefix = ConversationPrefix::new(DEFAULT_COPILOT_MODEL, "Inspect", ExecutionMode::Act);
        tokio::time::timeout(Duration::from_secs(3), async {
            for bundle in [
                TemporalVisionBundle::default(),
                TemporalVisionBundle {
                    curr_screen_webp: Bytes::from_static(b"curr"),
                    ..Default::default()
                },
            ] {
                let (tx, mut rx) = tokio::sync::mpsc::channel(2);
                client.stream_turn(&prefix, &bundle, tx).await.unwrap();
                assert!(matches!(
                    rx.recv().await,
                    Some(StreamedTurnItem::Completed { .. })
                ));
            }
            server.await.unwrap();
        })
        .await
        .expect("image must not be sent on a text-only socket");
    }

    #[tokio::test]
    async fn interrupted_ws_response_is_not_reused_for_the_replacement_turn() {
        use std::sync::Arc;
        use std::time::Duration;

        use futures_util::{SinkExt as _, StreamExt as _};
        use skydive_proto::{CommandBody, Point};
        use tokio::net::TcpListener;
        use tokio_tungstenite::accept_async;
        use tokio_tungstenite::tungstenite::Message;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let provider = Arc::new(StaticTokenProvider::from_lease(HostAuthLease {
            bearer_token: "test-lease".to_owned(),
            profile_generation: 1,
            expires_at_unix_ms: u64::MAX,
            endpoint: Some(format!("http://{}", listener.local_addr().unwrap())),
        }));
        let (observed, mut inputs) = tokio::sync::mpsc::unbounded_channel();
        let (reports, mut requests) = tokio::sync::mpsc::unbounded_channel();
        let client = CopilotResponsesClient::new(provider)
            .unwrap()
            .with_request_observer(Arc::new(move |t| {
                let _ = reports.send(t);
            }))
            .with_input_observer(Arc::new(move |t| observed.send(t).unwrap()));
        let server = tokio::spawn(async move {
            let (first, _) = listener.accept().await.unwrap();
            let mut first = accept_async(first).await.unwrap();
            first.next().await.unwrap().unwrap();
            first
                .send(Message::Text(
                    r#"{"type":"response.output_text.delta","delta":"click left 100,100\n"}"#
                        .into(),
                ))
                .await
                .unwrap();
            // Keep the first response open. A second request must use a fresh connection.
            let (second, _) = listener.accept().await.unwrap();
            let mut second = accept_async(second).await.unwrap();
            second.next().await.unwrap().unwrap();
            second
                .send(Message::Text(
                    r#"{"type":"response.output_text.delta","delta":"move 200,200\n"}"#.into(),
                ))
                .await
                .unwrap();
            second
                .send(Message::Text(r#"{"type":"response.completed"}"#.into()))
                .await
                .unwrap();
        });
        let prefix = ConversationPrefix::new(DEFAULT_COPILOT_MODEL, "Move", ExecutionMode::Act);
        let bundle = TemporalVisionBundle::default();
        tokio::time::timeout(Duration::from_secs(3), async {
            assert!(client.prewarm_ws().await.unwrap());
            let (tx, mut rx) = tokio::sync::mpsc::channel(4);
            tokio::select! {
                result = client.stream_turn(&prefix, &bundle, tx) => panic!("unexpected end: {result:?}"),
                item = rx.recv() => assert!(matches!(item, Some(StreamedTurnItem::Command(_)))),
            }
            assert_eq!(inputs.try_recv().unwrap().transport, InputTransport::ReusedWs);
            let cancelled = requests.try_recv().unwrap();
            assert_eq!(cancelled.end, RequestEnd::Dropped);
            assert!(cancelled.attempts[0].first_mutation_us.is_some());
            assert!(cancelled.usage.is_none());
            assert!(!client.is_ws_warm().await);
            let (tx, mut rx) = tokio::sync::mpsc::channel(4);
            client.stream_turn(&prefix, &bundle, tx).await.unwrap();
            assert!(matches!(
                rx.recv().await,
                Some(StreamedTurnItem::Command(CommandBody::Move { point }))
                    if point == Point::new(200.0, 200.0)
            ));
            assert!(matches!(
                rx.recv().await,
                Some(StreamedTurnItem::Completed { .. })
            ));
            assert!(client.is_ws_warm().await);
            assert!(inputs.try_recv().is_err(), "a hover is not an input");
            let replacement = requests.try_recv().unwrap();
            assert_eq!(replacement.end, RequestEnd::Response);
            assert_eq!(replacement.attempts[0].prior_ws_responses, Some(0));
            assert!(replacement.attempts[0].first_mutation_us.is_none());
            server.await.unwrap();
        })
        .await
        .expect("the replacement turn was blocked by the interrupted socket");
    }
}
