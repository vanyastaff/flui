//! fontconfig's answer on Linux and the BSDs (ADR-0271 §3): for each script, the
//! host's faces that draw its whole sample, as fontconfig ranks them for the
//! locale and those characters, so the user's and the distribution's preferences
//! apply.
//!
//! fontconfig is asked to rank those faces alone, not all of the host's, which
//! takes a third of the time. They come out in the order they have among all of
//! them, except where a face left out would have been the one that stands for the
//! locale's language or, for an emoji, for colour.
//!
//! The library is opened with `dlopen` for the query and closed after it:
//! a host without `libfontconfig.so.1`, or one missing a symbol, gives no
//! answer and one debug log, never a panic and never a link-time dependency.

// This module calls the operating system directly, which has no safe wrapper:
// the workspace lint `unsafe_code = "warn"` is opted out here, at the module
// boundary, rather than for the whole crate (see `lib.rs`).
#![expect(
    unsafe_code,
    reason = "calls fontconfig through `dlopen`ed symbols, which have no safe wrapper"
)]

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::PathBuf;
use std::ptr::NonNull;

use flui_painting::{FaceRef, SystemFallback};

/// How many families each script's list keeps: the first few fontconfig ranks,
/// enough to cover one that lacks a glyph the sample did not ask about.
const FAMILIES_PER_SCRIPT: usize = 4;

/// The host's answer for `locale`, or none where fontconfig cannot be opened.
pub(crate) fn system_fallback(locale: &str) -> SystemFallback {
    let Some(fc) = Fontconfig::open() else {
        return SystemFallback::none(locale);
    };
    let language = fontconfig_language(locale);
    let faces = fc.faces();
    let mut answer = SystemFallback::none(locale);
    for (script, sample) in SystemFallback::queries() {
        let families = fc.families_that_draw(sample, &faces, &language, false);
        if !families.is_empty() {
            answer = answer.with_script(script, families);
        }
    }
    answer.with_emoji(fc.families_that_draw(SystemFallback::EMOJI_SAMPLE, &faces, &language, true))
}

/// The first face of each of the first [`FAMILIES_PER_SCRIPT`] families in
/// `ranked`. A family falls back whole, so a second weight of one would only
/// take the place of another family.
fn first_of_families<'a>(ranked: impl Iterator<Item = (&'a CStr, FaceRef)>) -> Vec<FaceRef> {
    let mut families: Vec<&CStr> = Vec::with_capacity(FAMILIES_PER_SCRIPT);
    let mut faces = Vec::new();
    for (family, face) in ranked {
        if families.contains(&family) {
            continue;
        }
        families.push(family);
        faces.push(face);
        if faces.len() == FAMILIES_PER_SCRIPT {
            break;
        }
    }
    faces
}

/// Whether the host's font scan reads `path`: it goes by these names (fontdb's
/// `load_fonts_dir`). fontconfig also names Type 1, bitmap and web fonts, which
/// would only take the place of a face the collection has.
fn is_scanned(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(_, extension)| {
        ["ttf", "ttc", "TTF", "TTC", "otf", "otc", "OTF", "OTC"].contains(&extension)
    })
}

/// fontconfig's opaque types.
type FcConfig = c_void;
type FcPattern = c_void;
type FcCharSet = c_void;
type FcLangSet = c_void;
type FcBool = c_int;
type FcResult = c_int;

/// `FcResultMatch`.
const FC_RESULT_MATCH: FcResult = 0;
/// `FcMatchPattern`.
const FC_MATCH_PATTERN: c_int = 0;
/// `FcSetSystem`.
const FC_SET_SYSTEM: c_int = 0;

/// `FcFontSet`, as fontconfig lays it out.
#[repr(C)]
struct FcFontSet {
    nfont: c_int,
    sfont: c_int,
    fonts: *mut *mut FcPattern,
}

