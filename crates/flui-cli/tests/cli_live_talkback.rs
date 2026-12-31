//! The counter used by ear on an Android emulator: TalkBack reads the app `flui create` makes to
//! a person who has a keyboard and never sees the screen. They find Increment, press it, and hear
//! the count it raised.
//!
//! `FLUI_CLI_TALKBACK_EMULATOR` names the emulator (`emulator-5554`), of an image that carries
//! TalkBack and lets `adb` be root, such as `google_apis`; without it the test is skipped. The
//! test writes TalkBack's settings on that emulator and switches it on, so it is one nobody uses.

use std::io::Write as _;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::json;
use tempfile::TempDir;

use crate::cli_live_agent::{Edits, connect, count, counter_project, launch};

const PACKAGE: &str = "com.google.android.marvin.talkback";

/// The counter's package.
const APP: &str = "com.test.flui_live_talkback";

/// TalkBack's settings before its first start, which then opens no tutorial. What they leave out it
/// fills in as it starts.
const SETTINGS: &str = r#"<?xml version="1.0" encoding="utf-8" standalone="yes" ?>
<map>
    <boolean name="first_time_user" value="false" />
</map>
"#;

/// The setting from which on its log says each thing it speaks.
const LOG_LEVEL: &str = r#"<string name="pref_log_level">2</string>"#;

/// The keyboard's name on the emulator.
const KEYBOARD: &str = "FLUI Test Keyboard";

/// How long TalkBack takes to answer its first key, on a runner whose emulator shares its cores.
const START: Duration = Duration::from_secs(90);

/// How long it takes to begin to speak after a key. It says nothing where a key moves nowhere.
const ANSWER: Duration = Duration::from_secs(10);

/// How often its log is looked at.
const LOOK: Duration = Duration::from_millis(250);

/// How long it is silent once it has said what a key asked.
const PAUSE: Duration = Duration::from_millis(1500);

/// The keys of Linux's input codes that TalkBack's default keymap takes with Alt.
#[derive(Debug, Clone, Copy)]
enum Key {
    /// The next item.
    Right = 106,
    /// The one before.
    Left = 105,
    /// Presses the item TalkBack stands on.
    Enter = 28,
}

const LEFT_ALT: u16 = 56;

/// `adb` for one emulator.
struct Adb(String);

impl Adb {
    fn command(&self) -> Command {
        let mut command = Command::new("adb");
        command.arg("-s").arg(&self.0);
        command
    }

    fn run(&self, arguments: &[&str]) -> String {
        let output = self
            .command()
            .args(arguments)
            .stdin(Stdio::null())
            .output()
            .expect("adb is on PATH");
        let said = String::from_utf8_lossy(&output.stdout).into_owned();
        assert!(
            output.status.success(),
            "adb {arguments:?}: {said}{}",
            String::from_utf8_lossy(&output.stderr)
        );
        said
    }

    fn shell(&self, script: &str) -> String {
        self.run(&["shell", script])
    }
}

fn switch_on(adb: &Adb) {
    adb.shell(&format!(
        "settings put secure enabled_accessibility_services \
         {PACKAGE}/{PACKAGE}.TalkBackService && settings put secure accessibility_enabled 1"
    ));
}

/// Leaves TalkBack stopped, with settings its log says each thing it speaks by, and allowed to send
/// notifications: a first start asks for that in a window over the app.
///
/// It drops a log level it finds as it starts for the first time, so it starts once without one. The
/// settings are written while it is stopped: it holds the ones it read, and writes them back.
fn prepare(adb: &Adb) {
    let home = format!("/data/user_de/0/{PACKAGE}");
    let settings = format!("{home}/shared_prefs/{PACKAGE}_preferences.xml");
    let write = |how: &str| {
        adb.shell(&format!(
            "set -e; am force-stop {PACKAGE}; mkdir -p {home}/shared_prefs; {how}; \
             chown -R $(stat -c %u:%g {home}) {home}/shared_prefs; \
             restorecon -R {home}/shared_prefs"
        ));
    };
    adb.shell(&format!(
        "pm grant {PACKAGE} android.permission.POST_NOTIFICATIONS"
    ));
    write(&format!("echo '{SETTINGS}' > {settings}"));
    switch_on(adb);
    // Android writes them anew beside the old ones, which stay as `.bak` until the new are whole.
    let written = format!("[ -e {settings}.bak ] || cat {settings} || true");
    let deadline = Instant::now() + START;
    while !adb.shell(&written).contains("\"app_version\"") {
        assert!(Instant::now() < deadline, "TalkBack does not start");
        std::thread::sleep(Duration::from_millis(500));
    }
    adb.shell("settings delete secure enabled_accessibility_services");
    write(&format!(
        "[ ! -e {settings}.bak ] || mv {settings}.bak {settings}; \
         sed -i 's#</map>#{LOG_LEVEL}</map>#' {settings}"
    ));
}

/// TalkBack on an emulator and the keyboard of the person who listens to it, both gone with the
/// test.
struct TalkBack<'a> {
    adb: &'a Adb,
    /// The last line of its log heard, with its time.
    heard: Option<String>,
    keyboard: Child,
    keys: ChildStdin,
}

