//! The wire format of the two model APIs the chat mode speaks: building a
//! streamed request with the `run_sql` tool and reading its events back.

pub mod llm_client;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const TOOL: &str = "run_sql";
/// Room for the model's thinking as well as its answer.
const MAX_TOKENS: u32 = 32_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    #[default]
    Anthropic,
    /// Any server with the OpenAI chat completions API.
    OpenAi,
}

impl Provider {
    pub fn default_base_url(self) -> &'static str {
        match self {
            Self::Anthropic => "https://api.anthropic.com",
            Self::OpenAi => "https://api.openai.com/v1",
        }
    }

    pub fn default_model(self) -> &'static str {
        match self {
            Self::Anthropic => "claude-opus-5-6",
            // Names differ between servers, so the user types it.
            Self::OpenAi => "",
        }
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Config {
    pub provider: Provider,
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    /// How hard the model thinks; empty leaves it to the model's default.
    pub effort: String,
}

// Debug hides the key: a stray `{:?}` must never print it.
impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config")
            .field("provider", &self.provider)
            .field("base_url", &self.base_url)
            .field(
                "api_key",
                &if self.api_key.is_empty() {
                    ""
                } else {
                    "[REDACTED]"
                },
            )
            .field("model", &self.model)
            .field("effort", &self.effort)
            .finish()
    }
}

/// The Anthropic models the chat offers, the default first.
pub const MODELS: [&str; 6] = [
    "claude-opus-5-6",
    "claude-opus-5-5",
    "claude-sonnet-5-6",
    "claude-sonnet-5-5",
    "claude-haiku-5-5",
    "claude-fable-5-2",
];

/// The effort levels the chat offers, lowest first.
pub const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

/// The name a model is shown by: "claude-haiku-5-5" reads as "Haiku 5.5". A
/// model that is not one of `MODELS` is shown as it was typed.
pub fn display_name(model: &str) -> String {
    let Some(rest) = model
        .strip_prefix("claude-")
        .filter(|_| MODELS.contains(&model))
    else {
        return model.to_string();
    };
    let mut parts = rest.split('-');
    let family = parts.next().unwrap_or_default();
    let mut name = family.chars();
    let family = match name.next() {
        Some(first) => first.to_uppercase().chain(name).collect::<String>(),
        None => String::new(),
    };
    let version = parts.collect::<Vec<_>>().join(".");
    format!("{family} {version}")
}

/// The models whose name or id holds every word of `query`, in their own order:
/// "haiku 5" finds "Haiku 5.5", "sonnet" finds both Sonnets. An empty query
/// finds them all.
pub fn matching_models(models: &[String], query: &str) -> Vec<String> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    models
        .iter()
        .filter(|model| {
            let known = format!("{} {}", display_name(model), model).to_lowercase();
            words.iter().all(|word| known.contains(word))
        })
        .cloned()
        .collect()
}

impl Config {
    pub fn model(&self) -> &str {
        match self.model.trim() {
            "" => self.provider.default_model(),
            model => model,
        }
    }

    /// Whether the model takes an effort level. Haiku does not, so the picker
    /// offers none for it and no effort is sent with it.
    pub fn supports_effort(&self) -> bool {
        self.provider == Provider::Anthropic
    }

