//! The gallery as an application: every page opens, builds its stories and settles, and the
//! home reaches a page and comes back.

use std::cell::Cell;
use std::collections::BTreeSet;
use std::time::Duration;

use flui::cupertino::CupertinoActivityIndicator;
use flui::foundation::CreationSite;
use flui::prelude::*;

use flui::rendering::objects::{RenderErrorBox, RenderTexture};
use flui::testing::scenario::AuditRule;
use flui::testing::scenario::find::{Find, One};
use flui::testing::scenario::matcher::{exists, gone};
use flui::testing::scenario::{
    InspectLevel, InspectValue, TestError, TestWindow, Tester, WindowSpec, find,
};
use flui::widgets::AnimatedOpacity;
use flui_gallery::motion::{self, PLAY, RUN, STOP};
use flui_gallery::{Gallery, GalleryRoute, Page};

/// A verb's failure as the line of a page's failure.
fn text(error: TestError) -> String {
    error.to_string()
}

/// Refuses a frame that holds a view whose build or state panicked, `when` saying at which
/// point of the page's check. The tree keeps such a panic to the view and draws an error box
/// in its place, and the end of a test does not raise it, so a page is asked for it.
fn no_view_panicked(t: &mut Tester, when: &str) -> Result<(), String> {
    match t.frame().render_all::<RenderErrorBox>().len() {
        0 => Ok(()),
        failed => Err(format!("{failed} of its views panicked {when}")),
    }
}

/// Refuses a page with a render object no element of the widget tree names as its own: the
/// inspected widgets would leave out what a person sees.
fn every_render_object_has_its_widget(t: &mut Tester) -> Result<(), String> {
    let widgets = t
        .try_inspect_widget_tree(InspectLevel::Summary)
        .map_err(text)?;
    let render = t
        .try_inspect_render_tree(InspectLevel::Summary)
        .map_err(text)?;
    if widgets.truncated || render.truncated {
        return Err("the page is larger than one inspection reads".to_owned());
    }
    let made: BTreeSet<_> = widgets
        .nodes
        .iter()
        .flat_map(|it| it.node().links.iter())
        .collect();
    let mut left = render.nodes.iter().filter(|it| !made.contains(&it.id));
    match left.next() {
        None => Ok(()),
        Some(node) => Err(format!(
            "no widget made its {} `{}`, nor {} more",
            node.kind,
            node.id,
            left.count()
        )),
    }
}

/// Refuses a page with a widget it shows that does not name the line of the gallery it was made
/// on: an inspector, a rebuild profile and an error then name its type alone, or a line of the
/// library its constructor is written on. A name the page's tree holds no element of is a value
/// or a widget its first frame does not build.
fn every_widget_names_where_it_was_made(t: &mut Tester, page: &Page) -> Result<(), String> {
    if !CreationSite::KEPT {
        return Ok(());
    }
    let widgets = t
        .try_inspect_widget_tree(InspectLevel::Debug)
        .map_err(text)?;
    let mut lost = BTreeSet::new();
    for name in page.shows.names() {
        let mut made_at = widgets
            .nodes
            .iter()
            .filter(|node| node.kind.as_str() == *name)
            .map(|node| {
                let made_at = node.fields.iter().find(|field| field.name == "created_at");
                match made_at.map(|field| &field.value) {
                    Some(InspectValue::Str(at)) => at.replace('\\', "/"),
                    _ => "nowhere".to_owned(),
                }
            })
            .peekable();
        // `app.rs` makes the home below every page and the frame around it.
        let on_a_page = |at: String| {
            at.starts_with("examples/gallery/src/")
                && !at.starts_with("examples/gallery/src/app.rs")
        };
        if made_at.peek().is_some() && !made_at.any(on_a_page) {
            lost.insert(*name);
        }
    }
    if lost.is_empty() {
        Ok(())
    } else {
        Err(format!("no line of the page is named by {lost:?}"))
    }
}

