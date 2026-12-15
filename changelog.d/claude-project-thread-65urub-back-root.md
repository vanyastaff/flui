### Changed

- A system Back, the Back key and `NavigationOp::Pop` reach one Back root per presentation (the URL-owning Router, or the home navigator of `WidgetsApp::new(home)`) and descend from it to the nested Router that takes them: the one holding the focus first, then the one a pointer or the focus touched last, then the last mounted (ADR-0443 §3).
- A Router under an `Offstage` that hides it, or under a `Visibility` that hides it while keeping its size, never takes a Back; being shown again makes it the latest activated. `Offstage` keeps its child mounted at one tree position whether or not it hides.

### Removed

- `UrlOwnerSlot::register_back`, `BackRegistration`, `BackParticipant::is_nested` and `UrlOwner::handles_back` in `flui-view`: `UrlOwnerSlot::register_back_root` and `BackRootRegistration` replace them.
