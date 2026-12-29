//! The language a node is spoken in, and what becomes of it where nodes are merged (ADR-0590 §1).

use smol_str::SmolStr;

use super::SemanticsConfiguration;
use crate::SemanticsRole;

impl SemanticsConfiguration {
    /// Sets the language of all this node says as a BCP 47 tag (`"en-US"`),
    /// which a screen reader speaks it in. A node beneath that states none is spoken in it too.
    ///
    /// It is its author's word for the whole node, so it holds for whatever is merged into it.
    /// The language some words were written in is
    /// [`set_words_language`](Self::set_words_language).
    pub fn set_language(&mut self, language: impl AsRef<str>) {
        self.attributes.rare_mut().language = Some(SmolStr::new(language));
        self.mark_annotated();
    }

    /// Sets the language this node's own words (its label, hint and value) are written in, as a
    /// BCP 47 tag, where they name one.
    ///
    /// Words merged into one node may be in several languages. The node then has a language only
    /// where all of them are in it, so a phrase never lends its own to the words beside it. This
    /// says nothing by itself: a node with no words forms none for it.
    pub fn set_words_language(&mut self, language: impl AsRef<str>) {
        self.attributes.rare_mut().words_language = Some(SmolStr::new(language));
    }

    /// Takes the label from the node, and with it the language of its words: what a node whose
    /// label is read in parts beneath it does.
    pub fn clear_label(&mut self) {
        self.attributes.label = None;
        if let Some(rare) = self.attributes.rare_if_declared() {
            rare.words_language = None;
        }
    }

    /// The tag of the language the node is spoken in: the one set for all of it, else the one its
    /// words are in. `None` where a node above says it, or no one does.
    #[must_use]
    pub fn language(&self) -> Option<&str> {
        self.attributes.rare().spoken_language()
    }

    /// Whether the node's author gave it a language that nodes beneath it are to inherit and its
    /// words do not carry: where the node is merged into another, only the words go along.
    #[must_use]
    pub fn states_language(&self) -> bool {
        self.attributes.rare().language.is_some()
    }

    /// Whether a reader has a word to say for the node. Signs alone (a bullet, a dash) are in no
    /// language.
    #[must_use]
    pub fn says_words(&self) -> bool {
        let rare = self.attributes.rare();
        [
            &self.attributes.label,
            &self.attributes.hint,
            &self.attributes.value,
            &rare.tooltip,
            &rare.placeholder,
        ]
        .into_iter()
        .flatten()
        .any(|text| text.chars().any(char::is_alphanumeric))
    }

    /// Whether this node is there to say a language of what is beneath it, and is nothing a reader
    /// names by the words it takes: words in another language are then better off beneath it.
    #[must_use]
    pub fn only_states_language(&self) -> bool {
        self.states_language() && self.role() == SemanticsRole::None
    }

    /// Whether this node [only states a language](Self::only_states_language) and the words of
    /// `other` are in another.
    pub(super) fn speaks_over(&self, other: &Self) -> bool {
        self.only_states_language()
            && other.says_words()
            && other.language().is_some()
            && !is_one(self.language(), other.language())
    }

    /// Whether this node is about to take words of `other`, by the rules of a merge: labels and
    /// hints join, and of the rest the first stands.
    fn takes_words_of(&self, other: &Self) -> bool {
        let own = &self.attributes;
        let (mine, theirs) = (own.rare(), other.attributes.rare());
        let first = [
            (
                own.value.as_deref().is_none_or(str::is_empty),
                &other.attributes.value,
            ),
            (mine.tooltip.is_none(), &theirs.tooltip),
            (mine.placeholder.is_none(), &theirs.placeholder),
        ];
        [&other.attributes.label, &other.attributes.hint]
            .into_iter()
            .chain(
                first
                    .into_iter()
                    .filter_map(|(is_free, text)| is_free.then_some(text)),
            )
            .flatten()
            .any(|text| text.chars().any(char::is_alphanumeric))
    }

    /// Takes the language of `other`, whose words this node is about to take. One that says no
    /// words lends none: this node's are not its, whatever language it states.
    pub(super) fn absorb_language(&mut self, other: &Self) {
        let theirs = other.language();
        let mine = self.attributes.rare();
        if mine.language.is_some()
            || (theirs.is_none() && mine.words_language.is_none())
            || !self.takes_words_of(other)
        {
            return;
        }
        if !self.says_words() {
            self.attributes.rare_mut().words_language = theirs.map(SmolStr::new);
        } else if !is_one(self.attributes.rare().words_language.as_deref(), theirs) {
            self.attributes.rare_mut().words_language = None;
        }
    }

    /// Sets the language of this node, a control that `enclosing` gives its name to, from what the
    /// two said before: `own`, and whether the control `said_words`.
    pub(super) fn absorb_enclosing_language(
        &mut self,
        own: OwnLanguage,
        said_words: bool,
        enclosing: &Self,
    ) {
        if own.author.is_none() && own.words.is_none() && enclosing.language().is_none() {
            return;
        }
        let outer = &enclosing.attributes.rare().language;
        // What `enclosing` states holds for all it encloses that states no other.
        let inner = own.words.or_else(|| outer.clone());
        let name = enclosing.language();
        let words = match (enclosing.says_words(), said_words) {
            (true, true) if !is_one(name, inner.as_deref()) => None,
            (true, _) => name.map(SmolStr::new),
            (false, _) => inner,
        };
        let rare = self.attributes.rare_mut();
        rare.language = own.author;
        rare.words_language = words;
    }

    /// What the node says of its language.
    pub(super) fn own_language(&self) -> OwnLanguage {
        let rare = self.attributes.rare();
        OwnLanguage {
            author: rare.language.clone(),
            words: rare.words_language.clone(),
        }
    }
}

/// The language a node's author gave it, and the one of its words.
pub(super) struct OwnLanguage {
    author: Option<SmolStr>,
    words: Option<SmolStr>,
}

/// Whether two tags name one language, or neither names any. BCP 47 tags have no case.
fn is_one(one: Option<&str>, other: Option<&str>) -> bool {
    match (one, other) {
        (Some(one), Some(other)) => one.eq_ignore_ascii_case(other),
        (one, other) => one.is_none() && other.is_none(),
    }
}
