//! The user's spell checker, through a `SpellCheckerSession` that follows the language chosen
//! for it in Android's settings.

use std::ops::Range;
use std::sync::{Arc, Weak};
use std::time::Instant;

use flui_foundation::sync::CrossThreadMutex;
use flui_platform::Unsupported;
use flui_platform::capability::{Activity, CompletionSource, ProviderContext};
use flui_platform::text::spelling::{
    MisspelledReply, SpellChecker, Spelling, SpellingCapability, SuggestedReply,
};
use jni::objects::{Global, JObject, JObjectArray};
use jni::{Env, jni_str};

use super::super::spelling::{Questions, Step};
use super::{CallbackSlot, Java, Reach, bounded_string, host, in_frame};
use crate::android_sdk::android::content::Context;
use crate::android_sdk::android::view::textservice::{
    SentenceSuggestionsInfo, SpellCheckerSession, SuggestionsInfo, TextInfo, TextServicesManager,
};

/// `Context.TEXT_SERVICES_MANAGER_SERVICE`.
const TEXT_SERVICES: &str = "textservices";
/// `SuggestionsInfo.RESULT_ATTR_LOOKS_LIKE_TYPO`. A mistake of grammar is another attribute.
const LOOKS_LIKE_TYPO: i32 = 0x0002;
/// The most words read of one answer: a field asks for a few KiB at a time.
const MOST_WORDS: i32 = 4096;
/// The longest spelling read, in UTF-16 units.
const MOST_UNITS: usize = 256;
/// `Spelling::MAX_SUGGESTIONS`, as Android counts.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    reason = "a menu shows a few"
)]
const MOST_SPELLINGS: i32 = Spelling::MAX_SUGGESTIONS as i32;

/// The provider's answer.
pub(super) fn provide(ctx: &ProviderContext<'_>) -> Result<Spelling, Unsupported> {
    let (activity, java) = host::<SpellingCapability>(ctx, Reach::OwnClasses)?;
    let completions = ctx.completions().clone();
    Ok(crate::spelling::of_the_runtime(ctx, || AndroidSpelling {
        activity,
        completions,
        line: Arc::new(Line {
            java,
            questions: CrossThreadMutex::new(Questions::new()),
        }),
    }))
}

struct AndroidSpelling {
    activity: Activity,
    completions: CompletionSource,
    line: Arc<Line>,
}

/// The questions, asked on the owner thread and answered on Java's main thread.
struct Line {
    java: Arc<Java>,
    questions: CrossThreadMutex<Questions<Session, Question, Answer>>,
}

type Session = Arc<Global<JObject<'static>>>;

struct Question {
    text: String,
    /// The most spellings asked for of each word: finding them is the dear part.
    most: i32,
}

/// Who hears what a session found.
enum Answer {
    Checked(MisspelledReply),
    Suggested(SuggestedReply),
}

impl SpellChecker for AndroidSpelling {
    fn check(&self, text: String, answer: MisspelledReply) {
        // One, since what a checker does when asked for none is its own.
        self.ask(Question { text, most: 1 }, Answer::Checked(answer));
    }

    fn suggest(&self, word: String, answer: SuggestedReply) {
        let question = Question {
            text: word,
            most: MOST_SPELLINGS,
        };
        self.ask(question, Answer::Suggested(answer));
    }

    /// Android lets a keyboard and a spell checker alone write the user's dictionary.
    fn learn(&self, _word: String) {}

    fn learns(&self) -> bool {
        false
    }
}

impl AndroidSpelling {
    fn ask(&self, question: Question, answer: Answer) {
        let step = (self.line.questions.lock()).ask(question, answer, Instant::now());
        if let Some(turn) = step.open {
            self.open(turn);
        }
        self.line.attached_take(step);
    }

    /// Opens the session of `turn` on Java's main thread: it answers on the thread that opened
    /// it, which must run a `Looper`.
    fn open(&self, turn: u64) {
        let line = Arc::clone(&self.line);
        let opened = self
            .activity
            .on_main_thread(&self.completions, move |frame| {
                let session = in_frame(frame, |env, activity| {
                    let session = line.session(env, activity, turn);
                    if session.is_err() {
                        env.exception_clear();
                    }
                    Ok(session.ok().flatten())
                });
                line.opened(turn, session.ok().flatten());
            });
        let line = Arc::downgrade(&self.line);
        opened.on_complete(move |ran| {
            if !matches!(ran, Ok(Ok(())))
                && let Some(line) = line.upgrade()
            {
                line.opened(turn, None);
            }
        });
    }
}

impl Drop for AndroidSpelling {
    fn drop(&mut self) {
        let step = self.line.questions.lock().close();
        self.line.attached_take(step);
    }
}

impl Line {
    /// A session whose answers this line hears as those of `turn`; none where the user has no
    /// spell checker.
    fn session(
        self: &Arc<Self>,
        env: &mut Env<'_>,
        activity: &JObject<'_>,
        turn: u64,
    ) -> jni::errors::Result<Option<Session>> {
        // Java holds the slot until the session is collected, and the line is not to outlive
        // its runtime by that.
        let line: Weak<Self> = Arc::downgrade(self);
        let slot = CallbackSlot::new(move |env, method, _, found| {
            if method == "onGetSentenceSuggestions"
                && let Some(line) = line.upgrade()
            {
                line.heard(env, turn, found);
            }
        });
        let listener = self.java.proxy(
            env,
            &[jni_str!(
                "android/view/textservice/SpellCheckerSession$SpellCheckerSessionListener"
            )],
            &slot,
        )?;
        let service = env.new_string(TEXT_SERVICES)?;
        let service = env
            .as_cast::<Context<'_>>(activity)?
            .get_system_service(env, &service)?;
        if service.is_null() {
            return Ok(None);
        }
        // No settings, and no language but that of the user's settings.
        let none = JObject::null();
        let session = env
            .as_cast::<TextServicesManager<'_>>(&service)?
            .new_spell_checker_session(env, &none, &none, &listener, true)?;
        if session.is_null() {
            return Ok(None);
        }
        let session: &JObject<'_> = session.as_ref();
        Ok(Some(Arc::new(env.new_global_ref(session)?)))
    }