/// Refuses a page that animates with no story started, `when` saying at which point of the
/// page's check: a story that animates without end opens stopped (ADR-0409 §4).
fn nothing_animates(t: &mut Tester, when: &str) -> Result<(), String> {
    if t.freeze_at(Duration::ZERO).ticking() {
        return Err(format!("it animates {when}"));
    }
    Ok(())
}

/// Refuses a press that changed how many `label` buttons the page has: the loops address each
/// story's button by its index among them, so one more or one fewer would press a story twice
/// and skip another.
fn same_buttons(t: &mut Tester, label: &str, before: u32, index: u32) -> Result<(), String> {
    let now = t
        .try_find_all(&find::button(label).all())
        .map_err(text)?
        .len();
    if u32::try_from(now).ok() != Some(before) {
        return Err(format!(
            "story {index} under `{label}` changes the number of `{label}` buttons from {before} to {now}"
        ));
    }
    Ok(())
}

/// What the stories of a mounted page have to pass (ADR-0409 §4): no view panicked, nothing
/// animates until a story is started, each story `Run` starts animates once started and stops
/// again, each story `Play` plays animates at the press and has stopped 5 s later, and no view
/// panics at any of these changes.
fn check_stories(t: &mut Tester) -> Result<(), String> {
    no_view_panicked(t, "while building")?;
    every_render_object_has_its_widget(t)?;
    nothing_animates(t, "before any story is started")?;
    let on_demand = t
        .try_find_all(&find::button(RUN).all())
        .map_err(text)?
        .len();
    let on_demand = u32::try_from(on_demand).map_err(|_| "too many stories".to_owned())?;
    for index in 0..on_demand {
        // The stories above this one are stopped again, so it is the `index`-th `Run`.
        let run = find::button(RUN).all().nth(index);
        t.try_scroll_into_view(&run).map_err(text)?;
        t.try_tap(&run).map_err(text)?;
        same_buttons(t, STOP, 1, index)?;
        let animates = t.freeze_at(Duration::from_millis(500)).ticking();
        no_view_panicked(t, "once started")?;
        if !animates {
            return Err(format!(
                "story {index} under `{RUN}` does not animate once started"
            ));
        }
        t.try_tap(&find::button(STOP)).map_err(text)?;
        t.pump();
        no_view_panicked(t, "once stopped")?;
        nothing_animates(t, &format!("after story {index} is stopped"))?;
    }
    let pressed = t
        .try_find_all(&find::button(PLAY).all())
        .map_err(text)?
        .len();
    let pressed = u32::try_from(pressed).map_err(|_| "too many stories".to_owned())?;
    for index in 0..pressed {
        let play = find::button(PLAY).all().nth(index);
        t.try_scroll_into_view(&play).map_err(text)?;
        t.try_tap(&play).map_err(text)?;
        same_buttons(t, PLAY, pressed, index)?;
        let plays = t.freeze_at(Duration::from_millis(100)).ticking();
        no_view_panicked(t, "once played")?;
        if !plays {
            return Err(format!("story {index} under `{PLAY}` plays nothing"));
        }
        // The clock stands 100 ms after the press, so 4.9 s more is 5 s after it.
        if t.freeze_at(Duration::from_millis(4900)).ticking() {
            return Err(format!(
                "story {index} under `{PLAY}` still animates 5 s after its press"
            ));
        }
        no_view_panicked(t, "once it played")?;
    }
    Ok(())
}

/// Says which page a failure belongs to when mounting it raises.
struct Opening(&'static str);

impl Drop for Opening {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("The failure above is of the page `{}`.", self.0);
        }
    }
}

/// The window a page is checked in: tall enough to hold every story of a page at once. A
/// scroll view leaves what is far outside its viewport out of the semantics tree, so in a
/// window a page outgrows the stories below it would be neither found nor started; such a
/// page fails at the heading of its first story that is left out.
const WHOLE_PAGE: WindowSpec = WindowSpec::new(800, 16_000);

