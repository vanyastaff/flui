//! What the store's `[likeness]` must not pass (ADR-0598): each reference with a small defect
//! in it, held as another adapter's frame is. It draws nothing, so it runs on every machine.

use flui_painting::pixels::{AdapterIdentity, GoldenFrame, GoldenOutcome, GoldenStore};

/// The names of the references.
fn references() -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(super::holder::STORE)
        .expect("the store")
        .map(|entry| entry.expect("an entry").path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "png"))
        .filter_map(|path| Some(path.file_stem()?.to_str()?.to_owned()))
        .collect();
    names.sort();
    names
}

/// `image` with what `change` makes of a colour, given the colour, the one to its left and the
/// left top pixel's, which is the ground of most scenes.
fn changed(
    image: &[[u8; 4]],
    width: usize,
    change: impl Fn([u8; 4], [u8; 4], [u8; 4]) -> [u8; 4],
) -> Vec<u8> {
    image
        .iter()
        .enumerate()
        .flat_map(|(at, &pixel)| {
            let left = if at % width == 0 {
                pixel
            } else {
                image[at - 1]
            };
            change(pixel, left, image[0])
        })
        .collect()
}

/// Loosen `[likeness]` of `tests/goldens/goldens.toml` to `beyond = 12` and `drift = 8.0`, and
/// defects pass.
#[test]
fn a_small_defect_in_any_reference_is_not_alike() {
    let store = GoldenStore::open(super::holder::STORE).expect("the engine's goldens");
    let elsewhere = AdapterIdentity::new("another card", "its driver", "vulkan");
    let names = references();
    assert_ne!(names, Vec::<String>::new());
    let mut passed = Vec::new();
    for name in &names {
        let image = image::open(store.reference_path(name))
            .expect("a reference")
            .into_rgba8();
        let (width, height) = image.dimensions();
        let pixels = image.as_chunks::<4>().0;
        let is_alike = |rgba: &[u8]| {
            let frame = GoldenFrame::try_new(name, width, height, rgba).expect("a frame");
            match store.compare(&elsewhere, &frame).expect("a comparison") {
                GoldenOutcome::Alike { .. } => true,
                GoldenOutcome::Differs(_) => false,
                other => panic!("{name}: {other:?}"),
            }
        };
        let width = width as usize;
        assert!(
            is_alike(&changed(pixels, width, |pixel, _, _| pixel)),
            "{name}"
        );
        let toward = |pixel: [u8; 4], other: [u8; 4], share: f32| {
            std::array::from_fn(|channel| {
                let (from, to) = (f32::from(pixel[channel]), f32::from(other[channel]));
                // Between two bytes.
                (from + (to - from) * share).round() as u8
            })
        };
        let defects = [
            (
                "moved by a pixel",
                changed(pixels, width, |_, left, _| left),
            ),
            (
                "faded by a twentieth",
                changed(pixels, width, |pixel, _, ground| {
                    toward(pixel, ground, 0.05)
                }),
            ),
            (
                "red for blue",
                changed(pixels, width, |[r, g, b, a], _, _| [b, g, r, a]),
            ),
        ];
        for (defect, rgba) in defects {
            if is_alike(&rgba) {
                passed.push(format!("{name}: {defect}"));
            }
        }
    }
    assert!(
        passed.is_empty(),
        "taken for a card's own drawing: {passed:#?}"
    );
}
