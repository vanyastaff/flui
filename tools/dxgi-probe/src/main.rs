use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::DirectComposition::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(h, m, w, l) }
}
fn pump() {
    unsafe {
        let mut m = MSG::default();
        while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
            DispatchMessageW(&m);
        }
    }
}
fn rest(ms: u64) {
    let t = Instant::now();
    while t.elapsed() < Duration::from_millis(ms) {
        pump();
        std::thread::sleep(Duration::from_millis(2));
    }
}
fn take(h: HANDLE) -> bool {
    unsafe { WaitForSingleObject(h, 0) == WAIT_OBJECT_0 }
}
fn drain(h: HANDLE) -> u32 {
    let mut n = 0;
    while n < 40 && take(h) {
        n += 1;
    }
    n
}
const FLAGS: DXGI_SWAP_CHAIN_FLAG = DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT;
struct Gpu { factory: IDXGIFactory4, device: ID3D12Device, queue: ID3D12CommandQueue }
struct Chain { raw: IDXGISwapChain3, room: HANDLE, _dcomp: Option<(IDCompositionDevice, IDCompositionTarget, IDCompositionVisual)> }
impl Gpu {
    fn new() -> Self {
        unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).unwrap();
            let warp: IDXGIAdapter = factory.EnumWarpAdapter().unwrap();
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&warp, D3D_FEATURE_LEVEL_11_0, &mut device).unwrap();
            let device = device.unwrap();
            let queue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() }).unwrap();
            Self { factory, device, queue }
        }
    }
    fn idle(&self) {
        unsafe {
            let f: ID3D12Fence = self.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            self.queue.Signal(&f, 1).unwrap();
            let e = CreateEventW(None, false, false, None).unwrap();
            f.SetEventOnCompletion(1, e).unwrap();
            WaitForSingleObject(e, 5000);
            let _ = CloseHandle(e);
        }
    }
    fn chain(&self, hwnd: HWND, comp: bool, latency: u32) -> Chain {
        unsafe {
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: 200, Height: 200, Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT, BufferCount: latency + 1,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                AlphaMode: if comp { DXGI_ALPHA_MODE_PREMULTIPLIED } else { DXGI_ALPHA_MODE_IGNORE },
                Flags: FLAGS.0 as u32, ..Default::default()
            };
            let (raw, dcomp) = if comp {
                let raw = self.factory.CreateSwapChainForComposition(&self.queue, &desc, None).unwrap();
                let d: IDCompositionDevice = DCompositionCreateDevice(None).unwrap();
                let t = d.CreateTargetForHwnd(hwnd, true).unwrap();
                let v = d.CreateVisual().unwrap();
                v.SetContent(&raw).unwrap();
                t.SetRoot(&v).unwrap();
                d.Commit().unwrap();
                (raw, Some((d, t, v)))
            } else {
                (self.factory.CreateSwapChainForHwnd(&self.queue, hwnd, &desc, None, None).unwrap(), None)
            };
            let raw: IDXGISwapChain3 = raw.cast().unwrap();
            raw.SetMaximumFrameLatency(latency).unwrap();
            let room = raw.GetFrameLatencyWaitableObject();
            Chain { raw, room, _dcomp: dcomp }
        }
    }
}
impl Chain {
    fn present(&self) { let r = unsafe { self.raw.Present(1, DXGI_PRESENT(0)) }; if r.is_err() { println!("    present: {r:?}"); } }
    fn resize(&self, gpu: &Gpu, latency: u32, size: u32) {
        gpu.idle();
        unsafe {
            self.raw.ResizeBuffers(latency + 1, size, size, DXGI_FORMAT_B8G8R8A8_UNORM, FLAGS).unwrap();
            self.raw.SetMaximumFrameLatency(latency).unwrap();
        }
    }
}
fn window() -> HWND {
    unsafe {
        CreateWindowExW(WINDOW_EX_STYLE(0), w!("probe"), w!("probe"), WS_OVERLAPPEDWINDOW | WS_VISIBLE, 50, 50, 300, 300, None, None, Some(GetModuleHandleW(None).unwrap().into()), None).unwrap()
    }
}
fn main() {
    unsafe {
        RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(proc), hInstance: GetModuleHandleW(None).unwrap().into(), lpszClassName: w!("probe"), ..Default::default() });
    }
    let gpu = Gpu::new();
    for comp in [false, true] {
        println!("== composition: {comp}");
        let hwnd = window();
        rest(200);
        let c = gpu.chain(hwnd, comp, 2);
        println!("  latency 2, new: tokens {}", drain(c.room));
        c.present(); c.present(); rest(300);
        println!("  after 2 presents and a rest: tokens {}", drain(c.room));
        c.present(); rest(200);
        println!("  after 1 present: tokens {}", drain(c.room));
        // give both back: two presents without a wait
        c.present(); rest(200);
        // now one token in the semaphore
        c.present(); rest(200);
        println!("  2 presents unwaited: tokens {}", drain(c.room));
        // all tokens are held by us (0 in it). Present twice -> 2 tokens, then lower
        c.present(); c.present(); rest(300);
        let before = c.room;
        c.resize(&gpu, 1, 200);
        let again = unsafe { c.raw.GetFrameLatencyWaitableObject() };
        println!("  lowered to 1: same object {}", unsafe { CompareObjectHandles(before, again) }.as_bool());
        rest(200);
        println!("  lowered with 2 in it: tokens {}", drain(c.room));
        c.present(); rest(200);
        println!("  at 1, after 1 present: tokens {}", drain(c.room));
        c.present(); c.present(); rest(300);
        println!("  at 1, after 2 presents: tokens {}", drain(c.room));
        // raise with nothing in it
        c.resize(&gpu, 2, 200); rest(100);
        println!("  raised to 2 with none in it: tokens {}", drain(c.room));
        c.resize(&gpu, 3, 200); rest(100);
        println!("  raised to 3 with none in it: tokens {}", drain(c.room));
        c.resize(&gpu, 2, 200); rest(100);
        println!("  lowered to 2 with none in it: tokens {}", drain(c.room));
        c.resize(&gpu, 3, 200); rest(100);
        println!("  raised to 3 again: tokens {}", drain(c.room));
        c.resize(&gpu, 3, 240); rest(100);
        let again = unsafe { c.raw.GetFrameLatencyWaitableObject() };
        println!("  resized at 3: tokens {}, same object {}", drain(c.room), unsafe { CompareObjectHandles(before, again) }.as_bool());
        // a present in the chain as it is resized
        c.present(); c.resize(&gpu, 3, 200); rest(200);
        println!("  resized right after a present: tokens {}", drain(c.room));
        // hidden
        unsafe { let _ = ShowWindow(hwnd, SW_HIDE); }
        rest(200);
        let t = Instant::now();
        c.present();
        println!("  hidden: a present took {:?}", t.elapsed());
        rest(300);
        println!("  hidden, after 1 present: tokens {}", drain(c.room));
        unsafe { let _ = ShowWindow(hwnd, SW_SHOWMINIMIZED); }
        rest(300);
        c.present(); rest(300);
        println!("  minimized, after 1 present: tokens {}", drain(c.room));
        unsafe { let _ = ShowWindow(hwnd, SW_RESTORE); }
        rest(300);
        // steady state: how fast does a token come back
        c.resize(&gpu, 1, 200); rest(100); drain(c.room);
        let mut times = vec![];
        for _ in 0..30 {
            c.present();
            let t = Instant::now();
            let r = unsafe { WaitForSingleObject(c.room, 1000) };
            times.push((r == WAIT_OBJECT_0, t.elapsed().as_micros()));
        }
        println!("  waits after a present at 1: {:?}", &times);
        // destroyed with a present in it
        c.present();
        let mut dup = HANDLE::default();
        unsafe { let p = GetCurrentProcess(); DuplicateHandle(p, c.room, p, &mut dup, 0, false, DUPLICATE_SAME_ACCESS).unwrap(); }
        drain(dup);
        let room = c.room;
        gpu.idle();
        drop(c);
        unsafe { let _ = CloseHandle(room); }
        rest(300);
        println!("  destroyed: tokens {}", drain(dup));
        unsafe { let _ = DestroyWindow(hwnd); }
    }
}