    /// The chosen effort, when it is one the API knows and the model takes it.
    pub fn effort(&self) -> Option<&'static str> {
        if !self.supports_effort() {
            return None;
        }
        let effort = self.effort.trim();
        EFFORTS.into_iter().find(|level| *level == effort)
    }

    fn base_url(&self) -> &str {
        match self.base_url.trim().trim_end_matches('/') {
            "" => self.provider.default_base_url(),
            url => url,
        }
    }

    /// A local server needs no key.
    pub fn is_ready(&self) -> bool {
        !self.model().is_empty()
            && (!self.api_key.trim().is_empty() || !self.base_url.trim().is_empty())
    }

    /// Whether a key would cross the network unencrypted. The host is read as
    /// the request reads it: `localhost.example.com` is not this computer.
    pub fn leaks_key(&self) -> bool {
        let Ok(url) = reqwest::Url::parse(self.base_url()) else {
            return false;
        };
        let host = url.host_str().unwrap_or_default();
        let local = host == "localhost"
            || host
                .trim_matches(['[', ']'])
                .parse::<std::net::IpAddr>()
                .is_ok_and(|address| address.is_loopback());
        !self.api_key.trim().is_empty() && url.scheme() == "http" && !local
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolCall {
    pub id: String,
    /// The raw JSON arguments.
    pub arguments: String,
}

impl ToolCall {
    pub fn argument(&self, name: &str) -> String {
        serde_json::from_str::<Value>(&self.arguments)
            .ok()
            .and_then(|value| value[name].as_str().map(str::to_string))
            .unwrap_or_default()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    User(String),
    Assistant {
        text: String,
        calls: Vec<ToolCall>,
        /// The content exactly as Anthropic sent it, thinking included. The
        /// API refuses a history whose thinking blocks were dropped or edited.
        blocks: Vec<Value>,
    },
    /// Answers every call of the assistant message before it.
    ToolResults(Vec<(String, String)>),
}

pub struct Request {
    pub url: String,
    pub headers: Vec<(&'static str, String)>,
    pub body: Value,
}

fn tool_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "sql": {
                "type": "string",
                "description": "The script to run, written as the instructions say."
            },
            "purpose": {
                "type": "string",
                "description": "A few words, in the user's language, on what it does."
            }
        },
        "required": ["sql", "purpose"]
    })
}

const TOOL_DESCRIPTION: &str = "Run a script on the connected database. The user sees the \
    script and the result, and may decline to run it.";

pub fn request(config: &Config, system: &str, messages: &[Message]) -> Request {
    let key = config.api_key.trim().to_string();
    match config.provider {
        Provider::Anthropic => {
            let mut sent: Vec<Value> = messages.iter().map(anthropic_message).collect();
            mark_last(&mut sent);
            let mut body = json!({
                "model": config.model(),
                "max_tokens": MAX_TOKENS,
                "stream": true,
                "tools": [{
                    "name": TOOL,
                    "description": TOOL_DESCRIPTION,
                    "input_schema": tool_schema()
                }],
                "messages": sent
            });
            // The tools, the system prompt and the history so far form one
            // prefix, which the cache keeps for the next question.
            if !system.is_empty() {
                body["system"] = json!([{
                    "type": "text",
                    "text": system,
                    "cache_control": { "type": "ephemeral" }
                }]);
            }
            if let Some(effort) = config.effort() {
                body["output_config"] = json!({ "effort": effort });
            }
            Request {
                url: format!("{}/v1/messages", config.base_url().trim_end_matches("/v1")),
                headers: vec![
                    ("x-api-key", key),
                    ("anthropic-version", "2023-06-01".to_string()),
                ],
                body,
            }
        }
        Provider::OpenAi => {
            let mut all = vec![json!({ "role": "system", "content": system })];
            for message in messages {
                openai_messages(message, &mut all);
            }
            Request {
                url: format!("{}/chat/completions", config.base_url()),
                headers: if key.is_empty() {
                    Vec::new()
                } else {
                    vec![("authorization", format!("Bearer {key}"))]
                },
                body: json!({
                    "model": config.model(),
                    "stream": true,
                    "stream_options": { "include_usage": true },
                    "tools": [{ "type": "function", "function": {
                        "name": TOOL,
                        "description": TOOL_DESCRIPTION,
                        "parameters": tool_schema()
                    }}],
                    "messages": all
                }),
            }
        }
    }
}

/// [`request`] without the tool, for an answer in words only.
pub fn request_text(config: &Config, system: &str, messages: &[Message]) -> Request {
    let mut request = request(config, system, messages);
    if let Some(body) = request.body.as_object_mut() {
        body.remove("tools");
    }
    request
}

/// Marks the last message as the end of the prefix to cache. Thinking blocks
/// take no marker of their own, so a message ending in one is left as it is.
fn mark_last(messages: &mut [Value]) {
    let Some(last) = messages.last_mut() else {
        return;
    };
    let content = &mut last["content"];
    if let Some(text) = content.as_str().map(str::to_string) {
        *content = json!([{ "type": "text", "text": text }]);
    }
    if let Some(block) = content.as_array_mut().and_then(|blocks| blocks.last_mut())
        && !matches!(
            block["type"].as_str(),
            Some("thinking" | "redacted_thinking")
        )
    {
        block["cache_control"] = json!({ "type": "ephemeral" });
    }
}

