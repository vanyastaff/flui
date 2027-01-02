//! Many breaks in one text, each behind a switch of its own that a run turns on.
//!
//! A break that stays inside the bodies of functions needs no build of its own: the body it leaves
//! stands beside the one that is there, and the function asks which to run. The breaks of a
//! package are then built once, and a run of a test names the break it is judged by.

use std::ops::Range;

use syn::visit::Visit;

/// The variable that names the break that is on; without it the code runs as it is.
pub(crate) const VARIABLE: &str = "RED_CHECK";

/// A source file with some of its breaks behind switches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwitchedFile {
    /// The file as it is built.
    pub text: String,
    /// Which breaks it holds, by their places in what was asked for.
    pub held: Vec<usize>,
    /// Where in `text` the body of a break stands, one for each function it changes.
    spots: Vec<(Range<usize>, usize)>,
    /// Where in `text` each function with a switch stands, and which breaks change it.
    functions: Vec<(Range<usize>, Vec<usize>)>,
}

impl SwitchedFile {
    /// `text` with those of the `broken` texts behind switches that differ from it in the bodies of
    /// functions alone: each is all of `text` as one break leaves it, with the number that turns
    /// it on.
    ///
    /// A `const fn` cannot ask for its switch, and two bodies return no one `impl Trait`: what
    /// changes one of those is left out, as is all of a text that is not Rust.
    #[must_use]
    pub fn of(text: &str, broken: &[(usize, String)]) -> Self {
        let mut switched_file = Self {
            text: text.to_owned(),
            held: Vec::new(),
            spots: Vec::new(),
            functions: Vec::new(),
        };
        let Some(own) = bodies(text) else {
            return switched_file;
        };
        let mut others: Vec<Vec<(usize, String)>> = vec![Vec::new(); own.len()];
        for (number, broken) in broken {
            let Some(changed) = changed_bodies(text, &own, broken) else {
                continue;
            };
            for (function, body) in changed {
                others[function].push((*number, body));
            }
            switched_file.held.push(*number);
        }
        switched_file.write(text, &own, &others);
        switched_file
    }

    fn write(&mut self, text: &str, own: &[Body], others: &[Vec<(usize, String)>]) {
        self.text.clear();
        let mut written = 0;
        for (body, others) in own.iter().zip(others) {
            if others.is_empty() {
                continue;
            }
            // All on the line of the opening brace: what a panic says of a line stays true.
            self.text.push_str(&text[written..=body.at.start]);
            let start = self.text.len();
            for (number, other) in others {
                let from = self.text.len();
                self.text.extend([
                    " if { static ON: ::std::sync::OnceLock<bool> = ::std::sync::OnceLock::new(); \
                     *ON.get_or_init(|| ::std::env::var_os(\"",
                    VARIABLE,
                    "\").is_some_and(|on| on == \"",
                    &number.to_string(),
                    "\")) } ",
                    other,
                    " else",
                ]);
                self.spots.push((from..self.text.len(), *number));
            }
            self.text.push_str(" {");
            self.text
                .push_str(&text[body.at.start + 1..body.at.end - 1]);
            self.text.push_str("} }");
            written = body.at.end;
            let numbers = others.iter().map(|(number, _)| *number).collect();
            self.functions.push((start..self.text.len(), numbers));
        }
        self.text.push_str(&text[written..]);
    }

    /// Which breaks an error at these bytes of the text is of: the one whose body stands there, or
    /// all that change the function; every one the file holds where it is in neither.
    #[must_use]
    pub fn at_fault(&self, bytes: &Range<usize>) -> Vec<usize> {
        let meets =
            |at: &Range<usize>| at.start < bytes.end.max(bytes.start + 1) && bytes.start < at.end;
        if let Some((_, number)) = self.spots.iter().find(|(at, _)| meets(at)) {
            return vec![*number];
        }
        self.functions
            .iter()
            .find(|(at, _)| meets(at))
            .map_or_else(|| self.held.clone(), |(_, numbers)| numbers.clone())
    }
}

/// The body of a function that stands in no other one.
#[derive(Debug, Clone)]
struct Body {
    /// Its bytes, the braces included.
    at: Range<usize>,
    /// Whether another body can stand beside it.
    can_switch: bool,
}

/// The bodies that `broken` changes of `text`, whose bodies are its `own`: which one, and what it
/// is then, on one line. `None` where it changes something else, or a body that has no switch.
fn changed_bodies(text: &str, own: &[Body], broken: &str) -> Option<Vec<(usize, String)>> {
    let theirs = bodies(broken)?;
    if theirs.len() != own.len() || !between(text, own).eq(between(broken, &theirs)) {
        return None;
    }
    let mut changed = Vec::new();
    for (place, (own, their)) in own.iter().zip(&theirs).enumerate() {
        let body = &broken[their.at.clone()];
        if text[own.at.clone()] == *body {
            continue;
        }
        if !own.can_switch {
            return None;
        }
        let tokens: proc_macro2::TokenStream = body.parse().ok()?;
        changed.push((place, tokens.to_string()));
    }
    (!changed.is_empty()).then_some(changed)
}

/// What stands before, between and after the `bodies` of `text`, line by line: a break writes a
/// text's line ends anew.
fn between<'a>(text: &'a str, bodies: &'a [Body]) -> impl Iterator<Item = &'a str> {
    let starts = std::iter::once(0).chain(bodies.iter().map(|body| body.at.end));
    let ends = (bodies.iter().map(|body| body.at.start)).chain(std::iter::once(text.len()));
    starts
        .zip(ends)
        .flat_map(|(start, end)| text[start..end].lines())
}

/// The bodies of the functions of `text` in their order, but for those inside another; `None` for
/// what is not Rust.
fn bodies(text: &str) -> Option<Vec<Body>> {
    let mut found_bodies = FoundBodies {
        text,
        bodies: Vec::new(),
    };
    found_bodies.visit_file(&syn::parse_file(text).ok()?);
    Some(found_bodies.bodies)
}

struct FoundBodies<'a> {
    text: &'a str,
    bodies: Vec<Body>,
}

impl FoundBodies<'_> {
    fn function(&mut self, signature: &syn::Signature, body: &syn::Block) {
        let braces = body.brace_token.span;
        let at = braces.open().byte_range().start..braces.close().byte_range().end;
        let returns_one_type = !matches!(
            &signature.output,
            syn::ReturnType::Type(_, returned) if holds_impl(returned)
        );
        let has_inner_attribute = self.text[at.start + 1..].trim_start().starts_with("#!");
        self.bodies.push(Body {
            can_switch: signature.constness.is_none() && returns_one_type && !has_inner_attribute,
            at,
        });
    }
}

fn holds_impl(returned: &syn::Type) -> bool {
    struct Holds(bool);
    impl Visit<'_> for Holds {
        fn visit_type_impl_trait(&mut self, _: &syn::TypeImplTrait) {
            self.0 = true;
        }
    }
    let mut holds = Holds(false);
    holds.visit_type(returned);
    holds.0
}

impl Visit<'_> for FoundBodies<'_> {
    fn visit_item_fn(&mut self, function: &syn::ItemFn) {
        self.function(&function.sig, &function.block);
    }

    fn visit_impl_item_fn(&mut self, function: &syn::ImplItemFn) {
        self.function(&function.sig, &function.block);
    }

    fn visit_trait_item_fn(&mut self, function: &syn::TraitItemFn) {
        if let Some(body) = &function.default {
            self.function(&function.sig, body);
        }
    }
}
