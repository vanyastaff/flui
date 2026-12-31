//! What a failure of the media engine is to the application.

use std::ops::Range;

use flui_platform::video::{VideoFailure, VideoFailureKind};
use windows::Win32::Foundation::{E_ACCESSDENIED, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND};
use windows::Win32::Media::MediaFoundation::{
    IMFMediaError, MF_E_NET_CANNOTCONNECT, MF_E_NET_CONNECTION_FAILURE, MF_E_NET_NOCONNECTION,
    MF_E_NET_PROXY_ACCESSDENIED, MF_E_NET_RESOURCE_GONE, MF_E_NET_SERVER_ACCESSDENIED,
    MF_E_NET_SERVER_UNAVAILABLE, MF_E_NET_TIMEOUT, MF_E_TOPO_CODEC_NOT_FOUND,
    MF_E_UNSUPPORTED_BYTESTREAM_TYPE, MF_MEDIA_ENGINE_ERR, MF_MEDIA_ENGINE_ERR_DECODE,
    MF_MEDIA_ENGINE_ERR_NETWORK,
};
use windows::Win32::Media::Multimedia::{
    NS_E_CANNOTCONNECT, NS_E_CONNECTION_FAILURE, NS_E_FILE_NOT_FOUND, NS_E_NOCONNECTION,
    NS_E_PROXY_ACCESSDENIED, NS_E_REFUSED_BY_SERVER, NS_E_SERVER_ACCESSDENIED,
    NS_E_SERVER_NOT_FOUND, NS_E_TIMEOUT,
};
use windows::core::{Error, HRESULT};

/// The failure the engine tells, whose code is that of a browser and whose reason is Windows'.
pub(super) fn failure(told: Option<&IMFMediaError>) -> VideoFailure {
    let Some(told) = told else {
        return VideoFailure::new(VideoFailureKind::Other, "the engine gives no reason");
    };
    // SAFETY: calls on an object of this thread.
    let (code, reason) = unsafe { (told.GetErrorCode(), told.GetExtendedErrorCode()) };
    let reason = reason.err().map_or(HRESULT(0), |error| error.code());
    let words = format!("{code}: {}", Error::from_hresult(reason));
    VideoFailure::new(kind(MF_MEDIA_ENGINE_ERR(i32::from(code)), reason), words)
}

/// The failure of a source the engine does not take at all.
pub(super) fn of_source(error: &Error) -> VideoFailure {
    let none = MF_MEDIA_ENGINE_ERR(0);
    VideoFailure::new(kind(none, error.code()), error.to_string())
}

/// The engine tells most of what goes wrong before the first picture by one code of its own: the
/// reason alone says whether there was a film.
fn kind(code: MF_MEDIA_ENGINE_ERR, reason: HRESULT) -> VideoFailureKind {
    const NO_FILE: HRESULT = ERROR_FILE_NOT_FOUND.to_hresult();
    const NO_FOLDER: HRESULT = ERROR_PATH_NOT_FOUND.to_hresult();
    /// What WinHTTP and WinINet say, from `ERROR_WINHTTP_OUT_OF_HANDLES` on.
    const OF_THE_WEB: Range<i32> = 0x8007_2EE1_u32.cast_signed()..0x8007_2FA0_u32.cast_signed();
    match reason {
        NO_FILE | NO_FOLDER | NS_E_FILE_NOT_FOUND | MF_E_NET_RESOURCE_GONE => {
            VideoFailureKind::NotFound
        }
        E_ACCESSDENIED
        | MF_E_NET_SERVER_ACCESSDENIED
        | MF_E_NET_PROXY_ACCESSDENIED
        | NS_E_REFUSED_BY_SERVER
        | NS_E_SERVER_ACCESSDENIED
        | NS_E_PROXY_ACCESSDENIED => VideoFailureKind::NotAllowed,
        MF_E_UNSUPPORTED_BYTESTREAM_TYPE | MF_E_TOPO_CODEC_NOT_FOUND => {
            VideoFailureKind::NotPlayable
        }
        MF_E_NET_CANNOTCONNECT
        | MF_E_NET_NOCONNECTION
        | MF_E_NET_CONNECTION_FAILURE
        | MF_E_NET_TIMEOUT
        | MF_E_NET_SERVER_UNAVAILABLE
        | NS_E_CANNOTCONNECT
        | NS_E_CONNECTION_FAILURE
        | NS_E_NOCONNECTION
        | NS_E_SERVER_NOT_FOUND
        | NS_E_TIMEOUT => VideoFailureKind::NoNetwork,
        HRESULT(code) if OF_THE_WEB.contains(&code) => VideoFailureKind::NoNetwork,
        _ => match code {
            MF_MEDIA_ENGINE_ERR_NETWORK => VideoFailureKind::NoNetwork,
            MF_MEDIA_ENGINE_ERR_DECODE => VideoFailureKind::NotPlayable,
            _ => VideoFailureKind::Other,
        },
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::Media::MediaFoundation::MF_MEDIA_ENGINE_ERR_SRC_NOT_SUPPORTED;

    use super::*;

    /// Red-check: take the code of the engine's for the reason.
    /// ```diff windows
    /// src/windows/failure.rs
    /// -    match reason {
    /// +    match HRESULT(code.0) {
    /// ```
    #[test]
    fn a_reason_says_more_than_the_code_it_comes_with() {
        use VideoFailureKind::{NoNetwork, NotAllowed, NotFound, NotPlayable, Other};
        let reasons = [
            (ERROR_FILE_NOT_FOUND.to_hresult(), NotFound),
            (ERROR_PATH_NOT_FOUND.to_hresult(), NotFound),
            (MF_E_NET_RESOURCE_GONE, NotFound),
            (E_ACCESSDENIED, NotAllowed),
            (MF_E_NET_SERVER_ACCESSDENIED, NotAllowed),
            (MF_E_TOPO_CODEC_NOT_FOUND, NotPlayable),
            (MF_E_NET_TIMEOUT, NoNetwork),
            // The name of the server is not known, by WinHTTP.
            (HRESULT(0x8007_2EE7_u32.cast_signed()), NoNetwork),
            (HRESULT(0x8007_2EE0_u32.cast_signed()), Other),
            (HRESULT(0), Other),
        ];
        for (reason, is) in reasons {
            let told = kind(MF_MEDIA_ENGINE_ERR_SRC_NOT_SUPPORTED, reason);
            assert_eq!(told, is, "{reason:?}");
        }
        let nothing = HRESULT(0);
        assert_eq!(kind(MF_MEDIA_ENGINE_ERR_NETWORK, nothing), NoNetwork);
        assert_eq!(kind(MF_MEDIA_ENGINE_ERR_DECODE, nothing), NotPlayable);
    }
}
