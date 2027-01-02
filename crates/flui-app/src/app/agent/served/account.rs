//! What the driver agent answers of the application: the hello's description, which `app.build`
//! repeats, and the configuration `app.config` answers (ADR-0403 §6).

use std::sync::Arc;

use flui_animation::MotionOverride;
use flui_foundation::sync::CrossThreadMutex;
use flui_platform::{SystemControls, WindowExtent, WindowFrame, WindowMode};
use flui_protocol::app as wire;
use flui_protocol::geometry::LogicalSize;
use flui_protocol::native_recording::{
    SystemControls as WireControls, WindowFrame as WireFrame, WindowMode as WireMode,
};
use flui_protocol::session::AppDescription;
use flui_runtime::agent::Service;

use crate::AppConfig;
use crate::app::config::DiagnosticsProfile;
use crate::app::runner::storage_dir;
use crate::app::runtime::ExitPolicy;

/// An application as the agent answers for it, read from the configuration it is composed with.
#[derive(Debug, Clone)]
pub(super) struct ServedApplication {
    pub(super) app: AppDescription,
    /// `None` where a value it holds has no name on the wire: a reading that named another would
    /// be false, so `app.config` is refused instead.
    pub(super) config: Option<wire::AppConfigReading>,
}

impl ServedApplication {
    /// The application `config` composes.
    pub(super) fn of(config: &AppConfig) -> Self {
        Self {
            app: describe(config),
            config: read(config),
        }
    }
}

/// The served agent's account of the application, which the loop keeps to replace it at a
/// development restart: the agent outlives the application it was launched with (ADR-0393 §4).
#[derive(Debug, Clone)]
pub(crate) struct AppAccount {
    state: Arc<CrossThreadMutex<State>>,
}

#[derive(Debug)]
struct State {
    served_application: ServedApplication,
    /// The service that answers from it, while the agent is attached.
    service: Option<Service>,
}

impl AppAccount {
    pub(super) fn new(served_application: ServedApplication) -> Self {
        Self {
            state: Arc::new(CrossThreadMutex::new(State {
                served_application,
                service: None,
            })),
        }
    }

    /// The application as it stands, for the service being made.
    pub(super) fn served_application(&self) -> ServedApplication {
        self.state.lock().served_application.clone()
    }

    /// Answer through `service` from now on; `None` ends that.
    pub(super) fn answer_through(&self, service: Option<Service>) {
        let displaced = std::mem::replace(&mut self.state.lock().service, service);
        // The last clone of a service ends its conversations: outside the lock.
        drop(displaced);
    }

    /// Reads the application `config` composes, which the agent answers for once it
    /// [takes over](LaterAccount::take_over). Only the desktop loop composes a second application.
    #[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
    pub(crate) fn later(&self, config: &AppConfig) -> LaterAccount {
        LaterAccount {
            account: self.clone(),
            served_application: ServedApplication::of(config),
        }
    }
}

/// The application a development restart composes, until the restart has succeeded: one that fails
/// drops it, and the agent goes on answering for the earlier one.
#[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
#[derive(Debug)]
pub(crate) struct LaterAccount {
    account: AppAccount,
    served_application: ServedApplication,
}

#[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
impl LaterAccount {
    /// Makes this the application the agent answers for, to the clients it already talks to as well.
    pub(crate) fn take_over(self) {
        let service = {
            let mut state = self.account.state.lock();
            state.served_application = self.served_application.clone();
            state.service.clone()
        };
        if let Some(service) = service {
            service.describe(self.served_application.app, self.served_application.config);
        }
    }
}

/// The build of the application `config` composes: its title and identifier, the system it runs
/// on and, where it has one, its process.
fn describe(config: &AppConfig) -> AppDescription {
    #[cfg(target_arch = "wasm32")]
    // A page has no process ID to give.
    let app = AppDescription::new(&config.title, "web");
    #[cfg(not(target_arch = "wasm32"))]
    let app = AppDescription::new(&config.title, std::env::consts::OS).with_pid(std::process::id());
    let app = app.with_build(std::env::consts::ARCH, cfg!(debug_assertions));
    match config.application_identity.app_id() {
        Some(id) => app.with_id(id.as_str()),
        None => app,
    }
}