    fn opened(self: &Arc<Self>, turn: u64, session: Option<Session>) {
        let step = (self.questions.lock()).opened(turn, session, Instant::now());
        self.attached_take(step);
    }

    /// The session of `turn` answered `found`, a `SentenceSuggestionsInfo[]`.
    fn heard(&self, env: &mut Env<'_>, turn: u64, found: &JObject<'_>) {
        let heard = self.questions.lock().heard(turn, Instant::now());
        let Some((answer, step)) = heard else {
            return;
        };
        match answer {
            Answer::Checked(answer) => {
                if let Ok(words) = misspelled(env, found) {
                    answer.found_utf16(words);
                }
            }
            Answer::Suggested(answer) => {
                if let Ok(spellings) = spellings(env, found) {
                    answer.found(spellings);
                }
            }
        }
        env.exception_clear();
        self.take(env, step);
    }

    fn attached_take(&self, step: Step<Session, Question, Answer>) {
        if step.ask.is_none() && step.close.is_none() {
            return;
        }
        let _ = self.java.attached(|env| {
            self.take(env, step);
            Ok(())
        });
    }

    /// Asks and closes the sessions of `step`, and of the steps that follow where one cannot be
    /// asked.
    fn take(&self, env: &mut Env<'_>, mut step: Step<Session, Question, Answer>) {
        loop {
            if let Some(session) = step.close.take() {
                let closed = env
                    .as_cast::<SpellCheckerSession<'_>>(session.as_obj())
                    .and_then(|session| session.close(env));
                if closed.is_err() {
                    env.exception_clear();
                }
            }
            let Some((session, turn, question)) = step.ask.take() else {
                return;
            };
            if ask(env, &session, &question).is_ok() {
                return;
            }
            env.exception_clear();
            let failed = self.questions.lock().heard(turn, Instant::now());
            let Some((_unanswered, next)) = failed else {
                return;
            };
            step = next;
        }
    }
}

fn ask(env: &mut Env<'_>, session: &Session, question: &Question) -> jni::errors::Result<()> {
    let text = env.new_string(&question.text)?;
    let text = TextInfo::new(env, &text)?;
    let texts = JObjectArray::<TextInfo<'_>>::new(env, 1, &text)?;
    env.as_cast::<SpellCheckerSession<'_>>(session.as_obj())?
        .get_sentence_suggestions(env, &texts, question.most)
}

/// The UTF-16 units of the words of the one text that look like a mistake.
fn misspelled(env: &mut Env<'_>, found: &JObject<'_>) -> jni::errors::Result<Vec<Range<usize>>> {
    let mut words = Vec::new();
    each_word(env, found, |env, sentence, index, word| {
        if word.get_suggestions_attributes(env)? & LOOKS_LIKE_TYPO != 0 {
            let start = usize::try_from(sentence.get_offset_at(env, index)?);
            let length = usize::try_from(sentence.get_length_at(env, index)?);
            if let (Ok(start), Ok(length)) = (start, length) {
                words.push(start..start.saturating_add(length));
            }
        }
        Ok(())
    })?;
    Ok(words)
}

/// What the one word may have been.
fn spellings(env: &mut Env<'_>, found: &JObject<'_>) -> jni::errors::Result<Vec<String>> {
    let mut spellings = Vec::new();
    each_word(env, found, |env, _, _, word| {
        // -1 where the checker did not look for any.
        let count = word.get_suggestions_count(env)?.min(MOST_SPELLINGS);
        for index in 0..count {
            let spelling = word.get_suggestion_at(env, index)?;
            spellings.extend(bounded_string(env, spelling, MOST_UNITS)?);
        }
        Ok(())
    })?;
    Ok(spellings)
}

/// Calls `read` with every word of `found`, in a frame of local references of its own: a text
/// has more words than one frame holds.
fn each_word(
    env: &mut Env<'_>,
    found: &JObject<'_>,
    mut read: impl FnMut(
        &mut Env<'_>,
        &SentenceSuggestionsInfo<'_>,
        i32,
        &SuggestionsInfo<'_>,
    ) -> jni::errors::Result<()>,
) -> jni::errors::Result<()> {
    if found.is_null() {
        return Ok(());
    }
    let sentences = env.as_cast::<JObjectArray<'_, SentenceSuggestionsInfo<'_>>>(found)?;
    for index in 0..sentences.len(env)? {
        let sentence = sentences.get_element(env, index)?;
        if sentence.is_null() {
            continue;
        }
        for index in 0..sentence.get_suggestions_count(env)?.min(MOST_WORDS) {
            env.with_local_frame(16, |env| {
                let word = sentence.get_suggestions_info_at(env, index)?;
                if word.is_null() {
                    return Ok(());
                }
                read(env, &sentence, index, &word)
            })?;
        }
    }
    Ok(())
}
