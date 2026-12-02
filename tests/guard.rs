// SPDX-License-Identifier: MIT OR Apache-2.0
//! Every write goes through `fsutil`, where the one rule of where lt writes is kept (its module
//! doc). This test reads the source: a call that makes, opens for writing, truncates, renames
//! or removes a file or a directory anywhere else fails it, unless the line above says why
//! (`// write: ...`). Test modules are passed over. Beside it, the other rules read from the
//! text: a path made from a name only through its type, a test's program started only through
//! the sandbox, and no file naming a review's private code in place of a reason.

use std::path::Path;

const WRITES: &[&str] = &[
    "OpenOptions",
    "File::create",
    "fs::write",
    "fs::create_dir",
    "fs::rename",
    "set_len",
    "fs::remove_file",
    "fs::remove_dir",
    ".persist(",
    "fs::symlink(",
    "fs::symlink;",
    "fs::symlink as",
    "fs::symlink,",
    "tempfile::",
    "fs::copy",
    "fs::hard_link",
    "DirBuilder",
    "File::options",
    // A permission set in full, and the C library's own calls that write.
    "fs::set_permissions",
    "libc::open",
    "libc::creat",
    "libc::write",
    "libc::pwrite",
    "libc::rename",
    "libc::unlink",
    "libc::rmdir",
    "libc::mkdir",
    "libc::mkfifo",
    "libc::mknod",
    "libc::symlink",
    "libc::link",
    "libc::truncate",
    "libc::ftruncate",
    "libc::chmod",
    "libc::fchmod",
    "libc::chown",
    "libc::fchown",
];

/// The functions of `std::fs` (and `std::os::unix::fs`) that write, found where a `use` names
/// them, so a bare `write(…)` after `use std::fs::{read, write}` is found too.
const WRITING_FNS: &[&str] = &[
    "write",
    "create_dir",
    "create_dir_all",
    "rename",
    "remove_file",
    "remove_dir",
    "remove_dir_all",
    "copy",
    "hard_link",
    "symlink",
    "set_permissions",
];

/// The lines of a `use` statement (given with the number of its first line) on which a writing
/// function of a `fs` module is imported: its paths walked through their braces.
fn writing_imports(stmt: &str, first: usize) -> Vec<usize> {
    let mut out = vec![];
    let mut path: Vec<&str> = vec![];
    let mut bases: Vec<usize> = vec![];
    let mut at = first;
    let mut alias = false;
    let end_item = |path: &mut Vec<&str>, bases: &[usize], out: &mut Vec<usize>, at: usize| {
        let base = bases.last().copied().unwrap_or(0);
        if path.len() > base
            && path.len() >= 2
            && path[path.len() - 2] == "fs"
            && WRITING_FNS.contains(&path[path.len() - 1])
        {
            out.push(at);
        }
        path.truncate(base);
    };
    let mut rest = stmt
        .trim_start()
        .strip_prefix("pub ")
        .unwrap_or(stmt.trim_start());
    rest = rest.strip_prefix("use ").unwrap_or(rest);
    let mut line_of_last = at;
    let mut chars = rest.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match c {
            '\n' => at += 1,
            '{' => bases.push(path.len()),
            ',' | ';' => end_item(&mut path, &bases, &mut out, line_of_last),
            '}' => {
                end_item(&mut path, &bases, &mut out, line_of_last);
                bases.pop();
                path.truncate(bases.last().copied().unwrap_or(0));
            }
            c if c.is_alphanumeric() || c == '_' => {
                let mut j = i + c.len_utf8();
                while let Some(&(k, d)) = chars.peek() {
                    if d.is_alphanumeric() || d == '_' {
                        chars.next();
                        j = k + d.len_utf8();
                    } else {
                        break;
                    }
                }
                let word = &rest[i..j];
                if word == "as" {
                    // A `fs` module under another name: its writing calls would read
                    // as that name's, so the import itself is found.
                    if path.last() == Some(&"fs") && !out.contains(&line_of_last) {
                        out.push(line_of_last);
                    }
                    alias = true;
                } else if alias {
                    alias = false;
                } else {
                    path.push(word);
                    line_of_last = at;
                }
            }
            _ => {}
        }
    }
    out
}

/// The lines of a source file that are not in a `#[cfg(test)]` item, with their numbers.
fn outside_tests(text: &str) -> Vec<(usize, &str)> {
    let mut out = vec![];
    let mut skipping = false;
    let mut depth: i64 = 0;
    let mut opened = false;
    for (i, line) in text.lines().enumerate() {
        let t = line.trim();
        if !skipping && t.starts_with("#[cfg(test)]") {
            skipping = true;
            depth = 0;
            opened = false;
            continue;
        }
        if skipping {
            for c in t.chars() {
                match c {
                    '{' => {
                        depth += 1;
                        opened = true;
                    }
                    '}' => depth -= 1,
                    _ => {}
                }
            }
            // The item ends where its braces close, or at a `;` with none open.
            if (opened && depth <= 0) || (!opened && t.ends_with(';')) {
                skipping = false;
            }
            continue;
        }
        out.push((i + 1, line));
    }
    out
}

fn sources(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            sources(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") && !is_test_module(&p) {
            out.push(p);
        }
    }
}

/// Whether `file` is a module its parent directory's module declares under `#[cfg(test)]`: a
/// file of tests, passed over as a test module in its parent's own file is.
fn is_test_module(file: &Path) -> bool {
    let (Some(dir), Some(stem)) = (file.parent(), file.file_stem().and_then(|s| s.to_str())) else {
        return false;
    };
    std::fs::read_to_string(dir.join("mod.rs"))
        .is_ok_and(|parent| parent.contains(&format!("#[cfg(test)]\nmod {stem};")))
}

