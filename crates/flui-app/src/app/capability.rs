//! The application's capability providers (ADR-0152): the built-in ones,
//! which this crate supplies as the composition root, and the registry a run
//! builds from them, the application's overrides and its plugins.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::{Arc, Weak},
};

use flui_interaction::text_input::{
    ClipboardBackend, ClipboardCapability, ClipboardHandle, PrimaryClaimId, PrimaryClaims,
    PrimarySelectionBackend, PrimarySelectionCapability, PrimarySelectionHandle, SelectionText,
};
use flui_native::NativePrimarySelection;
use flui_platform::executor::{ComputeJob, Executor, IoFuture, Lane, RoomFuture, SpawnError};
use flui_platform::{
    ClipboardAsk, ClipboardPayloadRead, ClipboardRead, ClipboardWrite, ClipboardWritten,
    Concealment, ExpiryClearing, Storage, Unsupported, UnsupportedReason,
    capability::{
        Capability, CapabilityProvider, CapabilityRegistrar, CompletionSource, Plugin,
        ProviderContext, Resolver,
    },
};

use super::clipboard_expiry::ClipboardExpiries;
use flui_runtime::capability::{BuiltIns, CapabilityConflict, CapabilityRegistry};
use flui_runtime::execution::ExecutionServices;
use flui_view::background::{Background, BackgroundCapability};
use flui_view::persist::{StorageCapability, StorageHandle};

/// The slot the owner platform's clipboard is installed in for a loop's life,
/// with the expiring entries owed a clear on it (ADR-0363).
pub(crate) type ClipboardSlot = Rc<RefCell<Option<Rc<ClipboardExpiries>>>>;

/// The capability providers an application registers before it runs
/// (ADR-0152): its overrides, which replace a built-in provider, and its
/// plugins, which provide what neither the application nor the framework
/// does.
///
/// Filled by [`Application`](crate::Application)'s `capability` and
/// `plugin`. Two overrides or two plugins for one capability, or two
/// capabilities sharing a name, fail the run with a [`CapabilityConflict`]
/// before the platform starts.
#[derive(Default)]
pub(crate) struct AppCapabilities {
    overrides: CapabilityRegistrar,
    plugins: Vec<Box<dyn Plugin>>,
}

impl AppCapabilities {
    /// Provide the capability `C` with `provider`, in place of the built-in
    /// provider and of any plugin's. A widget acquires it with
    /// `ctx.capability::<C>()` in a lifecycle hook.
    #[must_use = "the builder returns the updated registrations; assign or chain it"]
    pub(crate) fn capability<C: Capability>(
        mut self,
        provider: impl CapabilityProvider<C>,
    ) -> Self {
        self.overrides.provide::<C>(provider);
        self
    }

    /// Register the providers of `plugin`, for the capabilities neither the
    /// application nor the framework provides.
    #[must_use = "the builder returns the updated registrations; assign or chain it"]
    pub(crate) fn plugin(mut self, plugin: impl Plugin) -> Self {
        self.plugins.push(Box::new(plugin));
        self
    }

    /// The registry of a run: these overrides, then the built-ins over
    /// `slots`, then the plugins. A plugin's `register` is user code, so
    /// the caller holds no borrow of the application runtime.
    ///
    /// # Errors
    ///
    /// The first [`CapabilityConflict`] among them.
    pub(crate) fn into_registry(
        self,
        slots: &CapabilitySlots,
    ) -> Result<CapabilityRegistry, CapabilityConflict> {
        built_ins(slots).compose(
            self.overrides,
            slots.host.clone(),
            self.plugins.iter().map(AsRef::as_ref),
        )
    }
}

impl std::fmt::Debug for AppCapabilities {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppCapabilities")
            .field("overrides", &self.overrides)
            .field("plugins", &self.plugins.len())
            .finish()
    }
}

/// The registry a run with no override and no plugin has.
pub(crate) fn built_in_registry(slots: &CapabilitySlots) -> CapabilityRegistry {
    built_ins(slots)
        .compose(CapabilityRegistrar::new(), slots.host.clone(), [])
        .expect("BUG: the built-in providers name each capability once")
}

