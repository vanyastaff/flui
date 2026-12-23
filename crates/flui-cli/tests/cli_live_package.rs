//! A store's package installed and started where its users have it.
//!
//! `flui create` a counter, package it as a release does, install the package
//! with the platform's own tools and press Increment in the running
//! application. Each scenario is gated behind the variable that names its
//! device, because it builds, installs and launches a real application;
//! `.github/workflows/store-packages.yml` sets it on each runner.
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use serde_json::Value;
use tempfile::TempDir;

use crate::cli_live_agent::{counter_project, flui};

/// How long an installed application may take to show its window, and the
/// count to change after the press.
const SETTLE: Duration = Duration::from_secs(120);

/// The name of the project `flui create` writes.
const PROJECT: &str = "flui_live_package";

/// The stdout of `command`, which must succeed.
fn stdout_of(command: &mut Command) -> String {
    let output = command
        .output()
        .unwrap_or_else(|error| panic!("{command:?}: {error}"));
    assert!(
        output.status.success(),
        "{command:?} exited with {}:\n{}{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// The artifacts of `kinds` that `build`, a `flui --json build`, reports.
fn built<const N: usize>(build: &mut Command, kinds: [&str; N]) -> [Value; N] {
    let said = stdout_of(build.env("CARGO_NET_OFFLINE", "true"));
    let done = said
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|event| event["event"] == "build.done")
        .unwrap_or_else(|| panic!("the build never ended:\n{said}"));
    let artifacts = done["artifacts"].as_array().expect("the artifacts");
    kinds.map(|kind| {
        let made = artifacts
            .iter()
            .find(|artifact| artifact["kind"] == kind)
            .unwrap_or_else(|| panic!("the build reported no {kind}:\n{said}"));
        eprintln!("package: {made}");
        made.clone()
    })
}

/// An Android device and the tools that reach it.
struct Device {
    serial: String,
    /// `bundletool-all.jar`, which makes and installs the APKs Google Play
    /// would serve this device.
    bundletool: PathBuf,
}

impl Device {
    /// The device `FLUI_CLI_LIVE_BUNDLE` names and the jar `BUNDLETOOL_JAR`
    /// does.
    fn from_env() -> Option<Self> {
        Some(Self {
            serial: std::env::var("FLUI_CLI_LIVE_BUNDLE").ok()?,
            bundletool: std::env::var_os("BUNDLETOOL_JAR")
                .expect("FLUI_CLI_LIVE_BUNDLE needs BUNDLETOOL_JAR, the path of bundletool-all.jar")
                .into(),
        })
    }

    fn adb(&self, args: &[&str]) -> String {
        stdout_of(Command::new("adb").args(["-s", &self.serial]).args(args))
    }

    fn bundletool(&self, args: &[&str]) -> String {
        stdout_of(
            Command::new("java")
                .arg("-jar")
                .arg(&self.bundletool)
                .args(args),
        )
    }

    /// The accessibility nodes on screen, or `None` while UI Automator finds
    /// no idle window to read.
    fn nodes(&self) -> Option<Vec<Node>> {
        const DUMP: &str = "/data/local/tmp/flui-window.xml";
        let dumped = Command::new("adb")
            .args(["-s", &self.serial, "shell", "uiautomator", "dump", DUMP])
            .output()
            .expect("run adb");
        if !String::from_utf8_lossy(&dumped.stdout).contains(DUMP) {
            return None;
        }
        let xml = self.adb(&["exec-out", "cat", DUMP]);
        let document = roxmltree::Document::parse(&xml)
            .unwrap_or_else(|error| panic!("UI Automator's dump: {error}\n{xml}"));
        Some(document.descendants().filter_map(Node::read).collect())
    }

    /// The first node `wanted` accepts within [`SETTLE`]; a failure shows the
    /// last nodes read and what the application logged.
    fn wait_for(&self, what: &str, wanted: impl Fn(&Node) -> bool) -> Node {
        let deadline = Instant::now() + SETTLE;
        loop {
            let nodes = self.nodes();
            if let Some(found) = nodes.iter().flatten().find(|node| wanted(node)) {
                return found.clone();
            }
            assert!(
                Instant::now() < deadline,
                "no {what} within {SETTLE:?}; on screen: {nodes:#?}\n{}",
                self.adb(&["logcat", "-d", "-t", "2000", "AconfigPackage:S", "*:I"])
            );
            std::thread::sleep(Duration::from_secs(1));
        }
    }
}

/// One accessibility node: what it says and where it is.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Node {
    package: String,
    label: String,
    center: (i32, i32),
}