/// The numbers of the lines of a source file, outside its tests, that write and do not say
/// why on the line above.
fn found_in(text: &str) -> Vec<usize> {
    let lines: Vec<&str> = text.lines().collect();
    let mut found = vec![];
    let mut stmt: Option<(usize, String)> = None;
    for (n, line) in outside_tests(text) {
        let code = line.split("//").next().unwrap_or("");
        let t = code.trim_start();
        if stmt.is_none() && (t.starts_with("use ") || t.starts_with("pub use ")) {
            stmt = Some((n, String::new()));
        }
        if let Some((first, s)) = stmt.as_mut() {
            s.push_str(code);
            s.push('\n');
            if code.contains(';') {
                for m in writing_imports(s, *first) {
                    let above = if m >= 2 { lines[m - 2] } else { "" };
                    if !above.trim_start().starts_with("// write:") && !found.contains(&m) {
                        found.push(m);
                    }
                }
                stmt = None;
            }
        }
        if WRITES.iter().any(|w| code.contains(w)) && !found.contains(&n) {
            let above = if n >= 2 { lines[n - 2] } else { "" };
            if !above.trim_start().starts_with("// write:") {
                found.push(n);
            }
        }
    }
    found
}

#[test]
fn writes_go_through_fsutil() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = vec![];
    sources(&src, &mut files);
    assert!(files.len() > 10, "the source is found");
    let mut found = vec![];
    for f in files {
        if f.starts_with(src.join("fsutil")) {
            continue;
        }
        let text = std::fs::read_to_string(&f).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        for n in found_in(&text) {
            found.push(format!("{}:{n}: {}", f.display(), lines[n - 1].trim()));
        }
    }
    assert!(
        found.is_empty(),
        "writes outside fsutil (go through it, or say why on the line above with `// write:`):\n{}",
        found.join("\n")
    );
}

/// lt's own variables that a held run's starter gives over the process's
/// (`LINEAR_TIME_CONFIG`, `LINEAR_TIME_GROUP`, `LINEAR_TIME_DEPTH`) are read through
/// `crate::own_var` alone, which `src/lib.rs` keeps: a read past it would see the starter's
/// value, not the run's, and decide by it (which configuration is named, and so trusted).
#[test]
fn lts_own_variables_are_read_through_own_var_alone() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = vec![];
    sources(&src, &mut files);
    assert!(files.len() > 10, "the source is found");
    let own = [
        "ENV_CONFIG",
        "LINEAR_TIME_CONFIG",
        "LINEAR_TIME_GROUP",
        "LINEAR_TIME_DEPTH",
    ];
    let mut found = vec![];
    for f in files {
        if f == src.join("lib.rs") {
            continue;
        }
        let text = std::fs::read_to_string(&f).unwrap();
        for (n, line) in outside_tests(&text) {
            if (line.contains("env::var(") || line.contains("env::var_os("))
                && own.iter().any(|v| line.contains(v))
            {
                found.push(format!("{}:{n}: {}", f.display(), line.trim()));
            }
        }
    }
    assert!(
        found.is_empty(),
        "lt's own variables read past `crate::own_var`:\n{}",
        found.join("\n")
    );
}

/// A writing function imported by name (in braces or alone, over several lines) or a file
/// opened by `File::options` is found as `fs::write` is.
#[test]
fn imports_of_a_writing_function_and_file_options_are_found() {
    let text = "use std::fs::{read, write};\nfn a() { write(p, b); }\nuse std::fs::rename as mv;\nuse std::{\n    fs::{\n        File,\n        create_dir_all,\n    },\n    io,\n};\nfn b() { File::options().append(true).open(p); }\nuse std::fs::{self, File};\nuse std::fs::read_to_string;\n";
    assert_eq!(found_in(text), vec![1, 3, 7, 11]);
}

#[test]
fn the_reader_passes_over_test_modules_only() {
    let text = "fn a() { std::fs::remove_file(x); }\n#[cfg(test)]\nmod tests {\n    fn b() { std::fs::write(y); }\n}\nfn c() {}\n#[cfg(test)]\nuse std::fs::OpenOptions;\nfn d() { OpenOptions::new(); }\n";
    let kept: Vec<usize> = outside_tests(text).iter().map(|(n, _)| *n).collect();
    assert_eq!(kept, vec![1, 6, 9]);
}

/// `set_permissions` called in full, a `libc` call that writes, and a `fs` module taken
/// under another name are found; a `libc` call that only reads is not.
#[test]
fn set_permissions_libc_writes_and_an_aliased_fs_are_found() {
    let text = "fn a() { std::fs::set_permissions(p, m); }\nuse std::fs as f;\nfn b() { unsafe { libc::unlink(p) }; }\nfn c() { unsafe { libc::getuid() }; }\nuse std::os::unix::fs as ufs;\nfn d() { unsafe { libc::ftruncate(fd, 0) }; }\nuse std::fs::File as F;\n";
    assert_eq!(found_in(text), vec![1, 2, 3, 5, 6]);
}

/// The calls that make a path from what they are given. `PathBuf::push` is held by clippy
/// (`clippy.toml`'s `disallowed-methods`, by type), as a `.push(` reads alike on a `Vec`.
const PATH_CALLS: &[&str] = &[
    ".join(",
    "Path::new(",
    "PathBuf::from(",
    ".with_file_name(",
    ".set_file_name(",
    // `join` written as a function.
    "Path::join(",
    "PathBuf::join(",
];

/// The file system's functions that take a path (`std::fs`'s and `fsutil`'s, called by their
/// module or by name): given a `String` made there (`format!`, `String::from`, `.to_string()`,
/// `.to_owned()`), a path is made from what is no `Name`.
const FS_CALLS: &[&str] = &[
    "read_to_string(",
    "read(",
    "write(",
    "read_dir(",
    "metadata(",
    "symlink_metadata(",
    "canonicalize(",
    "remove_file(",
    "create_dir_all(",
    "File::open(",
    "File::create(",
    "make_dir(",
    "remove(",
    "remove_dir(",
    "remove_dir_all(",
    "rename_dir(",
    "write_by_rename(",
    "write_by_rename_mode(",
    "write_by_rename_with(",
    "link_by_rename(",
    "append_line(",
];

