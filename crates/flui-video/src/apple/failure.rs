//! What a failure of the player is to the application.

use std::fmt::Write as _;

use flui_platform::video::{VideoFailure, VideoFailureKind};
use objc2::Message as _;
use objc2_av_foundation::AVError;
use objc2_foundation::{
    NSError, NSURLErrorAppTransportSecurityRequiresSecureConnection, NSURLErrorCallIsActive,
    NSURLErrorCannotConnectToHost, NSURLErrorCannotFindHost, NSURLErrorClientCertificateRejected,
    NSURLErrorClientCertificateRequired, NSURLErrorDNSLookupFailed, NSURLErrorDataNotAllowed,
    NSURLErrorFileDoesNotExist, NSURLErrorInternationalRoamingOff, NSURLErrorNetworkConnectionLost,
    NSURLErrorNoPermissionsToReadFile, NSURLErrorNotConnectedToInternet,
    NSURLErrorSecureConnectionFailed, NSURLErrorServerCertificateHasBadDate,
    NSURLErrorServerCertificateHasUnknownRoot, NSURLErrorServerCertificateNotYetValid,
    NSURLErrorServerCertificateUntrusted, NSURLErrorTimedOut, NSURLErrorUserAuthenticationRequired,
    NSURLErrorUserCancelledAuthentication, NSUnderlyingErrorKey,
};

/// The failure of an item, or of a player.
pub(super) fn failure(error: Option<&NSError>) -> VideoFailure {
    let (kind, words) = kind(error);
    VideoFailure::new(kind, words)
}

/// What the system's words say, of the error itself and of those it was caused by: the first ones
/// say that the film cannot be opened, whatever the reason.
pub(super) fn kind(error: Option<&NSError>) -> (VideoFailureKind, String) {
    /// More of them than there are.
    const DEEPEST: usize = 8;
    let Some(error) = error else {
        return (VideoFailureKind::Other, "the player gives no reason".into());
    };
    let mut words = String::new();
    let mut kind = VideoFailureKind::Other;
    let mut next = Some(error.retain());
    for _ in 0..DEEPEST {
        let Some(error) = next.take() else { break };
        let (domain, code) = (error.domain().to_string(), error.code());
        if !words.is_empty() {
            words.push_str(", by ");
        }
        // A string takes whatever is written into it.
        let _ = write!(words, "{} ({domain} {code})", error.localizedDescription());
        if let Some(known) = of_code(&domain, code) {
            kind = known;
        }
        // SAFETY: a constant of the framework's.
        let key = unsafe { NSUnderlyingErrorKey };
        let cause = error.userInfo().objectForKey(key);
        next = cause.and_then(|cause| cause.downcast::<NSError>().ok());
    }
    (kind, words)
}

/// What a code says by itself; nothing where it is only that the film does not open.
fn of_code(domain: &str, code: isize) -> Option<VideoFailureKind> {
    match domain {
        "NSURLErrorDomain" => of_the_web(code),
        "AVFoundationErrorDomain" => of_the_player(code),
        "CoreMediaErrorDomain" => of_a_stream(code),
        "NSPOSIXErrorDomain" => match code {
            // `ENOENT`, `EPERM`, `EACCES`.
            2 => Some(VideoFailureKind::NotFound),
            1 | 13 => Some(VideoFailureKind::NotAllowed),
            _ => None,
        },
        "NSCocoaErrorDomain" => match code {
            // `NSFileNoSuchFileError`, `NSFileReadNoSuchFileError`, `NSFileReadNoPermissionError`.
            4 | 260 => Some(VideoFailureKind::NotFound),
            257 => Some(VideoFailureKind::NotAllowed),
            _ => None,
        },
        _ => None,
    }
}

#[expect(non_upper_case_globals, reason = "the framework's own names")]
fn of_the_web(code: isize) -> Option<VideoFailureKind> {
    Some(match code {
        NSURLErrorFileDoesNotExist => VideoFailureKind::NotFound,
        // The last one: the application may not load what is not encrypted.
        NSURLErrorNoPermissionsToReadFile
        | NSURLErrorUserCancelledAuthentication
        | NSURLErrorUserAuthenticationRequired
        | NSURLErrorAppTransportSecurityRequiresSecureConnection => VideoFailureKind::NotAllowed,
        NSURLErrorTimedOut
        | NSURLErrorCannotFindHost
        | NSURLErrorCannotConnectToHost
        | NSURLErrorNetworkConnectionLost
        | NSURLErrorDNSLookupFailed
        | NSURLErrorNotConnectedToInternet
        | NSURLErrorInternationalRoamingOff
        | NSURLErrorCallIsActive
        | NSURLErrorDataNotAllowed
        | NSURLErrorSecureConnectionFailed
        | NSURLErrorServerCertificateHasBadDate
        | NSURLErrorServerCertificateUntrusted
        | NSURLErrorServerCertificateHasUnknownRoot
        | NSURLErrorServerCertificateNotYetValid
        | NSURLErrorClientCertificateRejected
        | NSURLErrorClientCertificateRequired => VideoFailureKind::NoNetwork,
        _ => return None,
    })
}

