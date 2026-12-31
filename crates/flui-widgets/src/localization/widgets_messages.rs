//! [`WidgetsMessages`]: the strings FLUI's widgets show or say, and the
//! strings both design systems share (ADR-0550 §8), compiled from
//! `crates/flui-widgets/l10n/`.

crate::catalog!(
    /// The messages of `flui-widgets` and those both design systems read:
    /// a widget resolves one where it builds (`WidgetsMessages::BACK.resolve(ctx)`),
    /// and an application binds a pack of its own with `pack!`.
    pub WidgetsMessages,
    "../../l10n",
    source = "en"
);