/// What the source test lets by: the file, a part of the call as it reads (its spaces made one),
/// and why it is no name read back and joined. Each must still be found, or the test fails (a
/// line gone is taken off).
const LET_BY: &[(&str, &str, usize, &str)] = &[
    // `name.rs`'s own short list: where a checked name becomes a path, and nowhere else.
    (
        "name.rs",
        "PathBuf::from(text)",
        1,
        "an `InsideDir` being checked: its parts are read before it is kept, and refused unless each is plain",
    ),
    (
        "name.rs",
        "dir.join(&self.0)",
        3,
        "a `Name`'s text (one file's name, by its rule), a `CopyFile`'s (made from constants and checked keys), or an `InsideDir`'s (plain parts alone, checked) in the directory given",
    ),
    (
        "name.rs",
        "dir.join(format!(\"{}{ext}\", self.0))",
        1,
        "a `Name` and a literal extension holding no separator",
    ),
    (
        "name.rs",
        "Path::new(&self.0)",
        1,
        "a `CopyFile`'s extension read, nothing joined",
    ),
    (
        "fsutil/process.rs",
        "format!(\"/proc/{pid}/stat\")",
        1,
        "a process's own file in /proc, from its number: read, never written",
    ),
    // A configuration's paths: paths by design, resolved against their
    // file's directory, held back by trust where they lead out, guarded as places.
    (
        "config/issues.rs",
        "root.join(p)",
        2,
        "a configured path, resolved against the file's directory",
    ),
    (
        "held/wait.rs",
        "PathBuf::from(&st.record.root)",
        1,
        "a checkout's root as its record in the user's state keeps it (the real path lt wrote there), a directory a child is started in, never written under",
    ),
    (
        "held/wait.rs",
        "format!(\"{}.looks\", f.display())",
        1,
        "a test's count of the waiter's looks beside the file the test named, in a debug build alone",
    ),
    (
        "held/wait.rs",
        "format!(\"{}.hung\", c.root.display())",
        1,
        "a test's hung reader says so beside the checkout the test named, in a debug build alone",
    ),
    (
        "held/wait.rs",
        "format!(\"{}.release\", c.root.display())",
        1,
        "the file a test makes to let its hung reader go, beside the checkout it named, in a debug build alone",
    ),
    (
        "held/drain.rs",
        "format!(\"{file}.ready\")",
        1,
        "a test's pause point says it is there beside the file the test named, in a debug build alone",
    ),
    (
        "config/queue.rs",
        "root.join(p)",
        2,
        "a configured path, resolved against the file's directory",
    ),
    (
        "config/timer.rs",
        "root.join(p)",
        1,
        "a configured path, resolved against the file's directory",
    ),
    (
        "config/mod.rs",
        "root.join(dir)",
        2,
        "the data directory's, a files tracker's: configured",
    ),
    (
        "config/mod.rs",
        "c.root.join(DataT::default().dir)",
        1,
        "the default data directory: a constant",
    ),
    (
        "config/mod.rs",
        "home.join(rest)",
        1,
        "`~/` of a configured path, in the home",
    ),
    (
        "config/mod.rs",
        "PathBuf::from(s)",
        1,
        "a configured path as written",
    ),
    (
        "config/mod.rs",
        "c.root.join(g.trim())",
        1,
        "a `.git` file's `gitdir`: a place lt never writes",
    ),
    (
        "levels/mod.rs",
        "file.parent()?.join(p)",
        1,
        "a level's configured path, against its file",
    ),
    (
        "levels/mod.rs",
        "home.join(rest)",
        1,
        "`~/` of a level's path, in the home",
    ),
    (
        "levels/mod.rs",
        "PathBuf::from(s)",
        1,
        "a level's path as written",
    ),
    (
        "levels/mod.rs",
        "base.join(p)",
        3,
        "a configured path weighed by trust (read only)",
    ),
    (
        "levels/trust.rs",
        "Path::new(d)",
        1,
        "a configured path weighed by trust (`Outside`; read only)",
    ),
    (
        "shims/mod.rs",
        "Path::new(&self.real)",
        1,
        "a shim's configured real program, held absolute",
    ),
    (
        "shims/exec.rs",
        "PathBuf::from(&shim.real)",
        1,
        "a shim's configured real program, run",
    ),
    (
        "shims/commands.rs",
        "Path::new(&d.real)",
        1,
        "a shim's configured real program, compared",
    ),
    (
        "shims/doctor.rs",
        "Path::new(r)",
        1,
        "a shim's configured real program, compared",
    ),
    // The environment's and the command line's whole paths: the person's, as given.
    (
        "fsutil/places.rs",
        "PathBuf::from(d)",
        2,
        "`XDG_*`, `GIT_DIR`: the environment's directories",
    ),
    (
        "fsutil/places.rs",
        "h.join(under)",
        1,
        "the home and an XDG default (a constant at each call)",
    ),
    (
        "timer/call.rs",
        "PathBuf::from(std::env::var_os(\"PWD\")?)",
        1,
        "the shell's working directory",
    ),
    (
        "levels/doctor.rs",
        "PathBuf::from(&v)",
        1,
        "`LINEAR_TIME_CONFIG`: a file the person names",
    ),
    (
        "cli/mod.rs",
        "Path::new(&here)",
        2,
        "the shims directory the shim's own script passes",
    ),
    (
        "cli/mod.rs",
        "Path::new(c)",
        1,
        "a command's first word, its file name read",
    ),
    (
        "config/resolve.rs",
        "Path::new(program)",
        1,
        "a command's first word, its file name read",
    ),
    (
        "config/resolve.rs",
        "PathBuf::from(program)",
        1,
        "a command's program given with a `/`, looked at",
    ),
    (
        "shims/exec.rs",
        "PathBuf::from(program)",
        1,
        "a shim's `runs` program given with a `/`, run",
    ),
    (
        "shims/exec.rs",
        "Path::new(&a)",
        1,
        "the program's own path (`argv[0]`), its directory",
    ),
    (
        "shims/exec.rs",
        "Path::new(&arg0)",
        1,
        "the program's own path (`argv[0]`), its file name",
    ),
    (
        "fsutil/process.rs",
        "PathBuf::from(name)",
        1,
        "lt's own call of a program by name (`git`, `gh`)",
    ),
    (
        "stamp.rs",
        "Path::new(f)",
        4,
        "the file `lt stamp` is given",
    ),
    (
        "issues/writes.rs",
        "PathBuf::from(from)",
        1,
        "the body file a command is given",
    ),
    (
        "issues/commands.rs",
        "PathBuf::from(&f)",
        1,
        "the body file a command is given",
    ),
    // The test variables' files (debug builds alone).
    (
        "fsutil/write.rs",
        "Path::new(&t)",
        2,
        "`LINEAR_TIME_TRACE_SYNC`'s file (debug builds alone)",
    ),
    (
        "requests.rs",
        "Path::new(&p)",
        2,
        "`LINEAR_TIME_TRACE_CALLS`'s file (debug builds alone)",
    ),
    (
        "issues/cache.rs",
        "Path::new(&p)",
        2,
        "`LINEAR_TIME_TRACE_TRACKER`'s file (debug builds alone)",
    ),
    (
        "cli/mod.rs",
        "Path::new(&t)",
        2,
        "`LINEAR_TIME_TRACE_PLACES`'s file (debug builds alone)",
    ),
    // Read back and never written through.
    (
        "stamp.rs",
        "base.join(&p)",
        1,
        "a `{{file PATH}}` of the text, from the outbox's `base`: a file's time read",
    ),
    (
        "state.rs",
        "Path::new(&r.root)",
        1,
        "a state record's `root`: looked at, never written through",
    ),
    (
        "state.rs",
        "Path::new(&o.record.root)",
        1,
        "a state record's `root`: its name compared",
    ),
    (
        "state.rs",
        "Path::new(&old.root)",
        1,
        "a state record's `root`: whether it is there",
    ),
    (
        "timer/doctor.rs",
        "Path::new(&o.record.root)",
        1,
        "a state record's `root`: its name compared",
    ),
    (
        "shims/doctor.rs",
        "PathBuf::from(s.replace(",
        1,
        "the lt the shims' script names: compared with this one",
    ),
    // Names the file system gave, joined back to where they were listed (the list, 11).
    (
        "timer/log.rs",
        "dir.join(ARCHIVE).join(format!(\"{name}.gz\"))",
        1,
        "a month's file listed from the record, to its archive beside it",
    ),
    (
        "state.rs",
        "dir.with_file_name(format!(",
        2,
        "a state directory's own name, set aside beside it",
    ),
    (
        "state.rs",
        "cache.with_file_name(from_key)",
        1,
        "a state directory's own name, its cache beside it",
    ),
    (
        "state.rs",
        "caches.join(key)",
        1,
        "a state directory's own name, its cache",
    ),
    (
        "issues/files.rs",
        ".join(name)",
        1,
        "a files tracker's directory's own name, under its real parent",
    ),
    (
        "issues/pages.rs",
        "Path::new(&name)",
        2,
        "a listed page's extension read",
    ),
    (
        "fsutil/places.rs",
        "real.join(n)",
        1,
        "a file's own name, beside itself, to compare with `.git`'s",
    ),
    // Names lt makes (the list, 12): constants, numbers and hashes.
    (
        "fsutil/places.rs",
        "real.join(c)",
        1,
        "`config`, `config.worktree`: constants",
    ),
    (
        "state.rs",
        ".join(key(&real_root(root)))",
        3,
        "a checkout's state's key: a hash lt makes",
    ),
    (
        "state.rs",
        "data_dir.join(d)",
        1,
        "`issues`, `shims`: constants",
    ),
    (
        "timer/scope.rs",
        "format!(\"neighbours-{slug}-{hash}.bin\")",
        1,
        "a model's file: a slug and hash lt makes",
    ),
    (
        "requests.rs",
        "format!(\".slot-{i}.lock\")",
        1,
        "a slot's lock: a number",
    ),
    (
        "issues/copy.rs",
        "dir.join(n)",
        1,
        "the copy's own names: constants",
    ),
    (
        "issues/copy.rs",
        "dir.join(sub)",
        2,
        "`raw/`, `items/`: constants (`&'static str`)",
    ),
];

