// SPDX-License-Identifier: MIT OR Apache-2.0
//! `lt await`'s own: what is not reached from outside it.

use serde_json::json;

use super::read::{Kept, Now};
use super::states;

/// A run found lost is read again before it is believed: an end kept between the reading
/// and the look at its lt (its lt wrote it and exited) makes it ended, not lost.
#[test]
fn a_run_is_read_again_before_it_is_believed_lost() {
    // Its lt: this process's pid with a start that is not its own, so no process of it lives.
    let start = json!({"event": "start", "id": "r1", "kind": "k", "pid": std::process::id(),
        "pid_start": 1, "host": crate::fsutil::hostname(), "t0": 1.0});
    let end = json!({"event": "end", "id": "r1", "exit": 0, "t1": 2.0});
    let mut kept = Kept::of_lines(std::slice::from_ref(&start));
    let now = states(&mut kept, &["r1".to_string()], || {
        Kept::of_lines(&[start.clone(), end.clone()])
    });
    assert!(
        matches!(now[0].1, Now::Ended { exit: Some(0), .. }),
        "{:?}",
        now[0].1
    );
}
