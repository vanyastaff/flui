//! The state a `Localizations` publishes, and resolving a message against it
//! (ADR-0550 §5, §6): the chain, the order of a catalog's packs, the table
//! of each catalog read in the scope, the plural rules and the formatters.

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;
use std::sync::Arc;

use icu_decimal::DecimalFormatter;
use icu_locale_core::DataLocale;
use icu_locale_fallback::{LocaleFallbackConfig, LocaleFallbacker};
use rustc_hash::FxHashMap;

use flui_platform::{Locale, RegionalFormats};
use flui_view::BuildContext;
use flui_view::environment::{MediaQuery, MediaQueryData};

use super::catalog::{BoundPack, CatalogDef, CatalogKey};
use super::message::{Arguments, Integer, Message, MessageText, Value};
use super::numbers::{
    FormatterKey, FormatterSlots, Keywords, Parts, PluralPair, formatter, formatter_key, place,
    write_integer,
};
use super::tables::PackTables;
use super::walk::{self, Body, Numbers};

/// How many catalogs a scope has room for before its map of tables grows.
const TABLES: usize = 8;

/// One catalog's table: for each message, the pack that holds it.
type Table = Box<[&'static PackTables]>;

/// The state a `Localizations` publishes to its subtree.
pub(crate) struct ScopeState {
    locale: Locale,
    parts: Option<Parts>,
    rtl: bool,
    keywords: Keywords,
    /// The CLDR chain of the locale, cut at another language.
    chain: Vec<DataLocale>,
    /// The packs bound here, then those of the `Localizations` above.
    packs: Rc<[BoundPack]>,
    tables: RefCell<FxHashMap<CatalogKey, Table>>,
    plural: RefCell<Vec<PluralPair>>,
    formatters: RefCell<FormatterSlots>,
    directions: RefCell<Vec<(&'static str, bool)>>,
}

impl fmt::Debug for ScopeState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScopeState")
            .field("locale", &self.locale)
            .field("packs", &self.packs.len())
            .finish_non_exhaustive()
    }
}

/// The direction of a pack's locale.
fn tag_is_rtl(tag: &str) -> bool {
    Locale::from_language_tag(tag).is_some_and(|locale| locale.is_rtl())
}

impl ScopeState {
    pub(crate) fn new(locale: Locale, packs: Rc<[BoundPack]>) -> Self {
        let parts = Parts::of_locale(&locale);
        let mut chain = Vec::new();
        if let Some(parts) = parts {
            let fallbacker = LocaleFallbacker::new().for_config(LocaleFallbackConfig::default());
            let mut steps = fallbacker.fallback_for(parts.data_locale());
            loop {
                let step = *steps.get();
                if step == DataLocale::default()
                    || !Locale::same_language(step.language.as_str(), locale.language())
                {
                    break;
                }
                chain.push(step);
                steps.step();
            }
        }
        Self {
            rtl: locale.is_rtl(),
            keywords: Keywords::of(&locale),
            locale,
            parts,
            chain,
            packs,
            tables: RefCell::new(FxHashMap::with_capacity_and_hasher(
                TABLES,
                rustc_hash::FxBuildHasher,
            )),
            plural: RefCell::new(Vec::with_capacity(4)),
            formatters: RefCell::new(FormatterSlots::new()),
            directions: RefCell::new(Vec::with_capacity(8)),
        }
    }

    pub(crate) fn locale(&self) -> &Locale {
        &self.locale
    }

    pub(crate) fn is_rtl(&self) -> bool {
        self.rtl
    }

    pub(crate) fn packs(&self) -> &Rc<[BoundPack]> {
        &self.packs
    }

    fn direction(&self, tag: &'static str) -> bool {
        if let Some((_, rtl)) = self
            .directions
            .borrow()
            .iter()
            .find(|(known, _)| std::ptr::eq(*known, tag) || *known == tag)
        {
            return *rtl;
        }
        let rtl = tag_is_rtl(tag);
        self.directions.borrow_mut().push((tag, rtl));
        rtl
    }

    /// The places of `def`'s order (ADR-0550 §5): the chain, each place
    /// followed by the places of the packs the catalog's pack there
    /// inherits from, then the source's place; each place once.
    fn order(&self, def: &CatalogDef) -> Vec<DataLocale> {
        let mut order: Vec<DataLocale> = Vec::with_capacity(self.chain.len() + 2);
        let push = |order: &mut Vec<DataLocale>, step: DataLocale| {
            if !order.contains(&step) {
                order.push(step);
            }
        };
        for step in &self.chain {
            push(&mut order, *step);
            let mut at = def
                .linked()
                .iter()
                .find(|pack| place(Parts::of_tag(pack.tag)) == *step);
            while let Some(pack) = at {
                let Some(parent) = pack.inherits else {
                    break;
                };
                push(&mut order, place(Parts::of_tag(parent)));
                at = def.linked().iter().find(|pack| pack.tag == parent);
            }
        }
        push(&mut order, place(Parts::of_tag(def.source().tag)));
        order
    }

