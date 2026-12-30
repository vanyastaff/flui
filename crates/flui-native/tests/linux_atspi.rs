//! A window's tree read back by a real AT-SPI client, the protocol Orca
//! speaks: the roles, names, values, hints, states and actions of its nodes,
//! the announcements its live regions and its announcer make, and its focus,
//! on a private session bus with the accessibility bus `at-spi-bus-launcher`
//! starts beside it (`docs/gaps.md#accessibility-bridge-fidelity-properties-and-announcements`).
//!
//! Each text the cases listen for carries a nonce of the run, so no other
//! source on the bus can produce a hit.
//!
//! Its own harness: it starts an X server, a session bus and the
//! accessibility bus before anything connects and names them for the
//! process, and a headless Weston for the Wayland window's case. A run
//! without Xvfb, `dbus-daemon` or `at-spi-bus-launcher` is skipped, and fails
//! where `FLUI_REQUIRE_ATSPI` is set.

fn main() {
    #[cfg(target_os = "linux")]
    cases::main();
}

#[cfg(target_os = "linux")]
mod cases {
    use std::io::{BufRead as _, BufReader};
    use std::os::unix::process::CommandExt as _;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::rc::Rc;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    use atspi::events::EventBodyOwned;
    use atspi::proxy::accessible::{AccessibleProxy, ObjectRefExt as _};
    use atspi::proxy::bus::{BusProxy, StatusProxy};
    use atspi::proxy::proxy_ext::ProxyExt as _;
    use atspi::{CoordType, Interface, Role, State, zbus};
    use flui_foundation::geometry::{Rect, Size};
    use flui_foundation::{RenderId, SemanticsId, TextDirection};
    use flui_native::{HostWindow, Platform, WaylandPlatform, X11Platform};
    use flui_platform::{WindowCommand, WindowOptions};
    use flui_semantics::{
        Announcements, LiveSetting, NumericRange, SemanticsAction, SemanticsConfiguration,
        SemanticsIdentitySource, SemanticsNode, SemanticsOwner, SemanticsRole, TextContent,
        TextRun, TextRunParts, Toggled, TreeUpdate, Urgency,
    };
    use flui_testing::window_commands::AdmitAndApply as _;
    use flui_testing::window_handler::RecordingWindowHandler;
    use futures_lite::future::block_on;
    use x11rb::rust_connection::RustConnection;

    /// A case, run against the session's buses.
    type Case = fn(&Session);

    const CASES: &[(&str, Case)] = &[
        (
            "a_node_reads_back_with_its_role_name_value_hint_and_states",
            a_node_reads_back_with_its_role_name_value_hint_and_states,
        ),
        (
            "a_live_region_is_announced_with_its_text",
            a_live_region_is_announced_with_its_text,
        ),
        (
            "an_announcement_is_heard_at_its_urgency",
            an_announcement_is_heard_at_its_urgency,
        ),
        (
            "a_route_change_is_heard_by_its_name",
            a_route_change_is_heard_by_its_name,
        ),
        (
            "focus_follows_the_tree_once_the_window_is_active",
            focus_follows_the_tree_once_the_window_is_active,
        ),
        (
            "a_wayland_window_reads_back_its_tree",
            a_wayland_window_reads_back_its_tree,
        ),
        (
            "a_node_is_placed_where_its_window_moved_on_the_screen",
            a_node_is_placed_where_its_window_moved_on_the_screen,
        ),
        (
            "a_window_is_named_by_its_title",
            a_window_is_named_by_its_title,
        ),
    ];

    pub(super) fn main() {
        let mut arguments = libtest_mimic::Arguments::from_args();
        // One thread: an X11 platform belongs to the thread that builds it,
        // and the cases share one accessibility bus.
        arguments.test_threads = Some(1);
        let session = Arc::new((!arguments.list).then(Session::start).flatten());
        let trials = CASES
            .iter()
            .map(|&(name, case)| {
                let session = Arc::clone(&session);
                libtest_mimic::Trial::test(name, move || {
                    match session.as_ref() {
                        Some(session) => case(session),
                        None => eprintln!(
                            "skipped: no Xvfb, dbus-daemon or at-spi-bus-launcher to run against"
                        ),
                    }
                    Ok(())
                })
            })
            .collect::<Vec<libtest_mimic::Trial>>();
        let conclusion = libtest_mimic::run(&arguments, trials);
        // `exit` runs no destructor: the buses and the X server stop here.
        drop(session);
        conclusion.exit();
    }

    /// An X server, a session bus and the accessibility bus, which the
    /// process's environment names, and a headless Weston where one is
    /// installed, which `WAYLAND_DISPLAY` names.
    struct Session {
        /// The client's connection to the accessibility bus.
        bus: zbus::Connection,
        /// Appended to every text a case listens for.
        nonce: String,
        /// A Weston answers on `WAYLAND_DISPLAY`.
        wayland: bool,
        /// Stopped before the runtime directory they use is removed.
        _children: Children,
        _runtime: TempDir,
    }

    /// A directory removed with its contents when dropped.
    struct TempDir(PathBuf);

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The programs a session started, killed when dropped, also when the
    /// session fails to start.
    struct Children(Vec<Child>);

    impl Drop for Children {
        fn drop(&mut self) {
            for child in self.0.iter_mut().rev() {
                // Each child leads its own process group, which holds what it
                // started: the launcher's accessibility bus and the registry
                // that bus activates outlive a kill of the launcher alone.
                let _ = Command::new("kill")
                    .args(["-KILL", "--", &format!("-{}", child.id())])
                    .status();
                let _ = child.wait();
            }
        }
    }

