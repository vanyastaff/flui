//! The user's secrets as generic passwords of the Keychain.
//!
//! An item is found by its service and its account, the secret's name. It is
//! readable once the device was unlocked since it started and never leaves the
//! device (`AfterFirstUnlockThisDeviceOnly`), so an application started in the
//! background reads its token and a backup restores none elsewhere.
//!
//! On iOS the system keeps one application's items from another's. On macOS
//! an application whose signature carries the application identifier
//! entitlement, which takes a provisioning profile, has the same keychain (the
//! data protection keychain, macOS 10.15). Any other, one signed with a
//! certificate alone included, is refused it and uses the user's login
//! keychain, where the service names the application and the user is asked
//! before another program's item is read. That keychain is a file, which a
//! backup of the Mac carries.
//!
//! An update that gains the entitlement, or a Mac that comes to have the first
//! keychain, moves the application from the second to the first. So a secret
//! not found in the first is looked for in the second, a write goes to the
//! first, and a removal reaches both.

use flui_platform::SystemFailure;

use crate::secrets::SecretError;

/// `errSecMissingEntitlement`.
const NOT_ENTITLED: i32 = -34018;

/// What a call of the Security framework answers, by the codes this module
/// tells apart (`SecBase.h`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Answer {
    Done,
    /// No item has these attributes.
    NotFound,
    /// Another program added the item meanwhile.
    Duplicate,
    /// This keychain is not the process's to use: it is not signed with an
    /// application identifier.
    NotEntitled,
    Refused(SecretError),
}

impl Answer {
    fn of(status: i32) -> Self {
        match status {
            0 => Self::Done,
            -25300 => Self::NotFound,
            -25299 => Self::Duplicate,
            NOT_ENTITLED => Self::NotEntitled,
            // `errSecInteractionNotAllowed` (the device was not unlocked since
            // it started), `errSecAuthFailed` and `errSecUserCanceled` (the
            // user did not unlock the login keychain, or denied the item).
            -25308 | -25293 | -128 => Self::Refused(SecretError::Locked),
            // `errSecDecode`
            -26275 => Self::Refused(SecretError::Unreadable),
            other => Self::Refused(SecretError::Failed(SystemFailure::Framework(other.into()))),
        }
    }

    /// The answer of a call after which nothing else is tried.
    fn settled(self) -> Result<(), SecretError> {
        match self {
            Self::Done => Ok(()),
            Self::Refused(error) => Err(error),
            Self::NotEntitled => Err(SecretError::Failed(SystemFailure::Framework(
                NOT_ENTITLED.into(),
            ))),
            Self::NotFound | Self::Duplicate => {
                Err(SecretError::Failed(SystemFailure::MalformedAnswer))
            }
        }
    }
}

/// The keychains of macOS. iOS has the first alone, a Mac before 10.15 the
/// second; one that is not there answers `NotEntitled`, as one that is not the
/// process's does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    /// The data protection keychain, which keeps the application's items its
    /// own.
    Own,
    /// The user's login keychain.
    Login,
}

/// Read an item, from the login keychain where the application's own has none.
fn read_from(mut read: impl FnMut(Place) -> Answer) -> Answer {
    let own = read(Place::Own);
    if !matches!(own, Answer::NotFound | Answer::NotEntitled) {
        return own;
    }
    match read(Place::Login) {
        Answer::NotEntitled => own,
        login => login,
    }
}

/// Write an item to the application's own keychain where it has one, and then
/// give up the copy an earlier version left in the other. That copy is hidden
/// by the new one, so one that stays does no harm.
fn write_to(
    mut write: impl FnMut(Place) -> Answer,
    remove: impl FnOnce(Place) -> Answer,
) -> Answer {
    let own = write(Place::Own);
    match own {
        Answer::NotEntitled => match write(Place::Login) {
            Answer::NotEntitled => own,
            login => login,
        },
        Answer::Done => {
            let _ = remove(Place::Login);
            own
        }
        _ => own,
    }
}