    /// The asserts a debug build makes before the first read of `def` in
    /// this scope: no place of the order that a pack the catalog has would
    /// fill was left out of the build, and no two files share a place.
    fn assert_catalog(&self, def: &CatalogDef, order: &[DataLocale]) {
        if !cfg!(debug_assertions) {
            return;
        }
        let locales = def.locale_defs();
        for (at, locale) in locales.iter().enumerate() {
            let here = place(Parts::of_tag(locale.tag));
            if let Some(other) = locales[..at]
                .iter()
                .find(|other| place(Parts::of_tag(other.tag)) == here)
            {
                panic!(
                    "the catalog `{}` has the files `{}.toml` and `{}.toml`, which are one place of the CLDR chain; keep one",
                    def.name(),
                    other.tag,
                    locale.tag
                );
            }
            let linked = def.linked().iter().any(|pack| pack.tag == locale.tag);
            assert!(
                linked || !order.contains(&here),
                "the build left out the `{}` pack of the catalog `{}`, which the locale `{}` reads: add its language to `[app] languages` of `flui.toml`",
                locale.tag,
                def.name(),
                self.locale
            );
        }
    }

    fn build_table(&self, def: &'static CatalogDef) -> Table {
        let order = self.order(def);
        self.assert_catalog(def, &order);
        let key = def.key();
        let linked: Vec<(DataLocale, &'static PackTables)> = def
            .linked()
            .iter()
            .map(|pack| (place(Parts::of_tag(pack.tag)), *pack))
            .collect();
        let bound: Vec<(DataLocale, &'static PackTables)> = self
            .packs
            .iter()
            .filter(|pack| pack.catalog() == key)
            .map(|pack| (place(Parts::of_tag(pack.tables().tag)), pack.tables()))
            .collect();
        let source = def.source();
        (0..def.messages())
            .map(|index| {
                order
                    .iter()
                    .find_map(|step| {
                        bound
                            .iter()
                            .chain(&linked)
                            .find(|(at, pack)| at == step && walk::holds(pack, index))
                            .map(|(_, pack)| *pack)
                    })
                    .unwrap_or(source)
            })
            .collect()
    }

    /// The pack message `index` of `def` resolves from in this scope.
    fn pack_for(&self, def: &'static CatalogDef, index: usize) -> &'static PackTables {
        let key = def.key();
        if let Some(table) = self.tables.borrow().get(&key) {
            return table.get(index).copied().unwrap_or_else(|| def.source());
        }
        let table = self.build_table(def);
        let pack = table.get(index).copied().unwrap_or_else(|| def.source());
        self.tables.borrow_mut().insert(key, table);
        pack
    }

    fn plural_category(&self, locale: &'static str, ordinal: bool, magnitude: u64) -> u32 {
        let mut plural = self.plural.borrow_mut();
        let at = if let Some(at) = plural.iter().position(|pair| pair.locale == locale) {
            at
        } else {
            plural.push(PluralPair::new(locale));
            plural.len() - 1
        };
        plural[at].category(ordinal, magnitude)
    }

    fn with_formatter(&self, key: FormatterKey, write: impl FnOnce(&DecimalFormatter)) {
        let mut formatters = self.formatters.borrow_mut();
        write(formatters.get(key));
    }
}

/// What a reader read of the `MediaQuery` above it.
#[derive(Clone, Default)]
struct Reader {
    formats: RegionalFormats,
    preferred: Option<Arc<[Locale]>>,
}

impl Reader {
    fn of(ctx: &dyn BuildContext) -> Self {
        MediaQuery::depend_on_fields(
            ctx,
            MediaQueryData::FIELD_REGIONAL_FORMATS | MediaQueryData::FIELD_PREFERRED_LOCALES,
            |data| Self {
                formats: data.regional_formats,
                preferred: data.preferred_locales.clone(),
            },
        )
        .unwrap_or_default()
    }

    fn preferred(&self) -> &[Locale] {
        self.preferred.as_deref().unwrap_or_default()
    }
}

/// The numbers of one message: the formatting locale's parts, the pack's
/// plural locale, and the scope's caches or none.
struct MessageNumbers<'a> {
    state: Option<&'a ScopeState>,
    reader: &'a Reader,
    parts: Parts,
    keywords: Keywords,
    plural_locale: &'static str,
    /// The rules and the formatter a call without a scope builds and drops.
    own_plural: Option<PluralPair>,
    own_formatter: Option<(FormatterKey, DecimalFormatter)>,
}

impl Numbers for MessageNumbers<'_> {
    fn category(&mut self, ordinal: bool, magnitude: u64) -> u32 {
        if let Some(state) = self.state {
            return state.plural_category(self.plural_locale, ordinal, magnitude);
        }
        let locale = self.plural_locale;
        self.own_plural
            .get_or_insert_with(|| PluralPair::new(locale))
            .category(ordinal, magnitude)
    }

    fn write_integer(&mut self, value: Integer, grouping: u8, out: &mut String) {
        let key = formatter_key(
            self.parts,
            self.keywords,
            &self.reader.formats,
            self.reader.preferred(),
            grouping,
        );
        if let Some(state) = self.state {
            state.with_formatter(key, |formatter| write_integer(formatter, value, out));
            return;
        }
        if self
            .own_formatter
            .as_ref()
            .is_none_or(|(own, _)| *own != key)
        {
            self.own_formatter = Some((key, formatter(key)));
        }
        if let Some((_, formatter)) = &self.own_formatter {
            write_integer(formatter, value, out);
        }
    }
}

const LRI: char = '\u{2066}';
const RLI: char = '\u{2067}';
const PDI: char = '\u{2069}';

/// Resolve message `index` of `def` over `values`: the one function every
/// way of resolving goes through, not generic.
fn format(
    state: Option<&ScopeState>,
    reader: &Reader,
    def: &'static CatalogDef,
    index: usize,
    values: &[Value<'_>],
    out: Option<&mut String>,
) -> Option<MessageText> {
    let pack = match state {
        Some(state) => state.pack_for(def, index),
        None => def.source(),
    };
    let message_rtl = match state {
        Some(state) => state.direction(pack.tag),
        None => tag_is_rtl(pack.tag),
    };
    // A message whose direction is not its scope's is written whole in an
    // isolate of its own direction (ADR-0550 §6).
    let isolate = state.is_some_and(|state| state.is_rtl() != message_rtl);
    let body = walk::body(pack, index);
    if let (Body::Text(text), false) = (&body, isolate) {
        return match out {
            Some(out) => {
                out.push_str(text);
                None
            }
            None => Some(MessageText::from_static(text)),
        };
    }
    let (parts, keywords) = match state {
        Some(state) if Locale::same_language(pack.tag, state.locale().language()) => (
            state.parts.unwrap_or_else(|| Parts::of_tag(pack.tag)),
            state.keywords,
        ),
        Some(state) => (Parts::of_tag(pack.tag), state.keywords),
        None => (Parts::of_tag(pack.tag), Keywords::default()),
    };
    let mut numbers = MessageNumbers {
        state,
        reader,
        parts,
        keywords,
        plural_locale: pack.plural_locale,
        own_plural: None,
        own_formatter: None,
    };
    let mut write = |target: &mut String| {
        if isolate {
            target.push(if message_rtl { RLI } else { LRI });
        }
        walk::write(pack, index, values, message_rtl, &mut numbers, target);
        if isolate {
            target.push(PDI);
        }
    };
    if let Some(out) = out {
        write(out);
        None
    } else {
        let mut owned = String::new();
        write(&mut owned);
        Some(MessageText::from_owned(owned))
    }
}

/// The scope above `ctx`, registering the dependency.
fn scope_of(ctx: &dyn BuildContext) -> Option<Rc<ScopeState>> {
    super::super::localizations::scope_state_of(ctx)
}

pub(crate) fn resolve<A: Arguments>(ctx: &dyn BuildContext, message: Message<A>) -> MessageText {
    let state = scope_of(ctx);
    let reader = if A::HAS_INTEGER {
        Reader::of(ctx)
    } else {
        Reader::default()
    };
    let (values, count) = message.arguments().values();
    format(
        state.as_deref(),
        &reader,
        message.catalog(),
        message.index(),
        &values[..count],
        None,
    )
    .unwrap_or_else(|| MessageText::from_static(""))
}

/// What a reader read in its build: the scope, the user's formats and
/// languages. Kept by a value that outlives the build (an announcement made
/// from a callback), which resolves later with [`text`](Self::text).
#[derive(Clone)]
pub struct Messages {
    state: Option<Rc<ScopeState>>,
    reader: Reader,
}

impl fmt::Debug for Messages {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Messages")
            .field("locale", &self.state.as_ref().map(|state| state.locale()))
            .finish_non_exhaustive()
    }
}

impl Messages {
    /// What `ctx` reads: the `Localizations` above it and the two fields of
    /// the `MediaQuery` above it a number depends on, all registered, since
    /// [`text`](Self::text) and [`write`](Self::write) take no context.
    #[must_use]
    pub fn of(ctx: &dyn BuildContext) -> Self {
        Self {
            state: scope_of(ctx),
            reader: Reader::of(ctx),
        }
    }

    /// What a value that never met a build reads: no scope, so every
    /// message resolves from its catalog's source.
    pub(crate) fn detached() -> Self {
        Self {
            state: None,
            reader: Reader::default(),
        }
    }

    /// `message` in the language this reader read.
    #[must_use]
    pub fn text<A: Arguments>(&self, message: Message<A>) -> MessageText {
        let (values, count) = message.arguments().values();
        format(
            self.state.as_deref(),
            &self.reader,
            message.catalog(),
            message.index(),
            &values[..count],
            None,
        )
        .unwrap_or_else(|| MessageText::from_static(""))
    }

    /// Append `message` to `out`.
    pub fn write<A: Arguments>(&self, message: Message<A>, out: &mut String) {
        let (values, count) = message.arguments().values();
        let _ = format(
            self.state.as_deref(),
            &self.reader,
            message.catalog(),
            message.index(),
            &values[..count],
            Some(out),
        );
    }
}
