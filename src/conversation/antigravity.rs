//! ACP adapter for Antigravity. Complete context is sent once; failed turns remain pending.
use super::*;
use std::{collections::VecDeque, future::Future, pin::Pin, time::Instant};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{ChildStdin, ChildStdout},
};

const MAX_ACTIVITY_ITEMS: usize = 256;
const MAX_OUTBOX_FRAMES: usize = 64;
const CHUNK_CHECKPOINT_BYTES: usize = 16 * 1024;
const CHUNK_CHECKPOINT_INTERVAL: Duration = Duration::from_secs(2);

struct OutboundFrame {
    bytes: Vec<u8>,
    mark_prompt_delivered: bool,
}

type WriteFuture = Pin<Box<dyn Future<Output = (ChildStdin, std::io::Result<bool>)> + Send>>;

/// Exact byte length of `s` inside a `serde_json` string value (excluding surrounding quotes).
fn json_escaped_str_len(s: &str) -> usize {
    let mut len = 0usize;
    for &b in s.as_bytes() {
        len += match b {
            b'"' | b'\\' | 0x08 | 0x09 | 0x0A | 0x0C | 0x0D => 2,
            0x00..=0x1F => 6,
            _ => 1,
        };
    }
    len
}

fn encode_frame(value: &Value, mark_prompt_delivered: bool) -> Result<OutboundFrame> {
    let mut bytes = serde_json::to_vec(value)?;
    bytes.push(b'\n');
    Ok(OutboundFrame {
        bytes,
        mark_prompt_delivered,
    })
}

fn start_next_write(
    input: &mut Option<ChildStdin>,
    outbox: &mut VecDeque<OutboundFrame>,
    in_flight: &mut Option<WriteFuture>,
) -> Result<()> {
    if in_flight.is_none()
        && let Some(frame) = outbox.pop_front()
    {
        let mut stdin = input.take().context("Antigravity input unavailable.")?;
        *in_flight = Some(Box::pin(async move {
            let res = async {
                stdin.write_all(&frame.bytes).await?;
                stdin.flush().await?;
                Ok(frame.mark_prompt_delivered)
            }
            .await;
            (stdin, res)
        }));
    }
    Ok(())
}

struct CheckpointState {
    serialized_len: usize,
    dirty_chunks: bool,
    uncheckpointed_bytes: usize,
    last_checkpoint_at: Instant,
}

impl CheckpointState {
    async fn flush(&mut self, store: &Store, c: &Conversation) -> Result<()> {
        checkpoint(store, c).await?;
        self.dirty_chunks = false;
        self.uncheckpointed_bytes = 0;
        self.last_checkpoint_at = Instant::now();
        Ok(())
    }
}

struct Transport {
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
    bytes: usize,
    lines: usize,
    session: Option<String>,
    response: String,
}

impl Transport {
    async fn finish_write(
        &mut self,
        store: &Store,
        c: &mut Conversation,
        stdin: ChildStdin,
        write_res: std::io::Result<bool>,
        ckpt: &mut CheckpointState,
    ) -> Result<()> {
        self.input = Some(stdin);
        let delivered_prompt = write_res?;
        if delivered_prompt {
            if let Some(h) = c.pending.as_mut().and_then(|p| p.handoff.as_mut()) {
                h.status = HandoffStatus::Delivered;
            }
            ckpt.serialized_len = serde_json::to_vec(c)?.len();
            ckpt.flush(store, c).await?;
        }
        Ok(())
    }

    async fn call(
        &mut self,
        store: &Store,
        c: &mut Conversation,
        lease: &str,
        id: u64,
        method: &str,
        params: Value,
    ) -> Result<Value> {
        let mut ckpt = CheckpointState {
            serialized_len: serde_json::to_vec(c)?.len(),
            dirty_chunks: false,
            uncheckpointed_bytes: 0,
            last_checkpoint_at: Instant::now(),
        };
        let res = self
            .call_inner(store, c, lease, id, method, params, &mut ckpt)
            .await;
        if res.is_err() && ckpt.dirty_chunks {
            let _ = checkpoint(store, c).await;
        }
        res
    }

