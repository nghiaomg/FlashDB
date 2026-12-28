//! Sends a chat request and streams the reply.

use crate::core::llm::{Config, Message, Reply, Request, request, request_text};
use crate::i18n;
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;

/// The longest the server may stay silent.
const SILENCE: Duration = Duration::from_secs(120);

/// Sends each piece of text to `text` as it arrives and returns the whole reply.
pub async fn stream(
    config: &Config,
    system: &str,
    messages: &[Message],
    text: UnboundedSender<String>,
) -> Result<Reply, String> {
    send(config, request(config, system, messages), text).await
}

/// The whole reply to a question the model answers in words, with no tool.
pub async fn stream_text(
    config: &Config,
    system: &str,
    messages: &[Message],
) -> Result<Reply, String> {
    // Nobody shows the pieces as they come.
    let (text, _) = tokio::sync::mpsc::unbounded_channel();
    send(config, request_text(config, system, messages), text).await
}

async fn send(
    config: &Config,
    request: Request,
    text: UnboundedSender<String>,
) -> Result<Reply, String> {
    if config.leaks_key() {
        return Err(i18n::t("chat.plainHttp"));
    }
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(SILENCE)
        // A redirect would carry the key to another address.
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|error| error.to_string())?;
    let mut call = client
        .post(&request.url)
        .header("content-type", "application/json")
        .body(request.body.to_string());
    for (name, value) in request.headers {
        call = call.header(name, value);
    }
    let mut response = call.send().await.map_err(describe)?;
    let status = response.status();
    if !status.is_success() {
        let body = response.text().await.unwrap_or_default();
        let message = serde_json::from_str::<serde_json::Value>(&body)
            .ok()
            .and_then(|value| value["error"]["message"].as_str().map(str::to_string))
            .unwrap_or_else(|| body.chars().take(300).collect());
        return Err(format!("HTTP {}: {message}", status.as_u16()));
    }

    let mut reply = Reply::default();
    // Bytes, so that a character split between two chunks stays whole.
    let mut pending = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(describe)? {
        pending.extend_from_slice(&chunk);
        while let Some(end) = pending.iter().position(|byte| *byte == b'\n') {
            let line: Vec<u8> = pending.drain(..=end).collect();
            let line = String::from_utf8_lossy(&line);
            if let Some(added) = reply.line(config.provider, line.trim_end())? {
                let _ = text.send(added);
            }
        }
    }
    if !reply.done {
        return Err("The reply stopped before it was complete".to_string());
    }
    reply.usage = reply.usage.priced(config.model());
    Ok(reply)
}

fn describe(error: reqwest::Error) -> String {
    use std::error::Error as _;
    let mut message = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        message = format!("{message}: {cause}");
        source = cause.source();
    }
    message
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::llm::Provider;
    use std::io::{Read as _, Write as _};

    /// Answers one request with `response` and returns what was sent to it.
    fn serve(response: &'static str) -> (String, std::thread::JoinHandle<String>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut request = vec![0; 65536];
            let mut read = 0;
            while !String::from_utf8_lossy(&request[..read]).contains("\"tools\"") {
                read += socket.read(&mut request[read..]).unwrap();
            }
            socket.write_all(response.as_bytes()).unwrap();
            String::from_utf8_lossy(&request[..read]).into_owned()
        });
        (url, server)
    }

    #[tokio::test]
    async fn streams_text_from_a_server() {
        let (url, server) = serve(
            "HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n\
             data: {\"choices\":[{\"delta\":{\"content\":\"Xin chào\"}}]}\n\ndata: [DONE]\n\n",
        );
        let config = Config {
            provider: Provider::OpenAi,
            base_url: url,
            api_key: "secret".into(),
            model: "m".into(),
            effort: String::new(),
        };
        let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
        let reply = stream(&config, "s", &[Message::User("q".into())], sender)
            .await
            .unwrap();
        assert_eq!(reply.text, "Xin chào");
        assert_eq!(receiver.try_recv().unwrap(), "Xin chào");
        assert!(
            server
                .join()
                .unwrap()
                .contains("authorization: Bearer secret")
        );
    }

    #[tokio::test]
    async fn reports_the_servers_error() {
        let (url, _server) = serve(
            "HTTP/1.1 401 Unauthorized\r\nconnection: close\r\n\r\n\
             {\"error\":{\"message\":\"bad key!\"}}",
        );
        let config = Config {
            base_url: url,
            api_key: "k".into(),
            ..Config::default()
        };
        let (sender, _receiver) = tokio::sync::mpsc::unbounded_channel();
        let error = stream(&config, "s", &[], sender).await.err().unwrap();
        assert_eq!(error, "HTTP 401: bad key!");
    }
}
