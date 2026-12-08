//! Optional direct path to the Anthropic Messages API, for users who have an API
//! key. Without one (the usual case) Murmur uses the Claude Code CLI, see `cleanup`.
//!
//! The key lives in the macOS Keychain, never in `config.toml` and never in the
//! log. It stays out of every process's argument list too (visible in `ps`):
//! - stored through `security -i`, which reads its commands from stdin, instead of
//!   `security add-generic-password -w <key>`;
//! - sent through `curl --config -`, which reads the URL, headers and body from
//!   stdin, instead of `-H "x-api-key: ..."`.
//!
//! There is no HTTP client crate; like the model downloads this shells out to
//! `/usr/bin/curl` rather than adding a TLS stack.

use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};

const SERVICE: &str = "dev.sandbox.murmur";
const ACCOUNT: &str = "anthropic-api-key";
const SECURITY: &str = "/usr/bin/security";
#[cfg(not(test))]
const API_URL: &str = "https://api.anthropic.com/v1/messages";
const API_VERSION: &str = "2023-06-01";

// --- Keychain ----------------------------------------------------------------

/// Stores `key` in the login keychain, replacing an earlier one. Only the
/// characters of real keys (`sk-ant-...`: letters, digits, `-`, `_`) are accepted,
/// which also keeps the `security` command line below free of quoting problems.
pub fn key_set(key: &str) -> Result<()> {
    key_set_in(SERVICE, key.trim())
}

/// Removes the stored key (not an error when there is none).
pub fn key_clear() -> Result<()> {
    key_clear_in(SERVICE)
}

/// Whether a key is stored. Does not read the secret itself.
pub fn key_present() -> bool {
    key_present_in(SERVICE)
}

