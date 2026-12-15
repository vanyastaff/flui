### Added

- **`flui-view`**: `ViewValue` for the style values a view holds: `TextStyle`, `FontWeight`,
  `FontStyle`, `FontFamilyName`, `TextAlign`, `TextDecoration`, `TextDirection`,
  `BoxDecoration`, `Border`, `BorderSide`, `BorderStyle`, `BorderRadius`, `BoxShadow`, `Shadow`,
  `Gradient`, `DecorationImage`, `Image`, `BoxFit`, `BoxShape` and `AlignmentDirectional`. A
  derived view without `PartialEq` holding one now skips an equal rebuild (ADR-0448).
