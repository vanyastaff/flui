//! What Android is: its version and the device's processor, from the
//! system properties (`ro.build.version.release`, `ro.product.cpu.abi`),
//! which the process reads from memory.

use crate::os::Architecture;

/// The architecture an Android ABI name is of.
pub(crate) fn architecture_of(abi: &str) -> Architecture {
    match abi {
        "arm64-v8a" => Architecture::Aarch64,
        "armeabi-v7a" | "armeabi" => Architecture::Arm,
        "x86_64" => Architecture::X86_64,
        "x86" => Architecture::X86,
        _ => Architecture::Other,
    }
}

#[cfg(target_os = "android")]
pub(crate) use provider::AndroidOs;

#[cfg(target_os = "android")]
#[expect(unsafe_code, reason = "bionic's system property read")]
mod provider {
    use std::ffi::CStr;

    use super::architecture_of;
    use crate::os::{OsBackend, OsInfo, OsVersion};

    /// The size of the buffer `__system_property_get` fills
    /// (`PROP_VALUE_MAX`).
    const PROPERTY_VALUE_MAX: usize = 92;

    /// The value of the system property `name`, empty when it is not set.
    fn property(name: &CStr) -> String {
        let mut value = [0_u8; PROPERTY_VALUE_MAX];
        // SAFETY: `name` is NUL-terminated and `value` holds
        // `PROP_VALUE_MAX` bytes, the most the call writes, its NUL
        // included.
        let length =
            unsafe { libc::__system_property_get(name.as_ptr(), value.as_mut_ptr().cast()) };
        let length = usize::try_from(length).unwrap_or(0).min(value.len());
        String::from_utf8_lossy(&value[..length]).into_owned()
    }

    /// [`OsBackend`] over the system properties, read once per acquisition.
    pub(crate) struct AndroidOs {
        info: OsInfo,
    }

    impl AndroidOs {
        /// What the system's properties say it is.
        pub(crate) fn read() -> Self {
            Self {
                info: OsInfo::new(
                    "Android",
                    OsVersion::of_release(&property(c"ro.build.version.release")),
                    architecture_of(&property(c"ro.product.cpu.abi")),
                ),
            }
        }
    }

    impl OsBackend for AndroidOs {
        fn info(&self) -> OsInfo {
            self.info.clone()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::architecture_of;
    use crate::os::Architecture;

    #[test]
    fn an_abi_names_its_architecture() {
        for (abi, expected) in [
            ("arm64-v8a", Architecture::Aarch64),
            ("armeabi-v7a", Architecture::Arm),
            ("x86_64", Architecture::X86_64),
            ("x86", Architecture::X86),
            ("riscv64", Architecture::Other),
            ("", Architecture::Other),
        ] {
            assert_eq!(architecture_of(abi), expected, "{abi:?}");
        }
    }
}
