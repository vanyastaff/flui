//! The page a web build serves, written whole on every build (ADR-0255
//! decision 16): a mount point and a loader. The page holds no canvas; the
//! host makes its own root in the body when the module starts. It asks to
//! cover the whole display (`viewport-fit=cover`), so the host reads the
//! safe area from `env(safe-area-inset-*)`, and for the system's text scale
//! (`text-scale`), which the host then reads as a preference and a browser no
//! longer applies as page zoom; its `<base href>` resolves the
//! module, the stylesheet and the manifest from the deployment's base path
//! whatever address the page is served at, so an application can be hosted
//! under a sub-path and answer a deep link with the same page (which
//! `flui run`'s server does, `serve.rs`).
//!
//! The page holds no inline script and no inline style: it links
//! [`STYLESHEET`] and loads [`BOOTSTRAP`], both in the build's bundle, so it runs
//! under a Content Security Policy of `script-src 'self'; style-src 'self'`.
//!
//! A project that needs its own page names a template (`[web] page` in
//! `flui.toml`): the build substitutes the placeholders of [`Placeholder`]
//! into it and refuses a template without the module's placeholder.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::build::app_icon::IconSide;
use crate::build::web_bundle::BundleDir;
use crate::launch_color::{LaunchColor, OpaqueColor};

/// The path a web build is served from: absolute, starting and ending with
/// `/` (`/`, `/apps/demo/`), each segment between non-empty, not `.` or
/// `..`, and made of the characters a URL path carries unescaped
/// (`A-Z a-z 0-9 - . _ ~`). So it cannot name another site (`//host/`),
/// climb out of one (`/../`), or carry an escape a server decodes into one.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) struct BaseHref(String);

/// Why a base path was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum InvalidBaseHref {
    /// It does not start and end with `/`.
    #[error("`{0}` must start and end with `/` (`/`, `/apps/demo/`)")]
    NotADirectory(String),
    /// A segment is empty (`//`, which a browser reads as another site) or
    /// a dot segment (`.`, `..`).
    #[error("`{0}` has an empty, `.` or `..` segment")]
    Segment(String),
    /// It holds a character other than `A-Z a-z 0-9 - . _ ~` and `/`: a
    /// space, a quote, a query, a fragment, a backslash, an escape (`%`) or a
    /// control character.
    #[error("`{0}` holds a character a base path cannot (only `A-Z a-z 0-9 - . _ ~` and `/`)")]
    Character(String),
}

impl BaseHref {
    /// The site's root.
    pub(crate) fn root() -> Self {
        Self("/".to_owned())
    }

    /// `path` as a base path.
    ///
    /// # Errors
    /// [`InvalidBaseHref`] when `path` does not start and end with `/`, has
    /// an empty or dot segment, or holds a character a base path cannot.
    pub(crate) fn try_new(path: impl Into<String>) -> Result<Self, InvalidBaseHref> {
        let path = path.into();
        if !path.starts_with('/') || !path.ends_with('/') {
            return Err(InvalidBaseHref::NotADirectory(path));
        }
        let unescaped = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_' | '~');
        if !path.chars().all(|c| c == '/' || unescaped(c)) {
            return Err(InvalidBaseHref::Character(path));
        }
        if path.len() > 1
            && path[1..path.len() - 1]
                .split('/')
                .any(|segment| matches!(segment, "" | "." | ".."))
        {
            return Err(InvalidBaseHref::Segment(path));
        }
        Ok(Self(path))
    }

    /// The path, starting and ending with `/`.
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl Default for BaseHref {
    fn default() -> Self {
        Self::root()
    }
}

impl TryFrom<String> for BaseHref {
    type Error = InvalidBaseHref;