/// The providers this crate ships, in the runner's
/// [window system](super::runner::window_system).
fn built_ins(slots: &CapabilitySlots) -> BuiltIns {
    let built_ins = BuiltIns::new(
        super::runner::window_system(),
        PlatformClipboard {
            slot: Rc::clone(&slots.clipboard),
        },
        HostBackground {
            slot: Rc::clone(&slots.execution),
        },
        HostStorageProvider {
            slot: slots.storage.clone(),
        },
        super::asset_host::HostAssets {
            slot: slots.assets.clone(),
        },
    )
    .primary_selection(PlatformPrimarySelection {
        slot: Rc::clone(&slots.primary_selection),
    });
    #[cfg(feature = "http")]
    let built_ins = built_ins.http(super::http_host::HostHttp::new(
        Rc::clone(&slots.execution),
        #[cfg(not(target_arch = "wasm32"))]
        Rc::clone(&slots.kept_answers),
    ));
    // The escape hatch from a widget: its window as the core host hands it out.
    #[cfg(feature = "native")]
    let built_ins = built_ins.host_specific::<super::native_window::NativeWindowCapability>(
        super::native_window::provide,
    );
    built_ins
}

/// The built-in clipboard: the owner platform's, while one is installed.
struct PlatformClipboard {
    slot: ClipboardSlot,
}

impl CapabilityProvider<ClipboardCapability> for PlatformClipboard {
    fn provide(&self, ctx: &ProviderContext<'_>) -> Result<ClipboardHandle, Unsupported> {
        let expiries = self.slot.borrow().clone().ok_or_else(|| {
            // Between loops: no owner platform is installed.
            Unsupported::of::<ClipboardCapability>(UnsupportedReason::Unavailable)
        })?;
        Ok(ClipboardHandle::new(
            NativeBackend {
                expiries,
                completions: ctx.completions().clone(),
            },
            ctx,
        ))
    }
}

/// A handle's view of the host's clipboard: an expiring write owes the loop
/// its clear (ADR-0363), answered through the handle's UI runtime.
struct NativeBackend {
    expiries: Rc<ClipboardExpiries>,
    completions: CompletionSource,
}

impl ClipboardBackend for NativeBackend {
    fn read_text(&self, answer: Resolver<ClipboardRead>) {
        self.expiries.native().read_text(answer);
    }

    fn read(
        &self,
        ask: ClipboardAsk,
        answer: Resolver<ClipboardPayloadRead>,
        _completions: &CompletionSource,
    ) {
        self.expiries.native().read(ask, answer);
    }

    fn write(&self, write: ClipboardWrite, answer: Resolver<ClipboardWritten>) {
        self.expiries.wrote(&write, &self.completions);
        self.expiries.native().write(write, answer);
    }

    fn concealment(&self) -> Concealment {
        self.expiries.native().concealment()
    }

    fn expiry_clearing(&self) -> ExpiryClearing {
        self.expiries.native().expiry_clearing()
    }
}

/// The slot the owner platform's primary selection is installed in for a
/// loop's life, with the claims made over it; empty between loops and
/// where the platform has none.
pub(crate) type PrimarySelectionSlot = Rc<RefCell<Option<NativePrimary>>>;

/// The owner platform's primary selection and the claims every handle over
/// it shares, so a claim from one widget makes another's stale.
#[derive(Clone)]
pub(crate) struct NativePrimary {
    native: Rc<dyn NativePrimarySelection>,
    claims: Rc<RefCell<PrimaryClaims>>,
}

impl NativePrimary {
    pub(crate) fn new(native: Rc<dyn NativePrimarySelection>) -> Self {
        Self {
            native,
            claims: Rc::default(),
        }
    }
}

/// The slots the built-in providers read the owner platform from.
#[derive(Clone, Default)]
pub(crate) struct CapabilitySlots {
    pub(crate) storage: StorageSlot,
    pub(crate) assets: super::asset_host::AssetSlot,
    pub(crate) execution: ExecutionSlot,
    #[cfg(all(feature = "http", not(target_arch = "wasm32")))]
    pub(crate) kept_answers: super::http_host::KeptAnswersSlot,
    pub(crate) clipboard: ClipboardSlot,
    pub(crate) primary_selection: PrimarySelectionSlot,
    /// What the installed platform offers providers beyond the window.
    pub(crate) host: flui_platform::capability::HostBridge,
}

