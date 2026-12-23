### Added

- **`flui-driver`**: `page_launch::PageOrigin` and `page_launch::preload`, how a web app's page is handed its launch, for the Chrome lane and `flui run --agent` alike, in place of `lane::chrome::preload`. `connect_local` connects to a local endpoint of the caller's own user.

### Security

- **`flui run --agent`**: a browser's tab that leaves the app no longer takes the session with it. The page's launch object, which holds the session's token, is installed only in documents of the origin the app is served at, and a client is connected only to such a document: before, any site the tab was sent to was given the token, and one that defined the agent's export answered the client in the app's place. In a Chromium, what another site or a frame inside the page reports is dropped as it arrives. The driver's Chrome lane installs the launch by the same rule.
- **`flui run --agent`**: a Chromium on Linux and macOS is driven over two pipes only the command holds, not a debugging port any process of the machine could connect to. The browser ends with the command, however the command ended.
- **`flui mcp`, `flui drive`, `flui record`, `flui perf record`, `flui-driver`**: on Unix a local endpoint is told the token only where a process of the same user listens, which the kernel says of the connection. A session file another user owns is refused, and so is the session of an Android app whose `flui run` has ended.

### Fixed

- **`flui run --agent`**: a page that logs or reports half a surrogate pair no longer ends the link to its browser: the half is read as U+FFFD.