    fn try_from(path: String) -> Result<Self, Self::Error> {
        Self::try_new(path)
    }
}

impl From<BaseHref> for String {
    fn from(base: BaseHref) -> Self {
        base.0
    }
}

impl fmt::Display for BaseHref {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The directory, relative to the page's base, that holds the build's
/// content-addressed bundle (`web_bundle`).
pub(crate) const PKG_DIR: &str = "pkg";
/// The module's name: `wasm-bindgen --out-name` writes `<OUT_NAME>.js` into
/// the bundle.
pub(crate) const OUT_NAME: &str = "app";
/// The web app manifest the page links, relative to its base.
pub(crate) const MANIFEST: &str = "manifest.json";
/// The module the page loads from the bundle, which starts the application.
pub(crate) const BOOTSTRAP: &str = "flui.js";
/// The stylesheet the page links from the bundle.
pub(crate) const STYLESHEET: &str = "flui.css";

/// The CSS named colours (CSS Color Module Level 4, §6.1), sorted.
const CSS_COLOUR_NAMES: [&str; 148] = [
    "aliceblue",
    "antiquewhite",
    "aqua",
    "aquamarine",
    "azure",
    "beige",
    "bisque",
    "black",
    "blanchedalmond",
    "blue",
    "blueviolet",
    "brown",
    "burlywood",
    "cadetblue",
    "chartreuse",
    "chocolate",
    "coral",
    "cornflowerblue",
    "cornsilk",
    "crimson",
    "cyan",
    "darkblue",
    "darkcyan",
    "darkgoldenrod",
    "darkgray",
    "darkgreen",
    "darkgrey",
    "darkkhaki",
    "darkmagenta",
    "darkolivegreen",
    "darkorange",
    "darkorchid",
    "darkred",
    "darksalmon",
    "darkseagreen",
    "darkslateblue",
    "darkslategray",
    "darkslategrey",
    "darkturquoise",
    "darkviolet",
    "deeppink",
    "deepskyblue",
    "dimgray",
    "dimgrey",
    "dodgerblue",
    "firebrick",
    "floralwhite",
    "forestgreen",
    "fuchsia",
    "gainsboro",
    "ghostwhite",
    "gold",
    "goldenrod",
    "gray",
    "green",
    "greenyellow",
    "grey",
    "honeydew",
    "hotpink",
    "indianred",
    "indigo",
    "ivory",
    "khaki",
    "lavender",
    "lavenderblush",
    "lawngreen",
    "lemonchiffon",
    "lightblue",
    "lightcoral",
    "lightcyan",
    "lightgoldenrodyellow",
    "lightgray",
    "lightgreen",
    "lightgrey",
    "lightpink",
    "lightsalmon",
    "lightseagreen",
    "lightskyblue",
    "lightslategray",
    "lightslategrey",
    "lightsteelblue",
    "lightyellow",
    "lime",
    "limegreen",
    "linen",
    "magenta",
    "maroon",
    "mediumaquamarine",
    "mediumblue",
    "mediumorchid",
    "mediumpurple",
    "mediumseagreen",
    "mediumslateblue",
    "mediumspringgreen",
    "mediumturquoise",
    "mediumvioletred",
    "midnightblue",
    "mintcream",
    "mistyrose",
    "moccasin",
    "navajowhite",
    "navy",
    "oldlace",
    "olive",
    "olivedrab",
    "orange",
    "orangered",
    "orchid",
    "palegoldenrod",
    "palegreen",
    "paleturquoise",
    "palevioletred",
    "papayawhip",
    "peachpuff",
    "peru",
    "pink",
    "plum",
    "powderblue",
    "purple",
    "rebeccapurple",
    "red",
    "rosybrown",
    "royalblue",
    "saddlebrown",
    "salmon",
    "sandybrown",
    "seagreen",
    "seashell",
    "sienna",
    "silver",
    "skyblue",
    "slateblue",
    "slategray",
    "slategrey",
    "snow",
    "springgreen",
    "steelblue",
    "tan",
    "teal",
    "thistle",
    "tomato",
    "turquoise",
    "violet",
    "wheat",
    "white",
    "whitesmoke",
    "yellow",
    "yellowgreen",
];

/// A colour for the browser's chrome (`theme-color`, the manifest's
/// `theme_color`): a hex colour (`#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`)
/// or a CSS named colour ([`CSS_COLOUR_NAMES`]), checked when `flui.toml`
/// loads; functional notations (`rgb()`, `hsl()`) are refused, which a
/// manifest's consumers do not all read.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) struct ThemeColor(String);

/// Why a theme colour was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "`[web] theme_color = \"{0}\"` is not a hex colour (`#1a73e8`) or a CSS colour name (`teal`)"
)]
pub(crate) struct InvalidThemeColor(String);