fn anthropic_message(message: &Message) -> Value {
    match message {
        Message::User(text) => json!({ "role": "user", "content": text }),
        Message::Assistant { blocks, .. } if !blocks.is_empty() => {
            json!({ "role": "assistant", "content": blocks })
        }
        Message::Assistant { text, calls, .. } => {
            let mut content = Vec::new();
            if !text.is_empty() {
                content.push(json!({ "type": "text", "text": text }));
            }
            for call in calls {
                let input: Value =
                    serde_json::from_str(&call.arguments).unwrap_or_else(|_| json!({}));
                content.push(
                    json!({ "type": "tool_use", "id": call.id, "name": TOOL, "input": input }),
                );
            }
            json!({ "role": "assistant", "content": content })
        }
        Message::ToolResults(results) => json!({
            "role": "user",
            "content": results
                .iter()
                .map(|(id, content)| json!({
                    "type": "tool_result", "tool_use_id": id, "content": content
                }))
                .collect::<Vec<_>>()
        }),
    }
}

fn openai_messages(message: &Message, into: &mut Vec<Value>) {
    match message {
        Message::User(text) => into.push(json!({ "role": "user", "content": text })),
        Message::Assistant { text, calls, .. } => {
            let mut value = json!({ "role": "assistant", "content": text });
            if !calls.is_empty() {
                value["tool_calls"] = calls
                    .iter()
                    .map(|call| {
                        json!({ "id": call.id, "type": "function", "function": {
                            "name": TOOL, "arguments": call.arguments
                        }})
                    })
                    .collect();
            }
            into.push(value);
        }
        Message::ToolResults(results) => {
            for (id, content) in results {
                into.push(json!({ "role": "tool", "tool_call_id": id, "content": content }));
            }
        }
    }
}

/// What a reply or a whole chat used, by kind of token, and what it cost.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Usage {
    /// Prompt tokens read at the full price.
    pub input: u64,
    pub output: u64,
    /// Prompt tokens read from the prompt cache, and written to it.
    pub cache_read: u64,
    pub cache_write: u64,
    /// Estimated dollars, for the replies whose model has a known price.
    pub cost: f64,
    /// Whether a reply came from a model with no known price, so `cost` is not the whole bill.
    pub unpriced: bool,
}

impl Usage {
    pub fn add(&mut self, other: Usage) {
        self.input += other.input;
        self.output += other.output;
        self.cache_read += other.cache_read;
        self.cache_write += other.cache_write;
        self.cost += other.cost;
        self.unpriced |= other.unpriced;
    }

    pub fn tokens(&self) -> u64 {
        self.input + self.output + self.cache_read + self.cache_write
    }

    /// The share of the prompt that came from the cache, in percent.
    pub fn cache_percent(&self) -> Option<u64> {
        let prompt = self.input + self.cache_read + self.cache_write;
        (self.cache_read > 0 && prompt > 0).then(|| self.cache_read * 100 / prompt)
    }

    /// Prices these tokens as `model` charges them. A model with no known
    /// price is marked so, and no cost is shown for the chat.
    pub fn priced(mut self, model: &str) -> Self {
        match price(model) {
            Some((input, output)) => {
                let dollars = self.input as f64 * input
                    + self.cache_read as f64 * input * 0.1
                    + self.cache_write as f64 * input * 1.25
                    + self.output as f64 * output;
                self.cost = dollars / 1_000_000.0;
            }
            None => self.unpriced = true,
        }
        self
    }
}

/// A count for a label, such as `12.4k` or `1.25M`.
pub fn compact_count(count: u64) -> String {
    match count {
        0..1_000 => count.to_string(),
        1_000..1_000_000 => format!("{:.1}k", count as f64 / 1_000.0),
        _ => format!("{:.2}M", count as f64 / 1_000_000.0),
    }
}

