//! What the person who started the server lets a model call (ADR-0421 §9).

use std::time::Duration;

use flui_protocol::method::{
    AppLaunch, Authority, Hold, Leaves, Method as _, MethodRow, ServedBy, SessionClose, Tier,
    WindowLayoutShifts,
};
use flui_protocol::session::ClientRole;

use crate::rows::{ROWS, Row};
use crate::trace::TraceOptions;

/// How long a connection with no call is kept when the person names no other time.
pub const IDLE_TIMEOUT: Duration = Duration::from_mins(5);

/// What the server lists and may do, fixed for the life of the process.
#[derive(Debug, Clone)]
#[expect(
    clippy::exhaustive_structs,
    reason = "a front end writes every field from its flags, and one it does not know is a grant nobody gave"
)]
pub struct Grant {
    /// The tiers listed beside the core one.
    pub tiers: Vec<Tier>,
    /// The tools to list, of those the tiers grant; every one of them when empty.
    pub only: Vec<String>,
    /// The tools to leave out.
    pub except: Vec<String>,
    /// What the tools may reach beside the app the server was started for. A tool that needs one is
    /// listed only with it, and the connection refuses a call that needs one left out.
    pub authorities: Vec<Authority>,
    /// List only what an observer may call, and never take the driver's seat.
    pub read_only: bool,
    /// How long a connection that had no call and holds nothing is kept; `None` keeps it, and a
    /// trace of it does too.
    pub idle_timeout: Option<Duration>,
    /// Keep a trace of each connection, in a directory `mcp-<n>.flui-trace` of its own in the one
    /// the options name. Every call is then made over one connection, the driver's unless
    /// [`Self::read_only`], so the trace has them all in their order.
    pub traces: Option<TraceOptions>,
}

impl Default for Grant {
    fn default() -> Self {
        Self {
            tiers: Vec::new(),
            only: Vec::new(),
            except: Vec::new(),
            authorities: Vec::new(),
            read_only: false,
            idle_timeout: Some(IDLE_TIMEOUT),
            traces: None,
        }
    }
}

impl Grant {
    /// The methods listed as tools, in the table's order: a function of the grant alone, the same
    /// on every connection. `session.holds` joins whenever a listed method can leave a hold.
    #[must_use]
    pub fn listed(&self) -> Vec<&'static Row> {
        let leaves_a_hold = ROWS.iter().any(|row| {
            self.lists(row.method())
                && matches!(row.method().leaves, Leaves::Touches(_) | Leaves::Makes(_))
        });
        ROWS.iter()
            .filter(|row| {
                self.lists(row.method()) || (leaves_a_hold && row.name == "session.holds")
            })
            .collect()
    }

    /// Checks the names in [`Self::only`] and [`Self::except`], and that each of [`Self::authorities`]
    /// is for a tool.
    ///
    /// # Errors
    ///
    /// The first that names no tool, one of [`Self::only`] that the tiers or the authorities do not
    /// grant, with what would list it, and an authority no listed tool needs, with the tools that do.
    pub fn check(&self) -> Result<(), String> {
        for name in self.only.iter().chain(&self.except) {
            let row = tool(name).ok_or_else(|| format!("no tool is named `{name}`"))?;
            if let Some(why) = unserved(row) {
                return Err(format!("`{name}` is not a tool of this server: {why}"));
            }
        }
        for name in &self.only {
            let row = tool(name).expect("BUG: checked above");
            if !self.grants(row.tier) {
                return Err(format!(
                    "`{name}` is in the `{}` group, which is not granted",
                    row.tier.name()
                ));
            }
            if let Some(needed) = row.needs.filter(|_| !self.allows(row)) {
                return Err(format!(
                    "`{name}` needs the authority `{}`, which is not granted",
                    needed.name()
                ));
            }
            if self.read_only && !ClientRole::Observer.may_call(row.effect) {
                return Err(format!(
                    "`{name}` changes the app, which a read-only server does not"
                ));
            }
        }
        for authority in &self.authorities {
            let needs_it = |row: &MethodRow| row.needs == Some(*authority);
            if !self.listed().iter().any(|row| needs_it(row.method())) {
                let which = |row: &MethodRow| {
                    let name = row.tool_name();
                    if self.grants(row.tier) {
                        format!("`{name}`, which the server was told to leave out")
                    } else {
                        format!("`{name}` of the `{}` group", row.tier.name())
                    }
                };
                let tools: Vec<String> = served().filter(|row| needs_it(row)).map(which).collect();
                return Err(format!(
                    "the authority `{}` is granted, and no listed tool needs it: {}",
                    authority.name(),
                    if tools.is_empty() {
                        "this server has none that does".to_owned()
                    } else {
                        format!("it is for {}", tools.join(", "))
                    }
                ));
            }
        }
        Ok(())
    }

    fn grants(&self, tier: Tier) -> bool {
        tier == Tier::Core || self.tiers.contains(&tier)
    }

    fn allows(&self, row: &MethodRow) -> bool {
        row.needs
            .is_none_or(|needed| self.authorities.contains(&needed))
    }

    pub(super) fn lists(&self, row: &MethodRow) -> bool {
        let name = row.tool_name();
        unserved(row).is_none()
            && self.grants(row.tier)
            && self.allows(row)
            && (self.only.is_empty() || self.only.contains(&name))
            && !self.except.contains(&name)
            && (!self.read_only || ClientRole::Observer.may_call(row.effect))
    }
}