impl ThemeColor {
    /// `colour` as a theme colour.
    ///
    /// # Errors
    /// [`InvalidThemeColor`] when it is neither a hex colour nor a name.
    pub(crate) fn try_new(colour: impl Into<String>) -> Result<Self, InvalidThemeColor> {
        let colour = colour.into();
        let hex = colour.strip_prefix('#').is_some_and(|digits| {
            matches!(digits.len(), 3 | 4 | 6 | 8) && digits.bytes().all(|b| b.is_ascii_hexdigit())
        });
        let named = CSS_COLOUR_NAMES
            .binary_search(&colour.to_ascii_lowercase().as_str())
            .is_ok();
        if hex || named {
            Ok(Self(colour))
        } else {
            Err(InvalidThemeColor(colour))
        }
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ThemeColor {
    type Error = InvalidThemeColor;

    fn try_from(colour: String) -> Result<Self, Self::Error> {
        Self::try_new(colour)
    }
}

impl From<ThemeColor> for String {
    fn from(colour: ThemeColor) -> Self {
        colour.0
    }
}

/// What a web build states about the application in its page and manifest:
/// `flui.toml`'s `[app] name` and its `[web]` table.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub(crate) struct WebPage {
    /// The application's name; `None` leaves it to the package the build
    /// compiled.
    pub(crate) title: Option<String>,
    /// The language the application falls back to, the first of
    /// `[app] languages`; English when it declares none.
    pub(crate) language: Option<crate::languages::Language>,
    /// `[app] orientation`, which an installed page keeps to on a phone.
    pub(crate) orientation: Option<crate::orientation::AppOrientation>,
    /// The colour behind it until its first frame (`[app] launch_color`).
    pub(crate) launch_color: Option<crate::launch_color::LaunchColor>,
    /// `[web] description`.
    pub(crate) description: Option<String>,
    /// `[web] theme_color`.
    pub(crate) theme_color: Option<ThemeColor>,
    /// `[web] base_href`.
    pub(crate) base_href: BaseHref,
    /// `[app] icon`, relative to the `flui.toml`.
    pub(crate) icon: Option<std::path::PathBuf>,
    /// `[web] page`: the project's page template, relative to the project.
    pub(crate) template: Option<std::path::PathBuf>,
    /// The directory of the `flui.toml` this was read from, which `template`,
    /// a kept page and the project's manifest are resolved against; `None`
    /// for a build with no `flui.toml`.
    pub(crate) project: Option<std::path::PathBuf>,
}

/// A placeholder a project's page template holds, which the build replaces
/// in one pass, never inside text it inserted: an element the page needs, or
/// one of `flui.toml`'s values, escaped for HTML text and attribute values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Placeholder {
    /// `{{flui_base}}`: the `<base href>`.
    Base,
    /// `{{flui_manifest}}`: the manifest link.
    Manifest,
    /// `{{flui_icons}}`: the links of the tab's icon and of the one iOS puts on
    /// the home screen, empty without `[app] icon`.
    Icons,
    /// `{{flui_stylesheet}}`: the stylesheet link.
    Stylesheet,
    /// `{{flui_module}}`: the script that starts the application, with what it
    /// loads announced to the browser. A template
    /// without it is refused; the build checks that it is there, not that it
    /// is where a script runs (inside a comment, the application never
    /// starts).
    Module,
    /// `{{flui_title}}`: the application's name.
    Title,
    /// `{{flui_description}}`: `[web] description`, empty when absent.
    Description,
    /// `{{flui_theme_color}}`: `[web] theme_color`, empty when absent.
    ThemeColor,
}

impl Placeholder {
    const ALL: [Self; 8] = [
        Self::Base,
        Self::Manifest,
        Self::Icons,
        Self::Stylesheet,
        Self::Module,
        Self::Title,
        Self::Description,
        Self::ThemeColor,
    ];

    /// The text the template holds.
    pub(crate) const fn token(self) -> &'static str {
        match self {
            Self::Base => "{{flui_base}}",
            Self::Manifest => "{{flui_manifest}}",
            Self::Icons => "{{flui_icons}}",
            Self::Stylesheet => "{{flui_stylesheet}}",
            Self::Module => "{{flui_module}}",
            Self::Title => "{{flui_title}}",
            Self::Description => "{{flui_description}}",
            Self::ThemeColor => "{{flui_theme_color}}",
        }
    }

    /// What the build puts in its place for the application named `title`.
    fn value(self, title: &str, page: &WebPage, bundle: &BundleDir) -> String {
        match self {
            Self::Base => format!(r#"<base href="{}">"#, page.base_href),
            Self::Manifest => format!(r#"<link rel="manifest" href="{MANIFEST}">"#),
            Self::Icons if page.icon.is_some() => icon_links(),
            Self::Icons => String::new(),
            Self::Stylesheet => format!(
                r#"<link rel="stylesheet" href="{}">"#,
                bundle.file(STYLESHEET)
            ),
            // The module and its code are asked for as the page is read, not
            // one after the other once each has arrived: the code is fetched as
            // `wasm-bindgen`'s module fetches it, so the browser takes the copy
            // on its way.
            Self::Module => format!(
                "<link rel=\"modulepreload\" href=\"{module}\">\n    \
                 <link rel=\"preload\" href=\"{code}\" as=\"fetch\" type=\"application/wasm\" crossorigin>\n    \
                 <script type=\"module\" src=\"{bootstrap}\"></script>",
                module = bundle.file(&format!("{OUT_NAME}.js")),
                code = bundle.file(&format!("{OUT_NAME}_bg.wasm")),
                bootstrap = bundle.file(BOOTSTRAP),
            ),
            Self::Title => escape(title),
            Self::Description => escape(page.description.as_deref().unwrap_or_default()),
            Self::ThemeColor => escape(page.theme_color.as_ref().map_or("", ThemeColor::as_str)),
        }
    }
}

/// Why a project's page template was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum InvalidTemplate {
    /// It has no `{{flui_module}}`, so the page would never start the
    /// application.
    #[error("the page template has no `{{{{flui_module}}}}`, so it would never start the app")]
    NoModule,
}

