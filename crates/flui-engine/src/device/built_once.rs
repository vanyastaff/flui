//! Objects one device has one of, whichever thread needs them first.

use std::hash::Hash;
use std::sync::Arc;

use flui_foundation::sync::{CrossThreadCondvar, CrossThreadMutex};
use rustc_hash::FxHashMap;

use crate::device::frame_errors;

/// How a thread came by the object it asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ObjectOrigin {
    /// It was there.
    Ready,
    /// Another thread was building it, and this one waited.
    Awaited,
    /// This thread built it.
    Built,
}

/// The place of one object: empty, being built, or holding it.
///
/// The first thread that asks builds the object, with no lock held, and one that asks meanwhile
/// waits for it. A build that unwinds, fails or raises a GPU error on its thread leaves the
/// place empty: wgpu answers a create the device refused with an invalid object, which kept
/// would fail every later frame that draws with it. One of those that waited then builds it.
#[derive(Debug)]
pub(crate) struct BuiltOnce<T: Send> {
    /// ADR-0323 §2's `handle`: a warm-up's threads and the raster thread meet here.
    place: CrossThreadMutex<Place<T>>,
    /// Rung as a build ends, however it does.
    ended: CrossThreadCondvar,
}

#[derive(Debug)]
enum Place<T> {
    Empty,
    Building,
    Holds(T),
}

impl<T: Send> Default for BuiltOnce<T> {
    fn default() -> Self {
        Self {
            place: CrossThreadMutex::new(Place::Empty),
            ended: CrossThreadCondvar::new(),
        }
    }
}

/// The turn of the thread that builds: it leaves the place with what was built, or empty.
struct Turn<'a, T: Send> {
    of: &'a BuiltOnce<T>,
    built: Option<T>,
}

impl<T: Send> Drop for Turn<'_, T> {
    fn drop(&mut self) {
        *self.of.place.lock() = self.built.take().map_or(Place::Empty, Place::Holds);
        self.of.ended.notify_all();
    }
}

impl<T: Clone + Send> BuiltOnce<T> {
    /// The object, built by `build` where the place holds none.
    pub(crate) fn get_or_build(&self, build: impl FnOnce() -> T) -> (T, ObjectOrigin) {
        let mut object_origin = ObjectOrigin::Ready;
        {
            let mut place = self.place.lock();
            loop {
                match &*place {
                    Place::Holds(built) => return (built.clone(), object_origin),
                    Place::Building => {
                        object_origin = ObjectOrigin::Awaited;
                        self.ended.wait(&mut place);
                        // Whoever waits for this thread sees the other get on.
                        crate::pulse::beat();
                    }
                    Place::Empty => break,
                }
            }
            *place = Place::Building;
        }
        let mut turn = Turn {
            of: self,
            built: None,
        };
        let raised = frame_errors::raised_on_this_thread();
        let built = build();
        if frame_errors::raised_on_this_thread() == raised {
            turn.built = Some(built.clone());
        }
        drop(turn);
        (built, ObjectOrigin::Built)
    }

    pub(crate) fn is_empty(&self) -> bool {
        matches!(*self.place.lock(), Place::Empty)
    }

    /// Puts `built` in a place that is empty; one a thread builds for, or that holds an object,
    /// stays as it is.
    pub(crate) fn offer(&self, built: T) {
        let mut place = self.place.lock();
        if matches!(*place, Place::Empty) {
            *place = Place::Holds(built);
        }
    }

    /// Lets the object go: what asks next builds it anew, and what was handed out stays. One a
    /// thread is building is not there yet, and stays.
    #[cfg(any(windows, all(test, not(target_arch = "wasm32"))))]
    pub(crate) fn forget(&self) {
        let mut place = self.place.lock();
        let held =
            matches!(*place, Place::Holds(_)).then(|| std::mem::replace(&mut *place, Place::Empty));
        drop(place);
        drop(held);
    }

    /// The object, where the place holds one.
    pub(crate) fn get(&self) -> Option<T> {
        match &*self.place.lock() {
            Place::Holds(built) => Some(built.clone()),
            Place::Empty | Place::Building => None,
        }
    }
}

/// Objects found by what they are made from, each built once. A clone names the same table.
#[derive(Debug)]
pub(crate) struct InternTable<K: Send, T: Send> {
    /// ADR-0323 §2's `handle`, held for a lookup and never while an object is built.
    places: Arc<CrossThreadMutex<Places<K, T>>>,
}

type Places<K, T> = FxHashMap<K, Arc<BuiltOnce<T>>>;

impl<K: Send, T: Send> Clone for InternTable<K, T> {
    fn clone(&self) -> Self {
        Self {
            places: Arc::clone(&self.places),
        }
    }
}

