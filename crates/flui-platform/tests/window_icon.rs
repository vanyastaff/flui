//! A window's icon answers any size from the images it was given: the drawn
//! one as drawn, a missing one reduced from the next larger.

use flui_platform::{IconImage, IconImageError, WindowIcon, WindowIconError};

/// A square of one colour.
fn plain(side: u16, pixel: [u8; 4]) -> IconImage {
    IconImage::try_new(side, pixel.repeat(usize::from(side) * usize::from(side)))
        .expect("four bytes per pixel")
}

fn pixels(image: &IconImage) -> &[[u8; 4]] {
    image.rgba().as_chunks::<4>().0
}

const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const WHITE: [u8; 4] = [255; 4];
const BLACK: [u8; 4] = [0, 0, 0, 255];
const CLEAR: [u8; 4] = [255, 0, 255, 0];

#[test]
fn an_image_is_checked_where_it_is_built() {
    let table = [
        ("no side", 0, 0, Err(IconImageError::Empty)),
        (
            "a side above the limit, before its pixels",
            IconImage::MAX_SIDE + 1,
            0,
            Err(IconImageError::TooLarge {
                side: IconImage::MAX_SIDE + 1,
            }),
        ),
        (
            "three bytes a pixel",
            2,
            12,
            Err(IconImageError::PixelCount {
                expected: 16,
                found: 12,
            }),
        ),
        ("four bytes a pixel", 2, 16, Ok(2)),
    ];
    for (case, side, bytes, expected) in table {
        assert_eq!(
            IconImage::try_new(side, vec![0; bytes]).map(|image| image.side()),
            expected,
            "{case}"
        );
    }
}

#[test]
fn an_icon_holds_one_image_of_a_side_and_at_least_one() {
    assert_eq!(WindowIcon::try_new([]), Err(WindowIconError::Empty));
    assert_eq!(
        WindowIcon::try_new([plain(16, RED), plain(32, RED), plain(16, GREEN)]),
        Err(WindowIconError::SameSide { side: 16 })
    );
    let icon = WindowIcon::try_new([plain(32, RED), plain(16, GREEN)]).expect("two sides");
    let sides: Vec<u16> = icon.images().iter().map(IconImage::side).collect();
    assert_eq!(sides, [16, 32], "by side, whatever the order given");
}

/// Which image answers a side: the drawn one, else the next larger reduced,
/// else the largest there is, at its own side.
#[test]
fn a_side_is_answered_from_the_nearest_image_that_covers_it() {
    let icon = WindowIcon::try_new([plain(16, RED), plain(48, GREEN), plain(256, BLUE)])
        .expect("three sides");
    let table = [
        (0, 1, RED),
        (8, 8, RED),
        (16, 16, RED),
        (17, 17, GREEN),
        (32, 32, GREEN),
        (48, 48, GREEN),
        (64, 64, BLUE),
        (256, 256, BLUE),
        (512, 256, BLUE),
    ];
    for (asked, side, colour) in table {
        let image = icon.at_side(asked);
        assert_eq!(image.side(), side, "asked {asked}");
        assert!(
            pixels(&image).iter().all(|pixel| *pixel == colour),
            "asked {asked}: {:?}",
            pixels(&image)[0]
        );
    }
}

/// A reduced pixel is the mean of what it covers: by alpha, so a transparent
/// pixel's colour stays out of the edge, and in linear light, so half white
/// and half black is the code 188 and not 128.
#[test]
fn a_reduced_pixel_is_the_mean_of_the_area_it_covers() {
    let four = |rows: [[u8; 4]; 4]| {
        let icon = WindowIcon::from(IconImage::try_new(2, rows.concat()).expect("two by two"));
        pixels(&icon.at_side(1))[0]
    };
    assert_eq!(four([WHITE, BLACK, BLACK, WHITE]), [188, 188, 188, 255]);
    assert_eq!(four([RED, CLEAR, CLEAR, RED]), [255, 0, 0, 128]);
    assert_eq!(four([CLEAR; 4]), [0, 0, 0, 0]);
}

/// A pixel a smaller one covers in part counts for that part: three columns
/// into two give the middle one half to each.
#[test]
fn a_pixel_covered_in_part_counts_for_that_part() {
    let row = [WHITE, BLACK, BLACK].concat();
    let icon = WindowIcon::from(IconImage::try_new(3, row.repeat(3)).expect("three by three"));
    let two = icon.at_side(2);
    // Two thirds of white light on the left: 0.6667 linear is the code 213.
    let left = [213, 213, 213, 255];
    assert_eq!(pixels(&two), [left, BLACK, left, BLACK]);
}

#[test]
fn icons_are_equal_by_their_pixels() {
    let icon = WindowIcon::from(plain(16, RED));
    assert_eq!(icon, icon.clone());
    assert_eq!(icon, WindowIcon::from(plain(16, RED)));
    assert_ne!(icon, WindowIcon::from(plain(16, GREEN)));
    assert_ne!(icon, WindowIcon::from(plain(17, RED)));
}

/// The side and the colour an image was drawn with.
type Drawn = (u16, [u8; 4]);

/// An icon held within a side keeps the images up to it as drawn and has the
/// larger ones as one image of that side.
#[test]
fn an_icon_within_a_side_has_no_larger_image() {
    let icon = WindowIcon::try_new([plain(16, RED), plain(48, GREEN), plain(256, BLUE)])
        .expect("three sides");
    let table: [(u16, &[Drawn]); 5] = [
        (512, &[(16, RED), (48, GREEN), (256, BLUE)]),
        (256, &[(16, RED), (48, GREEN), (256, BLUE)]),
        (64, &[(16, RED), (48, GREEN), (64, BLUE)]),
        (48, &[(16, RED), (48, GREEN)]),
        (8, &[(8, RED)]),
    ];
    for (side, expected) in table {
        let held = icon.within(side);
        let images: Vec<(u16, [u8; 4])> = held
            .images()
            .iter()
            .map(|image| (image.side(), pixels(image)[0]))
            .collect();
        assert_eq!(images, expected, "within {side}");
    }
}
