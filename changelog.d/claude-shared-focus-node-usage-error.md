### Changed

- Hosting one `FocusNode` in two widgets at once still panics, but the
  message now names the widget and the rule ("A FocusNode is hosted by one
  widget at a time") instead of a `BUG:` that blamed FLUI. `EditableText::new`,
  `Focus::focus_node`, `Focus::with_external_node`,
  `FocusScope::with_external_node`, `RawTextField::focus_node` and
  `RawTextFormField::focus_node` now document it under `# Panics`. A rebuild
  that hands a mounted `Focus` or `FocusScope` such a node keeps the node it
  hosts, and its warning no longer says a focus notification was the cause.
