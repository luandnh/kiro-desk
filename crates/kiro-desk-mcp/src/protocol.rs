use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::choice::{
    MAX_OPTIONS, MAX_QUESTIONS, decode_choice_answers, format_choice_answers, format_choice_reply,
    format_choice_skipped, question_texts, validate_choice,
};
use crate::guidelines::{MODULES, get_guidelines};

/// Used only when a client states no version; otherwise theirs is echoed back.
pub const DEFAULT_PROTOCOL_VERSION: &str = "2025-06-18";

pub const SERVER_NAME: &str = "kiro-desk-generative-ui";

/// Matches the client-side ceiling in WidgetBlock; past this nothing renders.
pub const MAX_WIDGET_CHARS: usize = 256 * 1024;

/// Longest lead-in: a sentence or two, not the explanation itself.
pub const MAX_LEAD_IN_CHARS: usize = 600;

/// The result when the client cannot ask, such as kiro run outside Kiro Desk. The model then
/// has to stop and let the pick arrive as the user's next message.
pub const CHOICE_NOT_WAITED: &str = "Options are on screen. End your turn now and write nothing more: the user's pick arrives as their next message.";

const LEAD_IN_DESCRIPTION: &str = "One or two sentences of reply text that introduce this, shown above it in the chat. Markdown. Don't write them again in your reply.";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct JsonRpcErrorObj {
    pub code: i32,
    pub message: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct JsonRpcMessage {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub jsonrpc: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JsonRpcResponse {
    pub jsonrpc: String,
    pub id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<JsonRpcErrorObj>,
}

/// Outcome of handling one incoming JSON-RPC request.
#[derive(Debug, Clone, PartialEq)]
pub enum HandleOutcome {
    /// Notifications and unknown method notifications produce no response.
    NoReply,
    /// Immediate JSON-RPC response ready to write.
    Reply(JsonRpcResponse),
    /// `show_choice` waiting for bidirectional `elicitation/create` round-trip.
    Elicit {
        request_id: Value,
        questions: Vec<String>,
        params: Value,
    },
}

/// Human-readable problem with a `lead_in` argument, or `None` when it is usable.
pub fn lead_in_problem(value: Option<&Value>) -> Option<String> {
    let Some(s) = value.and_then(Value::as_str) else {
        return Some(
            "lead_in is required: one or two sentences that introduce this, shown above it."
                .to_string(),
        );
    };
    if s.trim().is_empty() {
        return Some(
            "lead_in is required: one or two sentences that introduce this, shown above it."
                .to_string(),
        );
    }
    let len = s.encode_utf16().count();
    if len > MAX_LEAD_IN_CHARS {
        return Some(format!(
            "lead_in is {len} characters, over {MAX_LEAD_IN_CHARS}. Keep it to a sentence or two and put the rest in your reply."
        ));
    }
    None
}

/// Exact tool definitions matching `server/src/mcp/protocol.ts`.
pub fn tools_schema() -> Value {
    json!([
        {
            "name": "read_me",
            "title": "Widget design guidelines",
            "description": "Read the widget design guidelines. Call this once, before your first show_widget call, with the modules relevant to what you are about to build. Do not mention this call to the user.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "modules": {
                        "type": "array",
                        "items": { "type": "string", "enum": MODULES },
                        "minItems": 1,
                        "description": "interactive for controls, sketches and simulations, chart for data, diagram for structure and flow, art for illustration."
                    }
                },
                "required": ["modules"]
            }
        },
        {
            "name": "show_widget",
            "title": "Show widget",
            "description": "Render an interactive widget inline in the conversation. Pass an HTML fragment: no doctype, html or body tag. Style first, then content, then a single script last. Use this instead of describing something visual in prose.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "lead_in": { "type": "string", "description": LEAD_IN_DESCRIPTION },
                    "i_have_seen_read_me": {
                        "type": "boolean",
                        "description": "True only if you have already called read_me in this conversation."
                    },
                    "title": {
                        "type": "string",
                        "description": "Short snake_case identifier, e.g. compound_interest."
                    },
                    "widget_code": {
                        "type": "string",
                        "description": "The HTML fragment to render."
                    }
                },
                "required": ["lead_in", "i_have_seen_read_me", "title", "widget_code"]
            }
        },
        {
            "name": "show_choice",
            "title": "Ask the user to choose",
            "description": format!(
                "Ask the user to pick from a few options, which they tap instead of typing. Ask up to {MAX_QUESTIONS} independent questions in one call; they are asked one after another. Write your answer first and call this last: the call waits until the user answers or types a reply, and returns what they chose."
            ),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "lead_in": { "type": "string", "description": LEAD_IN_DESCRIPTION },
                    "questions": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": MAX_QUESTIONS,
                        "items": {
                            "type": "object",
                            "properties": {
                                "question": { "type": "string", "description": "What they are deciding." },
                                "options": {
                                    "type": "array",
                                    "minItems": 2,
                                    "maxItems": MAX_OPTIONS,
                                    "items": {
                                        "type": "object",
                                        "properties": {
                                            "label": { "type": "string", "description": "The option, as a short phrase on one line." },
                                            "prompt": {
                                                "type": "string",
                                                "description": "What the answer says when this is picked. Defaults to the label."
                                            }
                                        },
                                        "required": ["label"]
                                    }
                                }
                            },
                            "required": ["question", "options"]
                        }
                    }
                },
                "required": ["lead_in", "questions"]
            }
        }
    ])
}

