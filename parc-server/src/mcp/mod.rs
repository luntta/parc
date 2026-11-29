//! A Model Context Protocol (MCP) server over stdio, so agent harnesses
//! (Claude Code, Codex, editors) can search the vault and record notes,
//! todos, decisions, risks and ideas in it.
//!
//! It is a thin layer over the JSON-RPC methods: writes go through the same
//! `ops::Writer` path (schema validation, hooks, history) as the CLI, the TUI
//! and the desktop app. Tool results are plain text written for a model to
//! read, with full fragment IDs. `read_only` leaves the write tools out.

use std::io::{BufRead, Read, Write};
use std::path::PathBuf;

use serde_json::{json, Map, Value};

use crate::jsonrpc::{Response, RpcError};

/// Protocol revisions this server speaks, newest first. A tools-only server
/// needs nothing that differs between them.
pub const PROTOCOL_VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

const MAX_MESSAGE_BYTES: usize = 8 * 1024 * 1024;
const INSTRUCTIONS: &str = "parc is the user's local archive of notes, todos, decisions, risks, ideas and sources (Markdown files with YAML frontmatter and optional attached documents). \
Search it for earlier decisions, known risks and open todos before starting work on a topic, and respect what you find. \
Use `in:files` in search to look inside attached PDFs, Word documents, presentations and web pages, and `read_attachment` to read specific pages or slides (cite pages as `[[ID]] p. 12`). \
Record durable, user-relevant context: a decision and why it was made, a risk and how to mitigate it, follow-up work. Don't log routine progress. \
Search before creating to avoid duplicates; prefer updating or linking an existing fragment. \
Call list_types for each type's fields and allowed values, and list_tags to reuse existing tags. \
IDs are ULIDs; any unique prefix works as an ID. Never write secrets into fragments.";

pub struct McpServer {
    vault: PathBuf,
    read_only: bool,
    scratch: std::cell::RefCell<Option<parc_core::index::Connection>>,
    /// Meaning vectors (for `recall`) and attachment text kept up to date,
    /// when serving stdio and allowed to write.
    workers: Option<crate::background::VaultWorkers>,
}

impl McpServer {
    pub fn new(vault: PathBuf, read_only: bool) -> Self {
        Self {
            vault,
            read_only,
            scratch: Default::default(),
            workers: None,
        }
    }

    /// Handle one JSON-RPC message and return the reply to send, if any:
    /// notifications, and responses to requests (this server sends none),
    /// get no reply.
    pub fn handle(&self, message: Value) -> Option<Value> {
        // A batch (protocol 2025-03-26 has them): each message answered in
        // turn, notifications not at all.
        if let Value::Array(messages) = message {
            if messages.is_empty() || messages.len() > crate::jsonrpc::MAX_BATCH {
                return Some(reply(
                    Value::Null,
                    Err(RpcError::invalid_request_because(&format!(
                        "a batch holds 1 to {} messages",
                        crate::jsonrpc::MAX_BATCH
                    ))),
                ));
            }
            let replies: Vec<Value> = messages
                .into_iter()
                .filter_map(|m| self.handle_one(m))
                .collect();
            return (!replies.is_empty()).then_some(Value::Array(replies));
        }
        self.handle_one(message)
    }

    fn handle_one(&self, message: Value) -> Option<Value> {
        let Some(obj) = message.as_object() else {
            return Some(reply(Value::Null, Err(RpcError::invalid_request())));
        };
        let id = obj.get("id").cloned();
        let Some(method) = obj.get("method").and_then(Value::as_str) else {
            if obj.contains_key("result") || obj.contains_key("error") {
                return None;
            }
            return Some(reply(
                id.unwrap_or(Value::Null),
                Err(RpcError::invalid_request()),
            ));
        };
        if obj.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
            return Some(reply(
                id.unwrap_or(Value::Null),
                Err(RpcError::invalid_request_because("jsonrpc must be \"2.0\"")),
            ));
        }
        // A notification: nothing to answer.
        let id = id?;
        // MCP request IDs are strings or integers, never null.
        if !(id.is_string() || id.is_i64() || id.is_u64()) {
            return Some(reply(
                Value::Null,
                Err(RpcError::invalid_request_because(
                    "a request id is a string or an integer",
                )),
            ));
        }
        let params = obj.get("params").cloned().unwrap_or_else(|| json!({}));

