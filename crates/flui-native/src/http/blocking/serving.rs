//! What a client's threads do with a request: look for its answer among the kept ones, ask its
//! server, and keep what came (ADR-0612).

use std::sync::Arc;
use std::time::{Instant, SystemTime};

use flui_platform::http::{
    AnswerTimes, HeaderName, HeaderValue, HttpError, HttpRequest, KeptHead, Standing, StatusCode,
    seconds_since_epoch,
};

use super::body::{Body, Wire};
use super::coding::{self, CodingOffer};
use super::exchange::Exchange;
use super::kept::{BodyDigest, CachedResponse, Era, KeptAnswers, Name};
use super::watchdog::Watchdog;
use super::workers::{Job, MovedJob, Place};
use super::{Head, Stack, Upload};
use crate::http::decoded::sent_length;

/// Where a job waits for the disk, as others wait for their server. No origin is empty.
pub(super) const DISK: &str = "";

/// The longest body of a redirect that is read, so that its connection can be
/// used again; with a longer one, or one of no known length, another
/// connection costs less than waiting for it.
const REDIRECT_BODY: u64 = 16 * 1024;

/// A worker's hold of an exchange: one it leaves by a panic, or never took,
/// ends as cancelled rather than keep its caller waiting.
pub(super) struct Serving(pub(super) Arc<Exchange>);

impl Drop for Serving {
    fn drop(&mut self) {
        self.0.finish(Some(HttpError::Cancelled));
    }
}

/// What a client's threads share.
pub(super) struct Service<S> {
    pub(super) stack: S,
    /// The answers it keeps, where it keeps any.
    pub(super) kept: Option<Arc<KeptAnswers>>,
    pub(super) watchdog: Arc<Watchdog>,
}

/// A kept answer whose server is asked whether it holds.
struct Revalidation {
    name: Name,
    head: KeptHead,
    /// Which body it is that is asked for.
    digest: BodyDigest,
    renewal: Option<Renewal>,
}

/// The one renewal of an answer that went first.
struct Renewal {
    kept: Arc<KeptAnswers>,
    name: Name,
}

impl Drop for Renewal {
    fn drop(&mut self) {
        self.kept.end_renewal(self.name);
    }
}

/// A body on its way to the reader that is gathered to be kept.
struct Keeping {
    kept: Arc<KeptAnswers>,
    name: Name,
    era: Era,
    head: KeptHead,
    body: Vec<u8>,
    longest: usize,
    /// Whether an answer lies there that this one takes the place of.
    replaces: bool,
    /// Held until it is written.
    renewal: Option<Renewal>,
}

impl Keeping {
    /// With `chunk` behind; `None` once it is too long to keep, and what it was to replace is gone.
    fn with(mut self, chunk: &[u8]) -> Option<Self> {
        if chunk.len() > self.longest - self.body.len() {
            if self.replaces {
                self.kept.remove(self.name);
            }
            return None;
        }
        self.body.extend_from_slice(chunk);
        Some(self)
    }

    /// The job that writes it, for the disk.
    fn write(self) -> MovedJob {
        on_the_disk_behind(move || {
            self.kept.keep(self.name, &self.head, &self.body, self.era);
            drop(self.renewal);
        })
    }
}

/// `work` for a thread of the disk's, once nobody waits for another.
fn on_the_disk_behind(work: impl FnOnce() + Send + 'static) -> MovedJob {
    MovedJob {
        origin: Arc::from(DISK),
        job: Box::new(move |_| {
            work();
            None
        }),
        is_awaited: false,
    }
}

