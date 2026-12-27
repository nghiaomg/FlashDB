//! Database servers already running on this computer, found by their ports, so
//! that reaching one takes a click.

use crate::core::model::driver::Driver;
use std::net::{TcpStream, ToSocketAddrs as _};
use std::time::Duration;

/// DuckDB is a file, not a server.
const SERVERS: [Driver; 4] = [
    Driver::Postgres,
    Driver::MySql,
    Driver::MongoDb,
    Driver::Redis,
];

/// The kinds of database listening on their usual port.
pub fn running() -> Vec<Driver> {
    // All at once, so that ports which do not answer cost one wait.
    let probes = SERVERS.map(|driver| std::thread::spawn(move || listens(driver.default_port())));
    SERVERS
        .into_iter()
        .zip(probes)
        .filter_map(|(driver, probe)| probe.join().unwrap_or(false).then_some(driver))
        .collect()
}

/// Only this computer is asked, and nothing is sent.
fn listens(port: u16) -> bool {
    ("localhost", port)
        .to_socket_addrs()
        .into_iter()
        .flatten()
        .any(|address| TcpStream::connect_timeout(&address, Duration::from_millis(300)).is_ok())
}

#[cfg(test)]
mod tests {
    use super::listens;
    use std::net::TcpListener;

    #[test]
    fn a_port_is_found_only_while_something_listens_on_it() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        assert!(listens(port));
        drop(listener);
        assert!(!listens(port));
    }
}
