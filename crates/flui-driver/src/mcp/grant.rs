//! What the person who started the server lets a model call (ADR-0421 §9).

use std::time::Duration;

use flui_protocol::method::{Hold, Leaves, MethodRow, ServedBy, Tier};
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

    /// Checks the names in [`Self::only`] and [`Self::except`].
    ///
    /// # Errors
    ///
    /// The first that names no tool, and one of [`Self::only`] that the tiers do not grant, with
    /// what would list it.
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
            if self.read_only && !ClientRole::Observer.may_call(row.effect) {
                return Err(format!(
                    "`{name}` changes the app, which a read-only server does not"
                ));
            }
        }
        Ok(())
    }

    fn grants(&self, tier: Tier) -> bool {
        tier == Tier::Core || self.tiers.contains(&tier)
    }

    fn lists(&self, row: &MethodRow) -> bool {
        let name = row.tool_name();
        unserved(row).is_none()
            && self.grants(row.tier)
            && (self.only.is_empty() || self.only.contains(&name))
            && !self.except.contains(&name)
            && (!self.read_only || ClientRole::Observer.may_call(row.effect))
    }
}

/// The groups a person can grant beside the core one: each tier that has a tool the server
/// serves.
#[must_use]
pub fn groups() -> Vec<Tier> {
    let has_a_tool = |tier: &Tier| {
        ROWS.iter()
            .any(|row| row.method().tier == *tier && unserved(row.method()).is_none())
    };
    Tier::ALL
        .iter()
        .copied()
        .filter(|tier| *tier != Tier::Core && has_a_tool(tier))
        .collect()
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
    if row.needs.is_some() {
        return Some("it reaches past the app the server was started for");
    }
    match row.served_by {
        ServedBy::Agent | ServedBy::Supervisor => None,
        ServedBy::Driver if crate::compose::composes(row.name) => None,
        ServedBy::Driver => Some("the driver does not compose it yet"),
        _ => Some("it needs an OS lane"),
    }
}
