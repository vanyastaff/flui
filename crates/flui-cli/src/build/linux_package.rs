//! The packages a Linux application ships as outside a distribution: an
//! AppImage, one executable file, and a Flatpak bundle, a sandboxed
//! application a user installs with `flatpak install`.
//!
//! Both hold the same tree under a prefix of their own (`usr`, `files`): the
//! executable and its assets in `bin`, and in `share` what the desktop knows
//! the application by (`linux_desktop`). [`Plan::try_new`] makes every refusal
//! the project or the host decides before cargo runs; [`Plan::package`] lays
//! the tree out in the scratch of a [`Publication`], runs the format's own tool
//! there and moves each finished file over an earlier one once all are made.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::build::assets::PackagedAsset;
use crate::build::error::{BuildError, BuildResult};
use crate::build::linux_desktop;
use crate::build::platform::AppBundle;
use crate::build::staging::{Publication, RunTool, StagedTool, ToolRunner};
use crate::declarations::Declarations;

/// How long one tool may take over a package. `flatpak build-bundle`
/// compresses with one thread, a few megabytes a second, so an application of a
/// few hundred megabytes outlasts the deadline of a tool that signs or lists.
const PACKING_DEADLINE: Duration = Duration::from_hours(1);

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
    /// The options of `flatpak build-finish` that say what the sandbox opens,
    /// closes or sets. Its others state what FLUI does: the command, the
    /// runtime. Which values an option takes is `flatpak`'s to say
    /// ([`ask_flatpak`]).
    const OPTIONS: [&str; 29] = [
        "share",
        "unshare",
        "share-if",
        "socket",
        "nosocket",
        "socket-if",
        "device",
        "nodevice",
        "device-if",
        "allow",
        "disallow",
        "allow-if",
        "filesystem",
        "nofilesystem",
        "env",
        "unset-env",
        "own-name",
        "talk-name",
        "no-talk-name",
        "system-own-name",
        "system-talk-name",
        "system-no-talk-name",
        "a11y-own-name",
        "add-policy",
        "remove-policy",
        "usb",
        "nousb",
        "usb-list",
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
                "`{}` is no option of `flatpak build-finish` that changes the sandbox, as \
                 `--share=network` is",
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
    #[error(
        "{APPIMAGE_RUNTIME_ENV} names the file an AppImage starts with, and {} is none",
        path.display()
    )]
    NoRuntimeFile { path: PathBuf },
    #[error("`flatpak` does not take what [linux] flatpak_permissions asks for: {said}")]
    Permissions { said: String },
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
    /// What [`APPIMAGE_RUNTIME_ENV`] holds: an empty value names no file.
    pub(crate) appimage_runtime: Option<OsString>,
    /// Finds a tool on the host.
    pub(crate) find: &'a dyn Fn(&str) -> bool,
    /// Runs a tool on the host ([`run_tool`]).
    pub(crate) tool: &'a mut RunTool<'a>,
}

/// Run `program` with `args` before anything is packaged, its output in a
/// scratch directory of its own.
///
/// # Errors
///
/// As [`ToolRunner::run`], and when the scratch cannot be made.
pub(crate) fn run_tool(program: &str, args: &[OsString]) -> BuildResult<Vec<u8>> {
    let scratch = tempfile::tempdir()?;
    ToolRunner::new(scratch.path(), None).run(program, args)
}

impl Plan {
    /// The packages of `bundle`, which declares `declarations` and ships
    /// `assets`.
    ///
    /// # Errors
    ///
    /// The application declares no id or no icon, Flatpak takes no such id or
    /// permission, the runtime file is not there, or the host has no tool for a
    /// format.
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
        let flatpak = request.formats.contains(&Format::Flatpak);
        if flatpak && bundle.identifier.split('.').count() < 3 {
            return Err(Error::ShortId {
                id: bundle.identifier,
            }
            .into());
        }
        let appimage_runtime = request
            .appimage_runtime
            .filter(|path| !path.is_empty())
            .map(PathBuf::from);
        if request.formats.contains(&Format::AppImage)
            && let Some(path) = appimage_runtime.as_ref().filter(|path| !path.is_file())
        {
            return Err(Error::NoRuntimeFile { path: path.clone() }.into());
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
        if flatpak && !request.permissions.is_empty() {
            ask_flatpak(&request.permissions, &architecture, request.tool)?;
        }
        Ok(Self {
            formats: request.formats.to_vec(),
            bundle,
            architecture,
            declarations,
            assets,
            permissions: request.permissions,
            appimage_runtime,
        })
    }