impl<'a> TalkBack<'a> {
    /// TalkBack, once it answers a key, and what it said to it. `adb` is root.
    ///
    /// What it says as it starts is no sign: on an image where it never ran it says "TalkBack on"
    /// before its speech engine is there, and drops it. An app that is in front already gives it
    /// nothing more to say until the person asks.
    fn start(adb: &'a Adb) -> (Self, Vec<String>) {
        prepare(adb);

        let mut keyboard = adb
            .command()
            .args(["shell", "uinput", "-"])
            .stdin(Stdio::piped())
            .spawn()
            .expect("adb is on PATH");
        let keys = keyboard.stdin.take().expect("BUG: stdin is piped");
        let mut reader = Self {
            adb,
            heard: None,
            keyboard,
            keys,
        };
        // The numbers are `UI_SET_EVBIT` with `EV_KEY` and `UI_SET_KEYBIT`: API 34 takes no names.
        // Android takes a device for a keyboard by its letters, so it has every key of one.
        reader.tell(&json!({
            "id": 1,
            "command": "register",
            "name": KEYBOARD,
            "vid": 0x18d1,
            "pid": 0xabcd,
            "bus": "usb",
            "configuration": [
                { "type": 100, "data": [1] },
                { "type": 101, "data": (1..=120).collect::<Vec<u16>>() },
            ],
        }));
        let deadline = Instant::now() + START;
        while !adb.shell("dumpsys input").contains(KEYBOARD) {
            assert!(Instant::now() < deadline, "the emulator took no keyboard");
            std::thread::sleep(Duration::from_millis(500));
        }

        switch_on(adb);
        let deadline = Instant::now() + START;
        loop {
            let said = reader.press(Key::Right);
            if !said.is_empty() {
                return (reader, said);
            }
            if Instant::now() >= deadline {
                reader.show();
                panic!("TalkBack answers no key");
            }
        }
    }

    /// Prints what tells a TalkBack that does not run, or runs on other settings, from one that has
    /// nothing to say, or reads another window than the app's.
    fn show(&self) {
        eprintln!(
            "{}",
            self.adb.shell(&format!(
                "dumpsys accessibility | grep -E 'services:|touchExploration' | cut -c1-400; \
                 dumpsys activity activities | grep ResumedActivity; \
                 ps -A -o PID,ETIME,NAME | grep -i talkback; \
                 grep -E 'pref_log_level|first_time_user' \
                 /data/user_de/0/{PACKAGE}/shared_prefs/{PACKAGE}_preferences.xml; \
                 logcat -d -v tag --pid=$(pidof {PACKAGE}) | tail -n 100 | cut -c1-400"
            )),
        );
    }

    fn tell(&mut self, command: &serde_json::Value) {
        writeln!(self.keys, "{command}")
            .and_then(|()| self.keys.flush())
            .expect("the emulator's keyboard takes a command");
    }

    /// Brings the app in front of what TalkBack opened over it, such as its introduction.
    fn faces_the_app(&self) {
        let front = self
            .adb
            .shell("dumpsys activity activities | grep ResumedActivity || true");
        if !front.contains(&format!(" {APP}/")) {
            eprintln!("in front of the app: {}", front.trim());
            self.adb.shell(&format!(
                "am start -W -n $(cmd package resolve-activity --brief {APP} | tail -n 1)"
            ));
        }
    }

    /// What it said since the last look at its log.
    ///
    /// The log is read anew each time, not followed: a `logcat -T 1` left running printed none of the
    /// lines the log held.
    fn hears(&mut self) -> Vec<String> {
        let log = self.adb.shell(&format!(
            "logcat -d -v epoch --pid=$(pidof {PACKAGE}) | grep '{SPEAKING}' || true"
        ));
        let lines: Vec<&str> = log.lines().collect();
        let new = self.heard.as_ref().map_or(0, |heard| {
            let last = lines.iter().rposition(|line| line == heard);
            last.map_or(0, |last| last + 1)
        });
        let said = lines[new..]
            .iter()
            .filter_map(|line| utterance(line))
            .map(str::to_owned)
            .collect();
        if let Some(last) = lines.last() {
            self.heard = Some((*last).to_owned());
        }
        said
    }

    /// Presses Alt with `key`, and hears out what TalkBack says of it.
    fn press(&mut self, key: Key) -> Vec<String> {
        self.faces_the_app();
        let _before = self.hears();
        for (code, down) in [
            (LEFT_ALT, 1),
            (key as u16, 1),
            (key as u16, 0),
            (LEFT_ALT, 0),
        ] {
            // `EV_KEY`, then `EV_SYN`.
            self.tell(&json!({ "id": 1, "command": "inject", "events": [1, code, down, 0, 0, 0] }));
            std::thread::sleep(Duration::from_millis(50));
        }
        let mut said = Vec::new();
        let mut silent_at = Instant::now() + ANSWER;
        while Instant::now() < silent_at {
            std::thread::sleep(LOOK);
            let new = self.hears();
            if !new.is_empty() {
                said.extend(new);
                silent_at = Instant::now() + PAUSE;
            }
        }
        eprintln!("Alt+{key:?}: {said:?}");
        said
    }

