//! Puts text into the focused app: clipboard plus a synthetic paste shortcut.

use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use enigo::{Direction, Enigo, Key, Keyboard, Settings};

pub fn paste(text: &str, restore_clipboard: bool) -> Result<()> {
    #[cfg(target_os = "macos")]
    let restore = {
        // Snapshot every item and type, not just text, so an image, file or rich
        // text the user had copied survives the dictation. The text is only a vehicle
        // when it will be restored, so mark it transient for clipboard managers.
        let previous = restore_clipboard.then(mac::snapshot);
        let ours = mac::write_text(text, restore_clipboard)?;
        previous.map(|snapshot| (snapshot, ours))
    };
    #[cfg(not(target_os = "macos"))]
    let restore = {
        let mut clipboard = arboard::Clipboard::new()?;
        let previous = if restore_clipboard {
            clipboard.get_text().ok()
        } else {
            None
        };
        clipboard.set_text(text)?;
        previous.map(|prev| (clipboard, prev))
    };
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

    if let Some(restore) = restore {
        // The target app reads the clipboard asynchronously; give it time first.
        std::thread::sleep(Duration::from_millis(400));
        #[cfg(target_os = "macos")]
        {
            let (snapshot, ours) = restore;
            mac::restore(&snapshot, ours);
        }
        #[cfg(not(target_os = "macos"))]
        {
            let (mut clipboard, prev) = restore;
            clipboard.set_text(prev)?;
        }
    }
    Ok(())
}

pub fn copy(text: &str) -> Result<()> {
    arboard::Clipboard::new()?.set_text(text)?;
    Ok(())
}

/// What the focused app had selected, as seen through a synthetic copy.
#[derive(Debug, PartialEq, Eq)]
pub enum Selection {
    Text(String),
    /// The copy shortcut did not change the clipboard: nothing was selected (or the
    /// app has no copy, or ignored it).
    Nothing,
    /// Something was copied, but not as text (an image, a file).
    NotText,
}

/// How long the focused app gets to answer the copy shortcut. Native apps take a
/// few milliseconds, Electron and web apps up to ~100 ms; past this, assume
/// nothing was selected.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const COPY_WAIT: Duration = Duration::from_millis(350);
/// How long to wait for the user to let go of the command shortcut's modifier keys.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const MODIFIER_WAIT: Duration = Duration::from_millis(500);

/// Waits until `done` returns true, checking every 10 ms, for at most `limit`.
/// Returns whether it did.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn wait_until(limit: Duration, mut done: impl FnMut() -> bool) -> bool {
    let until = Instant::now() + limit;
    loop {
        if done() {
            return true;
        }
        if Instant::now() >= until {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Copies the focused app's selection with a synthetic copy shortcut and puts the
/// user's clipboard back. Call it after the shortcut keys are released: modifiers
/// still held could turn the copy into another shortcut. Runs on any thread.
#[cfg(target_os = "macos")]
pub fn copy_selection() -> Result<Selection> {
    // enigo sets the event's modifier flags itself, so held keys should not leak
    // into the copy, but not every app reads the flags from the event: wait briefly.
    if !wait_until(MODIFIER_WAIT, || !mac::modifiers_held()) {
        crate::log!("modifier keys still held; copying the selection anyway");
    }
    let snapshot = mac::snapshot();
    let before = mac::change_count();

    let mut enigo = Enigo::new(&Settings::default()).map_err(|e| anyhow!("keyboard: {e}"))?;
    // The C key's virtual keycode (kVK_ANSI_C), not Key::Unicode: see `paste`.
    enigo
        .key(Key::Meta, Direction::Press)
        .and_then(|_| enigo.key(Key::Other(8), Direction::Click))
        .and_then(|_| enigo.key(Key::Meta, Direction::Release))
        .map_err(|e| anyhow!("sending the copy shortcut: {e}"))?;

    if !wait_until(COPY_WAIT, || mac::change_count() != before) {
        return Ok(Selection::Nothing);
    }
    // Some apps clear the pasteboard first and write a moment later.
    let mut text = None;
    wait_until(Duration::from_millis(100), || {
        text = mac::read_text();
        text.is_some()
    });
    let copied = mac::change_count();
    mac::restore(&snapshot, copied);
    Ok(match text {
        Some(t) => Selection::Text(t),
        None => Selection::NotText,
    })
}

#[cfg(not(target_os = "macos"))]
pub fn copy_selection() -> Result<Selection> {
    Err(anyhow!("voice commands are only supported on macOS"))
}

/// Most bytes a clipboard snapshot holds. Past this, further types are skipped rather
/// than keeping, say, a huge copied video in memory for the length of a paste.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const SNAPSHOT_BUDGET: usize = 64 * 1024 * 1024;

/// Takes `len` bytes from the remaining snapshot budget if they fit.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn take_budget(remaining: &mut usize, len: usize) -> bool {
    match remaining.checked_sub(len) {
        Some(left) => {
            *remaining = left;
            true
        }
        None => false,
    }
}

/// The nspasteboard.org markers that tell clipboard managers not to record an entry.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const TRANSIENT_MARKERS: [&str; 2] = [
    "org.nspasteboard.TransientType",
    "org.nspasteboard.AutoGeneratedType",
];

