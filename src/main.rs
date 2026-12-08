mod app;
mod audio;
mod cleanup;
mod config;
mod icons;
mod paste;
mod stt;

use std::path::PathBuf;
use std::time::Instant;

use anyhow::Result;
use clap::{Parser, Subcommand};

use config::Config;

/// Hold a hotkey, speak, and the text is typed into the focused app.
#[derive(Parser)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run the menu-bar app (the default).
    Run,
    /// Transcribe a WAV file and print the raw and cleaned text, without pasting.
    Transcribe {
        wav: PathBuf,
        /// Skip the Claude cleanup step.
        #[arg(long)]
        no_cleanup: bool,
    },
    /// Print the config file path.
    ConfigPath,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let cfg = Config::load()?;
    match cli.command.unwrap_or(Cmd::Run) {
        Cmd::Run => app::run(cfg),
        Cmd::Transcribe { wav, no_cleanup } => {
            let samples = audio::read_wav(&wav)?;
            let t = Instant::now();
            let transcriber = stt::Transcriber::load(&cfg.model, &cfg.language, &cfg.vocabulary)?;
            eprintln!("model loaded in {:.2}s", t.elapsed().as_secs_f32());
            let t = Instant::now();
            let raw = transcriber.transcribe(&samples)?;
            eprintln!(
                "whisper: {:.1}s of audio in {:.2}s",
                samples.len() as f32 / audio::WHISPER_RATE as f32,
                t.elapsed().as_secs_f32()
            );
            println!("raw:   {raw}");
            if !no_cleanup && cfg.cleanup && !raw.is_empty() {
                let t = Instant::now();
                match cleanup::clean(&raw, &cfg) {
                    Ok(c) => {
                        eprintln!("claude: {:.2}s", t.elapsed().as_secs_f32());
                        println!("clean: {c}");
                    }
                    Err(e) => eprintln!("cleanup failed: {e:#}"),
                }
            }
            Ok(())
        }
        Cmd::ConfigPath => {
            println!("{}", config::config_path().display());
            Ok(())
        }
    }
}
