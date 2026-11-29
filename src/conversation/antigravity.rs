//! ACP adapter for Antigravity. Complete context is sent once; failed turns remain pending.
use super::*;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{ChildStdin, ChildStdout},
};
struct Transport {
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    bytes: usize,
    lines: usize,
    session: Option<String>,
    response: String,
}
impl Transport {
    async fn send(&mut self, value: Value) -> Result<()> {
        self.input
            .write_all(format!("{value}\n").as_bytes())
            .await?;
        self.input.flush().await?;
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
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
            .await?;
        if method == "session/prompt" {
            if let Some(h) = c.pending.as_mut().and_then(|p| p.handoff.as_mut()) {
                h.status = HandoffStatus::Delivered;
            }
            checkpoint(store, c).await?;
        }
        let mut heartbeat = tokio::time::interval(Duration::from_secs(5));
        heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut line = vec![];
        loop {
            let mut limited = (&mut self.output).take((MAX_LINE + 1 - line.len()) as u64);
            tokio::select! {
                read=limited.read_until(b'\n',&mut line)=>{
                    let n=read?;self.bytes+=line.len();self.lines+=1;
                    ensure!(n>0 && line.len()<=MAX_LINE && self.bytes<=MAX_RECORD && self.lines<=4096,"Antigravity output ended or exceeded its limit.");
                    let event:Value=serde_json::from_slice(&line).context("Antigravity returned invalid ACP JSON.")?;line.clear();
                    if event.get("id").is_some() && event.get("method").is_none() {
                        ensure!(event["id"]==id && event.get("error").is_none(),"Antigravity rejected the ACP request.");
                        return event.get("result").cloned().context("Antigravity response is missing its result.");
                    }
                    if event.get("id").is_some() {
                        // This client never grants an unexpected tool, file or terminal capability.
                        let response=if event["method"]=="session/request_permission" {
                            json!({"jsonrpc":"2.0","id":event["id"],"result":{"outcome":{"outcome":"cancelled"}}})
                        } else {json!({"jsonrpc":"2.0","id":event["id"],"error":{"code":-32601,"message":"Client capability unavailable"}})};
                        self.send(response).await?;
                        continue;
                    }
                    if event["method"]!="session/update" {continue;}
                    ensure!(self.session.is_some() && self.session.as_deref()==event["params"]["sessionId"].as_str(),"Antigravity update has a different session identity.");
                    let update=&event["params"]["update"];
                    let kind=update["sessionUpdate"].as_str().context("Invalid ACP update.")?;
                    ensure!(kind!="error","Antigravity reported a failed turn.");
                    let activity=&mut c.pending.as_mut().context("Pending checkpoint disappeared.")?.activity;
                    if kind=="agent_message_chunk" {
                        let chunk=update["content"]["text"].as_str().context("Antigravity returned a non-text response.")?;
                        ensure!(self.response.len()+chunk.len()<=MAX_CONTEXT,"Antigravity response exceeds portable context capacity.");
                        self.response.push_str(chunk);
                        if let Some(previous)=activity.iter_mut().find(|v|v["type"]=="antigravity_response") {previous["text"]=json!(self.response);} else {activity.push(json!({"type":"antigravity_response","text":self.response}));}
                    } else if matches!(kind,"tool_call"|"tool_call_update") {
                        activity.push(event);
                    } else {continue;}
                    ensure!(activity.len()<=256 && serde_json::to_vec(c)?.len()<=MAX_RECORD-RECOVERY_HEADROOM,"Antigravity activity exceeds checkpoint capacity; review this turn.");
                    checkpoint(store,c).await?;
                }
                _=heartbeat.tick()=>{
                    let(s,l,a)=(store.clone(),lease.to_string(),c.pending.as_ref().context("Pending checkpoint disappeared.")?.account.clone());
                    tokio::task::spawn_blocking(move||s.renew_or_restore(&l,&a,crate::now_ms())).await??;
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
        input: child
            .stdin
            .take()
            .context("Antigravity input unavailable.")?,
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
    let result=async {
        let init=tokio::time::timeout(Duration::from_secs(10),transport.call(store,c,lease,1,"initialize",json!({"protocolVersion":1,"clientInfo":{"name":"trogdor","version":env!("CARGO_PKG_VERSION")},"clientCapabilities":{"fs":{"readTextFile":false,"writeTextFile":false},"terminal":false}}))).await.context("Antigravity handshake timed out.")??;
        ensure!(init["protocolVersion"]==1,"Antigravity ACP version is unsupported.");
        let workspace=c.workspace.clone();
        let session=tokio::time::timeout(Duration::from_secs(10),transport.call(store,c,lease,2,"session/new",json!({"cwd":workspace,"mcpServers":[]}))).await.context("Antigravity session setup timed out.")??;
        let sid=session["sessionId"].as_str().filter(|s|!s.is_empty() && s.len()<=160 && !s.chars().any(char::is_control)).context("Invalid Antigravity session identity.")?.to_string();
        transport.session=Some(sid.clone());
        let done=transport.call(store,c,lease,3,"session/prompt",json!({"sessionId":sid,"prompt":[{"type":"text","text":prompt}]})).await?;
        ensure!(done["stopReason"]=="end_turn" && !transport.response.trim().is_empty(),"Antigravity did not report a complete turn.");
        Ok(transport.response.clone())
    }.await;
    drop(transport);
    let _ = child.kill().await;
    let _ = child.wait().await;
    result
}