fn valid_key(key: &str) -> bool {
    (8..=512).contains(&key.len())
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn key_set_in(service: &str, key: &str) -> Result<()> {
    if !valid_key(key) {
        bail!("that does not look like an Anthropic API key (sk-ant-...)");
    }
    // `security -i` reads commands from stdin: unlike `-w <key>` on the command
    // line, the key is never in the argument list. (`-w` with no value would ask
    // on the terminal, which an app does not have.)
    let mut child = Command::new(SECURITY)
        .arg("-i")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("starting /usr/bin/security")?;
    let line = format!("add-generic-password -a {ACCOUNT} -s {service} -w {key} -U\n");
    child
        .stdin
        .take()
        .context("no stdin")?
        .write_all(line.as_bytes())
        .context("sending the key to the keychain")?;
    let out = child.wait_with_output()?;
    if !out.status.success() || !key_present_in(service) {
        // security's messages do not include the secret, but scrub it anyway.
        let msg = String::from_utf8_lossy(&out.stderr).replace(key, "***");
        bail!("the keychain refused the key: {}", msg.trim());
    }
    Ok(())
}

fn key_clear_in(service: &str) -> Result<()> {
    if !key_present_in(service) {
        return Ok(());
    }
    let out = Command::new(SECURITY)
        .args(["delete-generic-password", "-a", ACCOUNT, "-s", service])
        .output()
        .context("starting /usr/bin/security")?;
    if !out.status.success() {
        bail!(
            "could not remove the key: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
}

fn key_present_in(service: &str) -> bool {
    Command::new(SECURITY)
        .args(["find-generic-password", "-a", ACCOUNT, "-s", service])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn key_read_in(service: &str) -> Option<String> {
    let out = Command::new(SECURITY)
        .args(["find-generic-password", "-a", ACCOUNT, "-s", service, "-w"])
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let key = String::from_utf8(out.stdout).ok()?.trim().to_string();
    (out.status.success() && valid_key(&key)).then_some(key)
}

// --- Which endpoint and key `cleanup::ask` uses ------------------------------

/// The endpoint and the stored key, if there is one.
#[cfg(not(test))]
pub fn credentials() -> Option<(String, String)> {
    Some((API_URL.to_string(), key_read_in(SERVICE)?))
}

/// Tests set (url, key) per thread with [`test_credentials`]; they never touch the
/// real keychain or the real API, and the real endpoint cannot be redirected in a
/// normal build.
#[cfg(test)]
pub fn credentials() -> Option<(String, String)> {
    TEST_CREDENTIALS.with(|c| c.borrow().clone())
}

#[cfg(test)]
thread_local! {
    static TEST_CREDENTIALS: std::cell::RefCell<Option<(String, String)>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub fn test_credentials(url: &str, key: &str) {
    TEST_CREDENTIALS.with(|c| *c.borrow_mut() = Some((url.to_string(), key.to_string())));
}

// --- Messages API ------------------------------------------------------------

/// The API id for a settings alias; anything else (a full id) passes through.
pub fn model_id(model: &str) -> &str {
    match model {
        "haiku" => "claude-haiku-5-5",
        "sonnet" => "claude-sonnet-5-5",
        "opus" => "claude-opus-5-5",
        other => other,
    }
}

fn request_body(model: &str, system: &str, message: &str, max_tokens: u32) -> String {
    json!({
        "model": model_id(model),
        "max_tokens": max_tokens,
        "system": system,
        "messages": [{ "role": "user", "content": message }],
    })
    .to_string()
}

/// One Messages API call: returns the reply's text. `url` and `key` come from
/// [`credentials`]; the call is cut off after `timeout`.
pub fn complete(
    url: &str,
    key: &str,
    model: &str,
    system: &str,
    message: &str,
    max_tokens: u32,
    timeout: Duration,
) -> Result<String> {
    let body = request_body(model, system, message, max_tokens);
    let (status, reply) = post(url, key, &body, timeout)?;
    parse_reply(status, &reply)
}

/// Inside a double-quoted curl config value, only `\` and `"` need escaping here
/// (the JSON body has no raw control characters).
fn quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The curl config sent on stdin: everything secret or private is in here, not in
/// the argument list.
fn curl_config(url: &str, key: &str, body: &str, timeout: Duration) -> String {
    let mut c = String::new();
    c.push_str("silent\nshow-error\n");
    c.push_str(&format!(
        "max-time = {:.3}\n",
        timeout.as_secs_f64().max(0.5)
    ));
    c.push_str("connect-timeout = 10\n");
    if url.starts_with("https://") {
        c.push_str("proto = \"=https\"\n");
    }
    c.push_str(&format!("url = {}\n", quote(url)));
    c.push_str(&format!(
        "header = {}\n",
        quote(&format!("x-api-key: {key}"))
    ));
    c.push_str(&format!(
        "header = {}\n",
        quote(&format!("anthropic-version: {API_VERSION}"))
    ));
    c.push_str("header = \"content-type: application/json\"\n");
    c.push_str(&format!("data-binary = {}\n", quote(body)));
    // The status after the body, so an error reply can be told from a good one.
    c.push_str("write-out = \"\\n%{http_code}\"\n");
    c
}

fn post(url: &str, key: &str, body: &str, timeout: Duration) -> Result<(u16, String)> {
    let deadline = Instant::now() + timeout;
    let mut child = Command::new("/usr/bin/curl")
        .args(["--config", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("starting /usr/bin/curl")?;

    // Written and read on their own threads: a large body must not block on a full
    // pipe if curl exits early.
    let config = curl_config(url, key, body, timeout);
    let mut stdin = child.stdin.take().context("no stdin")?;
    std::thread::spawn(move || {
        let _ = stdin.write_all(config.as_bytes());
    });
    let stdout = pipe_reader(child.stdout.take().context("no stdout")?);
    let stderr = pipe_reader(child.stderr.take().context("no stderr")?);

    let status = loop {
        if let Some(s) = child.try_wait()? {
            break s;
        }
        // curl has its own --max-time; this is the backstop if it hangs anyway.
        if Instant::now() > deadline + Duration::from_millis(1500) {
            let _ = child.kill();
            let _ = child.wait();
            bail!("no answer within {timeout:?}");
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let out = stdout.join().unwrap_or_default();
    if !status.success() {
        let err = stderr.join().unwrap_or_default();
        if status.code() == Some(28) {
            bail!("no answer within {timeout:?}");
        }
        bail!("curl failed ({status}): {}", err.trim());
    }
    let (reply, code) = out.rsplit_once('\n').context("no status from curl")?;
    let code = code.trim().parse().context("bad status from curl")?;
    Ok((code, reply.to_string()))
}

fn pipe_reader(mut pipe: impl Read + Send + 'static) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = pipe.read_to_end(&mut buf);
        String::from_utf8_lossy(&buf).into_owned()
    })
}

/// The text of a reply, or an error built from the status and the error body.
/// Messages carry the status and the API's error type only: nothing from the
/// request or the reply text, so they are safe to log.
fn parse_reply(status: u16, body: &str) -> Result<String> {
    let v: Value = serde_json::from_str(body)
        .map_err(|_| anyhow!("HTTP {status} with a reply that is not JSON"))?;
    if !(200..300).contains(&status) || v["type"] == "error" {
        let kind = v["error"]["type"].as_str().unwrap_or("unknown");
        bail!("API error, HTTP {status} ({kind})");
    }
    // Cut-off or refused answers must not be pasted as if complete.
    if let Some(r @ ("max_tokens" | "refusal")) = v["stop_reason"].as_str() {
        bail!("API reply stopped early ({r})");
    }
    let blocks = v["content"]
        .as_array()
        .context("API reply has no content")?;
    let text: String = blocks
        .iter()
        .filter(|b| b["type"] == "text")
        .filter_map(|b| b["text"].as_str())
        .collect();
    if text.is_empty() {
        bail!("API reply has no text");
    }
    Ok(text)
}

#[cfg(test)]
pub(crate) mod tests {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;

    use super::*;

    #[test]
    fn maps_aliases_and_passes_ids_through() {
        assert_eq!(model_id("haiku"), "claude-haiku-5-5");
        assert_eq!(model_id("sonnet"), "claude-sonnet-5-5");
        assert_eq!(model_id("opus"), "claude-opus-5-5");
        assert_eq!(model_id("claude-opus-4-1"), "claude-opus-4-1");
    }

    #[test]
    fn builds_the_request_body() {
        let body: Value =
            serde_json::from_str(&request_body("haiku", "be brief", "hi \"there\"\n", 300))
                .unwrap();
        assert_eq!(
            body,
            json!({
                "model": "claude-haiku-5-5",
                "max_tokens": 300,
                "system": "be brief",
                "messages": [{"role": "user", "content": "hi \"there\"\n"}],
            })
        );
    }

    #[test]
    fn parses_text_and_joins_blocks() {
        let one = r#"{"type":"message","content":[{"type":"text","text":"Hello."}],"stop_reason":"end_turn"}"#;
        assert_eq!(parse_reply(200, one).unwrap(), "Hello.");
        let many = r#"{"content":[{"type":"text","text":"A"},{"type":"thinking","thinking":"x"},{"type":"text","text":"B"}]}"#;
        assert_eq!(parse_reply(200, many).unwrap(), "AB");
    }

    #[test]
    fn parses_error_bodies_without_the_message() {
        let body = r#"{"type":"error","error":{"type":"authentication_error","message":"invalid x-api-key"}}"#;
        let err = parse_reply(401, body).unwrap_err().to_string();
        assert!(
            err.contains("401") && err.contains("authentication_error"),
            "{err}"
        );
        assert!(!err.contains("invalid x-api-key"));
    }

    #[test]
    fn rejects_malformed_truncated_and_empty_replies() {
        assert!(parse_reply(502, "<html>bad gateway</html>").is_err());
        assert!(parse_reply(200, r#"{"content":[]}"#).is_err());
        assert!(
            parse_reply(
                200,
                r#"{"content":[{"type":"text","text":"x"}],"stop_reason":"max_tokens"}"#
            )
            .is_err()
        );
        assert!(parse_reply(200, r#"{"foo":1}"#).is_err());
    }

    #[test]
    fn key_shape_is_checked() {
        assert!(valid_key("sk-ant-api03-AbC_123-xyz"));
        for bad in [
            "",
            "short",
            "has space in it",
            "quote\"d-key-123",
            "new\nline-123",
            "semi;colon-123",
        ] {
            assert!(!valid_key(bad), "{bad:?}");
        }
        // Rejected before anything reaches the keychain.
        assert!(key_set_in("dev.sandbox.murmur.test", "no good").is_err());
    }

    #[test]
    fn config_carries_secret_and_body_but_quotes_them() {
        let c = curl_config(
            "https://api.anthropic.com/v1/messages",
            "sk-ant-KEY",
            r#"{"a":"b\"c"}"#,
            Duration::from_secs(5),
        );
        assert!(c.contains(r#"header = "x-api-key: sk-ant-KEY""#));
        assert!(c.contains(r#"data-binary = "{\"a\":\"b\\\"c\"}""#), "{c}");
        assert!(c.contains("proto = \"=https\""));
        assert!(c.contains("max-time = 5.000"));
        let plain = curl_config("http://127.0.0.1:1/x", "k", "{}", Duration::from_secs(1));
        assert!(!plain.contains("proto"));
    }

    pub(crate) struct Seen {
        pub head: String,
        pub body: String,
    }

    /// One-shot HTTP server on 127.0.0.1: answers after `delay` and reports what it
    /// received.
    pub(crate) fn serve(
        status: u16,
        reply: &'static str,
        delay: Duration,
    ) -> (String, mpsc::Receiver<Seen>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1/messages", listener.local_addr().unwrap());
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut r = BufReader::new(sock.try_clone().unwrap());
            let mut head = String::new();
            let mut len = 0;
            loop {
                let mut line = String::new();
                r.read_line(&mut line).unwrap();
                if line == "\r\n" || line.is_empty() {
                    break;
                }
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap();
                }
                head.push_str(&line);
            }
            let mut body = vec![0; len];
            r.read_exact(&mut body).unwrap();
            let _ = tx.send(Seen {
                head,
                body: String::from_utf8(body).unwrap(),
            });
            std::thread::sleep(delay);
            let _ = write!(
                sock,
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                reply.len()
            );
        });
        (url, rx)
    }

    const OK: &str = r#"{"type":"message","role":"assistant","content":[{"type":"text","text":"Hi there."}],"stop_reason":"end_turn"}"#;

    #[test]
    fn end_to_end_success_sends_the_documented_request() {
        let (url, seen) = serve(200, OK, Duration::ZERO);
        let out = complete(
            &url,
            "sk-ant-SECRET1",
            "sonnet",
            "sys \"x\"",
            "héllo\nworld",
            512,
            Duration::from_secs(10),
        )
        .unwrap();
        assert_eq!(out, "Hi there.");
        let seen = seen.recv().unwrap();
        let head = seen.head.to_ascii_lowercase();
        assert!(
            seen.head.starts_with("POST /v1/messages HTTP/1.1"),
            "{}",
            seen.head
        );
        assert!(head.contains("x-api-key: sk-ant-secret1"), "{head}");
        assert!(head.contains("anthropic-version: 2023-06-01"));
        assert!(head.contains("content-type: application/json"));
        let body: Value = serde_json::from_str(&seen.body).unwrap();
        assert_eq!(body["model"], "claude-sonnet-5-5");
        assert_eq!(body["max_tokens"], 512);
        assert_eq!(body["system"], "sys \"x\"");
        assert_eq!(body["messages"][0]["content"], "héllo\nworld");
    }

    #[test]
    fn end_to_end_401_is_an_error() {
        let (url, _seen) = serve(
            401,
            r#"{"type":"error","error":{"type":"authentication_error","message":"invalid x-api-key"}}"#,
            Duration::ZERO,
        );
        let err = complete(
            &url,
            "sk-ant-BADKEY12",
            "haiku",
            "s",
            "m",
            100,
            Duration::from_secs(10),
        )
        .unwrap_err()
        .to_string();
        assert!(
            err.contains("401") && err.contains("authentication_error"),
            "{err}"
        );
        assert!(!err.contains("BADKEY12"));
    }

    #[test]
    fn end_to_end_timeout_is_enforced() {
        let (url, _seen) = serve(200, OK, Duration::from_secs(6));
        let started = Instant::now();
        let err = complete(
            &url,
            "sk-ant-SLOWKEY1",
            "haiku",
            "s",
            "m",
            100,
            Duration::from_secs(1),
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("no answer"), "{err}");
        assert!(
            started.elapsed() < Duration::from_secs(4),
            "{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn unreachable_server_is_an_error() {
        let url = {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            format!("http://{}/v1/messages", l.local_addr().unwrap())
        }; // closed again: connection refused
        assert!(
            complete(
                &url,
                "sk-ant-KEY12345",
                "haiku",
                "s",
                "m",
                100,
                Duration::from_secs(5)
            )
            .is_err()
        );
    }

    /// Writes to the real login keychain (under a throwaway service name, removed
    /// at the end), so it only runs on request: `cargo test -- --ignored keychain`.
    #[test]
    #[ignore]
    fn keychain_round_trip() {
        let svc = "dev.sandbox.murmur.test";
        let _ = key_clear_in(svc);
        assert!(!key_present_in(svc));
        key_set_in(svc, "sk-ant-test-AAAA_1111").unwrap();
        assert!(key_present_in(svc));
        assert_eq!(key_read_in(svc).as_deref(), Some("sk-ant-test-AAAA_1111"));
        key_set_in(svc, "sk-ant-test-BBBB_2222").unwrap();
        assert_eq!(key_read_in(svc).as_deref(), Some("sk-ant-test-BBBB_2222"));
        key_clear_in(svc).unwrap();
        assert!(!key_present_in(svc));
        key_clear_in(svc).unwrap();
    }
}
