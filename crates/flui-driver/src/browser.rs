//! A browser driven over two pipes that this process alone holds (ADR-0531 §1).
//!
//! A Chromium started with `--remote-debugging-pipe` listens on no port: it reads its commands from one pipe
//! and writes its messages to another, each ended by a NUL, so no other process of the machine can
//! drive it, and it ends once they close. [`on_pipes`] is the command that starts one so on Unix,
//! which `flui run --agent` shares, and [`parse`] reads its messages.
//!
//! The Chrome lane starts its browser here on every host, headless and in a profile of its own that goes with
//! it. `FLUI_CHROME` names another executable than the one in the usual place.

use serde_json::Value;

/// The bytes of a `\uXXXX` escape.
const ESCAPE: usize = 6;

/// A browser's `message` as JSON; `None` for one that is not.
///
/// What a page puts in a string reaches the driver as the browser writes it, whichever site the tab shows,
/// so no string of a page's may end the session: half a surrogate pair, which JavaScript allows in a
/// string and the browser escapes as it stands (`"\ud83d"`), is read as U+FFFD, as
/// `String.prototype.toWellFormed` makes it.
#[must_use]
pub fn parse(message: &[u8]) -> Option<Value> {
    if let Ok(value) = serde_json::from_slice(message) {
        return Some(value);
    }
    let mut mended = message.to_vec();
    mend_surrogates(&mut mended);
    serde_json::from_slice(&mended).ok()
}

/// Writes `\ufffd` over each escape in `json` that names half of a surrogate pair without the other
/// half beside it.
fn mend_surrogates(json: &mut [u8]) {
    let mut at = 0;
    while at < json.len() {
        if json[at] != b'\\' {
            at += 1;
            continue;
        }
        at += match escaped(json, at) {
            // Any other escape is its backslash and one more byte.
            None => 2,
            Some(0xD800..=0xDBFF)
                if matches!(escaped(json, at + ESCAPE), Some(0xDC00..=0xDFFF)) =>
            {
                2 * ESCAPE
            }
            Some(0xD800..=0xDFFF) => {
                json[at..at + ESCAPE].copy_from_slice(b"\\ufffd");
                ESCAPE
            }
            Some(_) => ESCAPE,
        };
    }
}

/// The code unit the `\uXXXX` escape at `at` names; `None` where none is.
fn escaped(json: &[u8], at: usize) -> Option<u16> {
    let digits = json.get(at..at + ESCAPE)?.strip_prefix(b"\\u")?;
    digits.iter().try_fold(0, |unit: u16, &digit| {
        let digit = char::from(digit).to_digit(16)?;
        Some((unit << 4) | u16::try_from(digit).ok()?)
    })
}

/// The command that starts the browser at `executable` on the pipes the command is given as its stdin (what
/// the browser reads) and stdout (what it writes). The caller adds the browser's arguments,
/// `--remote-debugging-pipe` among them.
///
/// A browser reads descriptor 3 and writes descriptor 4, which [`std::process`] hands no child, so the
/// system's shell moves the two there and becomes the browser. A missing executable is told on its stderr.
#[cfg(not(windows))]
#[must_use]
pub fn on_pipes(executable: &std::path::Path) -> std::process::Command {
    const ONTO_PIPES: &str = r#"exec "$0" "$@" 3<&0 4>&1 </dev/null >/dev/null"#;
    let mut command = std::process::Command::new("/bin/sh");
    command.args(["-c", ONTO_PIPES]).arg(executable);
    command
}

#[cfg(feature = "chrome")]
pub(crate) use self::start::{Started, installed, start};

#[cfg(feature = "chrome")]
mod start {
    use std::fs::File;
    use std::io::{self, PipeReader, PipeWriter, Read as _, Seek as _, SeekFrom};
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::time::{Duration, Instant};

    #[cfg(windows)]
    use crate::error::Error;
    use crate::error::Result;
    use crate::launch::AppProcess;

    /// How long removing the profile is tried while the browser's helpers still write into it.
    const PROFILE_REMOVAL: Duration = Duration::from_secs(5);

    /// How much of what the browser said last a failed start tells.
    const STDERR_TAIL: u64 = 4 << 10;