/// The built-in primary selection: the owner platform's, on the platforms
/// that have one ([`BuiltIns::primary_selection`]). Elsewhere nothing
/// registers it, and an acquisition is refused as not registered.
struct PlatformPrimarySelection {
    slot: PrimarySelectionSlot,
}

impl CapabilityProvider<PrimarySelectionCapability> for PlatformPrimarySelection {
    fn provide(&self, ctx: &ProviderContext<'_>) -> Result<PrimarySelectionHandle, Unsupported> {
        let native = self.slot.borrow().clone().ok_or_else(|| {
            // Between loops, or a host of this platform without one (a
            // compositor without the protocol).
            Unsupported::of::<PrimarySelectionCapability>(UnsupportedReason::Unavailable)
        })?;
        Ok(PrimarySelectionHandle::new(native, ctx))
    }
}

impl PrimarySelectionBackend for NativePrimary {
    /// The host's offer holds a second reference to `text`; the claims keep
    /// theirs until the handle takes it back, so the host letting its offer
    /// go never runs the captures' `Drop`.
    fn claim(
        &self,
        text: Rc<dyn SelectionText>,
    ) -> (PrimaryClaimId, Option<Rc<dyn SelectionText>>) {
        let offered = Rc::clone(&text);
        let (id, replaced) = self.claims.borrow_mut().claim(text);
        if self.claims.borrow().is_current(id) {
            self.native.offer(Rc::new(move || offered.text()));
        }
        (id, replaced)
    }

    fn release(&self, claim: PrimaryClaimId) -> Option<Rc<dyn SelectionText>> {
        let released = self.claims.borrow_mut().release(claim);
        if released.is_some() {
            // A no-op once another client selected: the host owns nothing.
            self.native.withdraw();
        }
        released
    }

    /// A claim another client's selection ended stays in the claims until
    /// its handle releases it, which hands its captures back to be dropped
    /// there.
    fn is_current(&self, claim: PrimaryClaimId) -> bool {
        self.native.owns() && self.claims.borrow().is_current(claim)
    }

    fn read_text(&self, answer: Resolver<ClipboardRead>) {
        self.native.read_text(answer);
    }
}

/// The host's byte storage for a loop's life, or why its widgets have none:
/// [`NotRegistered`](UnsupportedReason::NotRegistered) until a run installs
/// its storage and when it has no data directory to name,
/// [`NotOnThisPlatform`](UnsupportedReason::NotOnThisPlatform) when the
/// platform has no data root.
#[derive(Clone)]
pub(crate) struct StorageSlot {
    storage: Rc<RefCell<RunStorage>>,
    /// Whether this run has said why a widget got no storage.
    explained: Rc<Cell<bool>>,
}

impl Default for StorageSlot {
    fn default() -> Self {
        Self {
            storage: Rc::new(RefCell::new(RunStorage::NONE)),
            explained: Rc::new(Cell::new(false)),
        }
    }
}

/// The run's storage, and the one store every widget of the run is handed.
///
/// Widgets share one store, not one apiece: the flush registry keys a value
/// by its store's address, so a store per acquisition would make every
/// reopened document a new value, its committed write a new entry, and two
/// documents of one name two values free to write at once.
struct RunStorage {
    /// The host's own, where the engine keeps its pipelines' compiled code. A
    /// run without a directory of its own may have one that its widgets do not
    /// reach.
    host: Option<Arc<dyn Storage>>,
    widgets: Result<Arc<dyn Storage>, Unsupported>,
}

impl RunStorage {
    const NONE: Self = Self {
        host: None,
        widgets: Err(Unsupported::of::<StorageCapability>(
            UnsupportedReason::NotRegistered,
        )),
    };
}

impl StorageSlot {
    /// Install the run's storage, the host's and the widgets'.
    pub(crate) fn install(&self, host: Arc<dyn Storage>) {
        self.replace(RunStorage {
            widgets: Ok(widget_storage(&host)),
            host: Some(host),
        });
    }