/// The rules of the end of a test (`EndChecks::RULES`) a page breaks on purpose, and why.
fn shows_on_purpose(slug: &str) -> &'static [(AuditRule, &'static str)] {
    const LINES: (AuditRule, &str) = (AuditRule::TextCut, "a story shows a limit of lines");
    match slug {
        "text" => &[
            LINES,
            (
                AuditRule::ContentOverflow,
                "a story shows `TextOverflow::Visible` in a narrow box",
            ),
        ],
        "rich-text" => &[LINES],
        "toolbar-items" | "toolbar-pages" => &[(
            AuditRule::NoKeyboard,
            "a selection's toolbar stands alone here, without the text whose keys do the same",
        )],
        _ => &[],
    }
}

/// Open the page `slug` in the window the pages are checked in.
fn at(slug: &str) -> Tester {
    let mut t = Tester::mount_in(
        Gallery::at(GalleryRoute::Page {
            slug: slug.to_owned(),
        }),
        TestWindow::new(WHOLE_PAGE),
    );
    for &(rule, reason) in shows_on_purpose(slug) {
        t.expect_finding(rule, reason);
    }
    t
}

/// Refuses a page whose frame changes when every view of it is built again: a render object
/// its first build made without a property the later builds set (ADR-0494).
fn created_in_full(t: &mut Tester) -> Result<(), String> {
    t.try_recompute().map(drop).map_err(text)
}

/// Open `page` at its route and check it as `every_page_opens_at_its_route_and_settles` says.
fn open(page: &'static Page) -> Result<(), String> {
    let _opening = Opening(page.slug);
    let mut t = at(page.slug);
    let checked = (|| {
        t.try_expect(&find::text(page.title), exists())
            .map_err(text)?;
        t.try_expect(&find::text(page.summary), exists())
            .map_err(text)?;
        for story in page.stories {
            t.try_expect(&find::text(story.name), exists())
                .map_err(text)?;
        }
        every_widget_names_where_it_was_made(&mut t, page)?;
        created_in_full(&mut t)?;
        check_stories(&mut t)
    })();
    ended(t, checked)
}

/// End the test of a page: its end checks after checks that passed, and no second report
/// after ones that did not.
fn ended(t: Tester, checked: Result<(), String>) -> Result<(), String> {
    match checked {
        Ok(()) => t.try_finish().map_err(|report| report.to_string()),
        Err(why) => {
            t.finish_unchecked("the page's checks already failed");
            Err(why)
        }
    }
}

/// Every page, opened at its own route: its title, its summary and each story's heading are
/// there, no view of it panicked, its render objects were created as an update leaves them, each
/// story that animates on demand runs and stops, and the end of the test finds the application
/// settled and its frame clean. Every page is opened, and the failure names each one that did
/// not pass.
#[test]
fn every_page_opens_at_its_route_and_settles() {
    let failures = flui_gallery::pages()
        .filter_map(|page| Some(format!("`{}`: {}", page.slug, open(page).err()?)))
        .collect::<Vec<String>>();
    assert!(failures.is_empty(), "\n{}\n", failures.join("\n"));
}

