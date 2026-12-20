use std::collections::HashMap;
use std::io::{self, BufRead, Write};

use serde_json::{Value, json};

use crate::protocol::{
    CHOICE_NOT_WAITED, HandleOutcome, JsonRpcMessage, error_response,
    format_elicitation_choice_result, handle_message, ok_response, text_result,
};

/// Package version reported in MCP `serverInfo.version`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

struct PendingChoice {
    request_id: Value,
    questions: Vec<String>,
}

/// The stdio connection's state: whether the client offered form elicitation in `initialize`,
/// and the elicitation requests sent to it that have not been answered yet.
pub struct McpConnection {
    version: String,
    can_elicit: bool,
    next_id: u64,
    waiting: HashMap<String, PendingChoice>,
}

impl Default for McpConnection {
    fn default() -> Self {
        Self::new(VERSION)
    }
}

impl McpConnection {
    pub fn new(version: impl Into<String>) -> Self {
        Self {
            version: version.into(),
            can_elicit: false,
            next_id: 1,
            waiting: HashMap::new(),
        }
    }

    pub fn can_elicit(&self) -> bool {
        self.can_elicit
    }

    /// Handles one parsed JSON-RPC message: a request or notification from the client,
    /// or the client's answer to a pending `elicitation/create` request.
    /// Returns zero or more JSON-RPC messages to send back to the client.
    pub fn receive(&mut self, msg: JsonRpcMessage) -> Vec<Value> {
        if msg.method.is_none() {
            let Some(key) = msg.id.as_ref().map(id_to_key) else {
                return Vec::new();
            };
            let Some(pending) = self.waiting.remove(&key) else {
                return Vec::new();
            };
            let body = if msg.error.is_some() {
                CHOICE_NOT_WAITED.to_string()
            } else {
                format_elicitation_choice_result(msg.result.as_ref(), &pending.questions)
            };
            let resp = ok_response(pending.request_id, text_result(&body, false));
            return vec![serde_json::to_value(resp).expect("JsonRpcResponse serialization")];
        }

        if msg.method.as_deref() == Some("initialize") {
            let elicitation = msg
                .params
                .as_ref()
                .and_then(|p| p.get("capabilities"))
                .and_then(|c| c.get("elicitation"));
            // An empty elicitation object means form support, per the MCP spec.
            self.can_elicit = match elicitation {
                Some(Value::Object(map)) => map.contains_key("form") || map.is_empty(),
                _ => false,
            };
        }

        match handle_message(&msg, &self.version, self.can_elicit) {
            HandleOutcome::NoReply => Vec::new(),
            HandleOutcome::Reply(resp) => {
                vec![serde_json::to_value(resp).expect("JsonRpcResponse serialization")]
            }
            HandleOutcome::Elicit {
                request_id,
                questions,
                params,
            } => {
                let elicit_id = format!("kiro-desk-elicit-{}", self.next_id);
                self.next_id += 1;
                self.waiting.insert(
                    elicit_id.clone(),
                    PendingChoice {
                        request_id,
                        questions,
                    },
                );
                vec![json!({
                    "jsonrpc": "2.0",
                    "id": elicit_id,
                    "method": "elicitation/create",
                    "params": params
                })]
            }
        }
    }
}

