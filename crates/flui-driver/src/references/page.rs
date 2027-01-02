//! The changes that wait as one HTML file, for a reader with a browser and no project.
//!
//! What it shows comes from the tests' programs, so all of it is text: every `<`, `>`, `&` and quote is
//! escaped, and a character that would act on the text is written out. The file runs no script and names no
//! address, and its policy lets a browser follow neither.

use std::fmt::Write as _;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use flui_protocol::references::ReferenceView;

use super::pending::lasted;
use super::picture::{self, png_within};
use super::{Change, Changes, Pending, lines};
use crate::pixels::{DeviceRect, Image};
use crate::untrusted_text::{acts_on_text, push_cut};

/// The longest page, in bytes.
const MAX_PAGE: usize = 16 << 20;

/// How much of it the changes with their pictures may take: the rest is for those without.
const WITH_PICTURES: usize = 12 << 20;

/// The most pixels that are decoded for one page, whether or not their pictures fit: those of 128 goldens
/// of a megapixel, each before and after.
const MAX_PIXELS: u64 = 256 << 20;

/// What is kept for the end of the page.
const END: usize = 1 << 10;

/// The longest side of one of the pictures side by side.
const MAX_PANE: u32 = 1024;

/// The longest side of the picture that shows where they are.
const MAX_WHOLE: u32 = 480;

/// The most characters of a change's numbers, and of one shown without its pictures.
const MAX_SUMMARY: usize = 8 << 10;
const MAX_SUMMARY_ALONE: usize = 400;

/// The most tests that are named of one change.
const MAX_HOLDERS: usize = 8;

/// The most characters of the name of a test.
const MAX_NAME: usize = 300;