/// Dollars per million input and output tokens, for the Anthropic models the
/// chat offers. An estimate: the provider's bill is the figure that counts.
fn price(model: &str) -> Option<(f64, f64)> {
    Some(match model {
        "claude-opus-5-6" | "claude-opus-5-5" => (4.0, 20.0),
        "claude-sonnet-5-6" | "claude-sonnet-5-5" => (2.0, 10.0),
        "claude-haiku-5-5" => (0.10, 0.50),
        "claude-fable-5-2" => (8.0, 40.0),
        _ => return None,
    })
}

/// Collects a streamed reply from the `data:` lines of its server-sent events.
#[derive(Default)]
pub struct Reply {
    pub text: String,
    pub usage: Usage,
    /// Calls by their index in the stream.
    calls: Vec<(u64, ToolCall)>,
    pub truncated: bool,
    pub refused: bool,
    /// Anthropic's content blocks by their index.
    blocks: Vec<(u64, Value)>,
    pub done: bool,
}

impl Reply {
    pub fn calls(&self) -> Vec<ToolCall> {
        self.calls.iter().map(|(_, call)| call.clone()).collect()
    }

    /// Empty for other providers.
    pub fn blocks(&self) -> Vec<Value> {
        self.blocks.iter().map(|(_, block)| block.clone()).collect()
    }

    fn append(&mut self, index: u64, field: &str, part: &str) {
        if let Some((_, block)) = self.blocks.iter_mut().find(|(i, _)| *i == index) {
            let mut text = block[field].as_str().unwrap_or("").to_string();
            text.push_str(part);
            block[field] = Value::String(text);
        }
    }

    fn call(&mut self, index: u64) -> &mut ToolCall {
        let position = match self.calls.iter().position(|(i, _)| *i == index) {
            Some(position) => position,
            None => {
                let call = ToolCall {
                    id: format!("call_{index}"),
                    arguments: String::new(),
                };
                self.calls.push((index, call));
                self.calls.len() - 1
            }
        };
        &mut self.calls[position].1
    }

    /// Takes one line of the stream and returns the text it added.
    pub fn line(&mut self, provider: Provider, line: &str) -> Result<Option<String>, String> {
        let Some(data) = line.strip_prefix("data:").map(str::trim) else {
            return Ok(None);
        };
        if data == "[DONE]" {
            self.done = true;
            return Ok(None);
        }
        let Ok(event) = serde_json::from_str::<Value>(data) else {
            return Ok(None);
        };
        if let Some(message) = event["error"]["message"].as_str() {
            return Err(message.to_string());
        }
        let added = match provider {
            Provider::Anthropic => self.anthropic(&event),
            Provider::OpenAi => self.openai(&event),
        };
        if let Some(text) = &added {
            self.text.push_str(text);
        }
        Ok(added)
    }

    fn anthropic(&mut self, event: &Value) -> Option<String> {
        let index = event["index"].as_u64().unwrap_or(0);
        match event["type"].as_str()? {
            "content_block_start" => {
                let block = &event["content_block"];
                if block["type"] == "tool_use" {
                    self.call(index).id = block["id"].as_str().unwrap_or("").to_string();
                }
                self.blocks.push((index, block.clone()));
            }
            "content_block_delta" => {
                let delta = &event["delta"];
                let part = |field: &str| delta[field].as_str().unwrap_or("");
                match delta["type"].as_str()? {
                    "text_delta" => {
                        self.append(index, "text", part("text"));
                        return delta["text"].as_str().map(str::to_string);
                    }
                    "thinking_delta" => self.append(index, "thinking", part("thinking")),
                    "signature_delta" => self.append(index, "signature", part("signature")),
                    "input_json_delta" => {
                        self.call(index).arguments.push_str(part("partial_json"));
                    }
                    _ => {}
                }
            }
            "content_block_stop" => {
                let input = self
                    .calls
                    .iter()
                    .find(|(i, _)| *i == index)
                    .and_then(|(_, call)| serde_json::from_str::<Value>(&call.arguments).ok());
                if let Some((_, block)) = self.blocks.iter_mut().find(|(i, _)| *i == index)
                    && let Some(input) = input
                {
                    block["input"] = input;
                }
            }
            "message_start" => {
                let usage = &event["message"]["usage"];
                self.usage.input = usage["input_tokens"].as_u64().unwrap_or(0);
                self.usage.cache_read = usage["cache_read_input_tokens"].as_u64().unwrap_or(0);
                self.usage.cache_write = usage["cache_creation_input_tokens"].as_u64().unwrap_or(0);
                self.usage.output = usage["output_tokens"].as_u64().unwrap_or(0);
            }
            "message_delta" => {
                self.truncated |= event["delta"]["stop_reason"] == "max_tokens";
                self.refused |= event["delta"]["stop_reason"] == "refusal";
                // The count here is the total so far, not a new part.
                if let Some(output) = event["usage"]["output_tokens"].as_u64() {
                    self.usage.output = output;
                }
            }
            "message_stop" => self.done = true,
            _ => {}
        }
        None
    }