        // A panic in a tool answers this request only.
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match method {
            "initialize" => Ok(initialize(&params)),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({ "tools": self.tools() })),
            "tools/call" => self.call(&params),
            _ => Err(RpcError::method_not_found(method)),
        }))
        .unwrap_or_else(|_| Err(RpcError::internal_error("tool panicked")));
        if let Some(workers) = &self.workers {
            workers.nudge();
        }
        Some(reply(id, result))
    }

    fn tools(&self) -> Vec<Value> {
        let mut tools = vec![
            search_tool(),
            recall_tool(),
            get_tool(),
            read_attachment_tool(),
            types_tool(),
            tags_tool(),
        ];
        if !self.read_only {
            tools.extend([create_tool(), update_tool(), link_tool()]);
        }
        tools
    }

    fn indexed(&self, f: impl FnOnce(&parc_core::index::Connection) -> ToolResult) -> ToolResult {
        use parc_core::index;
        if !self.read_only {
            let conn = index::open_index(&self.vault).map_err(|e| e.to_string())?;
            return f(&conn);
        }
        let mut scratch = self.scratch.borrow_mut();
        if scratch.is_none() {
            *scratch = Some(index::scratch_index(&self.vault).map_err(|e| e.to_string())?);
        }
        let conn = scratch.as_ref().unwrap();
        index::sync(conn, &self.vault).map_err(|e| e.to_string())?;
        f(conn)
    }

    fn call(&self, params: &Value) -> Result<Value, RpcError> {
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::invalid_params("tools/call needs a tool name"))?;
        let empty = Map::new();
        let args = match params.get("arguments") {
            None | Some(Value::Null) => &empty,
            Some(Value::Object(args)) => args,
            Some(_) => return Err(RpcError::invalid_params("arguments must be an object")),
        };
        let vault = self.vault.as_path();
        // Byte ranges refer to the exact text below, not IDs parsed out of untrusted prose.
        let mut evidence = Vec::new();
        let outcome = match name {
            "search" => self.indexed(|conn| search(conn, args, &mut evidence)),
            "recall" => self.indexed(|conn| recall(vault, conn, args, &mut evidence)),
            "get_fragment" => self.indexed(|conn| get_fragment(vault, conn, args, &mut evidence)),
            "read_attachment" => self
                .indexed(|conn| read_attachment(vault, conn, args, self.read_only, &mut evidence)),
            "list_types" => list_types(vault, args),
            "list_tags" => self.indexed(|conn| list_tags(conn, args)),
            "create_fragment" if !self.read_only => create_fragment(vault, args),
            "update_fragment" if !self.read_only => update_fragment(vault, args),
            "link_fragments" if !self.read_only => link_fragments(vault, args),
            _ => {
                return Err(RpcError::invalid_params(&format!("unknown tool: {}", name)));
            }
        };
        // A tool that ran and failed is a result the model should see, not a
        // protocol error.
        Ok(match outcome {
            Ok(text) => {
                let mut result = json!({ "content": [{ "type": "text", "text": text }] });
                if !evidence.is_empty() {
                    result["_meta"] = json!({ "parc/evidence": evidence });
                }
                result
            }
            Err(text) => json!({ "content": [{ "type": "text", "text": text }], "isError": true }),
        })
    }
}

fn initialize(params: &Value) -> Value {
    let requested = params.get("protocolVersion").and_then(Value::as_str);
    let version = requested
        .filter(|v| PROTOCOL_VERSIONS.contains(v))
        .unwrap_or(PROTOCOL_VERSIONS[0]);
    json!({
        "protocolVersion": version,
        "capabilities": { "tools": { "listChanged": false } },
        "serverInfo": { "name": "parc", "title": "parc", "version": env!("CARGO_PKG_VERSION") },
        "instructions": INSTRUCTIONS,
    })
}

