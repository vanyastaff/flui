//! The packages a Linux application ships as outside a distribution: an
//! AppImage, one executable file, and a Flatpak bundle, a sandboxed
//! application a user installs with `flatpak install`.
//!
//! Both hold the same tree under a prefix of their own (`usr`, `files`): the
//! executable and its assets in `bin`, and in `share` what the desktop knows
//! the application by (`linux_desktop`). [`Plan::try_new`] makes every refusal
//! the project or the host decides before cargo runs; [`Plan::package`] lays
//! the tree out in a scratch directory beside the output, runs the format's
//! own tool there and moves the finished file over an earlier one.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::build::assets::PackagedAsset;
use crate::build::error::{BuildError, BuildResult};
use crate::build::linux_desktop;
use crate::build::platform::AppBundle;
use crate::build::staging::{RunTool, ToolRunner};
use crate::declarations::Declarations;

/// The Flatpak runtime an application runs on, FLUI's libraries among it
/// (`libwayland`, `libxkbcommon`, the Vulkan loader), and the branch of it
/// Flathub keeps for two years from its August release.
const RUNTIME: &str = "org.freedesktop.Platform";
const SDK: &str = "org.freedesktop.Sdk";
const RUNTIME_BRANCH: &str = "26.08";

/// Where `flatpak install` finds the runtime when the user has it not.
const RUNTIME_REPOSITORY: &str = "https://dl.flathub.org/repo/flathub.flatpakrepo";

/// The branch the application is exported under.
const BRANCH: &str = "stable";

/// What every application asks of the sandbox: a window on Wayland, or on X11
/// where there is no Wayland, drawn by the GPU.
const WINDOW_PERMISSIONS: [&str; 4] = [
    "--share=ipc",
    "--socket=wayland",
    "--socket=fallback-x11",
    "--device=dri",
];

/// The file `appimagetool` starts an AppImage with, when the environment names
/// one: without it the tool downloads the newest.
pub(crate) const APPIMAGE_RUNTIME_ENV: &str = "FLUI_APPIMAGE_RUNTIME";

/// A package format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Format {
    AppImage,
    Flatpak,
}

impl Format {
    /// The tool that makes it.
    fn tool(self) -> &'static str {
        match self {
            Self::AppImage => "appimagetool",
            Self::Flatpak => "flatpak",
        }
    }

    /// Its kind in the `--json` result.
    #[must_use]
    pub(crate) fn kind(self) -> &'static str {
        match self {
            Self::AppImage => "appimage",
            Self::Flatpak => "flatpak",
        }
    }

    /// Its name for a person.
    #[must_use]
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::AppImage => "AppImage",
            Self::Flatpak => "Flatpak bundle",
        }
    }
}

/// A permission of the Flatpak sandbox, as `flatpak build-finish` takes it
/// (`--share=network`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) struct FlatpakPermission(String);

impl FlatpakPermission {
    /// The options of `flatpak build-finish` that widen or narrow the sandbox.
    /// The others change what FLUI states: the command, the runtime.
    const OPTIONS: [&str; 16] = [
        "share",
        "unshare",
        "socket",
        "nosocket",
        "device",
        "nodevice",
        "allow",
        "disallow",
        "filesystem",
        "nofilesystem",
        "talk-name",
        "own-name",
        "system-talk-name",
        "system-own-name",
        "env",
        "persist",
    ];
}

impl TryFrom<String> for FlatpakPermission {
    type Error = String;

    fn try_from(permission: String) -> Result<Self, String> {
        let formed = permission
            .strip_prefix("--")
            .and_then(|option| option.split_once('='))
            .is_some_and(|(option, value)| {
                Self::OPTIONS.contains(&option)
                    && !value.is_empty()
                    && !value.chars().any(char::is_control)
            });
        if formed {
            Ok(Self(permission))
        } else {
            Err(format!(
                "`{}` is not a permission `flatpak build-finish` takes, as `--share=network` is",
                permission.escape_debug()
            ))
        }
    }
}

impl From<FlatpakPermission> for String {
    fn from(permission: FlatpakPermission) -> Self {
        permission.0
    }
}

