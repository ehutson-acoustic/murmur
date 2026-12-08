//! Command-line access to the engine, for testing without the app.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use clap::{Parser, Subcommand};

use murmur_core::config::{self, Config};
use murmur_core::{audio, cleanup, models, preview, replace, stt, tidy};

#[derive(Parser)]
#[command(version, about = "Murmur's engine from the command line")]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Transcribe a WAV file and print the raw and cleaned text, without pasting.
    Transcribe {
        wav: PathBuf,
        /// Skip the Claude cleanup step.
        #[arg(long)]
        no_cleanup: bool,
        /// Start claude only after transcribing, instead of before loading the
        /// model as the app does when recording starts (for timing comparisons).
        #[arg(long)]
        cold: bool,
        /// Apply the profile for this app, as if it had focus when recording started.
        #[arg(long)]
        app: Option<String>,
        /// Use the `[[profiles]]` from this TOML file instead of the config's,
        /// to try profiles without editing the config file.
        #[arg(long)]
        profiles: Option<PathBuf>,
    },
    /// Run a voice command through Claude as the app would, without recording,
    /// copying or pasting: prints the text that would replace the selection.
    Command {
        /// The spoken instruction, e.g. "make this friendlier".
        #[arg(long)]
        instruction: String,
        /// The selected text; leave out to test writing with nothing selected.
        #[arg(long)]
        selection: Option<String>,
        /// Model to use instead of the configured `command_model`.
        #[arg(long)]
        model: Option<String>,
    },
    /// List microphones.
    Devices,
    /// List models, installed and downloadable.
    Models,
    /// Print the config file path.
    ConfigPath,
    /// Dev: play a WAV file in real time as if it were being spoken, with and
    /// without the live preview, and time the final transcription after "key-up".
    #[command(hide = true)]
    Simulate {
        wav: PathBuf,
        /// Runs of each kind (without and with preview, alternating).
        #[arg(long, default_value_t = 3)]
        runs: usize,
        /// Print the preview texts as they arrive.
        #[arg(long)]
        show: bool,
    },
}

fn main() -> Result<()> {
    let cfg = Config::load()?;
    match Cli::parse().command {
        Cmd::Transcribe {
            wav,
            no_cleanup,
            cold,
            app,
            profiles,
        } => {
            let mut cfg = cfg;
            if let Some(path) = profiles {
                let text = std::fs::read_to_string(&path)?;
                cfg.profiles = toml::from_str::<Config>(&text)?.profiles;
            }
            let app = app.unwrap_or_default();
            if cfg.profile_for(&app).is_some_and(|p| p.block) {
                eprintln!("dictation is off in {app}");
                return Ok(());
            }
            let cfg = cfg.for_app(&app);
            if !app.is_empty() {
                eprintln!(
                    "app {app}: cleanup {}, paste {}, instructions {:?}",
                    cfg.cleanup, cfg.auto_paste, cfg.cleanup_instructions
                );
            }
            let samples = audio::read_wav(&wav)?;
            let warm = if no_cleanup || cold {
                None
            } else {
                cleanup::prewarm(&cfg);
                cleanup::take_warm()
            };
            let t = Instant::now();
            let transcriber = stt::Transcriber::load(&cfg.model)?;
            eprintln!("model loaded in {:.2}s", t.elapsed().as_secs_f32());
            let t = Instant::now();
            let raw = transcriber.transcribe(&samples, &cfg.language, &cfg.vocabulary)?;
            eprintln!(
                "whisper: {:.1}s of audio in {:.2}s",
                samples.len() as f32 / audio::WHISPER_RATE as f32,
                t.elapsed().as_secs_f32()
            );
            println!("raw:   {raw}");
            // MURMUR_TEST_REPLACEMENTS="from=to;from=to" adds rules for a test run
            // without editing the config file.
            let mut rules = cfg.replacements.clone();
            for pair in std::env::var("MURMUR_TEST_REPLACEMENTS")
                .unwrap_or_default()
                .split(';')
            {
                if let Some((from, to)) = pair.split_once('=') {
                    rules.push(replace::Replacement {
                        from: from.into(),
                        to: to.replace("\\n", "\n"),
                    });
                }
            }
            let prepared = replace::apply_before_cleanup(&rules, &raw);
            if prepared != raw {
                println!("fixed: {prepared}");
            }
            // What the app pastes when Claude is not used (see `tidy`).
            let local = || {
                if cfg.local_tidy {
                    let tidied = tidy::tidy(&raw, &cfg.language);
                    println!("tidy:  {}", replace::apply(&rules, &tidied));
                }
            };
            if !no_cleanup && cleanup::wanted(&prepared, &cfg) {
                let t = Instant::now();
                match cleanup::clean(&prepared, &cfg, warm) {
                    Ok(c) => {
                        eprintln!("claude: {:.2}s", t.elapsed().as_secs_f32());
                        println!("clean: {}", replace::apply(&rules, &c));
                    }
                    Err(e) => {
                        eprintln!("cleanup failed: {e:#}");
                        local();
                    }
                }
            } else {
                local();
            }
        }
        Cmd::Command {
            instruction,
            selection,
            model,
        } => {
            let mut cfg = cfg;
            if let Some(m) = model {
                cfg.command_model = m;
            }
            let t = Instant::now();
            let out = cleanup::apply_command(&instruction, selection.as_deref(), &cfg, None)?;
            eprintln!(
                "claude ({}): {:.2}s",
                cfg.command_model,
                t.elapsed().as_secs_f32()
            );
            println!("{out}");
        }
        Cmd::Devices => audio::input_devices().iter().for_each(|d| println!("{d}")),
        Cmd::Models => {
            for m in models::list() {
                let mark = if m.installed { "installed" } else { "" };
                println!("{:<22} {:<10} {}", m.name, mark, m.description);
            }
        }
        Cmd::ConfigPath => println!("{}", config::config_path().display()),
        Cmd::Simulate { wav, runs, show } => simulate(&cfg, &wav, runs, show)?,
    }
    Ok(())
}

