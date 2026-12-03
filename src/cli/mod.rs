// SPDX-License-Identifier: MIT OR Apache-2.0
//! The `lt` command: what each subcommand does, from the arguments `args` reads.

use std::process::ExitCode;

use clap::{CommandFactory, FromArgMatches, Parser};

use crate::clock::Form;
use crate::error::Result;

mod args;
#[cfg(all(feature = "issues", not(feature = "github")))]
pub use args::NO_GITHUB;
#[cfg(not(feature = "held"))]
pub use args::NO_HELD;
#[cfg(not(feature = "issues"))]
pub use args::NO_ISSUES;
#[cfg(all(feature = "issues", not(feature = "sql")))]
pub use args::NO_SQL;
pub use args::{
    AwaitUntil, BackgroundFlags, ConfigCmd, LevelArgs, LogCmd, ModelCmd, QueueCmd, QueueFlags,
    ShimOpts, ShimsCmd, StateCmd, Which,
};
use args::{Cli, Cmd};
#[cfg(feature = "issues")]
pub use args::{Filters, IndexCmd, IssueCmd};

/// What `lt init` says to ignore: all of the data directory but the record of runs.
pub const GITIGNORE: &str = "\
.linear-time/*
!.linear-time/runs/
.linear-time/runs/*
!.linear-time/runs/runs-*.jsonl
!.linear-time/runs/machines.json";

/// Run `lt` with the process's arguments: as a shim where it was called through one (a link
/// named as a program, or `lt shim-exec`, which the script shims call), else as itself.
pub fn main() -> ExitCode {
    let exit = |code: i32| ExitCode::from(code.clamp(0, 255) as u8);
    // Before anything else, the one rule of where lt writes (`fsutil`'s module doc): in force
    // first with no place, so whatever reading the configuration might write is refused.
    crate::fsutil::guard_writes();
    let places = crate::config::places();
    crate::fsutil::set_places(&places);
    // Each place, one a line, to `LINEAR_TIME_TRACE_PLACES`'s file where set (debug builds
    // alone): the tests count what the configuration made.
    if let Some(t) = crate::test_var("LINEAR_TIME_TRACE_PLACES") {
        crate::fsutil::named(std::path::Path::new(&t), false);
        for p in &places {
            let _ = crate::fsutil::append_line(std::path::Path::new(&t), &format!("{p:?}"));
        }
    }
    if let Some(name) = crate::shims::called_as_shim() {
        crate::shims::say_if_stale(None);
        return exit(crate::shims::exec_shim_os(
            None,
            &name,
            std::env::args_os().skip(1),
        ));
    }
    let mut args = std::env::args_os().skip(1);
    if args.next().is_some_and(|a| a == "shim-exec") {
        let (Some(here), Some(name)) = (args.next(), args.next()) else {
            eprintln!("lt shim-exec: <shims directory> <name> [arguments...] (the shims call it)");
            return exit(2);
        };
        let name = name.to_string_lossy().into_owned();
        crate::shims::say_if_stale(Some(std::path::Path::new(&here)));
        return exit(crate::shims::exec_shim_os(
            Some(std::path::Path::new(&here)),
            &name,
            args,
        ));
    }
    let matches = Cli::command().get_matches();
    // The subcommand's name as clap holds it, for the head of an error.
    let name = matches.subcommand_name().unwrap_or_default().to_string();
    let cli = Cli::from_arg_matches(&matches).unwrap_or_else(|e| e.exit());
    if !matches!(cli.cmd, Cmd::Run { .. }) {
        quit_quietly_on_a_closed_pipe();
    }
    if !matches!(cli.cmd, Cmd::Completions { .. })
        && !reads_no_configuration(&cli.cmd)
        && let Ok(c) = crate::config::load(false)
    {
        let day = c
            .clock()
            .map_or(0, |k| (k.epoch() / 86_400.0).floor() as i64);
        crate::state::say_old_layout(&c.data_dir, &c.state_dir, &c.root, &name, day);
    }
    match dispatch(cli.cmd) {
        Ok(code) => ExitCode::from(code.clamp(0, 255) as u8),
        Err(why) => {
            // An error may quote what a tracker said.
            eprintln!("lt {name}: {}", crate::term::visible(&why.to_string()));
            ExitCode::from(2)
        }
    }
}

/// The waiter and its unit read no configuration, wherever they are started: each checkout is
/// asked by a reader started in its root.
fn reads_no_configuration(cmd: &Cmd) -> bool {
    matches!(
        cmd,
        Cmd::Queue {
            cmd: Some(
                QueueCmd::Drain { wait: true, .. }
                    | QueueCmd::Drain {
                        print_unit: Some(_),
                        ..
                    }
            ),
            ..
        }
    )
}

/// `lt config | head` should end quietly when `head` has read enough, as any command-line
/// program does: Rust ignores SIGPIPE, so every print would fail and the first `println!`
/// panic. So the signal's default is put back, ending the process at the closed pipe. Not for
/// `lt run` and the shims, whose exit status must be the command's whatever becomes of
/// their own lines; they write those without panicking instead.
fn quit_quietly_on_a_closed_pipe() {
    // SAFETY: setting a signal's disposition to its default is sound at any time; nothing
    // else in this process has installed a handler for SIGPIPE.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "one arm a subcommand: the command line's whole dispatch, read as a table"
)]
fn dispatch(cmd: Cmd) -> Result<i32> {
    use crate::{config, shims, stamp, timer};
    match cmd {
        Cmd::Now { form } => {
            let c = config::load(false)?;
            let clock = c.clock()?;
            println!(
                "{}",
                clock.show(clock.epoch(), Some(form.unwrap_or(Form::Datetime)))
            );
        }
        Cmd::Run {
            kind,
            units,
            note,
            quiet,
            stamp,
            queue,
            background,
            now,
            for_,
            held_run,
            held_by,
            command,
        } => {
            let ask = queue.ask()?;
            if let Some(n) = held_run {
                #[cfg(feature = "held")]
                {
                    if !command.is_empty() {
                        crate::bail!(
                            "--held-run N runs what was held: give no command (`lt queue show N` shows it)"
                        );
                    }
                    let _ = (quiet, background);
                    return crate::held::drain::cmd_held_run(&n, held_by.as_deref(), ask);
                }
                #[cfg(not(feature = "held"))]
                {
                    let _ = (n, held_by);
                    crate::bail!("{}", args::NO_HELD);
                }
            }
            let command = if stamp {
                let (program, args) = command.split_first().expect("clap requires a command");
                match stamp::fill_args(config::load(false), args, stamp::Mode::Strict) {
                    Ok(f) => std::iter::once(program.clone()).chain(f).collect(),
                    Err(e) => crate::bail!(
                        "not run; {} placeholder(s) could not be filled:\n{}",
                        e.len(),
                        e.join("\n")
                    ),
                }
            } else {
                command
            };
            let defer = crate::queue::DeferAsk {
                off: now.then_some(crate::queue::OFF_NOW),
                for_,
                shim: None,
            };
            return timer::cmd_run(
                kind.as_deref(),
                &command,
                units,
                note.as_deref(),
                quiet,
                (ask, background.ask(), defer),
            );
        }
        Cmd::Estimate {
            kind,
            units,
            bare,
            json,
            explain,
            background,
            command,
        } => timer::cmd_estimate(
            kind.as_deref(),
            &command,
            units,
            bare,
            json,
            explain,
            background.ask(),
        )?,
        Cmd::Stats { kind } => timer::cmd_stats(kind.as_deref())?,
        Cmd::Await {
            runs,
            until,
            max,
            past,
            any: _,
            all,
            last: _,
            kind,
            id,
            window,
            status,
            json,
        } => {
            return crate::awaiting::cmd_await(&crate::awaiting::Ask {
                runs,
                kinds: kind,
                ids: id,
                window,
                until,
                max,
                past,
                all,
                status,
                json,
            });
        }
        Cmd::Add {
            kind,
            minutes,
            units,
            note,
        } => timer::cmd_add(&kind, minutes, units, note.as_deref())?,
        Cmd::Backtest { archived } => timer::cmd_backtest(archived)?,
        Cmd::Rebuild { archived } => timer::cmd_rebuild(archived)?,
        Cmd::Model { cmd } => match cmd {
            ModelCmd::Build { level } => return timer::cmd_model_build(&level.pick()),
            ModelCmd::Status { level } => timer::cmd_model_status(&level.pick())?,
            ModelCmd::Drop { level } => timer::cmd_model_drop(&level.pick())?,
        },
        Cmd::Log { cmd } => match cmd {
            LogCmd::Status { level } => timer::cmd_log_status(&level.pick())?,
            LogCmd::Compact { level } => timer::cmd_log_compact(&level.pick())?,
            LogCmd::CloseGone { older, dry_run } => timer::gone::cmd_close_gone(older, dry_run)?,
        },
        Cmd::Stamp {
            check,
            dry_run,
            stdin,
            known,
            background,
            files,
            command,
        } => {
            stamp::BACKGROUND.store(background, std::sync::atomic::Ordering::Relaxed);
            let mode = if known {
                stamp::Mode::Known
            } else {
                stamp::Mode::Strict
            };
            if !command.is_empty() {
                if !files.is_empty() {
                    crate::bail!("files or a command after --, not both");
                }
                return stamp::cmd_stamp_command(&command, dry_run, stdin, mode);
            }
            stamp::cmd_stamp(&files, check, mode)?;
        }
        #[cfg(feature = "issues")]
        Cmd::Issue {
            tracker,
            json,
            pending,
            cmd,
        } => {
            crate::issues::commands::dispatch(tracker.as_deref(), json, pending, cmd)?;
        }
        #[cfg(not(feature = "issues"))]
        Cmd::Issue { .. } => crate::bail!("{NO_ISSUES}"),
        Cmd::Shims { cmd } => match cmd {
            ShimsCmd::Add {
                names,
                level,
                opts,
                from,
                runs,
            } => shims::add(&level.at(), &names, &opts.shim(runs)?, from.as_deref())?,
            ShimsCmd::Remove {
                names,
                group,
                level,
            } => shims::remove(&level.at(), &names, group.as_deref())?,
            ShimsCmd::Enable { which, level } => {
                shims::switch(
                    &level.at(),
                    &which.names,
                    which.group.as_deref(),
                    which.all,
                    true,
                )?;
            }
            ShimsCmd::Disable { which, level } => {
                shims::switch(
                    &level.at(),
                    &which.names,
                    which.group.as_deref(),
                    which.all,
                    false,
                )?;
            }
            ShimsCmd::Install { user, dir } => shims::install(user, dir.as_deref())?,
            ShimsCmd::Uninstall { user, dir } => shims::uninstall(user, dir.as_deref())?,
            ShimsCmd::List => shims::list(false)?,
            ShimsCmd::Status => shims::list(true)?,
            ShimsCmd::Groups => shims::groups()?,
            ShimsCmd::Export {
                group,
                level,
                output,
            } => {
                let at = level.given().then(|| level.at());
                shims::export(at.as_ref(), group.as_deref(), output.as_deref())?;
            }
            ShimsCmd::Import {
                file,
                merge: _,
                replace,
                group,
                dry_run,
                level,
            } => shims::import(&level.at(), &file, replace, group.as_deref(), dry_run)?,
            ShimsCmd::Path { user } => shims::path(user, false)?,
            ShimsCmd::Env { user } => shims::path(user, true)?,
        },
        Cmd::Init => init()?,
        Cmd::State { cmd } => {
            let config = crate::config::load(false)?;
            match cmd {
                StateCmd::Path => println!("{}", config.state_dir.display()),
                StateCmd::List => crate::state::list(),
                StateCmd::OldLayout { seen } => crate::state::old_layout_command(
                    &config.data_dir,
                    &config.state_dir,
                    &config.root,
                    seen,
                )?,
                StateCmd::Remove { dir, force } => crate::state::remove(&dir, force)?,
                StateCmd::Adopt { dir, yes } => crate::state::adopt(&config.root, &dir, yes)?,
            }
        }
        Cmd::Doctor {
            all,
            only,
            skip,
            explain,
            json,
            offline,
            at,
            strict,
        } => {
            if let Some(d) = at {
                std::env::set_current_dir(&d).map_err(|e| crate::error::io(&d, &e))?;
            }
            let ask = crate::doctor::Ask {
                all,
                offline,
                only,
                skip,
                json,
                strict,
            };
            return crate::doctor::cmd(
                &ask,
                explain.as_deref().map(|e| (!e.is_empty()).then_some(e)),
            );
        }
        Cmd::Queue { cmd, queue, json } => {
            let cmd = cmd.unwrap_or(QueueCmd::Status);
            if queue.is_some()
                && matches!(
                    cmd,
                    QueueCmd::Hold { .. }
                        | QueueCmd::Held { .. }
                        | QueueCmd::Show { .. }
                        | QueueCmd::Cancel { .. }
                        | QueueCmd::Retry { .. }
                        | QueueCmd::Drain { .. }
                        | QueueCmd::Notes { .. }
                        | QueueCmd::Log { .. }
                        | QueueCmd::Report { .. }
                        | QueueCmd::Mine { .. }
                        | QueueCmd::Ack { .. }
                        | QueueCmd::Summary { .. }
                )
            {
                crate::bail!(
                    "--queue NAME is no word of hold, held, show, notes, cancel, retry, drain, log, report, mine, ack or summary: held runs are [queue]'s alone (a held run waits its turn in the queue its class names when it starts)"
                );
            }
            // The waiter and its unit read no configuration: each checkout is asked by a reader.
            #[cfg(feature = "held")]
            if let QueueCmd::Drain {
                wait,
                stand_by,
                print_unit,
                ..
            } = &cmd
            {
                if let Some(kind) = print_unit {
                    return crate::held::wait::cmd_print_unit(kind);
                }
                if *wait {
                    return crate::held::wait::cmd_wait(*stand_by);
                }
            }
            let c = config::load(false)?;
            let clock = c.clock()?;
            match cmd {
                QueueCmd::Status => {
                    crate::queue::cmd_status(&c.queue, &clock, json, queue.as_deref())?;
                }
                QueueCmd::Wait { class, flags } => {
                    let mut ask = flags.ask()?;
                    ask.sel =
                        Some(class.map_or(crate::queue::Sel::Match, crate::queue::Sel::Class));
                    let req = crate::queue::Request {
                        ask,
                        kind: None,
                        label: "lt queue wait",
                        call: "",
                        expected: None,
                        gate_only: true,
                        fit: Err("`lt queue wait` runs nothing to read a record of".into()),
                    };
                    return Ok(match crate::queue::turn(&c.queue, &clock, &req) {
                        crate::queue::Outcome::Refused(code) => code,
                        _ => 0,
                    });
                }
                QueueCmd::Leave {
                    pid,
                    session,
                    group,
                } => {
                    use crate::queue::Leaving;
                    // A group only when named: others may share it.
                    let who = match (pid, session, group) {
                        (Some(p), _, _) => Leaving::Pid(p),
                        (None, true, _) => Leaving::Session,
                        (None, false, Some(g)) => Leaving::Group(g),
                        (None, false, None) => Leaving::Mine,
                    };
                    let n = crate::queue::cmd_leave(&c.queue, &who)?;
                    println!("{n} waiting ticket(s) taken out");
                }
                #[cfg(feature = "held")]
                QueueCmd::Hold {
                    window,
                    for_,
                    asker,
                    notes,
                    kind,
                    command,
                } => {
                    let c = config::load(true)?;
                    let h = crate::held::commands::Hold {
                        window: window.as_deref(),
                        for_: &for_,
                        asker: asker.as_deref(),
                        notes: notes.as_deref(),
                        kind: &kind,
                        argv: &command,
                    };
                    crate::held::commands::cmd_hold(&c, &h, json)?;
                }
                #[cfg(feature = "held")]
                QueueCmd::Held {
                    window,
                    remove_half,
                } => {
                    let c = config::load(true)?;
                    if let Some(n) = remove_half {
                        crate::held::commands::cmd_remove_half(&c, &n)?;
                    } else {
                        crate::held::commands::cmd_held(&c, window.as_deref(), json)?;
                    }
                }
                #[cfg(feature = "held")]
                QueueCmd::Show { id } => {
                    let c = config::load(true)?;
                    crate::held::commands::cmd_show(&c, &id, json)?;
                }
                #[cfg(feature = "held")]
                QueueCmd::Cancel {
                    id,
                    by,
                    force,
                    running,
                } => {
                    let c = config::load(true)?;
                    return crate::held::commands::cmd_cancel(
                        &c,
                        &id,
                        by.as_deref(),
                        force,
                        running,
                    );
                }
                #[cfg(feature = "held")]
                QueueCmd::Retry { id, by } => {
                    let c = config::load(true)?;
                    crate::held::commands::cmd_retry(&c, &id, by.as_deref())?;
                }
                #[cfg(feature = "held")]
                QueueCmd::Drain { window, look, .. } => {
                    let c = config::load(true)?;
                    if look {
                        return crate::held::wait::cmd_look(&c);
                    }
                    return crate::held::drain::cmd_drain(&c, window.as_deref());
                }
                #[cfg(feature = "held")]
                QueueCmd::Notes { id, template } => {
                    let c = config::load(true)?;
                    crate::held::commands::cmd_notes(&c, id.as_deref(), template)?;
                }
                #[cfg(feature = "held")]
                QueueCmd::Log { id, attempt, all } => {
                    let c = config::load(true)?;
                    crate::held::drain::cmd_log(&c, &id, attempt, all)?;
                }
                #[cfg(feature = "held")]
                QueueCmd::Report { id, file, by } => {
                    let c = config::load(true)?;
                    crate::held::marks::cmd_report(&c, &id, file.as_deref(), by.as_deref())?;
                }
                #[cfg(feature = "held")]
                QueueCmd::Mine { unseen, asker } => {
                    let c = config::load(true)?;
                    crate::held::marks::cmd_mine(&c, asker.as_deref(), unseen, json)?;
                }
                #[cfg(feature = "held")]
                QueueCmd::Ack { id, by } => {
                    let c = config::load(true)?;
                    crate::held::marks::cmd_ack(&c, &id, by.as_deref())?;
                }
                #[cfg(feature = "held")]
                QueueCmd::Summary { window, on } => {
                    let c = config::load(true)?;
                    crate::held::marks::cmd_summary(&c, window.as_deref(), on.as_deref(), json)?;
                }
                #[cfg(not(feature = "held"))]
                QueueCmd::Hold { .. }
                | QueueCmd::Held { .. }
                | QueueCmd::Show { .. }
                | QueueCmd::Cancel { .. }
                | QueueCmd::Retry { .. }
                | QueueCmd::Drain { .. }
                | QueueCmd::Notes { .. }
                | QueueCmd::Log { .. }
                | QueueCmd::Report { .. }
                | QueueCmd::Mine { .. }
                | QueueCmd::Ack { .. }
                | QueueCmd::Summary { .. } => crate::bail!("{}", args::NO_HELD),
            }
        }
        Cmd::Config {
            origin,
            for_: true,
            at,
            json,
            command,
            ..
        } => {
            if let Some(d) = at {
                std::env::set_current_dir(&d).map_err(|e| crate::error::io(&d, &e))?;
            }
            return crate::config::resolve::cmd_for(how_of(command)?, origin, json);
        }
        Cmd::Config { origin, cmd, .. } => {
            let c = config::load(false)?;
            if matches!(cmd, Some(ConfigCmd::Files)) {
                print!("{}", files(&c));
                return Ok(0);
            }
            println!("{}", c.describe(origin));
            println!("# times are written in {}", c.clock()?.zone_name());
            for h in &c.levels.held {
                println!(
                    "# held back until `lt allow`: {} = {}  ({}; {})",
                    h.key,
                    h.value,
                    h.why,
                    h.path.display()
                );
            }
            #[cfg(not(feature = "issues"))]
            if !c.trackers.is_empty() {
                println!(
                    "# trackers are set, but this lt was built without the `issues` feature: `lt issue` is not in it"
                );
            }
        }
        Cmd::Allow { dir, yes } => {
            let cwd = std::env::current_dir().map_err(|e| crate::error::Error(e.to_string()))?;
            crate::levels::allow(&cwd, dir.as_deref(), yes, false)?;
        }
        Cmd::Deny { dir } => {
            let cwd = std::env::current_dir().map_err(|e| crate::error::Error(e.to_string()))?;
            crate::levels::allow(&cwd, dir.as_deref(), true, true)?;
        }
        Cmd::Completions { shell } => {
            clap_complete::generate(shell, &mut Cli::command(), "lt", &mut std::io::stdout());
        }
    }
    Ok(0)
}

/// What `lt config --for` is given: a command as typed, or `lt run ...` read as `lt run` reads it.
fn how_of(command: Vec<String>) -> Result<crate::config::resolve::How> {
    let is_lt = command.first().is_some_and(|c| {
        std::path::Path::new(c)
            .file_name()
            .is_some_and(|n| n == "lt" || n == "linear-time")
    });
    if !is_lt {
        return Ok(crate::config::resolve::How::Typed(command));
    }
    let typed = command.clone();
    match Cli::try_parse_from(&command) {
        Ok(Cli {
            cmd:
                Cmd::Run {
                    kind,
                    units,
                    stamp,
                    queue,
                    background,
                    now,
                    command,
                    ..
                },
        }) => Ok(crate::config::resolve::How::Run {
            typed,
            kind,
            units,
            ask: queue.ask()?,
            background: background.ask(),
            now,
            stamp,
            command,
        }),
        Ok(_) => crate::bail!(
            "lt config --for says what governs a command run, or `lt run`; give the command itself"
        ),
        Err(e) => crate::bail!("{}", e.to_string().trim_end()),
    }
}

/// `lt config files`: each level, in the order they combine.
fn files(c: &crate::config::Config) -> String {
    let mut out = String::from("built in\n");
    match crate::levels::user_file() {
        Some(u) if !u.is_file() => out.push_str(&format!("user: {} (not there)\n", u.display())),
        _ => {}
    }
    for f in &c.levels.files {
        let state = match (f.kind, f.trusted) {
            (crate::levels::Kind::User, _) => "",
            (_, true) => " (allowed)",
            (_, false) if f.allowed_before => {
                " (allowed under an older lt, whose record is no longer trusted: read it, then `lt allow` it again)"
            }
            (_, false) => " (not allowed: what runs or posts waits for `lt allow`)",
        };
        out.push_str(&format!("{}: {}{state}\n", f.kind.word(), f.path.display()));
    }
    if c.levels.project.is_none() {
        out.push_str(&format!(
            "no project: no {} here or above\n",
            crate::config::NAME
        ));
        if let Some(said) = std::env::current_dir()
            .ok()
            .and_then(|d| crate::levels::above_top_said(&d))
        {
            out.push_str(&format!("{said}\n"));
        }
    }
    if std::env::var_os(crate::levels::ENV_ZONE).is_some() {
        out.push_str(&format!("environment: {}\n", crate::levels::ENV_ZONE));
    }
    out
}

fn init() -> Result<()> {
    let path = std::env::current_dir()
        .map_err(|e| crate::error::Error(e.to_string()))?
        .join(crate::config::NAME);
    if path.exists() {
        crate::bail!(
            "{} is there already; edit it, or remove it first",
            path.display()
        );
    }
    // Where the person runs it is where they asked for it.
    crate::fsutil::named(&path, false);
    crate::fsutil::write_by_rename(&path, crate::config::EXAMPLE.as_bytes())?;
    println!("wrote {}", path.display());
    // The record of runs is worth sharing between clones and machines (its files are one a
    // machine and month, so they never meet in a merge); the rest is made again from it, or
    // is this clone's own.
    println!("add to .gitignore, to share the record of runs and nothing else:\n{GITIGNORE}");
    println!(
        "(or `.linear-time/` alone, where the record is not to be shared through the repository)"
    );
    Ok(())
}
