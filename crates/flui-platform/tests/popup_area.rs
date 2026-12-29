//! What a window's snapshot says of where its popups may go, and what it is
//! asked of them (ADR-0536 §2 and §3).

use flui_foundation::geometry::{DevicePixelRatio, Point, Rect, Size};
use flui_foundation::{IdMint, PopupId};
use flui_platform::popup::{
    PlacementSide, PopupArea, PopupCommand, PopupGeneration, PopupPage, PopupPlacement, PopupShow,
    ShownPopups, WorkAreas,
};
use flui_platform::{
    AdmissionError, InvalidGeometry, WindowCapabilities, WindowCapability, WindowCommand,
    WindowExtent, WindowGeometry, WindowState,
};

fn extent(width: f64, height: f64) -> WindowExtent {
    WindowExtent::try_new(Size::new(width, height)).expect("a finite extent")
}

fn popup() -> PopupId {
    IdMint::new().next().expect("a fresh mint issues")
}

fn page(size: WindowExtent, anchor: Rect) -> PopupPage {
    PopupPage::new(size, anchor, PopupPlacement::new(PlacementSide::Below))
}

/// A monitor's size is what fits on it at the window's scale, not its own, and
/// one to the left of the window is at negative coordinates.
#[test]
fn work_areas_are_measured_from_the_content_at_its_scale() {
    let areas = WorkAreas::around(
        Point::new(2020.0, 40.0),
        DevicePixelRatio::try_new(2.0).expect("a ratio"),
        [
            Rect::from_ltrb(0.0, 0.0, 1920.0, 1080.0),
            Rect::from_ltrb(1920.0, 0.0, 5760.0, 2100.0),
        ],
    )
    .expect("two areas");
    assert_eq!(
        areas.areas(),
        [
            Rect::from_ltrb(-1010.0, -20.0, -50.0, 520.0),
            Rect::from_ltrb(-50.0, -20.0, 1870.0, 1030.0),
        ]
    );
}

#[test]
fn a_popup_goes_on_the_area_that_holds_its_anchor_or_the_nearest() {
    let left = Rect::from_ltrb(-1000.0, 0.0, 0.0, 800.0);
    let right = Rect::from_ltrb(0.0, 0.0, 1000.0, 600.0);
    let areas = WorkAreas::try_new([left, right]).expect("two areas");
    let at = |x: f64, y: f64| Rect::from_ltrb(x - 10.0, y - 5.0, x + 10.0, y + 5.0);
    for (case, anchor, area) in [
        ("inside the left", at(-500.0, 700.0), left),
        ("inside the right", at(500.0, 300.0), right),
        ("across the edge, its centre right", at(4.0, 300.0), right),
        ("across the edge, its centre left", at(-4.0, 300.0), left),
        ("under the right one", at(900.0, 700.0), right),
        (
            "under the right one, nearer the left",
            at(20.0, 780.0),
            left,
        ),
    ] {
        assert_eq!(areas.holding(anchor), area, "{case}");
    }
}

#[test]
fn what_is_no_area_is_no_work_area() {
    let good = Rect::from_ltrb(0.0, 0.0, 10.0, 10.0);
    let none = [
        Rect::from_ltrb(0.0, 0.0, 0.0, 10.0),
        Rect::from_ltrb(0.0, 10.0, 10.0, 10.0),
        Rect::from_ltrb(0.0, 0.0, f64::NAN, 10.0),
        Rect::from_ltrb(0.0, 0.0, f64::INFINITY, 10.0),
    ];
    assert_eq!(WorkAreas::try_new(none), None);
    let kept = WorkAreas::try_new(none.into_iter().chain([good])).expect("one area");
    assert_eq!(kept.areas(), [good]);
}

fn state(popups: WindowCapability, area: PopupArea) -> WindowState {
    let mut parts = WindowCapabilities::NONE.into_parts();
    parts.popups = popups;
    let size = extent(800.0, 600.0);
    WindowState::new(WindowGeometry::unplaced(size), size)
        .with_capabilities(parts.into_capabilities())
        .with_popup_area(area)
}

