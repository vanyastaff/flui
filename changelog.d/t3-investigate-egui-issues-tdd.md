### Fixed

- **`flui-cli`**, **`flui-driver`**: stop cloning `TcpStream` handles in the dev server, forwarded agent client and Chrome page server so child processes spawned on Windows no longer inherit open socket handles and hold connections open after close.