    #[allow(clippy::too_many_arguments)]
    async fn call_inner(
        &mut self,
        store: &Store,
        c: &mut Conversation,
        lease: &str,
        id: u64,
        method: &str,
        params: Value,
        ckpt: &mut CheckpointState,
    ) -> Result<Value> {
        let max_checkpoint_bytes = MAX_RECORD - RECOVERY_HEADROOM;

        let mut outbox = VecDeque::new();
        outbox.push_back(encode_frame(
            &json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}),
            method == "session/prompt",
        )?);
        let mut in_flight_write: Option<WriteFuture> = None;

        let mut heartbeat = tokio::time::interval(Duration::from_secs(5));
        heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut line = vec![];

        loop {
            start_next_write(&mut self.input, &mut outbox, &mut in_flight_write)?;
            let flush_deadline = ckpt.last_checkpoint_at + CHUNK_CHECKPOINT_INTERVAL;
            let flush_armed = ckpt.dirty_chunks;
            let mut limited = (&mut self.output).take((MAX_LINE + 1 - line.len()) as u64);

            tokio::select! {
                biased;
                _ = heartbeat.tick() => {
                    let account_id = c
                        .pending
                        .as_ref()
                        .context("Pending checkpoint disappeared.")?
                        .account
                        .clone();
                    let (s, l) = (store.clone(), lease.to_string());
                    if !matches!(
                        tokio::task::spawn_blocking(move || s.renew_or_restore(&l, &account_id, crate::now_ms())).await,
                        Ok(Ok(()))
                    ) {
                        eprintln!("[trogdor] Session accounting delayed; your harness continues running.");
                    }
                }
                (stdin, write_res) = async {
                    in_flight_write.as_mut().expect("guarded").await
                }, if in_flight_write.is_some() => {
                    in_flight_write = None;
                    self.finish_write(store, c, stdin, write_res, ckpt).await?;
                }
                _ = tokio::time::sleep_until(flush_deadline.into()), if flush_armed => {
                    ckpt.flush(store, c).await?;
                }
                read = limited.read_until(b'\n', &mut line) => {
                    let n = read?;
                    self.bytes += line.len();
                    self.lines += 1;
                    ensure!(
                        n > 0 && line.len() <= MAX_LINE && self.bytes <= MAX_RECORD && self.lines <= 4096,
                        "Antigravity output ended or exceeded its limit."
                    );
                    let event: Value = serde_json::from_slice(&line)
                        .context("Antigravity returned invalid ACP JSON.")?;
                    line.clear();

                    if event.get("id").is_some() && event.get("method").is_none() {
                        ensure!(
                            event["id"] == id && event.get("error").is_none(),
                            "Antigravity rejected the ACP request."
                        );
                        let result = event
                            .get("result")
                            .cloned()
                            .context("Antigravity response is missing its result.")?;
                        while in_flight_write.is_some() || !outbox.is_empty() {
                            start_next_write(&mut self.input, &mut outbox, &mut in_flight_write)?;
                            if let Some(fut) = in_flight_write.take() {
                                let (stdin, write_res) =
                                    tokio::time::timeout(Duration::from_secs(5), fut)
                                        .await
                                        .context("Antigravity finished before draining request input.")?;
                                self.finish_write(store, c, stdin, write_res, ckpt).await?;
                            }
                        }
                        if ckpt.dirty_chunks {
                            ckpt.flush(store, c).await?;
                        }
                        return Ok(result);
                    }

                    if event.get("id").is_some() {
                        // This client never grants an unexpected tool, file or terminal capability.
                        let response = if event["method"] == "session/request_permission" {
                            json!({"jsonrpc":"2.0","id":event["id"],"result":{"outcome":{"outcome":"cancelled"}}})
                        } else {
                            json!({"jsonrpc":"2.0","id":event["id"],"error":{"code":-32601,"message":"Client capability unavailable"}})
                        };
                        ensure!(
                            outbox.len() < MAX_OUTBOX_FRAMES,
                            "Antigravity queued too many concurrent capability requests."
                        );
                        outbox.push_back(encode_frame(&response, false)?);
                        continue;
                    }

                    if event["method"] != "session/update" {
                        continue;
                    }
                    ensure!(
                        self.session.is_some()
                            && self.session.as_deref() == event["params"]["sessionId"].as_str(),
                        "Antigravity update has a different session identity."
                    );
                    let update = &event["params"]["update"];
                    let kind = update["sessionUpdate"]
                        .as_str()
                        .context("Invalid ACP update.")?;
                    ensure!(kind != "error", "Antigravity reported a failed turn.");

                    if kind == "agent_message_chunk" {
                        let chunk = update["content"]["text"]
                            .as_str()
                            .context("Antigravity returned a non-text response.")?;
                        if chunk.is_empty() {
                            continue;
                        }
                        ensure!(
                            self.response.len() + chunk.len() <= MAX_CONTEXT,
                            "Antigravity response exceeds portable context capacity."
                        );
                        let existing_idx = {
                            let activity = &c
                                .pending
                                .as_ref()
                                .context("Pending checkpoint disappeared.")?
                                .activity;
                            activity
                                .iter()
                                .position(|v| v["type"] == "antigravity_response")
                        };

                        if let Some(idx) = existing_idx {
                            let activity_len = c
                                .pending
                                .as_ref()
                                .context("Pending checkpoint disappeared.")?
                                .activity
                                .len();
                            let projected_len =
                                ckpt.serialized_len.saturating_add(json_escaped_str_len(chunk));
                            if activity_len > MAX_ACTIVITY_ITEMS
                                || projected_len > max_checkpoint_bytes
                            {
                                bail!(
                                    "Antigravity activity exceeds checkpoint capacity; review this turn."
                                );
                            }
                            let prev_resp_len = self.response.len();
                            self.response.push_str(chunk);
                            let prev_text_len = {
                                let activity = &mut c
                                    .pending
                                    .as_mut()
                                    .context("Pending checkpoint disappeared.")?
                                    .activity;
                                if let Some(Value::String(s)) = activity[idx].get_mut("text") {
                                    let prev = s.len();
                                    s.push_str(chunk);
                                    Some(prev)
                                } else {
                                    activity[idx]["text"] = Value::String(self.response.clone());
                                    None
                                }
                            };
                            if projected_len.saturating_add(64) >= max_checkpoint_bytes {
                                let exact_len = serde_json::to_vec(c)?.len();
                                if exact_len > max_checkpoint_bytes {
                                    self.response.truncate(prev_resp_len);
                                    if let Some(activity_entry) = c
                                        .pending
                                        .as_mut()
                                        .and_then(|p| p.activity.get_mut(idx))
                                    {
                                        if let (Some(prev), Some(Value::String(s))) =
                                            (prev_text_len, activity_entry.get_mut("text"))
                                        {
                                            s.truncate(prev);
                                        } else {
                                            activity_entry["text"] =
                                                Value::String(self.response.clone());
                                        }
                                    }
                                    bail!(
                                        "Antigravity activity exceeds checkpoint capacity; review this turn."
                                    );
                                }
                                ckpt.serialized_len = exact_len;
                            } else {
                                ckpt.serialized_len = projected_len;
                            }
                        } else {
                            {
                                let activity = &mut c
                                    .pending
                                    .as_mut()
                                    .context("Pending checkpoint disappeared.")?
                                    .activity;
                                activity.push(
                                    json!({"type":"antigravity_response","text":chunk}),
                                );
                            }
                            let new_len = serde_json::to_vec(c)?.len();
                            let over_items = c
                                .pending
                                .as_ref()
                                .is_some_and(|p| p.activity.len() > MAX_ACTIVITY_ITEMS);
                            if over_items || new_len > max_checkpoint_bytes {
                                if let Some(p) = c.pending.as_mut() {
                                    p.activity.pop();
                                }
                                bail!(
                                    "Antigravity activity exceeds checkpoint capacity; review this turn."
                                );
                            }
                            self.response.push_str(chunk);
                            ckpt.serialized_len = new_len;
                        }

                        ckpt.dirty_chunks = true;
                        ckpt.uncheckpointed_bytes =
                            ckpt.uncheckpointed_bytes.saturating_add(chunk.len());
                        if ckpt.uncheckpointed_bytes >= CHUNK_CHECKPOINT_BYTES
                            || ckpt.last_checkpoint_at.elapsed() >= CHUNK_CHECKPOINT_INTERVAL
                        {
                            ckpt.flush(store, c).await?;
                        }
                    } else if matches!(kind, "tool_call" | "tool_call_update") {
                        {
                            let activity = &mut c
                                .pending
                                .as_mut()
                                .context("Pending checkpoint disappeared.")?
                                .activity;
                            activity.push(event);
                        }
                        let new_len = serde_json::to_vec(c)?.len();
                        let over_items = c
                            .pending
                            .as_ref()
                            .is_some_and(|p| p.activity.len() > MAX_ACTIVITY_ITEMS);
                        if over_items || new_len > max_checkpoint_bytes {
                            if let Some(p) = c.pending.as_mut() {
                                p.activity.pop();
                            }
                            bail!(
                                "Antigravity activity exceeds checkpoint capacity; review this turn."
                            );
                        }
                        ckpt.serialized_len = new_len;
                        ckpt.flush(store, c).await?;
                    } else {
                        continue;
                    }
                }
            }
        }
    }
}

