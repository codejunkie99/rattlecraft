//! JSON-RPC 2.0 messages, error codes and the MCP protocol versions.

use serde_json::{Value, json};

/// The message is not valid JSON.
pub const PARSE_ERROR: i64 = -32700;
/// The message is JSON, but not a valid request at this point of the session.
pub const INVALID_REQUEST: i64 = -32600;
pub const METHOD_NOT_FOUND: i64 = -32601;
/// Wrong parameters of a method, an unknown tool, or wrong tool arguments.
pub const INVALID_PARAMS: i64 = -32602;
pub const INTERNAL_ERROR: i64 = -32603;
/// MCP code for an unknown resource address.
pub const RESOURCE_NOT_FOUND: i64 = -32002;

/// The protocol versions that the server supports, from old to new.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Version {
    V2024_11_05,
    V2025_03_26,
    V2025_06_18,
}

impl Version {
    pub const ALL: [Version; 3] = [Self::V2024_11_05, Self::V2025_03_26, Self::V2025_06_18];
    pub const LATEST: Version = Self::V2025_06_18;

    pub fn as_str(self) -> &'static str {
        match self {
            Self::V2024_11_05 => "2024-11-05",
            Self::V2025_03_26 => "2025-03-26",
            Self::V2025_06_18 => "2025-06-18",
        }
    }

    /// Selects the version for a session. A supported request gets the same version. Another
    /// version gets the latest version that the server supports, and the client decides if it
    /// can continue. A request without a version comes from an old client.
    pub fn negotiate(requested: Option<&str>) -> Version {
        match requested {
            None => Self::V2024_11_05,
            Some(r) => Self::ALL
                .into_iter()
                .find(|v| v.as_str() == r)
                .unwrap_or(Self::LATEST),
        }
    }

    /// Only 2025-03-26 has JSON-RPC batches. The next version removed them.
    pub fn has_batches(self) -> bool {
        self == Self::V2025_03_26
    }

    /// Tool annotations, and the `message` field of a progress notification.
    pub fn has_annotations(self) -> bool {
        self >= Self::V2025_03_26
    }

    /// `structuredContent`, `outputSchema` and `title` fields.
    pub fn has_structured_content(self) -> bool {
        self >= Self::V2025_06_18
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
    pub data: Option<Value>,
}

impl RpcError {
    pub fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }

    pub fn with_data(mut self, data: Value) -> Self {
        self.data = Some(data);
        self
    }

    pub fn invalid_request(message: impl Into<String>) -> Self {
        Self::new(INVALID_REQUEST, message)
    }

    pub fn invalid_params(message: impl Into<String>) -> Self {
        Self::new(INVALID_PARAMS, message)
    }
}

/// One JSON-RPC message from the client.
#[derive(Clone, Debug, PartialEq)]
pub enum Message {
    Request {
        id: Value,
        method: String,
        params: Value,
    },
    Notification {
        method: String,
        params: Value,
    },
    /// An answer to a request of the server. This server sends no requests.
    Response,
}

/// Reads one message. An error has the id for the answer. The id is null when the message has
/// no usable id.
pub fn parse_message(value: Value) -> Result<Message, (Value, RpcError)> {
    let Value::Object(mut object) = value else {
        return Err((
            Value::Null,
            RpcError::invalid_request("A message must be a JSON object"),
        ));
    };
    let id = object.remove("id");
    let answer_id = id.clone().filter(is_valid_id).unwrap_or(Value::Null);
    let fail = |text: &str| Err((answer_id.clone(), RpcError::invalid_request(text)));
    if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return fail("`jsonrpc` must be \"2.0\"");
    }
    let method = match object.remove("method") {
        Some(Value::String(method)) => method,
        Some(_) => return fail("`method` must be a string"),
        None if object.contains_key("result") || object.contains_key("error") => {
            return Ok(Message::Response);
        }
        None => return fail("The message has no `method`"),
    };
    // A null value is not valid in JSON-RPC, but some clients send it for "no parameters".
    let params = match object.remove("params") {
        None | Some(Value::Null) => json!({}),
        Some(p @ (Value::Object(_) | Value::Array(_))) => p,
        Some(_) => return fail("`params` must be an object"),
    };
    match id {
        None => Ok(Message::Notification { method, params }),
        Some(id) if is_valid_id(&id) => Ok(Message::Request { id, method, params }),
        Some(_) => fail("`id` must be a string or a whole number"),
    }
}