/// What `config` says, taken apart field by field: a field added to [`AppConfig`] does not
/// compile here until the reading states it or it is left out below by name. `None` where a value
/// has no name on the wire.
fn read(config: &AppConfig) -> Option<wire::AppConfigReading> {
    let AppConfig {
        diagnostics_profile,
        motion_override,
        title,
        size,
        min_size,
        max_size,
        mode,
        resizable,
        frame,
        show_performance_overlay,
        dev_reload,
        dev_scene,
        dev_agent,
        dev_tree_observer,
        exit_policy,
        frame_failure_handler,
        input_tap,
        error_view_builder,
        close_request_handler,
        storage_dir: named_dir,
        placement,
        // `app.build` answers its identifier.
        application_identity: _,
        // The renderer's and the host's own settings, which have no wire type.
        icon: _,
        position: _,
        excluded_from_capture: _,
        window_material: _,
        os_options: _,
        debug_overlays: _,
        frame_latency: _,
        swap_mode: _,
        input_latency: _,
        pointer_resampling: _,
        surface_color: _,
        background: _,
        frame_failure_detail: _,
        memory_budget: _,
        #[cfg(all(feature = "http", not(target_arch = "wasm32")))]
            kept_answers_limit: _,
        // The application's own code and data, which the reading does not count either.
        executors: _,
        #[cfg(not(target_arch = "wasm32"))]
            services: _,
        memory_reclaimers: _,
        fragment_programs: _,
    } = config;

    let window = wire::WindowDefaults::new(title, logical(*size))
        .limits(min_size.map(logical), max_size.map(logical))
        .mode(window_mode(*mode)?)
        .resizable(*resizable)
        .frame(window_frame(*frame)?);
    let dir = match (named_dir, storage_dir(config)) {
        (Some(_), _) => wire::StorageDir::Custom,
        (None, Some(_)) => wire::StorageDir::Default,
        (None, None) => wire::StorageDir::None,
    };
    let installed = [
        (dev_reload.is_some(), wire::InstalledHook::DevReload),
        (dev_scene.is_some(), wire::InstalledHook::DevScene),
        (dev_agent.is_some(), wire::InstalledHook::DevAgent),
        (
            dev_tree_observer.is_some(),
            wire::InstalledHook::DevTreeObserver,
        ),
        (
            frame_failure_handler.is_some(),
            wire::InstalledHook::FrameFailureHandler,
        ),
        (input_tap.is_some(), wire::InstalledHook::InputTap),
        (
            error_view_builder.is_some(),
            wire::InstalledHook::ErrorViewBuilder,
        ),
        (
            close_request_handler.is_some(),
            wire::InstalledHook::CloseRequestHandler,
        ),
    ]
    .into_iter()
    .filter_map(|(is_installed, hook)| is_installed.then_some(hook))
    .collect();

    let motion = match motion_override {
        MotionOverride::FollowSystem => wire::MotionOverride::FollowSystem,
        MotionOverride::Reduce => wire::MotionOverride::Reduce,
        MotionOverride::Full => wire::MotionOverride::Full,
        _ => return None,
    };
    let reading = wire::AppConfigReading::new(
        window,
        match diagnostics_profile {
            DiagnosticsProfile::Development => wire::DiagnosticsProfile::Development,
            DiagnosticsProfile::Production => wire::DiagnosticsProfile::Production,
        },
        match exit_policy {
            ExitPolicy::OnLastWindowClosed => wire::ExitPolicy::OnLastWindowClosed,
            ExitPolicy::ExplicitQuit => wire::ExitPolicy::ExplicitQuit,
        },
    )
    .motion_override(motion)
    .performance_overlay(*show_performance_overlay)
    .storage(wire::StorageReading::new(dir).placement(placement.is_some()))
    .installed(installed);
    Some(reading)
}