/// Why a package cannot be made.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum Error {
    #[error("a Linux package is named by the application's id: declare `[app] id` in flui.toml")]
    NoId,
    /// Flatpak refuses an id of two labels.
    #[error(
        "Flatpak takes an application id of three labels or more, and [app] id is `{id}`: \
         `com.example.app` is one"
    )]
    ShortId { id: String },
    #[error(
        "a Linux package shows its icon wherever the desktop lists it: name one in flui.toml's \
         [app] icon"
    )]
    NoIcon,
}

/// What a package is made of, and the formats asked for.
pub(crate) struct Plan {
    formats: Vec<Format>,
    bundle: AppBundle,
    architecture: String,
    declarations: Declarations,
    assets: Vec<PackagedAsset>,
    permissions: Vec<FlatpakPermission>,
    /// The runtime file an AppImage starts with ([`APPIMAGE_RUNTIME_ENV`]).
    appimage_runtime: Option<PathBuf>,
}

/// A finished package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Package {
    pub(crate) format: Format,
    pub(crate) path: PathBuf,
    pub(crate) size_bytes: u64,
}

/// What a plan is made from, besides the application.
pub(crate) struct Request<'a> {
    pub(crate) formats: &'a [Format],
    /// The target triple, whose architecture both formats name as it does.
    pub(crate) triple: &'a str,
    pub(crate) permissions: Vec<FlatpakPermission>,
    pub(crate) appimage_runtime: Option<PathBuf>,
    /// Finds a tool on the host.
    pub(crate) find: &'a dyn Fn(&str) -> bool,
}

impl Plan {
    /// The packages of `bundle`, which declares `declarations` and ships
    /// `assets`.
    ///
    /// # Errors
    ///
    /// The application declares no id or no icon, Flatpak takes no such id, or
    /// the host has no tool for a format.
    pub(crate) fn try_new(
        request: Request<'_>,
        bundle: AppBundle,
        declarations: Declarations,
        assets: Vec<PackagedAsset>,
    ) -> BuildResult<Self> {
        if !bundle.declared {
            return Err(Error::NoId.into());
        }
        if bundle.icon.is_none() {
            return Err(Error::NoIcon.into());
        }
        if request.formats.contains(&Format::Flatpak) && bundle.identifier.split('.').count() < 3 {
            return Err(Error::ShortId {
                id: bundle.identifier,
            }
            .into());
        }
        for format in request.formats {
            let tool = format.tool();
            if !(request.find)(tool) {
                return Err(BuildError::ToolNotFound {
                    tool: tool.to_owned(),
                    install_hint: match format {
                        Format::AppImage => {
                            "download it from https://github.com/AppImage/appimagetool/releases \
                             and put it on PATH under that name"
                        }
                        Format::Flatpak => "install the distribution's `flatpak` package",
                    }
                    .to_owned(),
                });
            }
        }
        let architecture = request
            .triple
            .split_once('-')
            .map_or(request.triple, |(architecture, _)| architecture)
            .to_owned();
        Ok(Self {
            formats: request.formats.to_vec(),
            bundle,
            architecture,
            declarations,
            assets,
            permissions: request.permissions,
            appimage_runtime: request.appimage_runtime,
        })
    }

    /// Make each package of `executable` in `output_dir`.
    ///
    /// # Errors
    ///
    /// The tree cannot be laid out, or a tool fails.
    pub(crate) fn package(
        &self,
        executable: &Path,
        output_dir: &Path,
    ) -> BuildResult<Vec<Package>> {
        self.formats
            .iter()
            .map(|format| {
                let scratch = tempfile::Builder::new()
                    .prefix(".flui-package-")
                    .tempdir_in(output_dir)?;
                let mut runner = ToolRunner::new(scratch.path(), None);
                self.make(
                    *format,
                    executable,
                    output_dir,
                    scratch.path(),
                    &mut |program, args| runner.run(program, args),
                )
            })
            .collect()
    }