/// The C signatures of the functions the query calls, as fontconfig.h
/// declares them (2.11 and later).
type ConfigInit = unsafe extern "C" fn() -> *mut FcConfig;
type ConfigDestroy = unsafe extern "C" fn(*mut FcConfig);
type ConfigGetFonts = unsafe extern "C" fn(*const FcConfig, c_int) -> *mut FcFontSet;
type ConfigSubstitute = unsafe extern "C" fn(*mut FcConfig, *mut FcPattern, c_int) -> FcBool;
type DefaultSubstitute = unsafe extern "C" fn(*mut FcPattern);
type PatternCreate = unsafe extern "C" fn() -> *mut FcPattern;
type PatternDestroy = unsafe extern "C" fn(*mut FcPattern);
type PatternAddBool = unsafe extern "C" fn(*mut FcPattern, *const c_char, FcBool) -> FcBool;
type PatternAddCharSet =
    unsafe extern "C" fn(*mut FcPattern, *const c_char, *const FcCharSet) -> FcBool;
type PatternAddLangSet =
    unsafe extern "C" fn(*mut FcPattern, *const c_char, *const FcLangSet) -> FcBool;
type PatternGetString =
    unsafe extern "C" fn(*const FcPattern, *const c_char, c_int, *mut *mut u8) -> FcResult;
type PatternGetInteger =
    unsafe extern "C" fn(*const FcPattern, *const c_char, c_int, *mut c_int) -> FcResult;
type PatternGetCharSet =
    unsafe extern "C" fn(*const FcPattern, *const c_char, c_int, *mut *mut FcCharSet) -> FcResult;
type CharSetCreate = unsafe extern "C" fn() -> *mut FcCharSet;
type CharSetDestroy = unsafe extern "C" fn(*mut FcCharSet);
type CharSetAddChar = unsafe extern "C" fn(*mut FcCharSet, u32) -> FcBool;
type CharSetHasChar = unsafe extern "C" fn(*const FcCharSet, u32) -> FcBool;
type LangSetCreate = unsafe extern "C" fn() -> *mut FcLangSet;
type LangSetDestroy = unsafe extern "C" fn(*mut FcLangSet);
type LangSetAdd = unsafe extern "C" fn(*mut FcLangSet, *const u8) -> FcBool;
type FontSetSort = unsafe extern "C" fn(
    *mut FcConfig,
    *mut *mut FcFontSet,
    c_int,
    *mut FcPattern,
    FcBool,
    *mut *mut FcCharSet,
    *mut FcResult,
) -> *mut FcFontSet;
type FontSetDestroy = unsafe extern "C" fn(*mut FcFontSet);

/// The fontconfig functions the query calls, from one `dlopen` handle, and
/// the configuration they query. Dropping it destroys the configuration and
/// closes the handle.
struct Fontconfig {
    handle: NonNull<c_void>,
    config: NonNull<FcConfig>,
    config_destroy: ConfigDestroy,
    config_get_fonts: ConfigGetFonts,
    config_substitute: ConfigSubstitute,
    default_substitute: DefaultSubstitute,
    pattern_create: PatternCreate,
    pattern_destroy: PatternDestroy,
    pattern_add_bool: PatternAddBool,
    pattern_add_char_set: PatternAddCharSet,
    pattern_add_lang_set: PatternAddLangSet,
    pattern_get_string: PatternGetString,
    pattern_get_integer: PatternGetInteger,
    pattern_get_char_set: PatternGetCharSet,
    char_set_create: CharSetCreate,
    char_set_destroy: CharSetDestroy,
    char_set_add_char: CharSetAddChar,
    char_set_has_char: CharSetHasChar,
    lang_set_create: LangSetCreate,
    lang_set_destroy: LangSetDestroy,
    lang_set_add: LangSetAdd,
    font_set_sort: FontSetSort,
    font_set_destroy: FontSetDestroy,
}

