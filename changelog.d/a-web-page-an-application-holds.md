### Added

- **`flui-widgets`**: `WebPage` is a web page the application holds and `WebView` shows it, in any window: a page taken off the screen for
  another tab is the same page when it is shown again, where the system's engine can keep it. What the engine tells of the page (its title,
  its address, whether it came) is a signal each. The page may do nothing nobody named: it stays in the origins the application asked for,
  a link the user presses to another one opens in the user's browser, and only an origin that `WebPageRules::hears` names speaks to
  `WebPage::on_message` ([ADR-0597](/docs/adr/ADR-0597-a-web-page-is-an-object-the-application-holds-and-does-nothing-nobody-named.md)).
- **`flui-platform`**: `web_page` holds the rules and the life of such a page, the same on every system, and what an engine of the
  system implements (`WebPageEngine`); `testing::ScriptedEngine` plays one in a test.
- **`flui-webview`**: the capability crate of the system's engines, behind the feature `web-page` of `flui` (`flui add web-page`). On
  Windows it is Edge's WebView2, with its own windows, downloads, printing, dialogs and permissions off, and its cookies in the
  application's folder. On the Web it is an `iframe`: it shows a page under `WebPageRules::anywhere` alone, since the browser asks nobody
  where it goes, and tells neither its title nor its address. On macOS and iOS it is `WKWebView`, under the same limits as on Windows;
  WebKit keeps no text in its history, so back leads past one.