    fn make(
        &self,
        format: Format,
        executable: &Path,
        output_dir: &Path,
        scratch: &Path,
        tool: &mut RunTool<'_>,
    ) -> BuildResult<Package> {
        let name = executable
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| {
                BuildError::Other(format!("{} is not a UTF-8 path", executable.display()))
            })?;
        let root = scratch.join("root");
        let (made, file_name) = match format {
            Format::AppImage => (
                self.appimage(executable, name, &root, scratch, tool)?,
                format!("{name}-{}.AppImage", self.architecture),
            ),
            Format::Flatpak => (
                self.flatpak(executable, name, &root, scratch, tool)?,
                format!("{}.flatpak", self.bundle.identifier),
            ),
        };
        let size_bytes = std::fs::metadata(&made)?.len();
        let path = output_dir.join(file_name);
        std::fs::rename(made, &path)?;
        Ok(Package {
            format,
            path,
            size_bytes,
        })
    }

    /// The tree both formats hold, under `prefix`. The entry it is started by.
    fn lay_out(&self, executable: &Path, name: &str, prefix: &Path) -> BuildResult<PathBuf> {
        let bin = prefix.join("bin");
        std::fs::create_dir_all(&bin)?;
        std::fs::copy(executable, bin.join(name))?;
        crate::build::assets::stage(&self.assets, &bin)?;
        let written = linux_desktop::stage(prefix, &self.bundle, name, &self.declarations)?;
        Ok(written
            .into_iter()
            .next()
            .expect("BUG: the desktop entry is written first"))
    }

    /// An AppDir as <https://docs.appimage.org/reference/appdir.html> has it:
    /// the entry, the icon and what is run at its root, the tree in `usr`.
    fn appimage(
        &self,
        executable: &Path,
        name: &str,
        root: &Path,
        scratch: &Path,
        tool: &mut RunTool<'_>,
    ) -> BuildResult<PathBuf> {
        let entry = self.lay_out(executable, name, &root.join("usr"))?;
        let id = &self.bundle.identifier;
        std::fs::copy(entry, root.join(format!("{id}.desktop")))?;
        let icon = linux_desktop::icon_path(&root.join("usr"), id, linux_desktop::LAUNCHER_ICON);
        std::fs::copy(&icon, root.join(format!("{id}.png")))?;
        std::fs::copy(&icon, root.join(".DirIcon"))?;
        // A link, so the running executable is the one its assets are beside.
        link(
            &Path::new("usr").join("bin").join(name),
            &root.join("AppRun"),
        )?;
        let made = scratch.join("made.AppImage");
        let mut args: Vec<OsString> = vec!["--no-appstream".into()];
        if let Some(runtime) = &self.appimage_runtime {
            args.extend(["--runtime-file".into(), runtime.clone().into()]);
        }
        args.extend([root.into(), made.clone().into()]);
        tool(Format::AppImage.tool(), &args)?;
        Ok(made)
    }

    /// The build directory `flatpak-builder` would leave
    /// (<https://docs.flatpak.org/en/latest/flatpak-command-reference.html>),
    /// exported to a repository of its own and bundled from there.
    fn flatpak(
        &self,
        executable: &Path,
        name: &str,
        root: &Path,
        scratch: &Path,
        tool: &mut RunTool<'_>,
    ) -> BuildResult<PathBuf> {
        self.lay_out(executable, name, &root.join("files"))?;
        let id = &self.bundle.identifier;
        let architecture = &self.architecture;
        std::fs::write(
            root.join("metadata"),
            format!(
                "[Application]\nname={id}\n\
                 runtime={RUNTIME}/{architecture}/{RUNTIME_BRANCH}\n\
                 sdk={SDK}/{architecture}/{RUNTIME_BRANCH}\n"
            ),
        )?;
        let mut run = |args: Vec<OsString>| tool(Format::Flatpak.tool(), &args);
        let mut finish: Vec<OsString> =
            vec!["build-finish".into(), format!("--command={name}").into()];
        finish.extend(WINDOW_PERMISSIONS.map(OsString::from));
        finish.extend(
            self.permissions
                .iter()
                .map(|permission| OsString::from(&permission.0)),
        );
        finish.push(root.into());
        run(finish)?;
        let repository = scratch.join("repository");
        let architecture: OsString = format!("--arch={architecture}").into();
        run(vec![
            "build-export".into(),
            architecture.clone(),
            repository.clone().into(),
            root.into(),
            BRANCH.into(),
        ])?;
        let made = scratch.join("made.flatpak");
        run(vec![
            "build-bundle".into(),
            architecture,
            format!("--runtime-repo={RUNTIME_REPOSITORY}").into(),
            repository.into(),
            made.clone().into(),
            id.into(),
            BRANCH.into(),
        ])?;
        Ok(made)
    }
}