impl<K: Send, T: Send> Default for InternTable<K, T> {
    fn default() -> Self {
        Self {
            places: Arc::new(CrossThreadMutex::new(FxHashMap::default())),
        }
    }
}

impl<K: Eq + Hash + Send, T: Clone + Send> InternTable<K, T> {
    /// The object made from `key`, built by `build` the first time any thread asks for it.
    ///
    /// A key whose object the device refused goes with it: the keys of what is made from a
    /// refused part name that part, and each try makes another.
    pub(crate) fn get_or_build(&self, key: K, build: impl FnOnce() -> T) -> (T, ObjectOrigin) {
        let place = Arc::clone(self.places.lock().entry(key).or_default());
        let answer = place.get_or_build(build);
        if answer.1 == ObjectOrigin::Built && place.is_empty() {
            drop(place);
            // One held by a thread that waits for it, or builds, stays.
            let unused: Vec<_> = self
                .places
                .lock()
                .extract_if(|_, place| Arc::strong_count(place) == 1 && place.is_empty())
                .collect();
            drop(unused);
        }
        answer
    }

    /// Lets the object of `key` go where it is the one `which` tells; what was handed out stays.
    pub(crate) fn let_go(&self, key: &K, which: impl FnOnce(&T) -> bool) {
        let mut places = self.places.lock();
        let held = places.get(key).and_then(|place| place.get());
        let gone = held
            .as_ref()
            .is_some_and(which)
            .then(|| places.remove_entry(key));
        drop(places);
        drop((held, gone));
    }

    /// Lets every object go: what asks next builds its own anew, and what was handed out stays.
    pub(crate) fn forget(&self) {
        let places = std::mem::take(&mut *self.places.lock());
        drop(places);
    }

    /// Every object that is there, with its key.
    #[cfg(any(windows, all(test, not(target_arch = "wasm32"))))]
    pub(crate) fn built(&self) -> Vec<(K, T)>
    where
        K: Clone,
    {
        self.places
            .lock()
            .iter()
            .filter_map(|(key, place)| Some((key.clone(), place.get()?)))
            .collect()
    }

    /// The keys whose object is there.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn keys(&self) -> Vec<K>
    where
        K: Clone,
    {
        self.built().into_iter().map(|(key, _)| key).collect()
    }
}

