//! A session bus of a test's own.

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};

/// A `dbus-daemon` that starts no service, so the machine's own services (a
/// portal, the accessibility bus) stay out of the cases; stopped when dropped.
pub(crate) struct PrivateBus {
    daemon: Child,
    address: String,
}

impl PrivateBus {
    /// `None` where no `dbus-daemon` is installed.
    pub(crate) fn start() -> Option<Self> {
        let mut daemon = Command::new("dbus-daemon")
            .arg(concat!(
                "--config-file=",
                env!("CARGO_MANIFEST_DIR"),
                "/tests/support/private_bus.conf"
            ))
            .args(["--nofork", "--print-address"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let told = daemon.stdout.take();
        let mut bus = Self {
            daemon,
            address: String::new(),
        };
        BufReader::new(told?).read_line(&mut bus.address).ok()?;
        bus.address.truncate(bus.address.trim_end().len());
        (!bus.address.is_empty()).then_some(bus)
    }

    /// Where a connection finds it, as `DBUS_SESSION_BUS_ADDRESS` says it.
    pub(crate) fn address(&self) -> &str {
        &self.address
    }
}

impl Drop for PrivateBus {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
    }
}
