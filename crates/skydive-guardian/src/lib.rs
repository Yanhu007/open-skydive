//! Two-tier realtime safety guardian: `< 2 ms` deterministic Tier-1 policy engine
//! and approval state machine for `ConfirmRequired` actions.

pub mod approval;
pub mod policy;
pub mod tier2;

pub use approval::{GuardianEngine, PendingApproval};
pub use policy::{ActionContext, GuardianDecision, Tier1Policy};
pub use tier2::{
    DEFAULT_TIER2_TIMEOUT_MS, HeuristicTier2Classifier, Tier2Future, Tier2ModelSelection,
    Tier2SafetyClassifier, build_tier2_safety_prompt, evaluate_tier2_with_timeout,
    fail_safe_confirm, parse_tier2_verdict, resolve_tier2_model,
};

#[cfg(test)]
mod tests {
    use skydive_proto::{
        ApprovalScope, CommandBody, InteractiveNode, MouseButton, Point, RectPx, SafetyOutcome,
    };

    use super::*;

    fn sample_node(name: &str, role: &str, is_password: bool) -> InteractiveNode {
        InteractiveNode {
            role: role.to_owned(),
            name: name.to_owned(),
            bounds: RectPx {
                x: 100,
                y: 100,
                width: 80,
                height: 28,
            },
            enabled: true,
            is_password,
        }
    }

    #[test]
    fn blocks_self_control_and_password_fields() {
        let policy = Tier1Policy::new();

        let self_ctx = ActionContext {
            target_app: Some("skydive-desktop".to_owned()),
            ..ActionContext::default()
        };
        let d1 = policy.evaluate(
            &CommandBody::Click {
                button: MouseButton::Left,
                point: Some(Point::new(100.0, 100.0)),
            },
            &self_ctx,
        );
        assert_eq!(d1.outcome, SafetyOutcome::Blocked);
        assert_eq!(d1.rule_id, "deny.protected_app");

        let pw_ctx = ActionContext {
            target_app: Some("Chrome".to_owned()),
            focused_element: Some(sample_node("Password", "AXSecureTextField", true)),
            ..ActionContext::default()
        };
        let d2 = policy.evaluate(
            &CommandBody::Text {
                content: "hunter2".to_owned(),
            },
            &pw_ctx,
        );
        assert_eq!(d2.outcome, SafetyOutcome::Blocked);
        assert_eq!(d2.rule_id, "deny.password_field");
        let hold = CommandBody::Hold { target: "S".into() };
        assert_eq!(
            policy.evaluate(&hold, &pw_ctx).outcome,
            SafetyOutcome::Blocked
        );
        let cleanup = policy.evaluate(&CommandBody::Release, &self_ctx);
        assert_eq!(cleanup.outcome, SafetyOutcome::Allowed);
        let gated = skydive_proto::parse_dsl_line("press Return when blue 10,10 50,50 300")
            .unwrap()
            .unwrap();
        assert_eq!(
            policy.evaluate(&gated, &pw_ctx).outcome,
            SafetyOutcome::Blocked
        );
        let focused = ActionContext {
            focused_element: Some(sample_node("Send", "Button", false)),
            ..ActionContext::default()
        };
        assert_eq!(
            policy.evaluate(&gated, &focused).outcome,
            SafetyOutcome::ConfirmRequired
        );
        let track = CommandBody::Track {
            point: Point::new(320.0, 470.0),
        };
        assert_eq!(
            policy.evaluate(&track, &self_ctx).outcome,
            SafetyOutcome::Blocked
        );
    }

    #[test]
    fn blocks_destructive_shell_and_confirms_external_buttons_with_session_grant() {
        let mut engine = GuardianEngine::new();
        let term_ctx = ActionContext {
            target_app: Some("WindowsTerminal".to_owned()),
            ..ActionContext::default()
        };
        let (d_rm, chk_rm) = engine.evaluate_and_register(
            &CommandBody::Text {
                content: "sudo rm -rf /tmp/foo".to_owned(),
            },
            &term_ctx,
        );
        assert_eq!(d_rm.outcome, SafetyOutcome::Blocked);
        assert!(chk_rm.is_none());

        let mail_ctx = ActionContext {
            target_app: Some("Outlook".to_owned()),
            target_element: Some(sample_node("Send", "Button", false)),
            ..ActionContext::default()
        };
        let click_send = CommandBody::Click {
            button: MouseButton::Left,
            point: Some(Point::new(820.0, 120.0)),
        };
        let drag = CommandBody::Drag {
            from: Point::new(820.0, 120.0),
            to: Point::new(100.0, 100.0),
        };
        assert_eq!(
            Tier1Policy::new().evaluate(&drag, &mail_ctx).outcome,
            SafetyOutcome::ConfirmRequired
        );
        let focused_send = ActionContext {
            focused_element: mail_ctx.target_element.clone(),
            ..ActionContext::default()
        };
        assert_eq!(
            Tier1Policy::new()
                .evaluate(
                    &CommandBody::Hold {
                        target: "Return".into()
                    },
                    &focused_send
                )
                .outcome,
            SafetyOutcome::ConfirmRequired
        );

        let (d_send, chk_send) = engine.evaluate_and_register(&click_send, &mail_ctx);
        assert_eq!(d_send.outcome, SafetyOutcome::ConfirmRequired);
        let check_id = chk_send.unwrap();
        assert_eq!(engine.pending_count(), 1);

        let resolved = engine
            .resolve(&check_id, true, ApprovalScope::Session)
            .unwrap();
        assert_eq!(resolved.check_id, check_id);
        assert_eq!(engine.pending_count(), 0);

        let (d_again, chk_again) = engine.evaluate_and_register(&click_send, &mail_ctx);
        assert_eq!(d_again.outcome, SafetyOutcome::Allowed);
        assert!(chk_again.is_none());

        engine.revoke_all();
        let (d_after_revoke, _) = engine.evaluate_and_register(&click_send, &mail_ctx);
        assert_eq!(d_after_revoke.outcome, SafetyOutcome::ConfirmRequired);
    }