/// MCP permits strings and whole numbers. JSON-RPC also permits null, but MCP does not.
pub fn is_valid_id(id: &Value) -> bool {
    id.is_string() || id.is_i64() || id.is_u64()
}

pub fn success(id: &Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

pub fn failure(id: &Value, error: &RpcError) -> Value {
    let mut body = json!({"code": error.code, "message": error.message});
    if let Some(data) = &error.data {
        body["data"] = data.clone();
    }
    json!({"jsonrpc": "2.0", "id": id, "error": body})
}

pub fn notification(method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "method": method, "params": params})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_supported_version_stays_and_another_version_gets_the_latest() {
        for v in Version::ALL {
            assert_eq!(Version::negotiate(Some(v.as_str())), v);
        }
        assert_eq!(Version::negotiate(Some("2099-01-01")), Version::LATEST);
        assert_eq!(Version::negotiate(Some("")), Version::LATEST);
        assert_eq!(Version::negotiate(None), Version::V2024_11_05);
        let batches = Version::ALL.map(Version::has_batches);
        assert_eq!(batches, [false, true, false]);
        assert_eq!(
            Version::ALL.map(Version::has_annotations),
            [false, true, true]
        );
        assert_eq!(
            Version::ALL.map(Version::has_structured_content),
            [false, false, true]
        );
    }

    #[test]
    fn messages_have_a_type() {
        let request = json!({"jsonrpc": "2.0", "id": "a", "method": "ping"});
        assert_eq!(
            parse_message(request),
            Ok(Message::Request {
                id: json!("a"),
                method: "ping".into(),
                params: json!({})
            })
        );
        let note = json!({"jsonrpc": "2.0", "method": "notifications/x", "params": null});
        assert_eq!(
            parse_message(note),
            Ok(Message::Notification {
                method: "notifications/x".into(),
                params: json!({})
            })
        );
        for answer in [
            json!({"jsonrpc": "2.0", "id": 1, "result": {}}),
            json!({"jsonrpc": "2.0", "id": null, "error": {}}),
        ] {
            assert_eq!(parse_message(answer), Ok(Message::Response));
        }
    }

    #[test]
    fn a_wrong_message_gives_an_error_with_the_id_if_the_id_is_usable() {
        let cases = [
            (json!(5), Value::Null),
            (json!("ping"), Value::Null),
            (json!({}), Value::Null),
            (json!({"id": 3, "method": "ping"}), json!(3)),
            (
                json!({"jsonrpc": "1.0", "id": 3, "method": "ping"}),
                json!(3),
            ),
            (json!({"jsonrpc": "2.0", "id": 3}), json!(3)),
            (json!({"jsonrpc": "2.0", "id": 3, "method": 7}), json!(3)),
            (
                json!({"jsonrpc": "2.0", "id": 3, "method": "ping", "params": 7}),
                json!(3),
            ),
            (
                json!({"jsonrpc": "2.0", "id": null, "method": "ping"}),
                Value::Null,
            ),
            (
                json!({"jsonrpc": "2.0", "id": 1.5, "method": "ping"}),
                Value::Null,
            ),
            (
                json!({"jsonrpc": "2.0", "id": {"a": 1}, "method": "ping"}),
                Value::Null,
            ),
        ];
        for (message, id) in cases {
            let (answer_id, error) = parse_message(message.clone()).unwrap_err();
            assert_eq!((answer_id, error.code), (id, INVALID_REQUEST), "{message}");
        }
    }

    #[test]
    fn answers_have_a_result_or_an_error() {
        assert_eq!(
            success(&json!(1), json!({})),
            json!({"jsonrpc": "2.0", "id": 1, "result": {}})
        );
        let error = RpcError::invalid_params("bad").with_data(json!({"key": "x"}));
        assert_eq!(
            failure(&Value::Null, &error),
            json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32602, "message": "bad", "data": {"key": "x"}}})
        );
    }
}
