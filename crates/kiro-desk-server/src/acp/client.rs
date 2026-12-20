//! JSON-RPC 2.0 client over newline-delimited JSON on `kiro-cli acp` stdio.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use thiserror::Error;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot};
use tracing::warn;

use crate::protocol::{JsonRpcErrorObject, JsonRpcId, JsonRpcNotification, JsonRpcRequest};

/// Default JSON-RPC request timeout (120 seconds, matching `AcpClient.ts`).
pub const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(120);

/// Long enough for a stack or nested cause, short enough not to flood the UI.
const MAX_ERROR_DETAIL: usize = 2000;

#[derive(Debug, Error)]
pub enum AcpError {
    #[error("ACP client is closed")]
    Closed,
    #[error("ACP {method} timed out after {timeout_ms}ms")]
    Timeout { method: String, timeout_ms: u128 },
    #[error("ACP {method} failed: {detail}")]
    Rpc { method: String, detail: String },
    #[error("{0}")]
    ProcessExited(String),
    #[error("failed to decode ACP {method} result: {source}")]
    Decode {
        method: String,
        #[source]
        source: serde_json::Error,
    },
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Protocol(String),
}

/// Flattens a JSON-RPC error into an actionable human-readable string.
/// Matches `describeError` in `server/src/acp/errors.ts`.
pub fn describe_error(error: &JsonRpcErrorObject) -> String {
    let detail = detail_text(error.data.as_ref());
    if detail.is_empty() {
        format!("{} (code {})", error.message, error.code)
    } else {
        format!("{detail} ({}, code {})", error.message, error.code)
    }
}

fn detail_text(data: Option<&Value>) -> String {
    let Some(val) = data else {
        return String::new();
    };
    match val {
        Value::Null => String::new(),
        Value::String(s) => truncate_detail(s.trim()),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Object(map) => {
            for key in ["message", "error", "detail", "details", "reason", "cause"] {
                if let Some(Value::String(s)) = map.get(key) {
                    let trimmed = s.trim();
                    if !trimmed.is_empty() {
                        return truncate_detail(trimmed);
                    }
                }
            }
            serde_json::to_string(val)
                .map(|s| truncate_detail(&s))
                .unwrap_or_default()
        }
        Value::Array(_) => serde_json::to_string(val)
            .map(|s| truncate_detail(&s))
            .unwrap_or_default(),
    }
}

fn truncate_detail(s: &str) -> String {
    let mut chars = s.chars();
    let prefix: String = chars.by_ref().take(MAX_ERROR_DETAIL).collect();
    if chars.next().is_some() {
        format!("{prefix}… (truncated)")
    } else {
        prefix
    }
}

/// Inbound non-response messages emitted by the remote ACP peer.
#[derive(Debug, Clone)]
pub enum AcpInbound {
    Notification(JsonRpcNotification),
    ServerRequest(JsonRpcRequest),
}

struct PendingRequest {
    method: String,
    tx: oneshot::Sender<Result<Value, AcpError>>,
}

/// Async JSON-RPC 2.0 client over stdio pipes.
///
/// Never ends stdin except when [`AcpClient::close_stdin`] or [`AcpClient::fail`] is called:
/// `kiro-cli` exits as soon as stdin hits EOF.
pub struct AcpClient {
    next_id: AtomicI64,
    closed: AtomicBool,
    pending: Arc<Mutex<HashMap<JsonRpcId, PendingRequest>>>,
    write_tx: Mutex<Option<mpsc::UnboundedSender<String>>>,
}