/// The findings of one kind a page has at twice the text and not at its own size, which stand for the
/// reason beside them.
struct StandsAtTwice {
    /// The page and the width of its window, in logical pixels.
    page: (&'static str, u32),
    rule: AuditRule,
    /// Words of the detail that name what is found.
    names: &'static str,
    /// How many findings hold these words: one more is a defect nobody gave a reason for.
    count: usize,
    reason: &'static str,
}

impl StandsAtTwice {
    const fn new(
        page: (&'static str, u32),
        rule: AuditRule,
        names: &'static str,
        count: usize,
        reason: &'static str,
    ) -> Self {
        Self {
            page,
            rule,
            names,
            count,
            reason,
        }
    }
}

const CUT_ON_PURPOSE: &str = "the story shows what `max_lines` leaves out";
const NOTHING_SCROLLS_IT: &str =
    "a table wider than its window has nothing to scroll it sideways (docs/gaps.md)";
const ROWS_KEEP_THEIR_HEIGHT: &str =
    "a data table's rows keep their height whatever their text (docs/gaps.md)";
const NARROW_AT_ANY_SIZE: &str =
    "the button that opens what did not fit is narrow at any size (docs/gaps.md)";

/// The one text of the page that `max_lines` cuts.
const CUT_TEXT: &str = "the text \"A paragraph long enough to wrap onto a s…\" made at ";

const STANDING: &[StandsAtTwice] = &[
    StandsAtTwice::new(
        ("text", 1_200),
        AuditRule::TextCut,
        CUT_TEXT,
        1,
        CUT_ON_PURPOSE,
    ),
    StandsAtTwice::new(
        ("text", 390),
        AuditRule::TextCut,
        CUT_TEXT,
        1,
        CUT_ON_PURPOSE,
    ),
    StandsAtTwice::new(
        ("data-table", 390),
        AuditRule::ContentOverflow,
        "a RenderTable of 358 × ",
        8,
        NOTHING_SCROLLS_IT,
    ),
    StandsAtTwice::new(
        ("data-table", 390),
        AuditRule::ContentOverflow,
        "made at examples/gallery/src/pages/material/data_table.rs",
        6,
        ROWS_KEEP_THEIR_HEIGHT,
    ),
    StandsAtTwice::new(
        ("data-table", 390),
        AuditRule::TargetSize,
        "this cell's hit region is 14.92 × 48 ",
        11,
        "the last column stands past the window, as the table's overflow above",
    ),
    StandsAtTwice::new(
        ("toolbar-items", 390),
        AuditRule::TargetSize,
        "this button's hit region is 36.91 × 56.04 ",
        1,
        NARROW_AT_ANY_SIZE,
    ),
    StandsAtTwice::new(
        ("toolbar-pages", 390),
        AuditRule::TargetSize,
        "this button's hit region is 32.91 × 56.04 ",
        1,
        NARROW_AT_ANY_SIZE,
    ),
];

/// Every page at twice the text, in a window of a desktop and of a phone: nothing on it runs out of its
/// room, the title in the page's bar among it, but what `STANDING` lists, as many findings of each entry
/// as it counts. A control smaller than the platform's target at the authored size too is no matter of the
/// text. A page is judged whole: no rule is left open and no finding uncounted.
#[test]
fn no_page_breaks_a_layout_rule_at_twice_the_text() {
    let mut failures = Vec::new();
    let mut found = vec![0_usize; STANDING.len()];
    for page in flui_gallery::pages() {
        for width in [1_200, 390] {
            let mut t = Tester::mount_in(
                Gallery::at(GalleryRoute::Page {
                    slug: page.slug.to_owned(),
                }),
                TestWindow::new(WindowSpec::new(width, 16_000)),
            );
            let report = match t.try_audit_text_scale(&[1.0, 2.0]) {
                Ok(report) => report,
                Err(TestError::AuditFailed { report, .. }) => *report,
                Err(other) => panic!("`{}` at {width} px: {other}", page.slug),
            };
            t.finish_unchecked("the page is checked at its own size by another test");
            let at = format!("`{}` at {width} px", page.slug);
            let scales: Vec<f64> = (report.text_scales.iter())
                .map(|checked| checked.scale.get())
                .collect();
            assert_eq!(scales, [1.0, 2.0], "{at}: {report:?}");
            for open in &report.not_checked {
                failures.push(format!("{at}: `{}` {}", open.rule.name(), open.reason));
            }
            if report.truncated > 0 {
                failures.push(format!(
                    "{at}: {} findings are not listed",
                    report.truncated
                ));
            }
            for finding in report.findings {
                let from_its_own_size = finding.text_scale.is_some_and(|scale| scale.get() <= 1.0);
                let is_the_size_as_authored =
                    finding.rule == AuditRule::TargetSize && from_its_own_size;
                let on_purpose = (shows_on_purpose(page.slug).iter())
                    .any(|(rule, _)| *rule == finding.rule && from_its_own_size);
                let standing = STANDING.iter().position(|it| {
                    !from_its_own_size
                        && (it.page, it.rule) == ((page.slug, width), finding.rule)
                        && finding.detail.contains(it.names)
                });
                if let Some(index) = standing {
                    found[index] += 1;
                }
                if standing.is_none() && !is_the_size_as_authored && !on_purpose {
                    let rule = finding.rule.name();
                    let from = finding.text_scale;
                    failures.push(format!("{at}: {rule} from {from:?}: {}", finding.detail));
                }
            }
        }
    }
    for (it, found) in STANDING.iter().zip(found) {
        if found != it.count {
            let (slug, width) = it.page;
            failures.push(format!(
                "`{slug}` at {width} px has {found} {} of {:?}, and {} are listed: {}",
                it.rule.name(),
                it.names,
                it.count,
                it.reason
            ));
        }
    }
    assert!(failures.is_empty(), "\n{}\n", failures.join("\n"));
}

/// A view that panics when it is built.
#[derive(Clone, StatelessView)]
struct PanicsInBuild;

impl StatelessView for PanicsInBuild {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        assert!(
            std::hint::black_box(false),
            "the view of this test panics in build"
        );
        SizedBox::shrink()
    }
}

/// A view that panics when it is built stopped after it was built running.
#[derive(Clone, StatefulView)]
struct PanicsOnceStopped {
    running: bool,
}

struct RanBefore(Cell<bool>);

impl StatefulView for PanicsOnceStopped {
    type State = RanBefore;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        RanBefore(Cell::new(false))
    }
}

