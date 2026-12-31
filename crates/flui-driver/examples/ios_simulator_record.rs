//! Records the Simulator's windows of one device as the Mac's accessibility API serves them, into
//! the JSON of `flui_driver::testing::SimulatorRecording`: the form the iOS Simulator lane's
//! recorded fixtures take (`tests/ios/`), read through the lane's own Mac reader.
//!
//! ```text
//! cargo run -p flui-driver --locked --example ios_simulator_record -- \
//!     <udid> <out.json> <what the device shows> [<bundle> <app> <scenario app> [<focus>]]
//! ```
//!
//! With a bundle identifier, a simulator `.app` and a scenario app (`controls`, `roles`, …, as
//! `FLUI_DRIVER_SCENARIO_APP` picks one), the app is installed and started through the lane, and
//! its window's placement and its own tree go into the recording beside the windows; `<focus>`
//! names an identifier whose node is tapped first, through the app's own input path, so a text
//! field takes focus and brings the soft keyboard up. Without them the recording holds the windows alone. The
//! process takes the Accessibility permission; the device's window must be on screen. macOS
//! only: on any other host this example is empty.

#[cfg(target_os = "macos")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use std::process::Command;
    use std::time::Duration;

    use flui_driver::lane::ios_simulator::accessibility::window_title;
    use flui_driver::lane::ios_simulator::device::{self, Udid};
    use flui_driver::lane::ios_simulator::xcrun::HostXcrun;
    use flui_driver::lane::ios_simulator::{self, SimulatorApp, xcode};
    use flui_driver::testing::{
        RecordedDevice, SimulatorRecording, record_simulator_windows, wait_for_committed_window,
    };
    use flui_driver::{GestureOptions, InputPath, InputPolicy, Locator, TapParams, method};

    let args: Vec<String> = std::env::args().skip(1).collect();
    let (Some(udid), Some(out), Some(shows)) = (args.first(), args.get(1), args.get(2)) else {
        return Err(Box::<dyn std::error::Error>::from(
            "usage: ios_simulator_record <udid> <out.json> <shows> [<bundle> <app> <scenario> \
             [<focus>]]",
        ));
    };
    let udid = Udid::try_new(udid.as_str())?;
    let listed = Command::new("xcrun")
        .args(["simctl", "list", "devices", "--json"])
        .output()?;
    let simulators = device::parse_devices(&listed.stdout)?;
    let simulator = device::choose(&simulators, &udid)?.clone();
    let listing: serde_json::Value = serde_json::from_slice(&listed.stdout)?;
    let device_type = listing["devices"][&simulator.runtime]
        .as_array()
        .and_then(|entries| {
            entries
                .iter()
                .find(|entry| entry["udid"].as_str() == Some(udid.as_str()))
        })
        .and_then(|entry| entry["deviceTypeIdentifier"].as_str())
        .unwrap_or_default()
        .to_owned();
    // As `simctl` prints it.
    let state = simulator.state.to_string();
    let printed = Command::new("xcodebuild").arg("-version").output()?;
    let printed = String::from_utf8_lossy(&printed.stdout).into_owned();
    let version = xcode::parse_version(&printed).ok_or("`xcodebuild -version` printed no Xcode")?;
    let major = version
        .version
        .split('.')
        .next()
        .and_then(|major| major.parse::<u32>().ok())
        .unwrap_or_default();
    let host = if major >= 27 {
        "DeviceHub"
    } else {
        "Simulator"
    };

    let mut placement = None;
    let mut app = None;
    let mut driver = None;
    if let (Some(bundle), Some(bundle_path), Some(scenario)) =
        (args.get(3), args.get(4), args.get(5))
    {
        let started = SimulatorApp::try_new(bundle.as_str())?
            .app_bundle(bundle_path.as_str())
            .env("FLUI_DRIVER_SCENARIO_APP", scenario.as_str())?;
        let mut session = ios_simulator::launch(
            Box::new(HostXcrun::new()),
            &udid,
            &started,
            Duration::from_secs(90),
        )?;
        wait_for_committed_window(&mut session, Duration::from_secs(90))?;
        if let Some(focus) = args.get(6) {
            let options = GestureOptions::default().via(InputPolicy::require(InputPath::Synthetic));
            let tap = TapParams::new(Locator::identifier(focus.as_str())).options(options);
            session.main_window()?.act::<method::ElementTap>(tap)?;
        }
        // A tap's focus and the keyboard it brings settle, and the bridge serves them, before
        // the windows are read.
        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0634: the Simulator raises its keyboard over some time and tells the app alone"
        )]
        std::thread::sleep(Duration::from_secs(3));
        let mut window = session.main_window()?;
        placement = Some(window.placement()?);
        app = Some(window.read()?);
        driver = Some(session);
    }
    let windows = record_simulator_windows(&window_title(&simulator))?;
    drop(driver);
    let recording = SimulatorRecording {
        host: host.to_owned(),
        xcode: printed.split_whitespace().collect::<Vec<&str>>().join(" "),
        device: RecordedDevice::new(
            udid.as_str(),
            simulator.name.as_str(),
            simulator.runtime.as_str(),
            device_type,
            state,
        ),
        shows: shows.clone(),
        placement,
        app,
        windows,
    };
    let mut json = serde_json::to_string_pretty(&recording)?;
    json.push('\n');
    std::fs::write(out, json)?;
    eprintln!(
        "recorded {} window(s) of {} into {out}",
        recording.windows.len(),
        window_title(&simulator)
    );
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn main() {}
