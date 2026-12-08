### Changed

- **`flui-platform`**: `PortalParent` moved from `capability` to the crate root (`flui_platform::PortalParent`, `flui::platform::PortalParent`), and `PlatformWindow::portal_parent` takes the new `PortalParentAnswer` instead of a `capability::Resolver<PortalParent>`: a host answers with `answer.answer(parent)`. `WindowRef::portal_parent` still takes a `Resolver` (ADR-0365).