    /// Presses Alt with `key` until TalkBack says what `is_it` takes, and says what it said on
    /// the way.
    fn seeks(&mut self, key: Key, what: &str, is_it: impl Fn(&str) -> bool) -> Vec<String> {
        /// More than the items of the counter's screen.
        const ITEMS: usize = 12;
        let mut way = Vec::new();
        for _ in 0..ITEMS {
            way.extend(self.press(key));
            if way.iter().any(|utterance| is_it(utterance)) {
                return way;
            }
        }
        self.show();
        panic!("Alt+{key:?} finds no {what:?}: {way:?}");
    }
}

impl Drop for TalkBack<'_> {
    fn drop(&mut self) {
        for setting in ["enabled_accessibility_services", "accessibility_enabled"] {
            let _ = self
                .adb
                .command()
                .args(["shell", "settings", "delete", "secure", setting])
                .output();
        }
        let _ = self.keyboard.kill();
        let _ = self.keyboard.wait();
    }
}

/// What TalkBack's log says before the text it speaks now.
const SPEAKING: &str = "SpeechControllerImpl: Speaking fragment text ";

/// What a line of TalkBack's log says it speaks now.
fn utterance(line: &str) -> Option<&str> {
    line.split_once(SPEAKING)?
        .1
        .strip_prefix('"')?
        .rsplit_once("\" with spans ")
        .map(|(text, _)| text)
}

/// Whether `word` is among the words of `utterance`.
fn says(utterance: &str, word: &str) -> bool {
    utterance
        .split(|c: char| !c.is_alphanumeric())
        .any(|heard| heard.eq_ignore_ascii_case(word))
}

/// Whether `utterance` tells the count `count`, and not a place in a list, as "1 of 3" does.
fn tells_count(utterance: &str, count: &str) -> bool {
    says(utterance, count) && !says(utterance, "of")
}

#[test]
fn a_line_of_talkbacks_log_says_what_it_speaks() {
    for (line, said) in [
        (
            "V/talkback: SpeechControllerImpl: Speaking fragment text \"Increment, Button\" with \
             spans null for event type:EVENT_TYPE_ACCESSIBILITY",
            Some("Increment, Button"),
        ),
        (
            "V/talkback: SpeechControllerImpl: Speaking fragment text \"say \"yes\"\" with spans \
             null for event null",
            Some("say \"yes\""),
        ),
        (
            "V/talkback: Pipeline: execute() success=true for part=Part= speech= action=SPEAK  \
             text=\"Increment, Button\"  options= queueMode=QUEUE",
            None,
        ),
        (
            "V/talkback: SpeechControllerImpl: No next item, stopping speech queue",
            None,
        ),
    ] {
        assert_eq!(utterance(line), said, "{line}");
    }
}

#[test]
fn the_counter_is_used_by_ear_through_talkback() {
    let Ok(emulator) = std::env::var("FLUI_CLI_TALKBACK_EMULATOR") else {
        eprintln!(
            "skipping the_counter_is_used_by_ear_through_talkback: set \
             FLUI_CLI_TALKBACK_EMULATOR to the id of an emulator nobody uses"
        );
        return;
    };
    let adb = Adb(emulator);
    // Before the app runs: it restarts the emulator's end of `adb`, and what is forwarded goes.
    adb.run(&["root"]);
    adb.run(&["wait-for-device"]);
    assert_eq!(adb.shell("id -u").trim(), "0", "adb is root");

    let workdir = TempDir::new().expect("scaffold workdir");
    let project = counter_project(workdir.path(), "flui_live_talkback");
    let (events, _run, started) = launch(&project, &adb.0, Edits::Ignored, &[]);
    started.unwrap_or_else(|message| panic!("{message}"));
    let mut mcp = connect(&project, None, &events);
    mcp.read_until(&events, "count of 0", |tree| {
        (count(tree) == Some(0)).then_some(())
    });

    let (mut talkback, mut way) = TalkBack::start(&adb);
    way.extend(talkback.seeks(Key::Right, "Increment", |said| says(said, "Increment")));
    assert!(
        way.iter().any(|said| tells_count(said, "0")),
        "the count is read on the way: {way:?}"
    );
    assert!(
        way.iter().any(|said| says(said, "Button")),
        "Increment is a button: {way:?}"
    );
    // The system draws its frame around the cursor in no window whose surface
    // the native renderer took, so FLUI shows its own.
    assert!(
        adb.shell("dumpsys window windows")
            .contains("FLUI screen reader frame"),
        "the window of the frame around TalkBack's node is up"
    );
    talkback.press(Key::Enter);
    mcp.read_until(&events, "count of 1", |tree| {
        (count(tree) == Some(1)).then_some(())
    });
    talkback.seeks(Key::Left, "the new count", |said| tells_count(said, "1"));
}