/// Whether `template` can be a page: it has to start the application.
///
/// # Errors
/// [`InvalidTemplate::NoModule`] when the template has no
/// `{{flui_module}}`.
pub(crate) fn check_template(template: &str) -> Result<(), InvalidTemplate> {
    if template.contains(Placeholder::Module.token()) {
        Ok(())
    } else {
        Err(InvalidTemplate::NoModule)
    }
}

/// The page `template` makes for the application named `title` whose code is
/// in `bundle`: each placeholder replaced in one pass, left to right, never
/// inside a value it put in, so a value that holds a placeholder's text stays
/// text.
///
/// # Errors
/// [`InvalidTemplate::NoModule`] when the template has no
/// `{{flui_module}}`.
pub(crate) fn render_template(
    template: &str,
    title: &str,
    page: &WebPage,
    bundle: &BundleDir,
) -> Result<String, InvalidTemplate> {
    check_template(template)?;
    let mut page_text = String::with_capacity(template.len() + 256);
    let mut rest = template;
    while let Some(start) = rest.find("{{flui_") {
        let (before, from) = rest.split_at(start);
        page_text.push_str(before);
        if let Some(placeholder) = Placeholder::ALL
            .into_iter()
            .find(|placeholder| from.starts_with(placeholder.token()))
        {
            page_text.push_str(&placeholder.value(title, page, bundle));
            rest = &from[placeholder.token().len()..];
        } else {
            // Not a placeholder: kept as written.
            page_text.push_str("{{flui_");
            rest = &from["{{flui_".len()..];
        }
    }
    page_text.push_str(rest);
    Ok(page_text)
}

/// The page of the application named `title`, from `page`'s description,
/// theme colour and base path, whose code is in `bundle`: the fixed
/// skeleton's placeholders replaced in
/// one pass ([`render_template`]).
#[must_use]
pub(crate) fn render(title: &str, page: &WebPage, bundle: &BundleDir) -> String {
    let description = if page.description.is_some() {
        "\n    <meta name=\"description\" content=\"{{flui_description}}\">"
    } else {
        ""
    };
    let theme = if page.theme_color.is_some() {
        "\n    <meta name=\"theme-color\" content=\"{{flui_theme_color}}\">"
    } else {
        ""
    };
    let icons = if page.icon.is_some() {
        "\n    {{flui_icons}}"
    } else {
        ""
    };
    let language = page
        .language
        .as_ref()
        .map_or("en", |language| language.as_str());
    let skeleton = format!(
        r#"<!DOCTYPE html>
<!-- Written by `flui build` on every build; edits here are lost. -->
<html lang="{language}">
<head>
    <meta charset="UTF-8">
    {{{{flui_base}}}}
    <meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover">
    <meta name="text-scale" content="scale">
    <meta name="mobile-web-app-capable" content="yes">
    <meta name="apple-mobile-web-app-title" content="{{{{flui_title}}}}">
    <meta name="apple-mobile-web-app-status-bar-style" content="black-translucent">{description}{theme}
    <title>{{{{flui_title}}}}</title>
    {{{{flui_manifest}}}}{icons}
    {{{{flui_stylesheet}}}}
</head>
<body>
    {{{{flui_module}}}}
</body>
</html>
"#
    );
    render_template(&skeleton, title, page, bundle)
        .expect("BUG: the generated page holds the module's placeholder")
}

/// The module the page loads, which starts the application: `flui.js`, whose
/// header says what it tells the page.
pub(crate) const BOOTSTRAP_SCRIPT: &str = include_str!("../../templates/web/flui.js");