    fn openai(&mut self, event: &Value) -> Option<String> {
        // The last event carries the counts, with no choice in it.
        if event["usage"].is_object() {
            let cached = event["usage"]["prompt_tokens_details"]["cached_tokens"]
                .as_u64()
                .unwrap_or(0);
            let prompt = event["usage"]["prompt_tokens"].as_u64().unwrap_or(0);
            self.usage.input = prompt.saturating_sub(cached);
            self.usage.cache_read = cached;
            self.usage.output = event["usage"]["completion_tokens"]
                .as_u64()
                .unwrap_or(self.usage.output);
        }
        let choice = &event["choices"][0];
        self.truncated |= choice["finish_reason"] == "length";
        // Some servers end the stream without `[DONE]`.
        self.done |= choice["finish_reason"].is_string();
        for part in choice["delta"]["tool_calls"]
            .as_array()
            .into_iter()
            .flatten()
        {
            let call = self.call(part["index"].as_u64().unwrap_or(0));
            if let Some(id) = part["id"].as_str().filter(|id| !id.is_empty()) {
                call.id = id.to_string();
            }
            call.arguments
                .push_str(part["function"]["arguments"].as_str().unwrap_or(""));
        }
        choice["delta"]["content"]
            .as_str()
            .filter(|text| !text.is_empty())
            .map(str::to_string)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(provider: Provider, lines: &[&str]) -> Reply {
        let mut reply = Reply::default();
        for line in lines {
            reply.line(provider, line).unwrap();
        }
        reply
    }

    #[test]
    fn reads_an_anthropic_stream() {
        let reply = read(
            Provider::Anthropic,
            &[
                "event: content_block_delta",
                r#"data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Hi"}}"#,
                r#"data: {"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"t1"}}"#,
                r#"data: {"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"sql\":"}}"#,
                r#"data: {"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"\"select 1\"}"}}"#,
                r#"data: {"type":"message_stop"}"#,
            ],
        );
        assert_eq!((reply.text.as_str(), reply.done), ("Hi", true));
        assert_eq!(reply.calls()[0].id, "t1");
        assert_eq!(reply.calls()[0].argument("sql"), "select 1");
    }

    #[test]
    fn reads_an_openai_stream_and_its_errors() {
        let reply = read(
            Provider::OpenAi,
            &[
                r#"data: {"choices":[{"delta":{"content":"Ok"}}]}"#,
                r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"a","function":{"arguments":"{\"sql\":\"x\"}"}}]}}]}"#,
                r#"data: {"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#,
            ],
        );
        assert_eq!((reply.text.as_str(), reply.done), ("Ok", true));
        assert_eq!(reply.calls()[0].argument("sql"), "x");
        let error = Reply::default().line(Provider::OpenAi, r#"data: {"error":{"message":"no"}}"#);
        assert_eq!(error, Err("no".to_string()));
    }

    #[test]
    fn shows_a_preset_by_its_family_and_version() {
        assert_eq!(display_name("claude-haiku-5-5"), "Haiku 5.5");
        assert_eq!(display_name("claude-opus-5-6"), "Opus 5.6");
        assert_eq!(display_name("claude-fable-5-2"), "Fable 5.2");
        // Typed by hand in Settings, it is shown as typed.
        assert_eq!(display_name("my-model"), "my-model");
    }

    #[test]
    fn finds_models_by_name_or_id_with_every_word() {
        let models: Vec<String> = MODELS.iter().map(|m| m.to_string()).collect();
        let names = |found: Vec<String>| found.iter().map(|m| display_name(m)).collect::<Vec<_>>();
        assert_eq!(matching_models(&models, "  ").len(), MODELS.len());
        assert_eq!(names(matching_models(&models, "haiku 5")), ["Haiku 5.5"]);
        assert_eq!(
            names(matching_models(&models, "SONNET")),
            ["Sonnet 5.6", "Sonnet 5.5"]
        );
        assert_eq!(
            matching_models(&models, "claude-opus-5-6"),
            ["claude-opus-5-6"]
        );
        // Every word must match, so no model is both.
        assert!(matching_models(&models, "opus sonnet").is_empty());
        assert!(matching_models(&models, "gpt").is_empty());
    }

    #[test]
    fn sends_the_chosen_effort_only_to_anthropic() {
        let mut config = Config {
            provider: Provider::Anthropic,
            ..Config::default()
        };
        let body = request(&config, "s", &[]).body;
        assert!(body.get("output_config").is_none(), "{body}");

        config.effort = " high ".to_string();
        let body = request(&config, "s", &[]).body;
        assert_eq!(body["output_config"]["effort"], "high");

        config.effort = "turbo".to_string();
        assert_eq!(config.effort(), None);
        let body = request(&config, "s", &[]).body;
        assert!(body.get("output_config").is_none(), "{body}");

        // Haiku 5.5 takes effort too, so the chosen level is sent.
        config.effort = "high".to_string();
        config.model = "claude-haiku-5-5".to_string();
        assert!(config.supports_effort());
        let body = request(&config, "s", &[]).body;
        assert_eq!(body["output_config"]["effort"], "high");

        config.model = "claude-sonnet-5-6".to_string();
        assert!(config.supports_effort());
        let body = request(&config, "s", &[]).body;
        assert_eq!(body["output_config"]["effort"], "high");
    }

    #[test]
    fn thinking_is_sent_back_untouched() {
        let reply = read(
            Provider::Anthropic,
            &[
                r#"data: {"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"","signature":""}}"#,
                r#"data: {"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"sig"}}"#,
                r#"data: {"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"t","name":"run_sql","input":{}}}"#,
                r#"data: {"type":"content_block_delta","index":1,"delta":{"type":"input_json_delta","partial_json":"{\"sql\":\"select 1\"}"}}"#,
                r#"data: {"type":"content_block_stop","index":1}"#,
            ],
        );
        let messages = [Message::Assistant {
            text: String::new(),
            calls: reply.calls(),
            blocks: reply.blocks(),
        }];
        let body = request(&Config::default(), "s", &messages).body;
        let content = &body["messages"][0]["content"];
        assert_eq!(content[0]["signature"], "sig");
        assert_eq!(content[1]["input"]["sql"], "select 1");
    }

    #[test]
    fn builds_each_providers_request() {
        let messages = [
            Message::User("q".into()),
            Message::Assistant {
                text: String::new(),
                calls: vec![ToolCall {
                    id: "a".into(),
                    arguments: "{}".into(),
                }],
                blocks: Vec::new(),
            },
            Message::ToolResults(vec![("a".into(), "done".into())]),
        ];
        let mut config = Config {
            api_key: "k".into(),
            ..Config::default()
        };
        let anthropic = request(&config, "s", &messages);
        assert_eq!(anthropic.url, "https://api.anthropic.com/v1/messages");
        assert_eq!(
            anthropic.body["messages"][2]["content"][0]["tool_use_id"],
            "a"
        );

        config.provider = Provider::OpenAi;
        config.base_url = "http://localhost:11434/v1/".into();
        config.model = "m".into();
        let openai = request(&config, "s", &messages);
        assert_eq!(openai.url, "http://localhost:11434/v1/chat/completions");
        assert_eq!(openai.body["messages"][3]["role"], "tool");
        assert!(!config.leaks_key());
        config.api_key = "k".into();
        for url in [
            "http://10.0.0.5/v1",
            "HTTP://10.0.0.5/v1",
            "http://localhost.example.com/v1",
            "http://127.0.0.1.example.com/v1",
            "http://127.0.0.1@example.com/v1",
        ] {
            config.base_url = url.into();
            assert!(config.leaks_key(), "{url}");
        }
        for url in [
            "http://localhost:11434/v1",
            "http://127.0.0.2/v1",
            "http://[::1]:8080",
            "https://example.com",
        ] {
            config.base_url = url.into();
            assert!(!config.leaks_key(), "{url}");
        }
    }
}