impl Node {
    fn read(node: roxmltree::Node<'_, '_>) -> Option<Self> {
        let label = ["text", "content-desc"]
            .into_iter()
            .filter_map(|name| node.attribute(name))
            .find(|value| !value.is_empty())?;
        // `[left,top][right,bottom]`
        let edges: Vec<i32> = node
            .attribute("bounds")?
            .split(|separator: char| !separator.is_ascii_digit() && separator != '-')
            .filter_map(|edge| edge.parse().ok())
            .collect();
        let &[left, top, right, bottom] = edges.as_slice() else {
            return None;
        };
        Some(Self {
            package: node.attribute("package")?.to_owned(),
            label: label.to_owned(),
            center: (i32::midpoint(left, right), i32::midpoint(top, bottom)),
        })
    }
}

/// The upload key's keystore, in the project, and its alias there.
const KEYSTORE: &str = "upload.jks";
const UPLOAD_KEY: &str = "upload";

/// Gives `project` an upload key of its own, as `[signing.android]` names one,
/// and answers the password of its keystore.
fn sign_with_an_upload_key(project: &Path) -> &'static str {
    const PASSWORD: &str = "a-throwaway-password";
    stdout_of(Command::new("keytool").current_dir(project).args([
        "-genkeypair",
        "-keystore",
        KEYSTORE,
        "-storepass",
        PASSWORD,
        "-alias",
        UPLOAD_KEY,
        "-keyalg",
        "RSA",
        "-keysize",
        "4096",
        "-validity",
        "10000",
        "-dname",
        "CN=FLUI store package test",
    ]));
    let mut manifest = std::fs::File::options()
        .append(true)
        .open(project.join("flui.toml"))
        .expect("flui.toml");
    manifest
        .write_all(
            format!("\n[signing.android]\nkeystore = \"{KEYSTORE}\"\nalias = \"{UPLOAD_KEY}\"\n")
                .as_bytes(),
        )
        .expect("name the key");
    PASSWORD
}

