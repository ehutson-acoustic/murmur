//! The C interface the macOS app calls. Declared in `app/Sources/CMurmur/include/murmur.h`;
//! keep the two in step.
//!
//! Strings returned to the caller are heap-allocated UTF-8 and must be released with
//! `murmur_free_string`. Structured data crosses as JSON.

use std::ffi::{CStr, CString, c_char, c_void};

use crate::config::{Config, data_dir};
use crate::engine::{self, Engine};
use crate::{audio, log, logging, models};

pub type EventCallback = extern "C" fn(json: *const c_char, ctx: *mut c_void);

fn out(s: impl Into<String>) -> *mut c_char {
    CString::new(s.into().replace('\0', "")).unwrap().into_raw()
}

fn json<T: serde::Serialize>(value: &T) -> *mut c_char {
    out(serde_json::to_string(value).unwrap_or_else(|_| "null".into()))
}

/// # Safety
/// `s` must be null or a valid NUL-terminated string.
unsafe fn arg(s: *const c_char) -> String {
    if s.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(s) }.to_string_lossy().into_owned()
}

fn engine() -> Option<&'static std::sync::Arc<Engine>> {
    let e = engine::get();
    if e.is_none() {
        log!("murmur_* called before murmur_start");
    }
    e
}

/// Starts the engine. `callback` gets every event as JSON, on arbitrary threads.
/// Returns null on success, or an error message.
#[unsafe(no_mangle)]
pub extern "C" fn murmur_start(callback: EventCallback, ctx: *mut c_void) -> *mut c_char {
    let ctx = ctx as usize; // the app's context pointer, passed back untouched
    let sink = Box::new(move |event: &engine::Event| {
        if let Ok(s) = serde_json::to_string(event)
            && let Ok(c) = CString::new(s)
        {
            callback(c.as_ptr(), ctx as *mut c_void);
        }
    });
    match engine::start(sink) {
        Ok(_) => std::ptr::null_mut(),
        Err(e) => out(format!("{e:#}")),
    }
}

/// # Safety
/// `app_name` must be null or a valid NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn murmur_begin_recording(app_name: *const c_char) {
    let app = unsafe { arg(app_name) };
    if let Some(e) = engine() {
        e.begin_recording(&app);
    }
}