    /// Install `host`, if there is any, for the engine alone; `refusal` is what a
    /// widget that asks for storage hears.
    pub(crate) fn refuse(&self, refusal: Unsupported, host: Option<Arc<dyn Storage>>) {
        self.replace(RunStorage {
            host,
            widgets: Err(refusal),
        });
    }

    fn replace(&self, storage: RunStorage) {
        let replaced = self.storage.replace(storage);
        self.explained.set(false);
        drop(replaced);
    }

    /// The host's own storage, when the run has one.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn host(&self) -> Option<Arc<dyn Storage>> {
        self.storage.borrow().host.clone()
    }

    /// The store widgets reach, one for the run, or why the run has none.
    fn widget_storage(&self) -> Result<Arc<dyn Storage>, Unsupported> {
        self.storage.borrow().widgets.clone()
    }

    /// Release the run's storage at loop exit, leaving none installed.
    #[cfg_attr(
        all(target_arch = "wasm32", not(test)),
        expect(
            dead_code,
            reason = "the owner host's clear guard releases the storage, and the web host has none"
        )
    )]
    pub(crate) fn take(&self) -> Option<Arc<dyn Storage>> {
        self.storage.replace(RunStorage::NONE).host
    }
}

/// The built-in storage: the host's, under the run's data directory.
struct HostStorageProvider {
    slot: StorageSlot,
}

impl CapabilityProvider<StorageCapability> for HostStorageProvider {
    fn provide(&self, _ctx: &ProviderContext<'_>) -> Result<StorageHandle, Unsupported> {
        let refusal = match self.slot.widget_storage() {
            Ok(storage) => return Ok(StorageHandle::new(storage)),
            Err(refusal) => refusal,
        };
        // The first widget refused for want of a directory says how to name
        // one, once a run; a debug build only, since a release build that
        // keeps nothing is the author's choice.
        if cfg!(debug_assertions)
            && refusal.reason == UnsupportedReason::NotRegistered
            && !self.slot.explained.replace(true)
        {
            tracing::warn!(
                "a widget asked for storage, but the application has no identifier: set \
                 `AppIdentity::with_app_id` (`flui build` does from flui.toml) or \
                 `AppConfig::storage_dir`"
            );
        }
        Err(refusal)
    }
}

/// The host's storage as widgets reach it: every name but the engine's
/// pipeline cache, [`flui_engine::PIPELINE_CACHE`], which the driver reads
/// back as it was stored (on Direct3D 12 as the code of shaders) and so only
/// the engine may write.
#[cfg(not(target_arch = "wasm32"))]
fn widget_storage(storage: &Arc<dyn Storage>) -> Arc<dyn Storage> {
    Arc::new(WidgetStorage(Arc::clone(storage)))
}

/// The web keeps no pipeline cache.
#[cfg(target_arch = "wasm32")]
fn widget_storage(storage: &Arc<dyn Storage>) -> Arc<dyn Storage> {
    Arc::clone(storage)
}

/// A storage that refuses [`flui_engine::PIPELINE_CACHE`] and forwards every
/// other name.
#[cfg(not(target_arch = "wasm32"))]
struct WidgetStorage(Arc<dyn Storage>);