fn id_to_key(id: &Value) -> String {
    match id {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn write_line<W: Write>(writer: &mut W, value: &Value) -> io::Result<()> {
    let encoded =
        serde_json::to_string(value).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    writer.write_all(encoded.as_bytes())?;
    writer.write_all(b"\n")?;
    writer.flush()
}

/// Runs the newline-delimited JSON-RPC 2.0 MCP server over arbitrary `BufRead`/`Write` streams.
/// Strictly zero non-protocol output is ever written to `writer`.
pub fn run_stream<R: BufRead, W: Write>(reader: R, writer: W) -> io::Result<()> {
    run_stream_with_version(reader, writer, VERSION)
}

/// Same as [`run_stream`] with an explicit version string (useful for deterministic tests).
pub fn run_stream_with_version<R: BufRead, W: Write>(
    mut reader: R,
    mut writer: W,
    version: &str,
) -> io::Result<()> {
    let mut conn = McpConnection::new(version);
    let mut line = String::new();

    loop {
        line.clear();
        let n = reader.read_line(&mut line)?;
        if n == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let msg: JsonRpcMessage = match serde_json::from_str(trimmed) {
            Ok(m) => m,
            Err(_) => {
                let err = error_response(Value::Null, -32700, "Parse error");
                write_line(
                    &mut writer,
                    &serde_json::to_value(err).expect("JsonRpcResponse serialization"),
                )?;
                continue;
            }
        };

        for out in conn.receive(msg) {
            write_line(&mut writer, &out)?;
        }
    }

    Ok(())
}

/// Runs the MCP server on stdin/stdout. Only protocol JSON lines go to stdout.
pub fn run_stdio() -> io::Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    run_stream(stdin.lock(), stdout.lock())
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;
    use crate::choice::encode_choice_answers;

    fn choice_args() -> Value {
        json!({
            "lead_in": "Two layouts fit this page.",
            "questions": [
                {
                    "question": "Which layout?",
                    "options": [
                        { "label": "One column", "prompt": "Use one column" },
                        { "label": "Two columns" }
                    ]
                },
                {
                    "question": "How wide?",
                    "options": [{ "label": "Narrow" }, { "label": "Wide" }]
                }
            ]
        })
    }

    fn init_and_choice(capabilities: Value) -> (McpConnection, Vec<Value>) {
        let mut conn = McpConnection::new("1.2.3");
        let _ = conn.receive(JsonRpcMessage {
            id: Some(json!(0)),
            method: Some("initialize".to_string()),
            params: Some(json!({ "protocolVersion": "2025-11-25", "capabilities": capabilities })),
            ..Default::default()
        });
        let out = conn.receive(JsonRpcMessage {
            id: Some(json!(7)),
            method: Some("tools/call".to_string()),
            params: Some(json!({ "name": "show_choice", "arguments": choice_args() })),
            ..Default::default()
        });
        (conn, out)
    }

    fn result_text(msg: &Value) -> &str {
        msg["result"]["content"][0]["text"].as_str().unwrap()
    }

    #[test]
    fn show_choice_round_trips_elicitation_accept_answers() {
        let (mut conn, sent) = init_and_choice(json!({ "elicitation": { "form": {} } }));
        assert_eq!(sent.len(), 1);
        let ask = &sent[0];
        assert_eq!(ask["method"], "elicitation/create");
        assert_eq!(ask["params"]["mode"], "form");
        assert_eq!(ask["params"]["message"], "Which layout?\nHow wide?");
        let ask_id = ask["id"].clone();

        let answer = encode_choice_answers(&[Some("Use one column".to_string()), None]);
        let replies = conn.receive(JsonRpcMessage {
            id: Some(ask_id),
            result: Some(json!({ "action": "accept", "content": { "answer": answer } })),
            ..Default::default()
        });
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0]["id"], json!(7));
        assert_eq!(
            result_text(&replies[0]),
            "The user answered:\n- Which layout? → Use one column\n- How wide? → (skipped)"
        );
    }

    #[test]
    fn show_choice_accept_typed_reply_decline_cancel_and_error() {
        // Typed reply with empty elicitation object `{}` (implies form support)
        let (mut conn, sent) = init_and_choice(json!({ "elicitation": {} }));
        let replies = conn.receive(JsonRpcMessage {
            id: Some(sent[0]["id"].clone()),
            result: Some(json!({ "action": "accept", "content": { "answer": "A grid instead" } })),
            ..Default::default()
        });
        assert_eq!(
            result_text(&replies[0]),
            "The user replied instead of picking: A grid instead"
        );

        // Decline -> skipped
        let (mut conn, sent) = init_and_choice(json!({ "elicitation": {} }));
        let replies = conn.receive(JsonRpcMessage {
            id: Some(sent[0]["id"].clone()),
            result: Some(json!({ "action": "decline" })),
            ..Default::default()
        });
        assert!(result_text(&replies[0]).starts_with("The user skipped the questions"));

        // Cancel -> closed without answer
        let (mut conn, sent) = init_and_choice(json!({ "elicitation": {} }));
        let replies = conn.receive(JsonRpcMessage {
            id: Some(sent[0]["id"].clone()),
            result: Some(json!({ "action": "cancel" })),
            ..Default::default()
        });
        assert_eq!(
            result_text(&replies[0]),
            "The questions were closed without an answer."
        );

        // Client error -> CHOICE_NOT_WAITED
        let (mut conn, sent) = init_and_choice(json!({ "elicitation": { "form": {} } }));
        let replies = conn.receive(JsonRpcMessage {
            id: Some(sent[0]["id"].clone()),
            error: Some(json!({ "code": -32601, "message": "Method not found" })),
            ..Default::default()
        });
        assert_eq!(result_text(&replies[0]), CHOICE_NOT_WAITED);

        // Missing elicitation capability -> immediate CHOICE_NOT_WAITED
        let (_, sent) = init_and_choice(json!({}));
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0]["id"], json!(7));
        assert_eq!(result_text(&sent[0]), CHOICE_NOT_WAITED);
    }

    #[test]
    fn run_stream_handles_parse_error_and_full_session_cleanly() {
        let input = [
            "not valid json",
            "",
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{"elicitation":{"form":{}}}}}"#,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#,
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"show_widget","arguments":{"lead_in":"Chart below.","i_have_seen_read_me":true,"title":"demo","widget_code":"<div>hi</div>"}}}"#,
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"show_choice","arguments":{"lead_in":"Pick one.","questions":[{"question":"Color?","options":[{"label":"Red"},{"label":"Blue"}]}]}}}"#,
            r#"{"jsonrpc":"2.0","id":"kiro-desk-elicit-1","result":{"action":"accept","content":{"answer":"{\"answers\":[\"Blue\"]}"}}}"#,
        ]
        .join("\n")
            + "\n";

        let mut output = Vec::new();
        run_stream_with_version(Cursor::new(input.as_bytes()), &mut output, "2.0.0").unwrap();
        let text = String::from_utf8(output).unwrap();
        let lines: Vec<Value> = text
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).expect("every stdout line must be JSON"))
            .collect();

        // 1: parse error, 2: initialize, 3: ping, 4: tools/list, 5: show_widget, 6: elicitation/create, 7: show_choice result
        assert_eq!(lines.len(), 7);
        assert_eq!(lines[0]["error"]["code"], -32700);
        assert_eq!(lines[1]["id"], 1);
        assert_eq!(lines[1]["result"]["serverInfo"]["version"], "2.0.0");
        assert_eq!(lines[2]["id"], 2);
        assert_eq!(lines[2]["result"], json!({}));
        assert_eq!(lines[3]["id"], 3);
        assert_eq!(lines[3]["result"]["tools"].as_array().unwrap().len(), 3);
        assert_eq!(lines[4]["id"], 4);
        assert_eq!(lines[4]["result"]["isError"], false);
        assert_eq!(lines[5]["method"], "elicitation/create");
        assert_eq!(lines[5]["id"], "kiro-desk-elicit-1");
        assert_eq!(lines[6]["id"], 5);
        assert_eq!(
            result_text(&lines[6]),
            "The user answered:\n- Color? → Blue"
        );
    }
}