/// The fields of what lt reads back (`Deserialize`) that are whole paths, and why each is only
/// read, never written through.
const PATH_FIELDS: &[(&str, &str, &str)] = &[(
    "issues/outbox.rs",
    "base",
    "the directory a queued write's `{{file PATH}}` is read from: a file's time, never written",
)];

/// The argument of a call whose `(` is at `open` in `text`, to its matching `)`, with string
/// literals passed over whole.
fn argument(text: &str, open: usize) -> &str {
    let b = text.as_bytes();
    let mut depth = 0usize;
    let mut i = open;
    let mut in_str = false;
    while i < b.len() {
        let c = b[i];
        if in_str {
            if c == b'\\' {
                i += 1;
            } else if c == b'"' {
                in_str = false;
            }
        } else {
            match c {
                b'"' => in_str = true,
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        return &text[open + 1..i];
                    }
                }
                _ => {}
            }
        }
        i += 1;
    }
    &text[open + 1..]
}

/// Whether an argument is a string literal or a constant (`NAME`, `crate::m::NAME`), with a
/// leading `&` or none.
fn literal_or_constant(arg: &str) -> bool {
    let a = arg.trim().trim_start_matches('&').trim();
    if a.is_empty() {
        return true;
    }
    if a.len() >= 2 && a.starts_with('"') && a.ends_with('"') && !a[1..a.len() - 1].contains('"') {
        return true;
    }
    let last = a.rsplit("::").next().unwrap_or(a);
    a.split("::")
        .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        && last.starts_with(|c: char| c.is_ascii_uppercase())
        && last
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

/// A source's code outside its tests, its comments taken out, as one text with each line's
/// number at the offset it starts.
fn code_of(text: &str) -> (String, Vec<(usize, usize)>) {
    let mut code = String::new();
    let mut starts = vec![];
    // Comments made spaces by a reader that knows strings: a `//` inside one
    // ("https://...", "\"//") is no comment.
    let uncommented = String::from_utf8_lossy(&blank(text, false)).into_owned();
    for (n, line) in outside_tests(&uncommented) {
        starts.push((code.len(), n));
        code.push_str(line.trim_end());
        code.push('\n');
    }
    (code, starts)
}

fn one_space(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The calls of a source that make a path from what is not a literal, a constant or a name
/// (`name.rs` alone makes them): each as (its line, the call as it reads from its line's start).
fn paths_made(text: &str) -> Vec<(usize, String)> {
    let (code, starts) = code_of(text);
    let mut out = vec![];
    for call in PATH_CALLS {
        let mut from = 0;
        while let Some(i) = code[from..].find(call) {
            let at = from + i;
            let open = at + call.len() - 1;
            let arg = argument(&code, open);
            from = open + 1;
            if literal_or_constant(arg) {
                continue;
            }
            let k = starts.partition_point(|(s, _)| *s <= at) - 1;
            let (line_start, n) = starts[k];
            let end = open + 1 + arg.len() + 1;
            out.push((n, one_space(&code[line_start..end.min(code.len())])));
        }
    }
    // A path-taking function of the file system given a string made there.
    let b = code.as_bytes();
    for call in FS_CALLS {
        let mut from = 0;
        while let Some(i) = code[from..].find(call) {
            let at = from + i;
            let open = at + call.len() - 1;
            from = open + 1;
            let before = at.checked_sub(1).map(|k| b[k]);
            if before.is_some_and(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'.') {
                continue;
            }
            let arg = argument(&code, open);
            // The path is the first argument; a write's bytes after it are no path.
            let path = first_argument(arg);
            if ["format!(", "String::from(", ".to_string()", ".to_owned()"]
                .iter()
                .any(|m| path.contains(m))
            {
                out.push(line_of(&code, &starts, at, open + 1 + arg.len() + 1));
            }
        }
    }
    // A `PathBuf` built by `collect`, `into` or `extend`.
    let typed =
        regex::Regex::new(r"collect::<PathBuf>|:\s*PathBuf\s*=[^;]*\.(collect|into)\(").unwrap();
    for m in typed.find_iter(&code) {
        out.push(line_of(&code, &starts, m.start(), m.end()));
    }
    let bound = regex::Regex::new(
        r"let\s+mut\s+([a-z_][a-z0-9_]*)\s*(?::\s*PathBuf\s*=|=\s*PathBuf::|=[^;]*\.to_path_buf\(\))",
    )
    .unwrap();
    for c in bound.captures_iter(&code) {
        let grown = format!("{}.extend(", &c[1]);
        for (i, _) in code.match_indices(&grown) {
            out.push(line_of(&code, &starts, i, i + grown.len()));
        }
    }
    out.sort();
    out
}

/// An argument list's first argument: to its first comma outside brackets and strings.
fn first_argument(args: &str) -> &str {
    let b = args.as_bytes();
    let (mut depth, mut in_str, mut i) = (0i32, false, 0);
    while i < b.len() {
        match b[i] {
            b'\\' if in_str => i += 1,
            b'"' => in_str = !in_str,
            b'(' | b'[' | b'{' if !in_str => depth += 1,
            b')' | b']' | b'}' if !in_str => depth -= 1,
            b',' if !in_str && depth == 0 => return &args[..i],
            _ => {}
        }
        i += 1;
    }
    args
}

/// The line (its number) and the text from its start to `end`, one-spaced, of what is at `at`.
fn line_of(code: &str, starts: &[(usize, usize)], at: usize, end: usize) -> (usize, String) {
    let k = starts.partition_point(|(s, _)| *s <= at) - 1;
    let (line_start, n) = starts[k];
    (n, one_space(&code[line_start..end.min(code.len())]))
}

/// The fields of a `Deserialize` struct of a source whose type is a path (`PathBuf`, in an
/// `Option` or a `Vec` or not): as (its line, the field's name).
fn path_fields(text: &str) -> Vec<(usize, String)> {
    let mut out = vec![];
    let mut derived = false;
    let mut inside = false;
    for (n, line) in outside_tests(text) {
        let t = line.trim();
        if t.starts_with("#[derive(") {
            derived = t.contains("Deserialize");
        } else if t.starts_with("pub struct") || t.starts_with("struct") || t.contains(" struct ") {
            inside = derived && t.ends_with('{');
            derived = false;
        } else if inside && t.starts_with('}') {
            inside = false;
        } else if !inside && !t.starts_with("#[") && !t.starts_with("///") {
            derived = false;
        } else if inside && t.contains("PathBuf") && t.contains(':') {
            let field = t
                .trim_start_matches("pub ")
                .split(':')
                .next()
                .unwrap_or("")
                .trim();
            out.push((n, field.to_string()));
        }
    }
    out
}

/// A name read back from one of lt's files, the environment or a
/// configuration becomes a path's part only through `name::Name` (`path_in`, `file_in`). Outside
/// `name.rs`, no path is made (`join`, `Path::new`, `PathBuf::from`, `with_file_name`,
/// `set_file_name`, a `format!` inside any of them) from anything but a literal or a constant,
/// but for `LET_BY`, each line with its reason; no struct lt reads back holds a path but
/// `PATH_FIELDS`'s; and clippy refuses `PathBuf::push` by type. Also `Path::join`
/// as a function, a `PathBuf` built by `collect`, `into` or `extend`, a file system function
/// given a string made there, and `name.rs` itself (its own short list). A net for the shapes
/// found so far, read from the text: not a proof that no other shape makes a path.
#[test]
fn no_path_is_made_from_a_name_but_through_its_type() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = vec![];
    sources(&src, &mut files);
    assert!(files.len() > 10, "the source is found");
    let mut found = vec![];
    let mut used = vec![0usize; LET_BY.len()];
    let mut used_fields = vec![false; PATH_FIELDS.len()];
    for f in &files {
        let rel = f
            .strip_prefix(&src)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let text = std::fs::read_to_string(f).unwrap();
        for (n, call) in paths_made(&text) {
            match LET_BY
                .iter()
                .position(|(file, part, _, _)| *file == rel && call.contains(part))
            {
                Some(i) => used[i] += 1,
                None => found.push(format!("src/{rel}:{n}: {call}")),
            }
        }
        for (n, field) in path_fields(&text) {
            match PATH_FIELDS
                .iter()
                .position(|(file, name, _)| *file == rel && *name == field)
            {
                Some(i) => used_fields[i] = true,
                None => found.push(format!("src/{rel}:{n}: a path read back: {field}")),
            }
        }
    }
    // Each entry as many times as it says, so a second call that reads like a let-by one
    // is found, not let by with the first.
    for (i, (file, part, times, _)) in LET_BY.iter().enumerate() {
        match used[i] {
            0 => found.push(format!(
                "LET_BY's src/{file} {part:?} is found nowhere: take it off"
            )),
            n if n != *times => found.push(format!(
                "LET_BY's src/{file} {part:?} is found {n} times, and lets {times} by"
            )),
            _ => {}
        }
    }
    for (i, (file, name, _)) in PATH_FIELDS.iter().enumerate() {
        if !used_fields[i] {
            found.push(format!(
                "PATH_FIELDS's src/{file} {name:?} is found nowhere: take it off"
            ));
        }
    }
    let clippy =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("clippy.toml")).unwrap();
    if !clippy.contains("\"std::path::PathBuf::push\"") {
        found.push("clippy.toml no longer refuses std::path::PathBuf::push".into());
    }
    assert!(
        found.is_empty(),
        "a path made from what is not a literal, a constant or a Name (make the name a `name::Name` and join it by `path_in` or `file_in`, or put the line on LET_BY with its reason):\n{}",
        found.join("\n")
    );
}