/// The page's stylesheet, `flui.css`.
const STYLES: &str = include_str!("../../templates/web/flui.css");

/// The stylesheet of `page`: the browser shows its launch colour until the
/// first frame, and what the page says while it loads is dark or light as
/// that colour needs, whatever the mode.
pub(crate) fn stylesheet(page: &WebPage) -> String {
    let Some(LaunchColor { light, dark }) = page.launch_color else {
        return STYLES.to_owned();
    };
    let root = |color: OpaqueColor| {
        let scheme = if color.is_dark() { "dark" } else { "light" };
        format!(":root {{ color-scheme: {scheme}; background: {color}; }}")
    };
    format!(
        "{STYLES}\n/* `[app] launch_color` of flui.toml. */\n{}\n@media (prefers-color-scheme: dark) {{ {} }}\n",
        root(light),
        root(dark)
    )
}

/// Where the page's base holds the icons made from `[app] icon`, beside those
/// the project keeps in `platforms/web/icons`, which win over them.
pub(crate) const ICONS_DIR: &str = "icons";

/// The side of the icon in a tab, and of the one on the home screen of an
/// iPhone ([Apple](https://developer.apple.com/design/human-interface-guidelines/app-icons)),
/// which reads no manifest's.
const TAB_ICON: IconSide = IconSide::new(48);
const APPLE_ICON: IconSide = IconSide::new(180);
/// The sides a browser asks of a page it offers to install
/// ([criteria](https://web.dev/articles/install-criteria)).
const INSTALLED_ICONS: [IconSide; 2] = [IconSide::new(192), IconSide::new(512)];

/// The icons a web build makes of `[app] icon`.
pub(crate) fn icon_sides() -> impl Iterator<Item = IconSide> {
    [TAB_ICON, APPLE_ICON].into_iter().chain(INSTALLED_ICONS)
}

/// The file of the icon of `side`, relative to the page's base.
pub(crate) fn icon_file(side: IconSide) -> String {
    format!("{ICONS_DIR}/app-{}.png", side.pixels())
}

fn icon_links() -> String {
    format!(
        "<link rel=\"icon\" type=\"image/png\" sizes=\"{0}x{0}\" href=\"{1}\">\n    \
         <link rel=\"apple-touch-icon\" href=\"{2}\">",
        TAB_ICON.pixels(),
        icon_file(TAB_ICON),
        icon_file(APPLE_ICON),
    )
}

/// The manifest's `icons`. The picture fills its square and has no
/// transparent corner, so a system may cut its own shape out of the same file
/// it shows whole (`maskable`).
pub(crate) fn manifest_icons() -> serde_json::Value {
    let icons = INSTALLED_ICONS.into_iter().flat_map(|side| {
        ["any", "maskable"].map(|purpose| {
            serde_json::json!({
                "src": icon_file(side),
                "sizes": format!("{0}x{0}", side.pixels()),
                "type": "image/png",
                "purpose": purpose,
            })
        })
    });
    icons.collect()
}

/// The web app manifest of the application named `name`, with `page`'s
/// description and theme colour: what a build writes when the project keeps
/// none.
#[must_use]
pub(crate) fn manifest(name: &str, page: &WebPage) -> String {
    // A manifest has one colour for both modes.
    let light = page
        .launch_color
        .map_or_else(|| "#FFFFFF".to_owned(), |launch| launch.light.to_string());
    let mut manifest = serde_json::json!({
        "name": name,
        "short_name": name,
        "start_url": ".",
        "display": "standalone",
        "background_color": light,
        "theme_color": page.theme_color.as_ref().map_or(light.as_str(), ThemeColor::as_str),
    });
    if let Some(description) = &page.description {
        manifest["description"] = serde_json::Value::from(description.as_str());
    }
    if let Some(language) = &page.language {
        manifest["lang"] = serde_json::Value::from(language.as_str());
    }
    if page.icon.is_some() {
        manifest["icons"] = manifest_icons();
    }
    if let Some(orientation) = page.orientation {
        manifest["orientation"] = serde_json::Value::from(orientation.web());
    }
    pretty(&manifest)
}

