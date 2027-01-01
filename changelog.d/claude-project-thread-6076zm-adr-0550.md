### Added

- **`flui-widgets`**: message catalogs
  ([ADR-0550](/docs/adr/ADR-0550-a-localized-string-is-a-message-of-a-typed-catalog-compiled-from-messageformat-2-sources.md)).
  `catalog!(pub Messages, "l10n", source = "en")` compiles a directory of TOML files whose
  values are MessageFormat 2 messages into a type whose items are the messages: a `const`
  `Message` for one without arguments, a function for one with them (`Integer` for an
  `:integer`, `&str` for a `:string`). A translation that misses a message, names an argument the
  source does not declare or leaves a plural category of its language uncovered does not compile.
  `Message::resolve(ctx)` reads the `Localizations` above; `Messages::of(ctx)` keeps the scope
  for a callback. `pack!` compiles one file an application binds with
  `Localizations::message_packs` or `WidgetsApp::message_packs`. Plural forms are CLDR's and
  numbers are written with the user's digits and region, through ICU4X.
- **`flui-widgets`**: `WidgetsMessages`, the strings of FLUI's own widgets, in English.
  `LocalizedLabel` is a label that is a message or a literal (`ActivityIndicator::label`,
  `Shimmer::label`, the material progress indicators).
- **`flui-platform`**: `LanguageList`, the one reader of `FLUI_APP_LANGUAGES`;
  `Locale::same_language`, `Locale::is_preferred_tag` and `Locale::unicode_keyword`;
  `RegionalFormats::numeric_region`, `with_numeric_region` and `number_region`, and
  `RegionalParts::numeric_region`. The Linux host reports `LC_NUMERIC`'s region as the numeric
  region where it differs from the formats' region.
- **`flui-protocol`**: protocol 0.88, the optional `numeric_region` of a recording's `Regional`;
  a recording made before reads with none.
- **`flui-material`**: a `NavigationBar` destination says its place among the tabs as its hint
  ("Tab 2 of 3"), and an `AlertDialog` without a title is named "Alert".
- **`flui-cupertino`**: a `CupertinoTabBar` item says its place among the tabs as its hint.

### Changed

- **`flui-widgets`**: `Localizations::new(locale, child)` takes no delegate; `delegates` adds
  them. `Localizations` is a stateful view, and it gives its subtree the direction of its
  locale. `RegionalFormats` and `NumberingSystem` are `Copy` (`flui-platform`).
- **`flui-runtime`**: a `FLUI_APP_LANGUAGES` in another spelling (`DE`, `de_AT`, a space after a
  comma) declares no language; before, it was split as it came.
- **`flui-widgets`**: `SceneRules::words` takes the `Messages` of the scene's scope, and a viewer's
  percentage is the message `percent` (`BREAKING`).

### Removed

- **`flui-widgets`**: `WidgetsLocalizations`, `BoxedWidgetsLocalizations`,
  `DefaultWidgetsLocalizations`, `DefaultWidgetsLocalizationsDelegate`,
  `GlobalWidgetsLocalizations` and `GlobalWidgetsLocalizationsDelegate` (`BREAKING`): read
  `WidgetsMessages` instead, and bind a pack for another language. `flui-material`'s strings are
  `WidgetsMessages` too.