pub fn ok_response(id: Value, result: Value) -> JsonRpcResponse {
    JsonRpcResponse {
        jsonrpc: "2.0".to_string(),
        id,
        result: Some(result),
        error: None,
    }
}

pub fn error_response(id: Value, code: i32, message: impl Into<String>) -> JsonRpcResponse {
    JsonRpcResponse {
        jsonrpc: "2.0".to_string(),
        id,
        result: None,
        error: Some(JsonRpcErrorObj {
            code,
            message: message.into(),
        }),
    }
}

pub fn text_result(body: &str, is_error: bool) -> Value {
    json!({
        "content": [{ "type": "text", "text": body }],
        "isError": is_error,
    })
}

fn call_error(id: Value, message: &str) -> JsonRpcResponse {
    // A tool-level error, not a protocol one: the model reads it and can retry.
    ok_response(id, text_result(message, true))
}

/// Checks `/<(!doctype|html|head|body)\b/i` without pulling in a regex crate.
fn has_document_tag(code: &str) -> bool {
    let bytes = code.as_bytes();
    let tags: &[&[u8]] = &[b"!doctype", b"html", b"head", b"body"];
    for i in 0..bytes.len() {
        if bytes[i] != b'<' {
            continue;
        }
        let rest = &bytes[i + 1..];
        for &tag in tags {
            if rest.len() >= tag.len() && rest[..tag.len()].eq_ignore_ascii_case(tag) {
                let next = rest.get(tag.len()).copied();
                let is_word = next.is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_');
                if !is_word {
                    return true;
                }
            }
        }
    }
    false
}

fn handle_read_me(id: Value, args: &Map<String, Value>) -> JsonRpcResponse {
    let known: Vec<&str> = args
        .get("modules")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .filter(|m| MODULES.contains(m))
                .collect()
        })
        .unwrap_or_default();
    if known.is_empty() {
        return call_error(
            id,
            &format!("Name at least one module: {}.", MODULES.join(", ")),
        );
    }
    ok_response(id, text_result(&get_guidelines(&known), false))
}

fn handle_show_widget(id: Value, args: &Map<String, Value>) -> JsonRpcResponse {
    if args.get("i_have_seen_read_me") != Some(&Value::Bool(true)) {
        return call_error(
            id,
            "Call read_me first, then set i_have_seen_read_me to true.",
        );
    }
    if let Some(problem) = lead_in_problem(args.get("lead_in")) {
        return call_error(id, &problem);
    }
    let title = args
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if title.is_empty() {
        return call_error(id, "title is required: a short snake_case identifier.");
    }

    let code = args
        .get("widget_code")
        .and_then(Value::as_str)
        .unwrap_or("");
    if code.trim().is_empty() {
        return call_error(id, "widget_code is required.");
    }
    let code_len = code.encode_utf16().count();
    if code_len > MAX_WIDGET_CHARS {
        let kb = (code_len as f64 / 1024.0).round() as usize;
        return call_error(
            id,
            &format!(
                "widget_code is {kb} KB, over the {} KB limit. Simplify it.",
                MAX_WIDGET_CHARS / 1024
            ),
        );
    }
    if has_document_tag(code) {
        return call_error(
            id,
            "Pass a fragment, not a document: drop the doctype, html and body tags.",
        );
    }

    ok_response(
        id,
        text_result(
            &format!(
                "Widget \"{title}\" is on screen below your lead_in. Don't repeat either in prose."
            ),
            false,
        ),
    )
}