#[cfg(target_os = "macos")]
mod mac {
    //! Direct NSPasteboard access. NSPasteboard is documented as usable from any
    //! thread, which matters because `paste()` runs on a worker thread.

    use anyhow::{Result, bail};
    use objc2::rc::{Retained, autoreleasepool};
    use objc2::runtime::ProtocolObject;
    use objc2_app_kit::{
        NSPasteboard, NSPasteboardItem, NSPasteboardTypeString, NSPasteboardWriting,
    };
    use objc2_foundation::{NSData, NSString};

    use super::{SNAPSHOT_BUDGET, TRANSIENT_MARKERS, take_budget};

    type Item = Vec<(Retained<NSString>, Retained<NSData>)>;

    /// Every item on the general pasteboard with the data of each of its types.
    pub struct Snapshot {
        items: Vec<Item>,
    }

    pub fn snapshot() -> Snapshot {
        autoreleasepool(|_| {
            let board = NSPasteboard::generalPasteboard();
            let mut remaining = SNAPSHOT_BUDGET;
            let items = board
                .pasteboardItems()
                .map(|items| items.to_vec())
                .unwrap_or_default()
                .iter()
                .map(|item| {
                    item.types()
                        .to_vec()
                        .into_iter()
                        // Promised data the owner can't provide comes back as nil: skip
                        // that type instead of failing the paste.
                        .filter_map(|ty| item.dataForType(&ty).map(|data| (ty, data)))
                        .filter(|(_, data)| take_budget(&mut remaining, data.len()))
                        .collect::<Item>()
                })
                .filter(|item| !item.is_empty())
                .collect();
            Snapshot { items }
        })
    }

    /// Replaces the pasteboard with `text`, marked for clipboard managers to skip when
    /// `transient`. Returns the change count our write produced.
    pub fn write_text(text: &str, transient: bool) -> Result<isize> {
        autoreleasepool(|_| {
            let item = NSPasteboardItem::new();
            let ok = item
                .setString_forType(&NSString::from_str(text), unsafe { NSPasteboardTypeString });
            if !ok {
                bail!("could not put the text on the clipboard");
            }
            if transient {
                let empty = NSData::new();
                for marker in TRANSIENT_MARKERS {
                    item.setData_forType(&empty, &NSString::from_str(marker));
                }
            }
            write_items(vec![item])
        })
    }

    /// Puts the snapshot back, unless something else was copied since our write
    /// (the change count moved on), in which case that newer copy is left alone.
    /// Returns whether it restored.
    pub fn restore(snapshot: &Snapshot, ours: isize) -> bool {
        autoreleasepool(|_| {
            if NSPasteboard::generalPasteboard().changeCount() != ours {
                return false;
            }
            let items = snapshot
                .items
                .iter()
                .map(|types| {
                    let item = NSPasteboardItem::new();
                    for (ty, data) in types {
                        item.setData_forType(data, ty);
                    }
                    item
                })
                .collect();
            write_items(items).is_ok()
        })
    }

    pub fn change_count() -> isize {
        NSPasteboard::generalPasteboard().changeCount()
    }

    /// The plain text on the general pasteboard, if any.
    pub fn read_text() -> Option<String> {
        autoreleasepool(|_| {
            NSPasteboard::generalPasteboard()
                .stringForType(unsafe { NSPasteboardTypeString })
                .map(|s| s.to_string())
        })
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGEventSourceFlagsState(state: i32) -> u64;
    }