impl ViewState<PanicsOnceStopped> for RanBefore {
    fn build(&self, view: &PanicsOnceStopped, _ctx: &dyn BuildContext) -> impl IntoView {
        assert!(
            view.running || !self.0.get(),
            "the view of this test panics once stopped"
        );
        self.0.set(view.running);
        SizedBox::shrink()
    }
}

/// A view that goes on animating once it has run, whatever it is told afterwards.
#[derive(Clone, StatefulView)]
struct SpinsOnceRan {
    running: bool,
}

impl StatefulView for SpinsOnceRan {
    type State = RanBefore;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        RanBefore(Cell::new(false))
    }
}

impl ViewState<SpinsOnceRan> for RanBefore {
    fn build(&self, view: &SpinsOnceRan, _ctx: &dyn BuildContext) -> impl IntoView {
        self.0.set(self.0.get() || view.running);
        CupertinoActivityIndicator::new().animating(self.0.get())
    }
}

fn spins_unasked() -> BoxedView {
    CupertinoActivityIndicator::new().animating(true).boxed()
}

fn spins_on_after_stop() -> BoxedView {
    motion::on_demand(|running| SpinsOnceRan { running }.boxed())
}

fn still() -> BoxedView {
    Text::new("Still").boxed()
}

fn panics_in_build() -> BoxedView {
    PanicsInBuild.boxed()
}

fn spins() -> BoxedView {
    motion::on_demand(|running| CupertinoActivityIndicator::new().animating(running).boxed())
}

fn never_animates() -> BoxedView {
    motion::on_demand(|_running| Text::new("Never animates").boxed())
}

fn panics_once_started() -> BoxedView {
    motion::on_demand(|running| {
        if running {
            PanicsInBuild.boxed()
        } else {
            Text::new("Stopped").boxed()
        }
    })
}

fn panics_once_stopped() -> BoxedView {
    motion::on_demand(|running| {
        Column::new((
            CupertinoActivityIndicator::new().animating(running),
            PanicsOnceStopped { running },
        ))
        .boxed()
    })
}

/// Plays at the first press and never stops.
fn plays_forever() -> BoxedView {
    motion::on_press(|presses| {
        CupertinoActivityIndicator::new()
            .animating(presses > 0)
            .boxed()
    })
}

/// Fades at its press, and shows a second story under `Play` once pressed.
fn adds_a_play_story() -> BoxedView {
    motion::on_press(|presses| {
        let fades = AnimatedOpacity::new(if presses % 2 == 1 { 0.2 } else { 1.0 })
            .child(Text::new("Adds a story"));
        if presses > 0 {
            Column::new((fades, plays_briefly())).boxed()
        } else {
            fades.boxed()
        }
    })
}
fn plays_nothing() -> BoxedView {
    motion::on_press(|_presses| Text::new("Plays nothing").boxed())
}