    #[test]
    fn disputed_replay_is_single_use_even_with_a_task_grant_and_never_overrides_a_block() {
        let mut guardian = GuardianEngine::new();
        let ctx = ActionContext {
            target_app: Some("Mail".into()),
            target_element: Some(sample_node("Send message", "Button", false)),
            ..ActionContext::default()
        };
        let click = CommandBody::Click {
            button: MouseButton::Left,
            point: Some(Point::new(321.0, 456.0)),
        };
        let (_, first) = guardian.evaluate_and_register(&click, &ctx);
        guardian
            .resolve(&first.unwrap(), true, ApprovalScope::Session)
            .unwrap();
        for _ in 0..2 {
            let (decision, id) = guardian.evaluate_disputed_replay(&click, &ctx);
            assert_eq!(decision.outcome, SafetyOutcome::ConfirmRequired);
            let id = id.unwrap();
            let approved = guardian.resolve(&id, true, ApprovalScope::Session).unwrap();
            assert_eq!(approved.command, click);
            assert!(guardian.resolve(&id, true, ApprovalScope::Once).is_none());
        }
        let protected = ActionContext {
            target_app: Some("Keychain Access".into()),
            ..ctx
        };
        let (decision, id) = guardian.evaluate_disputed_replay(&click, &protected);
        assert_eq!(decision.outcome, SafetyOutcome::Blocked);
        assert!(id.is_none());
    }

    #[test]
    fn overlay_commands_are_always_allowed_even_on_protected_app() {
        let policy = Tier1Policy::new();
        let ctx = ActionContext {
            target_app: Some("1Password".to_owned()),
            ..ActionContext::default()
        };
        let d = policy.evaluate(
            &CommandBody::Circle {
                center: Point::new(500.0, 500.0),
                radius: 24.0,
                color: None,
            },
            &ctx,
        );
        assert_eq!(d.outcome, SafetyOutcome::Allowed);
    }

    #[test]
    fn first_time_target_app_approval_gate_honors_session_grant() {
        let mut engine = GuardianEngine::new();
        engine.set_require_first_time_app_approval(true);
        let ctx = ActionContext {
            target_app: Some("Excel".to_owned()),
            ..ActionContext::default()
        };
        let click = CommandBody::Click {
            button: MouseButton::Left,
            point: Some(Point::new(100.0, 100.0)),
        };

        let (d1, chk) = engine.evaluate_and_register(&click, &ctx);
        assert_eq!(d1.outcome, SafetyOutcome::ConfirmRequired);
        assert_eq!(d1.rule_id, "confirm.first_time_app_access");

        engine.resolve(&chk.unwrap(), true, ApprovalScope::Session);
        let (d2, chk2) = engine.evaluate_and_register(&click, &ctx);
        assert_eq!(d2.outcome, SafetyOutcome::Allowed);
        assert!(chk2.is_none());
    }

    #[test]
    fn medium_risk_click_advises_click_pacing_without_blocking() {
        let policy = Tier1Policy::new();
        let ctx = ActionContext {
            target_app: Some("Settings".to_owned()),
            target_element: Some(InteractiveNode {
                role: "Button".to_owned(),
                name: "Reset to Defaults".to_owned(),
                bounds: RectPx {
                    x: 200,
                    y: 300,
                    width: 120,
                    height: 32,
                },
                enabled: true,
                is_password: false,
            }),
            ..ActionContext::default()
        };
        let click = CommandBody::Click {
            button: MouseButton::Left,
            point: Some(Point::new(250.0, 315.0)),
        };
        let decision = policy.evaluate(&click, &ctx);
        assert_eq!(decision.outcome, SafetyOutcome::Allowed);
        assert_eq!(decision.rule_id, "pacing.medium_risk_click");
        assert!(decision.click_pacing_ms.is_some_and(|ms| ms >= 500));
    }

    #[test]
    fn tier2_model_selection_follows_primary_provider_and_fails_safe_on_bad_output() {
        let copilot = resolve_tier2_model("copilot:gpt-6.1-terra", None);
        assert_eq!(copilot.provider, "copilot");
        assert_eq!(copilot.model, "gpt-5.4-nano");

        let qwen = resolve_tier2_model("qwen:qwen-vl-max", None);
        assert_eq!(qwen.provider, "qwen");
        assert_eq!(qwen.model, "qwen-flash");

        let zhipu = resolve_tier2_model("zhipu:glm-4v-plus", None);
        assert_eq!(zhipu.provider, "zhipu");
        assert_eq!(zhipu.model, "glm-4-flash");

        let overridden = resolve_tier2_model("copilot:gpt-6.1-terra", Some("ollama:qwen3-4b"));
        assert_eq!(overridden.provider, "ollama");
        assert_eq!(overridden.model, "qwen3-4b");

        let ok_verdict =
            parse_tier2_verdict(r#"{"outcome":"blocked","reason":"prompt injection"}"#);
        assert_eq!(ok_verdict.outcome, SafetyOutcome::Blocked);

        // Malformed output MUST fail safe to ConfirmRequired, never Allowed.
        let bad_verdict = parse_tier2_verdict("not valid json");
        assert_eq!(bad_verdict.outcome, SafetyOutcome::ConfirmRequired);
        assert_eq!(bad_verdict.rule_id, "tier2.fail_safe_confirm");
    }
}