pub(super) async fn execute(
    store: &Store,
    c: &mut Conversation,
    account: &Account,
    lease: &str,
    prompt: &str,
) -> Result<String> {
    let mut command = std::process::Command::new(profiles::executable(Provider::Antigravity)?);
    profiles::configure(&mut command, &store.root, account)?;
    command
        .arg("acp")
        .current_dir(&c.workspace)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let mut child = tokio::process::Command::from(command)
        .kill_on_drop(true)
        .spawn()
        .context("Could not start Antigravity ACP.")?;
    let mut transport = Transport {
        input: Some(
            child
                .stdin
                .take()
                .context("Antigravity input unavailable.")?,
        ),
        output: BufReader::new(
            child
                .stdout
                .take()
                .context("Antigravity output unavailable.")?,
        ),
        bytes: 0,
        lines: 0,
        session: None,
        response: String::new(),
    };
    let result = async {
        let init = tokio::time::timeout(
            Duration::from_secs(10),
            transport.call(
                store,
                c,
                lease,
                1,
                "initialize",
                json!({
                    "protocolVersion": 1,
                    "clientInfo": {"name": "trogdor", "version": env!("CARGO_PKG_VERSION")},
                    "clientCapabilities": {
                        "fs": {"readTextFile": false, "writeTextFile": false},
                        "terminal": false
                    }
                }),
            ),
        )
        .await
        .context("Antigravity handshake timed out.")??;
        ensure!(
            init["protocolVersion"] == 1,
            "Antigravity ACP version is unsupported."
        );
        let workspace = c.workspace.clone();
        let session = tokio::time::timeout(
            Duration::from_secs(10),
            transport.call(
                store,
                c,
                lease,
                2,
                "session/new",
                json!({"cwd": workspace, "mcpServers": []}),
            ),
        )
        .await
        .context("Antigravity session setup timed out.")??;
        let sid = session["sessionId"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 160 && !s.chars().any(char::is_control))
            .context("Invalid Antigravity session identity.")?
            .to_string();
        transport.session = Some(sid.clone());
        let done = transport
            .call(
                store,
                c,
                lease,
                3,
                "session/prompt",
                json!({"sessionId": sid, "prompt": [{"type": "text", "text": prompt}]}),
            )
            .await?;
        ensure!(
            done["stopReason"] == "end_turn" && !transport.response.trim().is_empty(),
            "Antigravity did not report a complete turn."
        );
        Ok(transport.response.clone())
    }
    .await;
    drop(transport);
    let _ = child.kill().await;
    let _ = child.wait().await;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_escaped_str_len_matches_serde_json_across_control_and_unicode() {
        let mut all_ascii = String::new();
        for b in 0u8..=0x7F {
            all_ascii.push(b as char);
        }
        for sample in [
            "",
            "plain ascii",
            "quotes \" and slashes \\ and \n\r\t\x08\x0c",
            &all_ascii,
            "unicode α 🔥 \u{2028} \u{2029} \u{feff} 🐉",
        ] {
            let expected = serde_json::to_vec(sample).unwrap().len() - 2;
            assert_eq!(json_escaped_str_len(sample), expected, "sample={sample:?}");
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn transient_heartbeat_failure_does_not_abort_live_acp_turn() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(temp.path().join("state")).unwrap();
        store.add(Provider::Antigravity, "agy-hb", None).unwrap();

        // Fill all 20 lease slots so renew_or_restore("untracked-lease", ...) fails immediately
        // on the t=0 first tick of heartbeat.tick().
        let future_exp = crate::now_ms() + 120_000;
        {
            let conn = store.connect().unwrap();
            for i in 0..20 {
                conn.execute(
                    "INSERT INTO leases VALUES(?1, ?2, ?3)",
                    params![format!("busy-lease-{i}"), "agy-hb", future_exp],
                )
                .unwrap();
            }
        }
        assert!(
            store
                .renew_or_restore("untracked-lease", "agy-hb", crate::now_ms())
                .is_err()
        );

        let mut child = tokio::process::Command::new("/usr/bin/python3")
            .arg("-c")
            .arg(
                r#"import sys, json
line = sys.stdin.readline()
req = json.loads(line)
print(json.dumps({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"sid-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"survived heartbeat error"}}}}), flush=True)
print(json.dumps({"jsonrpc":"2.0","id":req["id"],"result":{"stopReason":"end_turn"}}), flush=True)
"#,
            )
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap();

        let mut transport = Transport {
            input: Some(child.stdin.take().unwrap()),
            output: BufReader::new(child.stdout.take().unwrap()),
            bytes: 0,
            lines: 0,
            session: Some("sid-1".into()),
            response: String::new(),
        };
        let mut c = Conversation {
            id: "hb-work".into(),
            workspace: temp.path().to_path_buf(),
            turns: vec![],
            pending: Some(Pending {
                request: "hello".into(),
                provider: Provider::Antigravity,
                account: "agy-hb".into(),
                started_at_ms: crate::now_ms(),
                activity: vec![],
                handoff: None,
            }),
            allowed_providers: vec![Provider::Antigravity],
        };
        save(&store, &c).unwrap();

        let done = transport
            .call(
                &store,
                &mut c,
                "untracked-lease",
                3,
                "session/prompt",
                json!({"sessionId":"sid-1","prompt":[{"type":"text","text":"hello"}]}),
            )
            .await
            .expect("transient renew_or_restore error must not abort live ACP turn");
        assert_eq!(done["stopReason"], "end_turn");
        assert_eq!(transport.response, "survived heartbeat error");
        let _ = child.wait().await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn activity_capacity_overflow_rolls_back_pending_mutation() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(temp.path().join("state")).unwrap();
        store.add(Provider::Antigravity, "agy-cap", None).unwrap();

        // Case 1: 256 existing items + 1 tool_call -> fails and pops back to 256 items.
        let mut child = tokio::process::Command::new("/usr/bin/python3")
            .arg("-c")
            .arg(
                r#"import sys, json
_ = sys.stdin.readline()
print(json.dumps({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"sid-cap","update":{"sessionUpdate":"tool_call","toolCallId":"overflow-257","title":"must-be-popped"}}}), flush=True)
"#,
            )
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap();

        let mut transport = Transport {
            input: Some(child.stdin.take().unwrap()),
            output: BufReader::new(child.stdout.take().unwrap()),
            bytes: 0,
            lines: 0,
            session: Some("sid-cap".into()),
            response: String::new(),
        };
        let mut c = Conversation {
            id: "cap-items".into(),
            workspace: temp.path().to_path_buf(),
            turns: vec![],
            pending: Some(Pending {
                request: "check".into(),
                provider: Provider::Antigravity,
                account: "agy-cap".into(),
                started_at_ms: crate::now_ms(),
                activity: (0..MAX_ACTIVITY_ITEMS).map(|i| json!({"idx": i})).collect(),
                handoff: None,
            }),
            allowed_providers: vec![Provider::Antigravity],
        };
        save(&store, &c).unwrap();

        let err = transport
            .call(
                &store,
                &mut c,
                "lease-cap",
                3,
                "session/prompt",
                json!({"sessionId":"sid-cap","prompt":[{"type":"text","text":"check"}]}),
            )
            .await
            .unwrap_err();
        assert!(err.to_string().contains("exceeds checkpoint capacity"));
        let activity = &c.pending.as_ref().unwrap().activity;
        assert_eq!(activity.len(), MAX_ACTIVITY_ITEMS);
        assert!(
            !serde_json::to_string(activity)
                .unwrap()
                .contains("overflow-257")
        );
        let _ = child.kill().await;
        let _ = child.wait().await;

        // Case 2: Byte capacity overflow (MAX_RECORD - RECOVERY_HEADROOM) on chunk append leaves
        // existing antigravity_response intact and within MAX_RECORD - RECOVERY_HEADROOM.
        let mut child2 = tokio::process::Command::new("/usr/bin/python3")
            .arg("-c")
            .arg(
                r#"import sys, json
_ = sys.stdin.readline()
print(json.dumps({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"sid-bytes","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"valid-prefix"}}}}), flush=True)
print(json.dumps({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"sid-bytes","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"X" * 32768}}}}), flush=True)
"#,
            )
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap();

        let mut transport2 = Transport {
            input: Some(child2.stdin.take().unwrap()),
            output: BufReader::new(child2.stdout.take().unwrap()),
            bytes: 0,
            lines: 0,
            session: Some("sid-bytes".into()),
            response: String::new(),
        };
        let padding_len = (MAX_RECORD - RECOVERY_HEADROOM) - 4096;
        let mut c2 = Conversation {
            id: "cap-bytes".into(),
            workspace: temp.path().to_path_buf(),
            turns: vec![Turn {
                request: "prior".into(),
                response: "P".repeat(padding_len),
                provider: Provider::Antigravity,
                account: "agy-cap".into(),
                activity: vec![],
                handoff: None,
            }],
            pending: Some(Pending {
                request: "check-bytes".into(),
                provider: Provider::Antigravity,
                account: "agy-cap".into(),
                started_at_ms: crate::now_ms(),
                activity: vec![],
                handoff: None,
            }),
            allowed_providers: vec![Provider::Antigravity],
        };
        assert!(serde_json::to_vec(&c2).unwrap().len() < MAX_RECORD - RECOVERY_HEADROOM);
        save(&store, &c2).unwrap();

        let err2 = transport2
            .call(
                &store,
                &mut c2,
                "lease-bytes",
                3,
                "session/prompt",
                json!({"sessionId":"sid-bytes","prompt":[{"type":"text","text":"check"}]}),
            )
            .await
            .unwrap_err();
        assert!(err2.to_string().contains("exceeds checkpoint capacity"));
        assert!(serde_json::to_vec(&c2).unwrap().len() <= MAX_RECORD - RECOVERY_HEADROOM);
        assert_eq!(
            c2.pending.as_ref().unwrap().activity,
            vec![json!({"type":"antigravity_response","text":"valid-prefix"})]
        );
        // Verify the valid prefix WAS flushed on error exit.
        let persisted = load(&store, "cap-bytes").unwrap().unwrap();
        assert_eq!(
            persisted.pending.unwrap().activity,
            vec![json!({"type":"antigravity_response","text":"valid-prefix"})]
        );
        let _ = child2.kill().await;
        let _ = child2.wait().await;
    }
}
