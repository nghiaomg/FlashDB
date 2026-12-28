//! PL/pgSQL debugging. A debugger runs one function on a connection of its own,
//! while a listener connection stops that backend at breakpoints. It holds both
//! connections until the function returns or the debugger is stopped.
//!
//! Only PostgreSQL has this; the server needs the `pldbgapi` extension and
//! `plugin_debugger` in `shared_preload_libraries`, and a superuser to set the
//! breakpoints. Those errors come back as the server's own messages.

use super::{Backend, NO_CONNECTION, connection_of, open_session, stored_config};
use crate::core::engine::drivers::Conn;
use crate::core::model::driver::Driver;
use crate::core::model::query::QueryOutput;
use crate::core::sql::pldebug::{self, Frame, Routine, Step, Var};
use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;
use tokio::sync::Mutex;
use tokio::task::{JoinError, JoinHandle};
use tokio::time::timeout;

/// How long a finished function may take to hand back its value.
const FINISH_WAIT: Duration = Duration::from_secs(5);
/// How often a command that waits on the routine checks whether it has returned.
const POLL: Duration = Duration::from_millis(100);
/// The error of a command that was given up because the routine returned.
const RETURNED: &str = "The routine returned.";

/// One debugging run.
pub struct Debugger {
    connection: String,
    listener: Arc<Conn>,
    listener_pid: i64,
    target_pid: i64,
    session: i64,
    /// The call of the routine, until it has returned.
    run: Mutex<Option<JoinHandle<Result<QueryOutput, String>>>>,
    /// The breakpoints the user set, as (function, line).
    breakpoints: Mutex<BTreeSet<(u32, u32)>>,
}

impl Debugger {
    /// Whether the routine has returned: its call has finished, or was taken.
    async fn routine_returned(&self) -> bool {
        self.run
            .lock()
            .await
            .as_ref()
            .is_none_or(|run| run.is_finished())
    }
}

/// Where the routine stands, as the debugger shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    /// The stack, innermost first.
    pub frames: Vec<Frame>,
    /// The frame shown: the innermost unless the user picked another.
    pub level: u32,
    /// The function of the frame shown, and the line it stopped at.
    pub oid: u32,
    pub line: u32,
    pub source: Vec<String>,
    pub vars: Vec<Var>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    Paused {
        id: u64,
        snapshot: Snapshot,
    },
    /// The routine returned its first value, or raised an error.
    Finished(Result<String, String>),
}

/// The PL/pgSQL functions of a PostgreSQL connection.
pub async fn routines(backend: &Backend, connection_id: &str) -> Result<Vec<Routine>, String> {
    let base = postgres_base(backend, connection_id).await?;
    let conn = connected(backend, &base).await?;
    let rows = conn.run_control(pldebug::ROUTINES_SQL).await?.rows;
    Ok(pldebug::parse_routines(&rows))
}

/// Runs `routine` with `args` under the debugger and returns where it stopped
/// first: at its opening statement, or at its end when it never stops.
pub async fn start(
    backend: &Backend,
    connection_id: &str,
    routine: &Routine,
    args: &[Option<String>],
) -> Result<Reply, String> {
    let base = postgres_base(backend, connection_id).await?;
    let listener = Arc::new(open_session(backend, &base).await?);
    let target = Arc::new(open_session(backend, &base).await?);
    // The backends started so far, ended when a later step fails.
    let mut pids = Vec::new();
    match attach(backend, &base, listener, target, routine, args, &mut pids).await {
        Ok(reply) => Ok(reply),
        Err(error) => {
            let ended = terminate(backend, &base, &pids).await;
            Err(with_cleanup(error, ended))
        }
    }
}

/// Runs the routine on the two sessions and waits for the debugger to stop it.
/// The pid of each backend is added to `pids` once it is known.
async fn attach(
    backend: &Backend,
    base: &str,
    listener: Arc<Conn>,
    target: Arc<Conn>,
    routine: &Routine,
    args: &[Option<String>],
    pids: &mut Vec<i64>,
) -> Result<Reply, String> {
    let listener_pid = pid(&listener).await?;
    pids.push(listener_pid);
    let target_pid = pid(&target).await?;
    pids.push(target_pid);
    let session = first_int(&listener, pldebug::LISTENER_SQL).await?;
    listener
        .run_control(&pldebug::global_breakpoint_sql(
            session,
            routine.oid,
            target_pid,
        ))
        .await?;

    let mut waiting = {
        let listener = listener.clone();
        let sql = pldebug::wait_for_target_sql(session);
        tokio::spawn(async move { listener.run_control(&sql).await })
    };
    let mut run = {
        let target = target.clone();
        let sql = pldebug::call_sql(routine, args);
        tokio::spawn(async move { target.run_control(&sql).await })
    };

    let attached = tokio::select! {
        waited = &mut waiting => flatten(waited),
        ran = &mut run => {
            // The routine returned without reaching the debugger: nothing to attach.
            terminate(backend, base, &[listener_pid]).await?;
            return Ok(Reply::Finished(outcome(flatten(ran))));
        }
    };
    attached?;

    let entry = listener
        .run_control(&pldebug::wait_for_breakpoint_sql(session))
        .await
        .map(|_| ());
    let snapshot = match entry {
        Ok(()) => snapshot(&listener, session, 0).await,
        Err(error) => Err(error),
    }?;
    let debugger = Arc::new(Debugger {
        connection: base.to_string(),
        listener,
        listener_pid,
        target_pid,
        session,
        run: Mutex::new(Some(run)),
        breakpoints: Mutex::default(),
    });
    let id = backend.debugger_seq.fetch_add(1, Ordering::Relaxed) + 1;
    backend.debuggers.lock().await.insert(id, debugger);
    Ok(Reply::Paused { id, snapshot })
}

