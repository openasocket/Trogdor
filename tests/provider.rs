use serde_json::json;
use trogdor::{
    model::*,
    provider::{observe, parse_codex_limits, scan_usage},
    store::Store,
};
#[test]
fn parses_both_windows_and_rejects_bad_values() {
    let mut v = json!({"rateLimits":{"primary":{"usedPercent":2,"windowDurationMins":300,"resetsAt":2000000000},"secondary":{"usedPercent":96,"windowDurationMins":10080,"resetsAt":2000000000}}});
    let w = parse_codex_limits(&v).unwrap();
    assert_eq!(w[1].key, "weekly");
    assert_eq!(w[1].used_pct, 96.);
    v["rateLimits"]["primary"]["resetsAt"] = json!(i64::MAX);
    assert!(parse_codex_limits(&v).is_err());
    v["rateLimits"]["primary"]["usedPercent"] = json!(-1);
    assert!(parse_codex_limits(&v).is_err());
    assert!(parse_codex_limits(&json!({})).is_err());
}
#[test]
fn codex_reset_units_and_merged_windows_never_promise_early_recovery() {
    let mut value = json!({"rateLimits":{
        "primary":{"usedPercent":100,"windowDurationMins":300,"resetsAt":2000000000},
        "secondary":{"usedPercent":100,"windowDurationMins":300,"resetsAt":2000003600000_i64}
    }});
    let windows = parse_codex_limits(&value).unwrap();
    assert_eq!(windows.len(), 1);
    assert_eq!(windows[0].resets_at_ms, Some(2000003600000));
    for missing in [json!(0), json!(null)] {
        value["rateLimits"]["secondary"]["resetsAt"] = missing;
        assert_eq!(parse_codex_limits(&value).unwrap()[0].resets_at_ms, None);
    }
}

#[test]
fn claude_deduplicates_streamed_usage_and_includes_cache() {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir(d.path().join("projects")).unwrap();
    let ts = "2026-11-28T12:00:00Z";
    let now = chrono::DateTime::parse_from_rfc3339(ts)
        .unwrap()
        .timestamp_millis();
    let line = json!({"timestamp":ts,"message":{"id":"same","usage":{"input_tokens":100,"output_tokens":50,"cache_read_input_tokens":200,"cache_creation_input_tokens":20}}});
    std::fs::write(
        d.path().join("projects/session.jsonl"),
        format!("{line}\n{line}\n"),
    )
    .unwrap();
    let u = scan_usage(d.path(), Provider::Claude, now).unwrap();
    assert_eq!(u.tokens_24h, 370);
    assert_eq!(u.tokens_5m, 370);
    assert!(u.complete);
}
#[test]
fn incomplete_or_undated_usage_cannot_authorize_budget() {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir(d.path().join("sessions")).unwrap();
    let path = d.path().join("sessions/session.jsonl");
    std::fs::write(
        &path,
        b"{\"payload\":{\"info\":{\"total_token_usage\":{\"input_tokens\":10}}}}\n",
    )
    .unwrap();
    assert!(
        !scan_usage(d.path(), Provider::Codex, trogdor::now_ms())
            .unwrap()
            .complete
    );
    std::fs::write(&path, b"{\"unfinished\":").unwrap();
    assert!(
        !scan_usage(d.path(), Provider::Codex, trogdor::now_ms())
            .unwrap()
            .complete
    );
}
#[tokio::test]
async fn budget_does_not_make_unsigned_or_unprobed_account_ready() {
    let d = tempfile::tempdir().unwrap();
    let s = Store::open(d.path().canonicalize().unwrap()).unwrap();
    for (provider, id) in [(Provider::Codex, "codex"), (Provider::Claude, "claude")] {
        let a = s.add(provider, id, Some(1_000_000)).unwrap();
        let o = observe(s.root.clone(), a.clone(), trogdor::now_ms()).await;
        assert_eq!(
            readiness(&a, Some(&o), &Policy::default(), trogdor::now_ms()),
            Readiness::Unknown
        );
    }
}
#[cfg(unix)]
#[test]
fn dangling_usage_symlink_is_not_an_empty_history() {
    let d = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(d.path().join("missing"), d.path().join("projects")).unwrap();
    assert!(
        !scan_usage(d.path(), Provider::Claude, trogdor::now_ms())
            .unwrap()
            .complete
    );
}
#[test]
fn malformed_token_values_are_incomplete() {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir(d.path().join("projects")).unwrap();
    let v = json!({"timestamp":chrono::Utc::now().to_rfc3339(),"message":{"id":"one","usage":{"input_tokens":"1000","output_tokens":4}}});
    std::fs::write(d.path().join("projects/session.jsonl"), format!("{v}\n")).unwrap();
    assert!(
        !scan_usage(d.path(), Provider::Claude, trogdor::now_ms())
            .unwrap()
            .complete
    );
}
