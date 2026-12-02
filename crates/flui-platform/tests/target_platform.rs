//! A platform's name reads back as the platform (`TargetPlatform::from_name`), for every
//! platform `TargetPlatform::ALL` lists, and `ALL` lists every variant.

use flui_platform::TargetPlatform;

/// Each platform reads back from the name `as_str` gives it, and `ALL` holds each variant once,
/// in the order of the variants, `Unknown` last.
///
/// Fails if a platform's name reads back as another or as none, or if a variant is missing from
/// `ALL`.
#[test]
fn every_platform_reads_back_by_its_name() {
    for (index, platform) in TargetPlatform::ALL.into_iter().enumerate() {
        assert_eq!(
            platform as usize, index,
            "{platform} is out of the variants' order"
        );
        assert_eq!(TargetPlatform::from_name(platform.as_str()), Some(platform));
    }
    assert_eq!(
        TargetPlatform::ALL.len(),
        TargetPlatform::Unknown as usize + 1,
        "every variant before `Unknown` is listed"
    );
    assert_eq!(TargetPlatform::from_name("beos"), None);
    assert_eq!(
        TargetPlatform::from_name("Linux"),
        None,
        "a name is read as `as_str` prints it"
    );
}
