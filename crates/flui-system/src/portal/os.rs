//! What the system is: its name and version from its `os-release` file
//! (`os-release(5)`), its processor from the kernel.
//!
//! Both are read once for the process, as a widget first acquires the capability. That
//! is a read on the owner's thread, of one small file beside the libraries the process
//! loaded to run.

use std::fs::File;
use std::io::Read as _;
use std::path::Path;
use std::sync::OnceLock;

use crate::os::{Architecture, OsBackend, OsInfo, OsVersion};

/// Where the system describes itself, the first that is there. Inside a sandbox or a
/// container `/etc` is the runtime's, a part of the application, and the host's file
/// is the one the sandbox shows under `/run/host`, as Flatpak does.
const FILES: [&str; 3] = [
    "/run/host/os-release",
    "/etc/os-release",
    "/usr/lib/os-release",
];

/// The largest file read, in bytes: a description has some twenty short lines, and a
/// larger one is not that file.
const MAX_FILE_LEN: u64 = 64 * 1024;

/// [`OsBackend`] over what the process read of the system.
pub(crate) struct LinuxOs {
    info: OsInfo,
}

impl LinuxOs {
    pub(crate) fn read() -> Self {
        static INFO: OnceLock<OsInfo> = OnceLock::new();
        let info = INFO.get_or_init(|| {
            let description = FILES.iter().find_map(|file| description(Path::new(file)));
            described(
                &description.unwrap_or_default(),
                &rustix::system::uname().machine().to_string_lossy(),
            )
        });
        Self { info: info.clone() }
    }
}

impl OsBackend for LinuxOs {
    fn info(&self) -> OsInfo {
        self.info.clone()
    }
}

/// The text of the description at `path`, where a file of a description's size is
/// there.
fn description(path: &Path) -> Option<String> {
    let file = File::open(path).ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > MAX_FILE_LEN {
        return None;
    }
    let mut text = String::new();
    file.take(MAX_FILE_LEN).read_to_string(&mut text).ok()?;
    Some(text)
}

/// The system an `os-release` file `text` describes, on the `machine` its kernel names.
fn described(text: &str, machine: &str) -> OsInfo {
    let name = value(text, "NAME").filter(|name| !name.is_empty());
    OsInfo::new(
        // What `os-release(5)` has a reader take for a name that is not there.
        name.unwrap_or_else(|| "Linux".to_owned()),
        value(text, "VERSION_ID").and_then(|release| OsVersion::of_release(&release)),
        architecture_of(machine),
    )
}

/// The value the last assignment to `key` in `text` gives it, as a shell reads it:
/// without its quotes, and each escaped character for itself.
fn value(text: &str, key: &str) -> Option<String> {
    let assigned = text
        .lines()
        .filter_map(|line| line.trim().strip_prefix(key)?.strip_prefix('='))
        .next_back()?;
    let inside = |quote| assigned.strip_prefix(quote)?.strip_suffix(quote);
    if let Some(literal) = inside('\'') {
        return Some(literal.to_owned());
    }
    let mut characters = inside('"').unwrap_or(assigned).chars();
    let mut value = String::new();
    while let Some(character) = characters.next() {
        value.extend(match character {
            '\\' => characters.next(),
            _ => Some(character),
        });
    }
    Some(value)
}

/// The architecture the kernel's `machine` name is of.
fn architecture_of(machine: &str) -> Architecture {
    match machine {
        "x86_64" => Architecture::X86_64,
        "aarch64" => Architecture::Aarch64,
        "i386" | "i486" | "i586" | "i686" => Architecture::X86,
        // `armv6l`, `armv7l`, and `armv8l` for a 32-bit system on a 64-bit processor.
        arm if arm.starts_with("armv") => Architecture::Arm,
        _ => Architecture::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::{FILES, LinuxOs, architecture_of, described, description, value};
    use crate::os::{Architecture, OsBackend as _, OsInfo, OsVersion};

    fn version(major: u32, minor: u32) -> OsVersion {
        OsVersion {
            major,
            minor,
            patch: 0,
        }
    }

    #[test]
    fn a_distribution_is_what_its_os_release_says() {
        let named = |name: &str, version: Option<OsVersion>| {
            OsInfo::new(name, version, Architecture::X86_64)
        };
        for (text, system) in [
            (
                "PRETTY_NAME=\"Ubuntu 26.04 LTS\"\nNAME=\"Ubuntu\"\nVERSION_ID=\"26.04\"\n",
                named("Ubuntu", Some(version(26, 4))),
            ),
            (
                "NAME='Fedora Linux'\nVERSION=\"44 (Workstation Edition)\"\nVERSION_ID=44\n",
                named("Fedora Linux", Some(version(44, 0))),
            ),
            // Updated without releases: no `VERSION_ID`.
            (
                "NAME=\"Arch Linux\"\nBUILD_ID=rolling\n",
                named("Arch Linux", None),
            ),
            ("NAME=\n# NAME=Other\n", named("Linux", None)),
            ("", named("Linux", None)),
        ] {
            assert_eq!(described(text, "x86_64"), system, "{text:?}");
        }
    }

    #[test]
    fn a_value_is_read_as_a_shell_reads_it() {
        for (text, read) in [
            ("NAME=plain", Some("plain")),
            ("NAME=\"two words\"", Some("two words")),
            (r#"NAME="a \"quoted\" \$name""#, Some(r#"a "quoted" $name"#)),
            (r"NAME='kept \as it is'", Some(r"kept \as it is")),
            ("NAME=first\nNAME=last", Some("last")),
            ("  NAME=indented  ", Some("indented")),
            ("NAME=\"", Some("\"")),
            ("PRETTY_NAME=other\nNAMES=other", None),
        ] {
            assert_eq!(value(text, "NAME").as_deref(), read, "{text:?}");
        }
    }

    #[test]
    fn a_kernels_machine_names_its_architecture() {
        for (machine, architecture) in [
            ("x86_64", Architecture::X86_64),
            ("aarch64", Architecture::Aarch64),
            ("i686", Architecture::X86),
            ("armv7l", Architecture::Arm),
            ("riscv64", Architecture::Other),
        ] {
            assert_eq!(architecture_of(machine), architecture, "{machine}");
        }
    }

    /// What is no file of a description's size is not read: a device would never end.
    #[test]
    fn only_a_small_file_is_a_description() {
        let folder = tempfile::tempdir().expect("a folder");
        let file = folder.path().join("os-release");
        assert_eq!(description(&file), None, "nothing there");
        assert_eq!(description("/dev/zero".as_ref()), None, "a device");
        std::fs::write(&file, "NAME=here").expect("written");
        assert_eq!(description(&file).as_deref(), Some("NAME=here"));
        std::fs::write(&file, vec![b'#'; 64 * 1024 + 1]).expect("written");
        assert_eq!(description(&file), None, "too large");
    }

    /// The machine the test runs on, by the file a shell would source.
    #[test]
    fn this_system_says_what_it_is() {
        let info = LinuxOs::read().info();
        let there = FILES
            .iter()
            .any(|file| description(file.as_ref()).is_some());
        assert!(!info.name.is_empty(), "{info:?}");
        assert!(there || info.name == "Linux", "{info:?}");
        if cfg!(target_arch = "x86_64") {
            assert_eq!(info.architecture, Architecture::X86_64);
        }
    }
}
