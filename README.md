# Murmur

A local dictation app for macOS in the style of Wispr Flow. Hold a shortcut, or the fn key, and speak. When you let go, whisper.cpp transcribes the audio on your Mac, Claude tidies the text through the `claude` CLI, and Murmur pastes it into the app you're using.

- **App** (`app/`): SwiftUI. It provides the menu-bar item, the Settings and History windows, the floating "listening" pill, the hold-to-talk shortcut, permissions, and Open at Login.
- **Engine** (`core/`): Rust, linked into the app as a static library through a small C interface. It does microphone capture, transcription, cleanup, paste, history and model downloads.

## Build and install

Requirements:

- Xcode
- Rust
- `brew install cmake` (whisper.cpp builds from source)
- [Claude Code](https://claude.com/claude-code), signed in once in a terminal, for cleanup

```sh
make setup       # checks tools, creates the signing certificate, downloads the model
make run         # builds, installs to ~/Applications and opens Murmur
```

Run `make` on its own to list every target. The ones you'll use most:

| Target | |
|---|---|
| `make try SAY="..."` | Speaks the text with `say` and runs it through the engine, without the app |
| `make check` | fmt, clippy, tests and the Swift build; run before committing |
| `make logs` | Follows the engine log |
| `make restart` | Reopens the installed app without rebuilding |
| `make reset-permissions` | Makes macOS ask for Microphone and Accessibility again |
| `make uninstall` | Removes the app and keeps your data |

On first launch, Settings opens with a setup checklist:

| Item | How to fix it |
|---|---|
| Microphone | Click **Allow…** |
| Accessibility | Needed to paste into other apps and to use the fn key. Click **Open Settings…** and turn on Murmur. |
| Speech model | On the **Speech** tab, use the selected model or download one. `large-v3-turbo-q5_0` is the recommended default. Downloads are pinned to a fixed Hugging Face revision and checked against a SHA-256 before use; models you add to the folder by hand are used as they are. |
| Claude Code CLI | Found automatically in `~/.local/bin`, `~/.claude/local`, `/opt/homebrew/bin` or `/usr/local/bin` |

**Signing:** run `scripts/make-signing-cert.sh` once. It creates a self-signed "Murmur Local Signing" certificate in your login keychain, and `scripts/build-app.sh` signs every build with it, so macOS keeps Murmur's permissions across rebuilds. `$MURMUR_SIGN_IDENTITY` overrides the choice. With no certificate at all, the app is signed ad hoc and you have to turn Accessibility off and on again after each build. Builds use the hardened runtime with only the microphone entitlement (`app/Resources/Murmur.entitlements`).

## Use

- Hold **⌥Space** (or fn, or your own shortcut), speak, and let go.
- Press **Esc** while recording to cancel: nothing is transcribed or pasted. Esc is only intercepted while recording.
- **Hands-free** (General tab, off by default): tap the shortcut (under 0.3 s) to start, tap again to stop and paste. Holding it still works as hold-to-talk. The pill says "tap <shortcut> to finish" while latched. Recordings stop on their own after 10 minutes.
- **Voice commands** ("edit by voice"): select text in any app, hold **⌥⇧Space** (the command shortcut, set or turned off on the General tab), say what to do ("make this friendlier", "translate to German", "turn this into bullet points", "fix the grammar"), and let go. The selection is replaced with Claude's result. With nothing selected, Claude writes what you asked for at the cursor ("write a two-line out-of-office message"). Hold-to-talk only; Esc cancels while you speak; the fn key stays dictation-only.
  - When you let go, Murmur copies the selection with a synthetic ⌘C (after the shortcut's modifier keys are up, so they can't turn it into another shortcut), reads it, and puts your clipboard back. If the clipboard does not change within 0.35 s, nothing was selected. Selections over 20,000 characters, or that aren't text, are refused with a notice.
  - Claude runs with a command prompt (the instruction and the selection in separate tags; the selection is treated as text to edit, never as instructions) and the **Command model** (Sonnet by default: rewriting and translating need more than the Haiku that tidies transcripts). It is started when you press the shortcut, like cleanup. The time limit is 30 s plus 1 s per 250 characters of selection, at most 2 minutes. If Claude fails or times out, nothing in the app changes and a notice says so; the spoken instruction is never pasted.
  - Replacement rules apply to the spoken instruction (to fix names), not to Claude's result.
  - **Privacy:** the selected text, not just what you say, is sent to Anthropic through `claude -p` with your Claude Code login.
  - Limits: apps that copy the current line when nothing is selected (VS Code, some editors) send that line as the selection, and the result is inserted instead of replacing it. Clipboard managers may record the copied selection, since the target app writes it. Claude can't be cancelled once it is thinking (undo in the target app reverts the paste).
  - History lists commands with the spoken instruction and the result (which you can copy). Clean Up Again and Paste Original Transcript are not offered for them.
- A pill near the bottom of the screen shows a live level meter while you speak, then "Transcribing" and "Cleaning up" ("Command" while you speak a command, then "Thinking…").
- With cleanup on, Murmur starts `claude` when you start speaking, so it is ready for the transcript when whisper finishes; it is stopped if the recording is discarded.
- **Live preview** (General tab, on by default): while you speak, the pill also shows the last words recognised so far, on one line. Every second or so, a quick whisper pass runs on the last 8 seconds of audio (skipped while you pause); words may change as more context arrives. It is only a preview: when you let go, the full recording is transcribed as before, and a preview pass still running is aborted so it does not delay the result. Preview text is never pasted, sent to Claude, saved in the history or written to the log.
- The menu-bar icon is red while recording and orange while working.
- The **menu** has: Paste Last Dictation, Paste Original Transcript (the raw whisper text of the last dictation, when cleanup changed it), Clean Up Last Dictation Again (re-runs Claude cleanup with the current settings, including the profile for the app it was dictated into, and copies the result instead of pasting), Recent Dictations (choose one to copy it), History…, quick toggles for cleanup, auto-paste, language and microphone, Settings…, and Quit.
- The **History** window lets you search every dictation, compare it with the original transcript, copy or delete entries, and Clean Up Again (the updated text replaces the entry and is copied, not pasted).
- **Settings** has six tabs:
  - **General:** shortcut, fn key, hands-free, command shortcut and model, paste options, sounds, indicator, live preview, Open at Login.
  - **Speech:** model download and choice, language, microphone, vocabulary.
  - **Cleanup:** on/off, Claude model, timeout, a minimum length below which dictations are pasted without cleanup, your own style instructions, and an optional custom system prompt that replaces the built-in one. With the built-in prompt, a reply much longer than the transcript is discarded as Claude answering instead of cleaning up; a custom prompt skips that check. With a custom prompt the message to Claude is just the transcript in `<transcript>` tags, so your prompt alone says what to do with it.
  - **Local tidy-up** (on the Cleanup tab, on by default): when Claude is not used (cleanup off, a short dictation skipped, or Claude offline, not signed in or timed out), Murmur removes filler words itself instead of pasting the raw transcript. It runs on this Mac in microseconds and is deliberately conservative: it removes "um", "uh", "er", "erm", "uhm", "hmm", "mm" (and stretched spellings) with the commas and ellipses around them, collapses stuttered "I I", "the the", "to to" (a short list of function words; "had had", "that that", "very very" and numbers stay), and repairs spacing, doubled commas and capitalisation. It leaves "like", "you know", "so", "I mean" and self-corrections alone. English only (`en`, `en-US`, ...): with another language or `auto` the text is pasted as transcribed, because "um" and "er" are real words in German and Dutch. Replacement rules still apply. History keeps `raw` as whisper heard it; the entry counts as not cleaned by Claude, so Clean Up Again stays available (it never falls back to the local tidy-up). `murmur-cli transcribe` prints a `tidy:` line when Claude is skipped or fails, or with `--no-cleanup`. The log says which path ran.
  - **Replacements:** exact rules ("when I say" → "write") for spellings and snippets. Matching is case-insensitive, whole-word, longest first; the text is inserted literally (multi-line is fine). Rules run on the transcript before cleanup and again on the result, so they hold even if Claude rephrases; multi-line snippets are inserted only after cleanup, so Claude never rewrites them; a match that already reads as the replacement is left alone. Punctuation next to a match is kept, except that one trailing `. , ; : ! ?` is dropped after a multi-line snippet (or one ending in `. ! ?`). History keeps what whisper heard in `raw`. Stored as `[[replacements]]` tables with `from` and `to` in `config.toml`.
  - **Apps:** per-app profiles, chosen by the app that has focus when you press the shortcut (matched by its name as macOS shows it, case-insensitive; the first matching profile wins). Each can turn cleanup on or off for that app, add style instructions after your global ones (e.g. "lowercase, terse" for Slack, "formal" for Mail), paste or only copy, or turn dictation off entirely (password managers: the microphone is not started and a notice says so). Clean Up Again uses the profile of the entry's app. Stored as `[[profiles]]` tables in `config.toml` with `apps`, `cleanup` (`inherit`/`on`/`off`), `instructions`, `paste` (`inherit`/`paste`/`copy`) and `block`.
  - **History:** how many dictations to keep, the data folder, the log.
  - **Anthropic API key (optional, Cleanup tab):** most people never need this; without a key Murmur uses your Claude Code login exactly as described above. If you have an Anthropic API key, paste it, press Save, and turn on "Use my API key instead of Claude Code": cleanup and voice commands then call the Messages API directly (through `/usr/bin/curl`), which skips starting the CLI. Any API failure (network, bad key, rate limit, slow answer, an answer cut off at the token limit) is logged without the key or your text, and the same request then goes to Claude Code with the time that is left (the API gets at most 60 % of the timeout); Claude Code is not pre-started while the API path is on, so such a fallback is a little slower. The key is stored in the macOS Keychain (service `dev.sandbox.murmur`, account `anthropic-api-key`), not in `config.toml`; Settings only shows whether one is stored. It is passed to `security` and `curl` on stdin, so it never appears in the process list. The setting is `use_api_key` in `config.toml` (default `false`). API usage is billed to that key's account. Models: `haiku`, `sonnet`, `opus` map to `claude-haiku-5-5`, `claude-sonnet-5-5`, `claude-opus-5-5`; a full model id is sent as is. The transcript (and, for commands, the selection) goes to Anthropic either way.

## Files

Everything lives in `~/Library/Application Support/murmur/`:

| File | |
|---|---|
| `config.toml` | Settings (the app edits this) |
| `history.jsonl` | Dictations, one JSON object per line |
| `murmur.log` | Engine log; check it when something goes wrong |
| `models/` | whisper.cpp models |

## Command line

`make cli` builds `target/release/murmur-cli`, which uses the same engine:

```sh
say -o /tmp/t.wav --data-format=LEI16@16000 "um so we should uh ship on friday no wait monday"
target/release/murmur-cli transcribe /tmp/t.wav    # raw and cleaned text, no paste
target/release/murmur-cli command --instruction "make this friendlier" --selection "send me the report now"
                                                   # a voice command without the voice; --model to compare
target/release/murmur-cli devices                  # microphones
target/release/murmur-cli models                   # installed and downloadable models
target/release/murmur-cli simulate /tmp/t.wav --runs 3 --show   # dev: replay in real time, time the final pass with and without live preview
```

`transcribe --app Slack` applies that app's profile; add `--profiles file.toml` to use the `[[profiles]]` from another file instead of the config's.

## Layout

| Path | |
|---|---|
| `app/Sources/Murmur/MurmurApp.swift` | App, scenes, app delegate (hotkey → engine, sounds, indicator) |
| `app/Sources/Murmur/Engine.swift` | Swift side of the bridge: observable state, settings, history |
| `app/Sources/Murmur/MenuContent.swift` | Menu-bar icon and menu |
| `app/Sources/Murmur/SettingsView.swift` | Settings tabs, shortcut recorder |
| `app/Sources/Murmur/HistoryView.swift` | History window |
| `app/Sources/Murmur/Hotkey.swift` | Carbon hot key (press and release), fn-key monitor, key names |
| `app/Sources/Murmur/Indicator.swift` | Floating pill (non-activating panel) |
| `app/Sources/Murmur/System.swift` | Permissions, login item, notifications, sounds |
| `app/Sources/CMurmur/murmur.h` | C interface; must match `core/src/ffi.rs` |
| `core/src/engine.rs` | Record → transcribe → clean up → paste → history, as events |
| `core/src/preview.rs` | Live preview while recording (windowing, scheduling, abort) |
| `core/src/{audio,stt,cleanup,tidy,paste,history,models,config,logging}.rs` | The pieces |
| `scripts/build-app.sh`, `scripts/make-icon.swift` | Bundle, icon, signing |

## Not done yet

- No streaming of the final text: the live preview is display-only, and the dictation is transcribed when you let go.
- No notarized build, so it only runs on Macs that build it themselves.