impl Fontconfig {
    /// Opens `libfontconfig.so.1` and loads its configuration, or `None`
    /// (logged once at debug) when the library, a symbol or the
    /// configuration is missing.
    fn open() -> Option<Self> {
        // SAFETY: the name is NUL-terminated; the handle is closed only in
        // `Drop`, or below when the load fails.
        let handle = NonNull::new(unsafe {
            libc::dlopen(
                c"libfontconfig.so.1".as_ptr(),
                libc::RTLD_NOW | libc::RTLD_LOCAL,
            )
        });
        let Some(handle) = handle else {
            tracing::debug!("no libfontconfig.so.1; the fallback order is FLUI's tables alone");
            return None;
        };
        let opened = Self::load(handle);
        if opened.is_none() {
            // SAFETY: `handle` came from `dlopen` above, and a failed load
            // keeps no pointer taken from it and builds no `Fontconfig`
            // whose `Drop` would close it again.
            unsafe { libc::dlclose(handle.as_ptr()) };
            tracing::debug!("libfontconfig.so.1 lacks a symbol or a configuration");
        }
        opened
    }

    /// The functions from `handle`, and the loaded configuration; `None`
    /// before any value that owns `handle` exists.
    fn load(handle: NonNull<c_void>) -> Option<Self> {
        /// The function `name` in `handle`, as the signature `ty`.
        macro_rules! symbol {
            ($name:literal as $ty:ty) => {{
                // SAFETY: `handle` is a live `dlopen` handle and the name is
                // NUL-terminated.
                let address = unsafe { libc::dlsym(handle.as_ptr(), $name.as_ptr()) };
                if address.is_null() {
                    return None;
                }
                // SAFETY: fontconfig exports `$name` with the C signature
                // `$ty` (fontconfig.h, 2.11 and later); a data pointer and a
                // function pointer have one size on every target this module
                // builds for.
                unsafe { std::mem::transmute::<*mut c_void, $ty>(address) }
            }};
        }

        let init = symbol!(c"FcInitLoadConfigAndFonts" as ConfigInit);
        let config_destroy = symbol!(c"FcConfigDestroy" as ConfigDestroy);
        let mut fc = Self {
            handle,
            config: NonNull::dangling(),
            config_destroy,
            config_get_fonts: symbol!(c"FcConfigGetFonts" as ConfigGetFonts),
            config_substitute: symbol!(c"FcConfigSubstitute" as ConfigSubstitute),
            default_substitute: symbol!(c"FcDefaultSubstitute" as DefaultSubstitute),
            pattern_create: symbol!(c"FcPatternCreate" as PatternCreate),
            pattern_destroy: symbol!(c"FcPatternDestroy" as PatternDestroy),
            pattern_add_bool: symbol!(c"FcPatternAddBool" as PatternAddBool),
            pattern_add_char_set: symbol!(c"FcPatternAddCharSet" as PatternAddCharSet),
            pattern_add_lang_set: symbol!(c"FcPatternAddLangSet" as PatternAddLangSet),
            pattern_get_string: symbol!(c"FcPatternGetString" as PatternGetString),
            pattern_get_integer: symbol!(c"FcPatternGetInteger" as PatternGetInteger),
            pattern_get_char_set: symbol!(c"FcPatternGetCharSet" as PatternGetCharSet),
            char_set_create: symbol!(c"FcCharSetCreate" as CharSetCreate),
            char_set_destroy: symbol!(c"FcCharSetDestroy" as CharSetDestroy),
            char_set_add_char: symbol!(c"FcCharSetAddChar" as CharSetAddChar),
            char_set_has_char: symbol!(c"FcCharSetHasChar" as CharSetHasChar),
            lang_set_create: symbol!(c"FcLangSetCreate" as LangSetCreate),
            lang_set_destroy: symbol!(c"FcLangSetDestroy" as LangSetDestroy),
            lang_set_add: symbol!(c"FcLangSetAdd" as LangSetAdd),
            font_set_sort: symbol!(c"FcFontSetSort" as FontSetSort),
            font_set_destroy: symbol!(c"FcFontSetDestroy" as FontSetDestroy),
        };
        // SAFETY: `FcInitLoadConfigAndFonts` takes no argument and returns
        // a configuration the caller owns, or null.
        let Some(config) = NonNull::new(unsafe { init() }) else {
            // Not dropped: its `Drop` would destroy the dangling
            // configuration and close the handle `open` closes.
            #[expect(
                clippy::mem_forget,
                reason = "its Drop would destroy the dangling configuration and close the handle open closes"
            )]
            std::mem::forget(fc);
            return None;
        };
        fc.config = config;
        Some(fc)
    }

    /// The host's faces whose files the font scan reads, with what every script
    /// asks of them read once.
    fn faces(&self) -> Vec<Face<'_>> {
        // SAFETY: the configuration is live, and keeps the set until it is
        // destroyed: nothing here builds its fonts again.
        let set = unsafe { (self.config_get_fonts)(self.config.as_ptr(), FC_SET_SYSTEM) };
        let Some(set) = NonNull::new(set) else {
            return Vec::new();
        };
        // SAFETY: as above, for as long as `self` is borrowed.
        unsafe { self.fonts_of(set) }
            .filter(|font| font.path().is_some_and(is_scanned))
            .filter_map(|font| {
                Some(Face {
                    characters: font.characters()?,
                    font,
                })
            })
            .collect()
    }

    /// The families of `faces` that draw all of `sample`, the first few of them
    /// in the order fontconfig ranks them for it in `language`. With `colour`,
    /// it is asked for colour faces, as for an emoji.
    fn families_that_draw(
        &self,
        sample: &str,
        faces: &[Face<'_>],
        language: &CStr,
        colour: bool,
    ) -> Vec<FaceRef> {
        let mut drawing: Vec<*mut FcPattern> = faces
            .iter()
            .filter(|face| face.draws(sample))
            .map(|face| face.font.pattern.as_ptr())
            .collect();
        let Ok(count @ 1..) = c_int::try_from(drawing.len()) else {
            return Vec::new();
        };
        let mut set = FcFontSet {
            nfont: count,
            sfont: count,
            fonts: drawing.as_mut_ptr(),
        };
        let Some(query) = self.query(sample, language, colour) else {
            return Vec::new();
        };
        let mut sets = [&raw mut set];
        let mut result: FcResult = 0;
        // SAFETY: the configuration and the query are live. The set holds
        // `count` patterns of faces that `faces` borrows, and fontconfig only
        // reads it. Not trimmed: that leaves out a face whose characters the
        // faces before it have together.
        let ranked = unsafe {
            (self.font_set_sort)(
                self.config.as_ptr(),
                sets.as_mut_ptr(),
                1,
                query.pattern.as_ptr(),
                0,
                std::ptr::null_mut(),
                &raw mut result,
            )
        };
        let Some(ranking) = NonNull::new(ranked).map(|set| Ranking { fc: self, set }) else {
            return Vec::new();
        };
        first_of_families(
            ranking
                .fonts()
                .filter_map(|font| Some((font.string(c"family")?, font.file()?))),
        )
    }

    /// The pattern that asks for `sample` in `language`, with the user's and the
    /// distribution's rules applied to it.
    fn query(&self, sample: &str, language: &CStr, colour: bool) -> Option<Query<'_>> {
        // SAFETY: every pointer passed below is one fontconfig returned and
        // this function has not yet destroyed (the two sets once, here, after
        // the pattern copied them; the pattern once, by the `Query`), or a
        // NUL-terminated string that outlives the call.
        unsafe {
            let pattern = NonNull::new((self.pattern_create)())?;
            let query = Query { fc: self, pattern };
            let pattern = pattern.as_ptr();
            let characters = (self.char_set_create)();
            if !characters.is_null() {
                for c in sample.chars() {
                    (self.char_set_add_char)(characters, u32::from(c));
                }
                (self.pattern_add_char_set)(pattern, c"charset".as_ptr(), characters);
                (self.char_set_destroy)(characters);
            }
            let languages = (self.lang_set_create)();
            if !languages.is_null() {
                (self.lang_set_add)(languages, language.as_ptr().cast());
                (self.pattern_add_lang_set)(pattern, c"lang".as_ptr(), languages);
                (self.lang_set_destroy)(languages);
            }
            if colour {
                (self.pattern_add_bool)(pattern, c"color".as_ptr(), 1);
            }
            (self.config_substitute)(self.config.as_ptr(), pattern, FC_MATCH_PATTERN);
            (self.default_substitute)(pattern);
            Some(query)
        }
    }

    /// The fonts of `set`, in its order.
    ///
    /// # Safety
    ///
    /// `set` and its patterns live, unchanged, for `'a`.
    unsafe fn fonts_of<'a>(&'a self, set: NonNull<FcFontSet>) -> impl Iterator<Item = Font<'a>> {
        // SAFETY: the caller's contract; `fonts` holds `nfont` patterns, or is
        // null.
        let patterns: &'a [*mut FcPattern] = unsafe {
            let set = set.as_ref();
            if set.fonts.is_null() {
                &[]
            } else {
                std::slice::from_raw_parts(set.fonts, usize::try_from(set.nfont).unwrap_or(0))
            }
        };
        patterns
            .iter()
            .filter_map(|&pattern| NonNull::new(pattern).map(|pattern| Font { fc: self, pattern }))
    }
}

