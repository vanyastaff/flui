//! `flui.toml`, the project file the CLI reads and `flui platform` edits.
//!
//! Only the keys a command consumes are modelled here, and they are the ones
//! the README documents. `flui platform` changes its one list in the text and
//! leaves the rest of the file as written:
//!
//! ```toml
//! [app]
//! name = "my_app"                  # a crate-like name, checked when the file loads
//! display_name = "My App"          # optional: the name the application is shown by
//! version = "0.1.0"
//! build = 12                       # optional: the store build number; a release of a pre-release needs it
//! id = "com.example.my_app"
//! icon = "assets/icon.png"         # optional: a 1024x1024 opaque PNG, which iOS and Linux show
//! launch_color = "#0b1220"         # optional: the colour until the first frame, on a phone and in a browser
//!
//! [build]
//! target_platforms = ["macos", "ios", "web"]
//!
//! # Optional: raise FLUI's floor for one environment (ADR-0244 §10).
//! [platforms.ios]
//! min = "16.4"
//!
//! # Optional: the certificate `flui build ios|macos` signs the bundle with
//! # (from the keychain, by its common name or SHA-1 hash; "-" signs ad hoc),
//! # its team, and the provisioning profiles that allow the entitlements.
//! [signing.apple]
//! identity = "Apple Development: Jane Doe (ABCDE12345)"
//! team = "ABCDE12345"
//! ios_profile = "signing/Notes.mobileprovision"
//! macos_profile = "signing/Notes.provisionprofile"
//!
//! # Optional: the key a release APK and app bundle are signed with; its passwords come from
//! # FLUI_ANDROID_KEYSTORE_PASSWORD (and FLUI_ANDROID_KEY_PASSWORD).
//! [signing.android]
//! keystore = "keys/upload.jks"
//! alias = "upload"
//!
//! # Optional: who publishes the MSIX package (`flui build windows --msix`),
//! # the subject of the certificate that signs it; without it the package is
//! # an unsigned test package. The key is a `.pfx` file, its password from
//! # FLUI_WINDOWS_CERTIFICATE_PASSWORD, or `thumbprint`, a certificate in the
//! # user's store; `timestamp_url` keeps the signature valid past the
//! # certificate's expiry.
//! [signing.windows]
//! publisher = "CN=Example Corp, O=Example Corp, C=US"
//! certificate = "keys/example.pfx"
//! timestamp_url = "http://timestamp.digicert.com"
//!
//! # Optional: the App Store Connect API key `flui upload ios` and `flui build
//! # macos --notarize` use; an individual key has no issuer.
//! [app_store]
//! key = "signing/AuthKey_2X9R4HXF34.p8"
//! key_id = "2X9R4HXF34"
//! issuer = "57246542-96fe-1a63-e053-0824d011072a"
//!
//! # Optional: the menu sections a Linux desktop lists the application under,
//! # and what a Flatpak asks of the sandbox beside a window and the GPU.
//! [linux]
//! categories = ["Office"]
//! flatpak_permissions = ["--share=network"]
//!
//! # Optional: the path a web build is served from, its page's `<base href>`.
//! [web]
//! base_href = "/apps/demo/"
//! description = "A FLUI application."
//! theme_color = "#1a73e8"
//! # page = "platforms/web/index.html"   # the project's own page template
//! ```
//!
//! An unknown table is ignored on load, and so is an unknown key of `[app]`,
//! `[build]`, `[signing]` and `[web]`; every other table refuses a key it does
//! not know, so a misspelt one is told. There is deliberately no global
//! (per-user) configuration file: the CLI keeps no state about the user and has
//! no telemetry to configure.

use crate::app_id::AppId;
use crate::build::android_signing::AndroidReleaseKey;
use crate::build::app_floor::{AppFloors, PlatformsConfig};
use crate::build::app_version::{AppVersion, BuildNumber};
use crate::build::msix::WindowsSigning;
use crate::build::web_page::{BaseHref, ThemeColor, WebPage};
use crate::error::{CliError, CliResult, ResultExt};
use crate::languages::Languages;
use crate::launch_color::LaunchColor;
use crate::orientation::AppOrientation;
use crate::project_names::{DisplayName, ProjectName};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// The contents of `flui.toml` at the project root.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct FluiConfig {
    /// Application metadata.
    pub(crate) app: AppConfig,
    /// Build configuration.
    #[serde(default)]
    pub(crate) build: BuildConfig,
    /// The application's floor per environment (ADR-0244 §10), when it
    /// raises FLUI's: `[platforms.<environment>] min`.
    #[serde(default, skip_serializing_if = "PlatformsConfig::is_empty")]
    pub(crate) platforms: PlatformsConfig,
    /// The keys a release package is signed with: `[signing.<environment>]`.
    #[serde(default, skip_serializing_if = "SigningConfig::is_empty")]
    pub(crate) signing: SigningConfig,
    /// What a web build's page states: `[web] base_href`.
    #[serde(default, skip_serializing_if = "WebConfig::is_default")]
    pub(crate) web: WebConfig,
    /// What a Linux desktop and a Flatpak sandbox are told: `[linux]`.
    #[serde(default, skip_serializing_if = "LinuxConfig::is_default")]
    pub(crate) linux: LinuxConfig,
    /// The files the application ships: `[assets] directories`.
    #[serde(default, skip_serializing_if = "AssetsConfig::is_empty")]
    pub(crate) assets: AssetsConfig,
    /// The API key an upload to App Store Connect and a notarisation are made
    /// with: `[app_store]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) app_store: Option<crate::app_store::Settings>,
}