fn logical(extent: WindowExtent) -> LogicalSize {
    LogicalSize::new(extent.width(), extent.height())
}

fn window_mode(mode: WindowMode) -> Option<WireMode> {
    Some(match mode {
        WindowMode::Normal => WireMode::Normal,
        WindowMode::Minimized => WireMode::Minimized,
        WindowMode::Maximized => WireMode::Maximized,
        WindowMode::Fullscreen => WireMode::Fullscreen,
        _ => return None,
    })
}

fn window_frame(frame: WindowFrame) -> Option<WireFrame> {
    Some(match frame {
        WindowFrame::System => WireFrame::System,
        WindowFrame::AppTitleBar(bar) => WireFrame::AppTitleBar {
            system_controls: match bar.system_controls() {
                SystemControls::Shown => WireControls::Shown,
                SystemControls::Offset(offset) => {
                    WireControls::Offset([offset.along(), offset.down()])
                }
                SystemControls::Hidden => WireControls::Hidden,
                _ => return None,
            },
        },
        WindowFrame::None => WireFrame::None,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use flui_platform::{AppDataDir, StorageName};
    use flui_protocol::app::{InstalledHook, StorageDir};
    use flui_view::dev_agent::{AgentWindow, DevAgentHook};

    use super::ServedApplication;
    use crate::AppConfig;

    fn reading(config: &AppConfig) -> flui_protocol::app::AppConfigReading {
        ServedApplication::of(config)
            .config
            .expect("every value of it has a name on the wire")
    }

    /// A directory the application named is answered as named, never by its name; one that only
    /// its identifier gives is the platform's.
    #[test]
    fn a_configured_storage_directory_is_answered_as_custom() {
        let named = AppConfig::new()
            .storage_dir(AppDataDir::try_new("ledger-of-alice").expect("a directory name"))
            .restore_placement(StorageName::from_static("main-window"));
        let storage = reading(&named).storage;
        assert_eq!((storage.dir, storage.placement), (StorageDir::Custom, true));
        let spelled = serde_json::to_string(&reading(&named)).expect("it is JSON");
        assert!(
            !spelled.contains("alice") && !spelled.contains("main-window"),
            "{spelled}"
        );

        let id = crate::AppId::try_new("dev.flui.ledger").expect("an identifier");
        let identified = AppConfig::new().application_identity(
            crate::AppIdentity::try_new("Ledger")
                .expect("a display name")
                .with_app_id(id),
        );
        let served_application = ServedApplication::of(&identified);
        assert_eq!(
            served_application.app.id.as_deref(),
            Some("dev.flui.ledger")
        );
        assert_eq!(reading(&identified).storage.dir, StorageDir::Default);
    }

    struct Tool;

    struct NoScene;

    impl flui_view::dev_reload::DevSceneHook for NoScene {
        #[expect(unsafe_code, reason = "implements `scene_frame`, an `unsafe fn`")]
        unsafe fn scene_frame(
            &mut self,
            _width: f64,
            _height: f64,
            _render: &mut dyn FnMut(&flui_layer::Scene, bool) -> bool,
        ) -> bool {
            false
        }
    }

    impl DevAgentHook for Tool {
        fn attach(&mut self) -> bool {
            false
        }
        fn window_opened(&mut self, _window: AgentWindow) {}
    }

    /// Each hook is named when it is installed and only then.
    #[test]
    fn a_configuration_names_the_hooks_it_installed_and_no_other() {
        assert_eq!(reading(&AppConfig::new()).installed, []);
        let with_three = AppConfig::new()
            .error_view_builder(|_| unreachable!("no view fails here"))
            .dev_agent(Tool)
            .dev_scene(|| NoScene);
        assert_eq!(
            reading(&with_three).installed,
            [
                InstalledHook::DevScene,
                InstalledHook::DevAgent,
                InstalledHook::ErrorViewBuilder
            ]
        );
    }
}