#[test]
fn a_window_that_shows_no_popups_offers_no_area() {
    let area = PopupArea::Compositor {
        output: extent(1920.0, 1080.0),
    };
    let first = state(WindowCapability::Native, PopupArea::Inside);
    let offered = first
        .successor(state(WindowCapability::Native, area.clone()))
        .expect("a revision");
    assert_eq!(offered.popup_area, area);
    assert!(offered.revision > first.revision, "an area is a fact");
    let withheld = offered
        .successor(state(WindowCapability::NOT_ON_THIS_PLATFORM, area))
        .expect("a revision");
    assert_eq!(withheld.popup_area, PopupArea::Inside);
}

#[test]
fn a_popup_with_no_area_or_no_place_is_refused() {
    let capabilities = WindowCapabilities::ALL.publish().expect("a publication");
    let admitted = |page: PopupPage| {
        WindowCommand::Popup(PopupCommand::Show(Box::new(PopupShow::new(popup(), page))))
            .admit(&capabilities)
            .map(drop)
    };
    let refused = |error| Err(AdmissionError::InvalidGeometry(error));
    let (size, anchor) = (extent(120.0, 80.0), Rect::from_ltrb(10.0, 10.0, 60.0, 30.0));
    assert_eq!(admitted(page(size, anchor)), Ok(()));
    assert_eq!(
        admitted(page(size, anchor).at(Point::new(-40.0, 900.0))),
        Ok(()),
        "past the window's edge"
    );
    assert_eq!(
        admitted(page(extent(0.0, 80.0), anchor)),
        refused(InvalidGeometry::Empty {
            width: 0.0,
            height: 80.0
        })
    );
    assert_eq!(
        admitted(page(size, anchor).at(Point::new(f64::NAN, 0.0))),
        refused(InvalidGeometry::Position {
            x: f64::NAN,
            y: 0.0
        })
    );
    assert_eq!(
        admitted(page(size, Rect::from_ltrb(10.0, 10.0, 60.0, f64::INFINITY))),
        refused(InvalidGeometry::Position {
            x: 60.0,
            y: f64::INFINITY
        })
    );
    for (case, anchor, width, height) in [
        (
            "right before left",
            Rect::from_ltrb(60.0, 10.0, 10.0, 30.0),
            -50.0,
            20.0,
        ),
        (
            "bottom above top",
            Rect::from_ltrb(10.0, 30.0, 60.0, 10.0),
            50.0,
            -20.0,
        ),
        (
            "too wide",
            Rect::from_ltrb(-1e308, 0.0, 1e308, 10.0),
            f64::INFINITY,
            10.0,
        ),
        (
            "too high",
            Rect::from_ltrb(0.0, -1e308, 10.0, 1e308),
            10.0,
            f64::INFINITY,
        ),
    ] {
        assert_eq!(
            admitted(page(size, anchor)),
            refused(InvalidGeometry::Extent { width, height }),
            "{case}"
        );
    }
    assert_eq!(
        admitted(page(size, Rect::from_ltrb(10.0, 10.0, 10.0, 10.0))),
        Ok(()),
        "a point, as a context menu's"
    );
}

#[test]
fn generations_count_up() {
    let first = PopupGeneration::FIRST;
    assert!(first.next() > first);
    assert_eq!(first.next().get(), first.get() + 1);
}

/// A window owes the report of each popup it took away or did not show, once, and none of one closed
/// since, which its owner may ask for again.
///
/// Red-check: leave a closed popup among those owed.
/// ```diff
/// src/window/popup/shown.rs
/// -                self.left.retain(|left| *left != id);
/// ```
/// Red-check: owe one twice.
/// ```diff
/// src/window/popup/shown.rs
/// -        if !self.left.contains(&id) {
/// +        if true {
/// ```
#[test]
fn a_window_owes_one_report_of_each_popup_it_left_behind() {
    let ids = IdMint::<PopupId>::new();
    let id = || ids.next().expect("a fresh mint issues");
    let (shown, asked, closed) = (id(), id(), id());
    let anchor = Rect::from_ltrb(10.0, 10.0, 60.0, 30.0);
    let show = |id| {
        let show = PopupShow::new(id, page(extent(120.0, 80.0), anchor));
        PopupCommand::Show(Box::new(show))
    };
    let mut popups = ShownPopups::default();
    popups.take(show(shown), true);
    popups.take(show(closed), true);
    popups.leave();
    for again in [shown, asked, asked] {
        popups.take(show(again), false);
    }
    popups.take(PopupCommand::Close(closed), false);
    assert_eq!(popups.as_slice(), []);
    assert_eq!(popups.take_left(), [shown, asked]);
    assert_eq!(popups.take_left(), []);
}
