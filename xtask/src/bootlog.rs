// SPDX-License-Identifier: GPL-2.0-only
//! Check a kernel's serial output against what a scenario expects.

/// What a boot log must and must not contain.
#[derive(Debug, Clone, Copy)]
pub struct Expect {
    /// Substrings that must all appear, in this order.
    pub must_contain: &'static [&'static str],
    /// Substrings that must all appear, anywhere: lines whose place among
    /// the others depends on which task the scheduler runs first.
    pub must_contain_anywhere: &'static [&'static str],
    /// Substrings that must each appear exactly once, anywhere. A `\n` at
    /// the start of one means the start of a line.
    pub once: &'static [&'static str],
    /// Substrings that must not appear anywhere.
    pub must_not_contain: &'static [&'static str],
    /// A marker, which must appear, and substrings that must not appear after
    /// it: the self-tests before it cause some faults on purpose.
    pub must_not_contain_after: Option<(&'static str, &'static [&'static str])>,
}

/// Returns `Ok(())` if `log` meets `expect`, otherwise an error naming the
/// first problem followed by the whole log. Serial output uses `\r\n`, so line
/// endings are normalised first.
pub fn check(log: &str, expect: &Expect) -> Result<(), String> {
    let log = log.replace("\r\n", "\n");
    let fail = |problem: String| Err(format!("{problem}\n--- log ---\n{log}"));

    let mut rest = log.as_str();
    for wanted in expect.must_contain {
        match rest.find(wanted) {
            Some(at) => rest = &rest[at + wanted.len()..],
            None => return fail(format!("missing (in order): {wanted:?}")),
        }
    }
    for wanted in expect.must_contain_anywhere {
        if !log.contains(wanted) {
            return fail(format!("missing: {wanted:?}"));
        }
    }
    for wanted in expect.once {
        let times = log.matches(wanted).count();
        if times != 1 {
            return fail(format!("{times} times, not once: {wanted:?}"));
        }
    }
    for forbidden in expect.must_not_contain {
        if log.contains(forbidden) {
            return fail(format!("forbidden: {forbidden:?}"));
        }
    }
    if let Some((marker, texts)) = expect.must_not_contain_after {
        let Some(at) = log.find(marker) else { return fail(format!("missing: {marker:?}")) };
        for forbidden in texts {
            if log[at..].contains(forbidden) {
                return fail(format!("forbidden after {marker:?}: {forbidden:?}"));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const E: Expect = Expect {
        must_contain: &["A", "B"],
        must_contain_anywhere: &[],
        once: &[],
        must_not_contain: &["Kernel panic"],
        must_not_contain_after: None,
    };

    const ANY: Expect = Expect {
        must_contain: &["A", "B"],
        must_contain_anywhere: &["C"],
        once: &[],
        must_not_contain: &[],
        must_not_contain_after: None,
    };

    const AFTER: Expect = Expect {
        must_contain: &[],
        must_contain_anywhere: &[],
        once: &[],
        must_not_contain: &["Kernel panic"],
        must_not_contain_after: Some(("tests OK", &["fault"])),
    };

    #[test]
    fn accepts_log_with_all_lines() {
        assert!(check("x\r\nA\r\nB\r\n", &E).is_ok());
    }

    #[test]
    fn reports_missing_line() {
        assert!(
            check("A\n", &E)
                .unwrap_err()
                .contains("missing (in order): \"B\"")
        );
    }

    #[test]
    fn enforces_order() {
        assert!(
            check("B\nA\n", &E)
                .unwrap_err()
                .contains("missing (in order): \"B\"")
        );
    }

    #[test]
    fn anywhere_lines_may_come_before_after_or_between() {
        assert!(check("C\nA\nB\n", &ANY).is_ok());
        assert!(check("A\nC\nB\n", &ANY).is_ok());
        assert!(check("A\nB\nC\n", &ANY).is_ok());
    }

    #[test]
    fn anywhere_lines_must_appear() {
        assert!(check("A\nB\n", &ANY).unwrap_err().contains("missing: \"C\""));
    }

    #[test]
    fn once_is_exactly_once() {
        let once = Expect { must_contain: &[], once: &["\nKernel panic: x"], must_not_contain: &[], ..E };
        // The last line of a panic repeats the message inside the line.
        assert!(check("boot\r\nKernel panic: x\r\n---[ end Kernel panic: x ]---\r\n", &once).is_ok());
        assert!(check("boot\n", &once).unwrap_err().contains("0 times, not once: "));
        let err = check("boot\nKernel panic: x\nKernel panic: x\n", &once).unwrap_err();
        assert!(err.contains("2 times, not once: "));
    }

    #[test]
    fn rejects_forbidden_text() {
        let err = check("A\nB\nKernel panic - not syncing: x\n", &E).unwrap_err();
        assert!(err.contains("forbidden: \"Kernel panic\""));
    }

    #[test]
    fn rejects_text_after_the_marker_only() {
        assert!(check("fault\ntests OK\nbye\n", &AFTER).is_ok());
        let err = check("fault\ntests OK\nfault\n", &AFTER).unwrap_err();
        assert!(err.contains("forbidden after \"tests OK\": \"fault\""));
        // The other texts are forbidden before the marker too.
        assert!(check("Kernel panic\ntests OK\n", &AFTER).unwrap_err().contains("forbidden: \"Kernel panic\""));
    }

    #[test]
    fn the_marker_must_appear() {
        assert!(check("bye\n", &AFTER).unwrap_err().contains("missing: \"tests OK\""));
    }
}