/// `[assets]`: the directories whose files every package carries, each
/// read back by its path from the project root (ADR-0384 §3).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AssetsConfig {
    /// Directories relative to the project root (`assets`): every regular
    /// file under each, at any depth, is an asset keyed by its path from
    /// the root (`assets/images/logo.png`).
    #[serde(default)]
    pub(crate) directories: Vec<String>,
}

impl AssetsConfig {
    fn is_empty(&self) -> bool {
        self.directories.is_empty()
    }
}

/// `[signing]`: the key each environment's packages are signed
/// with, when the application names one.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub(crate) struct SigningConfig {
    /// `[signing.apple]`: the certificate, team and profiles an Apple
    /// bundle is signed with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) apple: Option<crate::build::apple_signing::Settings>,
    /// `[signing.android]`: the release key of the APK and the app bundle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) android: Option<AndroidReleaseKey>,
    /// `[signing.windows]`: the MSIX package's publisher and the certificate
    /// that signs it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) windows: Option<WindowsSigning>,
}

impl SigningConfig {
    fn is_empty(&self) -> bool {
        self.android.is_none() && self.apple.is_none() && self.windows.is_none()
    }
}

/// `[linux]`: what only a Linux package states of the application.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LinuxConfig {
    /// The menu sections the application is listed under.
    #[serde(default)]
    pub(crate) categories: crate::build::linux_categories::Categories,
    /// What the application asks of the Flatpak sandbox beside its window
    /// (`--share=network`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) flatpak_permissions: Vec<crate::build::linux_package::FlatpakPermission>,
}

impl LinuxConfig {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// The web build's page.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub(crate) struct WebConfig {
    /// The path the build is served from (`/apps/demo/`), which the page
    /// names as its `<base href>`; the site's root when absent.
    #[serde(default)]
    pub(crate) base_href: BaseHref,
    /// The page's `description` and the manifest's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) description: Option<String>,
    /// The browser chrome's colour (`theme-color`), a CSS colour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) theme_color: Option<ThemeColor>,
    /// The project's page template, relative to the project
    /// (`platforms/web/index.html`); the generated page when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) page: Option<std::path::PathBuf>,
}

impl WebConfig {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// What a web build of `project` describes (none: an in-repo example or a
/// plain package) states in its page and manifest.
#[must_use]
pub(crate) fn web_page(project: Option<&Project>) -> WebPage {
    project.map_or_else(WebPage::default, |Project { config, dir }| WebPage {
        title: Some(config.app.shown_name().to_owned()),
        language: config
            .app
            .languages
            .as_ref()
            .map(|languages| languages.fallback().clone()),
        orientation: config.app.orientation,
        launch_color: config.app.launch_color,
        description: config.web.description.clone(),
        theme_color: config.web.theme_color.clone(),
        base_href: config.web.base_href.clone(),
        icon: config.app.icon.clone(),
        template: config.web.page.clone(),
        project: Some(dir.clone()),
    })
}

impl FluiConfig {
    /// Load `flui.toml` from the current directory.
    pub(crate) fn load() -> CliResult<Self> {
        Self::load_from(Path::new("flui.toml"))
    }

    /// Load the file at `path`; a missing file means "not a FLUI project".
    pub(crate) fn load_from(path: &Path) -> CliResult<Self> {
        if !path.exists() {
            return Err(CliError::NotFluiProject {
                reason: format!("{} not found", path.display()),
            });
        }

        let content = read_bounded(path)?;

        if let Some(id) = legacy_organization_id(&content) {
            return Err(CliError::InvalidConfig {
                file: path.display().to_string(),
                reason: format!(
                    "`[app] organization` is replaced by the application identifier; write \
                     `id = \"{id}\"` in its place"
                ),
            });
        }
        if declares_worker_reload(&content) {
            return Err(CliError::InvalidConfig {
                file: path.display().to_string(),
                reason: WORKER_RELOAD_REMOVED.to_owned(),
            });
        }
        toml::from_str(&content).with_context(|| format!("failed to parse {}", path.display()))
    }

    /// The floors a build of this project uses: FLUI's, raised where
    /// `[platforms]` asks.
    ///
    /// # Errors
    /// [`CliError::AppFloor`] when a `min` is below FLUI's floor, is given
    /// for the web or Linux, or is not the value its environment takes.
    pub(crate) fn floors(&self) -> CliResult<AppFloors> {
        Ok(self.platforms.floors()?)
    }

    /// Declare `platforms` in the `[build] target_platforms` of the `flui.toml` in `dir`.
    ///
    /// # Errors
    ///
    /// The file cannot be read or written, or is not a TOML that holds a list there.
    pub(crate) fn add_target_platforms(dir: &Path, platforms: &[String]) -> CliResult<()> {
        edit_target_platforms(dir, |declared| {
            for platform in platforms {
                push_in_the_style_of_the_last(declared, platform);
            }
        })
    }

