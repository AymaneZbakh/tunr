//! TUNR as a Windows program: one copy per library, keeping the computer
//! awake while something is being saved, and asking before a close that would
//! cost a recording.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, Runtime};
use ts_rs::TS;

use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0};
use windows_sys::Win32::System::Power::{
    PowerClearRequest, PowerCreateRequest, PowerRequestExecutionRequired, PowerRequestSystemRequired, PowerSetRequest,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, CreateMutexW, SetEvent, WaitForSingleObject, INFINITE, POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, ASFW_ANY};

use crate::media::recordings::CloseWarning;
use crate::state::AppState;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/* ------------------------------------------------------------- one copy */

/// The mutex that says this library is open (0 = not held).
static LOCK: AtomicIsize = AtomicIsize::new(0);

/// Claims the library in `data_dir` for this process. `false`: another TUNR
/// has it open, and was asked to show its window. `show` runs (on its own
/// thread) whenever a later copy asks that of this one.
pub fn claim(data_dir: &Path, show: impl Fn() + Send + 'static) -> bool {
    let id = crate::sources::stable_id(&data_dir.to_string_lossy().to_lowercase().replace('/', "\\"));
    let (lock, ask) = (wide(&format!("Local\\TUNR-library-{id}")), wide(&format!("Local\\TUNR-show-{id}")));
    // SAFETY: names are NUL-terminated and outlive the calls; null attributes are allowed.
    unsafe {
        let event = CreateEventW(std::ptr::null(), 0, 0, ask.as_ptr());
        let mutex = CreateMutexW(std::ptr::null(), 0, lock.as_ptr());
        if !mutex.is_null() && GetLastError() == ERROR_ALREADY_EXISTS {
            if !event.is_null() {
                // Windows lets only the program being used hand over the foreground.
                AllowSetForegroundWindow(ASFW_ANY);
                SetEvent(event);
                CloseHandle(event);
            }
            CloseHandle(mutex);
            return false;
        }
        // No mutex at all (it should never happen) is no reason not to start.
        LOCK.store(mutex as isize, Ordering::SeqCst);
        if !event.is_null() {
            let event = event as isize;
            std::thread::spawn(move || {
                // SAFETY: the event is never closed while this thread runs.
                while WaitForSingleObject(event as HANDLE, INFINITE) == WAIT_OBJECT_0 {
                    show();
                }
            });
        }
    }
    true
}

/// Gives the library up, for the copy a restart is about to start.
pub fn release() {
    let h = LOCK.swap(0, Ordering::SeqCst);
    if h != 0 {
        // SAFETY: the handle came from CreateMutexW and is closed once.
        unsafe { CloseHandle(h as HANDLE) };
    }
}

/// Brings the main window to the front.
pub fn show_main<R: Runtime>(app: &AppHandle<R>) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

/* ---------------------------------------------------------------- awake */

/// Keeps the computer from going to sleep on its own while it is on (the
/// screen may still turn off). Windows drops the request if TUNR exits.
#[derive(Default)]
pub struct KeepAwake {
    /// The power request, once made, and whether it is on.
    state: Mutex<(isize, bool)>,
}

impl KeepAwake {
    pub fn set(&self, on: bool) {
        let mut s = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if s.1 == on {
            return;
        }
        if s.0 == 0 {
            let mut reason = wide("TUNR is recording or downloading");
            let context = REASON_CONTEXT {
                Version: 0, // POWER_REQUEST_CONTEXT_VERSION
                Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
                Reason: REASON_CONTEXT_0 { SimpleReasonString: reason.as_mut_ptr() },
            };
            // SAFETY: the context and its string outlive the call, which copies them.
            let h = unsafe { PowerCreateRequest(&context) };
            if h == INVALID_HANDLE_VALUE || h.is_null() {
                tracing::warn!("could not ask Windows to stay awake");
                return;
            }
            s.0 = h as isize;
        }
        let h = s.0 as HANDLE;
        for kind in [PowerRequestSystemRequired, PowerRequestExecutionRequired] {
            // SAFETY: `h` is a power request this object owns.
            let ok = unsafe { if on { PowerSetRequest(h, kind) } else { PowerClearRequest(h, kind) } };
            if ok == 0 && kind == PowerRequestSystemRequired {
                tracing::warn!(on, "the stay-awake request was not changed");
            }
        }
        s.1 = on;
        tracing::info!(on, "keeping the computer awake");
    }

    pub fn is_on(&self) -> bool {
        self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner).1
    }
}

impl Drop for KeepAwake {
    fn drop(&mut self) {
        self.set(false);
        let h = self.state.get_mut().unwrap_or_else(std::sync::PoisonError::into_inner).0;
        if h != 0 {
            // SAFETY: the handle is owned by this object and closed once.
            unsafe { CloseHandle(h as HANDLE) };
        }
    }
}

/* ---------------------------------------------------------------- close */

