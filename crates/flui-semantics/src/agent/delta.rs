//! The window's tree, read to be compared with a later one: what an action changed is a
//! [`TreeSnapshot`]'s to say.

use flui_protocol::snapshot::{SNAPSHOT_NODES, TreeSnapshot};
use flui_protocol::tree::ReadQuery;

use super::{Placement, WireReadError};
use crate::owner::SemanticsOwner;

impl SemanticsOwner {
    /// The window's tree as a read reports it now, for a later
    /// [`TreeSnapshot::delta_to`].
    ///
    /// # Errors
    ///
    /// [`WireReadError::NoTree`] before the first assembly,
    /// [`WireReadError::Malformed`] when the published tree breaks
    /// AccessKit's contract.
    pub fn snapshot_wire(&self, placement: Placement) -> Result<TreeSnapshot, WireReadError> {
        let query = ReadQuery::new().max_nodes(SNAPSHOT_NODES);
        let mut tree = self.read_wire(&query, placement)?;
        tree.revision = Some(self.revision());
        Ok(TreeSnapshot::new(placement.window, tree))
    }
}