    /// Take `platform` out of the `[build] target_platforms` of the `flui.toml` in `dir`.
    ///
    /// # Errors
    ///
    /// As [`add_target_platforms`](Self::add_target_platforms).
    pub(crate) fn remove_target_platform(dir: &Path, platform: &str) -> CliResult<()> {
        edit_target_platforms(dir, |declared| {
            remove_keeping_the_layout(declared, platform);
        })
    }
}

/// Rewrite the `flui.toml` in `dir` with `edit` run over its `[build] target_platforms`. The rest
/// of the file is the developer's and stays as written: comments, layout, and the keys and tables
/// this version of the CLI does not read.
fn edit_target_platforms(dir: &Path, edit: impl FnOnce(&mut toml_edit::Array)) -> CliResult<()> {
    let path = dir.join("flui.toml");
    let invalid = |reason: String| CliError::InvalidConfig {
        file: path.display().to_string(),
        reason,
    };
    let mut document = read_bounded(&path)?
        .parse::<toml_edit::DocumentMut>()
        .map_err(|error| invalid(error.to_string()))?;
    let declared = document
        .entry("build")
        .or_insert_with(|| toml_edit::Item::Table(toml_edit::Table::new()))
        .as_table_like_mut()
        .ok_or_else(|| invalid("`build` is not a table".into()))?
        .entry("target_platforms")
        .or_insert_with(|| toml_edit::value(toml_edit::Array::new()))
        .as_array_mut()
        .ok_or_else(|| invalid("`[build] target_platforms` is not a list".into()))?;
    edit(declared);
    std::fs::write(&path, document.to_string()).context("failed to write flui.toml")?;
    Ok(())
}

/// The white space and comments around a value of an array, before and after it.
fn surroundings(value: &toml_edit::Value) -> (String, String) {
    let text = |raw: Option<&toml_edit::RawString>| {
        raw.and_then(toml_edit::RawString::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    (text(value.decor().prefix()), text(value.decor().suffix()))
}

/// Append `platform`, on a line of its own where the last value has one.
fn push_in_the_style_of_the_last(declared: &mut toml_edit::Array, platform: &str) {
    let (mut before, mut after) = (String::new(), String::new());
    if let Some(last) = declared.len().checked_sub(1)
        && let Some(last) = declared.get_mut(last)
    {
        let (prefix, suffix) = surroundings(last);
        // From the line break on: a comment before it belongs to the value above.
        before = prefix
            .rfind('\n')
            .map_or_else(|| " ".to_owned(), |at| prefix[at..].to_owned());
        // What stands before the closing bracket goes on standing there.
        last.decor_mut().set_suffix("");
        after = suffix;
    }
    declared.push_formatted(toml_edit::Value::from(platform).decorated(before, after));
}

/// Remove `platform`; the value that takes its place at an end of the list takes the white space
/// that stood at the bracket.
fn remove_keeping_the_layout(declared: &mut toml_edit::Array, platform: &str) {
    let Some(at) = declared
        .iter()
        .position(|value| value.as_str() == Some(platform))
    else {
        return;
    };
    let (before, after) = surroundings(&declared.remove(at));
    if at == 0
        && let Some(first) = declared.get_mut(0)
    {
        first.decor_mut().set_prefix(before);
    }
    if at == declared.len()
        && let Some(last) = at.checked_sub(1).and_then(|last| declared.get_mut(last))
    {
        last.decor_mut().set_suffix(after);
    }
}

/// The most bytes a `flui.toml` may hold. A project file is a few hundred
/// bytes; one past this bound is refused before it is decoded, so a file that
/// is not a project file (or never ends) is never read into memory whole.
const MAX_CONFIG_BYTES: usize = 1024 * 1024;

/// The text of the `flui.toml` at `path`, read only up to
/// [`MAX_CONFIG_BYTES`].
///
/// # Errors
///
/// When the file cannot be read, holds more than [`MAX_CONFIG_BYTES`], or is
/// not UTF-8.
fn read_bounded(path: &Path) -> CliResult<String> {
    use std::io::Read as _;

    let file =
        std::fs::File::open(path).with_context(|| format!("failed to read {}", path.display()))?;
    let mut bytes = Vec::new();
    file.take(MAX_CONFIG_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .with_context(|| format!("failed to read {}", path.display()))?;
    if bytes.len() > MAX_CONFIG_BYTES {
        return Err(CliError::InvalidConfig {
            file: path.display().to_string(),
            reason: format!(
                "holds more than {MAX_CONFIG_BYTES} bytes, which no project file needs"
            ),
        });
    }
    String::from_utf8(bytes).map_err(|_| CliError::InvalidConfig {
        file: path.display().to_string(),
        reason: "is not UTF-8 text".to_owned(),
    })
}

/// The floors a build in `root` uses: those of the nearest `flui.toml` at or
/// above `root`, so a package of a workspace reads the workspace's, or FLUI's
/// alone when there is none (an in-repo example, a plain cargo package).
///
/// # Errors
/// When `flui.toml` cannot be read or parsed, or a `[platforms]` table is
/// refused ([`FluiConfig::floors`]).
pub(crate) fn project_floors(root: &Path) -> CliResult<AppFloors> {
    floors_of(nearest_config(root)?.as_ref())
}

/// The floors of the project `config` describes; FLUI's alone with none.
///
/// # Errors
/// A `[platforms]` table is refused ([`FluiConfig::floors`]).
pub(crate) fn floors_of(config: Option<&FluiConfig>) -> CliResult<AppFloors> {
    config.map_or_else(|| Ok(AppFloors::default()), FluiConfig::floors)
}

/// The nearest `flui.toml` at or above `root`, the one `flui run` finds the
/// project by; `None` when there is none (an in-repo example, a plain cargo
/// package).
///
/// # Errors
/// When `flui.toml` cannot be read or parsed.
pub(crate) fn nearest_config(root: &Path) -> CliResult<Option<FluiConfig>> {
    Ok(nearest_project(root)?.map(|project| project.config))
}

/// The project the nearest `flui.toml` at or above `root` describes: the
/// file's contents and the directory it is in, which the project's own
/// paths are relative to.
pub(crate) struct Project {
    pub(crate) config: FluiConfig,
    pub(crate) dir: std::path::PathBuf,
}

/// The nearest directory at or above `root` that holds `flui.toml`: the
/// project's root, which its own paths are relative to.
pub(crate) fn nearest_project_dir(root: &Path) -> Option<&Path> {
    root.ancestors().find(|dir| dir.join("flui.toml").is_file())
}

/// The nearest project at or above `root` ([`nearest_config`]).
///
/// # Errors
/// When `flui.toml` cannot be read or parsed.
pub(crate) fn nearest_project(root: &Path) -> CliResult<Option<Project>> {
    let Some(dir) = nearest_project_dir(root) else {
        return Ok(None);
    };
    Ok(Some(Project {
        config: FluiConfig::load_from(&dir.join("flui.toml"))?,
        dir: dir.to_path_buf(),
    }))
}

/// The project whose `flui.toml` is in `root` itself, the file a build in
/// `root` brings its cargo configuration in line with; `None` when `root`
/// holds none, whatever a directory above it holds.
///
/// # Errors
/// When `flui.toml` cannot be read or parsed.
pub(crate) fn project_at(root: &Path) -> CliResult<Option<Project>> {
    let path = root.join("flui.toml");
    if !path.is_file() {
        return Ok(None);
    }
    Ok(Some(Project {
        config: FluiConfig::load_from(&path)?,
        dir: root.to_path_buf(),
    }))
}

/// Why a `flui.toml` with the `[hot_reload]` section of a host/worker project is refused, and
/// what replaces it: the worker path is gone (ADR-0394 §7), and an application's own library
/// reloads as images.
const WORKER_RELOAD_REMOVED: &str = "`[hot_reload]` belongs to the removed host/worker reload, \
     which nothing reads (ADR-0394 §7). Delete the `[hot_reload]` section; move the worker \
     crate's views and the types crate into the host crate; in place of the worker's \
     `hot_reload_worker!`, put `#[flui::main]` on a `run` function in that crate's `src/lib.rs` \
     and call it from `src/main.rs`, as `flui create` writes. `flui run` then reloads the library \
     as images (docs/hot-reload.md)";

/// Whether the `flui.toml` at `path` names Windows (in any case) in
/// `[build] target_platforms`, read from its TOML alone, so a file whose
/// other tables do not load still answers.
///
/// # Errors
///
/// When the file cannot be read or is not TOML.
pub(crate) fn targets_windows(path: &Path) -> CliResult<bool> {
    let table = read_bounded(path)?
        .parse::<toml::Table>()
        .with_context(|| format!("failed to parse {}", path.display()))?;
    Ok(table
        .get("build")
        .and_then(|build| build.get("target_platforms"))
        .and_then(toml::Value::as_array)
        .is_some_and(|platforms| {
            platforms.iter().any(|platform| {
                platform
                    .as_str()
                    .is_some_and(|platform| platform.eq_ignore_ascii_case("windows"))
            })
        }))
}

/// Whether `content` declares the `[hot_reload]` section of a host/worker project.
fn declares_worker_reload(content: &str) -> bool {
    content
        .parse::<toml::Table>()
        .is_ok_and(|table| table.contains_key("hot_reload"))
}

/// The identifier a `flui.toml` written before `[app] id` existed would have
/// had (`organization`, then `name` with `-` as `_`); `None` for any other
/// file.
fn legacy_organization_id(content: &str) -> Option<String> {
    let table = content.parse::<toml::Table>().ok()?;
    let app = table.get("app")?.as_table()?;
    if app.contains_key("id") {
        return None;
    }
    let organization = app.get("organization")?.as_str()?;
    let name = app.get("name")?.as_str()?;
    Some(format!("{organization}.{}", name.replace('-', "_")))
}

/// Application metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct AppConfig {
    /// Application name: the crate's name, and the name each package and
    /// generated project states. It is a [`ProjectName`], checked when the
    /// file loads, so a quote, a `$`, a slash or a space never reaches the
    /// Kotlin, XML, JSON or HTML it is written into.
    pub(crate) name: ProjectName,
    /// The name the application is shown by, free text (`"My Notes"`); the
    /// [`name`](Self::name) when absent ([`AppConfig::shown_name`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) display_name: Option<DisplayName>,
    /// The application's version, SemVer, from which every package's version
    /// is derived ([`AppVersion`]).
    pub(crate) version: AppVersion,
    /// The build number both stores compare (`versionCode`,
    /// `CFBundleVersion`), when the project declares one; a release build of
    /// a pre-release needs it ([`AppVersion::package_numbers`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) build: Option<BuildNumber>,
    /// The application identifier (reverse-DNS, `com.example.my_app`), from
    /// which every platform name is derived ([`AppId`]).
    pub(crate) id: AppId,
    /// The application's icon, a PNG relative to `flui.toml`
    /// ([`AppIcon`](crate::build::app_icon::AppIcon)): every package but a
    /// macOS bundle and an MSIX package shows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) icon: Option<std::path::PathBuf>,
    /// The languages the application speaks, its fallback first: every package
    /// but a Linux one states them, so that the system offers a language for this application
    /// alone, and the application is compiled with them
    /// ([`LANGUAGES_ENV`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) languages: Option<Languages>,
    /// The way up the application starts on a phone; without it the screen
    /// turns freely. An iPad and a large Android display turn all the same.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) orientation: Option<AppOrientation>,
    /// The colour behind the application until its first frame, on a phone and
    /// in a browser; without it the system's own, light or dark as the device is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) launch_color: Option<LaunchColor>,
}

impl AppConfig {
    /// The name the application is shown by: `[app] display_name`, else
    /// `[app] name`.
    #[must_use]
    pub(crate) fn shown_name(&self) -> &str {
        self.display_name
            .as_ref()
            .map_or(self.name.as_str(), DisplayName::as_str)
    }
}

/// Build configuration.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub(crate) struct BuildConfig {
    /// Platforms declared for this project, managed by `flui platform`.
    #[serde(default)]
    pub(crate) target_platforms: Vec<String>,
}

/// The environment variable the application's identifier reaches `flui-app`
/// through when it compiles (`AppIdentity::app_id`, which names the
/// application's data directory and its Apple log subsystem).
pub(crate) const APP_ID_ENV: &str = "FLUI_APP_ID";

/// The environment variable the name the application is shown by
/// ([`AppConfig::shown_name`]) reaches `flui-app` through when it compiles: the
/// title of a window that is given none, which on the Web is the tab's.
pub(crate) const APP_NAME_ENV: &str = "FLUI_APP_NAME";

/// The environment variable the application's languages reach `flui-runtime`
/// through when it compiles: `[app] languages`, joined with commas.
pub(crate) const LANGUAGES_ENV: &str = "FLUI_APP_LANGUAGES";

/// Where cargo reads the project's `[env]`, relative to the project root.
pub(crate) const CARGO_CONFIG: &str = ".cargo/config.toml";

/// The extensionless name cargo still reads first: when it exists, cargo
/// ignores [`CARGO_CONFIG`].
const LEGACY_CARGO_CONFIG: &str = ".cargo/config";

/// `existing` (a `.cargo/config.toml`, or `None` when there is none) with
/// `[env]` stating the application's `id`, its `name` and its `languages`, and no languages
/// where it declares none; `None` when it already says so.
///
/// Only those keys change: every other table, key, comment and its layout is
/// kept as written. A key in the inline-table form (`{ value = "…" }`) keeps
/// its form.
///
/// # Errors
///
/// [`CliError::InvalidConfig`] when `existing` is not TOML, or holds an `env`
/// that is not a table.
pub(crate) fn cargo_config_with_app(
    existing: Option<&str>,
    id: &AppId,
    name: &str,
    languages: Option<&Languages>,
) -> CliResult<Option<String>> {
    let invalid = |reason: String| CliError::InvalidConfig {
        file: CARGO_CONFIG.into(),
        reason,
    };
    let mut document = existing
        .unwrap_or_default()
        .parse::<toml_edit::DocumentMut>()
        .map_err(|error| invalid(error.to_string()))?;
    let env = document
        .entry("env")
        .or_insert_with(|| toml_edit::Item::Table(toml_edit::Table::new()))
        .as_table_like_mut()
        .ok_or_else(|| invalid("`env` is not a table".into()))?;
    let languages = languages.map(Languages::joined);
    let named = set_env(env, APP_ID_ENV, Some(id.as_str()));
    let titled = set_env(env, APP_NAME_ENV, Some(name));
    let spoken = set_env(env, LANGUAGES_ENV, languages.as_deref());
    Ok((named || titled || spoken).then(|| document.to_string()))
}

/// Set `key` of cargo's `[env]` to `value`, or remove it for `None`; whether
/// that changed anything.
fn set_env(env: &mut dyn toml_edit::TableLike, key: &str, value: Option<&str>) -> bool {
    let current = env.get(key).and_then(|item| {
        item.as_str()
            .or_else(|| item.as_table_like()?.get("value")?.as_str())
    });
    if current == value && (value.is_some() || !env.contains_key(key)) {
        return false;
    }
    let Some(value) = value else {
        env.remove(key);
        return true;
    };
    match env
        .get_mut(key)
        .and_then(toml_edit::Item::as_table_like_mut)
    {
        Some(table) => {
            table.insert("value", toml_edit::value(value));
        }
        None => {
            env.insert(key, toml_edit::value(value));
        }
    }
    true
}

/// Keep the project's cargo configuration naming `config`'s application
/// identifier, name and languages, so that every cargo invocation in the project, an
/// editor's included, builds the application with them; written only when one
/// changed. The file is the one cargo reads: `.cargo/config` when it exists,
/// since cargo then ignores `.cargo/config.toml`, otherwise
/// `.cargo/config.toml`.
///
/// # Errors
///
/// The file cannot be read or written, or is not valid TOML.
pub(crate) fn sync_app_env(root: &Path, config: &FluiConfig) -> CliResult<()> {
    let legacy = root.join(LEGACY_CARGO_CONFIG);
    let path = if legacy.is_file() {
        legacy
    } else {
        root.join(CARGO_CONFIG)
    };
    let existing = match std::fs::read_to_string(&path) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            return Err(CliError::context(
                error,
                format!("failed to read {}", path.display()),
            ));
        }
    };
    let Some(updated) = cargo_config_with_app(
        existing.as_deref(),
        &config.app.id,
        config.app.shown_name(),
        config.app.languages.as_ref(),
    )?
    else {
        return Ok(());
    };
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)
            .with_context(|| format!("failed to create {}", dir.display()))?;
    }
    std::fs::write(&path, updated).with_context(|| format!("failed to write {}", path.display()))
}