/// A pattern that asks fontconfig for fonts, destroyed as it is dropped.
struct Query<'fc> {
    fc: &'fc Fontconfig,
    pattern: NonNull<FcPattern>,
}

impl Drop for Query<'_> {
    fn drop(&mut self) {
        // SAFETY: the pattern came from `FcPatternCreate`, and nothing keeps it.
        unsafe { (self.fc.pattern_destroy)(self.pattern.as_ptr()) };
    }
}

/// The set of fonts fontconfig answers a query with, best first, destroyed as it
/// is dropped.
struct Ranking<'fc> {
    fc: &'fc Fontconfig,
    set: NonNull<FcFontSet>,
}

impl Ranking<'_> {
    fn fonts(&self) -> impl Iterator<Item = Font<'_>> {
        // SAFETY: the set and its patterns live until `self` is dropped, which
        // no font borrowed from it outlives.
        unsafe { self.fc.fonts_of(self.set) }
    }
}

impl Drop for Ranking<'_> {
    fn drop(&mut self) {
        // SAFETY: the set came from `FcFontSetSort`, which gives it to the
        // caller, and no `Font` borrowed from `self` is left.
        unsafe { (self.fc.font_set_destroy)(self.set.as_ptr()) };
    }
}

/// One font of a set that lives for `'a`.
struct Font<'a> {
    fc: &'a Fontconfig,
    pattern: NonNull<FcPattern>,
}