/// Fades at each press, and has faded well within 5 s.
fn plays_briefly() -> BoxedView {
    motion::on_press(|presses| {
        AnimatedOpacity::new(if presses % 2 == 1 { 0.2 } else { 1.0 })
            .child(Text::new("Fades"))
            .boxed()
    })
}

fn panics_once_played() -> BoxedView {
    motion::on_press(|presses| {
        if presses > 0 {
            PanicsInBuild.boxed()
        } else {
            Text::new("Not played").boxed()
        }
    })
}

/// A row of `the_page_checks_refuse_each_broken_story`.
type BrokenStories = (&'static [fn() -> BoxedView], Option<&'static str>);

/// The checks of a page over stories made to break each one: what the stories are, and the
/// words of the failure, or none where the stories pass. The second story of a page is
/// started as the first is, and a panic the tree kept to its view is a failure at every point.
#[test]
fn the_page_checks_refuse_each_broken_story() {
    let cases: [BrokenStories; 15] = [
        (
            &[adds_a_play_story, plays_briefly],
            Some("story 0 under `Play` changes the number of `Play` buttons from 2 to 3"),
        ),
        (&[plays_briefly], None),
        (
            &[still, plays_nothing],
            Some("story 0 under `Play` plays nothing"),
        ),
        (
            &[plays_forever],
            Some("story 0 under `Play` still animates 5 s after its press"),
        ),
        (
            &[plays_briefly, panics_once_played],
            Some("panicked once played"),
        ),
        (&[still], None),
        (&[spins], None),
        (&[spins, spins], None),
        (&[still, panics_in_build], Some("panicked while building")),
        (
            &[never_animates],
            Some("story 0 under `Run` does not animate"),
        ),
        (
            &[spins, never_animates],
            Some("story 1 under `Run` does not animate"),
        ),
        (&[spins, panics_once_started], Some("panicked once started")),
        (&[panics_once_stopped], Some("panicked once stopped")),
        (
            &[still, spins_unasked],
            Some("it animates before any story is started"),
        ),
        (
            &[spins, spins_on_after_stop],
            Some("it animates after story 1 is stopped"),
        ),
    ];
    for (row, (stories, failure)) in cases.into_iter().enumerate() {
        let stories = stories
            .iter()
            .map(|build| build())
            .collect::<Vec<BoxedView>>();
        let mut t = Tester::mount(MaterialApp::new(
            SingleChildScrollView::new()
                .child(Column::new(stories).cross_axis_alignment(CrossAxisAlignment::Start)),
        ));
        let checked = check_stories(&mut t);
        let result = ended(t, checked);
        match failure {
            None => assert_eq!(result, Ok(()), "row {row}"),
            Some(words) => assert!(
                result.as_ref().is_err_and(|why| why.contains(words)),
                "row {row}: {result:?} does not say `{words}`"
            ),
        }
    }
}

#[test]
fn a_route_with_no_page_says_so() {
    let mut t = Tester::mount(Gallery::at(GalleryRoute::Page {
        slug: "no-such-page".to_owned(),
    }));
    t.expect(&find::text("No such page"), exists());
    t.expect(
        &find::text("The gallery has no page \"no-such-page\"."),
        exists(),
    );
    t.finish();
}

/// The home's row of `page`: a button named by the page's title and summary.
fn row(page: &Page) -> Find<One> {
    find::button(format!("{} {}", page.title, page.summary))
}

#[test]
fn the_home_opens_a_page_and_back_returns_to_it() {
    let first = flui_gallery::pages()
        .next()
        .expect("the gallery has a page");
    let mut t = Tester::mount(Gallery::new());
    t.expect(&find::text("FLUI Gallery"), exists());
    t.tap(&row(first));
    t.expect(&find::text(first.summary), exists());
    t.expect(&find::text("FLUI Gallery"), gone());
    t.tap(&find::button("Back"));
    t.expect(&find::text("FLUI Gallery"), exists());
    t.expect(&find::text(first.summary), gone());
    t.finish();
}

