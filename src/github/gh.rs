// SPDX-License-Identifier: MIT OR Apache-2.0
//! The one door to GitHub: the `gh` program, which holds the credential. Nothing here reads,
//! writes or prints a token.

use std::io::Write;
use std::process::Stdio;

use serde_json::Value;

use crate::bail;
use crate::error::{Error, Result};

/// How a `gh` call failed, read from its error text (`gh` exits 1 for all): GitHub's word to
/// slow down (`HTTP 429`, a secondary rate limit, the limit nearly spent); a fault that may
/// pass (`HTTP 5xx`, `HTTP 408`, the network); anything else lasts (`HTTP 4xx`: refused, not
/// found, a bad request).
pub fn failure(err: &str) -> crate::requests::Failure {
    use crate::requests::Failure;
    let e = err.to_ascii_lowercase();
    if e.contains("http 429") || e.contains("rate limit") || e.contains("abuse detection") {
        return Failure::SlowDown;
    }
    // Known to fail before the request is sent: the host not found, no connection made.
    let unsent = [
        "connection refused",
        "could not resolve host",
        "no such host",
        "network is unreachable",
        "tls handshake",
    ];
    // May pass, and may have reached GitHub first: an answer lost or a fault of GitHub's.
    let passing = [
        "http 500",
        "http 502",
        "http 503",
        "http 504",
        "http 408",
        "timeout",
        "timed out",
        "connection reset",
        "unexpected eof",
    ];
    // The words of a failure that may have posted are looked for first: a text holding both
    // (a proxy's 502 whose page says its upstream refused the connection) may have posted.
    if passing.iter().any(|p| e.contains(p)) {
        Failure::Passing
    } else if unsent.iter().any(|p| e.contains(p)) {
        Failure::Unsent
    } else {
        Failure::Lasting
    }
}

/// A write through `gh`: paced, and tried again only where nothing was sent (`paced_write`).
pub fn run_write(args: &[&str], input: Option<&str>) -> Result<String> {
    let what = format!(
        "gh {}",
        args.iter().take(3).copied().collect::<Vec<_>>().join(" ")
    );
    crate::requests::paced_write(&what, || run_once(args, input))
}

/// `gh` with these arguments and, where given, this standard input; its standard output. Each
/// call is paced as the tracker's `[requests]` say, and tried again where it may pass.
pub fn run(args: &[&str], input: Option<&str>) -> Result<String> {
    let what = format!(
        "gh {}",
        args.iter().take(3).copied().collect::<Vec<_>>().join(" ")
    );
    crate::requests::paced(&what, || run_once(args, input))
}

fn run_once(args: &[&str], input: Option<&str>) -> Result<String> {
    let mut cmd = crate::fsutil::own_command("gh");
    cmd.args(args).stdout(Stdio::piped()).stderr(Stdio::piped());
    cmd.stdin(if input.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    });
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            bail!(
                "gh is not on PATH: the GitHub part needs GitHub's command-line tool (https://cli.github.com), signed in"
            )
        }
        Err(e) => bail!("gh: {e}"),
    };
    if let Some(text) = input {
        let mut stdin = child.stdin.take().expect("piped above");
        stdin
            .write_all(text.as_bytes())
            .map_err(|e| Error(format!("gh: writing its input: {e}")))?;
    }
    let out = child
        .wait_with_output()
        .map_err(|e| Error(format!("gh: {e}")))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let err: String = err.trim().chars().take(600).collect();
        bail!(
            "gh {} failed: {err}",
            args.iter().take(3).copied().collect::<Vec<_>>().join(" ")
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// `gh` whose output is JSON.
pub fn json(args: &[&str], input: Option<&str>) -> Result<Value> {
    let out = run(args, input)?;
    serde_json::from_str(&out).map_err(|e| {
        Error(format!(
            "gh {} gave what is not JSON: {e}",
            args.first().unwrap_or(&"")
        ))
    })
}

/// One GraphQL query; its `data`. Any error, a missing `data`, or a rate limit nearly spent
/// (under 200 points left) is an error, so a partial answer is never taken for a whole one.
pub fn graphql(query: &str, variables: &Value) -> Result<Value> {
    let payload = serde_json::json!({"query": query, "variables": variables}).to_string();
    let out = json(&["api", "graphql", "--input", "-"], Some(&payload))?;
    if let Some(errors) = out.get("errors").filter(|e| !e.is_null()) {
        let text: String = errors.to_string().chars().take(800).collect();
        bail!("GraphQL errors: {text}");
    }
    let Some(data) = out.get("data").filter(|d| !d.is_null()).cloned() else {
        bail!("GraphQL returned no data")
    };
    if let Some(rl) = data.get("rateLimit")
        && let Some(left) = rl.get("remaining").and_then(Value::as_i64)
        && left < 200
    {
        bail!(
            "GitHub's rate limit is nearly spent: {left} left, resets {}",
            rl.get("resetAt").and_then(Value::as_str).unwrap_or("later")
        );
    }
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::requests::Failure;

    /// A text holding the words of both kinds may have posted; one known to come before
    /// sending is unsent; GitHub's word to slow down is that.
    #[test]
    fn a_failure_that_may_have_posted_is_never_taken_for_unsent() {
        assert_eq!(
            failure("HTTP 502: Bad Gateway (upstream: connection refused)"),
            Failure::Passing
        );
        assert_eq!(
            failure("dial tcp: connection refused; then timed out"),
            Failure::Passing
        );
        assert_eq!(failure("dial tcp: connection refused"), Failure::Unsent);
        assert_eq!(
            failure("could not resolve host: api.github.com"),
            Failure::Unsent
        );
        assert_eq!(failure("HTTP 429: rate limit"), Failure::SlowDown);
        assert_eq!(failure("HTTP 404: Not Found"), Failure::Lasting);
    }
}
