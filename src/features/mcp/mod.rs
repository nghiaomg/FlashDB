//! `flashdb mcp`: the program as a Model Context Protocol server over stdio,
//! with no window, so that Claude, Cursor and the like can read the databases
//! the user shares with them.

pub mod protocol;
pub mod tools;
mod view;

use protocol::{Incoming, Server};
use serde_json::Value;
use std::collections::HashMap;
use std::io::{BufRead, Write as _};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::task::{AbortHandle, Id, JoinSet};
use tools::Tools;

/// The longest request line taken from stdin. A longer one is refused.
const LARGEST_LINE: usize = 16 * 1024 * 1024;

/// One line of stdin, or what stood in its place.
#[derive(Debug)]
enum Line {
    Text(Vec<u8>),
    /// Longer than the cap; the rest of it has been read and dropped.
    TooLong,
    End,
}

/// Reads one line, keeping at most `cap` bytes of it. A longer line is read to
/// its end and dropped, so that its rest is not taken for a request.
fn read_capped(input: &mut impl BufRead, cap: usize) -> std::io::Result<Line> {
    let mut line = Vec::new();
    let mut long = false;
    loop {
        let available = input.fill_buf()?;
        if available.is_empty() {
            return Ok(match (long, line.is_empty()) {
                (true, _) => Line::TooLong,
                (false, true) => Line::End,
                (false, false) => Line::Text(line),
            });
        }
        let (take, ends) = match available.iter().position(|byte| *byte == b'\n') {
            Some(at) => (at + 1, true),
            None => (available.len(), false),
        };
        if long || line.len() + take > cap {
            long = true;
            line.clear();
        } else {
            line.extend_from_slice(&available[..take]);
        }
        input.consume(take);
        if ends {
            return Ok(match long {
                true => Line::TooLong,
                false => Line::Text(line),
            });
        }
    }
}

/// Answers on stdout what arrives on stdin, until it closes.
pub fn serve(settings: PathBuf) {
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => return eprintln!("flashdb mcp: {error}"),
    };
    let (sender, lines) = mpsc::channel(64);
    std::thread::spawn(move || {
        let mut input = std::io::stdin().lock();
        loop {
            match read_capped(&mut input, LARGEST_LINE) {
                Ok(Line::Text(bytes)) => {
                    let text = String::from_utf8_lossy(&bytes).trim().to_string();
                    if !text.is_empty() && sender.blocking_send(text).is_err() {
                        break;
                    }
                }
                // -32600 is the JSON-RPC code for an invalid request.
                Ok(Line::TooLong) => {
                    let reply = protocol::error(
                        Value::Null,
                        -32600,
                        "Request too large: the line is longer than 16 MiB",
                    );
                    let mut out = std::io::stdout().lock();
                    let _ = writeln!(out, "{reply}").and_then(|()| out.flush());
                }
                Ok(Line::End) | Err(_) => break,
            }
        }
    });
    let send = |reply: Value| {
        let mut out = std::io::stdout().lock();
        // The app that asked has gone: nothing is left to tell.
        let _ = writeln!(out, "{reply}").and_then(|()| out.flush());
    };
    runtime.block_on(run(Arc::new(Tools::new(settings, true)), lines, send));
    runtime.shutdown_timeout(Duration::from_secs(2));
}

/// Calls the server runs at once.
const MAX_IN_FLIGHT: usize = 16;

/// The loop behind [`serve`]. Calls run side by side, so that one that takes
/// long holds up neither the others nor its own cancellation.
async fn run(
    tools: Arc<Tools>,
    mut lines: mpsc::Receiver<String>,
    send: impl Fn(Value) + Clone + Send + 'static,
) {
    let definitions = tools::definitions();
    let server = Server {
        instructions: tools::INSTRUCTIONS,
        tools: &definitions,
    };
    let mut calls = JoinSet::new();
    let mut running: HashMap<Id, (Value, AbortHandle)> = HashMap::new();
    loop {
        tokio::select! {
            line = lines.recv() => {
                let Some(line) = line else { break };
                match protocol::read(&line, &server) {
                    Incoming::Reply(reply) => send(reply),
                    Incoming::Ignore => {}
                    // A request given up on gets no answer.
                    Incoming::Cancel(id) => running.retain(|_, (running, call)| {
                        let keep = *running != id;
                        if !keep {
                            call.abort();
                        }
                        keep
                    }),
                    Incoming::Call { id, era, name, arguments } => {
                        // A client that floods the pipe gets refused, not an unbounded
                        // number of database calls at once.
                        if calls.len() >= MAX_IN_FLIGHT {
                            send(protocol::tool_reply(
                                id,
                                era,
                                "Too many calls are running; wait for them to finish.".to_string(),
                                true,
                            ));
                            continue;
                        }
                        let (tools, send, asked) = (tools.clone(), send.clone(), id.clone());
                        let call = calls.spawn(async move {
                            let (text, failed) = match tools.call(&name, &arguments).await {
                                Ok(text) => (text, false),
                                Err(text) => (text, true),
                            };
                            send(protocol::tool_reply(asked, era, text, failed));
                        });
                        running.insert(call.id(), (id, call));
                    }
                }
            }
            Some(done) = calls.join_next_with_id(), if !calls.is_empty() => match done {
                Ok((task, ())) => {
                    running.remove(&task);
                }
                Err(error) => {
                    if let Some((id, _)) = running.remove(&error.id())
                        && error.is_panic()
                    {
                        send(protocol::error(id, protocol::INTERNAL_ERROR, "Internal error"));
                    }
                }
            },
        }
    }
    // The pipe closed: what is running may still finish, briefly.
    let finish = async { while calls.join_next().await.is_some() {} };
    let _ = tokio::time::timeout(Duration::from_secs(5), finish).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_longer_than_the_cap_is_dropped_to_its_end() {
        let mut input = std::io::Cursor::new(b"abcdefghijklmnop\nok\n".to_vec());
        assert!(matches!(read_capped(&mut input, 8).unwrap(), Line::TooLong));
        assert!(matches!(
            read_capped(&mut input, 8).unwrap(),
            Line::Text(text) if text == b"ok\n"
        ));
        assert!(matches!(read_capped(&mut input, 8).unwrap(), Line::End));
    }

    #[test]
    fn a_line_within_the_cap_is_kept_whole() {
        let mut input = std::io::Cursor::new(b"{\"a\":1}\nlast".to_vec());
        assert!(matches!(
            read_capped(&mut input, 64).unwrap(),
            Line::Text(text) if text == b"{\"a\":1}\n"
        ));
        // A line without its newline at the end of the input is still a line.
        assert!(matches!(
            read_capped(&mut input, 64).unwrap(),
            Line::Text(text) if text == b"last"
        ));
    }
}