fn reply(id: Value, result: Result<Value, RpcError>) -> Value {
    let response = match result {
        Ok(value) => Response::success(id, value),
        Err(error) => Response::error(id, error),
    };
    serde_json::to_value(response).expect("a response serializes")
}

mod tools;
use tools::*;

// ── Transport ──────────────────────────────────────────────────────────

/// Serve MCP over stdin/stdout: one JSON-RPC message per line. Logs belong on
/// stderr; stdout carries only protocol messages.
pub fn run_stdio(vault: PathBuf, read_only: bool) -> anyhow::Result<()> {
    let mut server = McpServer::new(vault.clone(), read_only);
    if !read_only {
        server.workers = Some(crate::background::VaultWorkers::spawn(&vault));
    }
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    serve(&server, &mut stdin.lock(), &mut stdout.lock())
}

/// The stdio loop over any reader and writer, for tests.
pub fn serve(
    server: &McpServer,
    input: &mut impl BufRead,
    output: &mut impl Write,
) -> anyhow::Result<()> {
    let mut line = Vec::new();
    loop {
        line.clear();
        let read = input
            .by_ref()
            .take(MAX_MESSAGE_BYTES as u64 + 1)
            .read_until(b'\n', &mut line)?;
        if read == 0 {
            return Ok(());
        }
        let mut send = |reply: &Value| -> std::io::Result<()> {
            serde_json::to_writer(&mut *output, reply)?;
            output.write_all(b"\n")?;
            output.flush()
        };
        if line.len() > MAX_MESSAGE_BYTES && !line.ends_with(b"\n") {
            // Told first, then the rest of the message is skipped.
            send(&reply(
                Value::Null,
                Err(RpcError::invalid_request_because("message too large")),
            ))?;
            skip_line(input)?;
            continue;
        }
        let text = String::from_utf8_lossy(&line);
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        let answer = match serde_json::from_str::<Value>(text) {
            Ok(message) => server.handle(message),
            Err(_) => Some(reply(Value::Null, Err(RpcError::parse_error()))),
        };
        if let Some(answer) = answer {
            send(&answer)?;
        }
    }
}

/// How much of an oversized message is skipped looking for its end before
/// the client is taken to be broken and the connection closed.
const MAX_SKIP_BYTES: usize = 8 * MAX_MESSAGE_BYTES;

