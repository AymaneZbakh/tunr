//! Checks whether DWM's acrylic blur can see libmpv's video: plays a test
//! pattern in two windows (D3D11 flip model on, then off), each with an
//! acrylic popup over it, then saves a screenshot. Closes itself.
//!
//!     cargo run --example backdrop_probe

#[cfg(windows)]
fn main() {
    probe::run();
}

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
mod probe {
    use std::ffi::{c_char, c_int, c_void, CString};
    use std::time::{Duration, Instant};

    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{GetStockObject, BLACK_BRUSH, HBRUSH};
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    unsafe extern "system" fn plain(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        match msg {
            WM_NCHITTEST => -1,
            WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
            _ => DefWindowProcW(hwnd, msg, w, l),
        }
    }

    unsafe fn class(name: &str) -> Vec<u16> {
        let n = wide(name);
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: 0,
            lpfnWndProc: Some(plain),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: GetModuleHandleW(std::ptr::null()),
            hIcon: std::ptr::null_mut(),
            hCursor: std::ptr::null_mut(),
            hbrBackground: GetStockObject(BLACK_BRUSH) as HBRUSH,
            lpszMenuName: std::ptr::null(),
            lpszClassName: n.as_ptr(),
            hIconSm: std::ptr::null_mut(),
        };
        RegisterClassExW(&wc);
        n
    }

    #[repr(C)]
    struct Accent {
        state: u32,
        flags: u32,
        gradient: u32,
        animation: u32,
    }
    #[repr(C)]
    struct Data {
        attribute: u32,
        data: *mut c_void,
        size: usize,
    }

    #[link(name = "dwmapi")]
    extern "system" {
        fn DwmSetWindowAttribute(hwnd: HWND, attr: u32, value: *const c_void, size: u32) -> i32;
    }

    unsafe fn acrylic(hwnd: HWND) -> i32 {
        let v: u32 = 2;
        DwmSetWindowAttribute(hwnd, 33, (&v as *const u32).cast(), 4);
        let user32 = GetModuleHandleW(wide("user32.dll").as_ptr());
        let Some(p) = GetProcAddress(user32, c"SetWindowCompositionAttribute".as_ptr().cast()) else { return -1 };
        let f: unsafe extern "system" fn(HWND, *mut Data) -> i32 = std::mem::transmute(p);
        let mut a = Accent { state: 4, flags: 0, gradient: 0x401f1a18, animation: 0 };
        let mut d = Data { attribute: 19, data: (&mut a as *mut Accent).cast(), size: std::mem::size_of::<Accent>() };
        f(hwnd, &mut d)
    }

    type Create = unsafe extern "C" fn() -> *mut c_void;
    type SetOpt = unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> c_int;
    type Init = unsafe extern "C" fn(*mut c_void) -> c_int;
    type Command = unsafe extern "C" fn(*mut c_void, *mut *const c_char) -> c_int;

    pub fn run() {
        let dll = std::env::current_exe().unwrap().parent().unwrap().parent().unwrap().join("libmpv-2.dll");
        // SAFETY: loading the project's own libmpv build.
        let lib = unsafe { libloading::Library::new(&dll) }.expect("libmpv-2.dll next to target/debug");
        unsafe {
            let create: libloading::Symbol<Create> = lib.get(b"mpv_create\0").unwrap();
            let set: libloading::Symbol<SetOpt> = lib.get(b"mpv_set_option_string\0").unwrap();
            let init: libloading::Symbol<Init> = lib.get(b"mpv_initialize\0").unwrap();
            let command: libloading::Symbol<Command> = lib.get(b"mpv_command\0").unwrap();
            let host_class = class("ProbeHost");
            let popup_class = class("ProbePopup");
            let mut keep = Vec::new();
            for (i, flip) in ["yes", "no"].into_iter().enumerate() {
                let x = 60 + i as i32 * 660;
                let host = CreateWindowExW(
                    WS_EX_TOPMOST,
                    host_class.as_ptr(),
                    std::ptr::null(),
                    WS_POPUP | WS_VISIBLE,
                    x,
                    80,
                    640,
                    360,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    GetModuleHandleW(std::ptr::null()),
                    std::ptr::null(),
                );
                let h = create();
                let opt = |k: &str, v: &str| {
                    let (k, v) = (CString::new(k).unwrap(), CString::new(v).unwrap());
                    set(h, k.as_ptr(), v.as_ptr())
                };
                opt("wid", &(host as isize).to_string());
                opt("vo", "gpu-next");
                opt("gpu-api", "d3d11");
                opt("d3d11-flip", flip);
                opt("hwdec", "auto-safe");
                opt("loop-file", "inf");
                println!("flip={flip} init={}", init(h));
                let a = CString::new("loadfile").unwrap();
                let b = CString::new("av://lavfi:testsrc2=size=1280x720:rate=30").unwrap();
                let mut args = [a.as_ptr(), b.as_ptr(), std::ptr::null()];
                println!("flip={flip} loadfile={}", command(h, args.as_mut_ptr()));
                let p = CreateWindowExW(
                    WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
                    popup_class.as_ptr(),
                    std::ptr::null(),
                    WS_POPUP,
                    x + 80,
                    80 + 220,
                    480,
                    90,
                    host,
                    std::ptr::null_mut(),
                    GetModuleHandleW(std::ptr::null()),
                    std::ptr::null(),
                );
                println!("flip={flip} acrylic={}", acrylic(p));
                ShowWindow(p, SW_SHOWNOACTIVATE);
                keep.push((host, p, h));
            }
            let end = Instant::now() + Duration::from_secs(8);
            let mut msg: MSG = std::mem::zeroed();
            while Instant::now() < end {
                while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            let destroy: libloading::Symbol<unsafe extern "C" fn(*mut c_void)> = lib.get(b"mpv_terminate_destroy\0").unwrap();
            for (host, p, h) in keep {
                destroy(h);
                DestroyWindow(p);
                DestroyWindow(host);
            }
        }
    }
}