/// The microphone's rate in the simulation, so snapshots resample as they would live.
const SIM_RATE: u32 = 48_000;

fn simulate(cfg: &Config, wav: &Path, runs: usize, show: bool) -> Result<()> {
    let samples = audio::resample(&audio::read_wav(wav)?, audio::WHISPER_RATE, SIM_RATE);
    let secs = samples.len() as f32 / SIM_RATE as f32;
    let transcriber = Arc::new(stt::Transcriber::load(&cfg.model)?);
    // The first whisper run compiles Metal shaders; keep it out of the numbers.
    transcriber.transcribe(&audio::read_wav(wav)?, &cfg.language, &cfg.vocabulary)?;
    eprintln!("{}: {secs:.1}s of audio, {runs} runs each", wav.display());
    let mut off = Vec::new();
    let mut on = Vec::new();
    // Runs where a preview pass was running at key-up and had to be aborted.
    let mut mid = Vec::new();
    for run in 0..runs * 2 {
        let with_preview = run % 2 == 1;
        // Start the preview a little later each run so key-up lands at different
        // points of its passes, including in the middle of one.
        let phase = Duration::from_millis((run as u64 / 2 * 230) % 800);
        let (took, stats, text) = simulate_once(
            cfg,
            &samples,
            &transcriber,
            with_preview.then_some(phase),
            show,
        )?;
        match &stats {
            Some(s) => eprintln!(
                "  preview on:  final {:.2}s | {} passes, busiest {:.2}s, avg {:.2}s, {} skipped, \
                 running at key-up: {}, stopped in {:.3}s",
                took.as_secs_f32(),
                s.passes,
                s.busiest.as_secs_f32(),
                s.total.as_secs_f32() / s.passes.max(1) as f32,
                s.skipped,
                s.aborted,
                s.stop_latency.as_secs_f32()
            ),
            None => eprintln!("  preview off: final {:.2}s", took.as_secs_f32()),
        }
        if run < 2 {
            println!(
                "final ({}): {text}",
                if with_preview { "on" } else { "off" }
            );
        }
        if with_preview { &mut on } else { &mut off }.push(took.as_secs_f32());
        if stats.is_some_and(|s| s.aborted) {
            mid.push(took.as_secs_f32());
        }
    }
    for (name, v) in [("off", &mut off), ("on", &mut on), ("mid", &mut mid)] {
        if v.is_empty() {
            continue;
        }
        v.sort_by(f32::total_cmp);
        let mean = v.iter().sum::<f32>() / v.len() as f32;
        println!(
            "preview {name:<3}  n {}  mean {mean:.2}s  median {:.2}s  min {:.2}s  max {:.2}s",
            v.len(),
            v[v.len() / 2],
            v[0],
            v[v.len() - 1]
        );
    }
    Ok(())
}

/// Feeds `samples` in 10 ms chunks at real-time speed, then does what the engine does
/// at key-up: stop the preview, resample everything and transcribe it. Returns the
/// time from key-up to the transcript.
fn simulate_once(
    cfg: &Config,
    samples: &[f32],
    transcriber: &Arc<stt::Transcriber>,
    preview_after: Option<Duration>,
    show: bool,
) -> Result<(Duration, Option<preview::Stats>, String)> {
    let buf = Arc::new(Mutex::new(Vec::with_capacity(samples.len())));
    let started = Instant::now();
    let start_preview = || {
        preview::Preview::start(
            audio::Tap::new(buf.clone(), SIM_RATE),
            transcriber.clone(),
            cfg.language.clone(),
            cfg.vocabulary.clone(),
            move |text| {
                if show {
                    eprintln!("    {:5.1}s  {text}", started.elapsed().as_secs_f32());
                }
            },
            |_| {},
        )
    };
    let mut preview = None;
    let chunk = SIM_RATE as usize / 100;
    for (i, part) in samples.chunks(chunk).enumerate() {
        if preview.is_none() && preview_after.is_some_and(|d| started.elapsed() >= d) {
            preview = Some(start_preview());
        }
        buf.lock().unwrap().extend_from_slice(part);
        let due = Duration::from_millis(10 * (i as u64 + 1));
        if let Some(wait) = due.checked_sub(started.elapsed()) {
            std::thread::sleep(wait);
        }
    }
    let key_up = Instant::now();
    if let Some(p) = &preview {
        p.stop();
    }
    let raw = std::mem::take(&mut *buf.lock().unwrap());
    let full = audio::resample(&raw, SIM_RATE, audio::WHISPER_RATE);
    let text = transcriber.transcribe(&full, &cfg.language, &cfg.vocabulary)?;
    let took = key_up.elapsed();
    Ok((took, preview.map(|p| p.finish()), text))
}