/// Moves the stopped routine on: over the statement, into the call it makes,
/// or to the next breakpoint.
pub async fn step(backend: &Backend, id: u64, step: Step) -> Result<Reply, String> {
    let debugger = find(backend, id).await?;
    // A frame picked from the stack would make the step run in that frame, so
    // the step always starts from the innermost one.
    debugger
        .listener
        .run_control(&pldebug::select_frame_sql(debugger.session, 0))
        .await?;
    let moved = match step {
        Step::Continue => continue_to_breakpoint(&debugger).await,
        other => advance(&debugger, pldebug::step_sql(debugger.session, other)).await,
    };
    if moved.is_err() {
        return finish(backend, id, &debugger).await;
    }
    let snapshot = snapshot(&debugger.listener, debugger.session, 0).await?;
    Ok(Reply::Paused { id, snapshot })
}

/// Shows another frame of the stack.
pub async fn show_frame(backend: &Backend, id: u64, level: u32) -> Result<Reply, String> {
    let debugger = find(backend, id).await?;
    let snapshot = snapshot(&debugger.listener, debugger.session, level).await?;
    Ok(Reply::Paused { id, snapshot })
}

/// Sets or clears a breakpoint on a line of `oid`, while the routine is stopped.
pub async fn set_breakpoint(
    backend: &Backend,
    id: u64,
    oid: u32,
    line: u32,
    on: bool,
) -> Result<(), String> {
    let debugger = find(backend, id).await?;
    debugger
        .listener
        .run_control(&pldebug::breakpoint_sql(debugger.session, oid, line, on))
        .await?;
    let mut breakpoints = debugger.breakpoints.lock().await;
    if on {
        breakpoints.insert((oid, line));
    } else {
        breakpoints.remove(&(oid, line));
    }
    Ok(())
}

/// Continues until a breakpoint of the user. PostgreSQL also stops a routine
/// when a call it made returns to it; those stops pass on, as they are not
/// breakpoints the user set.
async fn continue_to_breakpoint(debugger: &Debugger) -> Result<(), String> {
    loop {
        advance(
            debugger,
            pldebug::step_sql(debugger.session, Step::Continue),
        )
        .await?;
        let frames = pldebug::parse_frames(
            &debugger
                .listener
                .run_control(&pldebug::stack_sql(debugger.session))
                .await?
                .rows,
        );
        let Some(top) = frames.first() else {
            return Ok(());
        };
        if debugger
            .breakpoints
            .lock()
            .await
            .contains(&(top.oid, top.line))
        {
            return Ok(());
        }
    }
}

/// Ends the debugging run and the function with it.
pub async fn stop(backend: &Backend, id: u64) -> Result<(), String> {
    let Some(debugger) = backend.debuggers.lock().await.remove(&id) else {
        return Ok(());
    };
    let ended = terminate(
        backend,
        &debugger.connection,
        &[debugger.target_pid, debugger.listener_pid],
    )
    .await;
    if let Some(run) = debugger.run.lock().await.take() {
        run.abort();
    }
    ended
}

/// Sends a command that moves the routine on, and waits for the stop it gives.
/// When the routine returns first, the wait is given up: the listener would
/// otherwise wait for a stop that never comes.
async fn advance(debugger: &Debugger, sql: String) -> Result<(), String> {
    let listener = debugger.listener.clone();
    let mut call = tokio::spawn(async move { listener.run_control(&sql).await.map(|_| ()) });
    loop {
        tokio::select! {
            joined = &mut call => return flatten(joined),
            _ = tokio::time::sleep(POLL) => {
                if debugger.routine_returned().await {
                    call.abort();
                    return Err(RETURNED.to_string());
                }
            }
        }
    }
}