#[cfg(test)]
mod usage_tests {
    use super::*;

    fn read(provider: Provider, lines: &[&str]) -> Reply {
        let mut reply = Reply::default();
        for line in lines {
            reply.line(provider, line).unwrap();
        }
        reply
    }

    #[test]
    fn anthropic_counts_come_from_the_start_and_the_end_of_the_reply() {
        let reply = read(
            Provider::Anthropic,
            &[
                r#"data: {"type":"message_start","message":{"usage":{"input_tokens":12,"cache_read_input_tokens":3000,"cache_creation_input_tokens":0,"output_tokens":1}}}"#,
                r#"data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"ok"}}"#,
                r#"data: {"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":57}}"#,
                r#"data: {"type":"message_stop"}"#,
            ],
        );
        assert_eq!(reply.usage.input, 12);
        assert_eq!(reply.usage.cache_read, 3000);
        assert_eq!(reply.usage.output, 57);
        assert_eq!(reply.usage.cache_percent(), Some(99));
        // 12 at $4, 3000 cached at a tenth of that, 57 out at $20, per million.
        let priced = reply.usage.priced("claude-opus-5-6");
        assert!((priced.cost - 0.002_388).abs() < 1e-9);
        assert!(!priced.unpriced);
    }

    #[test]
    fn openai_counts_come_from_the_last_event_and_unknown_models_are_unpriced() {
        let reply = read(
            Provider::OpenAi,
            &[
                r#"data: {"choices":[{"delta":{"content":"hi"}}]}"#,
                r#"data: {"choices":[{"delta":{},"finish_reason":"stop"}]}"#,
                r#"data: {"choices":[],"usage":{"prompt_tokens":100,"completion_tokens":5,"prompt_tokens_details":{"cached_tokens":40}}}"#,
                "data: [DONE]",
            ],
        );
        assert_eq!(reply.usage.input, 60);
        assert_eq!(reply.usage.cache_read, 40);
        assert_eq!(reply.usage.output, 5);
        let priced = reply.usage.priced("gpt-4o");
        assert!(priced.unpriced);
    }

