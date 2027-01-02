//! Which of a page's navigations WebKit speaks of.
//!
//! It asks where the main frame may go with no word on what for, and names a navigation only once
//! it began. While one is on its way, a question may be of the address its server sent it on to or
//! of another navigation. Systems from 2026 on say which; for the older ones the question waits
//! here until the next report says what it was.

use flui_platform::web_page::GoingBy;

/// A question that waits for what it was of.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Question {
    pub(super) uri: String,
    /// What began it, if it is of a navigation of its own.
    pub(super) by: GoingBy,
}

/// What a question is of.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Of<N> {
    /// Another navigation than the one on its way.
    Another,
    /// The address that the server of this one sent it on to.
    SentOn(N),
    /// WebKit does not say.
    Unknown,
}

/// What began, once WebKit says that something did.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Began<N> {
    /// What was let go as this one, and to where.
    Asked { number: N, uri: String },
    /// What was let go unasked.
    Unasked(Question),
    /// Something it asked nothing about.
    Unheard,
}

#[derive(Debug)]
enum LetGo<N> {
    Asked { uri: String, number: N },
    Unasked(Question),
}

/// The navigations of the main frame. `K` is what WebKit calls one by, and `N` the page's number
/// for it.
#[derive(Debug)]
pub(super) struct Going<K, N> {
    /// What was let go last and did not begin yet. A link to a place in the same document never
    /// does.
    let_go: Option<LetGo<N>>,
    /// What began, and has no document yet, with its address.
    on_its_way: Option<(K, N, String)>,
    /// What has its document, and not all of it.
    coming: Option<(K, N)>,
}

impl<K, N> Default for Going<K, N> {
    fn default() -> Self {
        Self {
            let_go: None,
            on_its_way: None,
            coming: None,
        }
    }
}

impl<K: PartialEq, N: Copy> Going<K, N> {
    /// What a question is of, that WebKit says is of `named`.
    pub(super) fn asked_about(&self, named: Option<&K>) -> Of<N> {
        let Some((this, number, _)) = &self.on_its_way else {
            return Of::Another;
        };
        match named {
            None => Of::Unknown,
            Some(named) if named == this => Of::SentOn(*number),
            Some(_) => Of::Another,
        }
    }

    /// What may go to `uri` is `number` from now on.
    pub(super) fn may_go(&mut self, uri: String, number: N) {
        self.let_go = Some(LetGo::Asked { uri, number });
    }

    /// `question` was let go without an answer.
    pub(super) fn keep_question(&mut self, question: Question) {
        self.let_go = Some(LetGo::Unasked(question));
    }

    /// `this` began, in the place of the one it answers with.
    pub(super) fn began(&mut self, this: &K) -> (Began<N>, Option<N>) {
        let before = (self.on_its_way.take()).filter(|(before, ..)| before != this);
        let began = match self.let_go.take() {
            Some(LetGo::Asked { number, uri }) => Began::Asked { number, uri },
            Some(LetGo::Unasked(question)) => Began::Unasked(question),
            None => Began::Unheard,
        };
        (began, before.map(|(_, number, _)| number))
    }

    /// `this`, which began or was sent on, is `number` from now on, and goes to `uri`.
    pub(super) fn record_navigation(&mut self, this: K, number: N, uri: String) {
        self.on_its_way = Some((this, number, uri));
    }

    /// The server of what is on its way sent it on: its number, and the question that waited for
    /// this. `None` where it was answered before.
    pub(super) fn record_redirect(&mut self, this: &K) -> Option<(N, Question)> {
        let number = (self.on_its_way.as_ref())
            .and_then(|(on, number, _)| (on == this).then_some(*number))?;
        let let_go = self
            .let_go
            .take_if(|let_go| matches!(let_go, LetGo::Unasked(_)));
        match let_go {
            Some(LetGo::Unasked(question)) => Some((number, question)),
            _ => None,
        }
    }

    /// The document of `this` is there: its number and its address.
    pub(super) fn commit(&mut self, this: &K) -> Option<(N, String)> {
        let (this, number, uri) = self.on_its_way.take_if(|(on, ..)| on == this)?;
        self.coming = Some((this, number));
        Some((number, uri))
    }

    /// `this` is over: its number.
    pub(super) fn finish(&mut self, this: &K) -> Option<N> {
        if let Some((_, number, _)) = self.on_its_way.take_if(|(on, ..)| on == this) {
            return Some(number);
        }
        let (_, number) = self.coming.take_if(|(on, _)| on == this)?;
        Some(number)
    }

