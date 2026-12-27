//! `flashdb mcp`: the program as a Model Context Protocol server over stdio,
//! with no window, so that Claude, Cursor and the like can read the databases
//! the user shares with them.

pub mod protocol;
pub mod tools;
mod view;

use protocol::{Incoming, Server};
use serde_json::Value;
use std::collections::HashMap;
use std::io::{BufRead as _, Write as _};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::task::{AbortHandle, Id, JoinSet};
use tools::Tools;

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
        let mut line = Vec::new();
        while input
            .read_until(b'\n', &mut line)
            .is_ok_and(|read| read > 0)
        {
            let text = String::from_utf8_lossy(&line).trim().to_string();
            if !text.is_empty() && sender.blocking_send(text).is_err() {
                break;
            }
            line.clear();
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
