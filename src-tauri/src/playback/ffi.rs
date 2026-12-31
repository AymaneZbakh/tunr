//! Minimal runtime binding to libmpv's client API (`client.h`, API 2.x).
//!
//! libmpv is loaded with `LoadLibrary` instead of linked, so the app starts
//! (and reports a clear error) even when the DLL is missing, and building
//! needs no import library.

use std::ffi::{c_char, c_double, c_int, c_ulong, c_void, CStr};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use libloading::Library;

use crate::error::{AppError, AppResult};

pub type Handle = *mut c_void;

// mpv_format
/// mpv_error: the option does not exist in this build.
pub const ERROR_OPTION_NOT_FOUND: c_int = -5;
pub const FORMAT_NONE: c_int = 0;
pub const FORMAT_STRING: c_int = 1;
pub const FORMAT_FLAG: c_int = 3;
pub const FORMAT_INT64: c_int = 4;
pub const FORMAT_DOUBLE: c_int = 5;

// mpv_event_id
pub const EVENT_NONE: c_int = 0;
pub const EVENT_SHUTDOWN: c_int = 1;
pub const EVENT_LOG_MESSAGE: c_int = 2;
pub const EVENT_START_FILE: c_int = 6;
pub const EVENT_END_FILE: c_int = 7;
pub const EVENT_FILE_LOADED: c_int = 8;
/// A seek was started.
pub const EVENT_SEEK: c_int = 20;
/// Playback (re)started after a load or seek: the first new frame is ready.
pub const EVENT_PLAYBACK_RESTART: c_int = 21;
pub const EVENT_PROPERTY_CHANGE: c_int = 22;

// mpv_end_file_reason
pub const END_FILE_REASON_ERROR: c_int = 4;

#[repr(C)]
pub struct Event {
    pub event_id: c_int,
    pub error: c_int,
    pub reply_userdata: u64,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct EventProperty {
    pub name: *const c_char,
    pub format: c_int,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct EventEndFile {
    pub reason: c_int,
    pub error: c_int,
    pub playlist_entry_id: i64,
    pub playlist_insert_id: i64,
    pub playlist_insert_num_entries: c_int,
}

#[repr(C)]
pub struct EventLogMessage {
    pub prefix: *const c_char,
    pub level: *const c_char,
    pub text: *const c_char,
    pub log_level: c_int,
}

pub struct MpvApi {
    pub path: PathBuf,
    pub client_api_version: unsafe extern "C" fn() -> c_ulong,
    pub error_string: unsafe extern "C" fn(c_int) -> *const c_char,
    pub free: unsafe extern "C" fn(*mut c_void),
    pub create: unsafe extern "C" fn() -> Handle,
    pub initialize: unsafe extern "C" fn(Handle) -> c_int,
    pub terminate_destroy: unsafe extern "C" fn(Handle),
    pub set_option_string: unsafe extern "C" fn(Handle, *const c_char, *const c_char) -> c_int,
    pub set_property_string: unsafe extern "C" fn(Handle, *const c_char, *const c_char) -> c_int,
    pub get_property_string: unsafe extern "C" fn(Handle, *const c_char) -> *mut c_char,
    pub command: unsafe extern "C" fn(Handle, *const *const c_char) -> c_int,
    pub observe_property: unsafe extern "C" fn(Handle, u64, *const c_char, c_int) -> c_int,
    pub request_log_messages: unsafe extern "C" fn(Handle, *const c_char) -> c_int,
    pub wait_event: unsafe extern "C" fn(Handle, c_double) -> *mut Event,
    pub wakeup: unsafe extern "C" fn(Handle),
    // Keeps the function pointers above valid; must be dropped last.
    _lib: Library,
}

impl MpvApi {
    /// (major, minor) of the loaded library's client API.
    pub fn api_version(&self) -> (u32, u32) {
        // SAFETY: no arguments, no preconditions.
        let v = unsafe { (self.client_api_version)() } as u64;
        ((v >> 16) as u32, (v & 0xffff) as u32)
    }

    pub fn error_message(&self, code: c_int) -> String {
        // SAFETY: mpv_error_string returns a static string for any code.
        unsafe { cstr_to_string((self.error_string)(code)) }.unwrap_or_else(|| format!("mpv error {code}"))
    }
}

/// Copies a borrowed C string; `None` for NULL.
///
/// # Safety
/// `p` must be NULL or point to a valid NUL-terminated string.
pub unsafe fn cstr_to_string(p: *const c_char) -> Option<String> {
    if p.is_null() {
        None
    } else {
        Some(CStr::from_ptr(p).to_string_lossy().into_owned())
    }
}

#[cfg(not(target_os = "ios"))]
pub const LIBRARY_NAME: &str = "libmpv-2.dll";
/// Inside the app, where iOS wants libraries.
#[cfg(target_os = "ios")]
pub const LIBRARY_NAME: &str = "Frameworks/libmpv.framework/libmpv";

/// Places libmpv is looked for, in order.
pub fn candidate_paths() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(p) = std::env::var_os("TUNR_LIBMPV_PATH") {
        out.push(PathBuf::from(p));
    }
    if let Some(dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(ToOwned::to_owned)) {
        out.push(dir.join(LIBRARY_NAME));
    }
    if cfg!(debug_assertions) {
        out.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("vendor").join("mpv").join(LIBRARY_NAME));
    }
    out
}