/// The reader finds a call over several lines, a `format!` inside a join, `Path::new` and
/// `with_file_name` of what is not a literal, and lets a literal and a constant by.
#[test]
fn the_reader_finds_every_path_made_from_a_variable() {
    let text = "fn a() {\n    d.join(\"x\");\n    d.join(STATE).join(crate::m::FILE);\n    d.join(\n        format!(\"{k}.json\"),\n    );\n    let p = Path::new(&t.root);\n    q.with_file_name(n); // q.join(n) in a comment\n    let s = \"https://x\"; d.join(&name)\n}\n";
    let got: Vec<usize> = paths_made(text).iter().map(|(n, _)| *n).collect();
    assert_eq!(got, vec![4, 7, 8, 9]);
    // `join` as a function, a file system function given a made string, a `PathBuf` by
    // `collect`, `into` or `extend`; and a `//` inside a string is no comment.
    let more = "fn b() {\n    Path::join(d, n);\n    std::fs::read_to_string(format!(\"{k}.json\"));\n    fsutil::remove(&name.to_string());\n    let p: PathBuf = parts.iter().collect();\n    let q = x.collect::<PathBuf>();\n    let r: PathBuf = s.into();\n    let mut t = PathBuf::new();\n    t.extend(parts);\n    let s = \"\\\"//\"; d.join(n);\n    file.read(&mut buf); std::fs::read(STATE);\n}\n";
    let got: Vec<usize> = paths_made(more).iter().map(|(n, _)| *n).collect();
    assert_eq!(got, vec![2, 3, 4, 5, 6, 7, 9, 10]);
    let fields = "#[derive(Deserialize)]\npub struct E {\n    pub base: Option<PathBuf>,\n    pub n: u32,\n}\n#[derive(Deserialize)]\nenum G { A }\n#[derive(Clone)]\nstruct F {\n    p: PathBuf,\n}\n";
    assert_eq!(path_fields(fields), vec![(3, "base".to_string())]);
}

