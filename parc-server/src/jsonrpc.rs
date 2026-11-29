use serde::Serialize;
use serde_json::Value;

/// A checked request: `id` is `None` for a notification, which is run but
/// never answered (JSON-RPC 2.0 §4.1), and otherwise a string, number or null.
#[derive(Debug, Clone)]
pub struct Request {
    pub id: Option<Value>,
    pub method: String,
    /// An object or array; `Null` when the request had none.
    pub params: Value,
}

/// One element of a request line: a request, or why it isn't one, with the
/// error to answer (and the id to answer it with, when it could be read).
#[derive(Debug)]
pub enum Incoming {
    Request(Request),
    Invalid { id: Value, error: RpcError },
}

/// The most requests one batch may hold, so a single line can't queue
/// unbounded work and replies.
pub const MAX_BATCH: usize = 128;

#[derive(Debug, Clone, Serialize)]
pub struct Response {
    pub jsonrpc: String,
    pub id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<RpcError>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl Response {
    pub fn success(id: Value, result: Value) -> Self {
        Response {
            jsonrpc: "2.0".to_string(),
            id,
            result: Some(result),
            error: None,
        }
    }

    pub fn error(id: Value, error: RpcError) -> Self {
        Response {
            jsonrpc: "2.0".to_string(),
            id,
            result: None,
            error: Some(error),
        }
    }
}

/// Server-defined code (JSON-RPC reserves -32000..-32099 for these).
pub const CONFLICT: i64 = -32010;

impl RpcError {
    pub fn parse_error() -> Self {
        RpcError {
            code: -32700,
            message: "Parse error".to_string(),
            data: None,
        }
    }

    pub fn invalid_request() -> Self {
        RpcError {
            code: -32600,
            message: "Invalid Request".to_string(),
            data: None,
        }
    }

    /// An invalid request, saying why in `data`.
    pub fn invalid_request_because(why: &str) -> Self {
        RpcError {
            data: Some(Value::String(why.to_string())),
            ..Self::invalid_request()
        }
    }

    pub fn method_not_found(method: &str) -> Self {
        RpcError {
            code: -32601,
            message: format!("Method not found: {}", method),
            data: None,
        }
    }

    /// The request was well formed but asks for something that can't be done
    /// (a fragment that doesn't exist, a value its type refuses). `data` is
    /// the plain reason, which clients can show as it is.
    pub fn invalid_params(msg: &str) -> Self {
        RpcError {
            code: -32602,
            message: format!("Invalid params: {}", msg),
            data: Some(Value::String(msg.to_string())),
        }
    }

    /// A write that named the version it was based on, when the fragment has
    /// been saved since. `data` holds the fragment's current `updated_at` and
    /// `revision`, so a client can tell what it has from what is there.
    pub fn conflict(current_updated_at: &str, current_revision: &str) -> Self {
        RpcError {
            code: CONFLICT,
            message: "Conflict: the fragment changed since it was read".to_string(),
            data: Some(serde_json::json!({
                "updated_at": current_updated_at,
                "revision": current_revision,
            })),
        }
    }

    pub fn internal_error(msg: &str) -> Self {
        RpcError {
            code: -32603,
            message: "Internal error".to_string(),
            data: Some(Value::String(msg.to_string())),
        }
    }
}

/// Parse a JSON-RPC request line: one request, or a batch (`true`) of them.
/// `Err` when the line as a whole is no request (not JSON, an empty batch, a
/// batch over [`MAX_BATCH`]), with the error to answer it with (id null).
/// Within a batch, an invalid element is an [`Incoming::Invalid`] of its own,
/// so the rest still run (JSON-RPC 2.0 §6).
pub fn parse_line(line: &str) -> Result<(Vec<Incoming>, bool), RpcError> {
    let value: Value = serde_json::from_str(line).map_err(|_| RpcError::parse_error())?;
    match value {
        Value::Array(items) if items.is_empty() => {
            Err(RpcError::invalid_request_because("empty batch"))
        }
        Value::Array(items) if items.len() > MAX_BATCH => Err(RpcError::invalid_request_because(
            &format!("a batch holds at most {MAX_BATCH} requests"),
        )),
        Value::Array(items) => Ok((items.into_iter().map(parse_one).collect(), true)),
        value => Ok((vec![parse_one(value)], false)),
    }
}

/// Check one request object as JSON-RPC 2.0 defines it.
fn parse_one(value: Value) -> Incoming {
    let Value::Object(mut obj) = value else {
        return invalid(Value::Null, "a request is an object");
    };
    let id = match obj.remove("id") {
        None => None,
        Some(id @ (Value::String(_) | Value::Number(_) | Value::Null)) => Some(id),
        Some(_) => return invalid(Value::Null, "id must be a string, a number or null"),
    };
    let answer_id = id.clone().unwrap_or(Value::Null);
    if obj.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return invalid(answer_id, "jsonrpc must be \"2.0\"");
    }
    let Some(Value::String(method)) = obj.remove("method") else {
        return invalid(answer_id, "method must be a string");
    };
    let params = match obj.remove("params") {
        None => Value::Null,
        Some(params @ (Value::Object(_) | Value::Array(_))) => params,
        Some(_) => return invalid(answer_id, "params must be an object or an array"),
    };
    Incoming::Request(Request { id, method, params })
}

