//! An app launched without a driver's endpoint pays nothing for the driver agent at run time
//! (ADR-0288): while it runs, no thread of the agent's exists, so no endpoint is bound and no
//! conversation is served. The agent's threads are named `flui-agent-*`.

use std::cell::RefCell;
use std::rc::Rc;

use flui_app::testing::HeadlessRun;
use flui_app::{AppConfig, Application, ExitPolicy};
use flui_protocol::launch::ENDPOINT_ENV;
use flui_view::NewWindow;

/// The names of this process's threads, as the system reports them.
fn thread_names() -> Vec<String> {
    std::fs::read_dir("/proc/self/task")
        .expect("Linux lists a process's threads")
        .filter_map(|task| std::fs::read_to_string(task.ok()?.path().join("comm")).ok())
        .map(|name| name.trim_end().to_owned())
        .collect()
}

#[test]
fn an_app_launched_without_an_endpoint_starts_no_agent() {
    assert!(
        std::env::var_os(ENDPOINT_ENV).is_none(),
        "run this test without {ENDPOINT_ENV} set: it is the launch it checks"
    );
    let opened = Rc::new(RefCell::new(false));
    let ready = Rc::clone(&opened);
    let application = Application::new()
        .config(AppConfig::new().exit_policy(ExitPolicy::OnLastWindowClosed))
        .on_ready(move |_, windows| {
            windows
                .expect("the desktop runner hands on_ready the capability")
                .open(NewWindow::new(), flui_widgets::SizedBox::new(10.0, 10.0))
                .expect("a window opens on the headless platform")
                .detach();
            ready.replace(true);
        });
    let run = HeadlessRun::start_resident(application, |_| -> flui_widgets::Text {
        panic!("no main window is opened")
    });
    for _ in 0..8 {
        if !run.open_windows().is_empty() {
            break;
        }
        run.run_owner_turn();
    }
    assert!(*opened.borrow(), "the app is up");
    assert_eq!(run.open_windows().len(), 1, "with its window");

    let agents: Vec<String> = thread_names()
        .into_iter()
        .filter(|name| name.starts_with("flui-agent"))
        .collect();
    assert!(
        agents.is_empty(),
        "an app launched without an endpoint runs agent threads: {agents:?}"
    );

    for window in run.open_windows() {
        assert!(window.simulate_close(), "the window lets the user close it");
    }
    run.run_owner_turn();
    run.join().expect("an ordinary close returns Ok");
}