/// In a window three rows tall the home has built its first rows and not its last, and
/// scrolling the list builds the last.
#[test]
fn the_home_builds_only_the_rows_it_shows() {
    let last = flui_gallery::pages()
        .last()
        .expect("the gallery has a page");
    let mut t = Tester::mount_in(Gallery::new(), TestWindow::new(WindowSpec::new(400, 240)));
    t.expect(&row(last), gone());
    t.scroll_until_visible(&find::text("Pages"), &row(last));
    t.expect(&row(last), exists());
    t.finish();
}

/// The home has a heading for every catalog and every family of `SECTIONS`.
#[test]
fn the_home_names_each_catalog_and_family() {
    let catalogs = flui_gallery::SECTIONS
        .iter()
        .map(|section| section.catalog.title())
        .collect::<Vec<&str>>();
    assert_eq!(catalogs, ["Widgets", "Material", "Cupertino"]);
    let mut t = Tester::mount(Gallery::new());
    for section in flui_gallery::SECTIONS {
        let catalog = find::text(section.catalog.title());
        t.scroll_until_visible(&find::text("Pages"), &catalog);
        t.expect(&catalog, exists());
        for family in section.families {
            let family = find::text(family.title);
            t.scroll_until_visible(&find::text("Pages"), &family);
            t.expect(&family, exists());
        }
    }
    t.finish();
}

/// A page builds what its stories return, not only their headings: the button of the
/// `ElevatedButton` page's first story is in the tree.
#[test]
fn a_page_builds_what_its_stories_return() {
    let mut t = Tester::mount(Gallery::at(GalleryRoute::Page {
        slug: "elevated-button".to_owned(),
    }));
    t.expect(&find::text("Enabled"), exists());
    t.expect(&find::button("Open"), exists());
    t.finish();
}

/// A story under a button is stopped when its page opens, animates once the button is pressed
/// and stops when it is pressed again: the button the page test looks for is there, under the
/// label of the state it is in.
#[test]
fn an_on_demand_story_starts_and_stops() {
    let mut t = Tester::mount(Gallery::at(GalleryRoute::Page {
        slug: "cupertino-activity-indicator".to_owned(),
    }));
    t.expect(&find::button(RUN), exists());
    t.expect(&find::button(STOP), gone());
    assert!(!t.freeze_at(Duration::from_millis(500)).ticking());
    t.tap(&find::button(RUN));
    t.expect(&find::button(STOP), exists());
    t.expect(&find::button(RUN), gone());
    assert!(t.freeze_at(Duration::from_millis(500)).ticking());
    t.tap(&find::button(STOP));
    t.expect(&find::button(RUN), exists());
    t.finish();
}

/// On the `IgnorePointer` page only the press under `ignoring(false)` is counted: the tester
/// finds the button under the default `IgnorePointer::new()` not
/// actionable.
#[test]
fn the_ignore_pointer_story_counts_only_the_presses_that_reach() {
    let mut t = at("ignore-pointer");
    let unpressed = find::button("Pressed 0 times").all();
    assert_eq!(t.find_all(&unpressed).len(), 2);

    assert!(
        matches!(
            t.try_tap(&unpressed.clone().nth(0)),
            Err(TestError::NotActionable { .. })
        ),
        "the button under the default IgnorePointer takes a tap"
    );
    t.pump();
    assert_eq!(t.find_all(&unpressed).len(), 2);

    t.tap(&unpressed.clone().nth(1));
    t.pump();
    t.expect(&find::button("Pressed 1 times"), exists());
    assert_eq!(t.find_all(&unpressed).len(), 1);
    t.finish();
}

/// The `ClipPath` story that keeps its source token rebuilds at a press with no view
/// panicked. That the token is the same one is not read here: a kept token and a fresh one
/// draw the same frame.
#[test]
fn the_kept_clip_story_rebuilds_at_a_press() {
    let mut t = at("clip-path");
    t.tap(&find::button("Rebuilt 0 times"));
    t.pump();
    t.expect(&find::button("Rebuilt 1 times"), exists());
    no_view_panicked(&mut t, "after the rebuild").expect("the rebuilt clip builds");
    t.finish();
}