/// Discard input up to and including the next newline, at most
/// [`MAX_SKIP_BYTES`] of it: a stream that never ends a line is an error.
fn skip_line(input: &mut impl BufRead) -> std::io::Result<()> {
    let mut skipped = 0;
    loop {
        let buf = input.fill_buf()?;
        if buf.is_empty() {
            return Ok(());
        }
        match buf.iter().position(|b| *b == b'\n') {
            Some(i) => {
                input.consume(i + 1);
                return Ok(());
            }
            None => {
                let len = buf.len();
                input.consume(len);
                skipped += len;
                if skipped > MAX_SKIP_BYTES {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "a message without end",
                    ));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(read_only: bool) -> (tempfile::TempDir, McpServer) {
        // Whether the meaning model is installed here must not change results.
        parc_core::embed::set_enabled(false);
        let tmp = tempfile::TempDir::new().unwrap();
        let vault = tmp.path().join(".parc");
        parc_core::vault::init_vault(&vault).unwrap();
        (tmp, McpServer::new(vault, read_only))
    }

    fn request(server: &McpServer, method: &str, params: Value) -> Value {
        server
            .handle(json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }))
            .expect("a request gets a reply")
    }

    /// Call a tool; returns (text, is_error).
    #[test]
    fn messages_are_checked_as_json_rpc_2() {
        let (_tmp, server) = server(true);
        let code = |reply: Option<Value>| reply.unwrap()["error"]["code"].clone();
        // Not 2.0, a null id (MCP forbids it), an id that is no string or integer.
        assert_eq!(
            code(server.handle(json!({ "jsonrpc": "1.0", "id": 1, "method": "ping" }))),
            -32600
        );
        assert_eq!(
            code(server.handle(json!({ "jsonrpc": "2.0", "id": null, "method": "ping" }))),
            -32600
        );
        assert_eq!(
            code(server.handle(json!({ "jsonrpc": "2.0", "id": 1.5, "method": "ping" }))),
            -32600
        );
        // A notification gets no answer.
        assert!(server
            .handle(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
            .is_none());

        // A batch is answered message by message, notifications left out.
        let replies = server
            .handle(json!([
                { "jsonrpc": "2.0", "id": 1, "method": "ping" },
                { "jsonrpc": "2.0", "method": "notifications/initialized" },
                { "jsonrpc": "2.0", "id": "b", "method": "tools/list" }
            ]))
            .unwrap();
        let ids: Vec<Value> = replies
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].clone())
            .collect();
        assert_eq!(ids, vec![json!(1), json!("b")]);
        assert_eq!(code(server.handle(json!([]))), -32600);
    }

    #[test]
    fn an_endless_message_closes_the_stream() {
        let (_tmp, server) = server(true);
        let endless = vec![b'x'; MAX_SKIP_BYTES + 2 * MAX_MESSAGE_BYTES];
        let mut out = Vec::new();
        assert!(serve(&server, &mut endless.as_slice(), &mut out).is_err());
        // It was told why before the end.
        let reply: Value =
            serde_json::from_slice(out.split(|b| *b == b'\n').next().unwrap()).unwrap();
        assert_eq!(reply["error"]["code"], -32600);
    }

    fn call(server: &McpServer, name: &str, arguments: Value) -> (String, bool) {
        let reply = request(
            server,
            "tools/call",
            json!({ "name": name, "arguments": arguments }),
        );
        let result = &reply["result"];
        assert!(result.is_object(), "{reply}");
        (
            result["content"][0]["text"].as_str().unwrap().to_string(),
            result["isError"].as_bool().unwrap_or(false),
        )
    }

    fn created_id(text: &str) -> String {
        // "Created <type> <ID>: <title> …"
        text.split_whitespace()
            .nth(2)
            .unwrap()
            .trim_end_matches(':')
            .to_string()
    }

    #[test]
    fn initialize_agrees_on_a_protocol_version() {
        let (_tmp, server) = server(false);
        let reply = request(
            &server,
            "initialize",
            json!({ "protocolVersion": "2025-06-18", "capabilities": {} }),
        );
        assert_eq!(reply["result"]["protocolVersion"], "2025-06-18");
        assert_eq!(reply["result"]["serverInfo"]["name"], "parc");
        assert!(reply["result"]["capabilities"]["tools"].is_object());
        assert!(reply["result"]["instructions"]
            .as_str()
            .unwrap()
            .contains("Search"));

        let reply = request(
            &server,
            "initialize",
            json!({ "protocolVersion": "1999-01-01" }),
        );
        assert_eq!(reply["result"]["protocolVersion"], PROTOCOL_VERSIONS[0]);
    }

    #[test]
    fn notifications_and_client_responses_get_no_reply() {
        let (_tmp, server) = server(false);
        assert!(server
            .handle(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))
            .is_none());
        assert!(server
            .handle(json!({ "jsonrpc": "2.0", "id": 7, "result": {} }))
            .is_none());
        assert_eq!(request(&server, "ping", json!({}))["result"], json!({}));
        assert_eq!(
            request(&server, "resources/list", json!({}))["error"]["code"],
            -32601
        );
    }

    #[test]
    fn read_only_leaves_out_the_write_tools() {
        let (_tmp, full) = server(false);
        let (_tmp2, read_only) = server(true);
        let names = |s: &McpServer| -> Vec<String> {
            request(s, "tools/list", json!({}))["result"]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| {
                    assert_eq!(t["inputSchema"]["type"], "object");
                    t["name"].as_str().unwrap().to_string()
                })
                .collect()
        };
        assert_eq!(names(&full).len(), 9);
        assert_eq!(
            names(&read_only),
            vec![
                "search",
                "recall",
                "get_fragment",
                "read_attachment",
                "list_types",
                "list_tags"
            ]
        );

        let reply = request(
            &read_only,
            "tools/call",
            json!({ "name": "create_fragment", "arguments": { "type": "note", "title": "x" } }),
        );
        assert_eq!(reply["error"]["code"], -32602);
    }

    #[test]
    fn create_search_read_update_and_link() {
        let (_tmp, server) = server(false);

        let (text, error) = call(
            &server,
            "create_fragment",
            json!({
                "type": "decision",
                "title": "Use SQLite for the index",
                "body": "Files stay the source of truth. #storage",
                "fields": { "status": "accepted" },
            }),
        );
        assert!(!error, "{text}");
        let decision = created_id(&text);

        let (text, error) = call(
            &server,
            "create_fragment",
            json!({ "type": "risk", "title": "Index drifts from files", "tags": ["storage"] }),
        );
        assert!(!error, "{text}");
        let risk = created_id(&text);

        let (text, _) = call(
            &server,
            "search",
            json!({ "query": "type:decision source of truth" }),
        );
        assert!(text.contains(&decision), "{text}");
        assert!(text.contains("[decision, accepted]"), "{text}");
        assert!(!text.contains(&risk));

        let (text, _) = call(&server, "list_tags", json!({}));
        assert!(text.contains("#storage (2)"), "{text}");

        let (text, error) = call(
            &server,
            "link_fragments",
            json!({ "a": &decision[..12], "b": risk }),
        );
        assert!(!error, "{text}");
        let (text, _) = call(&server, "get_fragment", json!({ "id": risk }));
        assert!(
            text.contains("Linked from:") && text.contains(&decision),
            "{text}"
        );

        let (text, error) = call(
            &server,
            "update_fragment",
            json!({ "id": risk, "append": "Mitigated: open_index syncs first.", "fields": { "status": "resolved" } }),
        );
        assert!(!error, "{text}");
        let (text, _) = call(&server, "get_fragment", json!({ "id": risk }));
        assert!(text.contains("status: resolved"), "{text}");
        assert!(
            text.contains("Mitigated: open_index syncs first."),
            "{text}"
        );
    }

    #[test]
    fn recall_quotes_related_fragments_for_a_draft_or_a_saved_one() {
        let (_tmp, server) = server(false);
        let (text, _) = call(
            &server,
            "create_fragment",
            json!({ "type": "note", "title": "What helped at the ferry desk",
                    "body": "The queue was watching.\nA route card to mark in private worked better." }),
        );
        let ferry = created_id(&text);
        let (text, _) = call(
            &server,
            "create_fragment",
            json!({ "type": "note", "title": "Orientation", "body": "Try private route cards." }),
        );
        let orientation = created_id(&text);

        let (text, is_error) = call(
            &server,
            "recall",
            json!({ "text": "Nobody asks in front of everyone. Private route cards?", "limit": 1 }),
        );
        assert!(!is_error, "{text}");
        assert!(
            text.starts_with("1 related fragment (more were found"),
            "{text}"
        );
        assert!(text.contains("why: words cards, private, route"), "{text}");

        let (text, _) = call(&server, "recall", json!({ "id": &orientation[..12] }));
        assert!(text.contains(&ferry), "{text}");
        assert!(
            text.contains("line 2: \"A route card to mark in private worked better.\""),
            "{text}"
        );
        assert!(
            !text.contains(&format!("\n{orientation}")),
            "never itself: {text}"
        );

        let (text, is_error) = call(&server, "recall", json!({ "text": "kitchen timer broken" }));
        assert!(!is_error);
        assert_eq!(
            text,
            "Nothing in the vault is clearly related.\n\
             (The meaning model isn't installed, so matching was by words, tags and links only.)"
        );
        let (text, is_error) = call(&server, "recall", json!({}));
        assert!(is_error, "{text}");
    }

    #[test]
    fn failures_are_results_the_model_can_act_on() {
        let (_tmp, server) = server(false);
        let (text, error) = call(&server, "get_fragment", json!({ "id": "01ZZZZ" }));
        assert!(error && text.contains("not found"), "{text}");

        let (text, error) = call(
            &server,
            "create_fragment",
            json!({ "type": "note", "title": "x", "content": "oops" }),
        );
        // The name it doesn't know, and the ones it does.
        assert!(
            error && text.contains("unknown field `content`") && text.contains("`body`"),
            "{text}"
        );

        let (text, error) = call(
            &server,
            "create_fragment",
            json!({ "type": "todo", "title": "x", "fields": { "status": "someday" } }),
        );
        assert!(error, "{text}");

        let (text, _) = call(
            &server,
            "create_fragment",
            json!({ "type": "note", "title": "Draft" }),
        );
        let id = created_id(&text);
        let (text, error) = call(
            &server,
            "update_fragment",
            json!({ "id": id, "body": "new", "expected_revision": "0000000000000000" }),
        );
        assert!(error && text.contains("saved since"), "{text}");
        let (text, error) = call(
            &server,
            "update_fragment",
            json!({ "id": id, "body": "a", "append": "b" }),
        );
        assert!(error && text.contains("not both"), "{text}");
    }

    #[test]
    fn an_ambiguous_prefix_lists_its_matches() {
        let (_tmp, server) = server(false);
        let (a, _) = call(
            &server,
            "create_fragment",
            json!({ "type": "note", "title": "First" }),
        );
        let (b, _) = call(
            &server,
            "create_fragment",
            json!({ "type": "note", "title": "Second" }),
        );
        let (a, b) = (created_id(&a), created_id(&b));
        let common = a.chars().zip(b.chars()).take_while(|(x, y)| x == y).count();
        let (text, error) = call(&server, "get_fragment", json!({ "id": &a[..common] }));
        assert!(error, "{text}");
        assert!(text.contains(&a) && text.contains("First"), "{text}");
        assert!(text.contains(&b) && text.contains("Second"), "{text}");
    }

    #[test]
    fn list_types_shows_fields_and_allowed_values() {
        let (_tmp, server) = server(false);
        let (text, _) = call(&server, "list_types", json!({}));
        assert!(text.contains("todo (alias t)"), "{text}");
        assert!(
            text.contains("status: open | in-progress | done | cancelled"),
            "{text}"
        );
        assert!(!text.contains("turned off"), "{text}");

        let types = parc_core::config::TypesConfig {
            default: Some("note".into()),
            disabled: vec!["risk".into()],
        };
        parc_core::config::save_types(&_tmp.path().join(".parc"), &types).unwrap();
        let (text, _) = call(&server, "list_types", json!({}));
        assert!(text.contains("risk (alias r) [turned off"), "{text}");
        let (text, is_error) = call(
            &server,
            "create_fragment",
            json!({ "type": "risk", "title": "Disk fills up" }),
        );
        assert!(is_error && text.contains("turned off"), "{text}");
    }

    #[test]
    fn serve_frames_one_message_per_line() {
        let (_tmp, server) = server(false);
        let input = concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            "\n\n",
            "not json\n",
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
        );
        let mut output = Vec::new();
        serve(&server, &mut std::io::Cursor::new(input), &mut output).unwrap();
        let lines: Vec<Value> = String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0]["id"], 1);
        assert_eq!(lines[1]["error"]["code"], -32700);
        assert_eq!(lines[2]["id"], 2);
    }

    #[test]
    fn read_attachment_continues_where_the_budget_ran_out() {
        let (tmp, server) = server(true);
        let vault = tmp.path().join(".parc");
        let mut writer = crate::methods::write::writer(&vault);
        let cfg = parc_core::config::load_config(&vault).unwrap();
        let schemas = parc_core::schema::load_schemas(&vault).unwrap();
        let mut frag = writer
            .create(parc_core::fragment::new_fragment(
                "note",
                "Long report",
                schemas.resolve("note").unwrap(),
                &cfg,
            ))
            .unwrap();
        let path = parc_core::attachment::attachment_path(&vault, &frag.id, "long.pdf").unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "stand-in").unwrap();
        frag.attachments.push("long.pdf".into());
        writer.update(frag.clone()).unwrap();
        // Eight pages of 10,000 characters: the 16,000-character budget runs
        // out inside page 2, while the five-page cap would end at page 5.
        let text = parc_core::extract::Extracted {
            title: None,
            unit: parc_core::extract::PartUnit::Page,
            format: parc_core::extract::TextFormat::Text,
            parts: (1..=8).map(|n| format!("page{n} ").repeat(1667)).collect(),
        };
        parc_core::extract::write_sidecar(
            &vault,
            &frag.id,
            "long.pdf",
            &parc_core::extract::sha256_file(&path).unwrap(),
            &text,
        )
        .unwrap();

        let (out, is_error) = call(
            &server,
            "read_attachment",
            json!({ "id": &frag.id, "filename": "long.pdf", "from": 1, "to": 8 }),
        );
        assert!(!is_error, "{out}");
        assert!(
            out.contains("--- p. 2 ---") && !out.contains("--- p. 3 ---"),
            "{out}"
        );
        // Pages 2 to 8 are left, starting with the cut-off page 2, not page 6.
        assert!(
            out.contains("7 pages not shown") && out.contains("from: 2 to continue"),
            "{out}"
        );
        // The budget counts characters, headers included.
        let shown = out.split("\n--- p. 1 ---\n").nth(1).unwrap();
        assert!(
            shown.chars().count() <= 16_000 + 200,
            "{}",
            shown.chars().count()
        );
    }

    #[test]
    fn read_attachment_is_read_only_and_search_in_files_names_pages() {
        let (tmp, server) = server(true);
        let vault = tmp.path().join(".parc");
        let mut writer = crate::methods::write::writer(&vault);
        let cfg = parc_core::config::load_config(&vault).unwrap();
        let schemas = parc_core::schema::load_schemas(&vault).unwrap();
        let frag = writer
            .create(parc_core::fragment::new_fragment(
                "source",
                "Winter Plan",
                schemas.resolve("source").unwrap(),
                &cfg,
            ))
            .unwrap();
        let fixture_pdf = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../parc-core/tests/fixtures/attachments/sample.pdf");
        let filename = "sample.pdf";
        let path = parc_core::attachment::attachment_path(&vault, &frag.id, filename).unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::copy(&fixture_pdf, &path).unwrap();
        let mut frag = frag;
        frag.attachments.push(filename.into());
        writer.update(frag.clone()).unwrap();
        let expected = fixture_pdf.with_file_name("sample.pdf.expected.json");
        let text = serde_json::from_slice(&std::fs::read(expected).unwrap()).unwrap();
        parc_core::extract::write_sidecar(
            &vault,
            &frag.id,
            filename,
            &parc_core::extract::sha256_file(&path).unwrap(),
            &text,
        )
        .unwrap();

        let (text, is_error) = call(
            &server,
            "search",
            json!({ "query": "in:files crew rotation" }),
        );
        assert!(!is_error, "{text}");
        assert!(text.contains(&frag.id), "{text}");
        assert!(text.contains("sample.pdf (p. 2)"), "{text}");

        let (text, is_error) = call(
            &server,
            "read_attachment",
            json!({ "id": &frag.id, "filename": "sample.pdf", "from": 2, "to": 2 }),
        );
        assert!(!is_error, "{text}");
        assert!(text.contains("--- p. 2 ---"), "{text}");
        assert!(text.contains("crew rotation"), "{text}");
        assert!(!text.contains("Icebreaker"), "{text}");
    }
}
