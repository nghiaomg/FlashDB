//! The Model Context Protocol over stdio: JSON-RPC, one message a line. Both
//! ways of speaking it are served: the `initialize` handshake of the revisions
//! up to 2025-11-25, and the requests of 2026-07-28, which each carry their
//! revision in `_meta`.

use serde_json::{Map, Value, json};

/// The revision whose requests describe themselves.
pub const MODERN: &str = "2026-07-28";
/// Those that open with `initialize`, the newest first.
pub const HANDSHAKE: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

const VERSION_KEY: &str = "io.modelcontextprotocol/protocolVersion";
const CAPABILITIES_KEY: &str = "io.modelcontextprotocol/clientCapabilities";
const SERVER_KEY: &str = "io.modelcontextprotocol/serverInfo";

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
pub const INTERNAL_ERROR: i64 = -32603;
const UNSUPPORTED_VERSION: i64 = -32022;

/// How a request was spoken, and so how it is answered.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Era {
    Handshake,
    Modern,
}

/// What a line of input asks for.
#[derive(Debug, PartialEq)]
pub enum Incoming {
    /// The answer is at hand.
    Reply(Value),
    /// A tool to run, then answer with [`tool_reply`].
    Call {
        id: Value,
        era: Era,
        name: String,
        arguments: Value,
    },
    /// The client gave up on the request of this id.
    Cancel(Value),
    Ignore,
}

/// What this server says of itself.
pub struct Server<'a> {
    pub instructions: &'a str,
    /// The tools, as `tools/list` gives them.
    pub tools: &'a Value,
}

fn server_info() -> Value {
    json!({ "name": "flashdb", "title": "FlashDB", "version": env!("CARGO_PKG_VERSION") })
}

