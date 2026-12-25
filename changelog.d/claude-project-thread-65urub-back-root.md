### Changed

- A system Back, the Back key and `NavigationOp::Pop` reach one Back root per presentation (the URL-owning Router, or the home navigator of `WidgetsApp::new(home)`) and descend from it to the nested Router that takes them: the one holding the focus first, then the one a pointer, the focus or being shown touched last, then the last mounted (ADR-0443 §3).
- A Router in a child an `IndexedStack` does not show, under an `Offstage` that hides it, or under a `Visibility` that hides it and keeps it mounted, never takes a Back; being shown again makes it the latest activated. `IndexedStack` and `Offstage` keep each child mounted at one tree position whether or not it is shown.

### Removed

- `UrlOwnerSlot::register_back`, `BackRegistration`, `BackParticipant::is_nested` and `UrlOwner::handles_back` in `flui-view`: `UrlOwnerSlot::register_back_root` and `BackRootRegistration` replace them.