#[cfg(unix)]
fn link(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

/// A host without the tools never gets here ([`Plan::try_new`]).
#[cfg(not(unix))]
fn link(_: &Path, _: &Path) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::build::app_icon;

    fn notes() -> AppBundle {
        let mut bundle = AppBundle::new("Notes", "com.example.notes".to_owned()).declared();
        bundle.icon = Some(app_icon::sample());
        bundle
    }

    fn plan(
        formats: &[Format],
        bundle: AppBundle,
        runtime: Option<&str>,
        find: &dyn Fn(&str) -> bool,
    ) -> BuildResult<Plan> {
        let network = FlatpakPermission::try_from("--share=network".to_owned());
        Plan::try_new(
            Request {
                formats,
                triple: "x86_64-unknown-linux-gnu",
                permissions: vec![network.expect("a permission")],
                appimage_runtime: runtime.map(PathBuf::from),
                find,
            },
            bundle,
            Declarations::default(),
            Vec::new(),
        )
    }

    /// The files under `root`, relative to it, a link with what it names.
    fn tree(root: &Path) -> Vec<String> {
        let mut found = Vec::new();
        let mut directories = vec![root.to_path_buf()];
        while let Some(directory) = directories.pop() {
            for entry in std::fs::read_dir(directory).expect("a directory") {
                let path = entry.expect("an entry").path();
                let shown = path
                    .strip_prefix(root)
                    .expect("under the root")
                    .display()
                    .to_string();
                if let Ok(target) = std::fs::read_link(&path) {
                    found.push(format!("{shown} -> {}", target.display()));
                } else if path.is_dir() {
                    directories.push(path);
                } else {
                    found.push(shown);
                }
            }
        }
        found.sort();
        found
    }

    /// Make `format` with tools that write what they are asked for: the files
    /// the tool found, and its command lines with the scratch directory cut.
    fn made(plan: &Plan, format: Format) -> (Package, Vec<String>, Vec<String>) {
        let output = tempfile::tempdir().expect("temp dir");
        let executable = output.path().join("notes");
        std::fs::write(&executable, b"an ELF").expect("the executable");
        let scratch = output.path().join("scratch");
        std::fs::create_dir(&scratch).expect("the scratch");
        let mut files = Vec::new();
        let mut ran = Vec::new();
        let package = plan
            .make(
                format,
                &executable,
                output.path(),
                &scratch,
                &mut |program, args| {
                    if files.is_empty() {
                        files = tree(&scratch.join("root"));
                    }
                    let args: Vec<_> = args.iter().map(|arg| arg.to_string_lossy()).collect();
                    let line = format!("{program} {}", args.join(" "));
                    ran.push(line.replace(&format!("{}/", scratch.display()), ""));
                    for made in ["made.AppImage", "made.flatpak"] {
                        if line.contains(made) {
                            std::fs::write(scratch.join(made), b"packed").expect("written");
                        }
                    }
                    Ok(Vec::new())
                },
            )
            .expect("made");
        assert_eq!(
            std::fs::read(&package.path).expect("the package"),
            b"packed"
        );
        assert_eq!(package.size_bytes, 6);
        (package, files, ran)
    }

    fn icons(prefix: &str) -> Vec<String> {
        ["128x128", "256x256", "512x512"]
            .iter()
            .map(|size| format!("{prefix}/share/icons/hicolor/{size}/apps/com.example.notes.png"))
            .collect()
    }

    /// An AppImage holds the tree under `usr` and, at its root, what its
    /// runtime starts and a file manager shows.
    #[test]
    fn an_appimage_starts_the_executable_its_assets_are_beside() {
        for (runtime, option) in [
            (None, ""),
            (Some("/tools/runtime"), "--runtime-file /tools/runtime "),
        ] {
            let plan = plan(&[Format::AppImage], notes(), runtime, &|_| true).expect("a plan");
            let (package, files, ran) = made(&plan, Format::AppImage);
            assert!(
                package.path.ends_with("notes-x86_64.AppImage"),
                "{package:?}"
            );
            let mut expected = vec![
                ".DirIcon".to_owned(),
                "AppRun -> usr/bin/notes".to_owned(),
                "com.example.notes.desktop".to_owned(),
                "com.example.notes.png".to_owned(),
                "usr/bin/notes".to_owned(),
                "usr/share/applications/com.example.notes.desktop".to_owned(),
            ];
            expected.extend(icons("usr"));
            assert_eq!(files, expected);
            assert_eq!(
                ran,
                [format!(
                    "appimagetool --no-appstream {option}root made.AppImage"
                )]
            );
        }
    }

    /// A Flatpak names the runtime it runs on and asks the sandbox for a
    /// window, the GPU and what the project adds, and no more.
    #[test]
    fn a_flatpak_asks_for_a_window_and_what_the_project_names() {
        let plan = plan(&[Format::Flatpak], notes(), None, &|_| true).expect("a plan");
        let (package, files, ran) = made(&plan, Format::Flatpak);
        assert!(
            package.path.ends_with("com.example.notes.flatpak"),
            "{package:?}"
        );
        let mut expected = vec![
            "files/bin/notes".to_owned(),
            "files/share/applications/com.example.notes.desktop".to_owned(),
        ];
        expected.extend(icons("files"));
        expected.push("metadata".to_owned());
        assert_eq!(files, expected);
        assert_eq!(
            ran,
            [
                "flatpak build-finish --command=notes --share=ipc --socket=wayland \
                 --socket=fallback-x11 --device=dri --share=network root",
                "flatpak build-export --arch=x86_64 repository root stable",
                "flatpak build-bundle --arch=x86_64 \
                 --runtime-repo=https://dl.flathub.org/repo/flathub.flatpakrepo repository \
                 made.flatpak com.example.notes stable",
            ]
        );
    }

    /// What neither format can do without is asked for before the compile.
    #[test]
    fn a_package_no_tool_would_make_is_refused_before_the_build() {
        let both = [Format::AppImage, Format::Flatpak];
        let refused = |formats: &[Format], bundle: AppBundle, find: &dyn Fn(&str) -> bool| {
            plan(formats, bundle, None, find)
                .err()
                .expect("refused")
                .to_string()
        };
        let mut undeclared = notes();
        undeclared.declared = false;
        let mut no_icon = notes();
        no_icon.icon = None;
        let mut short = notes();
        short.identifier = "example.notes".to_owned();
        assert!(refused(&both, undeclared, &|_| true).contains("[app] id"));
        assert!(refused(&both, no_icon, &|_| true).contains("[app] icon"));
        assert!(refused(&both, short.clone(), &|_| true).contains("three labels"));
        assert!(plan(&[Format::AppImage], short, None, &|_| true).is_ok());
        for missing in ["appimagetool", "flatpak"] {
            let said = refused(&both, notes(), &|tool| tool != missing);
            assert!(said.contains(missing), "{said}");
        }
    }

    /// A permission reaches the command line of `flatpak build-finish`, so only
    /// one that widens or narrows the sandbox is taken.
    #[test]
    fn a_permission_is_one_flatpak_knows() {
        for (permission, taken) in [
            ("--share=network", true),
            ("--filesystem=xdg-documents:ro", true),
            ("--env=A=b", true),
            ("--command=sh", false),
            ("--runtime=org.example.Platform", false),
            ("--share=", false),
            ("--share", false),
            ("share=network", false),
            ("--share=net\nwork", false),
            ("", false),
        ] {
            assert_eq!(
                FlatpakPermission::try_from(permission.to_owned()).is_ok(),
                taken,
                "{permission}"
            );
        }
    }
}