/// The groups a person can grant beside the core one: each tier that has a tool the server
/// serves.
#[must_use]
pub fn groups() -> Vec<Tier> {
    let has_a_tool = |tier: &Tier| served().any(|row| row.tier == *tier);
    Tier::ALL
        .iter()
        .copied()
        .filter(|tier| *tier != Tier::Core && has_a_tool(tier))
        .collect()
}

/// The authorities a person can grant: each that a tool the server serves needs.
#[must_use]
pub fn authorities() -> Vec<Authority> {
    Authority::ALL
        .iter()
        .copied()
        .filter(|authority| served().any(|row| row.needs == Some(*authority)))
        .collect()
}

/// The methods some grant lists.
fn served() -> impl Iterator<Item = &'static MethodRow> {
    ROWS.iter()
        .map(Row::method)
        .filter(|row| unserved(row).is_none())
}

/// The method the tool `name` is of.
fn tool(name: &str) -> Option<&'static MethodRow> {
    let (group, member) = name.split_once('_')?;
    flui_protocol::method::find(&format!("{group}.{member}"))
}

/// Why no grant lists `row`, when none does.
fn unserved(row: &MethodRow) -> Option<&'static str> {
    match row.leaves.hold() {
        Some(Hold::Subscription) => {
            return Some("a model reads events from the journal they join, not as a stream");
        }
        Some(Hold::Recording) => {
            return Some("its rows are a stream; `flui record` writes them to a file");
        }
        _ => {}
    }
    match row.served_by {
        ServedBy::Agent | ServedBy::Supervisor => None,
        ServedBy::Driver if crate::compose::composes(row.name) => None,
        // The server's own: its host starts the app, it ends the connections it keeps, and it keeps the
        // layouts it compares, and reads what the tests of the project would change.
        ServedBy::Driver if row.name == AppLaunch::NAME => None,
        ServedBy::Driver if row.name == SessionClose::NAME => None,
        ServedBy::Driver if row.name == WindowLayoutShifts::NAME => None,
        ServedBy::Driver if crate::references::answers(row.name) => None,
        ServedBy::Driver if row.needs.is_some() => {
            Some("it reaches past the app the server was started for")
        }
        ServedBy::Driver => Some("the driver does not compose it yet"),
        _ => Some("it needs an OS lane"),
    }
}