impl AcpClient {
    /// Starts background reader and writer tasks over `readable` (child stdout) and
    /// `writable` (child stdin). Returns the client handle and an unbounded channel of
    /// inbound notifications and server requests.
    pub fn new<R, W>(readable: R, writable: W) -> (Arc<Self>, mpsc::UnboundedReceiver<AcpInbound>)
    where
        R: AsyncRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let (inbound_tx, inbound_rx) = mpsc::unbounded_channel::<AcpInbound>();
        let client = Self::new_with_handler(readable, writable, move |_client, msg| {
            let _ = inbound_tx.send(msg);
        });
        (client, inbound_rx)
    }

    /// Starts background reader and writer tasks invoking `on_inbound` synchronously in
    /// wire order for each notification and server request, guaranteeing that notifications
    /// preceding a JSON-RPC response are fully processed before that response resolves.
    pub fn new_with_handler<R, W, F>(readable: R, writable: W, on_inbound: F) -> Arc<Self>
    where
        R: AsyncRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
        F: Fn(&Arc<Self>, AcpInbound) + Send + Sync + 'static,
    {
        let (write_tx, mut write_rx) = mpsc::unbounded_channel::<String>();
        let pending = Arc::new(Mutex::new(HashMap::<JsonRpcId, PendingRequest>::new()));

        let client = Arc::new(Self {
            next_id: AtomicI64::new(1),
            closed: AtomicBool::new(false),
            pending: Arc::clone(&pending),
            write_tx: Mutex::new(Some(write_tx)),
        });

        // Writer task: serializes JSON-RPC frames line by line and flushes after each line.
        tokio::spawn(async move {
            let mut writer = writable;
            while let Some(line) = write_rx.recv().await {
                if writer.write_all(line.as_bytes()).await.is_err() {
                    break;
                }
                if writer.write_all(b"\n").await.is_err() {
                    break;
                }
                if writer.flush().await.is_err() {
                    break;
                }
            }
            let _ = writer.shutdown().await;
        });

        // Reader task: reads newline-delimited JSON-RPC frames from child stdout in strict order.
        let reader_client = Arc::clone(&client);
        tokio::spawn(async move {
            let mut lines = BufReader::new(readable).lines();
            loop {
                match lines.next_line().await {
                    Ok(Some(line)) => {
                        let trimmed = line.trim();
                        if trimmed.is_empty() {
                            continue;
                        }
                        match serde_json::from_str::<Value>(trimmed) {
                            Ok(val) => {
                                handle_message(val, &pending, &reader_client, &on_inbound);
                            }
                            Err(err) => {
                                let preview: String = trimmed.chars().take(200).collect();
                                warn!(%err, line = %preview, "acp: failed to parse line");
                            }
                        }
                    }
                    Ok(None) => break,
                    Err(err) => {
                        warn!(%err, "acp: stdout read error");
                        break;
                    }
                }
            }
        });

        client
    }

    /// Sends a JSON-RPC request and awaits its response. Pass `timeout = None` to disable
    /// the timeout (used for long-running `session/prompt` turns).
    pub async fn request<R: DeserializeOwned>(
        &self,
        method: &str,
        params: Option<Value>,
        timeout: Option<Duration>,
    ) -> Result<R, AcpError> {
        let raw = self.request_raw(method, params, timeout).await?;
        serde_json::from_value(raw).map_err(|source| AcpError::Decode {
            method: method.to_string(),
            source,
        })
    }

    /// Sends a JSON-RPC request and returns the raw `result` JSON value.
    pub async fn request_raw(
        &self,
        method: &str,
        params: Option<Value>,
        timeout: Option<Duration>,
    ) -> Result<Value, AcpError> {
        if self.closed.load(Ordering::Acquire) {
            return Err(AcpError::Closed);
        }

        let id = JsonRpcId::Number(self.next_id.fetch_add(1, Ordering::Relaxed));
        let (tx, rx) = oneshot::channel();

        {
            let mut map = self.pending.lock().expect("acp pending mutex poisoned");
            if self.closed.load(Ordering::Acquire) {
                return Err(AcpError::Closed);
            }
            map.insert(
                id.clone(),
                PendingRequest {
                    method: method.to_string(),
                    tx,
                },
            );
        }

        let mut frame = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
        });
        if let Some(p) = params {
            frame
                .as_object_mut()
                .expect("json object")
                .insert("params".to_string(), p);
        }

        if !self.write_value(&frame) {
            let mut map = self.pending.lock().expect("acp pending mutex poisoned");
            map.remove(&id);
            return Err(AcpError::Closed);
        }

        match timeout {
            Some(dur) if !dur.is_zero() => match tokio::time::timeout(dur, rx).await {
                Ok(Ok(res)) => res,
                Ok(Err(_)) => Err(AcpError::Closed),
                Err(_) => {
                    let mut map = self.pending.lock().expect("acp pending mutex poisoned");
                    map.remove(&id);
                    Err(AcpError::Timeout {
                        method: method.to_string(),
                        timeout_ms: dur.as_millis(),
                    })
                }
            },
            _ => match rx.await {
                Ok(res) => res,
                Err(_) => Err(AcpError::Closed),
            },
        }
    }

    /// Sends a JSON-RPC notification (no `id`, no response expected).
    pub fn notify(&self, method: &str, params: Option<Value>) {
        if self.closed.load(Ordering::Acquire) {
            return;
        }
        let mut frame = json!({
            "jsonrpc": "2.0",
            "method": method,
        });
        if let Some(p) = params {
            frame
                .as_object_mut()
                .expect("json object")
                .insert("params".to_string(), p);
        }
        let _ = self.write_value(&frame);
    }

    /// Sends a JSON-RPC success response for a server-initiated request.
    pub fn respond(&self, id: JsonRpcId, result: Value) {
        if self.closed.load(Ordering::Acquire) {
            return;
        }
        let frame = json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": result,
        });
        let _ = self.write_value(&frame);
    }

    /// Sends a JSON-RPC error response for a server-initiated request.
    pub fn respond_error(&self, id: JsonRpcId, code: i64, message: &str) {
        if self.closed.load(Ordering::Acquire) {
            return;
        }
        let frame = json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {
                "code": code,
                "message": message,
            }
        });
        let _ = self.write_value(&frame);
    }

    /// Closes the writable stdin stream to signal graceful EOF to `kiro-cli`.
    pub fn close_stdin(&self) {
        let mut guard = self.write_tx.lock().expect("acp write_tx mutex poisoned");
        let _ = guard.take();
    }

    /// Fails all in-flight requests with `reason` verbatim (called when the child exits).
    pub fn fail(&self, reason: &str) {
        self.closed.store(true, Ordering::Release);
        self.close_stdin();
        let drained: Vec<PendingRequest> = {
            let mut map = self.pending.lock().expect("acp pending mutex poisoned");
            map.drain().map(|(_, p)| p).collect()
        };
        for pending in drained {
            let _ = pending
                .tx
                .send(Err(AcpError::ProcessExited(reason.to_string())));
        }
    }

    fn write_value(&self, val: &Value) -> bool {
        let Ok(line) = serde_json::to_string(val) else {
            return false;
        };
        let guard = self.write_tx.lock().expect("acp write_tx mutex poisoned");
        match guard.as_ref() {
            Some(tx) => tx.send(line).is_ok(),
            None => false,
        }
    }
}

