//! The answers of servers an application keeps between its runs (ADR-0612),
//! reached through a mounted widget.

use std::cell::OnceCell;
use std::io::{Read as _, Write as _};
use std::net::{SocketAddr, TcpListener};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use flui_app::testing::AppRun;
use flui_app::{AppConfig, AppIdentity, Application};
use flui_native::testing::HeadlessPlatform;
use flui_platform::AppDataDir;
use flui_platform::http::{Http, HttpCapability, HttpRequest, HttpUrl, Keep};
use flui_view::prelude::*;

#[derive(Clone, StatefulView)]
struct Client {
    acquired: Rc<OnceCell<Http>>,
}

impl StatefulView for Client {
    type State = Self;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        self.clone()
    }
}

impl ViewState<Client> for Client {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        let http = ctx
            .capability::<HttpCapability>()
            .expect("a run has a client");
        assert!(self.acquired.set(http).is_ok(), "mounted once");
    }

    fn build(&self, _view: &Client, _ctx: &dyn BuildContext) -> impl IntoView {
        flui_widgets::Text::new("A picture")
    }
}

/// A server whose answers hold for an hour, and how many it gave.
fn server() -> (SocketAddr, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port binds");
    let address = listener.local_addr().expect("an address");
    let answers = Arc::new(AtomicUsize::new(0));
    let given = Arc::clone(&answers);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut request = [0_u8; 2048];
            if !matches!(stream.read(&mut request), Ok(read) if read > 0) {
                continue;
            }
            given.fetch_add(1, Ordering::SeqCst);
            let answer = b"HTTP/1.1 200 OK\r\nCache-Control: max-age=3600\r\n\
                           Content-Length: 5\r\nConnection: close\r\n\r\nround";
            let _ = stream.write_all(answer);
        }
    });
    (address, answers)
}

/// One run of an application, which asks `address` for a picture.
fn run(config: AppConfig, root: &Path, address: SocketAddr) {
    let acquired = Rc::new(OnceCell::new());
    let client = Client {
        acquired: Rc::clone(&acquired),
    };
    let platform = HeadlessPlatform::new().with_data_root(root);
    let run = AppRun::try_start(Application::new().config(config), client, platform)
        .expect("the application starts");
    let http = acquired.get().expect("the root is mounted").clone();
    let url = HttpUrl::try_new(&format!("http://{address}/round.png")).expect("an address");
    let request = HttpRequest::get(url).keep(Keep::OldFirst);
    let body = pollster::block_on(async {
        let answer = http.send(request).await?;
        answer.into_body().into_bytes().await
    });
    assert_eq!(body.as_deref(), Ok(b"round".as_slice()));
    drop(run);
}

/// Where the answers of the application `name` are kept under `root`.
fn folder(root: &Path, name: &str) -> std::path::PathBuf {
    root.join("cache").join(name).join("http")
}

/// The answers in `folder`, each whole.
fn kept_in(folder: &Path) -> usize {
    folder.read_dir().map_or(0, |files| {
        files
            .filter(|file| {
                file.as_ref()
                    .is_ok_and(|file| file.path().extension().is_none())
            })
            .count()
    })
}

/// Red-check: give the run's clients nothing to keep answers in, and the second run asks the server.
/// ```diff
/// src/app/runtime.rs
/// -        *self.kept_answers.borrow_mut() = kept;
/// +        drop(kept);
/// ```
#[test]
fn an_answer_kept_by_one_run_serves_the_next() {
    let root = tempfile::tempdir().expect("a folder");
    let (address, answers) = server();
    let named = || {
        AppConfig::new()
            .application_identity(AppIdentity::try_new("Kept answers").expect("a name"))
            .storage_dir(AppDataDir::try_new("kept").expect("a directory"))
    };
    run(named(), root.path(), address);
    // It is written behind its reader, on the client's thread.
    let since = Instant::now();
    while kept_in(&folder(root.path(), "kept")) == 0 {
        assert!(since.elapsed() < Duration::from_secs(10), "nothing is kept");
        std::thread::sleep(Duration::from_millis(5));
    }
    run(named(), root.path(), address);
    assert_eq!(answers.load(Ordering::SeqCst), 1);

    run(named().kept_answers_limit(0), root.path(), address);
    assert_eq!(answers.load(Ordering::SeqCst), 2, "0 keeps none");

    let nameless = AppConfig::new();
    run(nameless.clone(), root.path(), address);
    run(nameless, root.path(), address);
    assert_eq!(
        answers.load(Ordering::SeqCst),
        4,
        "an application without a name shares its folders"
    );
}
