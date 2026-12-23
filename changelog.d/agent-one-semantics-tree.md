### Changed

- **`flui-semantics`**: an agent's reads of a window share one tree. Every `locate_wire`, `read_wire`, actionability check and wait built the window's AccessKit tree from nothing, and a wait did so after every frame, once for each locator and again for each element it asked to be visible. The owner keeps the tree of the last read and applies the changes of each publication to it, a search copies only its matches, and a parked wait walks nothing on a turn that left the tree alone. A state of the window that no flush has delivered yet is built once for all that is read of it.
- **`flui-runtime`**, **`flui-semantics`**: a tree that cannot be read (two nodes under one identity, a cycle) is no longer called one that has not come yet: `locate_wire`, `read_wire` and the actionability reads answer `Malformed`, `platform` on the wire. A wait and an act that holds for its target stay parked for the frame that mends the tree, and answer that it is malformed only if it still is when their time is up.

### Added

- **`flui-semantics`**: `SemanticsOwner::release_agent_tree`, which frees the tree kept for agents' reads. The UI runtime calls it when a lease on the window ends.

### Removed

- **`flui-semantics`**: `SemanticsOwner::evaluate_wait` and `Evaluation`, for `Watch`, which holds a condition from one frame to the next.