/// Why the icons could not go into the manifest a project keeps.
#[derive(Debug, thiserror::Error)]
pub(crate) enum InvalidManifest {
    #[error("it is not JSON: {0}")]
    NotJson(#[from] serde_json::Error),
    #[error("it is not a JSON object, which a web app manifest is")]
    NotAnObject,
}

/// The manifest a project `kept`, with the icons of `[app] icon` where it
/// names none of its own; as it was where it does.
///
/// # Errors
/// [`InvalidManifest`] for a text no browser takes as a manifest.
pub(crate) fn manifest_with_icons(kept: &str) -> Result<String, InvalidManifest> {
    let serde_json::Value::Object(mut manifest) = serde_json::from_str(kept)? else {
        return Err(InvalidManifest::NotAnObject);
    };
    if manifest.contains_key("icons") {
        return Ok(kept.to_owned());
    }
    manifest.insert("icons".to_owned(), manifest_icons());
    Ok(pretty(&manifest.into()))
}

/// `manifest` as the file a browser reads.
fn pretty(manifest: &serde_json::Value) -> String {
    let mut text = serde_json::to_string_pretty(manifest).expect("BUG: a JSON value serializes");
    text.push('\n');
    text
}

/// `text` as HTML text or a double-quoted attribute value.
fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            c => escaped.push(c),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bundle() -> BundleDir {
        BundleDir::fixed("0123456789abcdef")
    }

    fn page(base: &str) -> WebPage {
        WebPage {
            base_href: BaseHref::try_new(base).expect("a base path"),
            ..WebPage::default()
        }
    }

    fn portuguese() -> crate::languages::Language {
        let languages = crate::languages::Languages::try_from(vec!["pt-BR".to_owned()]);
        languages.expect("a language").fallback().clone()
    }

    #[test]
    fn the_page_matches_its_golden() {
        insta::assert_snapshot!(render("Demo", &page("/"), &bundle()));
    }

