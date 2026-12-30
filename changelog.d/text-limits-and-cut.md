### Added

- `DefaultTextLimits`: the line limit and the `TextOverflow` of the texts below that name none, through every card, list row or button between, whose style no longer resets them. `DefaultTextLimits::new(1, TextOverflow::Ellipsis, toolbar)` ends each label of a toolbar in an ellipsis; `merge` changes one of the two for a subtree.
- `TextCut` and `Text::report_cut`: whether a text is cut by an ellipsis, a line limit or the edge of its box, for a "Show more" that stands only then. `cut.is_cut(ctx)` in `build` is built again when the answer changes.

### Removed

- `DefaultTextStyle::max_lines` and `AnimatedDefaultTextStyle::max_lines`: wrap the subtree in a `DefaultTextLimits`.