fn of_the_player(code: isize) -> Option<VideoFailureKind> {
    Some(match AVError(code) {
        AVError::DecodeFailed
        | AVError::InvalidSourceMedia
        | AVError::FileFormatNotRecognized
        | AVError::FileFailedToParse
        | AVError::DecoderNotFound
        | AVError::IncompatibleAsset
        | AVError::FailedToParse
        | AVError::UndecodableMediaData
        | AVError::FormatUnsupported => VideoFailureKind::NotPlayable,
        AVError::ContentIsProtected
        | AVError::ContentIsNotAuthorized
        | AVError::ApplicationIsNotAuthorized => VideoFailureKind::NotAllowed,
        _ => return None,
    })
}

/// What a stream's player says of its server. Apple names none of these codes; they are as
/// <https://developer.bitmovin.com/playback/docs/system-error-codes-ios> lists them.
fn of_a_stream(code: isize) -> Option<VideoFailureKind> {
    /// 404.
    const NOTHING_THERE: isize = -12938;
    /// 401, an authentication that failed, and 403.
    const REFUSED: [isize; 3] = [-16840, -12937, -12660];
    /// 503, then those from 500 on.
    const NO_SERVER: [isize; 6] = [-12661, -16846, -16847, -16848, -16849, -16850];
    /// The list, the media, a part and a request.
    const TIMED_OUT: [isize; 4] = [-16839, -12645, -12889, -12875];
    if code == NOTHING_THERE {
        Some(VideoFailureKind::NotFound)
    } else if REFUSED.contains(&code) {
        Some(VideoFailureKind::NotAllowed)
    } else {
        let has_no_answer = NO_SERVER.contains(&code) || TIMED_OUT.contains(&code);
        has_no_answer.then_some(VideoFailureKind::NoNetwork)
    }
}

#[cfg(test)]
mod tests {
    use objc2::rc::Retained;
    use objc2_foundation::{NSDictionary, NSString, ns_string};

    use super::*;

    fn error(domain: &NSString, code: isize, by: Option<&NSError>) -> Retained<NSError> {
        // SAFETY: a constant of the framework's, and a dictionary whose value is of the kind its
        // key has.
        unsafe {
            let by = by.map(|by| NSDictionary::from_slices(&[NSUnderlyingErrorKey], &[&***by]));
            NSError::errorWithDomain_code_userInfo(domain, code, by.as_deref())
        }
    }

    /// The player says of most films it does not open that it does not, and the reason is in the
    /// error that one was caused by.
    ///
    /// Red-check: read the first error alone.
    /// ```diff macos
    /// src/apple/failure.rs
    /// -        next = cause.and_then(|cause| cause.downcast::<NSError>().ok());
    /// +        next = None.or(cause.and(None));
    /// ```
    #[test]
    fn what_an_error_was_caused_by_says_more_than_it() {
        let player = ns_string!("AVFoundationErrorDomain");
        let cases = [
            (
                ns_string!("NSURLErrorDomain"),
                -1100,
                VideoFailureKind::NotFound,
            ),
            (
                ns_string!("NSURLErrorDomain"),
                -1004,
                VideoFailureKind::NoNetwork,
            ),
            (
                ns_string!("CoreMediaErrorDomain"),
                -12660,
                VideoFailureKind::NotAllowed,
            ),
            (
                ns_string!("NSOSStatusErrorDomain"),
                -12847,
                VideoFailureKind::Other,
            ),
        ];
        for (domain, code, kind) in cases {
            let cause = error(domain, code, None);
            let told = failure(Some(&error(player, -11800, Some(&cause))));
            assert_eq!(told.kind, kind, "{told}");
        }
        let told = failure(Some(&error(player, -11828, None)));
        assert_eq!(told.kind, VideoFailureKind::NotPlayable, "{told}");
    }
}