/// The app bundle of a release, taken the way it reaches a user: Google's own
/// `bundletool` accepts it, makes the APKs Google Play would serve this device
/// and installs them, and the application draws, answers a tap and reads the
/// new count on a kernel with 16 KB pages, where a library aligned to 4 KB
/// does not load.
#[test]
fn a_release_bundle_runs_on_a_device_with_16_kb_pages() {
    let Some(device) = Device::from_env() else {
        eprintln!(
            "skipping a_release_bundle_runs_on_a_device_with_16_kb_pages: set FLUI_CLI_LIVE_BUNDLE \
             to the adb serial of a device with 16 KB pages, and BUNDLETOOL_JAR"
        );
        return;
    };
    assert_eq!(
        device.adb(&["shell", "getconf", "PAGE_SIZE"]).trim(),
        "16384",
        "{} is no device with 16 KB pages",
        device.serial
    );

    let workdir = TempDir::new().expect("scaffold workdir");
    let project = counter_project(workdir.path(), PROJECT);
    let password = sign_with_an_upload_key(&project);
    let [bundle] = built(
        flui()
            .current_dir(&project)
            .env("FLUI_ANDROID_KEYSTORE_PASSWORD", password)
            .args(["--json", "build", "android", "--release", "--aab"])
            .args(["--abi", "arm64-v8a", "--abi", "x86_64"]),
        ["aab"],
    );
    assert_eq!(bundle["signing"], "application-key", "{bundle}");
    let bundle = bundle["path"].as_str().expect("a path");

    let verified = stdout_of(Command::new("jarsigner").args(["-verify", bundle]));
    assert!(verified.contains("jar verified."), "{verified}");
    let flag = |name: &str, value: &str| format!("--{name}={value}");
    device.bundletool(&["validate", &flag("bundle", bundle)]);
    let config = device.bundletool(&["dump", "config", &flag("bundle", bundle)]);
    assert!(config.contains("PAGE_ALIGNMENT_16K"), "{config}");

    let apks = workdir.path().join("counter.apks");
    let apks = apks.to_str().expect("a UTF-8 temporary directory");
    let on_device = flag("device-id", &device.serial);
    let keystore = project.join(KEYSTORE);
    device.bundletool(&[
        "build-apks",
        &flag("bundle", bundle),
        &flag("output", apks),
        // Without a key `bundletool` leaves the APKs unsigned, and no device installs them.
        &flag(
            "ks",
            keystore.to_str().expect("a UTF-8 temporary directory"),
        ),
        &flag("ks-pass", &format!("pass:{password}")),
        &flag("ks-key-alias", UPLOAD_KEY),
        "--connected-device",
        &on_device,
    ]);
    device.bundletool(&["install-apks", &flag("apks", apks), &on_device]);

    let listing = device.bundletool(&["dump", "manifest", &flag("bundle", bundle)]);
    let Some((package, _)) = listing
        .split_once("package=\"")
        .and_then(|(_, rest)| rest.split_once('"'))
    else {
        panic!("the bundle's manifest names no package:\n{listing}");
    };
    let installed = device.adb(&["shell", "pm", "path", package]);
    assert!(
        installed.contains("split_config.x86_64.apk") && !installed.contains("arm64"),
        "the device was served another ABI's libraries, or every ABI's:\n{installed}"
    );

    let component = format!("{package}/dev.flui.platform.FluiActivity");
    let started = device.adb(&["shell", "am", "start", "-W", "-n", &component]);
    assert!(started.contains("Status: ok"), "{started}");
    let shows =
        |label: &'static str| move |node: &Node| node.package == package && node.label == label;
    device.wait_for("count of 0", shows("0"));
    let increment = device.wait_for("Increment button", shows("Increment"));
    let (x, y) = increment.center;
    device.adb(&["shell", "input", "tap", &x.to_string(), &y.to_string()]);
    device.wait_for("count of 1", shows("1"));
}

/// Gives `project` an icon, as `[app] icon` names one.
fn name_an_icon(project: &Path) {
    image::RgbImage::from_pixel(1024, 1024, image::Rgb([0x12, 0x5b, 0xd6]))
        .save(project.join("icon.png"))
        .expect("an icon");
    let manifest = std::fs::read_to_string(project.join("flui.toml")).expect("flui.toml");
    std::fs::write(
        project.join("flui.toml"),
        manifest.replacen("[app]\n", "[app]\nicon = \"icon.png\"\n", 1),
    )
    .expect("name the icon");
}

