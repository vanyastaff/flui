### Fixed

- A phone held in the background after its session end now writes again the values whose write failed in the inline flush, in passes that back off from 100 ms, until each is stored or the platform's window passes; before, it waited only for the writes already running, and a value whose write failed stayed unstored. `flui_view::__runtime::WritesInFlight` is renamed `UnstoredWrites`, and its `wait_until` is `store_until`.
