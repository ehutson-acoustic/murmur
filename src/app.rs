//! The menu-bar app: tray icon, hold-to-talk hotkey, and the record → transcribe →
//! clean up → paste pipeline.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use anyhow::{Result, anyhow};
use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use tao::event::{Event, StartCause};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{TrayIcon, TrayIconBuilder};

use crate::audio::{self, Recording, WHISPER_RATE};
use crate::config::{self, Config};
use crate::icons::{Look, icon};
use crate::stt::Transcriber;
use crate::{cleanup, paste};

/// Recordings shorter than this are treated as an accidental tap.
const MIN_RECORDING_SECS: f32 = 0.3;
/// Below this RMS level the recording is treated as silence.
const SILENCE_RMS: f32 = 0.002;

enum UserEvent {
    HotKey(GlobalHotKeyEvent),
    Menu(MenuEvent),
    Finished(Result<Outcome, String>),
}

struct Outcome {
    raw: String,
    text: String,
    cleaned: bool,
}

struct Ui {
    tray: TrayIcon,
    status: MenuItem,
    cleanup: CheckMenuItem,
    copy_last: MenuItem,
    open_config: MenuItem,
    quit: MenuItem,
}

pub fn run(cfg: Config) -> Result<()> {
    let hotkey: HotKey = cfg
        .hotkey
        .parse()
        .map_err(|e| anyhow!("hotkey {:?} in the config: {e}", cfg.hotkey))?;

    eprintln!("Loading {} ...", cfg.model.display());
    let transcriber = Arc::new(Transcriber::load(
        &cfg.model,
        &cfg.language,
        &cfg.vocabulary,
    )?);
    eprintln!("Ready. Hold {} to dictate.", cfg.hotkey);

    #[allow(unused_mut)]
    let mut event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    #[cfg(target_os = "macos")]
    {
        use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS};
        // Menu-bar only: no Dock icon, no app switcher entry.
        event_loop.set_activation_policy(ActivationPolicy::Accessory);
    }

    let proxy = event_loop.create_proxy();
    GlobalHotKeyEvent::set_event_handler(Some(move |e| {
        let _ = proxy.send_event(UserEvent::HotKey(e));
    }));
    let proxy = event_loop.create_proxy();
    MenuEvent::set_event_handler(Some(Arc::new(move |e| {
        let _ = proxy.send_event(UserEvent::Menu(e));
    })));

    let hotkeys = GlobalHotKeyManager::new()?;
    hotkeys
        .register(hotkey)
        .map_err(|e| anyhow!("registering {}: {e} (is another app using it?)", cfg.hotkey))?;

    let cleanup_on = Arc::new(AtomicBool::new(cfg.cleanup));
    let proxy = event_loop.create_proxy();
    let mut ui: Option<Ui> = None;
    let mut recording: Option<(Recording, Instant)> = None;
    let mut busy = 0usize;
    let mut last_text = String::new();

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        let _keep_alive = &hotkeys;

        match event {
            Event::NewEvents(StartCause::Init) => match build_ui(&cfg) {
                Ok(built) => ui = Some(built),
                Err(e) => {
                    eprintln!("could not create the tray icon: {e}");
                    *control_flow = ControlFlow::Exit;
                }
            },

            Event::UserEvent(UserEvent::HotKey(e)) if e.id == hotkey.id() => {
                let Some(ui) = ui.as_ref() else { return };
                match e.state {
                    HotKeyState::Pressed if recording.is_none() => match Recording::start() {
                        Ok(r) => {
                            recording = Some((r, Instant::now()));
                            sound(&cfg, "Tink");
                            set_state(ui, Look::Recording, "Listening…");
                        }
                        Err(err) => {
                            eprintln!("{err:#}");
                            set_state(ui, Look::Idle, &format!("Mic error: {err}"));
                        }
                    },
                    HotKeyState::Released => {
                        let Some((rec, started)) = recording.take() else {
                            return;
                        };
                        let held = started.elapsed().as_secs_f32();
                        let samples = rec.finish();
                        sound(&cfg, "Pop");
                        let secs = samples.len() as f32 / WHISPER_RATE as f32;
                        if held < MIN_RECORDING_SECS || audio::rms(&samples) < SILENCE_RMS {
                            eprintln!("skipped: {secs:.1}s, too short or silent");
                            if busy == 0 {
                                set_state(ui, Look::Idle, "Idle");
                            }
                            return;
                        }
                        busy += 1;
                        set_state(ui, Look::Processing, "Transcribing…");
                        let transcriber = transcriber.clone();
                        let cfg = cfg.clone();
                        let clean = cleanup_on.load(Ordering::Relaxed);
                        let proxy = proxy.clone();
                        std::thread::spawn(move || {
                            let result = process(&transcriber, &cfg, clean, &samples)
                                .map_err(|e| format!("{e:#}"));
                            let _ = proxy.send_event(UserEvent::Finished(result));
                        });
                    }
                    _ => {}
                }
            }

            Event::UserEvent(UserEvent::Finished(result)) => {
                busy = busy.saturating_sub(1);
                let Some(ui) = ui.as_ref() else { return };
                match result {
                    Ok(out) => {
                        eprintln!(
                            "raw:   {}\n{}: {}",
                            out.raw,
                            if out.cleaned { "clean" } else { "paste" },
                            out.text
                        );
                        if !out.text.is_empty() {
                            last_text = out.text;
                        }
                        ui.copy_last.set_enabled(!last_text.is_empty());
                        if busy == 0 && recording.is_none() {
                            set_state(ui, Look::Idle, "Idle");
                        }
                    }
                    Err(e) => {
                        eprintln!("error: {e}");
                        set_state(ui, Look::Idle, &format!("Error: {e}"));
                    }
                }
            }

            Event::UserEvent(UserEvent::Menu(e)) => {
                let Some(ui) = ui.as_ref() else { return };
                if e.id == *ui.cleanup.id() {
                    cleanup_on.store(ui.cleanup.is_checked(), Ordering::Relaxed);
                } else if e.id == *ui.copy_last.id() {
                    let _ = paste::copy(&last_text);
                } else if e.id == *ui.open_config.id() {
                    open(&config::config_path());
                } else if e.id == *ui.quit.id() {
                    *control_flow = ControlFlow::Exit;
                }
            }

            _ => {}
        }
    })
}

