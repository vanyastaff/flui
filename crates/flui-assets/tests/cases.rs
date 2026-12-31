//! Run each consumer case after ordinary panics and report named failures.

type Case = (&'static str, fn());

pub fn run_cases(cases: &[Case]) {
    let mut failures = Vec::new();
    for &(name, case) in cases {
        if let Err(payload) = flui_foundation::panic::catch(case) {
            let text = payload
                .payload()
                .downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| payload.payload().downcast_ref::<&str>().copied())
                .unwrap_or("opaque panic payload");
            failures.push(format!("{name}: {text}"));
            drop(payload);
        }
    }
    assert!(
        failures.is_empty(),
        "consumer cases failed:\n{}",
        failures.join("\n")
    );
}