fn handle_message<F>(
    msg: Value,
    pending: &Mutex<HashMap<JsonRpcId, PendingRequest>>,
    client: &Arc<AcpClient>,
    on_inbound: &F,
) where
    F: Fn(&Arc<AcpClient>, AcpInbound),
{
    let Some(obj) = msg.as_object() else {
        return;
    };

    let has_id = obj.get("id").is_some_and(|v| !v.is_null());
    let has_result_or_error = obj.contains_key("result") || obj.contains_key("error");
    let has_method = obj.get("method").and_then(Value::as_str).is_some();

    if has_id && has_result_or_error {
        let Ok(id) = serde_json::from_value::<JsonRpcId>(obj["id"].clone()) else {
            return;
        };
        let entry = {
            let mut map = pending.lock().expect("acp pending mutex poisoned");
            map.remove(&id)
        };
        let Some(entry) = entry else {
            warn!(%id, "acp: response for unknown request id");
            return;
        };

        if let Some(err_val) = obj.get("error") {
            let err_obj = serde_json::from_value::<JsonRpcErrorObject>(err_val.clone())
                .unwrap_or_else(|_| JsonRpcErrorObject {
                    code: -32603,
                    message: "Internal error".to_string(),
                    data: Some(err_val.clone()),
                });
            let _ = entry.tx.send(Err(AcpError::Rpc {
                method: entry.method,
                detail: describe_error(&err_obj),
            }));
        } else {
            let result = obj.get("result").cloned().unwrap_or(Value::Null);
            let _ = entry.tx.send(Ok(result));
        }
        return;
    }

    if !has_id && has_method {
        if let Ok(notif) = serde_json::from_value::<JsonRpcNotification>(msg) {
            on_inbound(client, AcpInbound::Notification(notif));
        }
        return;
    }

    if has_id
        && has_method
        && let Ok(req) = serde_json::from_value::<JsonRpcRequest>(msg)
    {
        on_inbound(client, AcpInbound::ServerRequest(req));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn describe_error_formats_data_details_and_truncates() {
        let simple = JsonRpcErrorObject {
            code: -32601,
            message: "Method not found".to_string(),
            data: None,
        };
        assert_eq!(describe_error(&simple), "Method not found (code -32601)");

        let with_str = JsonRpcErrorObject {
            code: -32603,
            message: "Internal error".to_string(),
            data: Some(json!("No session found with id")),
        };
        assert_eq!(
            describe_error(&with_str),
            "No session found with id (Internal error, code -32603)"
        );

        let with_obj = JsonRpcErrorObject {
            code: -32000,
            message: "Failed".to_string(),
            data: Some(json!({ "reason": "lease held" })),
        };
        assert_eq!(
            describe_error(&with_obj),
            "lease held (Failed, code -32000)"
        );

        let huge = JsonRpcErrorObject {
            code: -32000,
            message: "Err".to_string(),
            data: Some(Value::String("a".repeat(2500))),
        };
        let desc = describe_error(&huge);
        assert!(desc.contains("… (truncated)"));
    }

    #[tokio::test]
    async fn client_handles_requests_notifications_server_requests_and_fail() {
        let (c_read, mut s_write) = tokio::io::duplex(4096);
        let (s_read, c_write) = tokio::io::duplex(4096);

        let (client, mut inbound) = AcpClient::new(c_read, c_write);
        let mut server_lines = BufReader::new(s_read).lines();

        // Start request from client
        let req_fut = {
            let client = Arc::clone(&client);
            tokio::spawn(async move {
                client
                    .request::<Value>("ping", Some(json!({"n": 1})), Some(Duration::from_secs(5)))
                    .await
            })
        };

        let line = server_lines.next_line().await.unwrap().unwrap();
        let sent: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(sent["method"], "ping");
        assert_eq!(sent["id"], 1);

        // Server sends notification, server request, then response to id 1
        s_write
            .write_all(
                b"{\"jsonrpc\":\"2.0\",\"method\":\"notify/hello\",\"params\":{\"ok\":true}}\n",
            )
            .await
            .unwrap();
        s_write
            .write_all(
                b"{\"jsonrpc\":\"2.0\",\"id\":\"srv-1\",\"method\":\"unknown/op\",\"params\":{}}\n",
            )
            .await
            .unwrap();
        s_write
            .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"pong\":true}}\n")
            .await
            .unwrap();
        s_write.flush().await.unwrap();

        let res = req_fut.await.unwrap().unwrap();
        assert_eq!(res, json!({"pong": true}));

        match inbound.recv().await.unwrap() {
            AcpInbound::Notification(n) => assert_eq!(n.method, "notify/hello"),
            other => panic!("expected notification, got {other:?}"),
        }
        match inbound.recv().await.unwrap() {
            AcpInbound::ServerRequest(r) => {
                assert_eq!(r.id, JsonRpcId::String("srv-1".to_string()));
                assert_eq!(r.method, "unknown/op");
                client.respond_error(r.id, -32601, "Method not found: unknown/op");
            }
            other => panic!("expected server request, got {other:?}"),
        }

        let err_line = server_lines.next_line().await.unwrap().unwrap();
        let err_resp: Value = serde_json::from_str(&err_line).unwrap();
        assert_eq!(err_resp["id"], "srv-1");
        assert_eq!(err_resp["error"]["code"], -32601);

        // Fail rejects in-flight requests verbatim
        let pending_fut = {
            let client = Arc::clone(&client);
            tokio::spawn(async move { client.request_raw("slow", None, None).await })
        };
        let _ = server_lines.next_line().await.unwrap().unwrap();
        client.fail("kiro-cli exited with code 1");
        let err = pending_fut.await.unwrap().unwrap_err();
        assert_eq!(err.to_string(), "kiro-cli exited with code 1");
    }
}
