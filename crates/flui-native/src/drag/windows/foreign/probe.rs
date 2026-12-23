//! Temporary: what COM's own wait serves on a real Windows.
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::CoWaitForMultipleHandles;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows_core::w;

use super::testing::{Conduct, SourceThread};
use crate::owner::windows::com_apartment::ComApartment;
use crate::owner::windows::control::wake::OwnerWake;
use crate::owner::windows::deadline_wait::wait_running_messages;

static TICKS: AtomicUsize = AtomicUsize::new(0);
extern "system" fn tick(_: HWND, _: u32, _: usize, _: u32) {
    TICKS.fetch_add(1, Ordering::SeqCst);
}

fn window() -> HWND {
    unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0), w!("STATIC"), w!(""), WINDOW_STYLE(0),
            0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None,
        )
    }
    .unwrap()
}
fn alive(w: HWND) -> bool {
    unsafe { IsWindow(Some(w)) }.as_bool()
}

#[test]
fn what_coms_wait_serves() {
    let _apartment = ComApartment::enter().unwrap();
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(40));
        eprintln!("PROBE gave up");
        std::process::exit(3);
    });
    for flags in [0_u32, 4, 8, 0x10, 0x14, 0x18, 0x1c, 99] {
        let never = OwnerWake::try_new().unwrap();
        let (sent, posted, timed) = (window(), window(), window());
        TICKS.store(0, Ordering::SeqCst);
        unsafe { SetTimer(Some(timed), 1, 20, Some(tick)) };
        unsafe { PostMessageW(Some(posted), WM_CLOSE, WPARAM(0), LPARAM(0)) }.unwrap();
        let to = sent.0 as usize;
        let sender = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            let at = Instant::now();
            let r = unsafe {
                SendMessageTimeoutW(HWND(to as *mut _), WM_CLOSE, WPARAM(0), LPARAM(0), SMTO_NORMAL, 600, None)
            };
            (r.0, at.elapsed())
        });
        let started = Instant::now();
        let result = if flags == 99 {
            while started.elapsed() < Duration::from_secs(1) {
                wait_running_messages(never.handle(), Duration::from_millis(100));
            }
            "own loop".to_owned()
        } else {
            format!("{:?}", unsafe { CoWaitForMultipleHandles(flags, 1000, &[never.handle()]) })
        };
        let took = started.elapsed();
        let (alive_sent, alive_posted) = (alive(sent), alive(posted));
        let answered = sender.join().unwrap();
        let line = format!(
            "PROBE flags {flags:#x}: {result} after {took:?}; sent served {} answer {answered:?}; posted served {}; timer ticks {}\n",
            !alive_sent, !alive_posted, TICKS.load(Ordering::SeqCst)
        );
        eprint!("{line}");
        for w in [sent, posted, timed] {
            let _ = unsafe { DestroyWindow(w) };
        }
    }
    for pumped in [false, true] {
        let thread = SourceThread::start(Conduct::default());
        let object = super::ForeignObject::try_new(&thread.proxy()).unwrap();
        let mut thread = thread;
        thread.let_go();
        let started = Instant::now();
        drop(object);
        let never = OwnerWake::try_new().unwrap();
        while started.elapsed() < Duration::from_secs(1) && thread.source.log().is_empty() {
            if pumped {
                wait_running_messages(never.handle(), Duration::from_millis(10));
            } else {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        eprintln!("PROBE released while pumped {pumped}: {:?} after {:?}", thread.source.log(), started.elapsed());
    }
    panic!("done");
}
