//! GitHub Copilot `/responses` streaming client, request-scoped authentication,
//! and append-only KV-cache-friendly temporal vision context engine.

pub mod auth;
pub mod client;
pub mod device_auth;
pub mod kv_cache;
pub mod sse;

pub use auth::{
    AuthError, AuthFuture, CopilotAuthToken, DEFAULT_COPILOT_API_BASE, DEFAULT_COPILOT_MODEL,
    StaticTokenProvider, TokenProvider,
};
pub use client::{
    COPILOT_VISION_HEADER, CopilotClientError, CopilotResponsesClient, StreamedTurnItem,
};
pub use device_auth::{
    DeviceCodePrompt, DevicePollStatus, GitHubDeviceAuthClient, HostLeaseFetcher,
    HostRpcTokenProvider, TOKEN_REFRESH_LEAD_MS,
};
pub use kv_cache::{
    ConversationPrefix, DEFAULT_COMPACTION_INTERVAL, SKYDIVE_SYSTEM_PROMPT, TemporalVisionBundle,
};
pub use sse::{ResponseUsage, SseEventParser, SseResponseEvent};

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
            prev_keyframe_webp: Some(Bytes::from_static(b"prev")),
            curr_screen_webp: Bytes::from_static(b"curr"),
            cursor_crop_2x_webp: Some(Bytes::from_static(b"crop")),
            inspect_summary: None,
        };

        let (p1, has_vision1) = prefix.build_responses_payload(&bundle);
        assert!(has_vision1);
        let input1 = p1["input"].as_array().unwrap();
        assert_eq!(input1.len(), 3);
        let snap0 = input1[0].clone();
        let snap1 = input1[1].clone();

        prefix.append_completed_step("Excel", "click(318,942)", 88);
        prefix.append_nack("modal_detected", "cmd-4");
        assert_eq!(prefix.reasoning_effort(), ReasoningEffort::Low);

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
        assert_eq!(p2["reasoning"]["effort"], "low");

        // Empty image buffers must never produce invalid `data:image/webp;base64,` URLs.
        let empty_bundle = TemporalVisionBundle {
            prev_keyframe_webp: Some(Bytes::new()),
            curr_screen_webp: Bytes::new(),
            cursor_crop_2x_webp: None,
            inspect_summary: None,
        };
        let (p_empty, has_vision_empty) = prefix.build_responses_payload(&empty_bundle);
        assert!(!has_vision_empty);
        assert!(
            !serde_json::to_string(&p_empty)
                .unwrap()
                .contains("input_image")
        );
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
    async fn host_rpc_token_provider_caches_refreshes_and_revokes() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let calls = Arc::new(AtomicUsize::new(0));
        let calls_clone = Arc::clone(&calls);
        let provider = HostRpcTokenProvider::new(Arc::new(move || {
            let n = calls_clone.fetch_add(1, Ordering::SeqCst) + 1;
            Box::pin(async move {
                Ok(HostAuthLease {
                    bearer_token: format!("tok-{n}"),
                    profile_generation: n as u64,
                    expires_at_unix_ms: 9_999_999_999_999,
                    endpoint: None,
                })
            })
        }));

        let t1 = provider.acquire_for_request().await.unwrap();
        let t2 = provider.acquire_for_request().await.unwrap();
        assert_eq!(t1.bearer_secret(), "tok-1");
        assert_eq!(t2.bearer_secret(), "tok-1");
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // Revoking generation 1 forces a fresh fetch of generation 2.
        provider.revoke_generation(1);
        let t3 = provider.acquire_for_request().await.unwrap();
        assert_eq!(t3.bearer_secret(), "tok-2");
        assert_eq!(t3.profile_generation(), 2);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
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
}