#[cfg(not(target_arch = "wasm32"))]
impl WidgetStorage {
    /// The answer to any request for the engine's name.
    fn refused<T: Send + 'static>() -> flui_platform::StorageFuture<T> {
        Box::pin(std::future::ready(Err(
            flui_platform::StorageError::Inaccessible {
                kind: std::io::ErrorKind::PermissionDenied,
            },
        )))
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Storage for WidgetStorage {
    fn read(
        &self,
        name: &flui_platform::StorageName,
        limit: u64,
    ) -> flui_platform::StorageFuture<flui_platform::StoredValue> {
        if *name == flui_engine::PIPELINE_CACHE {
            return Self::refused();
        }
        self.0.read(name, limit)
    }

    fn publish(
        &self,
        name: &flui_platform::StorageName,
        bytes: Vec<u8>,
        mode: flui_platform::WriteMode,
    ) -> flui_platform::StorageFuture<flui_platform::StoredVersion> {
        if *name == flui_engine::PIPELINE_CACHE {
            return Self::refused();
        }
        self.0.publish(name, bytes, mode)
    }

    fn copy_aside(
        &self,
        name: &flui_platform::StorageName,
    ) -> flui_platform::StorageFuture<flui_platform::CopiedAside> {
        if *name == flui_engine::PIPELINE_CACHE {
            return Self::refused();
        }
        self.0.copy_aside(name)
    }
}

/// The slot the run's execution services are reachable through once the
/// host resolves them; held weakly, so a handle never keeps them alive past
/// the loop's shutdown.
pub(crate) type ExecutionSlot = Rc<RefCell<Option<Weak<ExecutionServices>>>>;

/// The built-in background lanes: the run's execution services, inside
/// their admission windows and shutdown.
struct HostBackground {
    slot: ExecutionSlot,
}

impl CapabilityProvider<BackgroundCapability> for HostBackground {
    fn provide(&self, ctx: &ProviderContext<'_>) -> Result<Background, Unsupported> {
        let services = self.slot.borrow().clone().ok_or_else(|| {
            // Before the host installs a UI runtime it has no lanes.
            Unsupported::of::<BackgroundCapability>(UnsupportedReason::Unavailable)
        })?;
        Ok(Background::new(
            Arc::new(LoopExecutor(services)),
            ctx.completions().clone(),
        ))
    }
}

/// The run's execution services, refusing as shut down once they are gone.
struct LoopExecutor(Weak<ExecutionServices>);

impl Executor for LoopExecutor {
    fn spawn_compute(&self, job: ComputeJob) -> Result<(), SpawnError> {
        self.0
            .upgrade()
            .ok_or(SpawnError::ShuttingDown)?
            .spawn_compute(job)
    }

    fn spawn_io(&self, future: IoFuture) -> Result<(), SpawnError> {
        self.0
            .upgrade()
            .ok_or(SpawnError::ShuttingDown)?
            .spawn_io(future)
    }

