//! What a control's text and icons are drawn in where they name no colour of their own.

use flui_material::{
    AlertDialog, InputDecoration, Tab, TabBar, TabController, TextField, Theme, ThemeData,
};
use flui_sdk::painting::DrawOp;
use flui_sdk::painting::styling::Color;
use flui_sdk::widgets::{Icon, IconData, Text, TextEditingController};
use flui_testing::scenario::Tester;

/// The ink of each paragraph of the frame, in the order painted.
fn inks(t: &mut Tester) -> Vec<Color> {
    let ops = t.frame().draw_list();
    ops.iter()
        .filter_map(|command| match &command.op {
            DrawOp::Paragraph {
                paragraph, fill, ..
            } => paragraph
                .runs()
                .next()
                .and_then(|run| run.fill().unwrap_or(fill).color()),
            _ => None,
        })
        .collect()
}

/// A tab's icon takes the colour of its label, selected or not.
#[test]
fn a_tabs_icon_takes_the_colour_of_its_label() {
    const STAR: char = '\u{E838}';
    let icon = || Icon::new(IconData::new(u32::from(STAR)).with_font_family("Material Icons"));
    let theme = ThemeData::light();
    let colors = theme.color_scheme;
    let bar = TabBar::secondary(vec![
        Tab::text("One").icon(icon()),
        Tab::text("Two").icon(icon()),
    ])
    .controller(TabController::new(2, 0));
    let mut t = Tester::mount(Theme::new(theme, bar));
    let (on, off) = (colors.on_surface, colors.on_surface_variant);
    assert_eq!(inks(&mut t), [on, on, off, off]);
    t.finish();
}

/// The text of a disabled field fades with its label; one that takes input keeps the theme's.
#[test]
fn a_disabled_fields_text_fades() {
    let theme = ThemeData::light();
    let colors = theme.color_scheme;
    for (enabled, color) in [
        (true, colors.on_surface),
        (false, colors.on_surface.with_opacity(0.38)),
    ] {
        let field = TextField::new(TextEditingController::with_text("Ada"))
            .decoration(InputDecoration {
                label_text: Some("Name".to_owned()),
                ..InputDecoration::default()
            })
            .enabled(enabled);
        let mut t = Tester::mount(Theme::new(theme.clone(), field));
        let inks = inks(&mut t);
        let drawn = inks.iter().filter(|ink| **ink == color).count();
        // The label of a field at rest is `onSurfaceVariant`, and fades as the text does.
        assert_eq!(drawn, if enabled { 1 } else { 2 }, "{inks:?}");
        t.finish();
    }
}

/// A dialog's text is drawn in `onSurfaceVariant`, its title in `onSurface`.
#[test]
fn a_dialogs_text_stands_back_from_its_title() {
    let theme = ThemeData::light();
    let colors = theme.color_scheme;
    let dialog = AlertDialog::new()
        .title(Text::new("Title"))
        .content(Text::new("Text"));
    let mut t = Tester::mount(Theme::new(theme, dialog));
    assert_eq!(inks(&mut t), [colors.on_surface, colors.on_surface_variant]);
    t.finish();
}