/// Formats an `elicitation/create` response into the `show_choice` tool result text.
pub fn format_elicitation_choice_result(result: Option<&Value>, questions: &[String]) -> String {
    let action = result
        .and_then(|v| v.get("action"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let raw = result
        .and_then(|v| v.get("content"))
        .and_then(|c| c.get("answer"))
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if action == "accept" && !raw.is_empty() {
        if let Some(answers) = decode_choice_answers(raw, questions.len()) {
            return format_choice_answers(questions, &answers);
        }
        return format_choice_reply(raw);
    }
    if action == "decline" {
        return format_choice_skipped();
    }
    "The questions were closed without an answer.".to_string()
}

fn handle_choice(id: Value, args: &Map<String, Value>, can_elicit: bool) -> HandleOutcome {
    let problem = lead_in_problem(args.get("lead_in"))
        .or_else(|| validate_choice(&Value::Object(args.clone())));
    if let Some(msg) = problem {
        return HandleOutcome::Reply(call_error(id, &msg));
    }
    if !can_elicit {
        return HandleOutcome::Reply(ok_response(id, text_result(CHOICE_NOT_WAITED, false)));
    }
    let questions = question_texts(args);
    let params = json!({
        "mode": "form",
        "message": questions.join("\n"),
        "requestedSchema": {
            "type": "object",
            "properties": {
                "answer": {
                    "type": "string",
                    "description": "The answers as JSON, or what the user typed instead."
                }
            },
            "required": ["answer"]
        }
    });
    HandleOutcome::Elicit {
        request_id: id,
        questions,
        params,
    }
}

/// Handles one incoming JSON-RPC request or notification. Answers whether or not `initialize`
/// came first, so stateless clients work too.
pub fn handle_message(req: &JsonRpcMessage, version: &str, can_elicit: bool) -> HandleOutcome {
    let id = req.id.clone().unwrap_or(Value::Null);
    let method = req.method.as_deref().unwrap_or("");
    let empty_map = Map::new();
    let params = req
        .params
        .as_ref()
        .and_then(Value::as_object)
        .unwrap_or(&empty_map);

    if method.starts_with("notifications/") {
        return HandleOutcome::NoReply;
    }

    match method {
        "initialize" => {
            let asked = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or(DEFAULT_PROTOCOL_VERSION);
            HandleOutcome::Reply(ok_response(
                id,
                json!({
                    "protocolVersion": asked,
                    "capabilities": { "tools": { "listChanged": false } },
                    "serverInfo": { "name": SERVER_NAME, "version": version }
                }),
            ))
        }
        "ping" => HandleOutcome::Reply(ok_response(id, json!({}))),
        "tools/list" => HandleOutcome::Reply(ok_response(id, json!({ "tools": tools_schema() }))),
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params
                .get("arguments")
                .and_then(Value::as_object)
                .unwrap_or(&empty_map);
            match name {
                "read_me" => HandleOutcome::Reply(handle_read_me(id, args)),
                "show_widget" => HandleOutcome::Reply(handle_show_widget(id, args)),
                "show_choice" => handle_choice(id, args, can_elicit),
                _ => HandleOutcome::Reply(error_response(
                    id,
                    -32602,
                    format!("Unknown tool: {name}"),
                )),
            }
        }
        _ => {
            if id.is_null() {
                HandleOutcome::NoReply
            } else {
                HandleOutcome::Reply(error_response(
                    id,
                    -32601,
                    format!("Unknown method: {method}"),
                ))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(name: &str, args: Value) -> HandleOutcome {
        handle_message(
            &JsonRpcMessage {
                id: Some(json!(1)),
                method: Some("tools/call".to_string()),
                params: Some(json!({ "name": name, "arguments": args })),
                ..Default::default()
            },
            "1.2.3",
            false,
        )
    }

    fn unwrap_reply(outcome: HandleOutcome) -> JsonRpcResponse {
        match outcome {
            HandleOutcome::Reply(r) => r,
            other => panic!("expected Reply, got {other:?}"),
        }
    }

    #[test]
    fn initialize_echoes_version_or_uses_default() {
        let echoed = unwrap_reply(handle_message(
            &JsonRpcMessage {
                id: Some(json!(1)),
                method: Some("initialize".to_string()),
                params: Some(json!({ "protocolVersion": "2099-01-01" })),
                ..Default::default()
            },
            "1.2.3",
            false,
        ));
        let res = echoed.result.unwrap();
        assert_eq!(res["protocolVersion"], "2099-01-01");
        assert_eq!(res["serverInfo"]["name"], "kiro-desk-generative-ui");
        assert_eq!(res["serverInfo"]["version"], "1.2.3");
        assert_eq!(res["capabilities"]["tools"]["listChanged"], false);

        let fallback = unwrap_reply(handle_message(
            &JsonRpcMessage {
                id: Some(json!(2)),
                method: Some("initialize".to_string()),
                params: Some(json!({})),
                ..Default::default()
            },
            "1.2.3",
            false,
        ));
        assert_eq!(
            fallback.result.unwrap()["protocolVersion"],
            DEFAULT_PROTOCOL_VERSION
        );
    }

    #[test]
    fn notifications_produce_no_reply_and_tools_list_matches_node_schemas() {
        let notif = handle_message(
            &JsonRpcMessage {
                method: Some("notifications/initialized".to_string()),
                ..Default::default()
            },
            "1.2.3",
            false,
        );
        assert_eq!(notif, HandleOutcome::NoReply);

        let list = unwrap_reply(handle_message(
            &JsonRpcMessage {
                id: Some(json!(1)),
                method: Some("tools/list".to_string()),
                ..Default::default()
            },
            "1.2.3",
            false,
        ));
        let tools = list.result.unwrap()["tools"].as_array().unwrap().clone();
        let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(names, vec!["read_me", "show_widget", "show_choice"]);
        assert_eq!(
            tools[1]["inputSchema"]["required"],
            json!(["lead_in", "i_have_seen_read_me", "title", "widget_code"])
        );
        assert_eq!(
            tools[2]["inputSchema"]["required"],
            json!(["lead_in", "questions"])
        );
        assert_eq!(
            tools[2]["inputSchema"]["properties"]["questions"]["maxItems"],
            3
        );
        assert_eq!(
            tools[2]["inputSchema"]["properties"]["questions"]["items"]["properties"]["options"]["maxItems"],
            6
        );
    }

    #[test]
    fn validates_show_widget_and_read_me_and_unknown_tool_or_method() {
        // read_me works without prior initialize
        let rm = unwrap_reply(call("read_me", json!({ "modules": ["chart"] })));
        let rm_res = rm.result.unwrap();
        assert_eq!(rm_res["isError"], false);
        assert!(
            rm_res["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("## Charts")
        );

        // show_widget requires i_have_seen_read_me
        let no_rm = unwrap_reply(call(
            "show_widget",
            json!({ "title": "x", "widget_code": "<p>x</p>" }),
        ));
        assert_eq!(no_rm.result.as_ref().unwrap()["isError"], true);
        assert!(
            no_rm.result.unwrap()["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("read_me")
        );

        // show_widget refuses full document
        let doc = unwrap_reply(call(
            "show_widget",
            json!({
                "lead_in": "Here it is.",
                "i_have_seen_read_me": true,
                "title": "x",
                "widget_code": "<!DOCTYPE html><html><body><p>x</p></body></html>"
            }),
        ));
        assert_eq!(doc.result.as_ref().unwrap()["isError"], true);
        assert!(
            doc.result.unwrap()["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("fragment")
        );

        // show_widget accepts valid fragment
        let ok = unwrap_reply(call(
            "show_widget",
            json!({
                "lead_in": "Here is how the balance grows.",
                "i_have_seen_read_me": true,
                "title": "compound_interest",
                "widget_code": "<style>.a{}</style><p>x</p>"
            }),
        ));
        assert_eq!(ok.result.as_ref().unwrap()["isError"], false);
        assert!(
            ok.result.unwrap()["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("compound_interest")
        );

        // show_widget rejects oversized lead_in
        let long_lead = "x".repeat(601);
        let bad_lead = unwrap_reply(call(
            "show_widget",
            json!({
                "lead_in": long_lead,
                "i_have_seen_read_me": true,
                "title": "x",
                "widget_code": "<p>x</p>"
            }),
        ));
        assert_eq!(bad_lead.result.as_ref().unwrap()["isError"], true);
        assert!(
            bad_lead.result.unwrap()["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("lead_in")
        );

        // show_widget rejects oversized widget_code (> 256 KB)
        let huge = "a".repeat(MAX_WIDGET_CHARS + 1);
        let too_big = unwrap_reply(call(
            "show_widget",
            json!({
                "lead_in": "Big.",
                "i_have_seen_read_me": true,
                "title": "big_widget",
                "widget_code": huge
            }),
        ));
        assert_eq!(too_big.result.as_ref().unwrap()["isError"], true);
        assert!(
            too_big.result.unwrap()["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("256 KB limit")
        );

        // read_me rejects empty/unknown modules
        let bad_mod = unwrap_reply(call("read_me", json!({ "modules": ["nope"] })));
        assert_eq!(bad_mod.result.as_ref().unwrap()["isError"], true);
        assert!(
            bad_mod.result.unwrap()["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("Name at least one module")
        );

        // Unknown tool is protocol error -32602
        let bad_tool = unwrap_reply(call("nope", json!({})));
        assert_eq!(bad_tool.error.unwrap().code, -32602);

        // Unknown method with id is protocol error -32601
        let bad_method = unwrap_reply(handle_message(
            &JsonRpcMessage {
                id: Some(json!(9)),
                method: Some("no/such".to_string()),
                ..Default::default()
            },
            "1.2.3",
            false,
        ));
        assert_eq!(bad_method.error.unwrap().code, -32601);

        // Unknown notification (no id) produces NoReply
        let bad_notif = handle_message(
            &JsonRpcMessage {
                method: Some("no/such".to_string()),
                ..Default::default()
            },
            "1.2.3",
            false,
        );
        assert_eq!(bad_notif, HandleOutcome::NoReply);
    }
}