impl<S: Stack> Service<S> {
    /// Whom `request` goes to first: the disk, for one that may be answered from there.
    pub(super) fn first_of<'r>(&self, request: &'r HttpRequest) -> &'r str {
        if self.kept.as_ref().is_some_and(|kept| kept.keeps_any()) && request.looks_among_the_kept()
        {
            DISK
        } else {
            request.url.origin()
        }
    }

    /// What is done at `place` with the request that waits in `serving`: it waits in the exchange,
    /// so one that is stopped gives it up at once, whenever its job's turn comes.
    pub(super) fn job_at(self: &Arc<Self>, place: &str, serving: Serving) -> Job {
        let service = Arc::clone(self);
        if place == DISK {
            Box::new(move |place| service.look(serving, place))
        } else {
            Box::new(move |place| service.serve(serving, None, place))
        }
    }

    /// Has `request` go on to its first place, as one sent anew.
    fn go_on(self: &Arc<Self>, request: HttpRequest, serving: Serving) -> MovedJob {
        let origin = Arc::from(self.first_of(&request));
        serving.0.put_back(request);
        MovedJob {
            is_awaited: !serving.0.is_unread(),
            job: self.job_at(&origin, serving),
            origin,
        }
    }

    /// Has the server of `request` asked for it, and whether `revalidation` holds.
    fn ask(
        self: &Arc<Self>,
        request: HttpRequest,
        serving: Serving,
        revalidation: Option<Revalidation>,
    ) -> MovedJob {
        let origin = Arc::from(request.url.origin());
        serving.0.put_back(request);
        let service = Arc::clone(self);
        MovedJob {
            origin,
            is_awaited: !serving.0.is_unread(),
            job: Box::new(move |place| service.serve(serving, revalidation, place)),
        }
    }

    /// Answers with what is kept, or has the server asked, or both.
    fn look(self: &Arc<Self>, serving: Serving, place: &Place<'_>) -> Option<MovedJob> {
        // A disk serves more at once than one connection does.
        place.set_multiplexed(true);
        // Nobody waits for a request that is gone since it was queued.
        let request = serving.0.take_request()?;
        let name = Name::of(&request.url);
        let kept = self.kept.as_ref()?;
        let found = (kept.look(name)).filter(|found| found.head.answers(&request));
        let Some(CachedResponse { head, body, digest }) = found else {
            return Some(self.ask(request, serving, None));
        };
        let answer = Head {
            status: StatusCode::OK,
            headers: head.headers.clone(),
        };
        let standing = head.standing(request.keep, seconds_since_epoch(SystemTime::now()));
        let (serving, renewal) = match standing {
            Standing::Fresh => {
                serving.0.answer_whole(answer, body);
                return None;
            }
            Standing::OldFirst => {
                serving.0.answer_whole(answer, body);
                let renewal = Renewal::begin(kept, name)?;
                let era = serving.0.era;
                let behind = Arc::new(Exchange::unread(request.clone(), Instant::now(), era));
                // A renewal nobody watches could wait for ever.
                self.watchdog.watch(&behind).ok()?;
                (Serving(behind), Some(renewal))
            }
            // A standing this host does not know is asked for.
            _ => {
                let stands_in = standing == Standing::InReserve;
                serving.0.hold_in_reserve(answer, body, stands_in);
                (serving, None)
            }
        };

        let revalidation = Revalidation {
            name,
            head,
            digest,
            renewal,
        };
        Some(self.ask(request, serving, Some(revalidation)))
    }

    /// Runs the exchange's request to its end: answers its head, then queues its
    /// body for the reader. A redirect to another origin is that origin's to
    /// serve.
    fn serve(
        self: &Arc<Self>,
        serving: Serving,
        mut revalidation: Option<Revalidation>,
        place: &Place<'_>,
    ) -> Option<MovedJob> {
        let exchange = &*serving.0;
        // Nobody waits for a request that is gone since it was queued.
        let mut request = exchange.take_request()?;
        let caller_answer = loop {
            let from = request.url.clone();
            match self.hop(&mut request, revalidation.as_ref(), exchange, place) {
                Ok(Hop::Answered(caller_answer)) => break caller_answer,
                Ok(Hop::Redirected) => {
                    // What was kept of the address it left answers nothing at the next.
                    revalidation = None;
                    exchange.drop_the_reserve();
                    if self.first_of(&request) != from.origin() {
                        return Some(self.go_on(request, serving));
                    }
                }
                Err(error) => {
                    exchange.answer(Err(error));
                    return None;
                }
            }
            if exchange.is_over() {
                return None;
            }
        };
        let CallerAnswer {
            wire,
            head: Head {
                status,
                mut headers,
            },
            coding_offer,
            times,
        } = caller_answer;
        if let Some(revalidation) = revalidation.take_if(|_| status.as_u16() == 304) {
            // Its body is none; read to its end the connection serves again.
            let mut wire = wire;
            let _ = wire.read();
            let kept = self.kept.as_ref()?;
            let renewed = revalidation.head.renewed(&request, &headers, times);
            let grown = if let Some(head) = &renewed {
                kept.renew(revalidation.name, head, revalidation.digest)
            } else {
                kept.remove(revalidation.name);
                None
            };
            exchange.answer_by_the_reserve(renewed.map(|head| head.headers));
            let kept = Arc::clone(kept);
            return grown.map(|bytes| on_the_disk_behind(move || kept.grew_by(bytes)));
        }
        if status.as_u16() >= 500 && exchange.answer_for_a_server() {
            return None;
        }
        exchange.drop_the_reserve();
        let mut body = if request.has_body(status) {
            Body::of(wire, &mut headers, coding_offer)
        } else {
            // The head describes the body a `GET` would answer.
            Body::AsRead(wire)
        };
        // By the length the reader is told: a coded body's says nothing of the
        // document's.
        if let Err(error) = request.admit_head(status, &headers) {
            exchange.answer(Err(error));
            return None;
        }
        let head = KeptHead::of(&request, status, &headers, times);
        let mut keeping = match (&self.kept, head) {
            (Some(kept), Some(head)) => Some(Keeping {
                kept: Arc::clone(kept),
                name: Name::of(&request.url),
                era: exchange.era,
                head,
                body: Vec::new(),
                longest: usize::try_from(request.body_limit)
                    .map_or(kept.longest(), |limit| limit.min(kept.longest())),
                replaces: revalidation.is_some(),
                renewal: revalidation.and_then(|revalidation| revalidation.renewal),
            }),
            (Some(kept), None) => {
                if let Some(revalidation) = revalidation.filter(|_| status == StatusCode::OK) {
                    // The server gives another answer, and this one is not to be kept.
                    kept.remove(revalidation.name);
                }
                None
            }
            (None, _) => None,
        };
        drop(request);
        if !exchange.answer(Ok(Head { status, headers })) {
            return None;
        }
        loop {
            match body.read() {
                Ok(Some(chunk)) => {
                    keeping = keeping.and_then(|keeping| keeping.with(&chunk));
                    let is_wanted = if exchange.is_unread() {
                        keeping.is_some() && !exchange.is_over()
                    } else {
                        exchange.push(chunk)
                    };
                    if !is_wanted {
                        return None;
                    }
                }
                Ok(None) => {
                    body.tell(place);
                    exchange.finish(None);
                    return keeping.map(Keeping::write);
                }
                Err(error) => {
                    exchange.finish(Some(error));
                    return None;
                }
            }
        }
    }

    /// Sends `request` once, with the question whether `revalidation` holds.
    fn hop<'a>(
        &self,
        request: &mut HttpRequest,
        revalidation: Option<&Revalidation>,
        exchange: &'a Exchange,
        place: &Place<'_>,
    ) -> Result<Hop<'a>, HttpError> {
        let coding_offer = coding::offer(request, S::DECODES);
        name_the_body(request);

        let mut connection = if let Some(revalidation) = revalidation {
            let mut question = request.clone();
            revalidation.head.ask_whether_it_holds(&mut question);
            self.stack.open(&question)?
        } else {
            self.stack.open(request)?
        };
        if !exchange.arm(connection.aborter()) {
            return Err(HttpError::Cancelled);
        }
        let sent = seconds_since_epoch(SystemTime::now());
        // A server that is not reached is silent too.
        exchange.listen();
        let head = connection.send(&|upload| match upload {
            Upload::Started => exchange.heard(),
            Upload::Finished => exchange.listen(),
        });
        exchange.heard();
        let head = head?;
        let arrived = seconds_since_epoch(SystemTime::now());
        if connection.multiplexes() {
            place.set_multiplexed(true);
        }
        if let Some(kept) = &self.kept
            && request.outdates_the_kept(head.status)
        {
            kept.remove(Name::of(&request.url));
        }
        let mut wire = Wire::new(connection, exchange);
        let has_body = request.has_body(head.status);
        if !request.follow(head.status, &head.headers)? {
            return Ok(Hop::Answered(CallerAnswer {
                wire,
                head,
                coding_offer,
                times: AnswerTimes {
                    asked: sent,
                    answered: arrived,
                },
            }));
        }
        let length = if has_body {
            sent_length(&head.headers)
        } else {
            Some(0)
        };
        if length.is_some_and(|length| length <= REDIRECT_BODY) {
            // A connection lost inside it was not needed any more: the redirect
            // was answered. A server silent inside it is a silent server.
            while let Ok(Some(_)) = wire.read() {}
        }
        Ok(Hop::Redirected)
    }
}

impl Renewal {
    /// The renewal of `name`, unless one is under way.
    fn begin(kept: &Arc<KeptAnswers>, name: Name) -> Option<Self> {
        kept.begin_renewal(name).then(|| Self {
            kept: Arc::clone(kept),
            name,
        })
    }
}

/// What sending a request once came to.
enum Hop<'a> {
    Answered(CallerAnswer<'a>),
    /// A redirect: the request is now the next to send.
    Redirected,
}

/// The answer for the caller.
struct CallerAnswer<'a> {
    /// The body to read.
    wire: Wire<'a>,
    head: Head,
    /// What the request offered.
    coding_offer: CodingOffer,
    times: AnswerTimes,
}

/// Has a body whose type the application did not give go out as bytes of no
/// known type (RFC 9110 §8.3): two systems would call it a form's fields.
fn name_the_body(request: &mut HttpRequest) {
    const CONTENT_TYPE: &str = "content-type";

    if !request.body.is_empty() && request.headers.get(CONTENT_TYPE).is_none() {
        request.headers.append(
            HeaderName::try_new(CONTENT_TYPE).expect("BUG: a header's name is a token"),
            HeaderValue::try_new("application/octet-stream")
                .expect("BUG: a media type is a header value"),
        );
    }
}
