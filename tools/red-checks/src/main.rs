//! `cargo run -p red-checks [-- <name>]`: breaks the code as the tests' comments say, one break at a time,
//! and fails when a test does not notice its own.

use std::path::Path;
use std::process::ExitCode;
use std::time::Instant;

use anyhow::{Context as _, Result};
use clap::Parser;
use red_checks::{Earlier, Part, Sources, Tree};

/// Breaks the code as each test's `Red-check:` diff says, and tells which tests do not notice.
#[derive(Debug, Parser)]
struct Options {
    /// Only the breaks whose package, file or function has one of these in its name.
    filters: Vec<String>,
    /// Only the breaks written or changed since the branch left this commit.
    #[arg(long, value_name = "COMMIT")]
    since: Option<String>,
    /// Only the breaks whose diff names this system. Without it those of every system are tried
    /// too, and never those of another one.
    #[arg(long)]
    of_this_system: bool,
    /// Name the breaks and run none.
    #[arg(long)]
    list: bool,
    /// Only one part of the breaks, for runners that share them: `2/3` is the second third.
    #[arg(long, default_value = "1/1")]
    part: Part,
}

fn main() -> Result<ExitCode> {
    let options = Options::parse();
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .context("the checkout this was built from")?;
    let earlier = options
        .since
        .as_deref()
        .map(|commit| Earlier::at(root, commit))
        .transpose()?;
    let (mut packages, mut elsewhere) = (Vec::new(), 0);
    for sources in Sources::of_checkout(root)? {
        let package = sources.package.display().to_string();
        let mut chosen = Vec::new();
        for named in sources.breaks()? {
            let label = format!(
                "{package}/{}::{}",
                named.site.file.display(),
                named.site.function
            );
            let is_named = |filter: &String| label.contains(filter.as_str());
            if !options.filters.is_empty() && !options.filters.iter().any(is_named) {
                continue;
            }
            if earlier
                .as_ref()
                .is_some_and(|earlier| earlier.has(&sources.package, &named))
            {
                continue;
            }
            match named.system() {
                Some(system) if system != std::env::consts::OS => {
                    elsewhere += 1;
                    continue;
                }
                None if options.of_this_system => continue,
                _ => {}
            }
            let test = sources
                .test_of(&named.site)
                .with_context(|| format!("{label}: no test of the package runs it"))?;
            chosen.push((label, named, test));
        }
        packages.push((sources, chosen));
    }
    if elsewhere > 0 {
        eprintln!("{elsewhere} are built on another system alone and not tried here");
    }
    let count = packages.iter().map(|(_, chosen)| chosen.len()).sum();
    let part = options.part.of(count);

    let mut tree = None;
    let mut before = 0;
    let (mut proofs, mut faults, mut unchecked) = (0, 0, 0);
    for (sources, chosen) in packages {
        let within = |place: usize| place.clamp(before, before + chosen.len()) - before;
        let share = within(part.start)..within(part.end);
        before += chosen.len();
        let chosen = &chosen[share];
        if options.list {
            for (label, named, _) in chosen {
                let file = named.file_from_checkout(&sources.package);
                println!("{label} breaks {}", file.display());
            }
            continue;
        }
        if chosen.is_empty() {
            continue;
        }
        let tree = match &mut tree {
            Some(tree) => tree,
            none => none.insert(Tree::of_checkout(root)?),
        };
        let breaks: Vec<_> = (chosen.iter())
            .map(|(_, named, test)| (named, test.as_str()))
            .collect();
        let alone = tree.judge_together(&sources.package, &breaks, |place, verdict| {
            println!("{}: {verdict}", chosen[place].0);
            *if verdict.is_proof() {
                &mut proofs
            } else {
                &mut unchecked
            } += 1;
        })?;
        if alone.is_empty() {
            continue;
        }
        println!("{} of {} alone", alone.len(), chosen.len());
        let chosen: Vec<_> = alone.iter().map(|&place| &chosen[place]).collect();
        let mut tests: Vec<&str> = chosen.iter().map(|(.., test)| test.as_str()).collect();
        tests.sort_unstable();
        tests.dedup();
        let passed = tree.passes(&sources.package, &tests)?;
        for (label, named, test) in chosen {
            let started = Instant::now();
            let verdict = tree.judge(&passed, named, test).context(label.clone())?;
            println!(
                "{:5.1} s  {label}: {verdict}",
                started.elapsed().as_secs_f32()
            );
            if verdict.is_proof() {
                proofs += 1;
            } else if !verdict.is_fault() {
                unchecked += 1;
            } else {
                faults += 1;
                println!("{named}");
            }
        }
    }
    if !options.list {
        println!("{proofs} noticed, {faults} not, {unchecked} not checked here");
    }
    Ok(if faults == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}