#[cfg(all(test, feature = "testing", not(target_arch = "wasm32")))]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::{Arc, Barrier, mpsc};
    use std::thread;
    use std::time::Duration;

    use super::{BuiltOnce, InternTable, ObjectOrigin};
    use crate::{device::domain::DeviceDomain, pulse::Pulse, tests::support};

    /// The threads that asked meanwhile come to their wait for the one that builds.
    fn others_come_to_wait() {
        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0634: a thread that began to wait tells nobody"
        )]
        thread::sleep(Duration::from_millis(5));
    }

    /// However many threads ask at once, one builds and the rest get what it built. The one that
    /// builds holds no lock: what it builds asks the same table for its own parts.
    ///
    /// Red-check: build in `BuiltOnce::get_or_build` while another thread builds, and
    /// four threads build.
    /// ```diff
    /// src/device/built_once.rs
    /// -                    Place::Building => {
    /// +                    Place::Building if false => {
    /// @@
    /// -                    Place::Empty => break,
    /// +                    Place::Empty | Place::Building => break,
    /// ```
    #[test]
    fn threads_that_ask_for_one_pipeline_get_the_one_that_was_built() {
        let table = InternTable::<&str, u32>::default();
        let builds = AtomicU32::new(0);
        let together = Barrier::new(4);
        let answers = thread::scope(|threads| {
            let asking = [(); 4].map(|()| {
                threads.spawn(|| {
                    together.wait();
                    table.get_or_build("pipeline", || {
                        let (part, _) = table.get_or_build("shader", || 10);
                        others_come_to_wait();
                        part + builds.fetch_add(1, Ordering::Relaxed)
                    })
                })
            });
            asking.map(|thread| thread.join().expect("no build panics"))
        });
        assert_eq!(answers.map(|(object, _)| object), [10; 4]);
        let built = answers
            .iter()
            .filter(|(_, object_origin)| *object_origin == ObjectOrigin::Built);
        assert_eq!(built.count(), 1, "{answers:?}");
        assert_eq!(
            table.get_or_build("pipeline", || 0),
            (10, ObjectOrigin::Ready)
        );
    }

    /// wgpu hands out an invalid pipeline where the device refused it. The thread that built it
    /// gets it, as its frame gets the error, and the next that asks has it built anew.
    ///
    /// Red-check: keep whatever `build` answered and the second thread to ask gets the
    /// refused one.
    /// ```diff
    /// src/device/built_once.rs
    /// -        if frame_errors::raised_on_this_thread() == raised {
    /// +        if true {
    /// ```
    #[test]
    fn a_pipeline_the_device_refused_is_not_kept() {
        let (device, queue) = support::noop_device_and_queue();
        let _domain = DeviceDomain::new(Arc::clone(&device), queue);
        let place = BuiltOnce::default();
        let refused = place.get_or_build(|| {
            support::refused_allocation(&device);
            "refused"
        });
        assert_eq!(refused, ("refused", ObjectOrigin::Built));
        assert_eq!(place.get(), None);
        assert_eq!(
            place.get_or_build(|| "whole"),
            ("whole", ObjectOrigin::Built)
        );
        assert_eq!(
            place.get_or_build(|| "late"),
            ("whole", ObjectOrigin::Ready)
        );
    }

    /// A layout or a module the device refuses is another handle at each try, and what is made
    /// from it has a key of its own: a table that kept those keys would grow with every try.
    ///
    /// Red-check: leave the empty places in `InternTable::get_or_build` and there are
    /// three; take every place that is empty and the thread that waits builds a
    /// pipeline nobody finds.
    /// ```diff
    /// src/device/built_once.rs
    /// -        if answer.1 == ObjectOrigin::Built && place.is_empty() {
    /// +        if false {
    /// ```
    /// ```diff
    /// src/device/built_once.rs
    /// -                .extract_if(|_, place| Arc::strong_count(place) == 1 && place.is_empty())
    /// +                .extract_if(|_, place| place.is_empty())
    /// ```
    #[test]
    fn a_refused_object_leaves_no_key_behind() {
        let (device, queue) = support::noop_device_and_queue();
        let _domain = DeviceDomain::new(Arc::clone(&device), queue);
        let table = InternTable::<u32, u32>::default();
        for refused in 0..3 {
            let (_, object_origin) = table.get_or_build(refused, || {
                support::refused_allocation(&device);
                refused
            });
            assert_eq!(object_origin, ObjectOrigin::Built);
        }
        assert!(table.places.lock().is_empty());

        let awaited = Arc::clone(table.places.lock().entry(7).or_default());
        table.get_or_build(8, || {
            support::refused_allocation(&device);
            8
        });
        assert_eq!(awaited.get_or_build(|| 7), (7, ObjectOrigin::Built));
        assert_eq!(table.get_or_build(7, || 0), (7, ObjectOrigin::Ready));
    }

    /// A build that unwinds leaves its place to the next that asks, one that waits for it
    /// included.
    ///
    /// A build that unwound and left its place taken would keep the thread that waits
    /// for good.
    #[test]
    fn a_build_that_panics_is_built_by_the_next_that_asks() {
        let place = BuiltOnce::default();
        let (began, begun) = mpsc::channel();
        thread::scope(|threads| {
            let place = &place;
            threads.spawn(move || {
                let unwound = flui_foundation::panic::catch(|| {
                    place.get_or_build(|| {
                        began.send(()).expect("the test listens");
                        others_come_to_wait();
                        panic!("injected panic in a build")
                    })
                });
                assert!(unwound.is_err());
            });
            begun.recv().expect("the build begins");
            assert_eq!(place.get_or_build(|| 2), (2, ObjectOrigin::Built));
        });
        assert_eq!(place.get(), Some(2));
    }

    /// A raster thread that waited for another thread's build has got on, as one that built the
    /// pipeline itself has (ADR-0305 §9).
    ///
    /// Red-check: leave the beat out of `BuiltOnce::get_or_build` and the wait shows
    /// nothing.
    /// ```diff
    /// src/device/built_once.rs
    /// -                        crate::pulse::beat();
    /// ```
    #[test]
    fn a_wait_for_another_threads_build_is_a_beat() {
        let own = Arc::new(Pulse::default());
        own.bind_to_this_thread();
        // A try that the other thread ends before this one asks proves nothing.
        let waited = (0..100).any(|_| {
            let place = BuiltOnce::default();
            let asked = web_time::Instant::now();
            let (began, begun) = mpsc::channel();
            let object_origin = thread::scope(|threads| {
                threads.spawn(|| {
                    place.get_or_build(|| {
                        began.send(()).expect("the test listens");
                        others_come_to_wait();
                    })
                });
                begun.recv().expect("the build begins");
                place.get_or_build(|| ()).1
            });
            let waited = object_origin == ObjectOrigin::Awaited;
            assert_eq!(own.beat_since(asked), waited);
            waited
        });
        assert!(waited);
    }
}