/// What App Store Connect reads of an iOS release before anyone installs it:
/// the archive holds the application under `Payload/`, built for a device,
/// its icon in an asset catalog `Info.plist` names, and the SDK that made it.
/// The archive is unsigned, since no runner holds a distribution certificate,
/// so no device takes it and none is asked to.
#[test]
fn an_ios_release_is_archived_with_what_app_store_connect_reads() {
    if std::env::var_os("FLUI_CLI_LIVE_IPA").is_none() {
        eprintln!(
            "skipping an_ios_release_is_archived_with_what_app_store_connect_reads: set \
             FLUI_CLI_LIVE_IPA=1 on a Mac with Xcode and the aarch64-apple-ios target"
        );
        return;
    }
    let workdir = TempDir::new().expect("scaffold workdir");
    let project = counter_project(workdir.path(), PROJECT);
    name_an_icon(&project);

    let [archive] = built(
        flui()
            .current_dir(&project)
            .args(["--json", "build", "ios", "--release", "--ipa"]),
        ["ipa"],
    );
    assert_eq!(archive["signing"], "unsigned", "{archive}");
    let unpacked = workdir.path().join("unpacked");
    stdout_of(
        Command::new("ditto")
            .args(["-x", "-k", archive["path"].as_str().expect("a path")])
            .arg(&unpacked),
    );
    let app = unpacked.join("Payload").join(format!("{PROJECT}.app"));

    let info = |key: &str| {
        stdout_of(
            Command::new("plutil")
                .args(["-extract", key, "raw", "-o", "-"])
                .arg(app.join("Info.plist")),
        )
        .trim()
        .to_owned()
    };
    let sdk = stdout_of(Command::new("xcrun").args(["--sdk", "iphoneos", "--show-sdk-version"]));
    assert_eq!(info("DTSDKName"), format!("iphoneos{}", sdk.trim()));
    assert_eq!(info("DTPlatformName"), "iphoneos");
    assert!(
        info("DTXcode")
            .parse::<u32>()
            .is_ok_and(|xcode| xcode >= 2600)
    );
    assert_eq!(
        info("CFBundleIcons.CFBundlePrimaryIcon.CFBundleIconName"),
        "AppIcon"
    );
    let catalog = stdout_of(
        Command::new("xcrun")
            .args(["assetutil", "--info"])
            .arg(app.join("Assets.car")),
    );
    assert!(catalog.contains("\"Name\" : \"AppIcon\""), "{catalog}");
    let executable = app.join(info("CFBundleExecutable"));
    let architectures = stdout_of(
        Command::new("xcrun")
            .args(["lipo", "-archs"])
            .arg(&executable),
    );
    assert_eq!(architectures.trim(), "arm64");
    // The archive keeps the permissions: an application whose executable
    // cannot be executed installs and never starts.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&executable)
            .expect("the executable")
            .permissions()
            .mode();
        assert_eq!(mode & 0o111, 0o111, "{mode:o}");
    }
}

/// A window of an application on the X11 desktop `DISPLAY` names, which runs
/// a window manager that gives a new window the keyboard.
struct Window {
    id: String,
}

impl Window {
    /// The window whose class is `class`, once `application` shows it.
    fn of(class: &str, application: &mut Child) -> Self {
        let deadline = Instant::now() + SETTLE;
        loop {
            let found = Command::new("xdotool")
                .args(["search", "--onlyvisible", "--class", class])
                .output()
                .expect("run xdotool");
            if let Some(id) = String::from_utf8_lossy(&found.stdout).lines().next() {
                return Self { id: id.to_owned() };
            }
            let ended = application.try_wait().expect("the application's state");
            assert!(ended.is_none(), "it ended with no window: {ended:?}");
            assert!(
                Instant::now() < deadline,
                "no window of {class} within {SETTLE:?}"
            );
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    fn pixels(&self) -> Vec<u8> {
        let shot = Command::new("import")
            .args(["-window", &self.id, "-depth", "8", "rgb:-"])
            .output()
            .expect("run import");
        assert!(shot.status.success(), "{shot:?}");
        shot.stdout
    }

    /// What the window shows once it draws something `wanted` takes and two
    /// captures half a second apart agree.
    fn settled(&self, what: &str, wanted: impl Fn(&[u8]) -> bool) -> Vec<u8> {
        let deadline = Instant::now() + SETTLE;
        let mut last = self.pixels();
        loop {
            std::thread::sleep(Duration::from_millis(500));
            let now = self.pixels();
            if now == last && wanted(&now) {
                return now;
            }
            last = now;
            assert!(
                Instant::now() < deadline,
                "the window did not settle on {what} within {SETTLE:?}"
            );
        }
    }
}

/// A running application, killed when a scenario ends before it does.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        // Answers with an error for a process already reaped.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Starts `package`, presses Increment by the keyboard and closes the window:
/// the application draws, answers each of two presses with another picture, so
/// a button left shown as pressed is no count, and ends as one a user closed
/// does.
fn press_increment_and_close(package: &mut Command, class: &str) {
    let mut application = Running(
        package
            .env_remove("WAYLAND_DISPLAY")
            .spawn()
            .unwrap_or_else(|error| panic!("{package:?}: {error}")),
    );
    let window = Window::of(class, &mut application.0);
    let key = |key: &str| {
        stdout_of(Command::new("xdotool").args(["key", key]));
    };
    let drawn = window.settled("a drawn counter", |shot| {
        let first = &shot[..3];
        shot.as_chunks::<3>().0.iter().any(|pixel| pixel != first)
    });
    key("Tab");
    let focused = window.settled("a focused button", |shot| shot != drawn);
    key("space");
    let one = window.settled("a count of one", |shot| shot != focused);
    key("space");
    window.settled("a count of two", |shot| shot != one && shot != focused);
    // The window manager's own chord, which asks the application to close.
    key("alt+F4");
    let deadline = Instant::now() + SETTLE;
    let ended = loop {
        if let Some(status) = application.0.try_wait().expect("the application's state") {
            break status;
        }
        assert!(Instant::now() < deadline, "it outlived its window");
        std::thread::sleep(Duration::from_millis(200));
    };
    assert!(ended.success(), "{package:?} ended with {ended}");
}

/// An application installed for this user with `flatpak`, removed when the
/// scenario ends, as it does on a failure too.
struct Installed<'a>(&'a str);

impl<'a> Installed<'a> {
    fn from(bundle: &Path, id: &'a str) -> Self {
        stdout_of(
            Command::new("flatpak")
                .args(["--user", "install", "--assumeyes", "--noninteractive"])
                .arg(bundle),
        );
        // An installation that failed is not this scenario's to remove.
        Self(id)
    }