/// Starts recording a voice command for the selected text. Ended and cancelled
/// like a dictation, with `murmur_end_recording` / `murmur_cancel_recording`.
///
/// # Safety
/// `app_name` must be null or a valid NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn murmur_begin_command(app_name: *const c_char) {
    let app = unsafe { arg(app_name) };
    if let Some(e) = engine() {
        e.begin_command(&app);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn murmur_end_recording() {
    if let Some(e) = engine() {
        e.end_recording();
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn murmur_cancel_recording() {
    if let Some(e) = engine() {
        e.cancel_recording();
    }
}

/// The settings as JSON.
#[unsafe(no_mangle)]
pub extern "C" fn murmur_get_config() -> *mut c_char {
    match engine() {
        Some(e) => json(&e.config()),
        None => json(&Config::load().unwrap_or_default()),
    }
}

/// Applies the app's JSON onto `current`: keys present replace, absent keys keep their value.
/// Without this, a field the app does not know about would reset to its default on every save.
fn overlay_config(current: &Config, incoming: &str) -> Result<Config, serde_json::Error> {
    let patch: serde_json::Value = serde_json::from_str(incoming)?;
    let mut merged = serde_json::to_value(current)?;
    match (merged.as_object_mut(), patch) {
        (Some(base), serde_json::Value::Object(over)) => base.extend(over),
        _ => return Err(serde::de::Error::custom("expected a JSON object")),
    }
    serde_json::from_value(merged)
}

/// Saves settings given as JSON. Returns null on success, or an error message.
///
/// # Safety
/// `config_json` must be a valid NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn murmur_set_config(config_json: *const c_char) -> *mut c_char {
    let text = unsafe { arg(config_json) };
    let Some(e) = engine() else {
        return out("engine not started");
    };
    let cfg = match overlay_config(&e.config(), &text) {
        Ok(c) => c,
        Err(err) => return out(format!("invalid settings: {err}")),
    };
    match e.set_config(cfg) {
        Ok(()) => std::ptr::null_mut(),
        Err(err) => out(format!("{err:#}")),
    }
}

/// The newest `limit` dictations as a JSON array, newest first.
#[unsafe(no_mangle)]
pub extern "C" fn murmur_history(limit: u32) -> *mut c_char {
    match engine() {
        Some(e) => json(&e.history(limit as usize)),
        None => out("[]"),
    }
}

/// Re-runs cleanup on a history entry's original transcript with the current
/// settings. Returns at once; the result arrives as a `recleaned` event and is
/// copied to the clipboard, not pasted.
#[unsafe(no_mangle)]
pub extern "C" fn murmur_reclean(id: u64) {
    if let Some(e) = engine() {
        e.reclean(id);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn murmur_delete_history(id: u64) {
    if let Some(e) = engine()
        && let Err(err) = e.delete_history(id)
    {
        log!("deleting history entry: {err:#}");
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn murmur_clear_history() {
    if let Some(e) = engine()
        && let Err(err) = e.clear_history()
    {
        log!("clearing history: {err:#}");
    }
}

/// Installed and downloadable models as a JSON array.
#[unsafe(no_mangle)]
pub extern "C" fn murmur_list_models() -> *mut c_char {
    json(&models::list())
}

/// Starts downloading a catalog model; progress arrives as `download` events.
///
/// # Safety
/// `name` must be a valid NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn murmur_download_model(name: *const c_char) {
    let name = unsafe { arg(name) };
    if let Some(e) = engine() {
        e.download_model(&name);
    }
}

/// Microphone names as a JSON array of strings.
#[unsafe(no_mangle)]
pub extern "C" fn murmur_list_input_devices() -> *mut c_char {
    json(&audio::input_devices())
}

/// Pastes `text` into the focused app. Returns null on success, or an error message.
///
/// # Safety
/// `text` must be a valid NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn murmur_paste_text(text: *const c_char) -> *mut c_char {
    let text = unsafe { arg(text) };
    let restore = engine().is_none_or(|e| e.config().restore_clipboard);
    match crate::paste::paste(&text, restore) {
        Ok(()) => std::ptr::null_mut(),
        Err(e) => out(format!("{e:#}")),
    }
}

/// The built-in cleanup system prompt, used when no override is set.
#[unsafe(no_mangle)]
pub extern "C" fn murmur_default_cleanup_prompt() -> *mut c_char {
    out(crate::cleanup::DEFAULT_SYSTEM_PROMPT)
}

/// Stores an Anthropic API key in the Keychain (optional; see `api`). Returns null
/// on success, or an error message. The key is never logged or handed back.
///
/// # Safety
/// `key` must be a valid NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn murmur_api_key_set(key: *const c_char) -> *mut c_char {
    let key = unsafe { arg(key) };
    match crate::api::key_set(&key) {
        Ok(()) => std::ptr::null_mut(),
        Err(e) => out(format!("{e:#}")),
    }
}

/// Removes the stored API key. Returns null on success, or an error message.
#[unsafe(no_mangle)]
pub extern "C" fn murmur_api_key_clear() -> *mut c_char {
    match crate::api::key_clear() {
        Ok(()) => std::ptr::null_mut(),
        Err(e) => out(format!("{e:#}")),
    }
}

/// Whether an API key is stored.
#[unsafe(no_mangle)]
pub extern "C" fn murmur_api_key_present() -> bool {
    crate::api::key_present()
}

/// Folder holding the config, history, log and models.
#[unsafe(no_mangle)]
pub extern "C" fn murmur_data_dir() -> *mut c_char {
    out(data_dir().to_string_lossy())
}

#[unsafe(no_mangle)]
pub extern "C" fn murmur_log_path() -> *mut c_char {
    out(logging::log_path().to_string_lossy())
}

/// Writes a line to Murmur's log.
///
/// # Safety
/// `message` must be a valid NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn murmur_log(message: *const c_char) {
    log!("app: {}", unsafe { arg(message) });
}

/// # Safety
/// `s` must be null or a pointer returned by a `murmur_*` function, freed once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn murmur_free_string(s: *mut c_char) {
    if !s.is_null() {
        drop(unsafe { CString::from_raw(s) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn current() -> Config {
        Config {
            language: "de".into(),
            vocabulary: "Murmur".into(),
            ..Config::default()
        }
    }

    #[test]
    fn partial_json_keeps_other_fields() {
        let cfg = overlay_config(&current(), r#"{"sounds": false}"#).unwrap();
        assert!(!cfg.sounds);
        assert_eq!(cfg.language, "de");
        assert_eq!(cfg.vocabulary, "Murmur");
    }

    #[test]
    fn full_json_replaces() {
        let incoming = Config {
            language: "fr".into(),
            ..Config::default()
        };
        let text = serde_json::to_string(&incoming).unwrap();
        let cfg = overlay_config(&current(), &text).unwrap();
        assert_eq!(cfg.language, "fr");
        assert_eq!(cfg.vocabulary, incoming.vocabulary);
    }

    #[test]
    fn invalid_types_are_errors() {
        assert!(overlay_config(&current(), r#"{"sounds": "yes"}"#).is_err());
        assert!(overlay_config(&current(), "[1]").is_err());
        assert!(overlay_config(&current(), "not json").is_err());
    }
}
