use trogdor::{
    conversation::{self, Conversation, Turn},
    model::*,
};
#[test]
fn portable_context_keeps_roles_activity_and_unicode_without_silent_truncation() {
    let c = Conversation {
        id: "work".into(),
        allowed_providers: vec![Provider::Codex],
        workspace: ".".into(),
        pending: None,
        turns: vec![Turn {
            request: "Keep α and 🔥 intact".into(),
            response: "Done; do not repeat migration".into(),
            provider: Provider::Codex,
            account: "one".into(),
            activity: vec![serde_json::json!({"tool":"migration","result":"completed"})],
            handoff: None,
        }],
    };
    let prompt = c.prompt("Continue here").unwrap();
    for text in [
        "α",
        "🔥",
        "migration",
        "completed",
        "current_request",
        "Continue here",
    ] {
        assert!(prompt.contains(text));
    }
    let mut huge = c.clone();
    huge.turns[0].response = "x".repeat(conversation::MAX_CONTEXT);
    assert!(
        huge.prompt("next")
            .unwrap_err()
            .to_string()
            .contains("nothing was truncated")
    );
    assert!(c.prompt("nul\0text").is_err());
}
#[test]
fn malformed_and_failed_native_events_fail_closed() {
    for (p, v) in [
        (Provider::Codex, serde_json::json!({"type":"turn.failed"})),
        (
            Provider::Codex,
            serde_json::json!({"type":"item.completed","item":{"type":"agent_message"}}),
        ),
        (
            Provider::Claude,
            serde_json::json!({"type":"result","is_error":true,"subtype":"success","result":"partial"}),
        ),
        (
            Provider::Claude,
            serde_json::json!({"type":"result","is_error":false,"subtype":"error_max_turns","result":"partial"}),
        ),
    ] {
        assert!(conversation::parse_event(p, &v).is_err());
    }
}

#[test]
fn managed_codex_trust_covers_workspace_and_enclosing_repository() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().canonicalize().unwrap();
    std::fs::create_dir(root.join(".git")).unwrap();
    std::fs::create_dir(root.join("nested")).unwrap();
    let overrides = conversation::project_trust_overrides(&root.join("nested")).unwrap();
    assert!(overrides.len() >= 2);
    assert!(
        overrides
            .iter()
            .all(|v| v.ends_with("trust_level=\"untrusted\""))
    );
    assert!(overrides.iter().any(|v| v.contains("nested")));
    #[cfg(windows)]
    assert!(overrides.iter().all(|v| !v.contains("\\\\?")));
}