    /// What `flatpak info` answers to `question`.
    fn info(&self, question: &str) -> String {
        stdout_of(Command::new("flatpak").args(["--user", "info", question, self.0]))
    }
}

impl Drop for Installed<'_> {
    fn drop(&mut self) {
        let removed = Command::new("flatpak")
            .args(["--user", "uninstall", "--assumeyes", self.0])
            .output();
        if !matches!(&removed, Ok(output) if output.status.success()) {
            eprintln!("{} is still installed: {removed:?}", self.0);
        }
    }
}

/// The two packages a Linux application ships as outside a distribution run
/// as their users have them: the AppImage started as a file, the Flatpak
/// bundle installed with the runtime it names and started in its sandbox.
/// Each draws, answers two presses and closes.
#[test]
fn a_linux_release_runs_as_an_appimage_and_as_a_flatpak() {
    if std::env::var_os("FLUI_CLI_LIVE_LINUX").is_none() {
        eprintln!(
            "skipping a_linux_release_runs_as_an_appimage_and_as_a_flatpak: set \
             FLUI_CLI_LIVE_LINUX=1 on an X11 desktop with a window manager, appimagetool, \
             flatpak, xdotool and ImageMagick"
        );
        return;
    }
    let workdir = TempDir::new().expect("scaffold workdir");
    let project = counter_project(workdir.path(), PROJECT);
    name_an_icon(&project);
    // What the project adds of its own reaches the package: a file it ships and
    // a permission of the sandbox.
    std::fs::create_dir_all(project.join("assets")).expect("the assets");
    std::fs::write(project.join("assets").join("note.txt"), "a note").expect("an asset");
    std::fs::OpenOptions::new()
        .append(true)
        .open(project.join("flui.toml"))
        .and_then(|mut manifest| {
            manifest.write_all(b"\n[linux]\nflatpak_permissions = [\"--share=network\"]\n")
        })
        .expect("ask for the network");
    let packages = built(
        flui().current_dir(&project).args([
            "--json",
            "build",
            "linux",
            "--release",
            "--appimage",
            "--flatpak",
        ]),
        ["appimage", "flatpak"],
    );
    let [appimage, bundle] = packages
        .each_ref()
        .map(|package| Path::new(package["path"].as_str().expect("a path")));
    let id = bundle
        .file_stem()
        .and_then(|id| id.to_str())
        .expect("a bundle named by the application's id");

    press_increment_and_close(&mut Command::new(appimage), id);

    let installed = Installed::from(bundle, id);
    let location = PathBuf::from(installed.info("--show-location").trim());
    assert_eq!(
        std::fs::read_to_string(location.join("files/bin/flui_assets/assets/note.txt"))
            .expect("the asset beside the executable"),
        "a note"
    );
    let permissions = installed.info("--show-permissions");
    let shared = permissions
        .lines()
        .find_map(|line| line.strip_prefix("shared="))
        .unwrap_or_else(|| panic!("no share in:\n{permissions}"));
    assert!(
        shared.split(';').any(|share| share == "network"),
        "{permissions}"
    );
    press_increment_and_close(Command::new("flatpak").args(["--user", "run", id]), id);
}