    /// Where distributions put `at-spi-bus-launcher`.
    const LAUNCHERS: &[&str] = &[
        "/usr/libexec/at-spi-bus-launcher",
        "/usr/lib/at-spi2-core/at-spi-bus-launcher",
        "/usr/lib/at-spi-bus-launcher",
    ];

    /// The name `at-spi-bus-launcher` holds on the session bus.
    const BUS_NAME: &str = "org.a11y.Bus";

    /// How long a case waits for the bus to answer or an event to arrive.
    const PATIENCE: Duration = Duration::from_secs(10);

    /// The socket the session's Weston listens on, in its runtime directory.
    const WESTON_SOCKET: &str = "flui-atspi-weston";

    impl Session {
        /// Start the X server and both buses, and turn accessibility on as a
        /// desktop does when a screen reader starts; `None` where a program
        /// is missing, which fails where `FLUI_REQUIRE_ATSPI` is set.
        ///
        /// Call it before any thread starts: it sets the environment.
        fn start() -> Option<Self> {
            let launcher = LAUNCHERS.iter().map(Path::new).find(|path| path.exists());
            let (Some(launcher), true, true) =
                (launcher, available("Xvfb"), available("dbus-daemon"))
            else {
                assert!(
                    std::env::var_os("FLUI_REQUIRE_ATSPI").is_none(),
                    "FLUI_REQUIRE_ATSPI is set and Xvfb, dbus-daemon or at-spi-bus-launcher is missing"
                );
                return None;
            };
            let runtime = std::env::temp_dir().join(format!("flui-atspi-{}", std::process::id()));
            std::fs::create_dir_all(&runtime).expect("a runtime directory");
            std::fs::set_permissions(
                &runtime,
                <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o700),
            )
            .expect("the runtime directory is private");
            let runtime = TempDir(runtime);
            let mut children = Children(Vec::new());
            let (server, display) = x_server();
            children.0.push(server);
            let session_address = format!("unix:path={}", runtime.0.join("bus").display());
            let wayland = available("weston");
            // Set before the session bus starts, so a program it activates
            // runs in this session too.
            #[expect(
                unsafe_code,
                reason = "the environment is set before any thread exists"
            )]
            // SAFETY: no thread has started; nothing reads the environment
            // while it is set.
            unsafe {
                std::env::set_var("DISPLAY", &display);
                if wayland {
                    std::env::set_var("WAYLAND_DISPLAY", WESTON_SOCKET);
                } else {
                    std::env::remove_var("WAYLAND_DISPLAY");
                }
                std::env::set_var("DBUS_SESSION_BUS_ADDRESS", &session_address);
                std::env::remove_var("AT_SPI_BUS_ADDRESS");
                std::env::set_var("XDG_RUNTIME_DIR", &runtime.0);
            }
            if wayland {
                children.0.push(
                    // At scale 2, so the device pixels a node is placed in
                    // differ from the logical pixels it is laid out in.
                    Command::new("weston")
                        .args(["--backend=headless", "--idle-time=0", "--scale=2"])
                        .arg(format!("--socket={WESTON_SOCKET}"))
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .process_group(0)
                        .spawn()
                        .expect("weston starts"),
                );
                let socket = runtime.0.join(WESTON_SOCKET);
                let deadline = Instant::now() + PATIENCE;
                while !socket.exists() {
                    assert!(Instant::now() < deadline, "timed out waiting for Weston");
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
            let session_bus = Command::new("dbus-daemon")
                .args(["--session", "--nofork", "--print-address=1"])
                .arg(format!("--address={session_address}"))
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .process_group(0)
                .spawn()
                .expect("dbus-daemon starts");
            children.0.push(session_bus);
            let session_bus = children.0.last_mut().expect("just pushed");
            // The address is printed once the bus listens.
            BufReader::new(session_bus.stdout.take().expect("piped"))
                .read_line(&mut String::new())
                .expect("dbus-daemon prints its address");
            let launcher = Command::new(launcher)
                .arg("--launch-immediately")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .process_group(0)
                .spawn()
                .expect("at-spi-bus-launcher starts");
            children.0.push(launcher);
            let bus = block_on(async {
                let session = zbus::Connection::session()
                    .await
                    .expect("the session bus answers");
                let names = zbus::fdo::DBusProxy::new(&session)
                    .await
                    .expect("org.freedesktop.DBus");
                let deadline = Instant::now() + PATIENCE;
                let address = loop {
                    // Asked only once the launcher holds its name: a call to
                    // the name before would have the session bus activate a
                    // second launcher, whose bus replaces this one's socket.
                    let launched = names
                        .name_has_owner(BUS_NAME.try_into().expect("a bus name"))
                        .await
                        .unwrap_or(false);
                    if launched
                        && let Ok(proxy) = BusProxy::new(&session).await
                        && let Ok(address) = proxy.get_address().await
                    {
                        break address;
                    }
                    assert!(
                        Instant::now() < deadline,
                        "timed out waiting for the accessibility bus"
                    );
                    async_io::Timer::after(Duration::from_millis(20)).await;
                };
                StatusProxy::new(&session)
                    .await
                    .expect("org.a11y.Status")
                    .set_is_enabled(true)
                    .await
                    .expect("accessibility turns on");
                zbus::connection::Builder::address(address.as_str())
                    .expect("an address")
                    .build()
                    .await
                    .expect("the accessibility bus answers")
            });
            let nonce = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("the clock is after 1970")
                .subsec_nanos();
            Some(Self {
                _children: children,
                bus,
                nonce: format!("{nonce:08x}"),
                wayland,
                _runtime: runtime,
            })
        }

        /// `text` with the run's nonce.
        fn marked(&self, text: &str) -> String {
            format!("{text} {}", self.nonce)
        }

        /// The application's window named `name` on the bus, once the
        /// adapter has registered it.
        fn window(&self, name: &str) -> AccessibleProxy<'_> {
            block_on(async {
                let desktop = AccessibleProxy::builder(&self.bus)
                    .destination("org.a11y.atspi.Registry")
                    .expect("a name")
                    .path("/org/a11y/atspi/accessible/root")
                    .expect("a path")
                    .build()
                    .await
                    .expect("the desktop");
                let deadline = Instant::now() + PATIENCE;
                loop {
                    for application in children(&self.bus, &desktop).await {
                        for window in children(&self.bus, &application).await {
                            if window.name().await.is_ok_and(|found| found == name) {
                                return window;
                            }
                        }
                    }
                    assert!(
                        Instant::now() < deadline,
                        "timed out waiting for window {name:?} on the accessibility bus"
                    );
                    async_io::Timer::after(Duration::from_millis(20)).await;
                }
            })
        }

        /// The announcements the client hears while `act` runs and for a
        /// moment after, as their politeness (1 polite, 2 assertive) and
        /// text, and the path of each node that took the focus.
        fn hear(&self, act: impl FnOnce()) -> Heard {
            block_on(async {
                let rule = zbus::MatchRule::builder()
                    .msg_type(zbus::message::Type::Signal)
                    .interface("org.a11y.atspi.Event.Object")
                    .expect("an interface")
                    .build();
                let mut stream = zbus::MessageStream::for_match_rule(rule, &self.bus, None)
                    .await
                    .expect("a match rule");
                act();
                let mut heard = Heard::default();
                let deadline = Instant::now() + Duration::from_millis(500);
                while let Some(Some(Ok(message))) = futures_lite::future::or(
                    async { Some(futures_lite::StreamExt::next(&mut stream).await) },
                    async {
                        async_io::Timer::at(deadline).await;
                        None
                    },
                )
                .await
                {
                    let header = message.header();
                    let (Some(member), Some(path)) = (header.member(), header.path()) else {
                        continue;
                    };
                    let Ok(body) = message.body().deserialize::<EventBodyOwned>() else {
                        continue;
                    };
                    match member.as_str() {
                        "Announcement" => heard.announcements.push((
                            body.detail1,
                            String::try_from(body.any_data).unwrap_or_default(),
                        )),
                        "StateChanged" if body.kind == "focused" && body.detail1 == 1 => {
                            heard.focused.push(path.to_string());
                        }
                        _ => {}
                    }
                }
                heard
            })
        }
    }

    /// What the client heard while a case acted.
    #[derive(Debug, Default)]
    struct Heard {
        announcements: Vec<(i32, String)>,
        focused: Vec<String>,
    }

    impl Heard {
        /// The announcements whose text carries `nonce`.
        fn marked(&self, nonce: &str) -> Vec<(i32, String)> {
            self.announcements
                .iter()
                .filter(|(_, text)| text.contains(nonce))
                .cloned()
                .collect()
        }
    }

    async fn children<'a>(
        bus: &'a zbus::Connection,
        node: &AccessibleProxy<'a>,
    ) -> Vec<AccessibleProxy<'a>> {
        let mut found = Vec::new();
        for child in node.get_children().await.unwrap_or_default() {
            if let Ok(child) = child.into_accessible_proxy(bus).await {
                found.push(child);
            }
        }
        found
    }

    fn available(program: &str) -> bool {
        Command::new(program)
            .arg("--help")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok()
    }

    /// Start Xvfb on a display number no other server holds
    /// (`flui_platform::testing::xvfb`, whose `-noreset` keeps the server up
    /// once the launcher holds no X connection), leading a process group of
    /// its own as the session's other programs do.
    fn x_server() -> (Child, String) {
        flui_platform::testing::xvfb::start(|command| {
            command
                .args(["-screen", "0", "1024x768x24"])
                .process_group(0);
        })
        .expect("Xvfb starts")
    }

    /// The host a fixture's window is on.
    enum Host {
        X11(X11Platform),
        Wayland(WaylandPlatform),
    }

    /// A window whose semantics owner publishes to the window's AT-SPI
    /// adapter, as a presentation's does, rooted at a window node with no
    /// name of its own: the window's title, `title`, names it.
    struct Fixture {
        host: Host,
        window: Rc<dyn HostWindow>,
        owner: SemanticsOwner,
        ids: Vec<(usize, SemanticsId)>,
    }

    impl Fixture {
        /// A window of the X11 host.
        fn new(title: &str) -> Self {
            let platform = X11Platform::try_new().expect("the X11 platform");
            let window = open(&platform, title);
            Self::on(Host::X11(platform), window)
        }

        /// A window of the Wayland host, on the session's Weston.
        fn on_wayland(title: &str) -> Self {
            let platform = WaylandPlatform::try_new().expect("the session's Weston answers");
            let window = open(&platform, title);
            Self::on(Host::Wayland(platform), window)
        }

        /// Turn the window's loop for a moment, so the window carries out
        /// what its server or compositor told it.
        fn turn(&self) {
            let span = Duration::from_millis(300);
            match &self.host {
                Host::X11(platform) => flui_native::testing::x11::run_for(platform, span),
                Host::Wayland(platform) => flui_native::testing::wayland::run_for(platform, span),
            }
            .expect("the loop turns");
        }

        fn on(host: Host, window: Rc<dyn HostWindow>) -> Self {
            let accessibility = window
                .accessibility()
                .expect("a Linux window is accessible");
            let owner = SemanticsOwner::new(Rc::new(move |update: &TreeUpdate| {
                accessibility.publish(update);
            }));
            let mut fixture = Self {
                host,
                window,
                owner,
                ids: Vec::new(),
            };
            fixture.add(None, 1, (0.0, 0.0, 400.0, 300.0), |c| {
                c.set_role(SemanticsRole::Window);
            });
            fixture
        }

        /// Node `index` under node `parent` (the root when `None`), laid out
        /// at `(left, top, width, height)` in logical pixels, configured by
        /// `configure`.
        fn add(
            &mut self,
            parent: Option<usize>,
            index: usize,
            (left, top, width, height): (f64, f64, f64, f64),
            configure: impl FnOnce(&mut SemanticsConfiguration),
        ) -> &mut Self {
            let mut node = SemanticsNode::new().with_source_render_id(RenderId::new(index));
            node.set_rect(Rect::from_ltwh(left, top, width, height));
            configure(node.config_mut());
            let id = self.owner.insert(node);
            match parent {
                Some(parent) => self.owner.add_child(self.id_of(parent), id),
                None => self.owner.set_root(Some(id)),
            }
            self.ids.push((index, id));
            self
        }

        fn id_of(&self, index: usize) -> SemanticsId {
            self.ids
                .iter()
                .find(|(candidate, _)| *candidate == index)
                .map(|(_, id)| *id)
                .expect("the fixture has that node")
        }

        /// Change node `index`'s configuration.
        fn change(
            &mut self,
            index: usize,
            configure: impl FnOnce(&mut SemanticsConfiguration),
        ) -> &mut Self {
            let node = self
                .owner
                .get_mut(self.id_of(index))
                .expect("the node is in the owner");
            configure(node.config_mut());
            node.mark_dirty();
            self
        }

        /// Give the window the X input focus, as a window manager does, and
        /// turn the loop until the window has heard it.
        fn activate(&self) {
            use x11rb::protocol::xproto::{ConnectionExt as _, InputFocus};
            self.on_the_server(|connection, window| {
                connection
                    .set_input_focus(InputFocus::PARENT, window, x11rb::CURRENT_TIME)
                    .expect("request");
            });
        }

        /// Move the window to `(x, y)` on the root, as a window manager
        /// does, and turn the loop until the window has heard it.
        fn move_to(&self, x: i32, y: i32) {
            use x11rb::protocol::xproto::{ConfigureWindowAux, ConnectionExt as _};
            self.on_the_server(|connection, window| {
                connection
                    .configure_window(window, &ConfigureWindowAux::new().x(x).y(y))
                    .expect("request");
            });
        }

        /// Turn the loop, act on the X window from another client, and turn
        /// the loop until the window has heard what `act` did.
        fn on_the_server(&self, act: impl FnOnce(&RustConnection, u32)) {
            use x11rb::connection::Connection as _;
            let Host::X11(platform) = &self.host else {
                panic!("only an X11 window is acted on through the X server")
            };
            let (connection, _) = RustConnection::connect(None).expect("the X server answers");
            flui_native::testing::x11::run_for(platform, Duration::from_millis(100))
                .expect("the loop turns");
            act(&connection, self.xid());
            connection.flush().expect("flush");
            flui_native::testing::x11::run_for(platform, Duration::from_millis(200))
                .expect("the loop turns");
        }

        /// The X window of an X11 fixture.
        fn xid(&self) -> u32 {
            use raw_window_handle::{HasWindowHandle as _, RawWindowHandle};
            let target = self.window.surface_target();
            let handle = target.window_handle().expect("an open window has a handle");
            let RawWindowHandle::Xcb(handle) = handle.as_raw() else {
                panic!("an X11 window hands out an XCB handle")
            };
            handle.window.get()
        }

        /// Where the X server has the window's content on the root, read by
        /// another client.
        fn content_origin(&self) -> (i32, i32) {
            use x11rb::connection::Connection as _;
            use x11rb::protocol::xproto::ConnectionExt as _;
            let (connection, screen) = RustConnection::connect(None).expect("the X server answers");
            let root = connection.setup().roots[screen].root;
            let origin = connection
                .translate_coordinates(self.xid(), root, 0, 0)
                .expect("request")
                .reply()
                .expect("the window is on the root");
            (i32::from(origin.dst_x), i32::from(origin.dst_y))
        }

        /// Whether the window's parent is not the root: a window manager put
        /// it in a frame.
        fn reparented(&self) -> bool {
            use x11rb::connection::Connection as _;
            use x11rb::protocol::xproto::ConnectionExt as _;
            let (connection, screen) = RustConnection::connect(None).expect("the X server answers");
            let tree = connection
                .query_tree(self.xid())
                .expect("request")
                .reply()
                .expect("the window's tree");
            tree.parent != connection.setup().roots[screen].root
        }
    }

    /// A 400 by 300 window of `platform`, titled `title`.
    fn open<P: Platform>(platform: &P, title: &str) -> Rc<dyn HostWindow> {
        platform
            .open_window(
                WindowOptions::default().title(title).size(
                    flui_platform::WindowExtent::try_new(Size::new(400.0, 300.0))
                        .expect("an extent"),
                ),
                RecordingWindowHandler::new() as _,
            )
            .expect("a window opens")
    }

    /// A run of `text` on one line, each character ten pixels wide, words
    /// starting after spaces.
    fn run(text: &str) -> TextRun {
        let mut parts = TextRunParts::new(
            text,
            0,
            0,
            TextDirection::Ltr,
            Rect::from_ltwh(0.0, 0.0, 10.0 * text.chars().count() as f64, 20.0),
        );
        let mut previous_space = true;
        for (index, character) in text.chars().enumerate() {
            parts
                .character_lengths
                .push(u8::try_from(character.len_utf8()).expect("a char is at most 4 bytes"));
            parts.character_positions.push(10.0 * index as f32);
            parts.character_widths.push(10.0);
            if previous_space && !character.is_whitespace() {
                parts
                    .word_starts
                    .push(u8::try_from(index).expect("fixture runs are short"));
            }
            previous_space = character.is_whitespace();
        }
        TextRun::try_new(parts).expect("a fixture run is well formed")
    }

    /// One node as the client reads it.
    #[derive(Debug, PartialEq)]
    struct Read {
        role: Role,
        name: String,
        description: String,
        /// The node's text, through the Text interface.
        text: Option<String>,
        /// Current, minimum and maximum, through the Value interface.
        value: Option<(f64, f64, f64)>,
        /// The names of its actions, through the Action interface.
        actions: Vec<String>,
    }

    async fn read(node: &AccessibleProxy<'_>) -> Read {
        let interfaces = node.get_interfaces().await.expect("interfaces");
        let proxies = node.proxies().await.expect("the node's interfaces");
        let text = if interfaces.contains(Interface::Text) {
            let text = proxies.text().await.expect("text");
            Some(text.get_text(0, -1).await.expect("the text"))
        } else {
            None
        };
        let value = if interfaces.contains(Interface::Value) {
            let value = proxies.value().await.expect("value");
            Some((
                value.current_value().await.expect("current"),
                value.minimum_value().await.expect("minimum"),
                value.maximum_value().await.expect("maximum"),
            ))
        } else {
            None
        };
        let actions = if interfaces.contains(Interface::Action) {
            proxies
                .action()
                .await
                .expect("action")
                .get_actions()
                .await
                .expect("the actions")
                .into_iter()
                .map(|action| action.name)
                .collect::<Vec<String>>()
        } else {
            Vec::new()
        };
        Read {
            role: node.get_role().await.expect("the role"),
            name: node.name().await.expect("the name"),
            description: node.description().await.expect("the description"),
            text,
            value,
            actions,
        }
    }

    /// Each property a screen reader speaks reaches the bus, which another
    /// framework's Linux bridge did not do for a field's value and hint: a
    /// field's text and its hint, a checkbox's state, a disabled button, a
    /// slider's value and range.
    fn a_node_reads_back_with_its_role_name_value_hint_and_states(session: &Session) {
        let name = session.marked("Properties");
        let mut fixture = Fixture::new(&name);
        let runs = SemanticsIdentitySource::default()
            .allocate(1)
            .expect("a fresh source has identities");
        let content = TextContent::try_new(vec![run("ada@example.com")])
            .expect("one run")
            .with_run_identities(vec![runs.into()])
            .expect("one identity per run");
        fixture
            .add(Some(1), 2, (10.0, 10.0, 200.0, 30.0), |c| {
                c.set_role(SemanticsRole::TextInput);
                c.set_label("Email");
                c.set_value("ada@example.com");
                c.set_hint("Where receipts go");
                c.set_required(true);
                c.set_text_content(content);
            })
            .add(Some(1), 3, (10.0, 50.0, 100.0, 30.0), |c| {
                c.set_role(SemanticsRole::CheckBox);
                c.set_label("Subscribe");
                c.set_toggled(Some(Toggled::On));
                c.add_action(
                    SemanticsAction::Click,
                    flui_semantics::SemanticsActionHandler::new(|_| {}),
                );
            })
            .add(Some(1), 4, (10.0, 90.0, 100.0, 30.0), |c| {
                c.set_role(SemanticsRole::Button);
                c.set_label("Delete");
                c.set_hint("Removes the account");
                c.set_enabled(Some(false));
                c.add_action(
                    SemanticsAction::Click,
                    flui_semantics::SemanticsActionHandler::new(|_| {}),
                );
            })
            .add(Some(1), 5, (10.0, 130.0, 200.0, 30.0), |c| {
                c.set_label("Volume");
                c.set_numeric_range(
                    NumericRange::try_new(30.0, 0.0, 100.0, 1.0).expect("a valid range"),
                );
            });
        fixture.owner.flush();

        let window = session.window(&name);
        let nodes = block_on(async {
            let mut nodes = Vec::new();
            for child in children(&session.bus, &window).await {
                let state = child.get_state().await.expect("the state");
                nodes.push((read(&child).await, state));
            }
            nodes
        });
        let read = |role, name: &str, description: &str| Read {
            role,
            name: name.into(),
            description: description.into(),
            text: None,
            value: None,
            actions: Vec::new(),
        };
        let expected = [
            (
                Read {
                    text: Some("ada@example.com".into()),
                    ..read(Role::Entry, "Email", "Where receipts go")
                },
                &[State::Editable, State::Required, State::Enabled][..],
                &[][..],
            ),
            (
                Read {
                    actions: vec!["click".into()],
                    ..read(Role::CheckBox, "Subscribe", "")
                },
                &[State::Checkable, State::Checked, State::Enabled],
                &[],
            ),
            (
                Read {
                    actions: vec!["click".into()],
                    ..read(Role::Button, "Delete", "Removes the account")
                },
                &[],
                &[State::Enabled, State::Sensitive],
            ),
            (
                Read {
                    value: Some((30.0, 0.0, 100.0)),
                    ..read(Role::Slider, "Volume", "")
                },
                &[],
                &[],
            ),
        ];
        assert_eq!(
            nodes.len(),
            expected.len(),
            "one accessible per node: {nodes:#?}"
        );
        for ((node, state), (expected, on, off)) in nodes.iter().zip(expected) {
            assert_eq!(*node, expected);
            for state_on in on {
                assert!(
                    state.contains(*state_on),
                    "{} is {state_on:?}: {state:?}",
                    node.name
                );
            }
            for state_off in off {
                assert!(
                    !state.contains(*state_off),
                    "{} is not {state_off:?}: {state:?}",
                    node.name
                );
            }
        }
    }

    /// A window of the Wayland host reaches the client as an X11 window
    /// does: the adapter registers it by its root's name and serves its
    /// nodes.
    fn a_wayland_window_reads_back_its_tree(session: &Session) {
        if !session.wayland {
            assert!(
                std::env::var_os("FLUI_REQUIRE_WAYLAND").is_none(),
                "FLUI_REQUIRE_WAYLAND is set and weston is missing"
            );
            eprintln!("skipped: no weston to open a Wayland window on");
            return;
        }
        let name = session.marked("Wayland");
        let mut fixture = Fixture::on_wayland(&name);
        fixture.add(Some(1), 2, (10.0, 10.0, 100.0, 30.0), |c| {
            c.set_role(SemanticsRole::Button);
            c.set_label("Save");
            c.set_hint("Writes the file");
            c.add_action(
                SemanticsAction::Click,
                flui_semantics::SemanticsActionHandler::new(|_| {}),
            );
        });
        fixture.owner.flush();

        let window = session.window(&name);
        let nodes = block_on(async {
            let mut nodes = Vec::new();
            for child in children(&session.bus, &window).await {
                nodes.push(read(&child).await);
            }
            nodes
        });
        assert_eq!(
            nodes,
            [Read {
                role: Role::Button,
                name: "Save".into(),
                description: "Writes the file".into(),
                text: None,
                value: None,
                actions: vec!["click".into()],
            }]
        );

        // The compositor tells no client where its window is: the window is
        // at the screen's origin, and its content below the title bar the
        // window draws itself where the compositor draws none.
        // A window enters an output, and takes its scale, once it has shown
        // a frame.
        fixture.turn();
        fixture
            .window
            .surface_target()
            .pre_present_notify(None, flui_platform::SwapChainStatistics::None);
        assert!(
            flui_native::testing::wayland::present(fixture.window.as_ref()),
            "the window draws a frame"
        );
        fixture.turn();
        let state = fixture.window.state();
        let scale = state
            .metrics
            .expect("a configured window has metrics")
            .scale()
            .get();
        assert!(
            scale > 1.0,
            "the session's Weston runs at scale 2, so device and logical pixels differ"
        );
        let header = state.outer.size().height - state.content_size.height();
        assert!(
            header > 0.0,
            "Weston draws no frame, so the window draws its own title bar"
        );
        // The tree is laid out at the window's scale, as a presentation's.
        fixture.owner.set_device_pixel_ratio(scale);
        fixture.owner.flush();
        let device = |logical: f64| (logical * scale).round() as i32;
        assert_eq!(
            screen_extents(session, &window),
            (
                device(10.0),
                device(header) + device(10.0),
                device(100.0),
                device(30.0)
            ),
            "the content is {header} logical pixels below the window's top"
        );
    }

    /// The screen extents of the window's only node, as a client that places
    /// it on the screen asks for them (a screen reader's mouse review, a
    /// magnifier): left, top, width, height.
    fn screen_extents(session: &Session, window: &AccessibleProxy<'_>) -> (i32, i32, i32, i32) {
        block_on(async {
            let nodes = children(&session.bus, window).await;
            let [node] = nodes.as_slice() else {
                panic!("the window has one node: {}", nodes.len())
            };
            node.proxies()
                .await
                .expect("the node's interfaces")
                .component()
                .await
                .expect("a node is a component")
                .get_extents(CoordType::Screen)
                .await
                .expect("the extents")
        })
    }

    /// A node is placed on the screen where its window is: after the window
    /// moved, its screen extents are the window's content origin plus the
    /// node's place in the window, not the node's place alone.
    fn a_node_is_placed_where_its_window_moved_on_the_screen(session: &Session) {
        // Under a reparenting window manager, where one is installed: the
        // window sits in its frame, and the manager moves the frame.
        let manager = WindowManager::start();
        let name = session.marked("Placed");
        let mut fixture = Fixture::new(&name);
        fixture.add(Some(1), 2, (10.0, 20.0, 100.0, 30.0), |c| {
            c.set_role(SemanticsRole::Button);
            c.set_label("Placed");
        });
        fixture.owner.flush();
        let window = session.window(&name);
        if manager.is_some() {
            let deadline = Instant::now() + PATIENCE;
            while !fixture.reparented() {
                assert!(
                    Instant::now() < deadline,
                    "timed out waiting for the window manager to frame the window"
                );
                fixture.turn();
            }
        }
        for (x, y) in [(200, 150), (320, 40)] {
            fixture.move_to(x, y);
            // Where the X server puts the content, which a frame offsets
            // from where the window was asked to go.
            let (left, top) = fixture.content_origin();
            if manager.is_none() {
                assert_eq!((left, top), (x, y), "no frame offsets the content");
            }
            assert_eq!(
                screen_extents(session, &window),
                (left + 10, top + 20, 100, 30),
                "the node at its place in the content moved to ({x}, {y})"
            );
        }
        drop(manager);
    }

    /// A window is named on either host by its title, which a client reads
    /// again after an update that carries the root alone and after the title
    /// changed; a name the application gave the root stands.
    fn a_window_is_named_by_its_title(session: &Session) {
        type Open = fn(&str) -> Fixture;
        let hosts: [(&str, Open); 2] = [("X11", Fixture::new), ("Wayland", Fixture::on_wayland)];
        for (host, open) in hosts {
            if host == "Wayland" && !session.wayland {
                assert!(
                    std::env::var_os("FLUI_REQUIRE_WAYLAND").is_none(),
                    "FLUI_REQUIRE_WAYLAND is set and weston is missing"
                );
                eprintln!("skipped: no weston to open a Wayland window on");
                continue;
            }
            let mut fixture = open(&session.marked(&format!("{host} draft")));
            fixture.owner.flush();
            let window = session.window(&session.marked(&format!("{host} draft")));
            let read_name = || block_on(window.name()).expect("the window's name");

            fixture.change(1, |c| c.set_hint("Unsaved"));
            fixture.owner.flush();
            assert_eq!(
                block_on(window.description()).expect("the window's description"),
                "Unsaved",
                "{host}: the client reads the updated root"
            );
            assert_eq!(read_name(), session.marked(&format!("{host} draft")));

            // The window asks the composition root for the whole tree, which
            // carries the new name.
            let asked = Arc::new(AtomicBool::new(false));
            let listener = Arc::clone(&asked);
            fixture
                .window
                .accessibility()
                .expect("a Linux window is accessible")
                .set_activation_listener(Arc::new(move |active| {
                    listener.store(active, Ordering::SeqCst);
                }));
            let renamed = session.marked(&format!("{host} report"));
            fixture
                .window
                .admit_and_apply(WindowCommand::SetTitle(renamed.clone()))
                .expect("the title changes");
            assert!(
                asked.load(Ordering::SeqCst),
                "{host}: a new title asks for the whole tree"
            );
            fixture.owner.schedule_full_publish();
            fixture.owner.flush();
            assert_eq!(read_name(), renamed);

            fixture.change(1, |c| c.set_label("Editor"));
            fixture.owner.flush();
            assert_eq!(read_name(), "Editor", "{host}: the application names it");
        }
    }

    /// An openbox on the session's X server, stopped when dropped; none
    /// where openbox is not installed, which fails where
    /// `FLUI_REQUIRE_WINDOW_MANAGER` is set.
    struct WindowManager(Child);

    impl WindowManager {
        fn start() -> Option<Self> {
            use x11rb::connection::Connection as _;
            use x11rb::protocol::xproto::{ConnectionExt as _, CreateWindowAux, WindowClass};
            if !available("openbox") {
                assert!(
                    std::env::var_os("FLUI_REQUIRE_WINDOW_MANAGER").is_none(),
                    "FLUI_REQUIRE_WINDOW_MANAGER is set and openbox is missing"
                );
                eprintln!("no openbox: the window is moved with no frame around it");
                return None;
            }
            let manager = Self(
                Command::new("openbox")
                    .arg("--sm-disable")
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .process_group(0)
                    .spawn()
                    .expect("openbox starts"),
            );
            // Ready once it manages a window: a probe mapped now gets the
            // `WM_STATE` only a window manager sets (see `x11_window.rs`).
            let (connection, screen) = RustConnection::connect(None).expect("the X server answers");
            let root = connection.setup().roots[screen].root;
            let probe = connection.generate_id().expect("an id");
            connection
                .create_window(
                    x11rb::COPY_DEPTH_FROM_PARENT,
                    probe,
                    root,
                    0,
                    0,
                    10,
                    10,
                    0,
                    WindowClass::INPUT_OUTPUT,
                    x11rb::COPY_FROM_PARENT,
                    &CreateWindowAux::new(),
                )
                .expect("request");
            let wm_state = connection
                .intern_atom(false, b"WM_STATE")
                .expect("request")
                .reply()
                .expect("an atom")
                .atom;
            let deadline = Instant::now() + PATIENCE;
            loop {
                // Mapped again until it is managed: a map before the window
                // manager redirected the root's maps is not one it hears of.
                let _ = connection.map_window(probe);
                let _ = connection.flush();
                std::thread::sleep(Duration::from_millis(20));
                if connection
                    .get_property(false, probe, wm_state, wm_state, 0, 2)
                    .ok()
                    .and_then(|cookie| cookie.reply().ok())
                    .is_some_and(|reply| reply.value_len > 0)
                {
                    break;
                }
                assert!(Instant::now() < deadline, "timed out waiting for openbox");
            }
            connection.destroy_window(probe).expect("request");
            connection.flush().expect("flush");
            Some(manager)
        }
    }

    impl Drop for WindowManager {
        fn drop(&mut self) {
            let _ = Command::new("kill")
                .args(["-KILL", "--", &format!("-{}", self.0.id())])
                .status();
            let _ = self.0.wait();
        }
    }

    /// A live region is announced when its own label changes, when a label
    /// inside it changes and when it appears, which is a snack bar's shape (a
    /// status); a region that is off says nothing.
    fn a_live_region_is_announced_with_its_text(session: &Session) {
        let name = session.marked("Live regions");
        let mut fixture = Fixture::new(&name);
        fixture
            .add(Some(1), 2, (10.0, 10.0, 200.0, 30.0), |c| {
                c.set_label("Idle");
                c.set_live_region(LiveSetting::Polite);
            })
            .add(Some(1), 3, (10.0, 50.0, 200.0, 30.0), |c| {
                c.set_live_region(LiveSetting::Assertive);
            })
            .add(Some(3), 4, (10.0, 50.0, 200.0, 30.0), |c| {
                c.set_label("No errors");
            })
            .add(Some(1), 5, (10.0, 90.0, 200.0, 30.0), |c| {
                c.set_role(SemanticsRole::Timer);
                c.set_label("0:00");
            });
        fixture.owner.flush();
        let _ = session.window(&name);

        let (saved, error, archived, tick) = (
            session.marked("Saved"),
            session.marked("Email is invalid"),
            session.marked("Archived"),
            session.marked("0:01"),
        );
        let heard = session.hear(|| {
            fixture
                .change(2, |c| c.set_label(saved.as_str()))
                .change(4, |c| c.set_label(error.as_str()))
                .change(5, |c| c.set_label(tick.as_str()))
                .add(Some(1), 6, (0.0, 250.0, 400.0, 50.0), |c| {
                    c.set_role(SemanticsRole::Status);
                })
                .add(Some(6), 7, (10.0, 260.0, 200.0, 30.0), |c| {
                    c.set_label(archived.as_str());
                });
            fixture.owner.flush();
        });
        let mut heard = heard.marked(&session.nonce);
        heard.sort();
        let mut expected = vec![(1, saved), (2, error), (1, archived)];
        expected.sort();
        assert_eq!(heard, expected);
    }

    /// An announcement is heard at its urgency, and again when it repeats.
    fn an_announcement_is_heard_at_its_urgency(session: &Session) {
        let name = session.marked("Announcements");
        let mut fixture = Fixture::new(&name);
        let ids = SemanticsIdentitySource::default()
            .allocate(2)
            .expect("a fresh source has identities");
        let announcements = Announcements::new(ids[0], ids[1]);
        announcements.set_listening(true);
        fixture.owner.set_announcements(announcements.clone());
        fixture.owner.flush();
        let announcer = announcements.announcer(Arc::new(|| {}));
        let _ = session.window(&name);

        let (copied, lost) = (session.marked("Copied"), session.marked("Connection lost"));
        let heard = session.hear(|| {
            announcer
                .announce(&copied, Urgency::Polite)
                .expect("the announcement is accepted");
            announcer
                .announce(&lost, Urgency::Assertive)
                .expect("the announcement is accepted");
            fixture.owner.flush();
            announcer
                .announce(&copied, Urgency::Polite)
                .expect("the announcement is accepted");
            fixture.owner.flush();
        });
        let heard = heard.marked(&session.nonce);
        let polite: Vec<&str> = heard
            .iter()
            .filter(|(politeness, _)| *politeness == 1)
            .map(|(_, text)| text.trim_end_matches('\u{200B}'))
            .collect();
        let assertive: Vec<&str> = heard
            .iter()
            .filter(|(politeness, _)| *politeness == 2)
            .map(|(_, text)| text.as_str())
            .collect();
        assert_eq!(polite, [copied.as_str(), copied.as_str()], "{heard:?}");
        assert_eq!(assertive, [lost.as_str()], "{heard:?}");
    }

    /// A page pushed over another, and the page a pop uncovers, are heard by
    /// name, politely: AT-SPI has no notice of a new screen, so the owner
    /// speaks the route (ADR-0204 §5).
    fn a_route_change_is_heard_by_its_name(session: &Session) {
        let name = session.marked("Routes");
        let mut fixture = Fixture::new(&name);
        let ids = SemanticsIdentitySource::default()
            .allocate(2)
            .expect("a fresh source has identities");
        let announcements = Announcements::new(ids[0], ids[1]);
        announcements.set_listening(true);
        fixture.owner.set_announcements(announcements);
        let (home, settings) = (session.marked("Home"), session.marked("Settings"));
        let page = |label: &str| {
            let label = label.to_owned();
            move |c: &mut SemanticsConfiguration| {
                c.set_scopes_route(true);
                c.set_names_route(true);
                c.set_label(label);
            }
        };
        fixture.add(Some(1), 2, (0.0, 0.0, 400.0, 300.0), page(&home));
        fixture.owner.flush();
        let _ = session.window(&name);

        let heard = session.hear(|| {
            fixture.add(Some(1), 3, (0.0, 0.0, 400.0, 300.0), page(&settings));
            fixture.owner.flush();
            let (window, pushed) = (fixture.id_of(1), fixture.id_of(3));
            fixture.owner.remove_child(window, pushed);
            fixture.owner.remove(pushed);
            fixture.owner.flush();
        });
        let marked = heard.marked(&session.nonce);
        let polite: Vec<&str> = marked
            .iter()
            .filter(|(politeness, _)| *politeness == 1)
            .map(|(_, text)| text.as_str())
            .collect();
        assert_eq!(polite, [settings.as_str(), home.as_str()], "{heard:?}");
    }

    /// Once the window is the active one, each move of the tree's focus is
    /// heard on the node that took it.
    fn focus_follows_the_tree_once_the_window_is_active(session: &Session) {
        let name = session.marked("Focus");
        let mut fixture = Fixture::new(&name);
        for (index, label, top) in [(2, "First", 10.0), (3, "Second", 50.0)] {
            fixture.add(Some(1), index, (10.0, top, 100.0, 30.0), |c| {
                c.set_role(SemanticsRole::Button);
                c.set_label(label);
                c.add_action(
                    SemanticsAction::Focus,
                    flui_semantics::SemanticsActionHandler::new(|_| {}),
                );
                c.set_focused(index == 2);
            });
        }
        fixture.owner.flush();
        let window = session.window(&name);
        let second = block_on(async {
            let buttons = children(&session.bus, &window).await;
            buttons[1].inner().path().to_string()
        });
        fixture.activate();

        let heard = session.hear(|| {
            fixture
                .change(2, |c| c.set_focused(false))
                .change(3, |c| c.set_focused(true));
            fixture.owner.flush();
        });
        assert_eq!(heard.focused, [second]);
    }
}
