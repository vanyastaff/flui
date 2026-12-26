### Fixed

- **`flui-interaction`**: a drop receiver that moves the drag from its own callback no longer has another receiver moved before its enter or after its leave.
- **`flui-interaction`**: a cancel or an Escape made while a receiver takes the drop no longer tells the source that the drag was cancelled: the receiver has the item.
- **`flui-interaction`**: a drag whose OS session the backend refuses after the source let go of its handle ends cancelled instead of staying in the session table, and Escape cancels a drag the host has not handed to the OS yet.