    /// Whether WebKit says `uri` of what is to come, and not of what is shown.
    pub(super) fn is_to_come(&self, uri: &str) -> bool {
        self.on_its_way.is_some()
            || matches!(&self.let_go, Some(LetGo::Asked { uri: asked, .. }) if asked == uri)
    }
}

/// Whether `uri` names a place in the document at `shown`, by its fragment.
pub(super) fn is_a_place_in(shown: &str, uri: &str) -> bool {
    uri.contains('#') && is_one_document(shown, uri)
}

/// Whether the two addresses are of places in one document.
pub(super) fn is_one_document(one: &str, other: &str) -> bool {
    document(one) == document(other)
}

fn document(uri: &str) -> &str {
    uri.split_once('#').map_or(uri, |(document, _)| document)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn question(uri: &str) -> Question {
        Question {
            uri: uri.to_owned(),
            by: GoingBy::Other,
        }
    }

    fn asked(uri: &str, number: i32) -> Began<i32> {
        Began::Asked {
            number,
            uri: uri.to_owned(),
        }
    }

    /// One that begins, with a document and an end.
    #[test]
    fn a_navigation_keeps_its_number() {
        let mut going = Going::default();
        assert_eq!(going.asked_about(None), Of::Another);
        going.may_go("/".to_owned(), 1);
        assert!(going.is_to_come("/"));
        assert_eq!(going.began(&'a'), (asked("/", 1), None));
        going.record_navigation('a', 1, "/".to_owned());
        assert!(going.is_to_come("/anything"));
        assert_eq!(going.commit(&'b'), None);
        // Whatever the application asked for since.
        assert_eq!(going.commit(&'a'), Some((1, "/".to_owned())));
        assert!(!going.is_to_come("/"));
        assert_eq!(going.finish(&'a'), Some(1));
        assert_eq!(going.finish(&'a'), None);
        // Of one that WebKit asked nothing about.
        assert_eq!(going.began(&'b'), (Began::Unheard, None));
    }

    /// Red-check: every question while one is on its way is a new navigation's.
    /// ```diff
    /// src/webkit/going.rs
    /// -            Some(named) if named == this => Of::SentOn(*number),
    /// ```
    #[test]
    fn a_server_that_sends_on_is_told_from_another_navigation() {
        let mut going = Going::default();
        going.may_go("/".to_owned(), 1);
        let _ = going.began(&'a');
        going.record_navigation('a', 1, "/".to_owned());

        // Where WebKit names the navigation.
        assert_eq!(going.asked_about(Some(&'a')), Of::SentOn(1));
        assert_eq!(going.asked_about(Some(&'b')), Of::Another);

        // Where it does not.
        assert_eq!(going.asked_about(None), Of::Unknown);
        going.keep_question(question("/on"));
        assert_eq!(going.record_redirect(&'b'), None);
        assert_eq!(going.record_redirect(&'a'), Some((1, question("/on"))));
        going.record_navigation('a', 2, "/on".to_owned());
        assert_eq!(going.record_redirect(&'a'), None, "it was answered");

        going.keep_question(question("/other"));
        let began = going.began(&'b');
        assert_eq!(began, (Began::Unasked(question("/other")), Some(2)));
    }

    /// Red-check: an answered question is taken for one that waits.
    /// ```diff
    /// src/webkit/going.rs
    /// -            .take_if(|let_go| matches!(let_go, LetGo::Unasked(_)));
    /// +            .take();
    /// ```
    #[test]
    fn a_page_that_goes_on_its_own_keeps_its_answer() {
        let mut going = Going::default();
        going.may_go("/".to_owned(), 1);
        let _ = going.began(&'a');
        going.record_navigation('a', 1, "/".to_owned());
        going.may_go("/other".to_owned(), 2);
        assert_eq!(going.record_redirect(&'a'), None);
        assert_eq!(going.began(&'b'), (asked("/other", 2), Some(1)));
    }

    #[test]
    fn a_place_is_in_its_document() {
        assert!(is_one_document("https://flui.rs/a#b", "https://flui.rs/a"));
        assert!(is_one_document(
            "https://flui.rs/a#b",
            "https://flui.rs/a#c"
        ));
        assert!(!is_one_document("https://flui.rs/a", "https://flui.rs/ab"));
        assert!(!is_one_document("", "https://flui.rs/"));

        // A text's too, and the page itself is asked for anew by its own address.
        assert!(is_a_place_in("about:blank", "about:blank#two"));
        assert!(!is_a_place_in("https://flui.rs/a#b", "https://flui.rs/a"));
        assert!(!is_a_place_in("https://flui.rs/a", "https://flui.rs/b#c"));
    }
}