    /// The switches every browser of the driver starts with: it asks and shows a person nothing, opens
    /// nothing over the network of its own accord, and runs a tab nobody sees at full speed.
    const SWITCHES: &[&str] = &[
        "--headless=new",
        "--force-device-scale-factor=1",
        "--no-first-run",
        "--no-default-browser-check",
        "--no-service-autorun",
        "--password-store=basic",
        "--use-mock-keychain",
        "--allow-pre-commit-input",
        "--disable-background-networking",
        "--disable-background-timer-throttling",
        "--disable-backgrounding-occluded-windows",
        "--disable-back-forward-cache",
        "--disable-breakpad",
        "--disable-component-update",
        "--disable-default-apps",
        "--disable-hang-monitor",
        "--disable-renderer-backgrounding",
        "--disable-search-engine-choice-screen",
        "--disable-sync",
        // WebGL and WebGPU, which FLUI draws with, by the processor where the host has no GPU: Chrome gives
        // neither unasked.
        "--enable-unsafe-swiftshader",
        "--enable-unsafe-webgpu",
        // On Linux Chrome's compositor draws by OpenGL and its WebGPU by Vulkan, and where the two
        // cannot share a texture (a host with no GPU) a canvas's first frame costs the page its
        // device: every frame lost it, and after a few losses close together Chrome gave the page
        // none. The compositor draws by Vulkan too.
    ];

    /// A running browser and the profile it runs in: both go as it drops.
    pub(crate) struct Browser {
        process: AppProcess,
        profile: tempfile::TempDir,
    }

    impl Drop for Browser {
        fn drop(&mut self) {
            // Ended before its profile goes, which a running browser holds.
            self.process.end();
            let deadline = Instant::now() + PROFILE_REMOVAL;
            loop {
                match std::fs::remove_dir_all(self.profile.path()) {
                    Ok(()) => break,
                    Err(error) if error.kind() == io::ErrorKind::NotFound => break,
                    Err(_) if Instant::now() >= deadline => break,
                    Err(_) => std::thread::sleep(Duration::from_millis(50)),
                }
            }
        }
    }

    /// A browser as it starts.
    pub(crate) struct Started {
        pub(crate) browser: Browser,
        /// What it reads its commands from.
        pub(crate) commands: PipeWriter,
        /// What it writes its messages to.
        pub(crate) messages: PipeReader,
        pub(crate) stderr: Stderr,
    }

    /// What the browser says on its stderr: a file in its profile, readable after the profile went.
    pub(crate) struct Stderr(File);

    impl Stderr {
        /// Its last words, for the message of a start that failed; empty when it said nothing.
        pub(crate) fn tail(&mut self) -> String {
            let mut tail = Vec::new();
            let from = self
                .0
                .metadata()
                .map_or(0, |file| file.len().saturating_sub(STDERR_TAIL));
            let _ = self
                .0
                .seek(SeekFrom::Start(from))
                .and_then(|_| (&mut self.0).take(STDERR_TAIL).read_to_end(&mut tail));
            String::from_utf8_lossy(&tail).trim().to_owned()
        }
    }

    /// The installed Chrome: the one `FLUI_CHROME` names, else the one in the usual place; `None` when
    /// this host has none.
    pub(crate) fn installed() -> Option<PathBuf> {
        std::env::var_os("FLUI_CHROME")
            .filter(|path| !path.is_empty())
            .map(PathBuf::from)
            .or_else(|| usual_places().into_iter().find(|path| path.is_file()))
    }

    fn usual_places() -> Vec<PathBuf> {
        if cfg!(windows) {
            ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"]
                .into_iter()
                .filter_map(std::env::var_os)
                .map(|root| PathBuf::from(root).join(r"Google\Chrome\Application\chrome.exe"))
                .collect()
        } else if cfg!(target_os = "macos") {
            vec![PathBuf::from(
                "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
            )]
        } else {
            let names = [
                "google-chrome",
                "google-chrome-stable",
                "chromium",
                "chromium-browser",
            ];
            std::env::var_os("PATH").map_or_else(Vec::new, |path| {
                std::env::split_paths(&path)
                    .flat_map(|dir| names.map(|name| dir.join(name)))
                    .collect()
            })
        }
    }