/// Windows PowerShell running `script`, whose functions are the module that
/// installs packages and the UI Automation client; both are part of Windows
/// and of no newer PowerShell, whose modules it must not find first. The first
/// failing command ends it.
fn powershell(script: &str) -> Command {
    let mut command = Command::new("powershell.exe");
    command.env_remove("PSModulePath");
    command.args(["-NoProfile", "-NonInteractive", "-Command"]);
    command.arg(format!("$ErrorActionPreference = 'Stop'\n{script}"));
    command
}

/// The subject of the certificate the MSIX scenario signs with.
const PUBLISHER: &str = "CN=FLUI store package test";

/// Takes the MSIX scenario's package and certificate off the machine, on
/// every exit from it.
struct Uninstall;

impl Drop for Uninstall {
    fn drop(&mut self) {
        let removed = powershell(
            "Get-AppxPackage | Where-Object Publisher -eq $env:PUBLISHER | Remove-AppxPackage
             Get-ChildItem Cert:\\LocalMachine\\TrustedPeople, Cert:\\CurrentUser\\My |
                 Where-Object Subject -eq $env:PUBLISHER | Remove-Item",
        )
        .env("PUBLISHER", PUBLISHER)
        .output();
        if !removed.as_ref().is_ok_and(|output| output.status.success()) {
            eprintln!("the package or its certificate is still installed: {removed:?}");
        }
    }
}

/// Makes a certificate for `PUBLISHER`, `signing.pfx` under `$env:PASSWORD`,
/// which this machine trusts as it does a store's.
const CERTIFICATE: &str = "
$certificate = New-SelfSignedCertificate -Type Custom -Subject $env:PUBLISHER `
    -KeyUsage DigitalSignature -CertStoreLocation Cert:\\CurrentUser\\My `
    -TextExtension @('2.5.29.37={text}1.3.6.1.5.5.7.3.3', '2.5.29.19={text}')
$password = ConvertTo-SecureString $env:PASSWORD -AsPlainText -Force
Export-PfxCertificate -Cert $certificate -FilePath signing.pfx -Password $password
Export-Certificate -Cert $certificate -FilePath signing.cer
Import-Certificate -FilePath signing.cer -CertStoreLocation Cert:\\LocalMachine\\TrustedPeople";