/// Runs on a worker thread.
fn process(
    transcriber: &Transcriber,
    cfg: &Config,
    clean: bool,
    samples: &[f32],
) -> Result<Outcome> {
    let t = Instant::now();
    let raw = transcriber.transcribe(samples)?;
    eprintln!(
        "whisper: {:.1}s of audio in {:.2}s",
        samples.len() as f32 / WHISPER_RATE as f32,
        t.elapsed().as_secs_f32()
    );
    if raw.is_empty() {
        return Ok(Outcome {
            raw,
            text: String::new(),
            cleaned: false,
        });
    }

    let (text, cleaned) = if clean {
        let t = Instant::now();
        match cleanup::clean(&raw, cfg) {
            Ok(c) => {
                eprintln!("claude: {:.2}s", t.elapsed().as_secs_f32());
                (c, true)
            }
            Err(e) => {
                eprintln!("cleanup skipped: {e:#}");
                (raw.clone(), false)
            }
        }
    } else {
        (raw.clone(), false)
    };

    paste::paste(&text, cfg.restore_clipboard)?;
    Ok(Outcome { raw, text, cleaned })
}

fn build_ui(cfg: &Config) -> Result<Ui> {
    let status = MenuItem::new("Idle", false, None);
    let hint = MenuItem::new(format!("Hold {} to dictate", cfg.hotkey), false, None);
    let cleanup = CheckMenuItem::new("Clean up with Claude", true, cfg.cleanup, None);
    let copy_last = MenuItem::new("Copy last dictation", false, None);
    let open_config = MenuItem::new("Open config file", true, None);
    let quit = MenuItem::new("Quit Murmur", true, None);

    let menu = Menu::new();
    menu.append_items(&[
        &status,
        &hint,
        &PredefinedMenuItem::separator(),
        &cleanup,
        &copy_last,
        &open_config,
        &PredefinedMenuItem::separator(),
        &quit,
    ])?;

    let tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip("Murmur")
        .with_icon_templated(icon(Look::Idle))
        .build()?;

    Ok(Ui {
        tray,
        status,
        cleanup,
        copy_last,
        open_config,
        quit,
    })
}

fn set_state(ui: &Ui, look: Look, text: &str) {
    let _ = if matches!(look, Look::Idle) {
        ui.tray.set_icon_templated(Some(icon(look)))
    } else {
        ui.tray.set_icon(Some(icon(look)))
    };
    let short: String = text.chars().take(60).collect();
    ui.status.set_text(&short);
    let _ = ui.tray.set_tooltip(Some(format!("Murmur: {short}")));
}

fn sound(cfg: &Config, name: &str) {
    #[cfg(target_os = "macos")]
    if cfg.sounds
        && let Ok(mut child) = std::process::Command::new("afplay")
            .arg(format!("/System/Library/Sounds/{name}.aiff"))
            .spawn()
    {
        std::thread::spawn(move || child.wait());
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (cfg, name);
}

fn open(path: &std::path::Path) {
    #[cfg(target_os = "macos")]
    let opener = "open";
    #[cfg(not(target_os = "macos"))]
    let opener = "xdg-open";
    let _ = std::process::Command::new(opener).arg(path).spawn();
}