/// The head of the page. Its colours are those of the reader's system, light or dark.
const HEAD: &str = r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src data:; style-src 'unsafe-inline'">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="color-scheme" content="light dark">
<title>Changed references</title>
<style>
:root { color-scheme: light dark; --page: #f6f7f9; --card: #ffffff; --text: #1b1f24; --quiet: #57606a; --line: #d5dae0; --goes: #ffebe9; --comes: #dafbe1; --goes-text: #82071e; --comes-text: #0a4f1c; --trouble: #9a3412; --sheet: #e9ecf0; }
@media (prefers-color-scheme: dark) { :root { --page: #0f1216; --card: #181c22; --text: #e6e9ed; --quiet: #9aa4af; --line: #2e353e; --goes: #45191c; --comes: #12361f; --goes-text: #ffc1bc; --comes-text: #a5e8b4; --trouble: #fdba74; --sheet: #242a32; } }
* { box-sizing: border-box; }
body { margin: 0 auto; max-width: 1240px; padding: 32px 24px 64px; background: var(--page); color: var(--text); font: 15px/1.5 system-ui, sans-serif; }
h1 { margin: 0 0 8px; font-size: 24px; line-height: 1.25; }
h2 { margin: 0; font: 600 16px/1.4 ui-monospace, monospace; overflow-wrap: anywhere; }
p { margin: 4px 0; max-width: 76ch; }
code, pre { font: 13px/1.5 ui-monospace, monospace; }
article { margin-top: 24px; padding: 20px; background: var(--card); border: 1px solid var(--line); border-radius: 8px; }
.quiet { color: var(--quiet); }
.trouble { color: var(--trouble); font-weight: 600; }
ul { margin: 4px 0; padding: 0; list-style: none; color: var(--quiet); overflow-wrap: anywhere; }
pre { margin: 12px 0; white-space: pre-wrap; overflow-wrap: anywhere; }
pre.lines { padding: 8px 0; border: 1px solid var(--line); border-radius: 6px; }
pre.lines > * { display: block; padding: 0 12px; text-decoration: none; }
del { background: var(--goes); color: var(--goes-text); }
ins { background: var(--comes); color: var(--comes-text); }
.panes { display: flex; flex-wrap: wrap; gap: 16px; margin: 16px 0; align-items: flex-start; }
figure { margin: 0; min-width: 0; max-width: 100%; }
figcaption { margin-bottom: 6px; font-size: 13px; color: var(--quiet); }
.frame { position: relative; display: inline-block; max-width: 100%; border: 1px solid var(--line); background: var(--sheet); line-height: 0; }
.frame img { max-width: 100%; height: auto; }
.box { position: absolute; border: 2px solid #ff2d55; outline: 1px solid #ffffff; }
</style>
</head>
<body>
"#;

/// `changes` as one HTML file of at most 16 MiB. A change whose pictures do not fit keeps its file and its
/// numbers, and past all of them the page says how many more there are.
#[must_use]
pub fn page(pending: &Pending, changes: &Changes) -> String {
    page_of(pending, changes, MAX_PIXELS)
}

/// [`page`], for which at most so many `pixels` are decoded.
fn page_of(pending: &Pending, changes: &Changes, mut pixels: u64) -> String {
    let mut page = String::from(HEAD);
    let waiting = &changes.waiting;
    page.push_str("<h1>");
    match waiting.len() {
        0 => page.push_str("No change waits"),
        1 => page.push_str("1 change waits"),
        many => {
            let _ = write!(page, "{many} changes wait");
        }
    }
    page.push_str("</h1>\n<p class=\"quiet\">What the last runs of the tests of <code>");
    escape(&mut page, &pending.directory_name());
    page.push_str(
        "</code> would change in the files they hold. A file is as it was until its change is taken: \
         <code>flui test --review</code> asks of each.</p>\n",
    );
    tell_the_rest(&mut page, changes);
    for (at, change) in waiting.iter().enumerate() {
        if page.len() < WITH_PICTURES {
            let entry = entry(pending, change, Some(&mut pixels));
            if page.len() + entry.len() <= WITH_PICTURES {
                page.push_str(&entry);
                continue;
            }
        }
        // It alone goes without: a smaller one after it may have its pictures.
        let entry = entry(pending, change, None);
        if page.len() + entry.len() > MAX_PAGE - END {
            let _ = writeln!(
                page,
                "<p class=\"trouble\">{} more are not on this page.</p>",
                waiting.len() - at
            );
            break;
        }
        page.push_str(&entry);
    }
    page.push_str("</body>\n</html>\n");
    page
}

/// Says what of the store is not on the page.
fn tell_the_rest(page: &mut String, changes: &Changes) {
    let mut tell = |of: usize, what: &str| {
        if of > 0 {
            let _ = writeln!(page, "<p class=\"trouble\">{of} {what}.</p>");
        }
    };
    tell(
        changes.unreadable.len(),
        "cannot be read as changes: <code>flui test --review</code> says why",
    );
    tell(
        changes.elsewhere,
        "for files outside the project, or in cargo's directory",
    );
    if changes.is_cut {
        page.push_str("<p class=\"trouble\">More waits than is looked at at once.</p>\n");
    }
}

/// What the page has of `change`, with its pictures or lines where `pixels` says how many may still be
/// decoded for them, and takes off those that are.
fn entry(pending: &Pending, change: &Change, pixels: Option<&mut u64>) -> String {
    let mut entry = String::from("<article>\n<h2>");
    escape(&mut entry, &pending.name_of(change.reference()));
    entry.push_str("</h2>\n<p class=\"quiet\">");
    escape_cut(&mut entry, change.kind().trim(), MAX_NAME);
    if !change.had_a_reference() {
        entry.push_str(", a new file");
    }
    let _ = write!(entry, ", change <code>{}</code></p>\n<ul>", change.id());
    for (test, age) in change.held_by().take(MAX_HOLDERS) {
        entry.push_str("<li>held by ");
        escape_cut(&mut entry, test, MAX_NAME);
        if let Some(age) = age {
            let _ = write!(entry, ", {} before this page", lasted(age));
        }
        entry.push_str("</li>");
    }
    let more = change.held_by().count().saturating_sub(MAX_HOLDERS);
    if more > 0 {
        let _ = write!(entry, "<li>and by {more} more</li>");
    }
    entry.push_str("</ul>\n<pre>");
    let most = if pixels.is_some() {
        MAX_SUMMARY
    } else {
        MAX_SUMMARY_ALONE
    };
    escape_cut(&mut entry, change.summary().trim_end(), most);
    entry.push_str("</pre>\n");
    match pending.contents(change) {
        Err(why) => {
            entry.push_str("<p class=\"trouble\">Not to be taken: ");
            escape(&mut entry, &why.to_string());
            entry.push_str(".</p>\n");
        }
        Ok(contents) => {
            let before = contents.before.as_deref();
            let shown = match pixels {
                None => Err("What differs is not shown: the page has no room for it".to_owned()),
                Some(left) if picture::is_one(&change.candidate()) => {
                    pictures(&mut entry, before, &contents.after, left)
                }
                Some(_) => text(&mut entry, before, &contents.after),
            };
            if let Err(why) = shown {
                entry.push_str("<p class=\"trouble\">");
                escape(&mut entry, &why);
                entry.push_str(".</p>\n");
            }
        }
    }
    entry.push_str("</article>\n");
    entry
}

/// Adds the lines that differ.
fn text(entry: &mut String, before: Option<&[u8]>, after: &[u8]) -> Result<(), String> {
    let text = lines::difference(before, after, usize::MAX)?;
    entry.push_str("<pre class=\"lines\">");
    for line in &text.lines {
        let tag = match line.as_bytes().first() {
            Some(b'-') => "del",
            Some(b'+') => "ins",
            _ => "span",
        };
        let _ = write!(entry, "<{tag}>");
        escape(entry, line);
        let _ = write!(entry, "</{tag}>");
    }
    entry.push_str("</pre>\n");
    if text.omitted > 0 {
        let _ = writeln!(
            entry,
            "<p class=\"quiet\">{} more lines are not shown.</p>",
            text.omitted
        );
    }
    Ok(())
}

/// Adds the pictures of a change, and where in all of the picture they are. Takes off `pixels` those it decodes.
fn pictures(
    entry: &mut String,
    before: Option<&[u8]>,
    after: &[u8],
    pixels: &mut u64,
) -> Result<(), String> {
    let Some(left) = pixels.checked_sub(picture::to_decode(before, after)) else {
        // Nor is any after it: a page is made in a bounded time.
        *pixels = 0;
        return Err(
            "What differs is not shown: the page has as many pictures as are read for one"
                .to_owned(),
        );
    };
    *pixels = left;
    let views = picture::views(before, after, &|| false)?;
    let region = views.region;
    let of = match &views.whole {
        Some(whole) => format!(
            "{} x {} pixels at {}, {} of {} x {}",
            region.width,
            region.height,
            region.x,
            region.y,
            whole.width(),
            whole.height()
        ),
        None => format!("all {} x {} pixels", region.width, region.height),
    };
    let _ = writeln!(entry, "<p class=\"quiet\">What differs, {of}:</p>");
    entry.push_str("<div class=\"panes\">\n");
    for (shows, image) in &views.panes {
        let (caption, is) = match shows {
            ReferenceView::Before => ("Before", "the file as it is"),
            ReferenceView::After => ("After", "what the test drew"),
            _ => ("Difference", "red where a pixel differs"),
        };
        let size = format!("{} x {} pixels", image.width(), image.height());
        figure(
            entry,
            caption,
            &format!("{is}, {size}"),
            image,
            MAX_PANE,
            None,
        )?;
    }
    if let Some(whole) = &views.whole {
        let is = "what the test drew, with a frame around the part that differs";
        figure(entry, "All of it", is, whole, MAX_WHOLE, Some(region))?;
    }
    entry.push_str("</div>\n");
    Ok(())
}

/// Adds `image`, its longer side at most `side`, under `caption`, with a frame around `region` of it; `is` says
/// what it shows to who cannot see it.
fn figure(
    entry: &mut String,
    caption: &str,
    is: &str,
    image: &Image,
    side: u32,
    region: Option<DeviceRect>,
) -> Result<(), String> {
    let png = png_within(image, side).map_err(|error| error.to_string())?;
    let _ = write!(
        entry,
        "<figure><figcaption>{caption}</figcaption><div class=\"frame\"><img alt=\"{caption}, {is}\" \
         src=\"data:image/png;base64,"
    );
    STANDARD.encode_string(png, entry);
    entry.push_str("\">");
    if let Some(region) = region {
        let share = |part: u32, of: u32| f64::from(part) / f64::from(of) * 100.0;
        let _ = write!(
            entry,
            "<span class=\"box\" style=\"left:{:.2}%;top:{:.2}%;width:{:.2}%;height:{:.2}%\"></span>",
            share(region.x, image.width()),
            share(region.y, image.height()),
            share(region.width, image.width()),
            share(region.height, image.height()),
        );
    }
    entry.push_str("</div></figure>\n");
    Ok(())
}

fn escape_cut(to: &mut String, text: &str, most: usize) {
    let mut cut = String::new();
    push_cut(&mut cut, text, most);
    escape(to, &cut);
}

/// Adds `text` so that a browser shows it as it is written, whatever is in it.
fn escape(to: &mut String, text: &str) {
    for c in text.chars() {
        match c {
            '&' => to.push_str("&amp;"),
            '<' => to.push_str("&lt;"),
            '>' => to.push_str("&gt;"),
            '"' => to.push_str("&quot;"),
            '\'' => to.push_str("&#39;"),
            '\n' => to.push('\n'),
            c if acts_on_text(c) => to.extend(c.escape_default()),
            c => to.push(c),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pixels::encode_png;
    use crate::testing::references::Scene;
    use flui_foundation::testing::references::Candidate;

    /// Has a test leave the golden `name`, new, of `side` pixels a side.
    fn golden(scene: &Scene, name: &str, side: u32) {
        let image = Image::filled(side, side, [9, 9, 9, 255]).expect("small");
        scene.leaves(
            "cart::empty",
            &Candidate {
                kind: "golden",
                reference: &scene.file(name),
                before: None,
                bytes: &encode_png(&image).expect("a PNG"),
                difference: None,
                summary: "a new one",
                depends_on: &[],
            },
        );
    }

    /// The first that is more than what is left ends it, whatever is after it; one that is refused by its
    /// size alone takes none of it, and a text no pixel.
    #[test]
    fn a_page_decodes_so_many_pixels_and_no_more() {
        let scene = Scene::new();
        golden(&scene, "a.png", 5000);
        golden(&scene, "b.png", 10);
        golden(&scene, "c.png", 10);
        golden(&scene, "d.png", 1);
        let text = scene.write("e.jsonl", "old");
        scene.differs("a", &text, crate::testing::references::ReferenceCase::MOVED);
        let pending = scene.pending();
        let changes = pending.changes().expect("the store reads");
        for (most, pictures) in [(200, 2), (199, 1), (99, 0), (201, 3)] {
            let page = page_of(&pending, &changes, most);
            assert_eq!(page.matches("<img ").count(), pictures, "{most}");
            let told = page.matches("as many pictures as are read").count();
            assert_eq!(told, 3 - pictures, "{most}");
            assert!(page.contains("5000 x 5000 pixels, and the most"));
            assert!(page.contains("<ins>+new"));
            assert_eq!(page.matches("<article>").count(), 5);
        }
    }
}