    /// Starts the browser at `executable` on a blank tab of `width` by `height` CSS pixels.
    ///
    /// # Errors
    ///
    /// When it cannot be started.
    pub(crate) fn start(executable: &Path, (width, height): (u32, u32)) -> Result<Started> {
        // The shell a browser starts through on Unix would name a missing one on its stderr alone.
        std::fs::metadata(executable).map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("could not start {}: {error}", executable.display()),
            )
        })?;
        let profile = tempfile::Builder::new().prefix("flui-chrome-").tempdir()?;
        // Outside the profile, which on Windows cannot go while a file in it is open.
        let stderr = tempfile::tempfile()?;
        let (its_commands, commands) = io::pipe()?;
        let (messages, its_messages) = io::pipe()?;
        let mut command = piped(executable, its_commands, its_messages);
        command
            .command
            .args(SWITCHES)
            .arg(format!("--window-size={width},{height}"))
            .arg(format!("--user-data-dir={}", profile.path().display()))
            .stderr(stderr.try_clone()?);
        {
            static STARTS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            const SETS: [&[&str]; 5] = [
                &[],
                &["--enable-features=Vulkan", "--use-angle=vulkan"],
                &[
                    "--enable-features=Vulkan",
                    "--use-vulkan=swiftshader",
                    "--use-angle=swiftshader",
                ],
                &[
                    "--enable-features=Vulkan",
                    "--use-vulkan=swiftshader",
                    "--use-angle=swiftshader",
                    "--ignore-gpu-blocklist",
                ],
                &[
                    "--enable-features=Vulkan",
                    "--use-vulkan=swiftshader",
                    "--use-angle=vulkan",
                ],
            ];
            let start = STARTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            command.command.args(SETS[(start / 2) % SETS.len()]);
            if start % 2 == 1 {
                command
                    .command
                    .env("VK_DRIVER_FILES", "/nonexistent.json")
                    .env_remove("DISPLAY");
            }
        }
        if runs_as_root() {
            // Chrome refuses its sandbox to root, a container's user as often as not.
            command.command.arg("--no-sandbox");
        }
        command.command.arg("about:blank");
        Ok(Started {
            browser: Browser {
                process: command.spawn()?,
                profile,
            },
            commands,
            messages,
            stderr: Stderr(stderr),
        })
    }

    #[cfg(unix)]
    fn runs_as_root() -> bool {
        rustix::process::geteuid().is_root()
    }

    #[cfg(not(unix))]
    fn runs_as_root() -> bool {
        false
    }

    /// A command that starts a browser on its pipes, with this process's copies of the browser's ends, which
    /// close once it runs: its end is then the end of what it writes.
    struct Piped {
        command: Command,
        #[cfg(windows)]
        ends: (PipeReader, PipeWriter),
    }

    #[cfg(not(windows))]
    fn piped(executable: &Path, reads: PipeReader, writes: PipeWriter) -> Piped {
        let mut command = super::on_pipes(executable);
        command
            .stdin(reads)
            .stdout(writes)
            .arg("--remote-debugging-pipe");
        Piped { command }
    }

    #[cfg(windows)]
    fn piped(executable: &Path, reads: PipeReader, writes: PipeWriter) -> Piped {
        use std::os::windows::io::AsRawHandle as _;
        use std::process::Stdio;

        let named = |handle: std::os::windows::io::RawHandle| handle.addr();
        let mut command = Command::new(executable);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .arg("--remote-debugging-pipe")
            .arg(format!(
                "--remote-debugging-io-pipes={},{}",
                named(reads.as_raw_handle()),
                named(writes.as_raw_handle())
            ));
        Piped {
            command,
            ends: (reads, writes),
        }
    }

    impl Piped {
        /// Starts it. On Windows a child inherits every handle that may be inherited, so the two ends may
        /// for the time of this call alone; a process another thread starts meanwhile takes them too, which
        /// the session outlasts (ADR-0531 §2).
        #[cfg_attr(
            windows,
            expect(unsafe_code, reason = "marks two owned handles inheritable")
        )]
        fn spawn(self) -> Result<AppProcess> {
            #[cfg(windows)]
            {
                use std::os::windows::io::AsRawHandle as _;

                use windows::Win32::Foundation::{
                    HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation,
                };

                for end in [self.ends.0.as_raw_handle(), self.ends.1.as_raw_handle()] {
                    // SAFETY: a handle this owns, open until the end of the call.
                    unsafe {
                        SetHandleInformation(
                            HANDLE(end),
                            HANDLE_FLAG_INHERIT.0,
                            HANDLE_FLAG_INHERIT,
                        )
                    }
                    .map_err(|error| Error::Io(io::Error::from(error)))?;
                }
            }
            AppProcess::spawn(self.command, None)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn half_a_surrogate_pair_is_read_as_the_replacement_character() {
        for (json, read) in [
            (r#""\ud83d""#, Some("\u{fffd}")),
            (r#""\udE00""#, Some("\u{fffd}")),
            (r#""a\ud83d\ud83d\ude00b""#, Some("a\u{fffd}\u{1f600}b")),
            (r#""\ud83d\n\ude00""#, Some("\u{fffd}\n\u{fffd}")),
            (r#""\\ud83d \ud83d""#, Some("\\ud83d \u{fffd}")),
            (r#""\ud83d\u0041""#, Some("\u{fffd}A")),
            // Whole pairs and what has none are read as they are.
            (r#""\ud83d\ude00""#, Some("\u{1f600}")),
            (r#""plain""#, Some("plain")),
            // No string of a page's makes these.
            (r#""\ud8"#, None),
            (r#""\ud83"#, None),
            ("\"\\", None),
            ("not JSON", None),
            ("", None),
        ] {
            let value = parse(json.as_bytes());
            assert_eq!(
                value.as_ref().and_then(|value| value.as_str()),
                read,
                "{json}"
            );
        }
    }
}
