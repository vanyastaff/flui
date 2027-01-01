//! Public Linux owner acceptance. Run inside dbus-run-session and xvfb-run.
//!
//! `xvfb-run -a cargo run -p flui-native --test linux_preferences` runs it on the native X11
//! host.

#[expect(
    clippy::disallowed_types,
    reason = "zbus's `interface` expansion builds its property maps with std `HashMap`"
)]
pub mod linux {
    use flui_native::{Platform, PlatformProxy, X11Platform};
    use flui_platform::{Brightness, MotionPreference};
    use std::rc::{Rc, Weak};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicU32, Ordering},
    };

    const APPEARANCE: &str = "org.freedesktop.appearance";
    const GNOME: &str = "org.gnome.desktop.interface";
    const GNOME_A11Y: &str = "org.gnome.desktop.a11y.interface";
    const GNOME_MOUSE: &str = "org.gnome.desktop.peripherals.mouse";
    /// The group `KDE` of Plasma's `kdeglobals`.
    const KDE: &str = "org.kde.kdeglobals.KDE";

    /// `written` as Plasma's portal gives it: the text of the file.
    fn text(written: &str) -> zbus::OwnedVariant {
        zbus::OwnedVariant::try_from(zbus::Variant::from(written))
            .expect("a text is an owned value")
    }

    /// What a portal's `ReadAll` answers: the settings of each namespace.
    type Answer = std::collections::HashMap<String, Keys>;
    type Keys = std::collections::HashMap<String, zbus::OwnedVariant>;

    /// The answer to a read of `namespaces` by a portal that has `settings`.
    fn answer(
        namespaces: &[String],
        settings: impl IntoIterator<Item = (&'static str, &'static str, zbus::OwnedVariant)>,
    ) -> Answer {
        let mut answer = Answer::new();
        for (namespace, key, value) in settings {
            if namespaces.iter().any(|asked| asked == namespace) {
                answer
                    .entry(namespace.to_owned())
                    .or_default()
                    .insert(key.to_owned(), value);
            }
        }
        answer
    }

    #[derive(Debug, zbus::DBusError)]
    #[zbus(prefix = "org.freedesktop.portal.Error")]
    enum SettingsError {
        Failed(String),
    }

    struct State {
        value: AtomicU32,
        /// The portal's `color-scheme`: 1 prefers dark, 2 prefers light.
        scheme: AtomicU32,
        failing: AtomicBool,
        failed: tokio::sync::Notify,
    }

    struct Settings {
        state: Arc<State>,
        gnome: bool,
        absent: bool,
    }

    #[zbus::interface(name = "org.freedesktop.portal.Settings")]
    impl Settings {
        fn read_all(&self, namespaces: Vec<String>) -> Result<Answer, SettingsError> {
            if self.state.failing.load(Ordering::SeqCst) {
                self.state.failed.notify_one();
                return Err(SettingsError::Failed("temporary backend failure".into()));
            }
            let value = self.state.value.load(Ordering::SeqCst);
            let settings = if self.absent {
                Vec::new()
            } else if self.gnome {
                vec![(GNOME, "enable-animations", (value != 1).into())]
            } else {
                vec![
                    (APPEARANCE, "reduced-motion", value.into()),
                    (
                        APPEARANCE,
                        "color-scheme",
                        self.state.scheme.load(Ordering::SeqCst).into(),
                    ),
                ]
            };
            Ok(answer(&namespaces, settings))
        }
    }

    /// The answers of a portal's backends, one after another as
    /// `xdg-desktop-portal` lists them: a namespace two of them have is there
    /// twice, which no map can hold.
    struct Backends(Vec<Answer>);

    impl zbus::Type for Backends {
        const SIGNATURE: &'static zbus::Signature = Answer::SIGNATURE;
    }

    impl serde::Serialize for Backends {
        fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            serializer.collect_map(self.0.iter().flatten())
        }
    }

    /// A portal with two backends. The preferred one has high contrast and no
    /// motion setting; the other has reduced motion and normal contrast.
    struct TwoBackends;

    #[zbus::interface(name = "org.freedesktop.portal.Settings")]
    impl TwoBackends {
        #[expect(
            clippy::unused_self,
            reason = "a method the interface serves takes the served object"
        )]
        fn read_all(&self, namespaces: Vec<String>) -> Backends {
            Backends(vec![
                answer(&namespaces, [(APPEARANCE, "contrast", 1u32.into())]),
                answer(
                    &namespaces,
                    [
                        (APPEARANCE, "contrast", 0u32.into()),
                        (APPEARANCE, "reduced-motion", 1u32.into()),
                    ],
                ),
            ])
        }
    }

    pub const CASES: &[&str] = &[
        "reduce",
        "full",
        "unknown-number",
        "gnome",
        "live",
        "recovery",
        "restart",
        "second-backend",
        "theme",
        "unsupported",
        "no-service",
        "late-proxy",
        "color-scheme",
        "contrast",
        "gnome-contrast",
        "text-scale",
        "text-scale-out-of-range",
        "quiet-without-keys",
        "quiet-without-portal",
        "late-backend",
        "accent-color",
        "overlay-scrolling",
        "double-click",
        "kde-double-click",
        "accent-withdrawn",
        "power-saver",
        "power-profile-unanswered",
    ];

    /// The X11 platform on the harness's X server, shared as `run_shared` takes it.
    fn x11_platform() -> Rc<X11Platform> {
        Rc::new(X11Platform::try_new().expect("the X11 platform on the harness's X server"))
    }

    /// The preferences the owner thread's platform observes now: the wake
    /// callback, owner-local, holds the platform weakly.
    fn owner_preferences(platform: &Weak<X11Platform>) -> flui_platform::SystemPreferences {
        let platform = platform
            .upgrade()
            .expect("the wake runs while its platform lives");
        platform.preferences().expect("live owner observation")
    }

    /// The parent runs each case with `LANG=fr_CA.UTF-8` and `LANGUAGE=fr_CA:en`.
    fn assert_environment_languages(preferences: &flui_platform::SystemPreferences) {
        assert_eq!(
            preferences.locales().map(|locales| locales
                .iter()
                .map(flui_platform::Locale::to_language_tag)
                .collect::<Vec<_>>()),
            Some(vec!["fr-CA".to_owned(), "en".to_owned()]),
            "LANGUAGE's order, read once from the environment"
        );
    }

    /// A portal answering the contrast, text-scale, accent and overlay keys:
    /// `contrast` in `org.freedesktop.appearance`, or GNOME's
    /// `high-contrast`, GNOME's `text-scaling-factor`, the appearance
    /// `accent-color` and GNOME's `overlay-scrolling` and `double-click`. Motion and color scheme
    /// are present so a refresh has nothing to retry.
    struct Values {
        gnome: bool,
        high_contrast: AtomicBool,
        /// `f64` bits.
        text_scale: std::sync::atomic::AtomicU64,
        /// Wakes whoever waits for the source to read the settings.
        scale_read: Arc<tokio::sync::Notify>,
        /// `accent-color`'s red, green and blue; out of range is unset, and
        /// `None` is a backend without the key.
        accent: flui_foundation::sync::CrossThreadMutex<Option<(f64, f64, f64)>>,
        overlay_scrolling: AtomicBool,
        /// GNOME's `double-click`, in milliseconds.
        double_click: std::sync::atomic::AtomicI32,
        /// Plasma lists its group `KDE`.
        kde: bool,
        /// It has a `DoubleClickInterval` of 650 ms there: the user changed it.
        plasma_interval: AtomicBool,
    }

    #[zbus::interface(name = "org.freedesktop.portal.Settings")]
    impl Values {
        fn read_all(&self, namespaces: Vec<String>) -> Answer {
            self.scale_read.notify_waiters();
            let high_contrast = self.high_contrast.load(Ordering::SeqCst);
            let scale = f64::from_bits(self.text_scale.load(Ordering::SeqCst));
            let accent = *self.accent.lock();
            let mut settings = vec![
                (APPEARANCE, "reduced-motion", 0u32.into()),
                (APPEARANCE, "color-scheme", 0u32.into()),
                if self.gnome {
                    (GNOME_A11Y, "high-contrast", high_contrast.into())
                } else {
                    (APPEARANCE, "contrast", u32::from(high_contrast).into())
                },
                (
                    GNOME,
                    "overlay-scrolling",
                    self.overlay_scrolling.load(Ordering::SeqCst).into(),
                ),
                (GNOME, "text-scaling-factor", scale.into()),
            ];
            let double_click = self.double_click.load(Ordering::SeqCst);
            settings.push((GNOME_MOUSE, "double-click", double_click.into()));
            if self.kde {
                settings.push((KDE, "LookAndFeelPackage", text("org.kde.breeze.desktop")));
                if self.plasma_interval.load(Ordering::SeqCst) {
                    settings.push((KDE, "DoubleClickInterval", text("650")));
                }
            }
            if let Some(accent) = accent {
                let accent = zbus::OwnedVariant::try_from(zbus::Variant::from(accent))
                    .expect("an accent tuple is an owned value");
                settings.push((APPEARANCE, "accent-color", accent));
            }
            answer(&namespaces, settings)
        }
    }

    /// The portal's power profile, which it tells through another interface
    /// than its settings.
    struct PowerProfile {
        /// `None` is a portal that never answers for it.
        saves: Option<bool>,
    }

    #[zbus::interface(name = "org.freedesktop.portal.PowerProfileMonitor")]
    impl PowerProfile {
        #[zbus(property, name = "power-saver-enabled")]
        async fn power_saver_enabled(&self) -> bool {
            match self.saves {
                Some(saves) => saves,
                None => std::future::pending().await,
            }
        }
    }

    /// The value a case changes live, before and after.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Value {
        Contrast(bool),
        /// `None` is no accepted observation.
        TextScale(Option<f64>),
        /// `None` is no accent.
        Accent(Option<flui_platform::SrgbColor>),
        ScrollBars(flui_platform::ScrollBarVisibility),
        DoubleClick(std::time::Duration),
        EnergySaver(bool),
    }

    impl Value {
        fn observed(self, preferences: &flui_platform::SystemPreferences) -> bool {
            match self {
                Self::Contrast(value) => preferences.high_contrast() == Some(value),
                Self::TextScale(value) => preferences.text_scale() == value,
                Self::Accent(value) => preferences.accent_color() == value,
                Self::ScrollBars(value) => preferences.scroll_bars().visibility() == Some(value),
                Self::DoubleClick(value) => {
                    preferences.gestures().double_click_interval() == Some(value)
                }
                Self::EnergySaver(value) => preferences.energy_saver() == Some(value),
            }
        }
    }

    /// What a case changes the portal to, live.
    #[derive(Clone, Copy, Debug)]
    enum Change {
        Contrast(bool),
        TextScale(f64),
        /// The user unset the accent: the portal reports `(-1, -1, -1)`.
        UnsetAccent,
        OverlayScrolling(bool),
        /// In milliseconds.
        DoubleClick(u16),
        /// Another portal takes the bus name, one whose backend has no
        /// `accent-color`; no setting signal is sent.
        PortalWithoutAccent,
        /// The power profile alone changes, which no setting signal tells of.
        EnergySaver(bool),
    }

    impl Change {
        /// The observation the owner makes once the change is accepted.
        fn observation(self) -> Value {
            match self {
                Self::Contrast(high) => Value::Contrast(high),
                Self::TextScale(scale) => Value::TextScale(Some(scale)),
                Self::UnsetAccent | Self::PortalWithoutAccent => Value::Accent(None),
                Self::DoubleClick(millis) => {
                    Value::DoubleClick(std::time::Duration::from_millis(u64::from(millis)))
                }
                Self::OverlayScrolling(true) => {
                    Value::ScrollBars(flui_platform::ScrollBarVisibility::WhenScrolling)
                }
                Self::OverlayScrolling(false) => {
                    Value::ScrollBars(flui_platform::ScrollBarVisibility::Always)
                }
                Self::EnergySaver(saves) => Value::EnergySaver(saves),
            }
        }
    }

    /// The accent the accent case starts with.
    const ACCENT: (f64, f64, f64) = (0.21, 0.52, 0.89);

    async fn emit_value(
        connection: &zbus::Connection,
        namespace: &str,
        key: &str,
        value: zbus::Variant<'_>,
    ) {
        connection
            .emit_signal(
                None::<&str>,
                "/org/freedesktop/portal/desktop",
                "org.freedesktop.portal.Settings",
                "SettingChanged",
                &(namespace, key, value),
            )
            .await
            .expect("native setting change");
    }

    /// A portal value read before any window, then changed live through
    /// `SettingChanged` until the owner observes the new value. Out of range,
    /// the portal first reports a scale `SystemPreferences` refuses, before
    /// any window and again live; an owner turn that runs after the live
    /// refusal has been processed, and before the valid value exists, still
    /// sees no observation, so a source that clamped instead of refusing fails
    /// the case.
    fn run_value_case(case: &str) {
        let gnome = case == "gnome-contrast";
        let kde = case == "kde-double-click";
        let (initial_scale, refused, before, after) = match case {
            "text-scale" => (
                1.25,
                None,
                Value::TextScale(Some(1.25)),
                Change::TextScale(1.5),
            ),
            "text-scale-out-of-range" => (
                100.0,
                Some(-1.0_f64),
                Value::TextScale(None),
                Change::TextScale(1.5),
            ),
            "accent-color" | "accent-withdrawn" => (
                1.25,
                None,
                Value::Accent(Some(
                    flui_platform::SrgbColor::try_new(ACCENT.0, ACCENT.1, ACCENT.2, 1.0)
                        .expect("an accent in range"),
                )),
                if case == "accent-color" {
                    Change::UnsetAccent
                } else {
                    Change::PortalWithoutAccent
                },
            ),
            "double-click" | "kde-double-click" => (
                1.25,
                None,
                Value::DoubleClick(std::time::Duration::from_millis(650)),
                Change::DoubleClick(300),
            ),
            "overlay-scrolling" => (
                1.25,
                None,
                Value::ScrollBars(flui_platform::ScrollBarVisibility::WhenScrolling),
                Change::OverlayScrolling(false),
            ),
            "power-saver" => (
                1.25,
                None,
                Value::EnergySaver(true),
                Change::EnergySaver(false),
            ),
            _ => (1.25, None, Value::Contrast(true), Change::Contrast(false)),
        };
        let scale_read = Arc::new(tokio::sync::Notify::new());
        let values = Values {
            gnome,
            high_contrast: AtomicBool::new(true),
            text_scale: std::sync::atomic::AtomicU64::new(f64::to_bits(initial_scale)),
            scale_read: Arc::clone(&scale_read),
            accent: flui_foundation::sync::CrossThreadMutex::new(Some(ACCENT)),
            overlay_scrolling: AtomicBool::new(true),
            double_click: std::sync::atomic::AtomicI32::new(if kde { 500 } else { 650 }),
            kde,
            plasma_interval: AtomicBool::new(true),
        };
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("fixture runtime");
        let service = runtime
            .block_on(async {
                zbus::connection::Builder::session()
                    .name("org.freedesktop.portal.Desktop")
                    .serve_at("/org/freedesktop/portal/desktop", values)
                    .build()
                    .await
            })
            .expect("isolated portal service");
        let unanswered = case == "power-profile-unanswered";
        if unanswered || matches!(after, Change::EnergySaver(_)) {
            let profile = PowerProfile {
                saves: (!unanswered).then_some(true),
            };
            let served = runtime
                .block_on((service.object_server()).at("/org/freedesktop/portal/desktop", profile));
            assert!(matches!(served, Ok(None)), "a portal with a power profile");
        }
        let (start, begin) = tokio::sync::oneshot::channel::<PlatformProxy>();
        // One message per owner turn that saw `before`.
        let (turned, mut turns) = tokio::sync::mpsc::unbounded_channel::<()>();
        let connection = service.clone();
        let update = runtime.spawn(async move {
            let Ok(owner) = begin.await else {
                return;
            };
            let server = connection
                .object_server()
                .interface::<_, Values>("/org/freedesktop/portal/desktop")
                .await
                .expect("served values");
            if let Some(refused) = refused {
                server
                    .get()
                    .await
                    .text_scale
                    .store(refused.to_bits(), Ordering::SeqCst);
                // The source reads the refused value, and a second change makes it
                // read again: its observations run one after another, so by the
                // second read the first has been refused or, wrongly, accepted.
                for _ in 0..2 {
                    let read = scale_read.notified();
                    tokio::pin!(read);
                    read.as_mut().enable();
                    emit_value(
                        &connection,
                        GNOME,
                        "text-scaling-factor",
                        zbus::Variant::from(refused),
                    )
                    .await;
                    read.await;
                }
                // An owner turn now reads what the source accepted, before the
                // valid value exists: the turn's hook stops the case on anything
                // but `before`.
                while turns.try_recv().is_ok() {}
                owner.wake().expect("owner turn after the refusal");
                turns.recv().await.expect("the owner ran its turn");
            }
            if matches!(after, Change::EnergySaver(_)) {
                // It is not in the first seed, which waits for the settings alone.
                turns.recv().await.expect("the owner saw the profile");
            }
            let (namespace, key, value) = match after {
                Change::Contrast(high) => {
                    server
                        .get()
                        .await
                        .high_contrast
                        .store(high, Ordering::SeqCst);
                    if gnome {
                        (GNOME_A11Y, "high-contrast", zbus::Variant::from(high))
                    } else {
                        (APPEARANCE, "contrast", zbus::Variant::from(u32::from(high)))
                    }
                }
                Change::TextScale(scale) => {
                    server
                        .get()
                        .await
                        .text_scale
                        .store(scale.to_bits(), Ordering::SeqCst);
                    (GNOME, "text-scaling-factor", zbus::Variant::from(scale))
                }
                Change::UnsetAccent => {
                    let unset = (-1.0_f64, -1.0_f64, -1.0_f64);
                    *server.get().await.accent.lock() = Some(unset);
                    (APPEARANCE, "accent-color", zbus::Variant::from(unset))
                }
                Change::DoubleClick(millis) => {
                    let millis = i32::from(millis);
                    server
                        .get()
                        .await
                        .double_click
                        .store(millis, Ordering::SeqCst);
                    server
                        .get()
                        .await
                        .plasma_interval
                        .store(false, Ordering::SeqCst);
                    (GNOME_MOUSE, "double-click", zbus::Variant::from(millis))
                }
                Change::OverlayScrolling(overlay) => {
                    server
                        .get()
                        .await
                        .overlay_scrolling
                        .store(overlay, Ordering::SeqCst);
                    (GNOME, "overlay-scrolling", zbus::Variant::from(overlay))
                }
                Change::EnergySaver(saves) => {
                    let profile = connection
                        .object_server()
                        .interface::<_, PowerProfile>("/org/freedesktop/portal/desktop")
                        .await
                        .expect("the served power profile");
                    let mut told = profile.get_mut().await;
                    told.saves = Some(saves);
                    told.power_saver_enabled_changed(profile.signal_emitter())
                        .await
                        .expect("the power profile's change");
                    return;
                }
                Change::PortalWithoutAccent => {
                    // The same values but no accent, behind another
                    // connection: the bus tells the watch its owner changed.
                    let replacement = Values {
                        gnome,
                        high_contrast: AtomicBool::new(true),
                        text_scale: std::sync::atomic::AtomicU64::new(f64::to_bits(1.25)),
                        scale_read: Arc::new(tokio::sync::Notify::new()),
                        accent: flui_foundation::sync::CrossThreadMutex::new(None),
                        overlay_scrolling: AtomicBool::new(true),
                        double_click: std::sync::atomic::AtomicI32::new(650),
                        kde: false,
                        plasma_interval: AtomicBool::new(false),
                    };
                    connection
                        .release_name("org.freedesktop.portal.Desktop")
                        .await
                        .expect("the first portal gives up its name");
                    let _replacement = zbus::connection::Builder::session()
                        .name("org.freedesktop.portal.Desktop")
                        .serve_at("/org/freedesktop/portal/desktop", replacement)
                        .build()
                        .await
                        .expect("the replacement portal takes the name");
                    // Kept until the case aborts this task.
                    std::future::pending::<()>().await;
                    return;
                }
            };
            emit_value(&connection, namespace, key, value).await;
        });
        let watchdog = runtime.spawn(async {
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
            eprintln!("Linux preference owner did not complete within 30 seconds");
            std::process::exit(2);
        });
        let platform = x11_platform();
        let reader = Rc::downgrade(&platform);
        let changed = Arc::new(AtomicBool::new(false));
        let witness = Arc::clone(&changed);
        let after = after.observation();
        platform
            .run_shared(crate::app::on_ready(move |owner| {
                let initial = owner.preferences().expect("initial owner observation");
                let unknown = move |preferences: &flui_platform::SystemPreferences| {
                    matches!(before, Value::EnergySaver(_)) && preferences.energy_saver().is_none()
                };
                if before.observed(&initial) {
                    let _ = turned.send(());
                } else {
                    assert!(
                        unknown(&initial),
                        "the first runtime seed must observe {before:?}, got {initial:?}"
                    );
                }
                assert_environment_languages(&initial);
                let proxy = owner.proxy();
                let started = std::time::Instant::now();
                owner.on_wake(Box::new(move || {
                    let current = owner_preferences(&reader);
                    if after.observed(&current) {
                        // The portal is given 5 s to answer for the power profile: the change of
                        // another setting does not wait for that.
                        if !unanswered || started.elapsed() < std::time::Duration::from_secs(3) {
                            witness.store(true, Ordering::SeqCst);
                        }
                        proxy.request_quit().expect("value owner quit");
                    } else if before.observed(&current) {
                        let _ = turned.send(());
                    } else if !unknown(&current) {
                        eprintln!("owner observed neither {before:?} nor {after:?}: {current:?}");
                        proxy.request_quit().expect("stop failed observation");
                    }
                }));
                start.send(owner.proxy()).expect("start live change");
                Ok(())
            }))
            .expect("owner loop");
        drop(service);
        update.abort();
        watchdog.abort();
        assert!(
            changed.load(Ordering::SeqCst),
            "a live {after:?} change must reach the owner"
        );
        println!("Linux preference case {case} passed");
    }

    async fn emit_change(connection: &zbus::Connection, value: u32) {
        emit_setting(connection, "reduced-motion", value).await;
    }

    async fn emit_setting(connection: &zbus::Connection, key: &str, value: u32) {
        connection
            .emit_signal(
                None::<&str>,
                "/org/freedesktop/portal/desktop",
                "org.freedesktop.portal.Settings",
                "SettingChanged",
                &(APPEARANCE, key, zbus::Variant::from(value)),
            )
            .await
            .expect("native setting change");
    }

    /// Where a live case stands, as the owner has observed it.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Live {
        /// The first turn, with the portal's initial reduced motion.
        Seed,
        /// The fixture changed the setting to full motion.
        Changing,
        /// Full motion is accepted and the portal's reads fail.
        Failing,
        /// The reads succeed again; the retained retry brings reduced motion.
        Recovering,
    }

    /// Reads the owner thread's platform when the wake callback holding it is
    /// retired.
    struct RetireCheck {
        refused: Arc<AtomicBool>,
        platform: Weak<X11Platform>,
    }

    impl Drop for RetireCheck {
        fn drop(&mut self) {
            let platform = self
                .platform
                .upgrade()
                .expect("the callback retires while its platform lives");
            self.refused
                .store(platform.preferences().is_err(), Ordering::SeqCst);
        }
    }

    /// A portal whose theme changes whole, in five settings.
    struct Theme {
        changed: Arc<AtomicBool>,
        reads: Arc<AtomicU32>,
        /// Whether the signals of the change are out. A read of the changed
        /// theme is answered once they are.
        signalled: tokio::sync::watch::Receiver<bool>,
    }

    #[zbus::interface(name = "org.freedesktop.portal.Settings")]
    impl Theme {
        async fn read_all(&self, namespaces: Vec<String>) -> Answer {
            self.reads.fetch_add(1, Ordering::SeqCst);
            let changed = self.changed.load(Ordering::SeqCst);
            if changed {
                let mut signalled = self.signalled.clone();
                signalled
                    .wait_for(|signalled| *signalled)
                    .await
                    .expect("the case outlives the portal");
            }
            answer(&namespaces, theme(changed))
        }
    }

    /// The settings of the theme before and after it `changed`.
    fn theme(changed: bool) -> [(&'static str, &'static str, zbus::OwnedVariant); 5] {
        [
            (APPEARANCE, "color-scheme", u32::from(changed).into()),
            (APPEARANCE, "contrast", u32::from(changed).into()),
            (APPEARANCE, "reduced-motion", u32::from(changed).into()),
            (
                GNOME,
                "text-scaling-factor",
                if changed { 1.5 } else { 1.0 }.into(),
            ),
            (GNOME, "overlay-scrolling", (!changed).into()),
        ]
    }

    /// A theme change that signals five settings is read once as it starts and
    /// once more for what was signalled meanwhile, and reaches the owner
    /// whole: no turn sees one setting of the new theme beside another of the
    /// old. The start is one read, and the signals of settings nobody observes
    /// cost none.
    fn run_theme_case() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("fixture runtime");
        let changed = Arc::new(AtomicBool::new(false));
        let reads = Arc::new(AtomicU32::new(0));
        let (signalled, wait) = tokio::sync::watch::channel(false);
        let portal = Theme {
            changed: Arc::clone(&changed),
            reads: Arc::clone(&reads),
            signalled: wait,
        };
        let service = runtime
            .block_on(async {
                zbus::connection::Builder::session()
                    .name("org.freedesktop.portal.Desktop")
                    .serve_at("/org/freedesktop/portal/desktop", portal)
                    .build()
                    .await
            })
            .expect("isolated portal service");
        let (start, begin) = tokio::sync::oneshot::channel::<PlatformProxy>();
        let (saw, seen) = tokio::sync::oneshot::channel::<()>();
        let connection = service.clone();
        let asked = Arc::clone(&reads);
        let unobserved = Arc::new(AtomicBool::new(false));
        let idle = Arc::clone(&unobserved);
        let update = runtime.spawn(async move {
            let Ok(owner) = begin.await else {
                return;
            };
            changed.store(true, Ordering::SeqCst);
            for (namespace, key, value) in theme(true) {
                emit_value(&connection, namespace, key, value.into()).await;
            }
            signalled.send(true).expect("the portal waits for it");
            seen.await.expect("the owner saw the new theme");
            // What the signals still asked for is read by then.
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            let settled = asked.load(Ordering::SeqCst);
            // Settings of the same namespace the snapshot does not observe.
            for size in 24..29_i32 {
                emit_value(&connection, GNOME, "cursor-size", size.into()).await;
            }
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            idle.store(asked.load(Ordering::SeqCst) == settled, Ordering::SeqCst);
            owner.request_quit().expect("theme owner quit");
        });
        let watchdog = runtime.spawn(async {
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
            eprintln!("Linux preference owner did not complete within 30 seconds");
            std::process::exit(2);
        });
        let platform = x11_platform();
        let reader = Rc::downgrade(&platform);
        let at_start = Arc::clone(&reads);
        let mixed = Arc::new(AtomicBool::new(false));
        let mixture = Arc::clone(&mixed);
        platform
            .run_shared(crate::app::on_ready(move |owner| {
                // The new theme and the old one, by each setting.
                let is_new = |preferences: &flui_platform::SystemPreferences| {
                    [
                        preferences.high_contrast() == Some(true),
                        preferences.motion() == Some(MotionPreference::Reduce),
                        preferences.text_scale() == Some(1.5),
                        preferences.scroll_bars().visibility()
                            == Some(flui_platform::ScrollBarVisibility::Always),
                    ]
                };
                let initial = owner.preferences().expect("initial owner observation");
                assert_eq!(is_new(&initial), [false; 4], "{initial:?}");
                assert_eq!(initial.text_scale(), Some(1.0), "the portal was read");
                assert_eq!(at_start.load(Ordering::SeqCst), 1, "the start is one read");
                let mut saw = Some(saw);
                owner.on_wake(Box::new(move || {
                    match is_new(&owner_preferences(&reader)) {
                        [false, false, false, false] => {}
                        [true, true, true, true] => {
                            if let Some(saw) = saw.take() {
                                saw.send(()).expect("the case waits for it");
                            }
                        }
                        _ => mixture.store(true, Ordering::SeqCst),
                    }
                }));
                start.send(owner.proxy()).expect("start the theme change");
                Ok(())
            }))
            .expect("owner loop");
        drop(service);
        update.abort();
        watchdog.abort();
        assert!(
            !mixed.load(Ordering::SeqCst),
            "the owner saw the theme half changed"
        );
        let reads = reads.load(Ordering::SeqCst);
        assert!(
            (2..=3).contains(&reads),
            "one read at the start, and one or two for the change: {reads}"
        );
        assert!(
            unobserved.load(Ordering::SeqCst),
            "a signal of a setting nobody observes was read for"
        );
        println!("Linux preference case theme passed");
    }

    /// A portal whose backend answers `color-scheme` alone.
    struct SchemeOnly;

    #[zbus::interface(name = "org.freedesktop.portal.Settings")]
    impl SchemeOnly {
        #[expect(
            clippy::unused_self,
            reason = "a method the interface serves takes the served object"
        )]
        fn read_all(&self, namespaces: Vec<String>) -> Answer {
            answer(&namespaces, [(APPEARANCE, "color-scheme", 0u32.into())])
        }
    }

    /// A portal whose backend is not up yet: as `xdg-desktop-portal` does,
    /// it answers no setting until the backend is, and then reduced motion,
    /// with no signal and no change of owner on the bus.
    struct LateBackend {
        up: Arc<AtomicBool>,
    }

    #[zbus::interface(name = "org.freedesktop.portal.Settings")]
    impl LateBackend {
        fn read_all(&self, namespaces: Vec<String>) -> Answer {
            let motion = (APPEARANCE, "reduced-motion", 1u32.into());
            answer(
                &namespaces,
                self.up.load(Ordering::SeqCst).then_some(motion),
            )
        }
    }

    /// A portal that answers no setting while its backend is not up is read
    /// again, and the value its backend then answers reaches the owner
    /// without any signal.
    fn run_late_backend_case() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("fixture runtime");
        let up = Arc::new(AtomicBool::new(false));
        let service = runtime
            .block_on(async {
                zbus::connection::Builder::session()
                    .name("org.freedesktop.portal.Desktop")
                    .serve_at(
                        "/org/freedesktop/portal/desktop",
                        LateBackend {
                            up: Arc::clone(&up),
                        },
                    )
                    .build()
                    .await
            })
            .expect("isolated portal service");
        let watchdog = runtime.spawn(async {
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
            eprintln!("Linux preference owner did not complete within 30 seconds");
            std::process::exit(2);
        });
        let platform = x11_platform();
        let reader = Rc::downgrade(&platform);
        let reduced = Arc::new(AtomicBool::new(false));
        let witness = Arc::clone(&reduced);
        platform
            .run_shared(crate::app::on_ready(move |owner| {
                let initial = owner.preferences().expect("initial owner observation");
                assert_eq!(
                    initial.motion(),
                    None,
                    "a portal whose backend is not up observes nothing"
                );
                // The backend comes up after the first read, and says so to
                // nobody.
                up.store(true, Ordering::SeqCst);
                let proxy = owner.proxy();
                owner.on_wake(Box::new(move || {
                    if owner_preferences(&reader).motion() == Some(MotionPreference::Reduce) {
                        witness.store(true, Ordering::SeqCst);
                        proxy.request_quit().expect("late backend owner quit");
                    }
                }));
                Ok(())
            }))
            .expect("owner loop");
        drop(service);
        watchdog.abort();
        assert!(
            reduced.load(Ordering::SeqCst),
            "the late backend's reduced motion reached the owner"
        );
        println!("Linux preference case late-backend passed");
    }

    /// How long a quiet case listens to the bus once the first read is done.
    const QUIET_FOR: std::time::Duration = std::time::Duration::from_secs(3);

    /// A portal that lacks the motion keys and the others beside the one it
    /// answers, and a bus with no portal at all, are read as the owner starts
    /// and not again while nothing changes: a monitor on the bus, which sees
    /// the calls a missing service answers too, counts no call to the
    /// Settings interface for [`QUIET_FOR`] after the first read.
    fn run_quiet_case(case: &str) {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("fixture runtime");
        let calls = Arc::new(AtomicU32::new(0));
        let monitor = runtime.block_on(async {
            let connection = zbus::connection::Builder::session()
                .build()
                .await
                .expect("the monitor's connection");
            let rule = zbus::MatchRule::builder()
                .msg_type(zbus::message::Type::MethodCall)
                .interface("org.freedesktop.portal.Settings")
                .build()
                .expect("a match rule");
            zbus::fdo::MonitoringProxy::new(&connection)
                .await
                .expect("org.freedesktop.DBus.Monitoring")
                .become_monitor(&[rule], 0)
                .await
                .expect("the session bus lets its user monitor it");
            connection
        });
        let counted = Arc::clone(&calls);
        let stream = zbus::MessageStream::from(&monitor);
        let counter = runtime.spawn(async move {
            let mut stream = std::pin::pin!(stream);
            while let Some(message) = futures_util::StreamExt::next(&mut stream).await {
                let Ok(message) = message else { continue };
                let header = message.header();
                if message.message_type() == zbus::message::Type::MethodCall
                    && header
                        .interface()
                        .is_some_and(|name| name.as_str() == "org.freedesktop.portal.Settings")
                {
                    counted.fetch_add(1, Ordering::SeqCst);
                }
            }
        });
        let service = (case == "quiet-without-keys").then(|| {
            runtime
                .block_on(async {
                    zbus::connection::Builder::session()
                        .name("org.freedesktop.portal.Desktop")
                        .serve_at("/org/freedesktop/portal/desktop", SchemeOnly)
                        .build()
                        .await
                })
                .expect("isolated portal service")
        });
        let (start, begin) = tokio::sync::oneshot::channel::<PlatformProxy>();
        let counts = Arc::new(flui_foundation::sync::CrossThreadMutex::new(
            None::<(u32, u32)>,
        ));
        let measured = Arc::clone(&counts);
        let listener = runtime.spawn(async move {
            let Ok(owner) = begin.await else {
                return;
            };
            // The first read is done before the host is ready, or abandoned
            // after the bootstrap's bound; its calls are counted by now.
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            let first = calls.load(Ordering::SeqCst);
            tokio::time::sleep(QUIET_FOR).await;
            *measured.lock() = Some((first, calls.load(Ordering::SeqCst)));
            owner.request_quit().expect("quiet owner quit");
        });
        let watchdog = runtime.spawn(async {
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
            eprintln!("Linux preference owner did not complete within 30 seconds");
            std::process::exit(2);
        });
        let platform = x11_platform();
        platform
            .run_shared(crate::app::on_ready(move |owner| {
                start.send(owner.proxy()).expect("start listening");
                Ok(())
            }))
            .expect("owner loop");
        drop(service);
        listener.abort();
        counter.abort();
        watchdog.abort();
        let measured = *counts.lock();
        let (first, last) = measured.expect("the listener measured before the owner quit");
        assert_eq!(first, 1, "the owner's start is one read of the portal");
        assert_eq!(
            last - first,
            0,
            "no read of the portal for {QUIET_FOR:?} after the first"
        );
        println!("Linux preference case {case} passed");
    }

    pub fn run_case(case: &str) {
        if matches!(
            case,
            "contrast"
                | "gnome-contrast"
                | "text-scale"
                | "text-scale-out-of-range"
                | "accent-color"
                | "overlay-scrolling"
                | "double-click"
                | "kde-double-click"
                | "accent-withdrawn"
                | "power-saver"
                | "power-profile-unanswered"
        ) {
            return run_value_case(case);
        }
        if case == "theme" {
            return run_theme_case();
        }
        if case == "late-backend" {
            return run_late_backend_case();
        }
        if matches!(case, "quiet-without-keys" | "quiet-without-portal") {
            return run_quiet_case(case);
        }
        let live = matches!(case, "live" | "recovery" | "restart");
        let recovery = case == "recovery";
        let restart = case == "restart";
        let scheme = case == "color-scheme";
        let unsupported = case == "unsupported";
        let second_backend = case == "second-backend";
        let initial = match case {
            "full" => 0,
            "unknown-number" => 42,
            _ => 1,
        };
        let expected = if matches!(case, "unsupported" | "no-service") {
            None
        } else if initial == 1 {
            Some(MotionPreference::Reduce)
        } else {
            Some(MotionPreference::NoPreference)
        };
        let state = Arc::new(State {
            value: AtomicU32::new(initial),
            scheme: AtomicU32::new(u32::from(scheme)),
            failing: AtomicBool::new(false),
            failed: tokio::sync::Notify::new(),
        });
        let settings = Settings {
            state: Arc::clone(&state),
            gnome: case == "gnome",
            absent: case == "unsupported",
        };
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("fixture runtime");
        let service = runtime
            .block_on(async {
                let builder = zbus::connection::Builder::session();
                if case == "no-service" {
                    builder.build().await
                } else if case == "second-backend" {
                    builder
                        .name("org.freedesktop.portal.Desktop")
                        .serve_at("/org/freedesktop/portal/desktop", TwoBackends)
                        .build()
                        .await
                } else {
                    builder
                        .name("org.freedesktop.portal.Desktop")
                        .serve_at("/org/freedesktop/portal/desktop", settings)
                        .build()
                        .await
                }
            })
            .expect("isolated portal service");
        let platform = x11_platform();
        let stopped = Rc::clone(&platform);
        let reader = Rc::downgrade(&platform);
        let (start, begin) = tokio::sync::oneshot::channel::<PlatformProxy>();
        let (late_send, late_receive) = tokio::sync::oneshot::channel::<PlatformProxy>();
        let late_proxy = case == "late-proxy";
        let (step, mut steps) = tokio::sync::mpsc::unbounded_channel();
        // Set once both failed reads finished, before the inspecting wake.
        let failed_reads = Arc::new(AtomicBool::new(false));
        let failed_reads_done = Arc::clone(&failed_reads);
        let connection = service.clone();
        let update = runtime.spawn(async move {
            let Ok(proxy) = begin.await else {
                return None;
            };
            if scheme {
                state.scheme.store(2, Ordering::SeqCst);
                emit_setting(&connection, "color-scheme", 2).await;
                return None;
            }
            state.value.store(0, Ordering::SeqCst);
            if restart {
                connection
                    .release_name("org.freedesktop.portal.Desktop")
                    .await
                    .expect("release old owner");
                return Some(
                    zbus::connection::Builder::session()
                        .name("org.freedesktop.portal.Desktop")
                        .serve_at(
                            "/org/freedesktop/portal/desktop",
                            Settings {
                                state,
                                gnome: false,
                                absent: false,
                            },
                        )
                        .build()
                        .await
                        .expect("replacement owner"),
                );
            }
            emit_change(&connection, 0).await;
            if recovery {
                steps.recv().await.expect("accepted full update");
                state.failing.store(true, Ordering::SeqCst);
                state.value.store(1, Ordering::SeqCst);
                emit_change(&connection, 1).await;
                state.failed.notified().await;
                // The next primary read proves the previous failed refresh
                // finished. A wake immediately after the first error reply
                // could race source admission and pass with broken cleanup.
                state.failed.notified().await;
                failed_reads_done.store(true, Ordering::SeqCst);
                proxy
                    .wake()
                    .expect("inspect accepted value after failed read");
                steps
                    .recv()
                    .await
                    .expect("failed read preserved last accepted value");
                state.failing.store(false, Ordering::SeqCst);
                // No new SettingChanged: recovery must come from the retained retry.
            }
            None
        });
        let watchdog = runtime.spawn(async {
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
            eprintln!("Linux preference owner did not complete within 30 seconds");
            std::process::exit(2);
        });
        let refused = Arc::new(AtomicBool::new(false));
        let scheme_seen = Arc::new(AtomicBool::new(false));
        let scheme_witness = Arc::clone(&scheme_seen);
        let delivery_failed = Arc::new(AtomicBool::new(false));
        let callback_failed = Arc::clone(&delivery_failed);
        let capture = RetireCheck {
            refused: Arc::clone(&refused),
            platform: Rc::downgrade(&platform),
        };
        platform
            .run_shared(crate::app::on_ready(move |owner| {
                let initial = owner.preferences().expect("initial owner observation");
                assert_eq!(
                    initial.motion(),
                    expected,
                    "the first runtime seed must observe the portal before a user window exists"
                );
                assert_environment_languages(&initial);
                if second_backend {
                    assert_eq!(
                        initial.high_contrast(),
                        Some(true),
                        "the preferred backend's contrast wins"
                    );
                }
                if unsupported {
                    assert_eq!(
                        initial.high_contrast(),
                        None,
                        "no contrast key is unobserved"
                    );
                    assert_eq!(
                        initial.text_scale(),
                        None,
                        "no text scale key is unobserved"
                    );
                }
                if scheme {
                    let handler = flui_testing::window_handler::RecordingWindowHandler::new();
                    let window = owner
                        .open_window(
                            flui_platform::WindowOptions::default().visible(false),
                            handler.clone(),
                        )?
                        .try_ready()?;
                    assert_eq!(
                        window.state().brightness,
                        Brightness::Dark,
                        "the first window must observe the portal's dark scheme"
                    );
                    let proxy = owner.proxy();
                    let observed = std::rc::Rc::downgrade(&window);
                    let seen = Arc::clone(&scheme_witness);
                    handler.react_to_state_change(move || {
                        if observed
                            .upgrade()
                            .is_some_and(|window| window.state().brightness == Brightness::Light)
                            && !seen.swap(true, Ordering::SeqCst)
                        {
                            proxy.request_quit().expect("color-scheme owner quit");
                        }
                    });
                    start
                        .send(owner.proxy())
                        .expect("start color-scheme change");
                } else if live {
                    let proxy = owner.proxy();
                    let mut start = Some(start);
                    let mut phase = Live::Seed;
                    owner.on_wake(Box::new(move || {
                        let _ = &capture;
                        let motion = owner_preferences(&reader).motion();
                        let fail = |expected: MotionPreference| {
                            eprintln!(
                                "owner delivered {motion:?} in {phase:?}; expected {expected:?}"
                            );
                            callback_failed.store(true, Ordering::SeqCst);
                            proxy.request_quit().expect("stop failed observation");
                        };
                        // A turn may also come from another owner-turn source (a
                        // display change, a host notice): every turn must see the
                        // accepted value, and a phase ends on what the owner
                        // observes, never on how many turns it had.
                        phase = match (phase, motion) {
                            (Live::Seed, Some(MotionPreference::Reduce)) => {
                                start
                                    .take()
                                    .expect("BUG: the seed turn runs once")
                                    .send(proxy.clone())
                                    .expect("start live update");
                                Live::Changing
                            }
                            (Live::Seed, _) => {
                                fail(MotionPreference::Reduce);
                                return;
                            }
                            // The full update is not accepted yet.
                            (Live::Changing, Some(MotionPreference::Reduce)) => Live::Changing,
                            (Live::Changing, Some(MotionPreference::NoPreference)) if recovery => {
                                step.send(()).expect("advance recovery fixture");
                                Live::Failing
                            }
                            (Live::Changing, Some(MotionPreference::NoPreference)) => {
                                proxy.request_quit().expect("live owner quit");
                                Live::Changing
                            }
                            // Failed refresh cannot replace accepted motion.
                            (Live::Failing, Some(MotionPreference::NoPreference)) => {
                                if failed_reads.load(Ordering::SeqCst) {
                                    step.send(()).expect("advance recovery fixture");
                                    Live::Recovering
                                } else {
                                    Live::Failing
                                }
                            }
                            // The retained retry has not run yet.
                            (Live::Recovering, Some(MotionPreference::NoPreference)) => {
                                Live::Recovering
                            }
                            (Live::Recovering, Some(MotionPreference::Reduce)) => {
                                proxy.request_quit().expect("live owner quit");
                                Live::Recovering
                            }
                            (Live::Changing | Live::Failing | Live::Recovering, _) => {
                                fail(if phase == Live::Recovering {
                                    MotionPreference::Reduce
                                } else {
                                    MotionPreference::NoPreference
                                });
                                return;
                            }
                        };
                    }));
                } else {
                    if late_proxy {
                        late_send
                            .send(owner.proxy())
                            .expect("retain residual proxy");
                    }
                    owner.proxy().request_quit()?;
                }
                Ok(())
            }))
            .expect("owner loop");
        assert!(
            stopped.preferences().is_err(),
            "retired owner refuses reads"
        );
        drop(service);
        update.abort();
        watchdog.abort();
        drop(stopped);
        if late_proxy {
            runtime.block_on(async move {
                let proxy = late_receive.await.expect("retained proxy");
                assert!(proxy.wake().is_err(), "retired proxy refuses admission");
                drop(proxy);
            });
        }
        if live {
            assert!(
                !delivery_failed.load(Ordering::SeqCst),
                "failed refresh cannot replace accepted motion"
            );
            assert!(
                refused.load(Ordering::SeqCst),
                "callback retirement sees closed preference admission"
            );
        }
        if scheme {
            assert!(
                scheme_seen.load(Ordering::SeqCst),
                "a live color-scheme change must reach the window"
            );
        }
        println!("Linux preference case {case} passed");
    }
}