impl<'a> Font<'a> {
    /// The first value of the property `name`, a string.
    fn string(&self, name: &CStr) -> Option<&'a CStr> {
        let mut value: *mut u8 = std::ptr::null_mut();
        // SAFETY: the pattern lives for `'a`, the name is NUL-terminated, and
        // the out-pointer is valid for one write. The string fontconfig returns
        // is NUL-terminated and lives as long as the pattern.
        unsafe {
            let found = (self.fc.pattern_get_string)(
                self.pattern.as_ptr(),
                name.as_ptr(),
                0,
                &raw mut value,
            );
            (found == FC_RESULT_MATCH && !value.is_null()).then(|| CStr::from_ptr(value.cast()))
        }
    }

    fn path(&self) -> Option<&'a str> {
        self.string(c"file")?.to_str().ok()
    }

    /// The file and the face's index there.
    fn file(&self) -> Option<FaceRef> {
        let path = PathBuf::from(self.path()?);
        let mut index: c_int = 0;
        // SAFETY: the pattern lives for `'a`, the name is NUL-terminated, and
        // the out-pointer is valid for one write.
        let found = unsafe {
            (self.fc.pattern_get_integer)(
                self.pattern.as_ptr(),
                c"index".as_ptr(),
                0,
                &raw mut index,
            )
        };
        Some(FaceRef::File {
            path,
            index: face_index(if found == FC_RESULT_MATCH { index } else { 0 }),
        })
    }

    /// The characters it has glyphs for, which the pattern owns.
    fn characters(&self) -> Option<NonNull<FcCharSet>> {
        let mut characters: *mut FcCharSet = std::ptr::null_mut();
        // SAFETY: the pattern lives for `'a`, the name is NUL-terminated, and
        // the out-pointer is valid for one write.
        let found = unsafe {
            (self.fc.pattern_get_char_set)(
                self.pattern.as_ptr(),
                c"charset".as_ptr(),
                0,
                &raw mut characters,
            )
        };
        NonNull::new(characters).filter(|_| found == FC_RESULT_MATCH)
    }
}