pub fn error(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

fn result(id: Value, era: Era, mut body: Map<String, Value>) -> Value {
    if era == Era::Modern {
        body.insert("resultType".into(), json!("complete"));
        body.insert("_meta".into(), json!({ SERVER_KEY: server_info() }));
    }
    json!({ "jsonrpc": "2.0", "id": id, "result": body })
}

fn object(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

/// The answer to a tool call: its text, and whether the tool failed.
pub fn tool_reply(id: Value, era: Era, text: String, failed: bool) -> Value {
    let body = json!({ "content": [{ "type": "text", "text": text }], "isError": failed });
    result(id, era, object(body))
}

pub fn read(line: &str, server: &Server) -> Incoming {
    let Ok(message) = serde_json::from_str::<Value>(line) else {
        return Incoming::Reply(error(Value::Null, PARSE_ERROR, "Parse error"));
    };
    let invalid = || Incoming::Reply(error(Value::Null, INVALID_REQUEST, "Invalid request"));
    let Some(message) = message.as_object() else {
        return invalid();
    };
    let Some(method) = message.get("method").and_then(Value::as_str) else {
        // A response: this server asks nothing, so none is awaited.
        return match message.contains_key("result") || message.contains_key("error") {
            true => Incoming::Ignore,
            false => invalid(),
        };
    };
    let params = message.get("params").cloned().unwrap_or(Value::Null);
    let Some(id) = message.get("id").cloned() else {
        return match method {
            "notifications/cancelled" => Incoming::Cancel(params["requestId"].clone()),
            _ => Incoming::Ignore,
        };
    };
    if !(id.is_string() || id.is_number()) {
        return invalid();
    }

    let meta = &params["_meta"];
    let era = match meta.get(VERSION_KEY) {
        None => Era::Handshake,
        Some(version) if version == MODERN => {
            if !meta[CAPABILITIES_KEY].is_object() {
                let message = "The _meta of a request needs the client's capabilities";
                return Incoming::Reply(error(id, INVALID_PARAMS, message));
            }
            Era::Modern
        }
        Some(version) => {
            let mut reply = error(id, UNSUPPORTED_VERSION, "Unsupported protocol version");
            reply["error"]["data"] = json!({ "supported": [MODERN], "requested": version });
            return Incoming::Reply(reply);
        }
    };

    let body = match (method, era) {
        ("initialize", Era::Handshake) => {
            let asked = params["protocolVersion"].as_str().unwrap_or_default();
            let version = HANDSHAKE
                .iter()
                .find(|known| **known == asked)
                .unwrap_or(&HANDSHAKE[0]);
            json!({
                "protocolVersion": version,
                "capabilities": { "tools": {} },
                "serverInfo": server_info(),
                "instructions": server.instructions,
            })
        }
        ("ping", Era::Handshake) => json!({}),
        ("server/discover", Era::Modern) => json!({
            "supportedVersions": [MODERN],
            "capabilities": { "tools": {} },
            "instructions": server.instructions,
            // Nothing to keep: the tools come with the program.
            "ttlMs": 0,
            "cacheScope": "private",
        }),
        ("tools/list", Era::Handshake) => json!({ "tools": server.tools }),
        ("tools/list", Era::Modern) => {
            json!({ "tools": server.tools, "ttlMs": 0, "cacheScope": "private" })
        }
        ("tools/call", _) => {
            let name = params["name"].as_str().unwrap_or_default();
            let known = server.tools.as_array();
            if !known.is_some_and(|tools| tools.iter().any(|tool| tool["name"] == name)) {
                return Incoming::Reply(error(id, INVALID_PARAMS, "Unknown tool"));
            }
            return Incoming::Call {
                id,
                era,
                name: name.to_string(),
                arguments: params["arguments"].clone(),
            };
        }
        _ => return Incoming::Reply(error(id, METHOD_NOT_FOUND, "Method not found")),
    };
    Incoming::Reply(result(id, era, object(body)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(message: Value) -> Value {
        let tools = json!([{ "name": "query" }]);
        let server = Server {
            instructions: "read only",
            tools: &tools,
        };
        match read(&message.to_string(), &server) {
            Incoming::Reply(reply) => reply,
            other => panic!("no reply to {message}: {other:?}"),
        }
    }

    fn modern(method: &str) -> Value {
        json!({
            "jsonrpc": "2.0", "id": 1, "method": method,
            "params": { "_meta": { VERSION_KEY: MODERN, CAPABILITIES_KEY: {} } },
        })
    }

    #[test]
    fn a_handshake_settles_on_a_revision_both_know() {
        for (asked, given) in [
            ("2025-06-18", "2025-06-18"),
            ("2024-11-05", "2024-11-05"),
            ("1999-01-01", "2025-11-25"),
        ] {
            let reply = answer(json!({
                "jsonrpc": "2.0", "id": 0, "method": "initialize",
                "params": { "protocolVersion": asked, "capabilities": {} },
            }));
            assert_eq!(reply["result"]["protocolVersion"], given, "{asked}");
            assert_eq!(reply["result"]["instructions"], "read only");
            assert!(reply["result"].get("resultType").is_none());
        }
        let list = answer(json!({ "jsonrpc": "2.0", "id": "a", "method": "tools/list" }));
        assert_eq!(list["id"], "a");
        assert_eq!(list["result"], json!({ "tools": [{ "name": "query" }] }));
    }

    #[test]
    fn a_request_that_describes_itself_needs_no_handshake() {
        let found = answer(modern("server/discover"));
        assert_eq!(found["result"]["supportedVersions"], json!([MODERN]));
        assert_eq!(found["result"]["resultType"], "complete");
        assert_eq!(found["result"]["_meta"][SERVER_KEY]["name"], "flashdb");
        let list = answer(modern("tools/list"));
        assert_eq!(list["result"]["cacheScope"], "private");
        assert_eq!(list["result"]["resultType"], "complete");

        let mut old = modern("tools/list");
        old["params"]["_meta"][VERSION_KEY] = json!("2030-01-01");
        let refused = answer(old);
        assert_eq!(refused["error"]["code"], UNSUPPORTED_VERSION);
        assert_eq!(refused["error"]["data"]["supported"], json!([MODERN]));
        let mut bare = modern("tools/list");
        bare["params"]["_meta"] = json!({ VERSION_KEY: MODERN });
        assert_eq!(answer(bare)["error"]["code"], INVALID_PARAMS);
    }

    #[test]
    fn calls_and_cancellations_are_told_apart() {
        let tools = json!([{ "name": "query" }]);
        let server = Server {
            instructions: "",
            tools: &tools,
        };
        let line = r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"query"}}"#;
        assert_eq!(
            read(line, &server),
            Incoming::Call {
                id: json!(7),
                era: Era::Handshake,
                name: "query".into(),
                arguments: Value::Null,
            }
        );
        let unknown = r#"{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"drop"}}"#;
        let Incoming::Reply(reply) = read(unknown, &server) else {
            panic!("an unknown tool was taken");
        };
        assert_eq!(reply["error"]["code"], INVALID_PARAMS);
        let line =
            r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":7}}"#;
        assert_eq!(read(line, &server), Incoming::Cancel(json!(7)));
        for quiet in [
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            r#"{"jsonrpc":"2.0","id":1,"result":{}}"#,
        ] {
            assert_eq!(read(quiet, &server), Incoming::Ignore, "{quiet}");
        }
        for (line, code) in [
            ("{", PARSE_ERROR),
            ("[]", INVALID_REQUEST),
            (
                r#"{"jsonrpc":"2.0","id":{},"method":"ping"}"#,
                INVALID_REQUEST,
            ),
        ] {
            let Incoming::Reply(reply) = read(line, &server) else {
                panic!("no reply to {line}");
            };
            assert_eq!(reply["error"]["code"], code, "{line}");
        }
        assert_eq!(
            answer(json!({ "jsonrpc": "2.0", "id": 1, "method": "resources/list" }))["error"]["code"],
            METHOD_NOT_FOUND
        );
    }
}
