//! Stopping a statement whose caller gave up on it, as a Stop button does.
//! Dropping the future only stops the waiting: the server would run on and
//! hold the session, so it is told to stop too.

use crate::core::engine::ssh_tunnel::SshTunnel;
use mysql_async::prelude::Queryable;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex, PoisonError};
use std::time::Duration;
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};

/// How a session is asked to stop what it runs.
#[derive(Clone)]
pub(super) enum Canceller {
    Postgres(
        tokio_postgres::CancelToken,
        Option<postgres_native_tls::MakeTlsConnector>,
    ),
    /// How to sign in beside the session, and its server thread.
    MySql(mysql_async::Opts, u32),
    DuckDb(Arc<duckdb::InterruptHandle>),
    Sqlite(Arc<rusqlite::InterruptHandle>),
    /// MongoDB and Redis are not told.
    None,
}

impl Canceller {
    async fn cancel(self) {
        match self {
            Canceller::Postgres(token, Some(tls)) => {
                let _ = token.cancel_query(tls).await;
            }
            Canceller::Postgres(token, None) => {
                let _ = token.cancel_query(tokio_postgres::NoTls).await;
            }
            Canceller::MySql(opts, thread) => {
                if let Ok(mut side) = mysql_async::Conn::new(opts).await {
                    let _ = side.query_drop(format!("KILL QUERY {thread}")).await;
                    let _ = side.disconnect().await;
                }
            }
            // DuckDB and SQLite are interrupted from [`on_local_db`].
            Canceller::DuckDb(_) | Canceller::Sqlite(_) | Canceller::None => {}
        }
    }
}

/// A PostgreSQL or MySQL session is shared by every tab, so statements take
/// turns: what gets stopped is then the statement whose caller gave up.
pub(super) struct Turn {
    held: Option<OwnedMutexGuard<()>>,
    /// Set while a statement of the caller's runs.
    running: Option<(Canceller, Option<Arc<SshTunnel>>)>,
}

impl Turn {
    pub(super) async fn take(turn: &Arc<AsyncMutex<()>>) -> Turn {
        Turn {
            held: Some(turn.clone().lock_owned().await),
            running: None,
        }
    }

    /// From here until [`Turn::done`], dropping this stops the statement.
    pub(super) fn start(&mut self, canceller: &Canceller, tunnel: &Option<Arc<SshTunnel>>) {
        self.running = Some((canceller.clone(), tunnel.clone()));
    }

    /// The statement ended by itself.
    pub(super) fn done(&mut self) {
        self.running = None;
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        let Some((canceller, tunnel)) = self.running.take() else {
            return;
        };
        let held = self.held.take();
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                let _ = tokio::time::timeout(Duration::from_secs(10), canceller.cancel()).await;
                // Only now may the next statement be sent: it is not the one
                // to stop. The tunnel was the way to the server until here.
                drop((held, tunnel));
            });
        }
    }
}

/// Tells work that runs on after its caller gave up to send nothing more.
#[derive(Clone, Default)]
pub(super) struct Stopped(Arc<AtomicBool>);

impl Stopped {
    pub(super) fn check(&self) -> Result<(), String> {
        match self.0.load(Ordering::SeqCst) {
            true => Err("Query canceled".to_string()),
            false => Ok(()),
        }
    }
}

struct SetOnDrop(Stopped);

impl Drop for SetOnDrop {
    fn drop(&mut self) {
        self.0.0.store(true, Ordering::SeqCst);
    }
}

/// Runs `work` on a MySQL session. It is carried through even when the future
/// is dropped, since a session left in the middle of an answer cannot be used
/// again: the server is told to stop the statement, and `work` to send no other.
pub(super) async fn on_mysql<T, F>(
    session: &Arc<AsyncMutex<mysql_async::Conn>>,
    mut turn: Turn,
    canceller: &Canceller,
    tunnel: &Option<Arc<SshTunnel>>,
    work: impl FnOnce(OwnedMutexGuard<mysql_async::Conn>, Stopped) -> F,
) -> Result<T, String>
where
    T: Send + 'static,
    F: Future<Output = Result<T, String>> + Send + 'static,
{
    let guard = session.clone().lock_owned().await;
    let stopped = Stopped::default();
    let _stop = SetOnDrop(stopped.clone());
    turn.start(canceller, tunnel);
    let result = tokio::spawn(work(guard, stopped)).await;
    turn.done();
    result.map_err(super::driver_error)?
}

#[derive(Default)]
struct DuckState {
    running: bool,
    stopped: bool,
}

/// What the work [`on_local_db`] runs goes through for the caller's statements.
#[derive(Clone, Default)]
pub(super) struct DuckRun(Arc<StdMutex<DuckState>>);

impl DuckRun {
    fn state(&self) -> std::sync::MutexGuard<'_, DuckState> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs the part that a stop may interrupt, unless it came already.
    pub(super) fn statement<T>(
        &self,
        work: impl FnOnce() -> Result<T, String>,
    ) -> Result<T, String> {
        {
            let mut state = self.state();
            if state.stopped {
                return Err("Query canceled".to_string());
            }
            state.running = true;
        }
        let result = work();
        self.state().running = false;
        result
    }
}

struct StopDuck(DuckRun, Canceller);

/// How a local database is interrupted, if it can be.
fn interrupt_of(canceller: &Canceller) -> Option<Arc<dyn Fn() + Send + Sync>> {
    match canceller {
        Canceller::DuckDb(handle) => {
            let handle = handle.clone();
            Some(Arc::new(move || handle.interrupt()))
        }
        Canceller::Sqlite(handle) => {
            let handle = handle.clone();
            Some(Arc::new(move || handle.interrupt()))
        }
        _ => None,
    }
}

impl Drop for StopDuck {
    fn drop(&mut self) {
        {
            let mut state = self.0.state();
            state.stopped = true;
            if !state.running {
                return;
            }
        }
        let (run, Some(interrupt)) = (self.0.clone(), interrupt_of(&self.1)) else {
            return;
        };
        std::thread::spawn(move || {
            loop {
                {
                    // Held while interrupting, so that nothing lands on what
                    // runs after the statement.
                    let state = run.state();
                    if !state.running {
                        break;
                    }
                    interrupt();
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        });
    }
}

/// Runs `work` on a DuckDB connection, off the async threads. When the future is
/// dropped, work still waiting for the connection never starts, and a statement
/// that runs is interrupted.
pub(super) async fn on_local_db<C: Send + 'static, T: Send + 'static>(
    connection: Arc<StdMutex<C>>,
    canceller: &Canceller,
    work: impl FnOnce(&C, &DuckRun) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let run = DuckRun::default();
    let _stop = StopDuck(run.clone(), canceller.clone());
    tokio::task::spawn_blocking(move || {
        let guard = connection
            .lock()
            .map_err(|e| super::driver_error(e.to_string()))?;
        work(&guard, &run)
    })
    .await
    .map_err(super::driver_error)?
}