/// What a test in `tests/` may start without `common::sandboxed`: each a file (from
/// `tests/`), the argument of its `Command::new` as it reads, how many times it may be found
/// there, and why it starts neither `lt` nor a shim nor anything that could start either.
const STARTED_BARE: &[(&str, &str, usize, &str)] = &[
    ("common/mod.rs", "program", 1, "`sandboxed` itself"),
    (
        "common/mod.rs",
        "\"git\"",
        1,
        "`common::git` itself: every `GIT_*` taken away, no global or system configuration, its own home",
    ),
    // What each below reads of the person's environment, and why it may.
    (
        "common/suite.rs",
        "std::env::current_exe().unwrap()",
        1,
        "the test binary itself, holding a lock on the path it is given (`HOLD`): it starts no lt and no git, and reads nothing else of the environment",
    ),
    (
        "gh_live.rs",
        "\"gh\"",
        1,
        "`gh auth token` and the live test's setup: the person's own gh by design (its sign-in, `GH_TOKEN`, `GH_HOST`, `GH_CONFIG_DIR`), run only by hand against a repository they name; it starts no lt",
    ),
    (
        "timer.rs",
        "\"sh\"",
        1,
        "`command -v git`: reads `PATH` alone (a non-interactive sh reads no startup file), writes nothing",
    ),
    (
        "timer.rs",
        "\"pgrep\"",
        1,
        "looking for a process left behind: reads the process table, writes nothing",
    ),
    (
        "await.rs",
        "\"kill\"",
        1,
        "ends a run's command's group outright: reads nothing",
    ),
    (
        "await.rs",
        "\"sleep\"",
        3,
        "a process to stand for a run: reads nothing",
    ),
    (
        "queue.rs",
        "\"sleep\"",
        1,
        "a process to stand for a run: reads nothing",
    ),
];

/// A source with its comments and the insides of its string and character literals made
/// spaces, byte for byte, so an offset in it is the same offset in the source.
fn blanked(text: &str) -> Vec<u8> {
    blank(text, true)
}

