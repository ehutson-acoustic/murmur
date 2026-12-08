//! Command-line access to the engine, for testing without the app.

use std::path::PathBuf;
use std::time::Instant;

use anyhow::Result;
use clap::{Parser, Subcommand};

use murmur_core::config::{self, Config};
use murmur_core::{audio, cleanup, models, replace, stt, tidy};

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
    }
    Ok(())
}
