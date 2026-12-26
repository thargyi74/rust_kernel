// SPDX-License-Identifier: GPL-2.0-only
//! Runs a command (normally QEMU) and types answers into it: each step waits
//! for some output and then sends bytes. Linux counterpart: none (its own
//! tests use `tools/testing/selftests` inside the machine; this is what
//! `expect(1)` does).

use crate::qemu::{Exit, POLL_INTERVAL, RunOutcome, spawn_readers};
use std::io::{self, Write};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// Waits until `wait` appears in the output, after the place where the step
/// before it matched, and then writes `send` to stdin. An empty `wait`
/// matches at once.
#[derive(Debug, Clone, Copy)]
pub struct Step {
    pub wait: &'static str,
    pub send: &'static [u8],
}

/// Runs `cmd` with the steps of a script. One time limit covers the whole
/// run. After the last step stdin stays open, and the run goes on until the
/// command exits. If it ends before all steps are done, `stuck_at` is the
/// index of the step that was next.
pub fn run_script(mut cmd: Command, steps: &[Step], timeout: Duration) -> io::Result<RunOutcome> {
    let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    let mut stdin = child.stdin.take();
    let (output, readers) = spawn_readers(&mut child);

    let deadline = Instant::now() + timeout;
    let mut next = 0;
    // Where the output after the last match starts.
    let mut from = 0;
    let exit = loop {
        while let Some(step) = steps.get(next) {
            {
                let output = output.lock().expect("reader thread panicked");
                let Some(at) = output[from..].find(step.wait) else { break };
                from += at + step.wait.len();
            }
            next += 1;
            // This fails only if the command has gone, which shows below.
            if let Some(stdin) = &mut stdin {
                let _ = stdin.write_all(step.send).and_then(|()| stdin.flush());
            }
        }
        if let Some(status) = child.try_wait()? {
            break Exit::Exited(status.code());
        }
        if Instant::now() >= deadline {
            child.kill()?;
            child.wait()?;
            break Exit::TimedOut;
        }
        thread::sleep(POLL_INTERVAL);
    };

    for reader in readers {
        let _ = reader.join();
    }
    let output = std::mem::take(&mut *output.lock().expect("reader thread panicked"));
    let stuck_at = (next < steps.len()).then_some(next);
    Ok(RunOutcome { output, exit, stuck_at })
}

/// The last `n` lines of `text`.
pub fn last_lines(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMIT: Duration = Duration::from_secs(10);

    fn sh(script: &str) -> Command {
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", script]);
        cmd
    }

    fn step(wait: &'static str, send: &'static [u8]) -> Step {
        Step { wait, send }
    }

    const TWO_QUESTIONS: &str = r#"printf "a> "; read x; echo "got $x"; printf "a> "; read y; echo "got $y""#;

    #[test]
    fn answers_in_order() {
        let steps = [step("a> ", b"one\n"), step("a> ", b"two\n")];
        let out = run_script(sh(TWO_QUESTIONS), &steps, LIMIT).unwrap();
        assert_eq!(out.output, "a> got one\na> got two\n");
        assert_eq!((out.exit, out.stuck_at), (Exit::Exited(Some(0)), None));
    }

    #[test]
    fn a_match_is_used_once() {
        // One prompt and two steps for it: the second one never matches.
        let steps = [step("a> ", b"one\n"), step("a> ", b"two\n")];
        let out = run_script(sh(r#"printf "a> "; read x; echo "got $x""#), &steps, LIMIT).unwrap();
        assert_eq!((out.exit, out.stuck_at), (Exit::Exited(Some(0)), Some(1)));
    }

    #[test]
    fn stuck_step_is_reported() {
        let steps = [step("never", b"x")];
        // exec: `kill` must reach the process that holds the pipes.
        let out = run_script(sh("echo hello; exec sleep 30"), &steps, Duration::from_millis(300)).unwrap();
        assert_eq!((out.exit, out.stuck_at), (Exit::TimedOut, Some(0)));
        assert_eq!(out.output, "hello\n");
    }

    #[test]
    fn output_split_across_reads() {
        let script = r#"printf "pro"; sleep 0.1; printf "mpt"; read x; echo "got $x""#;
        let out = run_script(sh(script), &[step("prompt", b"yes\n")], LIMIT).unwrap();
        assert_eq!((out.output.as_str(), out.stuck_at), ("promptgot yes\n", None));
    }

    #[test]
    fn exit_code_is_kept() {
        // An empty `wait` matches at once.
        let out = run_script(sh("read x; exit $x"), &[step("", b"7\n")], LIMIT).unwrap();
        assert_eq!((out.exit, out.stuck_at), (Exit::Exited(Some(7)), None));
    }

    #[test]
    fn last_lines_are_the_last() {
        assert_eq!(last_lines("a\nb\nc\n", 2), "b\nc");
        assert_eq!(last_lines("a\n", 40), "a");
        assert_eq!(last_lines("", 40), "");
    }
}