fn invalid(id: Value, why: &str) -> Incoming {
    Incoming::Invalid {
        id,
        error: RpcError::invalid_request_because(why),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(line: &str) -> Incoming {
        let (mut items, batch) = parse_line(line).unwrap();
        assert!(!batch);
        items.remove(0)
    }

    fn invalid_code(incoming: Incoming) -> i64 {
        match incoming {
            Incoming::Invalid { error, .. } => error.code,
            Incoming::Request(r) => panic!("accepted {r:?}"),
        }
    }

    #[test]
    fn a_request_and_a_notification() {
        let Incoming::Request(r) =
            one(r#"{"jsonrpc":"2.0","id":1,"method":"vault.info","params":{}}"#)
        else {
            panic!()
        };
        assert_eq!(
            (r.method.as_str(), r.id),
            ("vault.info", Some(Value::from(1)))
        );
        // No id: a notification. An explicit null id is a request (answered).
        let Incoming::Request(n) = one(r#"{"jsonrpc":"2.0","method":"vault.info"}"#) else {
            panic!()
        };
        assert_eq!((n.id, n.params), (None, Value::Null));
        let Incoming::Request(r) = one(r#"{"jsonrpc":"2.0","id":null,"method":"x"}"#) else {
            panic!()
        };
        assert_eq!(r.id, Some(Value::Null));
    }

    #[test]
    fn requests_are_checked_one_by_one() {
        assert_eq!(
            invalid_code(one(r#"{"jsonrpc":"1.0","id":1,"method":"x"}"#)),
            -32600
        );
        assert_eq!(
            invalid_code(one(r#"{"jsonrpc":"2.0","id":{"a":1},"method":"x"}"#)),
            -32600
        );
        assert_eq!(
            invalid_code(one(r#"{"jsonrpc":"2.0","id":1,"method":7}"#)),
            -32600
        );
        assert_eq!(
            invalid_code(one(r#"{"jsonrpc":"2.0","id":1,"method":"x","params":"s"}"#)),
            -32600
        );
        assert_eq!(invalid_code(one("3")), -32600);

        // One bad element doesn't spoil the batch.
        let (items, batch) = parse_line(
            r#"[{"jsonrpc":"2.0","id":1,"method":"a"},1,{"jsonrpc":"2.0","id":2,"method":"b"}]"#,
        )
        .unwrap();
        assert!(batch);
        assert!(matches!(items[0], Incoming::Request(_)));
        assert!(matches!(
            items[1],
            Incoming::Invalid {
                id: Value::Null,
                ..
            }
        ));
        assert!(matches!(items[2], Incoming::Request(_)));
    }

    #[test]
    fn lines_that_are_no_request() {
        assert_eq!(parse_line("not json").unwrap_err().code, -32700);
        assert_eq!(parse_line("[]").unwrap_err().code, -32600);
        let big = format!(
            "[{}]",
            vec![r#"{"jsonrpc":"2.0","method":"x"}"#; MAX_BATCH + 1].join(",")
        );
        assert_eq!(parse_line(&big).unwrap_err().code, -32600);
    }

    #[test]
    fn test_response_serialization() {
        let resp = Response::success(Value::Number(1.into()), serde_json::json!({"ok": true}));
        let json = serde_json::to_string(&resp).unwrap();
        assert!(json.contains("\"jsonrpc\":\"2.0\""));
        assert!(json.contains("\"result\""));
        assert!(!json.contains("\"error\""));
    }
}
