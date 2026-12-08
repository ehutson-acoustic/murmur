//! Puts text into the focused app: clipboard plus a synthetic paste shortcut.

use std::time::Duration;

use anyhow::{Result, anyhow};
use enigo::{Direction, Enigo, Key, Keyboard, Settings};

pub fn paste(text: &str, restore_clipboard: bool) -> Result<()> {
    let mut clipboard = arboard::Clipboard::new()?;
    let previous = if restore_clipboard {
        clipboard.get_text().ok()
    } else {
        None
    };
    clipboard.set_text(text)?;
    // Let the pasteboard settle before the target app reads it.
    std::thread::sleep(Duration::from_millis(40));

    let mut enigo = Enigo::new(&Settings::default()).map_err(|e| anyhow!("keyboard: {e}"))?;
    // On macOS, Key::Unicode looks the key up in the keyboard layout through the
    // Text Input Sources API, which must run on the main thread: from this worker
    // thread it traps and kills the app. Send the V key's virtual keycode instead
    // (kVK_ANSI_V), which needs no lookup.
    #[cfg(target_os = "macos")]
    let (modifier, v) = (Key::Meta, Key::Other(9));
    #[cfg(not(target_os = "macos"))]
    let (modifier, v) = (Key::Control, Key::Unicode('v'));
    enigo
        .key(modifier, Direction::Press)
        .and_then(|_| enigo.key(v, Direction::Click))
        .and_then(|_| enigo.key(modifier, Direction::Release))
        .map_err(|e| anyhow!("sending the paste shortcut: {e}"))?;

    if let Some(prev) = previous {
        // The target app reads the clipboard asynchronously; give it time first.
        std::thread::sleep(Duration::from_millis(400));
        clipboard.set_text(prev)?;
    }
    Ok(())
}

pub fn copy(text: &str) -> Result<()> {
    arboard::Clipboard::new()?.set_text(text)?;
    Ok(())
}
