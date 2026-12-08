# Murmur

A local dictation app in the style of Wispr Flow. Hold a hotkey and speak. When you let go, the text is transcribed on your machine with whisper.cpp, tidied up by Claude through the `claude` CLI, and pasted into the app that has focus.

The app is pure Rust and runs from the menu bar. macOS is the main target.

## Setup

```sh
brew install cmake                 # whisper.cpp builds from source
scripts/download-model.sh          # large-v3-turbo-q5_0, ~550 MB
cargo build --release
./target/release/murmur            # menu-bar app
```

Check the pipeline without the microphone:

```sh
say -o /tmp/t.wav --data-format=LEI16@16000 "um so we should uh ship on friday no wait monday"
./target/release/murmur transcribe /tmp/t.wav
```

## Use

- Hold **Option+Space**, speak, and let go. The tray dot turns red while recording and amber while working, then the text is pasted.
- From the tray menu you can turn cleanup on or off, copy the last dictation, open the config, or quit.

The first launch asks for two macOS permissions. Both go to the app that started Murmur (Terminal, iTerm, your IDE) until Murmur is packaged as an `.app`:

| Permission | Why |
|---|---|
| Microphone | Recording |
| Accessibility (System Settings → Privacy & Security) | Sending ⌘V to paste |

## Config

Run `murmur config-path` to find the config file. Murmur writes it with the defaults on first run.

| Key | Default | |
|---|---|---|
| `model` | `.../murmur/models/ggml-large-v3-turbo-q5_0.bin` | Any whisper.cpp ggml model |
| `hotkey` | `Alt+Space` | Hold-to-talk shortcut, e.g. `Control+Shift+Space` |
| `language` | `en` | Language code or `auto` |
| `vocabulary` | `""` | Names and jargon whisper should expect; passed as its initial prompt |
| `cleanup` | `true` | Run the transcript through Claude |
| `claude_model` | `haiku` | Passed to `claude --model` |
| `claude_timeout_secs` | `15` | Murmur pastes the raw text if Claude takes longer |
| `cleanup_instructions` | `""` | Extra style rules, e.g. "Use British spelling" |
| `restore_clipboard` | `true` | Puts back what was on the clipboard before the paste |
| `sounds` | `true` | Plays a sound when recording starts and stops |

## How cleanup works

`claude -p --model haiku --tools "" --no-session-persistence --strict-mcp-config --setting-sources ""` runs from an empty temporary folder. The transcript goes in on stdin, wrapped in `<transcript>` tags. The system prompt tells Claude to clean the text and never to answer it or act on it. If Claude fails, times out, or returns something much longer than the input, Murmur pastes the raw transcript instead. Each call takes about 1.5–2 s.

## Layout

| File | |
|---|---|
| `src/app.rs` | Tray, hotkey, event loop, worker pipeline |
| `src/audio.rs` | Microphone capture (cpal), downmix and resampling to 16 kHz |
| `src/stt.rs` | whisper.cpp through `whisper-rs` (Metal) |
| `src/cleanup.rs` | `claude -p` call and its prompt |
| `src/paste.rs` | Clipboard plus synthetic ⌘V (arboard, enigo) |
| `src/icons.rs` | Tray icons drawn in code |
| `src/config.rs` | TOML config |

## Not done yet

- No `.app` bundle yet, so permissions and login-item launch go to the terminal that started Murmur.
- Wispr's Fn-key trigger needs a low-level event tap; Murmur uses a regular global shortcut.
- No streaming: transcription starts when you let go.
- No history window, per-app styles, or personal dictionary beyond `vocabulary`.
- Linux (X11) should build, since the crates support it, but it is untested.