/// Before cargo compiles the application in `root`: bring the project's
/// `.cargo/config.toml` in line with its `flui.toml`. Nothing to do
/// outside a FLUI project, such as an example in FLUI's own repository.
///
/// # Errors
///
/// As [`nearest_project`] and [`sync_app_env`].
pub(crate) fn sync_app_env_of_project_at(root: &Path) -> CliResult<()> {
    match nearest_project(root)? {
        Some(project) => sync_app_env(&project.dir, &project.config),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> FluiConfig {
        FluiConfig {
            app: AppConfig {
                name: ProjectName::new("my-app").expect("a project name"),
                display_name: None,
                version: AppVersion::try_new("0.1.0").expect("a SemVer version"),
                build: None,
                id: AppId::try_new("com.example.my_app").expect("an identifier"),
                icon: None,
                languages: None,
                orientation: None,
                launch_color: None,
            },
            build: BuildConfig {
                target_platforms: vec!["macos".into()],
            },
            platforms: PlatformsConfig::default(),
            signing: SigningConfig::default(),
            web: WebConfig::default(),
            linux: LinuxConfig::default(),
            assets: AssetsConfig::default(),
            app_store: None,
        }
    }

    /// `[signing.apple]` is read with its four keys, and each value the
    /// signing cannot use is refused when the file loads, naming its key; a
    /// key the table does not have is refused by name.
    #[test]
    fn the_apple_signing_table_is_checked_when_it_loads() {
        let with = |table: &str| {
            format!(
                "[app]\nname = \"a\"\nversion = \"0.1.0\"\nid = \"com.example.a\"\n\n\
                 [signing.apple]\n{table}"
            )
        };
        let read = toml::from_str::<FluiConfig>(&with(
            "identity = \"Apple Development: Jane Doe (ABCDE12345)\"\nteam = \"ABCDE12345\"\n\
             ios_profile = \"signing/a.mobileprovision\"\nmacos_profile = \"signing/a.provisionprofile\"\n",
        ))
        .expect("a signing table");
        let apple = read.signing.apple.as_ref().expect("[signing.apple]");
        assert_eq!(
            apple
                .identity
                .as_ref()
                .map(crate::build::apple_signing::Identity::as_str),
            Some("Apple Development: Jane Doe (ABCDE12345)")
        );
        assert_eq!(
            apple
                .team
                .as_ref()
                .map(crate::build::apple_signing::TeamId::as_str),
            Some("ABCDE12345")
        );
        assert_eq!(
            toml::from_str::<FluiConfig>(&toml::to_string_pretty(&read).expect("written"))
                .expect("read back"),
            read
        );
        for (table, key) in [
            ("identity = \"--deep\"\n", "[signing.apple] identity"),
            ("identity = \"\"\n", "[signing.apple] identity"),
            ("team = \"abcde12345\"\n", "[signing.apple] team"),
            ("team = \"ABCDE1234\"\n", "[signing.apple] team"),
            ("password = \"secret\"\n", "password"),
        ] {
            let refused = toml::from_str::<FluiConfig>(&with(table)).expect_err(table);
            assert!(refused.to_string().contains(key), "{table}: {refused}");
        }
    }

    /// The project of a build is the `flui.toml` of the directory it runs
    /// in, the one `sync_app_env` and the assets read: a member crate
    /// under a project's directory has none of its own.
    #[test]
    fn a_build_reads_the_project_of_its_own_directory() {
        let workspace = tempfile::tempdir().expect("a temporary directory");
        let member = workspace.path().join("member");
        std::fs::create_dir_all(&member).expect("the member");
        std::fs::write(
            workspace.path().join("flui.toml"),
            "[app]\nname = \"a\"\nversion = \"0.1.0\"\nid = \"com.example.a\"\n",
        )
        .expect("a flui.toml");

        assert!(project_at(&member).expect("nothing to read").is_none());
        assert!(
            nearest_project(&member)
                .expect("the project above")
                .is_some()
        );
        let project = project_at(workspace.path())
            .expect("a flui.toml")
            .expect("the project");
        assert_eq!(project.dir, workspace.path());
        assert_eq!(project.config.app.id.as_str(), "com.example.a");
    }

    #[test]
    fn a_web_base_path_is_read_and_a_bad_one_refused() {
        let with = |web: &str| {
            format!("[app]\nname = \"a\"\nversion = \"0.1.0\"\nid = \"com.example.a\"\n{web}")
        };
        let read = toml::from_str::<FluiConfig>(&with("[web]\nbase_href = \"/apps/demo/\"\n"))
            .expect("a base path");
        assert_eq!(read.web.base_href.to_string(), "/apps/demo/");
        let absent = toml::from_str::<FluiConfig>(&with("")).expect("no web table");
        assert_eq!(absent.web.base_href, BaseHref::root());
        assert!(
            toml::from_str::<FluiConfig>(&with("[web]\nbase_href = \"apps\"\n")).is_err(),
            "a base path that is not an absolute directory"
        );
    }

    #[test]
    fn round_trips_and_writes_only_the_documented_keys() {
        let toml = toml::to_string_pretty(&sample()).unwrap();
        assert!(toml.contains("name = \"my-app\""));
        assert!(toml.contains("target_platforms = [\"macos\"]"));
        assert_eq!(toml::from_str::<FluiConfig>(&toml).unwrap(), sample());
    }

    #[test]
    fn the_cargo_env_key_is_rewritten_alone_and_only_when_it_changed() {
        let mut app = sample().app;
        let cases: [(&str, Option<&str>, Option<&str>); 6] = [
            (
                "no file",
                None,
                Some("[env]\nFLUI_APP_ID = \"com.example.my_app\"\nFLUI_APP_NAME = \"my-app\"\n"),
            ),
            (
                "another table only",
                Some("[term]\nverbose = true\n"),
                Some(
                    "[term]\nverbose = true\n\n[env]\nFLUI_APP_ID = \"com.example.my_app\"\nFLUI_APP_NAME = \"my-app\"\n",
                ),
            ),
            (
                "a stale value beside another key",
                Some("[env]\nOTHER = \"1\" # mine\nFLUI_APP_ID = \"com.old.app\"\n"),
                Some(
                    "[env]\nOTHER = \"1\" # mine\nFLUI_APP_ID = \"com.example.my_app\"\nFLUI_APP_NAME = \"my-app\"\n",
                ),
            ),
            (
                "a stale value in the inline-table form",
                Some("[env]\nFLUI_APP_ID = { value = \"com.old.app\", force = true }\n"),
                Some(
                    "[env]\nFLUI_APP_ID = { value = \"com.example.my_app\", force = true }\nFLUI_APP_NAME = \"my-app\"\n",
                ),
            ),
            (
                "already in line",
                Some("[env]\nFLUI_APP_ID = \"com.example.my_app\"\nFLUI_APP_NAME = \"my-app\"\n"),
                None,
            ),
            (
                "already in line, inline-table form",
                Some(
                    "[env]\nFLUI_APP_ID = { value = \"com.example.my_app\" }\nFLUI_APP_NAME = { value = \"my-app\" }\n",
                ),
                None,
            ),
        ];
        for (case, existing, expected) in cases {
            let updated =
                cargo_config_with_app(existing, &app.id, app.shown_name(), app.languages.as_ref())
                    .expect(case);
            assert_eq!(updated.as_deref(), expected, "{case}");
        }

        // The languages stand beside the identifier while the project
        // declares them.
        let named = "[env]\nFLUI_APP_ID = \"com.example.my_app\"\nFLUI_APP_NAME = \"my-app\"\n";
        let spoken = format!("{named}FLUI_APP_LANGUAGES = \"en-US,ar\"\n");
        assert_eq!(
            cargo_config_with_app(
                Some(&spoken),
                &app.id,
                app.shown_name(),
                app.languages.as_ref()
            )
            .expect("none declared"),
            Some(named.to_owned())
        );
        app.languages =
            Some(Languages::try_from(vec!["en-US".to_owned(), "ar".to_owned()]).expect("two"));
        assert_eq!(
            cargo_config_with_app(
                Some(named),
                &app.id,
                app.shown_name(),
                app.languages.as_ref()
            )
            .expect("two declared"),
            Some(spoken.clone())
        );
        assert_eq!(
            cargo_config_with_app(
                Some(&spoken),
                &app.id,
                app.shown_name(),
                app.languages.as_ref()
            )
            .expect("in line"),
            None
        );
    }

    /// `[app] languages` loads as its tags in one case, and a tag that some
    /// system would read apart refuses the file.
    #[test]
    fn the_languages_of_a_flui_toml_are_checked_as_it_loads() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("flui.toml");
        let load = |languages: &str| {
            std::fs::write(
                &path,
                format!(
                    "[app]\nname = \"my-app\"\nversion = \"0.1.0\"\nid = \"com.example.my_app\"\n\
                     languages = {languages}\n"
                ),
            )
            .expect("write flui.toml");
            FluiConfig::load_from(&path)
        };
        let loaded = load("[\"en-us\", \"zh-hant\"]").expect("two languages");
        let languages = loaded.app.languages.expect("declared");
        assert_eq!(languages.joined(), "en-US,zh-Hant");
        for refused in ["[]", "[\"en_US\"]", "[\"en\", \"EN\"]", "\"en\""] {
            assert!(load(refused).is_err(), "{refused}");
        }
    }

    #[test]
    fn a_cargo_config_flui_cannot_edit_is_refused() {
        for existing in ["env = \"x\"\n", "[env\n"] {
            let refused = cargo_config_with_app(Some(existing), &sample().app.id, "my-app", None);
            assert!(
                matches!(refused, Err(CliError::InvalidConfig { .. })),
                "{existing:?}: {refused:?}"
            );
        }
    }

    #[test]
    fn a_flui_toml_from_before_the_identifier_names_the_line_to_write() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("flui.toml");
        std::fs::write(
            &path,
            "[app]\nname = \"my-app\"\nversion = \"0.1.0\"\norganization = \"com.example\"\n",
        )
        .expect("write flui.toml");
        let refused = FluiConfig::load_from(&path).expect_err("no `[app] id`");
        assert!(
            matches!(&refused, CliError::InvalidConfig { reason, .. }
                if reason.contains("id = \"com.example.my_app\"")),
            "{refused:?}"
        );

        std::fs::write(
            &path,
            "[app]\nname = \"my-app\"\nversion = \"0.1.0\"\nid = \"com.example.my_app\"\n",
        )
        .expect("write flui.toml");
        let loaded = FluiConfig::load_from(&path).expect("an identifier");
        assert_eq!(loaded.app.id.as_str(), "com.example.my_app");

        std::fs::write(
            &path,
            "[app]\nname = \"my-app\"\nversion = \"0.1.0\"\nid = \"com.my-company.app\"\n",
        )
        .expect("write flui.toml");
        assert!(
            FluiConfig::load_from(&path).is_err(),
            "a refused identifier"
        );
    }

    /// A `flui.toml` of a host/worker project is refused, naming the section to delete and the
    /// entry that replaces the worker; the same file without the section loads.
    #[test]
    fn a_flui_toml_of_a_host_worker_project_names_what_replaces_it() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("flui.toml");
        let app = "[app]\nname = \"host\"\nversion = \"0.1.0\"\nid = \"com.example.host\"\n";
        std::fs::write(
            &path,
            format!("{app}\n[hot_reload]\nhost_package = \"host\"\nworker_package = \"logic\"\n"),
        )
        .expect("write flui.toml");
        let refused = FluiConfig::load_from(&path).expect_err("a `[hot_reload]` section");
        assert!(
            matches!(&refused, CliError::InvalidConfig { reason, .. }
                if reason.contains("Delete the `[hot_reload]` section")
                    && reason.contains("`#[flui::main]`")),
            "{refused:?}"
        );

        std::fs::write(&path, app).expect("write flui.toml");
        FluiConfig::load_from(&path).expect("no `[hot_reload]` section");
    }

    /// What the project file says is checked when it loads, before any
    /// command writes a value of it into a generated file: a name that is
    /// not a project name (a quote that would close the Kotlin string of
    /// `settings.gradle.kts`, a `$` Kotlin reads as a template, a space, a
    /// slash) is refused naming the name, and a file past the size bound is
    /// refused before it is decoded.
    #[test]
    fn a_project_file_is_checked_when_it_loads() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("flui.toml");
        let with_name = |name: &str| {
            format!("[app]\nname = {name}\nversion = \"0.1.0\"\nid = \"com.example.notes\"\n")
        };
        for (name, accepted) in [
            ("\"notes\"", true),
            ("\"notes-app_2\"", true),
            ("'my\"app'", false),
            ("\"my$app\"", false),
            ("\"my app\"", false),
            ("\"../app\"", false),
            ("\"\"", false),
        ] {
            std::fs::write(&path, with_name(name)).expect("write flui.toml");
            let loaded = FluiConfig::load_from(&path);
            assert_eq!(loaded.is_ok(), accepted, "{name}: {loaded:?}");
        }
        // The shown name is free text within its bound; the version is one
        // every packager takes; the build number is one both stores take.
        let with_app =
            |lines: &str| format!("[app]\nname = \"notes\"\nid = \"com.example.notes\"\n{lines}\n");
        let too_long = format!(
            "version = \"1.2.3\"\ndisplay_name = \"{}\"",
            "a".repeat(DisplayName::MAX_CHARS + 1)
        );
        for (lines, accepted) in [
            (
                "version = \"1.2.3\"\ndisplay_name = \"My \\\"R&D\\\" Notes\"",
                true,
            ),
            ("version = \"1.2.3\"\ndisplay_name = \"\"", false),
            ("version = \"1.2.3\"\ndisplay_name = \"   \"", false),
            ("version = \"1.2.3\"\ndisplay_name = \"a\\u0001\"", false),
            ("version = \"1.2.3\"\ndisplay_name = \"a\\uFFFF\"", false),
            (too_long.as_str(), false),
            ("version = \"1.200.0\"", false),
            ("version = \"0.0.0\"", false),
            ("version = \"2.0.0-beta.1\"\nbuild = 41", true),
            ("version = \"1.2.3\"\nbuild = 0", false),
            ("version = \"1.2.3\"\nbuild = 2100000001", false),
            ("version = \"1.2.3\"\nbuild = -1", false),
            ("version = \"1.2.3\"\norientation = \"portrait\"", true),
            ("version = \"1.2.3\"\norientation = \"landscape\"", true),
            ("version = \"1.2.3\"\norientation = \"upright\"", false),
            ("version = \"1.2.3\"\nlaunch_color = \"#0b1220\"", true),
            ("version = \"1.2.3\"\nlaunch_color = \"navy\"", false),
        ] {
            std::fs::write(&path, with_app(lines)).expect("write flui.toml");
            let loaded = FluiConfig::load_from(&path);
            assert_eq!(loaded.is_ok(), accepted, "{lines}: {loaded:?}");
        }
        std::fs::write(
            &path,
            with_app("version = \"1.2.3\"\ndisplay_name = \"My Notes\""),
        )
        .expect("write flui.toml");
        let loaded = FluiConfig::load_from(&path).expect("a display name");
        assert_eq!(loaded.app.shown_name(), "My Notes");
        assert_eq!(sample().app.shown_name(), "my-app");
        let mut oversized = with_name("\"notes\"");
        oversized.push_str(&"#".repeat(MAX_CONFIG_BYTES));
        std::fs::write(&path, oversized).expect("write flui.toml");
        let refused = FluiConfig::load_from(&path).expect_err("past the size bound");
        assert!(
            matches!(&refused, CliError::InvalidConfig { reason, .. }
                if reason.contains("more than 1048576 bytes")),
            "{refused:?}"
        );
    }

    #[test]
    fn the_identifier_goes_into_the_cargo_configuration_cargo_reads() {
        for legacy in [false, true] {
            let dir = tempfile::tempdir().expect("temp dir");
            std::fs::create_dir(dir.path().join(".cargo")).expect("create .cargo");
            if legacy {
                std::fs::write(
                    dir.path().join(LEGACY_CARGO_CONFIG),
                    "[term]\nverbose = true\n",
                )
                .expect("write .cargo/config");
            }
            sync_app_env(dir.path(), &sample()).expect("synced");
            let read = |name: &str| std::fs::read_to_string(dir.path().join(name)).ok();
            let (written, untouched) = if legacy {
                (LEGACY_CARGO_CONFIG, CARGO_CONFIG)
            } else {
                (CARGO_CONFIG, LEGACY_CARGO_CONFIG)
            };
            let text = read(written).expect("the file cargo reads is written");
            assert!(
                text.contains("FLUI_APP_ID = \"com.example.my_app\""),
                "{written}: {text}"
            );
            assert_eq!(
                read(untouched),
                None,
                "legacy {legacy}: {untouched} stays absent"
            );
        }
    }
}