pub const CLOSE_ASK_EVENT: &str = "app://confirm-close";
/// Recordings starting within this long are lost if TUNR closes now.
const SOON_MS: i64 = 12 * 3_600_000;

/// The close going on was checked, or confirmed.
static CLOSING: AtomicBool = AtomicBool::new(false);
/// The interface is showing the question.
static ASKED: AtomicBool = AtomicBool::new(false);

pub fn closing() -> bool {
    CLOSING.load(Ordering::SeqCst)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum CloseAnswer {
    /// The question is on screen.
    Shown,
    Close,
    Keep,
}

/// What closing TUNR now would cost: recordings running or due soon.
pub async fn close_cost<R: Runtime>(app: &AppHandle<R>) -> Option<CloseWarning> {
    let s = app.try_state::<AppState>()?;
    let now = crate::media::now_ms();
    let read = s.db.read(move |c| crate::media::recordings::close_warning(c, now, now + SOON_MS));
    // A database that cannot answer never keeps the window open.
    tokio::time::timeout(std::time::Duration::from_secs(2), read).await.ok().and_then(Result::ok).flatten()
}

/// The main window was asked to close: closes it unless that would cost a
/// recording, in which case the interface asks first.
pub fn check_close<R: Runtime>(app: &AppHandle<R>) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let Some(warning) = close_cost(&app).await else { return close(&app) };
        ASKED.store(false, Ordering::SeqCst);
        show_main(&app);
        let sent = app.emit_to("main", CLOSE_ASK_EVENT, warning).is_ok();
        // An interface that does not answer never keeps the window open either.
        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        if !sent || !ASKED.load(Ordering::SeqCst) {
            close(&app);
        }
    });
}

/// Closes the main window without asking again.
fn close<R: Runtime>(app: &AppHandle<R>) {
    CLOSING.store(true, Ordering::SeqCst);
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.close();
    }
}

#[tauri::command]
pub fn app_close_answer(app: AppHandle, answer: CloseAnswer) {
    match answer {
        CloseAnswer::Shown | CloseAnswer::Keep => ASKED.store(true, Ordering::SeqCst),
        CloseAnswer::Close => close(&app),
    }
}

/// Windows' Open dialog for a playlist file (.m3u, .m3u8), owned by \`owner\`
/// (a window handle, 0 for none). The chosen file's full path, or None when
/// the user cancels. Blocks until the dialog closes.
#[cfg(windows)]
pub fn open_playlist_dialog(owner: isize) -> Option<String> {
    use windows_sys::Win32::UI::Controls::Dialogs::{
        GetOpenFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_HIDEREADONLY, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST, OPENFILENAMEW,
    };
    let wide = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
    // Pairs of label and pattern, each ended by a NUL, the list by another.
    let mut filter = wide("Playlists (*.m3u, *.m3u8)\0*.m3u;*.m3u8\0All files (*.*)\0*.*\0");
    filter.push(0);
    let mut title = wide("Choose a playlist file");
    title.push(0);
    // Long paths fit: the dialog writes the path here.
    let mut file = vec![0u16; 32_768];
    // SAFETY: every pointer refers to a buffer that outlives the call; sizes are given.
    let chosen = unsafe {
        let mut ofn: OPENFILENAMEW = std::mem::zeroed();
        ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
        ofn.hwndOwner = owner as _;
        ofn.lpstrFilter = filter.as_ptr();
        ofn.nFilterIndex = 1;
        ofn.lpstrFile = file.as_mut_ptr();
        ofn.nMaxFile = file.len() as u32;
        ofn.lpstrTitle = title.as_ptr();
        ofn.Flags = OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_HIDEREADONLY | OFN_NOCHANGEDIR;
        GetOpenFileNameW(&mut ofn) != 0
    };
    if !chosen {
        return None;
    }
    let len = file.iter().position(|&c| c == 0).unwrap_or(file.len());
    Some(String::from_utf16_lossy(&file[..len]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn one_copy_per_library_and_the_second_wakes_the_first() {
        let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (tx, rx) = mpsc::channel();
        assert!(claim(a.path(), move || tx.send(()).unwrap()));
        let held = LOCK.load(Ordering::SeqCst);
        assert!(!claim(a.path(), || {}), "the library is already open");
        rx.recv_timeout(Duration::from_secs(5)).expect("the first copy is asked to show itself");
        // Other spellings of the folder are the same library.
        assert!(!claim(Path::new(&a.path().to_string_lossy().to_uppercase().replace('\\', "/")), || {}));
        assert!(claim(b.path(), || {}), "another library is free to open");
        LOCK.store(held, Ordering::SeqCst);
        release();
        assert!(claim(a.path(), || {}), "free again once released");
    }

    #[test]
    fn staying_awake_turns_on_and_off() {
        let k = KeepAwake::default();
        assert!(!k.is_on());
        k.set(true);
        k.set(true);
        assert!(k.is_on());
        k.set(false);
        assert!(!k.is_on());
    }
}

