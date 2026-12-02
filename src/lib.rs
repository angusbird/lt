// SPDX-License-Identifier: MIT OR Apache-2.0
//! linear-time: time from the clock, estimates from the record, issues from a copy kept current.
//!
//! This library is the `lt` program's own, for its binaries and tests. It is not a stable
//! interface: any release may change it. What a version promises is in `CHANGELOG.md`: the
//! commands, their output meant for scripts, the configuration, the placeholders and the files
//! lt keeps.
//!
//! An agent has a loose hold on linear time: it types a time from memory, quotes a build as
//! ten minutes that takes fifty, and reads an issue that changed an hour ago. The `lt`
//! command takes each of those out of its hands: the clock is read, never typed; an estimate
//! comes from a record of what such runs took; what is read of GitHub is a copy kept current
//! by the same tool that writes.

pub mod error;

/// A variable only the tests set (`LINEAR_TIME_TEST_NOW`, `LINEAR_TIME_FAKE_LOAD`, the
/// traces): read in a debug build, never in a release one, so what a person installs answers
/// to none of them.
pub fn test_var(name: &str) -> Option<std::ffi::OsString> {
    if cfg!(debug_assertions) {
        std::env::var_os(name).filter(|v| !v.is_empty())
    } else {
        None
    }
}

/// lt's own variables as a held run had them (`LINEAR_TIME_CONFIG`, `LINEAR_TIME_GROUP`,
/// `LINEAR_TIME_DEPTH`; None: unset), given once by its starter over the process's: never set
/// in the process's environment, which another thread could read while it changed.
static OWN_VARS: std::sync::OnceLock<Vec<(String, Option<String>)>> = std::sync::OnceLock::new();

/// lt's own variables read as these, from now on, in this process (`lt run --held-run`).
pub fn own_vars_as(vars: Vec<(String, Option<String>)>) {
    let _ = OWN_VARS.set(vars);
}

/// One of lt's own variables as lt reads it, as the system has it: as a held run's starter
/// gave it, else the process's; an empty value is unset. A value that is not UTF-8 text is
/// kept as it is, never taken for unset: what reads a path (`LINEAR_TIME_CONFIG`) reads it so.
pub fn own_var_os(name: &str) -> Option<std::ffi::OsString> {
    if let Some((_, v)) = OWN_VARS
        .get()
        .and_then(|vs| vs.iter().find(|(k, _)| k == name))
    {
        return v
            .clone()
            .filter(|s| !s.is_empty())
            .map(std::ffi::OsString::from);
    }
    std::env::var_os(name).filter(|s| !s.is_empty())
}

/// One of lt's own variables as text (`LINEAR_TIME_GROUP`, `LINEAR_TIME_DEPTH`): as
/// [`own_var_os`], and unset where it is not UTF-8 text, as lt has always read these two.
pub fn own_var(name: &str) -> Option<String> {
    own_var_os(name).and_then(|v| v.into_string().ok())
}

// The clock and the stamps.
pub mod clock;
pub mod stamp;
// The timer and its record, and waiting on a run.
pub mod awaiting;
pub mod timer;
// The queue and the shims.
#[cfg(feature = "held")]
pub mod held;
pub mod queue;
pub mod shims;
// The issues: GitHub's adapter, and the copy over any tracker.
#[cfg(feature = "github")]
pub mod github;
#[cfg(feature = "issues")]
pub mod issues;
// The configuration, its levels and what trust holds back; the requests' rules.
pub mod config;
pub mod levels;
pub mod requests;
// The command line, the doctor, and the plumbing.
pub mod cli;
pub mod doctor;
pub mod fsutil;
pub mod name;
pub mod state;
pub mod term;

/// Property tests' settings: `cases` in `cargo test`, or `PROPTEST_CASES` where set, for a
/// long run. A failure's shrunk case is kept in `proptest-regressions/`, which is committed.
#[cfg(test)]
pub(crate) fn prop_config(cases: u32) -> proptest::test_runner::Config {
    let cases = std::env::var("PROPTEST_CASES")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(cases);
    proptest::test_runner::Config::with_cases(cases)
}

#[cfg(test)]
mod tests {
    /// The tests' variables are read by a debug build, and by a release build never
    /// (`cargo test --release --lib test_variables` runs this the other way).
    #[test]
    fn test_variables_are_read_only_in_a_debug_build() {
        // SAFETY: this test alone sets the variable, and reads it back in this thread.
        unsafe { std::env::set_var("LINEAR_TIME_C27_PROBE", "1") };
        let read = super::test_var("LINEAR_TIME_C27_PROBE").is_some();
        assert_eq!(read, cfg!(debug_assertions));
    }
}