    /// Whether shift, control, option or command is physically held right now.
    pub fn modifiers_held() -> bool {
        const HID_SYSTEM_STATE: i32 = 1; // kCGEventSourceStateHIDSystemState
        // kCGEventFlagMask{Shift, Control, Alternate, Command}
        const MASK: u64 = 0x0002_0000 | 0x0004_0000 | 0x0008_0000 | 0x0010_0000;
        // SAFETY: a plain query of the current modifier state; no pointers involved.
        unsafe { CGEventSourceFlagsState(HID_SYSTEM_STATE) & MASK != 0 }
    }

    /// Clears the pasteboard and writes `items` (none leaves it empty).
    fn write_items(items: Vec<Retained<NSPasteboardItem>>) -> Result<isize> {
        let board = NSPasteboard::generalPasteboard();
        board.clearContents();
        if !items.is_empty() {
            let objects: Vec<_> = items
                .into_iter()
                .map(ProtocolObject::<dyn NSPasteboardWriting>::from_retained)
                .collect();
            if !board.writeObjects(&objc2_foundation::NSArray::from_retained_slice(&objects)) {
                bail!("could not write to the clipboard");
            }
        }
        Ok(board.changeCount())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// Puts a multi-type item on the general pasteboard.
        fn put(types: &[(&str, &[u8])]) {
            let item = NSPasteboardItem::new();
            for (ty, bytes) in types {
                item.setData_forType(&NSData::with_bytes(bytes), &NSString::from_str(ty));
            }
            write_items(vec![item]).unwrap();
        }

        fn contents(snapshot: &Snapshot) -> Vec<Vec<(String, Vec<u8>)>> {
            snapshot
                .items
                .iter()
                .map(|item| {
                    item.iter()
                        .map(|(ty, data)| (ty.to_string(), data.to_vec()))
                        .collect()
                })
                .collect()
        }

        /// Puts the user's real clipboard back even if an assertion fails.
        struct PutBack(Snapshot);
        impl Drop for PutBack {
            fn drop(&mut self) {
                let ours = NSPasteboard::generalPasteboard().changeCount();
                restore(&self.0, ours);
            }
        }

        /// Touches the real clipboard (restoring it afterwards), so run on demand:
        /// `cargo test --release -- --ignored snapshot_write_restore_round_trip`.
        #[test]
        #[ignore]
        fn snapshot_write_restore_round_trip() {
            let _user = PutBack(snapshot());

            let original: &[(&str, &[u8])] = &[
                ("public.utf8-plain-text", b"hello"),
                ("public.html", b"<b>hello</b>"),
                ("dev.sandbox.murmur.test", &[0, 1, 2, 255]),
            ];
            put(original);
            let before = snapshot();
            let expected = vec![
                original
                    .iter()
                    .map(|(ty, bytes)| (ty.to_string(), bytes.to_vec()))
                    .collect::<Vec<_>>(),
            ];
            assert_eq!(contents(&before), expected);

            let ours = write_text("dictated", true).unwrap();
            let written = contents(&snapshot());
            let written_types: Vec<_> = written[0].iter().map(|(ty, _)| ty.as_str()).collect();
            assert!(written_types.contains(&"public.utf8-plain-text"));
            for marker in TRANSIENT_MARKERS {
                assert!(written_types.contains(&marker), "{marker} missing");
            }

            assert!(restore(&before, ours));
            assert_eq!(contents(&snapshot()), expected);

            // A newer copy is left alone.
            let ours = write_text("dictated", true).unwrap();
            put(&[("public.utf8-plain-text", b"newer")]);
            assert!(!restore(&before, ours));
            assert_eq!(
                contents(&snapshot()),
                vec![vec![(
                    "public.utf8-plain-text".to_string(),
                    b"newer".to_vec()
                )]]
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wait_until_stops_early_or_gives_up() {
        let mut calls = 0;
        assert!(wait_until(Duration::from_secs(5), || {
            calls += 1;
            calls == 3
        }));
        assert_eq!(calls, 3);
        let started = Instant::now();
        assert!(!wait_until(Duration::from_millis(50), || false));
        assert!(started.elapsed() >= Duration::from_millis(50));
    }

    #[test]
    fn budget_takes_what_fits_and_skips_the_rest() {
        let mut remaining = 10;
        assert!(take_budget(&mut remaining, 4));
        assert!(!take_budget(&mut remaining, 7));
        assert!(take_budget(&mut remaining, 6));
        assert_eq!(remaining, 0);
        assert!(take_budget(&mut remaining, 0));
        assert!(!take_budget(&mut remaining, 1));
    }
}
