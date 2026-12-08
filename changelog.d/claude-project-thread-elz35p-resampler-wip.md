### Changed

- **`flui-interaction`**: `PointerEventResampler` is owner-thread state (ADR-0323 §5): it holds its queue in `Rc<RefCell<_>>` and is no longer `Send` or `Sync`.
