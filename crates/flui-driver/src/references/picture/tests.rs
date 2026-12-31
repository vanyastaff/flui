use super::*;

const GROUND: [u8; 4] = [240, 240, 240, 255];
const MARK: [u8; 4] = [10, 20, 200, 255];

fn picture(width: u32, height: u32, marks: &[DeviceRect]) -> Vec<u8> {
    let mut image = Image::filled(width, height, GROUND).expect("small");
    for mark in marks {
        image.fill(*mark, MARK);
    }
    codec::encode(&image).expect("a PNG")
}

/// Two marks far from each other and one at a corner: the region holds each of them and the margin, cut
/// at the picture's edge.
#[test]
fn the_region_is_all_that_differs_and_a_margin() {
    let before = picture(400, 300, &[]);
    let table = [
        (
            vec![DeviceRect::new(100, 80, 10, 20)],
            DeviceRect::new(76, 56, 58, 68),
        ),
        (
            vec![
                DeviceRect::new(100, 80, 1, 1),
                DeviceRect::new(60, 120, 1, 1),
            ],
            DeviceRect::new(36, 56, 89, 89),
        ),
        (
            vec![DeviceRect::new(390, 0, 10, 5)],
            DeviceRect::new(366, 0, 34, 29),
        ),
    ];
    for (marks, region) in table {
        let views = views(Some(&before), &picture(400, 300, &marks), &|| false).expect("shown");
        assert_eq!(views.region, region);
        assert_eq!(views.whole.map(|whole| whole.width()), Some(400));
        let [(_, old), (_, new), (_, difference)] = &views.panes[..] else {
            panic!("three panes")
        };
        let at = (marks[0].x - region.x, marks[0].y - region.y);
        assert_eq!(old.pixel(at.0, at.1), Some(GROUND));
        assert_eq!(new.pixel(at.0, at.1), Some(MARK));
        assert_eq!(difference.pixel(at.0, at.1), Some(metric::DIFF_COLOR));
    }
}

#[test]
fn what_has_nothing_to_compare_is_shown_whole() {
    let shows = |before: Option<Vec<u8>>, after: Vec<u8>| {
        let views = views(before.as_deref(), &after, &|| false).expect("shown");
        let shows: Vec<_> = views.panes.iter().map(|(shows, _)| shows.name()).collect();
        (shows.join(" "), views.region.width, views.whole.is_some())
    };
    let small = || picture(30, 20, &[]);
    assert_eq!(shows(None, small()), ("after".into(), 30, false));
    let other = Some(picture(40, 20, &[]));
    assert_eq!(shows(other, small()), ("before after".into(), 30, false));
    let same = shows(Some(small()), small());
    assert_eq!(same, ("before after difference".into(), 30, false));
}

/// The size a PNG declares is read, and nothing after it: this one has no pixels at all.
#[test]
fn a_picture_past_the_bounds_is_not_decoded() {
    let small = picture(4, 4, &[]);
    let mut declares_more = small.clone();
    // The width of the header, and its check sum.
    declares_more[16..20].copy_from_slice(&5000_u32.to_be_bytes());
    let sum = crc(&declares_more[12..29]);
    declares_more[29..33].copy_from_slice(&sum.to_be_bytes());
    declares_more.truncate(33);
    let why = views(Some(&small), &declares_more, &|| false).expect_err("too wide");
    assert_eq!(
        why,
        "the new picture is not shown: it is 5000 x 4 pixels, and the most is 4096 a side"
    );
    let why = views(Some(&declares_more), &small, &|| false).expect_err("too wide");
    assert!(why.starts_with("the reference is not shown: "), "{why}");
    let long = vec![0; MAX_PNG_FILE_BYTES as usize + 1];
    let why = views(None, &long, &|| false).expect_err("too long");
    assert!(why.contains("67108865 bytes"), "{why}");
    let why = views(None, b"no picture", &|| false).expect_err("no PNG");
    assert!(why.contains("not a PNG"), "{why}");
}

/// The check sum of a PNG's chunk.
fn crc(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!0, |sum, byte| {
        (0..8).fold(sum ^ u32::from(*byte), |sum, _| {
            (sum >> 1) ^ (0xedb8_8320 & (sum & 1).wrapping_neg())
        })
    })
}

/// Whatever a budget takes, the panes are as large as it lets them be, beside one another where that is
/// larger, and never over it.
#[test]
fn panes_are_arranged_to_fit() {
    let within = |side: u32| {
        move |width: u32, height: u32| {
            let scale = (f64::from(side) / f64::from(width.max(height))).min(1.0);
            (scaled(width, scale), scaled(height, scale))
        }
    };
    for (size, side, is_beside) in [
        ((100, 50), 1000, true),
        ((300, 900), 600, true),
        ((900, 300), 600, false),
        ((4096, 1), 28, false),
        ((4096, 4096), 28, true),
    ] {
        let across = Arrangement::fitting(&[size; 3], true, within(side));
        let down = Arrangement::fitting(&[size; 3], false, within(side));
        assert_eq!(across.scale >= down.scale, is_beside, "{size:?}");
        for arranged in [across, down] {
            assert!(
                arranged.width.max(arranged.height) <= side,
                "{size:?}: {arranged:?}"
            );
            assert_eq!(arranged.panes.len(), 3);
        }
    }
    let whole = Arrangement::fitting(&[(100, 50); 2], true, within(1000));
    assert_eq!(whole.panes[1], PixelRect::new(108, 0, 100, 50));
    assert_eq!((whole.width, whole.height, whole.scale), (208, 50, 1.0));
}

/// Whoever stops waiting between two pictures has the second not decoded.
#[test]
fn each_picture_is_decoded_only_while_somebody_waits() {
    let png = picture(4, 4, &[]);
    for asked_before in [0, 1] {
        let asked = std::cell::Cell::new(0);
        let is_given_up = || asked.replace(asked.get() + 1) == asked_before;
        let why = views(Some(&png), &png, &is_given_up).expect_err("given up");
        assert_eq!(why, "nobody waits for the picture");
        assert_eq!(asked.get(), asked_before + 1);
    }
}