/// Installs `$env:PACKAGE`, starts the application from its Start entry,
/// presses Increment once and closes it. The window is found by the process
/// Windows started out of the package's directory; it has to be the main
/// window of that process, the one the script closes. An exit code other than
/// 0 fails the script.
const PRESS: &str = "
Add-AppxPackage $env:PACKAGE
$installed = Get-AppxPackage | Where-Object Publisher -eq $env:PUBLISHER
Start-Process \"shell:AppsFolder\\$($installed.PackageFamilyName)!App\"

Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$deadline = (Get-Date).AddSeconds([int]$env:SETTLE)
function Wait-For($what, $answer) {
    while ($true) {
        $found = $null
        $refusal = ''
        try { $found = & $answer } catch { $refusal = \": $_\" }
        if ($found) { return $found }
        if ((Get-Date) -gt $deadline) { throw \"no $what within $env:SETTLE s$refusal\" }
        Start-Sleep -Milliseconds 500
    }
}
function Named($name) {
    [Windows.Automation.PropertyCondition]::new(
        [Windows.Automation.AutomationElement]::NameProperty, $name)
}
$started = Wait-For 'process out of the package' {
    Get-CimInstance Win32_Process |
        Where-Object ExecutablePath -like \"$($installed.InstallLocation)\\*\"
}
$process = Get-Process -Id $started.ProcessId
# Held from now on, so the exit code outlives the process.
$null = $process.Handle
$own = [Windows.Automation.PropertyCondition]::new(
    [Windows.Automation.AutomationElement]::ProcessIdProperty, $process.Id)
$window = Wait-For 'window with an Increment button' {
    [Windows.Automation.AutomationElement]::RootElement.FindAll('Children', $own) |
        Where-Object { $_.FindFirst('Descendants', (Named 'Increment')) }
}
function Wait-Node($name) {
    Wait-For \"node named $name\" { $window.FindFirst('Descendants', (Named $name)) }
}
$null = Wait-Node '0'
$button = Wait-Node 'Increment'
$button.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern).Invoke()
$null = Wait-Node '1'
$process.Refresh()
if ($process.MainWindowHandle -ne $window.Current.NativeWindowHandle) {
    throw \"another window stands before the application's: $($process.MainWindowTitle)\"
}
$null = $process.CloseMainWindow()
if (-not $process.WaitForExit(1000 * $env:SETTLE)) { throw 'it outlived its window' }
if ($process.ExitCode -ne 0) { throw \"it ended with $($process.ExitCode)\" }
\"pressed and closed $($started.ExecutablePath)\"";

/// The subsystem the Windows executable at `path` is linked for: Windows opens
/// a console for one of `IMAGE_SUBSYSTEM_WINDOWS_CUI`.
fn subsystem(path: &Path) -> object::pe::Subsystem {
    use object::read::pe::{ImageNtHeaders as _, ImageOptionalHeader as _, PeFile64};

    let image = std::fs::read(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    PeFile64::parse(&*image)
        .expect("a 64-bit Windows executable")
        .nt_headers()
        .optional_header()
        .subsystem()
}

/// An MSIX package of a release installs as a user's does, by the signature
/// the machine trusts: the application starts from its entry in the Start
/// menu, out of the directory Windows keeps packages in, and reads the new
/// count after a press, with no console beside its window. It installs a
/// certificate for the whole machine while it runs, so it needs an
/// administrator, and Windows shows the window on the user's desktop, so the
/// test runs there too.
#[test]
fn a_windows_release_installs_from_its_package() {
    const PASSWORD: &str = "a-throwaway-password";
    if std::env::var_os("FLUI_CLI_LIVE_MSIX").is_none() {
        eprintln!(
            "skipping a_windows_release_installs_from_its_package: set FLUI_CLI_LIVE_MSIX=1 and \
             FLUI_TEST_VISIBLE_DESKTOP=1 as an administrator of a Windows machine with the Windows \
             SDK"
        );
        return;
    }
    let workdir = TempDir::new().expect("scaffold workdir");
    let project = counter_project(workdir.path(), PROJECT);
    let _uninstall = Uninstall;
    stdout_of(
        powershell(CERTIFICATE)
            .current_dir(&project)
            .env("PUBLISHER", PUBLISHER)
            .env("PASSWORD", PASSWORD),
    );
    writeln!(
        std::fs::File::options()
            .append(true)
            .open(project.join("flui.toml"))
            .expect("flui.toml"),
        "\n[signing.windows]\npublisher = \"{PUBLISHER}\"\ncertificate = \"signing.pfx\""
    )
    .expect("name the key");

    let [package] = built(
        flui()
            .current_dir(&project)
            .env("FLUI_WINDOWS_CERTIFICATE_PASSWORD", PASSWORD)
            .args(["--json", "build", "windows", "--release", "--msix"]),
        ["msix"],
    );
    assert_eq!(package["signing"], "signed", "{package}");
    let package = Path::new(package["path"].as_str().expect("a path"));
    let layout = package.with_file_name("msix").join("layout");
    assert_eq!(
        subsystem(&layout.join(PROJECT).with_extension("exe")),
        object::pe::IMAGE_SUBSYSTEM_WINDOWS_GUI
    );
    let pressed = stdout_of(
        powershell(PRESS)
            .env("PACKAGE", package)
            .env("PUBLISHER", PUBLISHER)
            .env("SETTLE", SETTLE.as_secs().to_string()),
    );
    eprintln!("{pressed}");
}
