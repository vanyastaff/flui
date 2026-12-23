### Changed

- **`flui-view`**: the first build of a subtree goes depth first. An element built for the first time
  has each child mounted and built with everything below it before the next child mounts, where the
  dirty queue built a mount level by level. `create_state` and `init_state` of two sibling
  subtrees therefore no longer interleave: a parent's still run before its children's, and all of
  the earlier sibling's subtree before the later sibling. Rebuilds keep the order of the queue, so an
  ancestor that a mounting descendant notifies rebuilds once the mount is done, where it rebuilt
  between the descendant's mount and its first build: a Material text field with autofocus builds
  the field inside it once more.
  Switching to a page of 300 rows runs 8 % fewer instructions, and back to one with 28 elements a
  row 13 % fewer. The dirty queue no longer grows with a mount: the first large rebuild grows the
  room the mount used to, once.
- **`flui-view`**: an element notified once after it was built is rebuilt in the same frame, however
  many elements the notification reaches. A widget that sets a shared controller in its `init_state`
  reaches every listener mounted before it; the frame's limit of 16 now counts only elements that
  come back a second time.

### Fixed

- **`flui-view`**: a parent that lost a child to a `GlobalKey` elsewhere matches its remaining
  children by the slots they were built at, so they keep the same state whether the child moves
  before or after the old parent is built again.
- **`flui-view`**: an error view that cannot be mounted in the place of a child whose lifecycle hook
  panicked leaves the parent waiting for a build, which mounts the child again, and a lazy list for
  the layout that asks for the item. The place stayed empty until something else rebuilt the parent.
- **`flui-view`**: a child that fails after its element was mounted, as its `GlobalKey` is registered
  or its parent data is applied, leaves the tree with its render object and its key. It stayed
  outside every child list, and the next build of its parent panicked on a duplicate key.
- **`flui-view`**: a state that panics when dropped no longer stops the removal of the subtree around
  it. The panic goes on once every element has left.