/// Collects the value of a routine that has returned, and forgets the run.
async fn finish(backend: &Backend, id: u64, debugger: &Debugger) -> Result<Reply, String> {
    backend.debuggers.lock().await.remove(&id);
    let run = debugger.run.lock().await.take();
    let mut pids = Vec::new();
    let outcome = match run {
        Some(run) => match timeout(FINISH_WAIT, run).await {
            Ok(joined) => outcome(flatten(joined)),
            Err(_) => {
                pids.push(debugger.target_pid);
                Err("The routine did not return in time.".to_string())
            }
        },
        None => Err("The debugger already finished.".to_string()),
    };
    pids.push(debugger.listener_pid);
    terminate(backend, &debugger.connection, &pids).await?;
    Ok(Reply::Finished(outcome))
}

async fn snapshot(listener: &Conn, session: i64, level: u32) -> Result<Snapshot, String> {
    listener
        .run_control(&pldebug::select_frame_sql(session, level))
        .await?;
    let frames = pldebug::parse_frames(
        &listener
            .run_control(&pldebug::stack_sql(session))
            .await?
            .rows,
    );
    let frame = frames
        .iter()
        .find(|frame| frame.level == level)
        .or(frames.first())
        .cloned()
        .ok_or("The routine has no frames to show.")?;
    let vars = pldebug::parse_vars(
        &listener
            .run_control(&pldebug::variables_sql(session))
            .await?
            .rows,
    );
    let source = first_cell(listener, &pldebug::source_sql(session, frame.oid))
        .await?
        .unwrap_or_default();
    Ok(Snapshot {
        level: frame.level,
        oid: frame.oid,
        line: frame.line,
        frames,
        source: source.split('\n').map(str::to_string).collect(),
        vars,
    })
}

/// The first value of a routine's result, as text.
fn outcome(result: Result<QueryOutput, String>) -> Result<String, String> {
    let output = result?;
    Ok(output
        .rows
        .first()
        .and_then(|row| row.values().next())
        .and_then(pldebug::cell)
        .unwrap_or_default())
}

fn flatten<T>(joined: Result<Result<T, String>, JoinError>) -> Result<T, String> {
    match joined {
        Ok(result) => result,
        Err(error) => Err(error.to_string()),
    }
}

/// The base connection's id, once it is connected to PostgreSQL.
async fn postgres_base(backend: &Backend, connection_id: &str) -> Result<String, String> {
    let base = connection_of(connection_id).to_string();
    let config = stored_config(backend, &base).ok_or("Connection profile not found")?;
    if config.driver != Driver::Postgres {
        return Err("The PL/pgSQL debugger works on PostgreSQL only.".to_string());
    }
    Ok(base)
}

async fn connected(backend: &Backend, base: &str) -> Result<Arc<Conn>, String> {
    backend
        .conns
        .lock()
        .await
        .get(base)
        .cloned()
        .ok_or_else(|| NO_CONNECTION.to_string())
}

async fn find(backend: &Backend, id: u64) -> Result<Arc<Debugger>, String> {
    backend
        .debuggers
        .lock()
        .await
        .get(&id)
        .cloned()
        .ok_or_else(|| "The debugger has finished.".to_string())
}

async fn first_cell(conn: &Conn, sql: &str) -> Result<Option<String>, String> {
    let output = conn.run_control(sql).await?;
    Ok(output
        .rows
        .first()
        .and_then(|row| row.values().next())
        .and_then(pldebug::cell))
}

async fn first_int(conn: &Conn, sql: &str) -> Result<i64, String> {
    first_cell(conn, sql)
        .await?
        .and_then(|text| text.parse().ok())
        .ok_or_else(|| format!("The server did not answer: {sql}"))
}

async fn pid(conn: &Conn) -> Result<i64, String> {
    first_int(conn, pldebug::PID_SQL).await
}

/// Ends the backends with these pids, from a connection of its own so a busy
/// session of the profile does not hold it back. When no session can be
/// opened, the profile's shared connection ends them. A failure is returned:
/// a backend that stays up keeps its locks.
async fn terminate(backend: &Backend, base: &str, pids: &[i64]) -> Result<(), String> {
    let conn = match open_session(backend, base).await {
        Ok(conn) => Arc::new(conn),
        Err(error) => connected(backend, base).await.map_err(|_| error)?,
    };
    let mut failure = None;
    for pid in pids {
        if let Err(error) = conn
            .run_control(&format!("SELECT pg_terminate_backend({pid})"))
            .await
        {
            failure.get_or_insert(error);
        }
    }
    failure.map_or(Ok(()), Err)
}

/// The error of a step, with the failure to end its backends added to it.
fn with_cleanup(error: String, ended: Result<(), String>) -> String {
    match ended {
        Ok(()) => error,
        Err(ended) => format!("{error} The backends were not ended: {ended}"),
    }
}