static API: OnceLock<Result<Arc<MpvApi>, String>> = OnceLock::new();

/// Loads libmpv once per process. The outcome (success or failure) is cached.
pub fn load() -> AppResult<Arc<MpvApi>> {
    API.get_or_init(load_uncached).clone().map_err(AppError::PlayerUnavailable)
}

fn load_uncached() -> Result<Arc<MpvApi>, String> {
    let mut tried = Vec::new();
    for path in candidate_paths() {
        if !path.is_file() {
            tried.push(format!("{} (not found)", path.display()));
            continue;
        }
        match unsafe { bind(path.clone()) } {
            Ok(api) => {
                let (maj, min) = api.api_version();
                if maj != 2 {
                    tried.push(format!("{} (unsupported client API {maj}.{min})", path.display()));
                    continue;
                }
                tracing::info!(path = %path.display(), api = %format!("{maj}.{min}"), "loaded libmpv");
                return Ok(Arc::new(api));
            }
            Err(e) => tried.push(format!("{} ({e})", path.display())),
        }
    }
    Err(format!("{LIBRARY_NAME} could not be loaded. Tried: {}", tried.join("; ")))
}

/// # Safety
/// Loading a DLL runs its initialisers; the path must be a genuine libmpv build.
unsafe fn bind(path: PathBuf) -> Result<MpvApi, libloading::Error> {
    // The libraries libmpv needs (the compiler's runtime, the shader
    // compilers) sit next to it: they are looked for in its own folder too.
    #[cfg(windows)]
    let lib: Library = libloading::os::windows::Library::load_with_flags(&path, libloading::os::windows::LOAD_WITH_ALTERED_SEARCH_PATH)?.into();
    #[cfg(not(windows))]
    let lib = Library::new(&path)?;
    macro_rules! sym {
        ($name:literal) => {
            *lib.get(concat!($name, "\0").as_bytes())?
        };
    }
    Ok(MpvApi {
        client_api_version: sym!("mpv_client_api_version"),
        error_string: sym!("mpv_error_string"),
        free: sym!("mpv_free"),
        create: sym!("mpv_create"),
        initialize: sym!("mpv_initialize"),
        terminate_destroy: sym!("mpv_terminate_destroy"),
        set_option_string: sym!("mpv_set_option_string"),
        set_property_string: sym!("mpv_set_property_string"),
        get_property_string: sym!("mpv_get_property_string"),
        command: sym!("mpv_command"),
        observe_property: sym!("mpv_observe_property"),
        request_log_messages: sym!("mpv_request_log_messages"),
        wait_event: sym!("mpv_wait_event"),
        wakeup: sym!("mpv_wakeup"),
        path,
        _lib: lib,
    })
}
