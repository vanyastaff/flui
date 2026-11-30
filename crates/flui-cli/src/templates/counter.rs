use super::{DependencySource, FrameworkPackage, ProjectPlan};

pub fn generate(
    name: &str,
    app_id: &str,
    source: &DependencySource,
    platforms: &[String],
) -> ProjectPlan {
    let lib_name = name.replace('-', "_");
    ProjectPlan::new()
        .file("Cargo.toml", cargo_toml(name, source))
        .file("src/lib.rs", LIB)
        .file("src/main.rs", super::main_rs(&lib_name))
        .file("flui.toml", flui_toml(name, app_id, platforms))
        .file("README.md", readme(name))
        // Git keeps no empty directory; a hidden file is no asset (ADR-0384 §3).
        .file("assets/.gitkeep", "")
}

fn cargo_toml(name: &str, source: &DependencySource) -> String {
    let version = env!("CARGO_PKG_VERSION");

    let deps = format!(
        "{}flui = {}",
        super::APPLICATION_FEATURES_COMMENT,
        source.dependency(FrameworkPackage::Facade, super::APPLICATION_FEATURES)
    );
    let test_deps = format!(
        "flui = {}",
        source.dependency(FrameworkPackage::Facade, &["testing"])
    );
    let mode_comment = if matches!(source, DependencySource::Local(_)) {
        " (local development)"
    } else {
        ""
    };
    let profiles = super::PROFILES;

    format!(
        r#"# FLUI Template v{version}{mode_comment}

# Standalone workspace declaration so this project is not absorbed into
# any parent workspace that may contain the FLUI source tree.
[workspace]

[package]
name = "{name}"
version = "0.1.0"
edition = "2024"
rust-version = "1.100"

[dependencies]
{deps}

[dev-dependencies]
{test_deps}

{profiles}"#
    )
}

const LIB: &str = r#"//! The application, and the entry points the platforms call.
//!
//! [`run`] is where every platform starts: `src/main.rs` calls it on the
//! desktop, iOS and the web, and on Android `#[flui::main]` makes it the
//! entry `NativeActivity` calls once it has loaded this crate as a `cdylib`
//! (`flui build android`).

use flui::prelude::*;
use flui::widgets::SafeArea;

/// Start the application in a window with [`CounterView`] as its root.
#[flui::main]
pub fn run() -> Result<(), flui::LaunchError> {
    flui::run_app(CounterView)
}

#[derive(Clone, StatefulView)]
pub struct CounterView;

pub struct CounterState {
    count: Signal<usize>,
}

impl StatefulView for CounterView {
    type State = CounterState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        CounterState {
            count: ctx.signal(0),
        }
    }
}

impl ViewState<CounterView> for CounterState {
    fn build(&self, _view: &CounterView, ctx: &dyn BuildContext) -> impl IntoView {
        let count = self.count;

        SafeArea::new(
            Center::new().child(
                Column::new((
                    Text::new("You have pushed the button this many times:"),
                    SizedBox::height(16.0),
                    Text::new(count.get(ctx).to_string()),
                    SizedBox::height(16.0),
                    RawButton::new(Text::new("Increment"))
                        .on_pressed(move |ctx| count.update(ctx, |n| *n += 1)),
                ))
                .main_axis_alignment(MainAxisAlignment::Center),
            ),
        )
    }
}

/// The application's scenarios. Each one is a function over any connection,
/// so the list `scenarios!` makes of them runs headless here, as a
/// `#[test]` named `headless::<scenario>`, and `each` visits them over any
/// other connection.
#[cfg(test)]
mod tests {
    use super::*;
    use flui::testing::scenario::{Connection, Tester, WindowSpec, find, matcher::exists};

    /// The root every scenario mounts.
    fn counter() -> CounterView {
        CounterView
    }

    fn counter_increments<C: Connection>(t: &mut Tester<C>) {
        t.expect(&find::text("0"), exists());
        t.tap(&find::button("Increment"));
        t.expect(&find::text("1"), exists());
        t.tap(&find::button("Increment"));
        t.expect(&find::text("2"), exists());
    }

    /// The counter is centred on the surface, not merely wrapped in a
    /// `Center`: a `Column` fills the height it is given and packs its
    /// children at the top unless it is told to centre them
    /// (`MainAxisAlignment::Center`).
    fn counter_content_is_centred<C: Connection>(t: &mut Tester<C>) {
        let top = t.rect(&find::text("You have pushed the button this many times:"));
        let bottom = t.rect(&find::button("Increment"));
        let centre = (top.y + bottom.y + bottom.height) / 2.0;
        assert!(
            (centre - 160.0).abs() <= 1.0,
            "the content spans y {}..{} of a 320 pt surface",
            top.y,
            bottom.y + bottom.height
        );
    }

    flui::testing::scenarios! {
        root: counter,
        window: WindowSpec::new(480, 320),
        [counter_increments, counter_content_is_centred]
    }

    /// Two applications mounted side by side: a scenario drives one, so
    /// this stays a test of its own.
    #[test]
    fn each_app_owns_its_state() {
        let mut first = Tester::mount(CounterView);
        first.tap(&find::button("Increment"));
        let mut second = Tester::mount(CounterView);
        second.expect(&find::text("0"), exists());
    }
}
"#;

fn flui_toml(name: &str, app_id: &str, platforms: &[String]) -> String {
    let platform_list = if platforms.is_empty() {
        r#"["windows", "linux", "macos"]"#.to_string()
    } else {
        let quoted: Vec<String> = platforms.iter().map(|p| format!("\"{p}\"")).collect();
        format!("[{}]", quoted.join(", "))
    };

    format!(
        r#"[app]
name = "{name}"
version = "0.1.0"
id = "{app_id}"

[build]
target_platforms = {platform_list}

[assets]
# Asset directories
directories = ["assets"]

# [[fonts]]
# family = "Roboto"
# fonts = [
#     {{ asset = "fonts/Roboto-Regular.ttf", weight = 400, style = "normal" }},
# ]
"#
    )
}

fn readme(name: &str) -> String {
    format!(
        r"# {name}

A FLUI counter application. Press Increment to update the count.
The generated tests tap the button and check what the screen shows.

## Getting Started

Run the application:

```bash
flui run
```

Build for release:

```bash
flui build desktop --release
```

Run tests:

```bash
flui test
```

## Learn More

- [FLUI Documentation](https://github.com/vanyastaff/flui)
- [Examples](https://github.com/vanyastaff/flui/tree/main/examples)
"
    )
}