/// Remove an item from both keychains, the older copy first: a removal that is
/// refused in the middle then leaves the newer one, never an old value in its
/// place.
fn remove_from(mut remove: impl FnMut(Place) -> Answer) -> Answer {
    let login = remove(Place::Login);
    if !matches!(login, Answer::Done | Answer::NotFound | Answer::NotEntitled) {
        return login;
    }
    match (remove(Place::Own), login) {
        (Answer::NotEntitled, login) => login,
        (Answer::NotFound, Answer::Done) => Answer::Done,
        (own, _) => own,
    }
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
pub(crate) use keychain::Keychain;

#[cfg(any(target_os = "macos", target_os = "ios"))]
#[expect(unsafe_code, reason = "the Security framework's calls and constants")]
mod keychain {
    use std::ptr::NonNull;

    use flui_platform::SystemFailure;
    use objc2::rc::autoreleasepool;
    use objc2_core_foundation::{
        CFBoolean, CFData, CFDictionary, CFRetained, CFString, CFType, Type as _,
    };
    use objc2_security::{
        SecItemAdd, SecItemCopyMatching, SecItemDelete, SecItemUpdate, kSecAttrAccessible,
        kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly, kSecAttrAccount, kSecAttrService,
        kSecClass, kSecClassGenericPassword, kSecReturnData, kSecValueData,
    };

    use super::{Answer, Place, read_from, remove_from, write_to};
    use crate::secrets::lane::SecretStore;
    use crate::secrets::{SecretBytes, SecretChange, SecretError, SecretName, SecretRead};

    /// The items of the application, under `service`.
    pub(crate) struct Keychain {
        service: String,
    }

    /// The attributes a call is given: a constant's name and its value.
    type Attributes = Vec<(&'static CFString, CFRetained<CFType>)>;

    fn dictionary(attributes: &Attributes) -> CFRetained<CFDictionary<CFString, CFType>> {
        let (keys, values): (Vec<&CFString>, Vec<&CFType>) = attributes
            .iter()
            .map(|(key, value)| (*key, &**value))
            .unzip();
        CFDictionary::from_slices(&keys, &values)
    }

    fn text(text: &str) -> CFRetained<CFType> {
        CFString::from_str(text).into()
    }

    /// The key that asks for the data protection keychain, which macOS has
    /// from 10.15 on. Looked up when used: a binary that names it does not
    /// start on an older system.
    #[cfg(target_os = "macos")]
    fn data_protection() -> Option<&'static CFString> {
        // SAFETY: the name is a C string; the symbol, where there is one, is a
        // constant `CFStringRef` that lives as long as the process.
        unsafe {
            let symbol = libc::dlsym(
                libc::RTLD_DEFAULT,
                c"kSecUseDataProtectionKeychain".as_ptr(),
            );
            symbol
                .cast::<Option<&'static CFString>>()
                .as_ref()
                .copied()?
        }
    }

    impl Keychain {
        pub(crate) fn new(service: impl Into<String>) -> Self {
            Self {
                service: service.into(),
            }
        }

        fn item(&self, name: &SecretName) -> Attributes {
            // SAFETY: constants of a framework the binary links.
            let (class, password, service, account) = unsafe {
                (
                    kSecClass,
                    kSecClassGenericPassword,
                    kSecAttrService,
                    kSecAttrAccount,
                )
            };
            vec![
                (class, password.retain().into()),
                (service, text(&self.service)),
                (account, text(name.as_str())),
            ]
        }

        /// The item `name` in the keychain `place`, `None` where the system has
        /// no such keychain.
        #[cfg(target_os = "macos")]
        fn item_in(&self, place: Place, name: &SecretName) -> Option<Attributes> {
            let mut item = self.item(name);
            match (place, data_protection()) {
                (Place::Own, None) => return None,
                (Place::Login, None) => {}
                // Without the key a call may reach both keychains.
                (_, Some(data_protection)) => {
                    let own = CFBoolean::new(place == Place::Own);
                    item.push((data_protection, own.retain().into()));
                }
            }
            Some(item)
        }

        #[cfg(target_os = "ios")]
        fn item_in(&self, place: Place, name: &SecretName) -> Option<Attributes> {
            (place == Place::Own).then(|| self.item(name))
        }

        fn copy(
            &self,
            place: Place,
            name: &SecretName,
            found: &mut Option<CFRetained<CFType>>,
        ) -> Answer {
            let Some(mut item) = self.item_in(place, name) else {
                return Answer::NotEntitled;
            };
            // SAFETY: a constant of a framework the binary links.
            item.push((
                unsafe { kSecReturnData },
                CFBoolean::new(true).retain().into(),
            ));
            let mut data: *const CFType = std::ptr::null();
            // SAFETY: the dictionary holds the types its keys name, and `data`
            // takes the one object asked for, retained.
            let status =
                unsafe { SecItemCopyMatching(dictionary(&item).as_opaque(), &raw mut data) };
            *found = NonNull::new(data.cast_mut())
                // SAFETY: the call gave this reference away.
                .map(|data| unsafe { CFRetained::from_raw(data) });
            Answer::of(status)
        }

        fn put(&self, place: Place, name: &SecretName, value: &CFRetained<CFData>) -> Answer {
            let Some(item) = self.item_in(place, name) else {
                return Answer::NotEntitled;
            };
            // SAFETY: constants of a framework the binary links.
            let (data, accessible, once_unlocked) = unsafe {
                (
                    kSecValueData,
                    kSecAttrAccessible,
                    kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
                )
            };
            let values: Attributes = vec![
                (data, value.clone().into()),
                (accessible, once_unlocked.retain().into()),
            ];
            let update = || {
                // SAFETY: both dictionaries hold the types their keys name.
                Answer::of(unsafe {
                    SecItemUpdate(
                        dictionary(&item).as_opaque(),
                        dictionary(&values).as_opaque(),
                    )
                })
            };
            match update() {
                Answer::NotFound => {}
                answered => return answered,
            }
            let new = item.iter().chain(&values).cloned().collect();
            // SAFETY: the dictionary holds the types its keys name; no result
            // is asked for.
            let added = Answer::of(unsafe {
                SecItemAdd(dictionary(&new).as_opaque(), std::ptr::null_mut())
            });
            match added {
                Answer::Duplicate => update(),
                answered => answered,
            }
        }

        fn delete(&self, place: Place, name: &SecretName) -> Answer {
            let Some(item) = self.item_in(place, name) else {
                return Answer::NotEntitled;
            };
            // SAFETY: the dictionary holds the types its keys name.
            Answer::of(unsafe { SecItemDelete(dictionary(&item).as_opaque()) })
        }
    }

    impl SecretStore for Keychain {
        async fn read(&self, name: &SecretName) -> SecretRead {
            autoreleasepool(|_| {
                let mut found = None;
                let answer = read_from(|place| self.copy(place, name, &mut found));
                if answer == Answer::NotFound {
                    return Ok(None);
                }
                answer.settled()?;
                let data = found
                    .and_then(|data| data.downcast::<CFData>().ok())
                    .ok_or(SecretError::Failed(SystemFailure::MalformedAnswer))?;
                Ok(Some(data.to_vec().into()))
            })
        }

        async fn write(&self, name: &SecretName, secret: &SecretBytes) -> SecretChange {
            autoreleasepool(|_| {
                let value = CFData::from_bytes(secret.expose());
                write_to(
                    |place| self.put(place, name, &value),
                    |place| self.delete(place, name),
                )
                .settled()
            })
        }

        async fn remove(&self, name: &SecretName) -> SecretChange {
            autoreleasepool(|_| match remove_from(|place| self.delete(place, name)) {
                Answer::NotFound => Ok(()),
                answered => answered.settled(),
            })
        }
    }

    #[cfg(test)]
    mod tests {
        use super::Keychain;
        use crate::secrets::lane::SecretStore as _;
        use crate::secrets::{SecretError, SecretName};

        const SESSION: SecretName = SecretName::from_static("session");

        fn now<T>(answer: impl Future<Output = T>) -> T {
            let mut context = std::task::Context::from_waker(std::task::Waker::noop());
            match std::pin::pin!(answer).poll(&mut context) {
                std::task::Poll::Ready(answer) => answer,
                std::task::Poll::Pending => panic!("the keychain answers at once"),
            }
        }

        /// One item a name, written in place, apart from another service's.
        #[test]
        fn the_keychain_keeps_an_item_a_secret() {
            let own = format!("dev.flui.test-{}", std::process::id());
            let keychain = Keychain::new(own.as_str());
            let other = Keychain::new(format!("{own}-other"));
            let read = |keychain: &Keychain| {
                now(keychain.read(&SESSION)).map(|secret| secret.map(|one| one.expose().to_vec()))
            };
            // A machine whose keychain is locked has nobody to unlock it.
            if read(&keychain) == Err(SecretError::Locked) {
                eprintln!("SKIPPED: the keychain is locked");
                return;
            }
            assert_eq!(read(&keychain), Ok(None));
            for value in ["token", "", "a longer value"] {
                assert_eq!(
                    now(keychain.write(&SESSION, &value.to_owned().into())),
                    Ok(())
                );
                assert_eq!(read(&keychain), Ok(Some(value.into())));
            }
            assert_eq!(read(&other), Ok(None));
            assert_eq!(now(keychain.remove(&SESSION)), Ok(()));
            assert_eq!(now(keychain.remove(&SESSION)), Ok(()));
            assert_eq!(read(&keychain), Ok(None));
        }
    }
}

#[cfg(test)]
mod tests {
    use flui_platform::SystemFailure;

    use super::{Answer, Place, read_from, remove_from, write_to};
    use crate::secrets::SecretError;

    #[test]
    fn a_status_says_whether_the_item_is_absent_locked_or_lost() {
        let malformed = Err(SecretError::Failed(SystemFailure::MalformedAnswer));
        for (status, answer, settled) in [
            (0, Answer::Done, Ok(())),
            (-25300, Answer::NotFound, malformed),
            (-25299, Answer::Duplicate, malformed),
            (
                -34018,
                Answer::NotEntitled,
                Err(SecretError::Failed(SystemFailure::Framework(-34018))),
            ),
        ] {
            assert_eq!(Answer::of(status), answer, "{status}");
            assert_eq!(answer.settled(), settled, "{status}");
        }
        for (status, error) in [
            (-25308, SecretError::Locked),
            (-25293, SecretError::Locked),
            (-128, SecretError::Locked),
            (-26275, SecretError::Unreadable),
            (-50, SecretError::Failed(SystemFailure::Framework(-50))),
        ] {
            assert_eq!(Answer::of(status).settled(), Err(error), "{status}");
        }
    }

    /// Two keychains: what each holds, and how it refuses.
    struct Two {
        held: [Option<&'static str>; 2],
        refuses: [Option<Answer>; 2],
    }

    impl Two {
        fn ask(
            &mut self,
            place: Place,
            call: impl FnOnce(&mut Option<&'static str>) -> Answer,
        ) -> Answer {
            let at = usize::from(place == Place::Login);
            self.refuses[at].unwrap_or_else(|| call(&mut self.held[at]))
        }

        fn read(&mut self) -> (Answer, Option<&'static str>) {
            let mut found = None;
            let answer = read_from(|place| {
                self.ask(place, |held| {
                    found = *held;
                    held.map_or(Answer::NotFound, |_| Answer::Done)
                })
            });
            (answer, found)
        }

        fn delete(&mut self, place: Place) -> Answer {
            self.ask(place, |held| {
                held.take().map_or(Answer::NotFound, |_| Answer::Done)
            })
        }

        fn write(&mut self, value: &'static str) -> Answer {
            let two = std::cell::RefCell::new(self);
            write_to(
                |place| {
                    two.borrow_mut().ask(place, |held| {
                        *held = Some(value);
                        Answer::Done
                    })
                },
                |place| two.borrow_mut().delete(place),
            )
        }

        fn remove(&mut self) -> Answer {
            remove_from(|place| self.delete(place))
        }
    }

    const LOCKED: Answer = Answer::Refused(SecretError::Locked);
    const NONE: Answer = Answer::NotEntitled;

    /// An application that came to have a keychain of its own finds what it
    /// kept in the login keychain, and a write brings it over.
    #[test]
    fn a_secret_of_the_login_keychain_is_found_and_moves_with_a_write() {
        let mut two = Two {
            held: [None, Some("old")],
            refuses: [None, None],
        };
        assert_eq!(two.read(), (Answer::Done, Some("old")));
        assert_eq!(two.write("new"), Answer::Done);
        assert_eq!(two.held, [Some("new"), None]);
        assert_eq!(two.read(), (Answer::Done, Some("new")));
    }

    /// A removal the user refuses in the login keychain leaves the value there
    /// was, not the one before it; one that is done leaves neither.
    #[test]
    fn a_refused_removal_brings_no_old_secret_back() {
        let mut two = Two {
            held: [Some("new"), Some("old")],
            refuses: [None, Some(LOCKED)],
        };
        assert_eq!(two.remove(), LOCKED);
        assert_eq!(two.read(), (Answer::Done, Some("new")));
        two.refuses = [None, None];
        assert_eq!(two.remove(), Answer::Done);
        assert_eq!(two.held, [None, None]);
        assert_eq!(two.remove(), Answer::NotFound);
        two.held = [None, Some("old")];
        assert_eq!(two.remove(), Answer::Done);
    }

    /// Where one keychain is not the process's, the other answers; where
    /// neither is, that is the answer, and a refusal is never passed over.
    #[test]
    fn a_keychain_not_for_the_process_leaves_the_answer_to_the_other() {
        for refuses in [[Some(NONE), None], [None, Some(NONE)]] {
            let mut one = Two {
                held: [None, None],
                refuses,
            };
            assert_eq!(one.read(), (Answer::NotFound, None));
            assert_eq!(one.remove(), Answer::NotFound);
            assert_eq!(one.write("token"), Answer::Done);
            assert_eq!(one.read(), (Answer::Done, Some("token")));
            assert_eq!(one.remove(), Answer::Done);
        }
        let mut neither = Two {
            held: [None, None],
            refuses: [Some(NONE), Some(NONE)],
        };
        assert_eq!(neither.read().0, NONE);
        assert_eq!(neither.write("token"), NONE);
        assert_eq!(neither.remove(), NONE);
        let mut locked = Two {
            held: [None, Some("old")],
            refuses: [Some(LOCKED), None],
        };
        assert_eq!(locked.read().0, LOCKED);
        assert_eq!(locked.write("new"), LOCKED);
    }
}