/// A source with its comments made spaces, byte for byte, and the insides of its string and
/// character literals too where `strings`.
fn blank(text: &str, strings: bool) -> Vec<u8> {
    let b = text.as_bytes();
    let mut out = b.to_vec();
    let mut i = 0;
    while i < b.len() {
        let rest = &b[i..];
        if rest.starts_with(b"//") {
            while i < b.len() && b[i] != b'\n' {
                out[i] = b' ';
                i += 1;
            }
        } else if (rest.starts_with(b"r#") || rest.starts_with(b"r\""))
            && (i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_'))
        {
            let hashes = rest[1..].iter().take_while(|&&c| c == b'#').count();
            let close: Vec<u8> = std::iter::once(b'"')
                .chain(std::iter::repeat_n(b'#', hashes))
                .collect();
            let start = i + 2 + hashes;
            let end = b[start..]
                .windows(close.len())
                .position(|w| w == close.as_slice())
                .map_or(b.len(), |p| start + p);
            if strings {
                out[start..end].fill(b' ');
            }
            i = end + close.len();
        } else if b[i] == b'"' {
            i += 1;
            while i < b.len() && b[i] != b'"' {
                let n = if b[i] == b'\\' { 2 } else { 1 };
                if strings {
                    out[i..(i + n).min(b.len())].fill(b' ');
                }
                i += n;
            }
            i += 1;
        } else if b[i] == b'\'' && b.get(i + 1) == Some(&b'\\') {
            let end = b[i + 2..]
                .iter()
                .position(|&c| c == b'\'')
                .map_or(b.len(), |p| i + 2 + p);
            if strings {
                out[i + 1..end].fill(b' ');
            }
            i = end + 1;
        } else if b[i] == b'\'' && b.get(i + 2) == Some(&b'\'') {
            if strings {
                out[i + 1] = b' ';
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    out
}

/// Each `Command::new` of a test source, outside its comments and strings: its argument,
/// one-spaced. `Command` under another name (`use std::process::Command as Run;`, `type Run =
/// Command;`) is found by that name too, and a program named by a constant of the file (`const
/// GIT: &str = "git";`) is said with its value, `GIT (= "git")`.
fn commands_started(text: &str) -> Vec<String> {
    let code = String::from_utf8_lossy(&blanked(text)).into_owned();
    let mut names = vec!["Command".to_string()];
    for re in [
        r"\bCommand\s+as\s+([A-Za-z_][A-Za-z0-9_]*)",
        r"\btype\s+([A-Za-z_][A-Za-z0-9_]*)\s*=\s*(?:[A-Za-z_][A-Za-z0-9_]*::)*Command\s*;",
    ] {
        let re = regex::Regex::new(re).unwrap();
        names.extend(re.captures_iter(&code).map(|c| c[1].to_string()));
    }
    let consts: std::collections::BTreeMap<String, String> =
        regex::Regex::new(r"\bconst\s+([A-Z_][A-Z0-9_]*)\s*:\s*&(?:'static\s+)?str\s*=\s*([^;]+);")
            .unwrap()
            .captures_iter(text)
            .map(|c| (c[1].to_string(), one_space(c[2].trim())))
            .collect();
    let mut at: Vec<(usize, String)> = vec![];
    for name in &names {
        let call = format!("{name}::new(");
        for (i, _) in code.match_indices(&call) {
            // A whole name: not the end of a longer one (`MyCommand::new(`).
            let before = code[..i].chars().next_back();
            if before.is_some_and(|c| c.is_alphanumeric() || c == '_') {
                continue;
            }
            let arg = one_space(argument(text, i + call.len() - 1));
            let shown = match consts.get(arg.as_str()) {
                Some(v) => format!("{arg} (= {v})"),
                None => arg,
            };
            at.push((i, shown));
        }
    }
    at.sort();
    at.dedup();
    at.into_iter().map(|(_, a)| a).collect()
}

/// No test starts `lt`, a shim, or a program that may start either but through
/// `common::sandboxed`, which takes the person's `LINEAR_TIME*` away and gives the test its
/// own home and XDG directories. A net for `Command::new` under its own name or an alias in the
/// file, not a proof: a `Command` made elsewhere and handed in is not followed.
#[test]
fn every_test_starts_lt_through_the_sandbox() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let mut files = vec![];
    sources(&dir, &mut files);
    let mut found = std::collections::BTreeMap::<(String, String), usize>::new();
    for f in &files {
        let rel = f.strip_prefix(&dir).unwrap().display().to_string();
        for arg in commands_started(&std::fs::read_to_string(f).unwrap()) {
            *found.entry((rel.clone(), arg)).or_default() += 1;
        }
    }
    let mut wrong = vec![];
    for ((file, arg), n) in &found {
        match STARTED_BARE
            .iter()
            .find(|(f, a, _, _)| f == file && a == arg)
        {
            Some((_, _, allowed, _)) if allowed == n => {}
            Some((_, _, allowed, _)) => {
                wrong.push(format!("{file}: Command::new({arg}) {n} times, {allowed} allowed"));
            }
            None => wrong.push(format!(
                "{file}: Command::new({arg}): start it through common::sandboxed (or Project::program)"
            )),
        }
    }
    for (file, arg, _, _) in STARTED_BARE {
        if !found.contains_key(&((*file).to_string(), (*arg).to_string())) {
            wrong.push(format!(
                "{file}: Command::new({arg}) is listed and found nowhere"
            ));
        }
    }
    assert_eq!(wrong.len(), 0, "{}", wrong.join("\n"));
}

#[test]
fn the_reader_finds_every_command_started() {
    let text = "fn a() {\n    let c = Command::new(env!(\"CARGO_BIN_EXE_lt\"));\n    std::process::Command::new(\n        \"git\",\n    );\n    // Command::new(\"sh\") in a comment\n    let s = \"https://x Command::new(no)\"; Command::new(&lt);\n    let q = b'\"'; let r = r#\"Command::new(raw)\"#; Command::new(x)\n}\n";
    assert_eq!(
        commands_started(text),
        ["env!(\"CARGO_BIN_EXE_lt\")", "\"git\",", "&lt", "x"]
    );
    // Under another name, and a program named by a constant.
    let text = "use std::process::Command as Run;\ntype Sh = std::process::Command;\nconst GIT: &str = \"git\";\nfn a() {\n    Run::new(\"lt\");\n    Sh::new(\"sh\");\n    Command::new(GIT);\n    MyCommand::new(\"no\");\n}\n";
    assert_eq!(
        commands_started(text),
        ["\"lt\"", "\"sh\"", "GIT (= \"git\")"]
    );
}

/// The words that name a finding of a private review rather than say why: a code (any capital
/// letter and one or two digits), a review's addendum or lettered finding. The public repository holds no record they point to, so the reason is written out
/// instead. Every capital, not only the letters reviews have used so far: a word of that shape
/// that is no code is let by below, by name, with its reason.
const REVIEW_CODES: &str =
    r"\b[A-Z][0-9]{1,2}\b|\bAddendum [0-9]|\bfinding \([a-z]\)|\breview-[0-9]";

/// The words of that shape that are no review's, by file, and why each is let by. A hex id
/// passes by itself (its letters are lower case, or run on into its digits), and a signal's
/// name (`SIGTERM`) has no such word; what is here must still be found, or it is taken off.
const NOT_CODES: &[(&str, &str, &str)] = &[
    (
        "src/term.rs",
        "C0",
        "the control characters U+0000 to U+001F, as Unicode names them",
    ),
    (
        "src/term.rs",
        "C1",
        "the control characters U+0080 to U+009F, as Unicode names them",
    ),
    (
        "tests/gh.rs",
        "C1",
        "a comment's made-up node id in a stand-in answer of GitHub's",
    ),
    (
        "tests/gh.rs",
        "R1",
        "a review's made-up node id in a stand-in answer of GitHub's",
    ),
    (
        "tests/guard.rs",
        "Z0",
        "part of a regular expression's character class, read by `commands_started`",
    ),
    // This file is read whole, so the words of the entries above are let by in it too; its
    // test below makes the codes it is tried on from their parts, and writes none.
    ("tests/guard.rs", "C0", "an entry of `NOT_CODES` itself"),
    ("tests/guard.rs", "C1", "an entry of `NOT_CODES` itself"),
    ("tests/guard.rs", "R1", "an entry of `NOT_CODES` itself"),
];

/// Every file of the repository's own that a person writes: the source, the tests, the
/// documents, the scripts, the workflows and the manifests; not the build's output, git's
/// directory, lt's own data or proptest's regressions (written by proptest from its cases).
fn written_files(dir: &Path, root: &Path, out: &mut Vec<String>) {
    let mut entries: Vec<std::path::PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .collect();
    entries.sort();
    for p in entries {
        let rel = p
            .strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        if p.is_dir() {
            if !["target", ".git", ".linear-time", "proptest-regressions"].contains(&rel.as_str()) {
                written_files(&p, root, out);
            }
        } else if [".rs", ".md", ".sh", ".yml", ".yaml", ".toml", ".json"]
            .iter()
            .any(|x| rel.ends_with(x))
            || rel.ends_with("Dockerfile")
            || rel.ends_with("CODEOWNERS")
        {
            out.push(rel);
        }
    }
}

/// Each word of a review's code in `text` (the file `file`), as `FILE:LINE: WORD`, but for
/// those `NOT_CODES` lets by, which are put in `used`.
fn review_codes(file: &str, text: &str, used: &mut Vec<(String, String)>) -> Vec<String> {
    let rx = regex::Regex::new(REVIEW_CODES).unwrap();
    let mut out = vec![];
    for (i, line) in text.lines().enumerate() {
        for m in rx.find_iter(line) {
            let word = m.as_str();
            if NOT_CODES.iter().any(|(f, w, _)| *f == file && *w == word) {
                used.push((file.to_string(), word.to_string()));
            } else {
                out.push(format!("{file}:{}: {word}", i + 1));
            }
        }
    }
    out
}

/// No file a person writes names a private review's code in place of a reason: a newcomer
/// reading the code could not look it up.
#[test]
fn no_file_names_a_review_code_in_place_of_a_reason() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = vec![];
    written_files(root, root, &mut files);
    assert!(
        files.iter().any(|f| f == "src/lib.rs"),
        "the repository is read"
    );
    let mut found = vec![];
    let mut used = vec![];
    for f in &files {
        let Ok(text) = std::fs::read_to_string(root.join(f)) else {
            continue;
        };
        found.extend(review_codes(f, &text, &mut used));
    }
    for (f, w, _) in NOT_CODES {
        if !used.iter().any(|(uf, uw)| uf == f && uw == w) {
            found.push(format!("NOT_CODES's {w} is not in {f}: take it off"));
        }
    }
    assert!(
        found.is_empty(),
        "a review's code where a reason belongs (write the reason out):\n{}",
        found.join("\n")
    );
}

/// The check itself: each shape is found, a hex id and a word that only begins like one are not.
/// The codes it is tried on are made from their parts, so this file holds none written out.
#[test]
fn the_review_code_check_finds_each_shape() {
    let code = |letter: char, n: u8| format!("{letter}{n}");
    let (c27, m15, f4, d1, c2) = (
        code('C', 27),
        code('M', 15),
        code('F', 4),
        code('D', 1),
        code('C', 2),
    );
    let (addendum, review) = (format!("{} 12", "Addendum"), format!("{}-11", "review"));
    let mut used = vec![];
    let text = format!(
        "// kept ({c27}, {m15})\n/// {f4}: a race, as {d1} said\n// {addendum}'s list\n\
         // {} (c)\n// {review}\n// id 60ddb7f2651d, {c27}a, M{c27}, {}E, SIGTERM\n",
        "finding",
        code('E', 2)
    );
    let got = review_codes("src/x.rs", &text, &mut used);
    let want: Vec<String> = [
        (1, c27.clone()),
        (1, m15),
        (2, f4),
        (2, d1),
        (3, format!("{} 1", "Addendum")),
        (4, format!("{} (c)", "finding")),
        (5, format!("{}-1", "review")),
    ]
    .iter()
    .map(|(n, w)| format!("src/x.rs:{n}: {w}"))
    .collect();
    assert_eq!(got, want);
    let got = review_codes(
        "src/term.rs",
        &format!("// {} and {} controls, {c2}\n", code('C', 0), code('C', 1)),
        &mut used,
    );
    assert_eq!(got, [format!("src/term.rs:1: {c2}")]);
    assert_eq!(used.len(), 2);
}