    /// Make each package of `executable`, then put them in `output_dir`: a
    /// format that fails leaves the earlier packages of them all.
    ///
    /// # Errors
    ///
    /// The tree cannot be laid out, a tool fails, or what stands at an output
    /// is not a file.
    pub(crate) fn package(
        &self,
        executable: &Path,
        output_dir: &Path,
    ) -> BuildResult<Vec<Package>> {
        self.package_with(executable, output_dir, &mut Publication::run)
    }

    /// [`Self::package`], each tool run through `tool`.
    fn package_with(
        &self,
        executable: &Path,
        output_dir: &Path,
        tool: &mut StagedTool<'_>,
    ) -> BuildResult<Vec<Package>> {
        let name = executable
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| {
                BuildError::Other(format!("{} is not a UTF-8 path", executable.display()))
            })?;
        let mut staged = Vec::with_capacity(self.formats.len());
        for format in &self.formats {
            let file_name = self.file_name(*format, name);
            // As for a macOS bundle, Ctrl-C ends `flui` and the tool together,
            // and the next build of the package removes what they left.
            let mut staging = Publication::begin_file(output_dir, &file_name, None)?;
            staging.allow(PACKING_DEADLINE);
            let scratch = staging.path().to_path_buf();
            let made = self.make(*format, executable, name, &scratch, &mut |program, args| {
                tool(&mut staging, program, args)
            })?;
            staged.push((*format, file_name, staging, made));
        }
        staged
            .into_iter()
            .map(|(format, file_name, staging, made)| {
                let size_bytes = std::fs::metadata(&made)?.len();
                staging.publish(&made)?;
                Ok(Package {
                    format,
                    path: output_dir.join(file_name),
                    size_bytes,
                })
            })
            .collect::<BuildResult<Vec<Package>>>()
    }

    /// The name of the package of the executable `name`.
    fn file_name(&self, format: Format, name: &str) -> String {
        match format {
            Format::AppImage => format!("{name}-{}.AppImage", self.architecture),
            Format::Flatpak => format!("{}.flatpak", self.bundle.identifier),
        }
    }

    /// Make the package in `scratch`: where it stands there.
    fn make(
        &self,
        format: Format,
        executable: &Path,
        name: &str,
        scratch: &Path,
        tool: &mut RunTool<'_>,
    ) -> BuildResult<PathBuf> {
        let root = scratch.join("root");
        match format {
            Format::AppImage => self.appimage(executable, name, &root, scratch, tool),
            Format::Flatpak => self.flatpak(executable, name, &root, scratch, tool),
        }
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
        // `ARCH` picks the runtime, before what the tree's executables say: one
        // left in the environment, or an asset built for another machine, would
        // make a file this architecture cannot start.
        let mut args: Vec<OsString> = vec![
            format!("ARCH={}", self.architecture).into(),
            Format::AppImage.tool().into(),
            "--no-appstream".into(),
        ];
        if let Some(runtime) = &self.appimage_runtime {
            args.extend(["--runtime-file".into(), runtime.clone().into()]);
        }
        args.extend([root.into(), made.clone().into()]);
        tool("env", &args)?;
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
        std::fs::write(root.join("metadata"), metadata(id, &self.architecture))?;
        let mut run = |args: Vec<OsString>| tool(Format::Flatpak.tool(), &args);
        run(build_finish(name, &self.permissions, root))?;
        let repository = scratch.join("repository");
        let architecture: OsString = format!("--arch={}", self.architecture).into();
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

/// The `metadata` a Flatpak build directory starts from: the application and
/// the runtime it runs on.
fn metadata(id: &str, architecture: &str) -> String {
    format!(
        "[Application]\nname={id}\n\
         runtime={RUNTIME}/{architecture}/{RUNTIME_BRANCH}\n\
         sdk={SDK}/{architecture}/{RUNTIME_BRANCH}\n"
    )
}

/// The arguments of `flatpak build-finish` for the build directory `root`,
/// whose application is started by `command`.
fn build_finish(command: &str, permissions: &[FlatpakPermission], root: &Path) -> Vec<OsString> {
    let mut args: Vec<OsString> =
        vec!["build-finish".into(), format!("--command={command}").into()];
    args.extend(WINDOW_PERMISSIONS.map(OsString::from));
    args.extend(
        permissions
            .iter()
            .map(|permission| OsString::from(&permission.0)),
    );
    args.push(root.into());
    args
}

/// Have the host's `flatpak` finish an empty build directory with
/// `permissions`. The values an option takes grow with each release, so the
/// one that will make the package is asked, before the compile.
fn ask_flatpak(
    permissions: &[FlatpakPermission],
    architecture: &str,
    tool: &mut RunTool<'_>,
) -> BuildResult<()> {
    let root = tempfile::tempdir()?;
    std::fs::create_dir(root.path().join("files"))?;
    std::fs::write(
        root.path().join("metadata"),
        metadata("com.example.app", architecture),
    )?;
    let args = build_finish("app", permissions, root.path());
    match tool(Format::Flatpak.tool(), &args) {
        Ok(_) => Ok(()),
        Err(BuildError::CommandFailed { stderr, .. }) => Err(Error::Permissions {
            said: stderr.trim().to_owned(),
        }
        .into()),
        Err(error) => Err(error),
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

    /// A tool that must not be run.
    fn no_tool(program: &str, args: &[OsString]) -> BuildResult<Vec<u8>> {
        panic!("{program} {args:?} was run")
    }

    /// A request for `formats` on a host with every tool, which asks for no
    /// permission.
    fn request<'a>(formats: &'a [Format], tool: &'a mut RunTool<'a>) -> Request<'a> {
        Request {
            formats,
            triple: "x86_64-unknown-linux-gnu",
            permissions: Vec::new(),
            appimage_runtime: None,
            find: &|_| true,
            tool,
        }
    }

    /// The plan `request` gives for `bundle`, which opens a file type and ships
    /// one asset.
    fn plan(request: Request<'_>, bundle: AppBundle) -> BuildResult<Plan> {
        let declarations = Declarations::of_table(
            "notes",
            "schema = 3\n[[file-types]]\nextension = \"note\"\n\
             mime = \"application/x-notes-note\"\nname = \"Note\"\n",
        );
        let asset = PackagedAsset {
            key: "images/logo.svg".to_owned(),
            source: Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"),
        };
        Plan::try_new(request, bundle, declarations, vec![asset])
    }

    fn network() -> Vec<FlatpakPermission> {
        vec![FlatpakPermission::try_from("--share=network".to_owned()).expect("a permission")]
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

    /// What the tools of one package were given.
    struct Packed {
        /// The package's file name.
        name: String,
        /// The files the first tool found.
        files: Vec<String>,
        metadata: Option<String>,
        /// The command lines, with the scratch directory cut.
        ran: Vec<String>,
    }

    /// `args` after `program`, without the directory `scratch` before a path.
    fn line(program: &str, args: &[OsString], scratch: &Path) -> String {
        let args: Vec<_> = args.iter().map(|arg| arg.to_string_lossy()).collect();
        format!("{program} {}", args.join(" ")).replace(&format!("{}/", scratch.display()), "")
    }

    /// Write what a packer whose command line is `line` was asked for.
    fn pack(line: &str, scratch: &Path) {
        for made in ["made.AppImage", "made.flatpak"] {
            if line.contains(made) {
                std::fs::write(scratch.join(made), b"packed").expect("written");
            }
        }
    }

    /// Make the one package of `plan` with tools that write what they are asked
    /// for.
    fn packed(plan: &Plan) -> Packed {
        let output = tempfile::tempdir().expect("temp dir");
        let executable = output.path().join("notes");
        std::fs::write(&executable, b"an ELF").expect("the executable");
        let mut files = Vec::new();
        let mut metadata = None;
        let mut ran = Vec::new();
        let packages = plan
            .package_with(&executable, output.path(), &mut |staging, program, args| {
                assert_eq!(staging.deadline(), PACKING_DEADLINE);
                let root = staging.path().join("root");
                if files.is_empty() {
                    files = tree(&root);
                    metadata = std::fs::read_to_string(root.join("metadata")).ok();
                }
                ran.push(line(program, args, staging.path()));
                pack(ran.last().expect("a line"), staging.path());
                Ok(Vec::new())
            })
            .expect("made");
        let [package] = packages.as_slice() else {
            panic!("{packages:?}")
        };
        assert_eq!(
            std::fs::read(&package.path).expect("the package"),
            b"packed"
        );
        assert_eq!(package.size_bytes, 6);
        let name = package
            .path
            .strip_prefix(output.path())
            .expect("in the output directory");
        Packed {
            name: name.display().to_string(),
            files,
            metadata,
            ran,
        }
    }

    fn icons(prefix: &str) -> Vec<String> {
        ["128x128", "256x256", "512x512"]
            .iter()
            .map(|size| format!("{prefix}/share/icons/hicolor/{size}/apps/com.example.notes.png"))
            .collect()
    }

    /// An AppImage holds the tree under `usr` and, at its root, what its
    /// runtime starts and a file manager shows. The tool is told the
    /// architecture the file is named by.
    #[test]
    fn an_appimage_starts_the_executable_its_assets_are_beside() {
        let runtime = tempfile::NamedTempFile::new().expect("a runtime file");
        let named = runtime.path().as_os_str().to_owned();
        for (runtime, option) in [
            (None, String::new()),
            (Some(OsString::new()), String::new()),
            (
                Some(named.clone()),
                format!("--runtime-file {} ", named.display()),
            ),
        ] {
            let mut unused = no_tool;
            let request = Request {
                appimage_runtime: runtime,
                permissions: network(),
                ..request(&[Format::AppImage], &mut unused)
            };
            let packed = packed(&plan(request, notes()).expect("a plan"));
            assert_eq!(packed.name, "notes-x86_64.AppImage");
            let mut expected = vec![
                ".DirIcon".to_owned(),
                "AppRun -> usr/bin/notes".to_owned(),
                "com.example.notes.desktop".to_owned(),
                "com.example.notes.png".to_owned(),
                "usr/bin/flui_assets/images/logo.svg".to_owned(),
                "usr/bin/notes".to_owned(),
                "usr/share/applications/com.example.notes.desktop".to_owned(),
            ];
            expected.extend(icons("usr"));
            expected.push("usr/share/mime/packages/com.example.notes.xml".to_owned());
            assert_eq!(packed.files, expected);
            assert_eq!(
                packed.ran,
                [format!(
                    "env ARCH=x86_64 appimagetool --no-appstream {option}root made.AppImage"
                )]
            );
        }
    }

    /// A Flatpak names the runtime it runs on and asks the sandbox for a
    /// window, the GPU and what the project adds, and no more. `flatpak` is
    /// asked about those before the build.
    #[test]
    fn a_flatpak_asks_for_a_window_and_what_the_project_names() {
        let finish = "--share=ipc --socket=wayland --socket=fallback-x11 --device=dri \
                      --share=network";
        let mut asked = Vec::new();
        let mut tool = |program: &str, args: &[OsString]| {
            let root = Path::new(args.last().expect("the build directory"));
            assert_eq!(tree(root), ["metadata"]);
            assert!(root.join("files").is_dir());
            asked.push(line(program, args, root.parent().expect("a parent")));
            Ok(Vec::new())
        };
        let request = Request {
            permissions: network(),
            ..request(&[Format::Flatpak], &mut tool)
        };
        let plan = plan(request, notes()).expect("a plan");
        let packed = packed(&plan);
        let [asked] = asked.as_slice() else {
            panic!("{asked:?}")
        };
        assert!(
            asked.starts_with(&format!("flatpak build-finish --command=app {finish} ")),
            "{asked}"
        );
        assert_eq!(packed.name, "com.example.notes.flatpak");
        let mut expected = vec![
            "files/bin/flui_assets/images/logo.svg".to_owned(),
            "files/bin/notes".to_owned(),
            "files/share/applications/com.example.notes.desktop".to_owned(),
        ];
        expected.extend(icons("files"));
        expected.push("files/share/mime/packages/com.example.notes.xml".to_owned());
        expected.push("metadata".to_owned());
        assert_eq!(packed.files, expected);
        assert_eq!(
            packed.metadata.as_deref(),
            Some(
                "[Application]\nname=com.example.notes\n\
                 runtime=org.freedesktop.Platform/x86_64/26.08\n\
                 sdk=org.freedesktop.Sdk/x86_64/26.08\n"
            )
        );
        assert_eq!(
            packed.ran,
            [
                format!("flatpak build-finish --command=notes {finish} root"),
                "flatpak build-export --arch=x86_64 repository root stable".to_owned(),
                "flatpak build-bundle --arch=x86_64 \
                 --runtime-repo=https://dl.flathub.org/repo/flathub.flatpakrepo repository \
                 made.flatpak com.example.notes stable"
                    .to_owned(),
            ]
        );
    }

    /// What neither format can do without is asked for before the compile.
    #[test]
    fn a_package_no_tool_would_make_is_refused_before_the_build() {
        let both = [Format::AppImage, Format::Flatpak];
        let refused = |request: Request<'_>, bundle: AppBundle| {
            plan(request, bundle).err().expect("refused").to_string()
        };
        let mut undeclared = notes();
        undeclared.declared = false;
        let mut no_icon = notes();
        no_icon.icon = None;
        let mut short = notes();
        short.identifier = "example.notes".to_owned();
        for (bundle, wanted) in [
            (undeclared, "[app] id"),
            (no_icon, "[app] icon"),
            (short.clone(), "three labels"),
        ] {
            let said = refused(request(&both, &mut no_tool), bundle);
            assert!(said.contains(wanted), "{said}");
        }
        assert!(plan(request(&[Format::AppImage], &mut no_tool), short).is_ok());
        for missing in ["appimagetool", "flatpak"] {
            let mut unused = no_tool;
            let request = Request {
                find: &|tool| tool != missing,
                ..request(&both, &mut unused)
            };
            let said = refused(request, notes());
            assert!(said.contains(missing), "{said}");
        }
        let no_file = || Some(OsString::from("/no/such/runtime"));
        let said = refused(
            Request {
                appimage_runtime: no_file(),
                ..request(&both, &mut no_tool)
            },
            notes(),
        );
        assert!(
            said.contains(APPIMAGE_RUNTIME_ENV) && said.contains("/no/such/runtime"),
            "{said}"
        );
        let mut unused = no_tool;
        let flatpak_alone = Request {
            appimage_runtime: no_file(),
            ..request(&[Format::Flatpak], &mut unused)
        };
        assert!(plan(flatpak_alone, notes()).is_ok());
        // What an option takes is for `flatpak` to say, in its own words.
        let mut tool = |_: &str, _: &[OsString]| {
            Err(BuildError::CommandFailed {
                command: "flatpak build-finish".to_owned(),
                exit_code: 1,
                stderr: "error: Unknown share type mesh\n".to_owned(),
            })
        };
        let said = refused(
            Request {
                permissions: network(),
                ..request(&both, &mut tool)
            },
            notes(),
        );
        assert!(
            said.contains("[linux] flatpak_permissions")
                && said.ends_with("error: Unknown share type mesh"),
            "{said}"
        );
    }

    /// When one format fails, no package is replaced: neither the earlier one
    /// of that format nor the one already made of the other.
    #[test]
    fn a_format_that_fails_leaves_every_earlier_package() {
        let output = tempfile::tempdir().expect("temp dir");
        let executable = output.path().join("notes");
        std::fs::write(&executable, b"an ELF").expect("the executable");
        let earlier = ["com.example.notes.flatpak", "notes-x86_64.AppImage"];
        for name in earlier {
            std::fs::write(output.path().join(name), b"earlier").expect("a package");
        }
        let both = [Format::AppImage, Format::Flatpak];
        let plan = plan(request(&both, &mut no_tool), notes()).expect("a plan");
        for (fails, left) in [(true, b"earlier".as_slice()), (false, b"packed")] {
            let answer =
                plan.package_with(&executable, output.path(), &mut |staging, program, args| {
                    let line = line(program, args, staging.path());
                    if fails && line.contains("build-bundle") {
                        return Err(BuildError::Other("a full disk".to_owned()));
                    }
                    pack(&line, staging.path());
                    Ok(Vec::new())
                });
            assert_eq!(answer.is_err(), fails, "{answer:?}");
            for name in earlier {
                let package = std::fs::read(output.path().join(name)).expect("a package");
                assert_eq!(package, left, "{name}");
            }
            assert_eq!(tree(output.path()), [earlier[0], "notes", earlier[1]]);
        }
    }

    /// A permission reaches the command line of `flatpak build-finish`, so only
    /// an option that changes the sandbox is taken.
    #[test]
    fn a_permission_is_an_option_that_changes_the_sandbox() {
        for (permission, taken) in [
            ("--share=network", true),
            ("--filesystem=xdg-documents:ro", true),
            ("--env=A=b", true),
            ("--no-talk-name=org.freedesktop.Notifications", true),
            ("--usb=vnd:0123+dev:4567", true),
            ("--command=sh", false),
            ("--runtime=org.example.Platform", false),
            ("--env-fd=3", false),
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