/// A face of the host's.
struct Face<'fc> {
    font: Font<'fc>,
    characters: NonNull<FcCharSet>,
}

impl Face<'_> {
    /// Whether it has a glyph for every character of `sample`.
    fn draws(&self, sample: &str) -> bool {
        sample.chars().all(|c| {
            // SAFETY: the character set belongs to `font`'s pattern, which
            // lives as long as `self`.
            unsafe { (self.font.fc.char_set_has_char)(self.characters.as_ptr(), u32::from(c)) != 0 }
        })
    }
}

/// The index of a face in its file, from fontconfig's `index`, whose upper 16
/// bits number a variable font's named instance (Thin, Light, …) from one. The
/// font collection knows the face, and every instance is that face.
fn face_index(packed: c_int) -> u32 {
    packed.cast_unsigned() & 0xFFFF
}

impl Drop for Fontconfig {
    fn drop(&mut self) {
        // SAFETY: the configuration came from `FcInitLoadConfigAndFonts` and
        // is destroyed once; the handle came from `dlopen` and is closed once,
        // after the last call through a pointer taken from it.
        unsafe {
            (self.config_destroy)(self.config.as_ptr());
            libc::dlclose(self.handle.as_ptr());
        }
    }
}

/// `locale` as fontconfig spells a language: lower case, `-` between the
/// language and its region (`ja-jp`), and `und` for an empty tag.
///
/// Fontconfig tells Simplified from Traditional Chinese only by region, so a
/// Chinese tag's script subtag picks a region of that script when its own
/// region is of the other one: `zh-Hans-TW` is `zh-cn`, `zh-Hant-CN` is
/// `zh-tw` (the script wins, as in `fallback_tables::Han::of`), and a bare
/// script takes its main region (`zh-Hans` is `zh-cn`). Cantonese is spelled as the Chinese of its
/// place, Hong Kong where it names none.
fn fontconfig_language(locale: &str) -> CString {
    let tag = locale
        .split(['.', '@'])
        .next()
        .unwrap_or("")
        .replace('_', "-")
        .to_ascii_lowercase();
    let mut subtags = tag.split('-').filter(|subtag| !subtag.is_empty());
    let language = subtags.next().unwrap_or("und");
    let rest: Vec<&str> = subtags.collect();
    let mut region = rest
        .iter()
        .copied()
        .find(|subtag| subtag.len() == 2 && subtag.chars().all(|c| c.is_ascii_alphabetic()));
    // It knows Cantonese by its places alone.
    let cantonese = language == "yue";
    let language = if cantonese { "zh" } else { language };
    if language == "zh" {
        const TRADITIONAL: [&str; 3] = ["tw", "hk", "mo"];
        let traditional_region = region.is_some_and(|region| TRADITIONAL.contains(&region));
        if rest.contains(&"hans") && (traditional_region || region.is_none()) {
            region = Some("cn");
        } else if rest.contains(&"hant") && !traditional_region {
            region = Some(if cantonese { "hk" } else { "tw" });
        } else if cantonese && region.is_none() {
            region = Some("hk");
        }
    }
    let spelled = match region {
        Some(region) => format!("{language}-{region}"),
        None => language.to_owned(),
    };
    CString::new(spelled).unwrap_or_else(|_| c"und".to_owned())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use flui_painting::{FaceRef, ScriptCode};

    use super::{Fontconfig, face_index, first_of_families, fontconfig_language, system_fallback};

    /// A locale reaches fontconfig as a language and region, whatever
    /// spelling the host reported it in.
    #[test]
    fn locales_are_spelled_as_fontconfig_languages() {
        for (locale, expected) in [
            ("en-US", "en-us"),
            ("ja_JP.UTF-8", "ja-jp"),
            ("zh-Hant-TW", "zh-tw"),
            ("zh-Hans-TW", "zh-cn"),
            ("zh-Hant-CN", "zh-tw"),
            ("zh-Hant", "zh-tw"),
            ("zh-Hans", "zh-cn"),
            ("zh-Hans-SG", "zh-sg"),
            ("zh-HK", "zh-hk"),
            ("zh", "zh"),
            ("yue", "zh-hk"),
            ("yue-Hant", "zh-hk"),
            ("yue-Hans", "zh-cn"),
            ("yue-CN", "zh-cn"),
            ("yue-Hant-CN", "zh-hk"),
            ("yue-TW", "zh-tw"),
            ("yue_MO.UTF-8", "zh-mo"),
            ("sr-Latn", "sr"),
            ("", "und"),
        ] {
            assert_eq!(
                fontconfig_language(locale).to_str().expect("ASCII"),
                expected,
                "{locale:?}"
            );
        }
    }

    /// `fc-query` prints 65536 to 589824 for the named instances of a variable
    /// font in a file of its own, and a collection's faces count from zero.
    #[test]
    fn a_named_instance_is_the_face_it_belongs_to() {
        for (packed, face) in [(0, 0), (2, 2), (0x1_0000, 0), (0x9_0000, 0), (0x3_0002, 2)] {
            assert_eq!(face_index(packed), face, "{packed:#x}");
        }
    }

    fn paths(faces: &[FaceRef]) -> Vec<String> {
        faces
            .iter()
            .map(|face| match face {
                FaceRef::File { path, .. } => path.display().to_string(),
                other => panic!("fontconfig names files, got {other:?}"),
            })
            .collect()
    }

    /// A script's list names families, in the ranking's order: a second weight
    /// takes no place.
    #[test]
    fn a_script_gets_the_first_families_ranked() {
        let ranked = [
            (c"First", "first"),
            (c"First", "first bold"),
            (c"Second", "second"),
            (c"First", "first black"),
            (c"Third", "third"),
            (c"Fourth", "fourth"),
            (c"Fifth", "fifth"),
        ]
        .map(|(family, path)| {
            let path = path.into();
            (family, FaceRef::File { path, index: 0 })
        });
        let families = first_of_families(ranked.into_iter());
        assert_eq!(paths(&families), ["first", "second", "third", "fourth"]);
    }

    /// Under a configuration of its own, in a process of its own since
    /// fontconfig finds it through the environment: a script's list follows the
    /// user's rules for its characters and for the locale, holds each family
    /// that draws the script, and none the host's font scan passes over.
    #[test]
    fn a_scripts_list_follows_the_users_rules() {
        const FONTS: &str = "FLUI_TEST_FONTCONFIG_FONTS";
        const ROBOTO: &str = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../flui-painting/assets/fonts/Roboto-Regular.ttf"
        );
        /// Roboto comes first, and `ruled.ttf` before it for Cyrillic and for a
        /// Japanese locale.
        const RULES: &str = r#"
<match target="scan">
  <test name="file" compare="contains"><string>ruled</string></test>
  <edit name="family" mode="assign"><string>Ruled</string></edit>
</match>
<match target="scan">
  <test name="file" compare="contains"><string>unread</string></test>
  <edit name="family" mode="assign"><string>Unread</string></edit>
</match>
<match target="pattern">
  <edit name="family" mode="prepend" binding="strong"><string>Roboto</string></edit>
</match>
<match target="pattern">
  <test name="charset" compare="contains"><charset><int>0x0430</int></charset></test>
  <edit name="family" mode="prepend" binding="strong"><string>Ruled</string></edit>
</match>
<match target="pattern">
  <test name="lang" compare="contains"><string>ja</string></test>
  <edit name="family" mode="prepend" binding="strong"><string>Ruled</string></edit>
</match>"#;

        if let Some(fonts) = std::env::var_os(FONTS).map(PathBuf::from) {
            let list = |locale, script| {
                paths(system_fallback(locale).script(ScriptCode::from_bytes(script)))
            };
            let [roboto, ruled] =
                ["roboto.ttf", "ruled.ttf"].map(|name| fonts.join(name).display().to_string());
            let (plain, by_rule) = ([roboto.clone(), ruled.clone()], [ruled, roboto]);
            assert_eq!(list("en-US", *b"Latn"), plain);
            assert_eq!(list("en-US", *b"Cyrl"), by_rule);
            assert_eq!(list("ja-JP", *b"Latn"), by_rule);
            assert_eq!(list("en-US", *b"Arab"), [""; 0]);
            return;
        }
        if Fontconfig::open().is_none() {
            return;
        }
        let dir = tempfile::tempdir().expect("a directory");
        let fonts = dir.path().join("fonts");
        std::fs::create_dir(&fonts).expect("a directory for the fonts");
        for name in ["roboto.ttf", "ruled.ttf", "unread.font"] {
            std::fs::copy(ROBOTO, fonts.join(name)).expect("a copy of Roboto");
        }
        let (at, cache) = (fonts.display(), dir.path().join("cache"));
        let configuration = dir.path().join("fonts.conf");
        std::fs::write(
            &configuration,
            format!(
                "<?xml version=\"1.0\"?><fontconfig><dir>{at}</dir><cachedir>{}</cachedir>{RULES}\n\
                 </fontconfig>",
                cache.display()
            ),
        )
        .expect("the configuration");
        let name = "a_scripts_list_follows_the_users_rules";
        let child = std::process::Command::new(std::env::current_exe().expect("this program"))
            .args(["--exact", &format!("fonts::linux::tests::{name}")])
            // fontconfig adds the languages of the process to each query's.
            .env("FC_LANG", "en")
            .env("FONTCONFIG_FILE", &configuration)
            .env(FONTS, &fonts)
            .output()
            .expect("the child runs");
        let said = String::from_utf8_lossy(&child.stdout);
        assert!(
            child.status.success() && said.contains("1 passed"),
            "{said}\n{}",
            String::from_utf8_lossy(&child.stderr)
        );
    }

    /// On a host with fontconfig and a Latin face (the CI image), Latin gets
    /// a list of files that exist; a host without fontconfig gives no answer.
    #[test]
    fn fontconfig_answers_latin() {
        let answer = system_fallback("en-US");
        assert_eq!(answer.locale, "en-US");
        let Some(fc) = Fontconfig::open() else {
            assert!(answer.is_empty(), "no fontconfig, no answer");
            return;
        };
        drop(fc);
        let latin = answer.script(ScriptCode::from_bytes(*b"Latn"));
        assert!(!latin.is_empty(), "fontconfig names a Latin face");
        for face in latin {
            let FaceRef::File { path, .. } = face else {
                panic!("fontconfig names files, got {face:?}");
            };
            assert!(path.is_file(), "{} exists", path.display());
        }
    }
}