    /// The page names its base, covers the display, links the manifest and
    /// the stylesheet and loads the bootstrap module relative to the base,
    /// holds no canvas, no inline script and no inline style, and escapes
    /// the application's name, description and theme colour.
    #[test]
    fn the_page_is_a_mount_point_and_a_loader_with_nothing_inline() {
        let mut described = page("/apps/demo/");
        described.description = Some("Cats & \"dogs\"".to_owned());
        described.theme_color = Some(ThemeColor::try_new("#1a73e8").expect("a colour"));
        described.language = Some(portuguese());
        let html = render("Tom & \"Jerry\" <3", &described, &bundle());
        for (part, what) in [
            (r#"<html lang="pt-BR">"#, "the language"),
            (r#"<base href="/apps/demo/">"#, "the base"),
            (
                "viewport-fit=cover",
                "the display covered, so the safe area reads",
            ),
            (
                r#"<meta name="text-scale" content="scale">"#,
                "the text scale asked for, so the host reads the system's",
            ),
            (
                r#"<link rel="manifest" href="manifest.json">"#,
                "the manifest",
            ),
            (
                r#"<link rel="stylesheet" href="pkg/0123456789abcdef/flui.css">"#,
                "the stylesheet",
            ),
            (
                r#"<script type="module" src="pkg/0123456789abcdef/flui.js"></script>"#,
                "the module",
            ),
            (
                "<title>Tom &amp; &quot;Jerry&quot; &lt;3</title>",
                "the escaped name",
            ),
            (
                r#"<meta name="description" content="Cats &amp; &quot;dogs&quot;">"#,
                "the escaped description",
            ),
            (
                r##"<meta name="theme-color" content="#1a73e8">"##,
                "the theme colour",
            ),
        ] {
            assert!(html.contains(part), "{what}: {html}");
        }
        assert!(!html.contains("<canvas"), "the host makes its own root");
        assert!(!html.contains("<style"), "no inline style");
        assert!(
            !html.contains("<script>") && !html.contains("<script type=\"module\">"),
            "no inline script"
        );
        assert!(BOOTSTRAP_SCRIPT.contains("import('./app.js')"));
        assert!(STYLES.contains("overscroll-behavior: none"));
    }

    #[test]
    fn a_template_gets_each_placeholder_and_needs_the_module() {
        let template = "<head>{{flui_base}}{{flui_manifest}}{{flui_icons}}{{flui_stylesheet}}\
                        <title>{{flui_title}}</title>{{flui_other}}</head>\
                        <body data-d=\"{{flui_description}}\" data-t=\"{{flui_theme_color}}\">\
                        {{flui_module}}</body>";
        let mut described = page("/x/");
        described.description = Some("A <b>".to_owned());
        described.theme_color = Some(ThemeColor::try_new("teal").expect("a colour"));
        described.icon = Some("icon.png".into());
        let html = render_template(template, "T&T", &described, &bundle()).expect("a template");
        assert_eq!(
            html,
            "<head><base href=\"/x/\"><link rel=\"manifest\" href=\"manifest.json\">\
             <link rel=\"icon\" type=\"image/png\" sizes=\"48x48\" href=\"icons/app-48.png\">\n    \
             <link rel=\"apple-touch-icon\" href=\"icons/app-180.png\">\
             <link rel=\"stylesheet\" href=\"pkg/0123456789abcdef/flui.css\"><title>T&amp;T</title>{{flui_other}}</head>\
             <body data-d=\"A &lt;b&gt;\" data-t=\"teal\">\
             <link rel=\"modulepreload\" href=\"pkg/0123456789abcdef/app.js\">\n    \
             <link rel=\"preload\" href=\"pkg/0123456789abcdef/app_bg.wasm\" as=\"fetch\" type=\"application/wasm\" crossorigin>\n    \
             <script type=\"module\" src=\"pkg/0123456789abcdef/flui.js\"></script></body>"
        );
        assert_eq!(
            render_template("<body></body>", "T", &described, &bundle()),
            Err(InvalidTemplate::NoModule)
        );
    }

    /// A value of `flui.toml` that holds a placeholder's text stays text: the
    /// page has its one module script and nothing breaks out of an attribute.
    #[test]
    fn a_value_holding_a_placeholder_stays_text() {
        for placeholder in Placeholder::ALL {
            let token = placeholder.token();
            let mut described = page("/");
            described.description = Some(token.to_owned());
            let html = render(token, &described, &bundle());
            assert_eq!(
                html.matches("<script").count(),
                1,
                "{token} in the name and description: {html}"
            );
            assert_eq!(html.matches("<base ").count(), 1, "{token}: {html}");
            assert!(
                html.contains(&format!("content=\"{token}\"")),
                "{token} as text: {html}"
            );
        }
    }

    #[test]
    fn a_theme_colour_is_a_hex_colour_or_a_name() {
        for accepted in [
            "#fff",
            "#ffff",
            "#1a73e8",
            "#1a73e8cc",
            "teal",
            "RebeccaPurple",
        ] {
            assert!(ThemeColor::try_new(accepted).is_ok(), "{accepted}");
        }
        for refused in [
            "",
            "#",
            "#12",
            "#12345",
            "#ggg",
            "1a73e8",
            "red;",
            "rgb(1,2,3)",
            "#123\">",
            "a b",
            "javascript",
            "hsl(1,1%,1%)",
            "notacolour",
        ] {
            assert!(ThemeColor::try_new(refused).is_err(), "{refused:?}");
        }
        assert!(
            CSS_COLOUR_NAMES.windows(2).all(|pair| pair[0] < pair[1]),
            "the names are sorted, as the search needs"
        );
    }

    #[test]
    fn a_base_path_is_an_absolute_path_of_plain_segments() {
        for accepted in ["/", "/apps/demo/", "/a-b_c.d~e/", "/v1.2/"] {
            assert_eq!(
                BaseHref::try_new(accepted).map(|base| base.to_string()),
                Ok(accepted.to_owned())
            );
        }
        // Each refused path and the variant its refusal is.
        let cases = [
            ("", "NotADirectory"),
            ("apps/", "NotADirectory"),
            ("/apps", "NotADirectory"),
            ("https://evil.example/", "NotADirectory"),
            ("//evil.example/", "Segment"),
            ("//", "Segment"),
            ("/../", "Segment"),
            ("/./", "Segment"),
            ("/a/../b/", "Segment"),
            ("/a//b/", "Segment"),
            ("/%2e%2e/", "Character"),
            ("/a%2fb/", "Character"),
            ("/a%5Cb/", "Character"),
            ("/a\\b/", "Character"),
            ("/a b/", "Character"),
            ("/a\"/", "Character"),
            ("/<x>/", "Character"),
            ("/a?b/", "Character"),
            ("/a#b/", "Character"),
            ("/a\n/", "Character"),
        ];
        for (refused, variant) in cases {
            let error = BaseHref::try_new(refused).expect_err(refused);
            assert!(
                format!("{error:?}").starts_with(variant),
                "{refused:?}: {error:?}"
            );
        }
    }

    #[test]
    fn the_manifest_names_the_application_and_escapes_what_it_is_given() {
        let mut described = page("/");
        described.description = Some("A \"quoted\" app".to_owned());
        described.theme_color = Some(ThemeColor::try_new("#123456").expect("a colour"));
        described.language = Some(portuguese());
        let manifest: serde_json::Value =
            serde_json::from_str(&manifest("Demo \"x\"", &described)).expect("JSON");
        assert_eq!(manifest["name"], "Demo \"x\"");
        assert_eq!(manifest["description"], "A \"quoted\" app");
        assert_eq!(manifest["theme_color"], "#123456");
        assert_eq!(manifest["lang"], "pt-BR");
        assert_eq!(manifest["start_url"], ".");
        assert_eq!(manifest.get("orientation"), None, "it turns freely");
    }

    /// What the page and the manifest name of `[app] icon` is what a build
    /// makes of it; without one they name no icon, so no request finds nothing.
    #[test]
    fn every_icon_the_page_names_is_made() {
        let mut pictured = page("/");
        pictured.icon = Some("icon.png".into());
        let html = render("Demo", &pictured, &bundle());
        let text = manifest("Demo", &pictured);
        let parsed: serde_json::Value = serde_json::from_str(&text).expect("JSON");
        let listed: Vec<_> = parsed["icons"]
            .as_array()
            .expect("icons")
            .iter()
            .map(|icon| {
                ["src", "sizes", "purpose"].map(|key| icon[key].as_str().expect(key).to_owned())
            })
            .collect();
        assert_eq!(
            listed,
            [
                ["icons/app-192.png", "192x192", "any"],
                ["icons/app-192.png", "192x192", "maskable"],
                ["icons/app-512.png", "512x512", "any"],
                ["icons/app-512.png", "512x512", "maskable"],
            ]
        );
        let made: Vec<String> = icon_sides().map(icon_file).collect();
        for file in &made {
            assert!(
                html.contains(file.as_str()) || text.contains(file.as_str()),
                "{file}"
            );
        }
        assert_eq!(
            made.len(),
            4,
            "a tab, an iPhone, and the two of an installed page"
        );

        for bare in [
            render("Demo", &page("/"), &bundle()),
            manifest("Demo", &page("/")),
        ] {
            assert!(!bare.contains("icon"), "{bare}");
        }
    }

    /// A manifest the project keeps gets the icons it lacks and nothing else;
    /// one that names its own stays as written, and what is no manifest is
    /// refused.
    #[test]
    fn a_kept_manifest_gets_only_the_icons_it_lacks() {
        let given = manifest_with_icons("{ \"name\": \"Mine\" }").expect("an object");
        let given: serde_json::Value = serde_json::from_str(&given).expect("JSON");
        assert_eq!(
            given,
            serde_json::json!({ "name": "Mine", "icons": manifest_icons() })
        );
        let own = "{\"icons\": []}";
        assert_eq!(manifest_with_icons(own).expect("an object"), own);
        for refused in ["", "{", "[]"] {
            assert!(manifest_with_icons(refused).is_err(), "{refused:?}");
        }
    }

    /// The browser shows the launch colour of its mode, with text that reads on
    /// it: a light mode that starts dark writes in white. An installed page
    /// starts on it too, and a page without one is as it was.
    #[test]
    fn the_page_shows_its_launch_colour_before_the_first_frame() {
        let plain = page("/");
        assert_eq!(stylesheet(&plain), STYLES);

        let each = crate::launch_color::sample();
        let mut coloured = page("/");
        coloured.launch_color = Some(each);
        let light = ":root { color-scheme: light; background: #faf7f2; }";
        let dark = ":root { color-scheme: dark; background: #0b1220; }";
        let in_dark_mode = format!("@media (prefers-color-scheme: dark) {{ {dark} }}");
        let styles = stylesheet(&coloured);
        assert!(styles.starts_with(STYLES), "after the rules it overrides");
        assert!(
            styles.ends_with(&format!("\n{light}\n{in_dark_mode}\n")),
            "{styles}"
        );

        coloured.theme_color = None;
        let stated: serde_json::Value =
            serde_json::from_str(&manifest("Demo", &coloured)).expect("JSON");
        assert_eq!(stated["background_color"], "#faf7f2");
        assert_eq!(stated["theme_color"], "#faf7f2");

        coloured.launch_color = Some(LaunchColor {
            light: each.dark,
            ..each
        });
        assert!(stylesheet(&coloured).contains(&format!("\n{dark}\n@media")));
    }

    #[test]
    fn the_manifest_names_the_way_up_an_installed_page_keeps() {
        use crate::orientation::AppOrientation;

        for (orientation, word) in [
            (AppOrientation::Portrait, "portrait"),
            (AppOrientation::Landscape, "landscape"),
        ] {
            let mut turned = page("/");
            turned.orientation = Some(orientation);
            let manifest: serde_json::Value =
                serde_json::from_str(&manifest("Demo", &turned)).expect("JSON");
            assert_eq!(manifest["orientation"], word);
        }
    }
}