#[cfg(unix)]
mod process {
    use super::*;
    use std::{
        fs,
        os::unix::fs::PermissionsExt,
        path::{Path, PathBuf},
        process::{Command, Stdio},
    };
    use trogdor::{now_ms, store::Store};
    struct Fixture {
        _kc_guard: trogdor::profiles::IsolatedKeychainGuard,
        _temp: tempfile::TempDir,
        root: PathBuf,
        bin: PathBuf,
        workspace: PathBuf,
        store: Store,
    }
    impl Fixture {
        fn new() -> Self {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().canonicalize().unwrap();
            let bin = root.join("bin");
            let workspace = root.join("project");
            fs::create_dir(&bin).unwrap();
            fs::create_dir(&workspace).unwrap();
            let script = r##"#!/bin/sh
config="${CODEX_HOME:-$CLAUDE_CONFIG_DIR}"
/bin/cat > "$config/received.txt"
printf 'called\n' >> "$config/calls.txt"
if [ "$TROGDOR_FIXTURE_SLOW" = '1' ]; then /bin/sleep 2; fi
if [ -n "$CODEX_HOME" ]; then
  printf '%s\n' '{"type":"item.completed","item":{"type":"command_execution","command":"migration","aggregated_output":"already-done-once","exit_code":0}}'
  if [ "$TROGDOR_FIXTURE_FAIL" = '1' ]; then printf '%s\n' '{"type":"turn.failed","error":{"message":"fixture"}}'; exit 1; fi
  printf '%s\n' '{"type":"item.completed","item":{"type":"agent_message","text":"codex completed"}}' '{"type":"turn.completed","usage":{}}'
else
  printf '%s\n' '{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"claude completed"}]}}' '{"type":"result","subtype":"success","is_error":false,"result":"claude completed"}'
fi
"##;
            for name in ["codex", "claude"] {
                let p = bin.join(name);
                fs::write(&p, script).unwrap();
                fs::set_permissions(p, fs::Permissions::from_mode(0o700)).unwrap();
            }
            let store = Store::open(root.join("state")).unwrap();
            for (p, id, pct) in [
                (Provider::Codex, "one", 60.),
                (Provider::Codex, "two", 20.),
                (Provider::Claude, "other", 10.),
            ] {
                store.add(p, id, None).unwrap();
                observe(&store, id, pct);
            }
            Self {
                _kc_guard: trogdor::profiles::IsolatedKeychainGuard::new(&root),
                _temp: temp,
                root,
                bin,
                workspace,
                store,
            }
        }
        fn cli(&self) -> Command {
            let mut c = Command::new(env!("CARGO_BIN_EXE_trogdor"));
            c.arg("--standalone")
                .arg("--data-dir")
                .arg(&self.store.root)
                .env("PATH", &self.bin);
            c
        }
        fn chat(&self, request: &str) -> Command {
            let input = self.root.join("prompt.txt");
            fs::write(&input, request).unwrap();
            let mut c = self.cli();
            c.args(["chat", "work", "--workspace"])
                .arg(&self.workspace)
                .arg("--prompt-file")
                .arg(input);
            c
        }
        fn approved_chat(&self, request: &str, provider: Option<&str>) -> Command {
            let source = provider.map(str::to_owned).unwrap_or_else(|| {
                self.store
                    .policy()
                    .unwrap()
                    .provider_order
                    .first()
                    .copied()
                    .unwrap_or(Provider::Codex)
                    .to_string()
            });
            let output = self
                .cli()
                .args(["route", &source, "--session", "work"])
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            let plan: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
            let mut command = self.chat(request);
            if let Some(provider) = provider {
                command.args(["--provider", provider]);
            }
            command.args(["--approve-route", plan["approval"].as_str().unwrap()]);
            command
        }
        fn received(&self, id: &str) -> String {
            fs::read_to_string(
                self.store
                    .root
                    .join("profiles")
                    .join(id)
                    .join("received.txt"),
            )
            .unwrap()
        }
    }
    fn observe(s: &Store, id: &str, pct: f64) {
        s.observe(
            id,
            &Observation {
                observed_at_ms: now_ms(),
                source: "fixture".into(),
                windows: vec![QuotaWindow {
                    key: "weekly".into(),
                    label: "Weekly".into(),
                    used_pct: pct,
                    resets_at_ms: None,
                }],
                tokens_24h: 0,
                tokens_per_minute: 0.,
                usage_complete: true,
                quota_complete: true,
                note: None,
            },
        )
        .unwrap();
    }
    fn success(out: std::process::Output) {
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    fn antigravity(f: &Fixture) {
        let script = r##"#!/usr/bin/python3
import os,sys,json
assert sys.argv[1:]==['acp']
assert os.environ.get('AGY_CLI_FORCE_FILE_TOKEN_STORAGE')=='1'
assert 'CODEX_HOME' not in os.environ and 'CLAUDE_CONFIG_DIR' not in os.environ
root=os.environ['HOME']
def send(v): print(json.dumps(v),flush=True)
for line in sys.stdin:
 v=json.loads(line); method=v.get('method'); i=v.get('id')
 if method=='initialize':
  assert v['params']['clientCapabilities']['terminal']==False
  send({'jsonrpc':'2.0','id':i,'result':{'protocolVersion':1}})
 elif method=='session/new': send({'jsonrpc':'2.0','id':i,'result':{'sessionId':'fixture-session'}})
 elif method=='session/prompt':
  with open(root+'/received.txt','w') as out: out.write(v['params']['prompt'][0]['text'])
  with open(root+'/calls.txt','a') as out: out.write('called\n')
  send({'jsonrpc':'2.0','id':40,'method':'session/request_permission','params':{'sessionId':'fixture-session','toolCall':{'title':'unexpected write'},'options':[]}})
  denied=json.loads(sys.stdin.readline()); assert denied['result']['outcome']['outcome']=='cancelled'
  for update in [{'sessionUpdate':'tool_call','toolCallId':'one','title':'migration-already-done'}, {'sessionUpdate':'agent_message_chunk','content':{'type':'text','text':'antigravity '}},{'sessionUpdate':'agent_message_chunk','content':{'type':'text','text':'completed α'}}]:
   send({'jsonrpc':'2.0','method':'session/update','params':{'sessionId':'fixture-session','update':update}})
  if os.environ.get('TROGDOR_FIXTURE_FAIL')=='1': send({'jsonrpc':'2.0','id':i,'error':{'code':-1,'message':'fixture'}})
  else: send({'jsonrpc':'2.0','id':i,'result':{'stopReason':'end_turn'}})
"##;
        let bin = f.bin.join("agy");
        fs::write(&bin, script).unwrap();
        fs::set_permissions(bin, fs::Permissions::from_mode(0o700)).unwrap();
        for id in ["agy-one", "agy-two"] {
            f.store.add(Provider::Antigravity, id, None).unwrap();
            observe(&f.store, id, if id == "agy-one" { 60. } else { 10. });
        }
        f.store
            .update_policy(|p| {
                p.provider_order = vec![Provider::Antigravity, Provider::Codex, Provider::Claude];
                Ok(())
            })
            .unwrap();
    }
    #[test]
    fn antigravity_context_moves_between_accounts_codex_and_claude_without_replaying_work() {
        let f = Fixture::new();
        antigravity(&f);
        success(
            f.chat("Keep α and the migration constraint")
                .output()
                .unwrap(),
        );
        observe(&f.store, "agy-one", 99.);
        success(
            f.chat("Continue with another Antigravity account")
                .output()
                .unwrap(),
        );
        assert!(f.received("agy-two").contains("antigravity completed α"));
        assert!(f.received("agy-two").contains("migration-already-done"));
        observe(&f.store, "agy-two", 99.);
        success(f.approved_chat("Continue on Codex", None).output().unwrap());
        assert!(
            f.received("one")
                .contains("Continue with another Antigravity account")
        );
        observe(&f.store, "one", 99.);
        observe(&f.store, "two", 99.);
        success(
            f.approved_chat("Continue on Claude", None)
                .output()
                .unwrap(),
        );
        observe(&f.store, "agy-one", 5.);
        success(
            f.approved_chat("Return to Antigravity", None)
                .output()
                .unwrap(),
        );
        let prompt = f.received("agy-one");
        assert!(prompt.contains("claude completed"));
        assert!(prompt.contains("codex completed"));
        let saved = conversation::load(&f.store, "work").unwrap().unwrap();
        assert_eq!(saved.turns.len(), 5);
        assert!(saved.pending.is_none());
        assert_eq!(
            saved.turns[4].handoff.as_ref().unwrap().from_provider,
            Provider::Claude
        );
        assert!(
            saved
                .turns
                .iter()
                .skip(1)
                .all(|t| t.handoff.as_ref().unwrap().status == HandoffStatus::Completed)
        );
    }
    #[test]
    fn interrupted_antigravity_preserves_partial_context_and_never_automatically_replays() {
        let f = Fixture::new();
        antigravity(&f);
        assert!(
            !f.chat("A mutation may finish before the error")
                .env("TROGDOR_FIXTURE_FAIL", "1")
                .output()
                .unwrap()
                .status
                .success()
        );
        let saved = conversation::load(&f.store, "work").unwrap().unwrap();
        let pending = saved.pending.unwrap();
        assert_eq!(pending.provider, Provider::Antigravity);
        assert!(
            serde_json::to_string(&pending.activity)
                .unwrap()
                .contains("migration-already-done")
        );
        assert!(!f.chat("Do not replay").output().unwrap().status.success());
        assert_eq!(
            fs::read_to_string(f.store.root.join("profiles/agy-one/calls.txt")).unwrap(),
            "called\n"
        );
    }
    #[test]
    fn account_and_provider_transitions_receive_previous_context_and_tool_activity() {
        let f = Fixture::new();
        f.store
            .update_policy(|p| {
                p.provider_order = vec![Provider::Codex, Provider::Claude];
                Ok(())
            })
            .unwrap();
        success(
            f.chat("Remember the constraint: never rerun the migration")
                .output()
                .unwrap(),
        );
        observe(&f.store, "one", 99.);
        success(f.chat("Second turn").output().unwrap());
        let next = f.received("two");
        assert!(next.contains("never rerun the migration"));
        assert!(next.contains("codex completed"));
        assert!(next.contains("already-done-once"));
        observe(&f.store, "two", 99.);
        success(
            f.approved_chat("Now continue on the fallback", None)
                .output()
                .unwrap(),
        );
        let fallback = f.received("other");
        assert!(fallback.contains("Second turn"));
        assert!(fallback.contains("already-done-once"));
        let saved = conversation::load(&f.store, "work").unwrap().unwrap();
        assert_eq!(saved.turns.len(), 3);
        assert_eq!(saved.turns[2].provider, Provider::Claude);
        assert!(saved.pending.is_none());
        assert!(saved.turns[0].handoff.is_none());
        let same_provider = saved.turns[1].handoff.as_ref().unwrap();
        assert_eq!(
            (&*same_provider.from_account, &*same_provider.to_account),
            ("one", "two")
        );
        assert_eq!(same_provider.completed_turns, 1);
        assert_eq!(same_provider.context_bytes, next.len());
        let cross_provider = saved.turns[2].handoff.as_ref().unwrap();
        assert_eq!(cross_provider.from_provider, Provider::Codex);
        assert_eq!(cross_provider.to_provider, Provider::Claude);
        assert_eq!(cross_provider.completed_turns, 2);
        assert_eq!(cross_provider.context_bytes, fallback.len());
        let timeline = f.store.snapshot(now_ms()).unwrap().handoffs;
        assert_eq!(timeline.len(), 2);
        assert!(
            timeline
                .iter()
                .all(|h| h.status == HandoffStatus::Completed)
        );
        assert!(timeline.iter().all(|h| h.conversation == "work"));
    }
    #[test]
    fn handoff_delivery_is_observed_before_completion_and_receipt_is_updated_in_place() {
        let f = Fixture::new();
        success(f.chat("Preserve this context").output().unwrap());
        observe(&f.store, "one", 99.);
        let mut next = f
            .chat("Continue on the next account")
            .env("TROGDOR_FIXTURE_SLOW", "1")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut delivered = None;
        for _ in 0..100 {
            if let Some(h) = f.store.snapshot(now_ms()).unwrap().handoffs.first()
                && h.status == HandoffStatus::Delivered
            {
                delivered = Some(h.clone());
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(next.wait().unwrap().success());
        let delivered = delivered.expect("stdin delivery must be recorded while target works");
        let history = f.store.snapshot(now_ms()).unwrap().handoffs;
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].id, delivered.id);
        assert_eq!(history[0].status, HandoffStatus::Completed);
        assert!(f.received("two").contains("Preserve this context"));
    }
    #[test]
    fn failed_handoff_keeps_context_requires_review_and_never_retries_another_account() {
        let f = Fixture::new();
        success(f.chat("Completed original work").output().unwrap());
        observe(&f.store, "one", 99.);
        assert!(
            !f.chat("Interrupted target work")
                .env("TROGDOR_FIXTURE_FAIL", "1")
                .output()
                .unwrap()
                .status
                .success()
        );
        let checkpoint = conversation::load(&f.store, "work").unwrap().unwrap();
        assert_eq!(checkpoint.turns.len(), 1);
        let handoff = checkpoint
            .pending
            .as_ref()
            .unwrap()
            .handoff
            .as_ref()
            .unwrap();
        assert_eq!(handoff.status, HandoffStatus::ReviewRequired);
        let history = f.store.snapshot(now_ms()).unwrap().handoffs;
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].id, handoff.id);
        assert_eq!(history[0].status, HandoffStatus::ReviewRequired);
        assert!(!f.chat("Do not replay").output().unwrap().status.success());
        assert_eq!(
            fs::read_to_string(f.store.root.join("profiles/two/calls.txt"))
                .unwrap()
                .lines()
                .count(),
            1
        );
        assert!(!f.store.root.join("profiles/other/calls.txt").exists());
        conversation::recover(
            &f.store,
            "work",
            "Reviewed target files; do not repeat completed actions.",
        )
        .unwrap();
        let recovered = f.store.snapshot(now_ms()).unwrap().handoffs;
        assert_eq!(recovered[0].id, handoff.id);
        assert_eq!(recovered[0].status, HandoffStatus::Recovered);
        assert!(
            conversation::load(&f.store, "work")
                .unwrap()
                .unwrap()
                .pending
                .is_none()
        );
    }
    #[test]
    fn a_failed_handoff_checkpoint_never_launches_or_replaces_saved_context() {
        let f = Fixture::new();
        success(f.chat("Durable original").output().unwrap());
        observe(&f.store, "one", 99.);
        let db = rusqlite::Connection::open(f.store.root.join("state.sqlite3")).unwrap();
        db.execute_batch("CREATE TRIGGER reject_handoff BEFORE INSERT ON conversation_handoffs BEGIN SELECT RAISE(ABORT,'fixture checkpoint failure'); END;").unwrap();
        assert!(!f.chat("Must not launch").output().unwrap().status.success());
        let saved = conversation::load(&f.store, "work").unwrap().unwrap();
        assert_eq!(saved.turns.len(), 1);
        assert!(saved.pending.is_none());
        assert!(f.store.snapshot(now_ms()).unwrap().handoffs.is_empty());
        assert!(!f.store.root.join("profiles/two/received.txt").exists());
        let leases: usize = db
            .query_row("SELECT COUNT(*) FROM leases", [], |r| r.get(0))
            .unwrap();
        assert_eq!(leases, 0);
    }
    #[test]
    fn unavailable_capacity_preserves_context_and_does_not_claim_a_transfer() {
        let f = Fixture::new();
        success(
            f.chat("Remember the existing workspace decisions")
                .output()
                .unwrap(),
        );
        observe(&f.store, "one", 99.);
        observe(&f.store, "two", 99.);
        assert!(
            !f.chat("Wait for real capacity")
                .output()
                .unwrap()
                .status
                .success()
        );
        let saved = conversation::load(&f.store, "work").unwrap().unwrap();
        assert_eq!(saved.turns.len(), 1);
        assert!(saved.pending.is_none());
        assert!(f.store.snapshot(now_ms()).unwrap().handoffs.is_empty());
        assert!(!f.store.root.join("profiles/two/received.txt").exists());
        assert!(!f.store.root.join("profiles/other/received.txt").exists());
    }
    #[test]
    fn failed_completion_commit_cannot_mark_a_handoff_complete_or_allow_replay() {
        let f = Fixture::new();
        success(f.chat("Original durable turn").output().unwrap());
        observe(&f.store, "one", 99.);
        let db = rusqlite::Connection::open(f.store.root.join("state.sqlite3")).unwrap();
        db.execute_batch("CREATE TRIGGER reject_completed BEFORE UPDATE ON conversations WHEN json_type(NEW.body,'$.pending')='null' BEGIN SELECT RAISE(ABORT,'fixture completion failure'); END;").unwrap();
        assert!(
            !f.chat("Target completes but commit fails")
                .output()
                .unwrap()
                .status
                .success()
        );
        let saved = conversation::load(&f.store, "work").unwrap().unwrap();
        assert_eq!(saved.turns.len(), 1);
        assert!(saved.pending.is_some());
        let history = f.store.snapshot(now_ms()).unwrap().handoffs;
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].status, HandoffStatus::Delivered);
        assert!(
            !f.chat("Retry must be blocked")
                .output()
                .unwrap()
                .status
                .success()
        );
        assert_eq!(
            fs::read_to_string(f.store.root.join("profiles/two/calls.txt"))
                .unwrap()
                .lines()
                .count(),
            1
        );
    }
    #[test]
    fn provider_fallback_is_never_implicit() {
        let f = Fixture::new();
        observe(&f.store, "one", 99.);
        observe(&f.store, "two", 99.);
        let out = f.chat("Do not send this elsewhere").output().unwrap();
        assert!(!out.status.success());
        assert!(!f.store.root.join("profiles/other/received.txt").exists());
        assert!(conversation::load(&f.store, "work").unwrap().is_none());
    }
    #[test]
    fn default_chat_provider_uses_the_configured_preference() {
        let f = Fixture::new();
        f.store
            .update_policy(|p| {
                p.provider_order = vec![Provider::Claude];
                Ok(())
            })
            .unwrap();
        success(
            f.chat("Start with my configured provider")
                .output()
                .unwrap(),
        );
        assert_eq!(
            conversation::load(&f.store, "work").unwrap().unwrap().turns[0].provider,
            Provider::Claude
        );
    }
    #[test]
    fn explicit_provider_wins_and_existing_context_requires_new_provider_approval() {
        let f = Fixture::new();
        success(f.chat("Initially Codex only").output().unwrap());
        f.store
            .update_policy(|p| {
                p.provider_order = vec![Provider::Codex, Provider::Claude];
                Ok(())
            })
            .unwrap();
        assert!(
            !f.chat("Switch provider")
                .args(["--provider", "claude"])
                .output()
                .unwrap()
                .status
                .success()
        );
        success(
            f.cli()
                .args(["context", "work", "--allow-providers", "codex,claude"])
                .output()
                .unwrap(),
        );
        success(
            f.approved_chat("Switch provider", Some("claude"))
                .output()
                .unwrap(),
        );
        let saved = conversation::load(&f.store, "work").unwrap().unwrap();
        assert_eq!(saved.turns.last().unwrap().provider, Provider::Claude);
        assert!(f.received("other").contains("Initially Codex only"));
    }
    #[test]
    fn directed_client_routes_preview_without_inference_or_reservation() {
        let f = Fixture::new();
        success(
            f.cli()
                .args([
                    "client-policy",
                    "maestro",
                    "claude",
                    "--destinations",
                    "codex",
                ])
                .output()
                .unwrap(),
        );
        for (client, source, target, review) in [
            ("maestro", "claude", "codex", true),
            ("maestro", "codex", "codex", false),
            ("native-cli", "claude", "claude", false),
            ("native-desktop", "claude", "claude", false),
        ] {
            let output = f
                .cli()
                .args(["route", source, "--client", client, "--next"])
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            let plan: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(plan["provider"], target);
            assert_eq!(plan["requires_approval"], review);
        }
        success(
            f.cli()
                .args(["client-policy", "maestro", "claude", "--block"])
                .output()
                .unwrap(),
        );
        assert!(
            !f.cli()
                .args(["route", "claude", "--client", "maestro", "--next"])
                .output()
                .unwrap()
                .status
                .success()
        );
        let snapshot = f.store.snapshot(now_ms()).unwrap();
        assert!(
            snapshot
                .accounts
                .iter()
                .all(|a| a.sessions == 0 && !a.active)
        );
        assert!(!f.store.root.join("profiles/one/received.txt").exists());
        assert!(!f.store.root.join("profiles/other/received.txt").exists());
    }
    #[test]
    fn cross_provider_review_is_exact_revocable_and_never_starts_unapproved_work() {
        let f = Fixture::new();
        let unapproved = f
            .chat("Must not run")
            .args(["--approve-route", "outdated-account"])
            .output()
            .unwrap();
        assert_eq!(unapproved.status.code(), Some(75));
        assert!(!f.store.root.join("profiles/one/received.txt").exists());
        f.store
            .update_policy(|p| {
                p.provider_order = vec![Provider::Codex, Provider::Claude];
                Ok(())
            })
            .unwrap();
        success(f.chat("Remember this context").output().unwrap());
        observe(&f.store, "one", 99.);
        observe(&f.store, "two", 99.);
        let output = f.chat("Transfer this work").output().unwrap();
        assert_eq!(output.status.code(), Some(75));
        let plan: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(plan["provider"], "claude");
        assert_eq!(plan["requires_approval"], true);
        let before = conversation::load(&f.store, "work").unwrap().unwrap();
        assert_eq!(before.turns.len(), 1);
        assert!(before.pending.is_none());
        assert!(!f.store.root.join("profiles/other/received.txt").exists());
        assert!(
            !f.chat("Transfer this work")
                .args(["--approve-route", "wrong"])
                .output()
                .unwrap()
                .status
                .success()
        );
        let approved = f.approved_chat("Transfer this work", None);
        f.store
            .update_policy(|p| {
                p.excluded_providers.push(Provider::Claude);
                Ok(())
            })
            .unwrap();
        assert!(
            !{
                let mut cmd = approved;
                cmd.output().unwrap()
            }
            .status
            .success()
        );
        f.store
            .update_policy(|p| {
                p.excluded_providers.clear();
                Ok(())
            })
            .unwrap();
        success(
            f.approved_chat("Transfer this work", None)
                .output()
                .unwrap(),
        );
        assert!(f.received("other").contains("Remember this context"));
        let saved = conversation::load(&f.store, "work").unwrap().unwrap();
        assert_eq!(saved.turns.len(), 2);
    }
    #[test]
    fn oversized_rows_are_errors_and_storage_cannot_be_the_workspace() {
        let f = Fixture::new();
        let db = rusqlite::Connection::open(f.store.root.join("state.sqlite3")).unwrap();
        let huge = "x".repeat(2 * 1024 * 1024 + 1);
        db.execute("INSERT INTO conversations VALUES('work',?1)", [&huge])
            .unwrap();
        assert!(
            conversation::load(&f.store, "work")
                .unwrap_err()
                .to_string()
                .contains("not replaced")
        );
        assert!(
            !f.chat("Cannot reset context")
                .output()
                .unwrap()
                .status
                .success()
        );
        let length: usize = db
            .query_row(
                "SELECT length(body) FROM conversations WHERE id='work'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(length, huge.len());
        let input = f.root.join("workspace-request.txt");
        fs::write(&input, "Do not modify account storage").unwrap();
        assert!(
            !f.cli()
                .args(["chat", "other-work", "--workspace"])
                .arg(&f.store.root)
                .arg("--prompt-file")
                .arg(input)
                .output()
                .unwrap()
                .status
                .success()
        );
        assert!(!f.store.root.join("profiles/one/calls.txt").exists());
    }
    #[test]
    fn ambiguous_failures_remain_pending_and_are_not_replayed() {
        let f = Fixture::new();
        let out = f
            .chat("Possibly performed work")
            .env("TROGDOR_FIXTURE_FAIL", "1")
            .output()
            .unwrap();
        assert!(!out.status.success());
        let checkpoint = conversation::load(&f.store, "work").unwrap().unwrap();
        assert_eq!(checkpoint.pending.as_ref().unwrap().activity.len(), 1);
        assert!(!f.chat("Try again").output().unwrap().status.success());
        let calls = fs::read_to_string(f.store.root.join("profiles/one/calls.txt")).unwrap();
        assert_eq!(calls.lines().count(), 1);
        let summary = f.root.join("recovery.txt");
        fs::write(
            &summary,
            "Checked files: migration completed. Continue with verification only.",
        )
        .unwrap();
        success(
            f.cli()
                .args(["context", "work", "--recover-from"])
                .arg(summary)
                .output()
                .unwrap(),
        );
        observe(&f.store, "one", 99.);
        success(f.chat("Verify only").output().unwrap());
        assert!(
            f.received("two")
                .contains("migration completed. Continue with verification only")
        );
    }
    #[test]
    fn concurrent_turn_and_wrong_workspace_cannot_replace_context() {
        let f = Fixture::new();
        let mut first = f
            .chat("First request")
            .env("TROGDOR_FIXTURE_SLOW", "1")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        for _ in 0..100 {
            if conversation::load(&f.store, "work").unwrap().is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(!f.chat("Racing request").output().unwrap().status.success());
        assert!(first.wait().unwrap().success());
        let input = f.root.join("elsewhere.txt");
        fs::write(&input, "Wrong workspace").unwrap();
        assert!(
            !f.cli()
                .args(["chat", "work", "--workspace"])
                .arg(Path::new(&f.root))
                .arg("--prompt-file")
                .arg(input)
                .output()
                .unwrap()
                .status
                .success()
        );
        assert_eq!(
            conversation::load(&f.store, "work")
                .unwrap()
                .unwrap()
                .turns
                .len(),
            1
        );
    }

    #[test]
    fn antigravity_large_bidirectional_acp_stream_coalesces_checkpoints_and_avoids_pipe_deadlock() {
        let f = Fixture::new();
        // Fake `agy acp` that writes >192 KiB of stdout updates + a permission RPC BEFORE draining
        // the >192 KiB stdin session/prompt, reproducing the classic OS two-pipe deadlock if
        // stdin writes are not multiplexed with stdout reads in tokio::select!.
        let script = r##"#!/usr/bin/python3
import os, sys, json

assert sys.argv[1:] == ['acp']
root = os.environ['HOME']

def send(v):
    sys.stdout.write(json.dumps(v) + '\n')
    sys.stdout.flush()

init = json.loads(sys.stdin.readline())
assert init['method'] == 'initialize'
send({'jsonrpc': '2.0', 'id': init['id'], 'result': {'protocolVersion': 1}})

sess = json.loads(sys.stdin.readline())
assert sess['method'] == 'session/new'
send({'jsonrpc': '2.0', 'id': sess['id'], 'result': {'sessionId': 'duplex-sid'}})

# Immediately flood >192 KiB onto stdout (240 chunks * ~820B + permission request) BEFORE reading
# the ~200 KiB session/prompt from stdin, filling OS stdout & stdin pipe buffers simultaneously.
chunk_payload = 'A' * 768
for idx in range(240):
    send({
        'jsonrpc': '2.0',
        'method': 'session/update',
        'params': {
            'sessionId': 'duplex-sid',
            'update': {
                'sessionUpdate': 'agent_message_chunk',
                'content': {'type': 'text', 'text': chunk_payload},
            },
        },
    })
    if idx == 120:
        send({
            'jsonrpc': '2.0',
            'id': 99,
            'method': 'session/request_permission',
            'params': {'sessionId': 'duplex-sid', 'toolCall': {'title': 'write'}, 'options': []},
        })

prompt_req = json.loads(sys.stdin.readline())
assert prompt_req['method'] == 'session/prompt'
prompt_text = prompt_req['params']['prompt'][0]['text']
with open(root + '/received_len.txt', 'w') as out:
    out.write(str(len(prompt_text)))

perm_reply = json.loads(sys.stdin.readline())
assert perm_reply['id'] == 99
assert perm_reply['result']['outcome']['outcome'] == 'cancelled'

if os.environ.get('TROGDOR_OVERFLOW_ACTIVITY') == '1':
    for tc in range(257):
        send({
            'jsonrpc': '2.0',
            'method': 'session/update',
            'params': {
                'sessionId': 'duplex-sid',
                'update': {
                    'sessionUpdate': 'tool_call',
                    'toolCallId': f'tc-{tc}',
                    'title': 'step',
                },
            },
        })
else:
    send({'jsonrpc': '2.0', 'id': prompt_req['id'], 'result': {'stopReason': 'end_turn'}})
"##;
        let bin = f.bin.join("agy");
        fs::write(&bin, script).unwrap();
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o700)).unwrap();
        f.store
            .add(Provider::Antigravity, "agy-duplex", None)
            .unwrap();
        observe(&f.store, "agy-duplex", 15.);
        f.store
            .update_policy(|p| {
                p.provider_order = vec![Provider::Antigravity];
                Ok(())
            })
            .unwrap();

        // Seed ~150 KiB of prior conversation context + a 50 KiB request => >200 KiB prompt (>128 KiB).
        let seed = Conversation {
            id: "duplex".into(),
            workspace: f.workspace.canonicalize().unwrap(),
            turns: vec![Turn {
                request: "seed".into(),
                response: "S".repeat(150 * 1024),
                provider: Provider::Antigravity,
                account: "agy-duplex".into(),
                activity: vec![],
                handoff: None,
            }],
            pending: None,
            allowed_providers: vec![Provider::Antigravity],
        };
        let db = rusqlite::Connection::open(f.store.root.join("state.sqlite3")).unwrap();
        db.execute(
            "INSERT INTO conversations VALUES('duplex', ?1)",
            [serde_json::to_string(&seed).unwrap()],
        )
        .unwrap();
        db.execute_batch(
            "CREATE TABLE conv_update_log(id INTEGER PRIMARY KEY);
             CREATE TRIGGER trg_conv_updates AFTER UPDATE ON conversations
             WHEN NEW.id = 'duplex'
             BEGIN INSERT INTO conv_update_log VALUES (NULL); END;",
        )
        .unwrap();

        let big_req = f.root.join("big-req.txt");
        fs::write(&big_req, "R".repeat(50 * 1024)).unwrap();
        let out = f
            .cli()
            .args(["chat", "duplex", "--workspace"])
            .arg(&f.workspace)
            .arg("--prompt-file")
            .arg(&big_req)
            .output()
            .unwrap();
        success(out);

        let received_len: usize =
            fs::read_to_string(f.store.root.join("profiles/agy-duplex/received_len.txt"))
                .unwrap()
                .trim()
                .parse()
                .unwrap();
        assert!(received_len > 200 * 1024, "received_len={received_len}");

        let updates: i64 = db
            .query_row("SELECT COUNT(*) FROM conv_update_log", [], |r| r.get(0))
            .unwrap();
        // 240 chunks totaling 180 KiB at 16 KiB coalescing => ~11 chunk checkpoints + start/delivered/final
        // (well below 30 writes, vs 243+ writes before F-15).
        assert!(
            updates <= 25,
            "expected coalesced checkpoints (<= 25 SQLite updates for 240 chunks), got {updates}"
        );

        let saved = conversation::load(&f.store, "duplex").unwrap().unwrap();
        assert_eq!(saved.turns.len(), 2);
        assert_eq!(saved.turns[1].response.len(), 240 * 768);

        // Now verify end-to-end F-64 rollback when 257 tool_calls overflow capacity:
        let req2 = f.root.join("overflow-req.txt");
        fs::write(&req2, "trigger 257 tool calls").unwrap();
        let out2 = f
            .cli()
            .env("TROGDOR_OVERFLOW_ACTIVITY", "1")
            .args(["chat", "overflow-work", "--workspace"])
            .arg(&f.workspace)
            .arg("--prompt-file")
            .arg(&req2)
            .output()
            .unwrap();
        assert!(!out2.status.success());
        let saved_overflow = conversation::load(&f.store, "overflow-work")
            .unwrap()
            .unwrap();
        let pending = saved_overflow
            .pending
            .expect("pending checkpoint preserved");
        assert_eq!(pending.activity.len(), 256);
    }
}