    fn room(&self, lane: Lane) -> RoomFuture {
        match self.0.upgrade() {
            Some(services) => services.room(lane),
            None => RoomFuture::ready(Err(SpawnError::ShuttingDown)),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    /// What the adapter offered the host.
    type Offered = Rc<dyn Fn() -> Option<String>>;

    /// A host's primary selection that records what the adapter asks of it.
    #[derive(Default)]
    struct Recorded {
        offered: RefCell<Option<Offered>>,
        withdrawn: Cell<u32>,
    }

    impl NativePrimarySelection for Recorded {
        fn offer(&self, text: Rc<dyn Fn() -> Option<String>>) {
            self.offered.replace(Some(text));
        }

        /// Counts only a withdrawal of a selection the host still holds, as
        /// the trait says a withdrawal after another client selected does
        /// nothing.
        fn withdraw(&self) {
            if self.offered.replace(None).is_some() {
                self.withdrawn.set(self.withdrawn.get() + 1);
            }
        }

        fn owns(&self) -> bool {
            self.offered.borrow().is_some()
        }

        fn read_text(&self, answer: Resolver<ClipboardRead>) {
            drop(answer);
        }
    }

    impl Recorded {
        /// Another client selects.
        fn lose(&self) {
            self.offered.replace(None);
        }

        fn text(&self) -> Option<String> {
            let offered = self.offered.borrow().clone();
            offered.and_then(|text| text())
        }
    }

    /// Two widgets' claims over one host selection: the newer makes the
    /// older stale, a stale claim's release withdraws nothing, another
    /// client selecting ends both, and the text is asked only when read.
    #[test]
    fn claims_over_one_host_selection_share_their_currency() {
        let native = Rc::new(Recorded::default());
        let primary = NativePrimary::new(Rc::clone(&native) as Rc<dyn NativePrimarySelection>);
        let asked = Rc::new(Cell::new(0));
        let (first, _) = primary.claim(Rc::new({
            let asked = Rc::clone(&asked);
            move || {
                asked.set(asked.get() + 1);
                Some("first".to_owned())
            }
        }));
        assert_eq!(asked.get(), 0, "a claim copies nothing");
        assert_eq!(native.text().as_deref(), Some("first"));
        assert_eq!(asked.get(), 1);

        let (second, replaced) = primary.claim(Rc::new(|| Some("second".to_owned())));
        assert_eq!(
            replaced.and_then(|text| text.text()).as_deref(),
            Some("first"),
            "the replaced claim's text comes back to the handle"
        );
        assert!(!primary.is_current(first));
        assert!(primary.release(first).is_none());
        assert_eq!(native.withdrawn.get(), 0, "a stale claim withdraws nothing");
        assert!(primary.is_current(second));

        native.lose();
        assert!(!primary.is_current(second), "another client selected");
        assert_eq!(
            primary
                .release(second)
                .and_then(|text| text.text())
                .as_deref(),
            Some("second"),
            "a lost claim's text comes back at its release, not when it is lost"
        );
        let (third, _) = primary.claim(Rc::new(|| Some("third".to_owned())));
        assert!(primary.is_current(third));
        assert!(primary.release(third).is_some());
        assert_eq!(
            native.withdrawn.get(),
            1,
            "the current claim's release withdraws"
        );
        assert!(!native.owns());
    }

    /// The built-in lanes run work while the run's services live, and refuse
    /// as shut down once they are gone, without keeping them alive.
    #[test]
    fn the_loop_executor_refuses_once_the_services_are_gone() {
        use std::sync::atomic::{AtomicBool, Ordering};

        let executors = flui_runtime::execution::DeterministicExecutors::new();
        let services = Arc::new(ExecutionServices::with_host(executors.host_executors()));
        let executor = LoopExecutor(Arc::downgrade(&services));
        let ran = Arc::new(AtomicBool::new(false));
        let job_ran = Arc::clone(&ran);
        executor
            .spawn_compute(Box::new(move || job_ran.store(true, Ordering::SeqCst)))
            .expect("live services admit the job");
        let _ = executors.run_until_idle();
        assert!(ran.load(Ordering::SeqCst));

        drop(services);
        assert_eq!(
            executor.spawn_compute(Box::new(|| {})),
            Err(SpawnError::ShuttingDown)
        );
        assert_eq!(
            executor.spawn_io(Box::pin(async {})),
            Err(SpawnError::ShuttingDown)
        );
    }

    /// Every widget of a run is handed the same store, so the flush registry
    /// sees one value per stored name however often a document reopens, and a
    /// new run's storage is a new store.
    #[test]
    fn a_run_hands_every_widget_one_store() {
        let slot = StorageSlot::default();
        assert!(
            slot.widget_storage().is_err(),
            "no storage before a run installs one"
        );
        let host: Arc<dyn Storage> = Arc::new(flui_platform::testing::MemoryStorage::new());
        slot.install(Arc::clone(&host));
        let first = slot.widget_storage().expect("the run's store");
        let second = slot.widget_storage().expect("the run's store");
        assert!(
            Arc::ptr_eq(&first, &second),
            "one store for every acquisition"
        );
        #[cfg(not(target_arch = "wasm32"))]
        assert!(
            slot.host()
                .is_some_and(|current| Arc::ptr_eq(&current, &host)),
            "the host keeps the storage it installed"
        );

        slot.install(Arc::new(flui_platform::testing::MemoryStorage::new()));
        let next = slot.widget_storage().expect("the next run's store");
        assert!(!Arc::ptr_eq(&first, &next), "a new run is a new store");

        assert!(slot.take().is_some());
        assert!(
            slot.widget_storage().is_err(),
            "no store once the run releases it"
        );
    }

    /// A storage kept for the engine alone is the host's and no widget's: each hears the refusal it was
    /// installed with, and the run before leaves neither.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_storage_for_the_engine_alone_reaches_no_widget() {
        let slot = StorageSlot::default();
        slot.install(Arc::new(flui_platform::testing::MemoryStorage::new()));
        let engines: Arc<dyn Storage> = Arc::new(flui_platform::testing::MemoryStorage::new());
        let refused = Unsupported::of::<flui_view::persist::StorageCapability>(
            UnsupportedReason::NotRegistered,
        );
        slot.refuse(refused, Some(Arc::clone(&engines)));
        assert_eq!(slot.widget_storage().err(), Some(refused));
        assert!(
            slot.host()
                .is_some_and(|current| Arc::ptr_eq(&current, &engines))
        );
        slot.refuse(refused, None);
        assert!(slot.host().is_none(), "the run before leaves no storage");
    }
}