    #[test]
    fn usage_adds_up_and_stays_unpriced_once_one_reply_was() {
        let mut total = Usage::default();
        total.add(
            Usage {
                input: 10,
                output: 2,
                ..Usage::default()
            }
            .priced("claude-haiku-5-5"),
        );
        total.add(
            Usage {
                input: 5,
                ..Usage::default()
            }
            .priced("unknown"),
        );
        assert_eq!(total.input, 15);
        assert_eq!(total.tokens(), 17);
        assert!(total.unpriced);
        assert_eq!(total.cache_percent(), None);
    }

    #[test]
    fn the_anthropic_request_marks_the_system_and_the_last_message_for_the_cache() {
        let config = Config {
            model: "claude-opus-5-6".into(),
            api_key: "k".into(),
            ..Config::default()
        };
        let messages = [
            Message::User("first".into()),
            Message::Assistant {
                text: String::new(),
                calls: Vec::new(),
                blocks: vec![json!({ "type": "thinking", "thinking": "", "signature": "s" })],
            },
            Message::User("second".into()),
        ];
        let body = request(&config, "SYSTEM", &messages).body;
        assert_eq!(body["system"][0]["text"], "SYSTEM");
        assert_eq!(body["system"][0]["cache_control"]["type"], "ephemeral");
        let last = &body["messages"][2]["content"];
        assert_eq!(last[0]["text"], "second");
        assert_eq!(last[0]["cache_control"]["type"], "ephemeral");
        // A message ending in thinking takes no marker, as the API refuses it.
        let body = request(&config, "", &messages[..2]).body;
        assert!(body.get("system").is_none());
        assert!(
            body["messages"][1]["content"][0]
                .get("cache_control")
                .is_none()
        );
    }

    #[test]
    fn counts_read_as_short_labels() {
        assert_eq!(compact_count(999), "999");
        assert_eq!(compact_count(12_400), "12.4k");
        assert_eq!(compact_count(1_250_000), "1.25M");
    }
}