/// On the `Text` page a tap on the link span reaches the text's `on_link`, which counts it.
#[test]
fn the_link_story_counts_its_opens() {
    let mut t = at("text");
    t.expect(&find::text("Opened 0 times"), exists());
    t.tap(&find::text("the FLUI repository"));
    t.pump();
    t.expect(&find::text("Opened 1 times"), exists());
    t.finish();
}

/// `Select all` over an area selects every text in it and none that a
/// `SelectionContainer::disabled` keeps out, nor one of an inner area of its own, and the
/// area's `on_selection_changed` hears it.
#[test]
fn select_all_takes_every_text_but_those_kept_out() {
    let mut t = at("selection-container");
    let select_all = find::button("Select all").all();
    t.tap(&select_all.clone().nth(0));
    t.pump();
    t.expect(
        &find::text("on_selection_changed heard: Selected / Selected too"),
        exists(),
    );
    t.tap(&select_all.nth(1));
    t.pump();
    t.expect(
        &find::text("on_selection_changed heard: In the outer area"),
        exists(),
    );
    t.finish();
}

/// On the `ToolbarItems` page an overflow button of the story's own shows the commands the row
/// left out and takes them back, and a controller the app holds does the same from outside.
#[test]
fn the_toolbar_stories_expand_and_go_back() {
    let mut t = at("toolbar-items");
    let look_up = find::button("Look up").all();
    let in_rows = t.find_all(&look_up).len();
    t.tap(&find::button("The rest"));
    t.pump();
    t.expect(&find::button("Back to the row"), exists());
    assert_eq!(
        t.find_all(&look_up).len(),
        in_rows + 1,
        "the hidden command is shown"
    );
    t.tap(&find::button("Back to the row"));
    t.pump();
    t.expect(&find::button("The rest"), exists());
    assert_eq!(
        t.find_all(&look_up).len(),
        in_rows,
        "the command is hidden again"
    );

    t.tap(&find::button("Expand or collapse from outside"));
    t.pump();
    assert_eq!(
        t.find_all(&look_up).len(),
        in_rows + 1,
        "the controller expands its toolbar"
    );
    t.tap(&find::button("Expand or collapse from outside"));
    t.pump();
    assert_eq!(
        t.find_all(&look_up).len(),
        in_rows,
        "the controller takes it back"
    );
    t.finish();
}

/// The `Image` page's gapless stories hand their image the other bytes at a press, kept and
/// cleared, with no view panicked. Which frame shows while the new bytes decode is not read:
/// the headless window draws nothing.
#[test]
fn the_gapless_image_stories_switch_their_bytes_at_a_press() {
    let mut t = at("image");
    let decoding = |name: &str| find::text(format!("Decoding {name}")).all();
    assert_eq!(t.find_all(&decoding("wide.png")).len(), 2);
    let next = find::button("Next image").all();
    t.tap(&next.clone().nth(0));
    t.tap(&next.nth(1));
    t.pump();
    assert_eq!(t.find_all(&decoding("wider.png")).len(), 2);
    no_view_panicked(&mut t, "after the switch").expect("the switched images build");
    t.finish();
}

/// The `Texture` page registers its texture with the window's registry and draws it at each
/// filter quality.
#[test]
fn the_texture_story_registers_and_draws_its_texture() {
    let mut t = at("texture");
    t.expect(&find::text("No texture registry in this window"), gone());
    assert_eq!(t.frame().render_all::<RenderTexture>().len(), 4);
    t.finish();
}

/// What a field's `on_changed` and `on_submitted` hear is written below it, for
/// `EditableText` and for `RawTextField`.
#[test]
fn the_field_stories_echo_what_their_callbacks_hear() {
    for (slug, id) in [("editable-text", "echo"), ("raw-text-field", "raw-echo")] {
        let mut t = at(slug);
        t.type_text(&find::id(id), "hi");
        t.pump();
        t.expect(&find::text("on_changed heard: hi"), exists());
        t.press_keys(&["Enter"]);
        t.pump();
        t.expect(&find::text("on_submitted heard: hi"), exists());
        t.finish();
    }
}
