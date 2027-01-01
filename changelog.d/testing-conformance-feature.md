### Changed

- `flui-testing`: gate the `backend_conformance`, `close_conformance`, `ownership`, `text_store_kit`, and `window_conformance` modules behind the opt-in `conformance` feature so application test suites do not compile the backend and host conformance tables.
