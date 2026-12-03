// SPDX-License-Identifier: MIT OR Apache-2.0
//! The command line as clap reads it: every subcommand, its arguments and its help.

use clap::{Args, Parser, Subcommand};

use crate::clock::Form;
use crate::error::Result;

/// The version, with the features this build has.
pub(super) const VERSION: &str = concat!(
    env!("CARGO_PKG_VERSION"),
    " (features:",
    f_issues!(),
    f_github!(),
    f_sql!(),
    f_none!(),
    ")"
);
#[cfg(feature = "issues")]
macro_rules! f_issues {
    () => {
        " issues"
    };
}
#[cfg(not(feature = "issues"))]
macro_rules! f_issues {
    () => {
        ""
    };
}
#[cfg(feature = "github")]
macro_rules! f_github {
    () => {
        " github"
    };
}
#[cfg(not(feature = "github"))]
macro_rules! f_github {
    () => {
        ""
    };
}
#[cfg(feature = "sql")]
macro_rules! f_sql {
    () => {
        " sql"
    };
}
#[cfg(not(feature = "sql"))]
macro_rules! f_sql {
    () => {
        ""
    };
}
#[cfg(feature = "issues")]
macro_rules! f_none {
    () => {
        ""
    };
}
#[cfg(not(feature = "issues"))]
macro_rules! f_none {
    () => {
        " none: the timer and the stamps alone"
    };
}
use {f_github, f_issues, f_none, f_sql};

/// What a command this build lacks answers.
#[cfg(not(feature = "issues"))]
pub const NO_ISSUES: &str = "this lt was built without the `issues` feature, which `lt issue` needs: \
                             install it again with that feature, which is on by default (cargo install --path . or --git)";

/// What the held runs' commands answer in a build without them.
#[cfg(not(feature = "held"))]
pub const NO_HELD: &str = "this lt was built without the `held` feature, which runs held for later need: \
                           install it again with that feature, which is on by default (cargo install --path . or --git)";

/// What a GitHub tracker answers in a build without its adapter.
#[cfg(all(feature = "issues", not(feature = "github")))]
pub const NO_GITHUB: &str = "this lt was built without the `github` feature, which a tracker of kind \"github\" needs: \
                             install it again with that feature, which is on by default (cargo install --path . or --git)";

/// What `lt issue sql` answers in a build without SQL.
#[cfg(all(feature = "issues", not(feature = "sql")))]
pub const NO_SQL: &str = "this lt was built without the `sql` feature, which `lt issue sql` needs: \
                          install it again with that feature, which is on by default (cargo install --path . or --git)";

/// `lt stamp --help`: the placeholders, their forms and failures, and stamping once.
const STAMP_LONG: &str = r"Fill the placeholders in files, in standard input, or in a command's arguments, from the clock and the record of runs.

Placeholders (spaces inside the braces are optional; K is a kind, as given to `lt run`, or a command's words):

  {{now}} {{date}} {{time}}      the clock, in the project's zone
  {{start K}} {{end K}}          when the latest finished run of K started, ended
  {{took K}}                     how long that run took: `42 min`
  {{estimate K}}                 how long a run of K will take: `42 min`
  {{ends K}}                     when a run of K started now would end
  {{due K}}                      when the run of K going now should end
  {{queue start K}}              when a run of K queued now would be expected to start
  {{queue end K}}                ... and to end, behind what runs and waits
  {{queue start #N}}             when the run held for later as #N would start, if its window opens on time
  {{queue end #N}}               ... and end
  {{commit}} {{commit REV}}      a commit's time (HEAD where not given)
  {{file PATH}}                  a file's modification time (relative to the stamped file)

Forms, after `|`: a moment (any but took and estimate) takes date, time, datetime or iso (with none: `HH:MM` today, `YYYY-MM-DD HH:MM` on another day); a duration takes min (`42`); estimate takes range (`35 to 49 min`). `{{ends ci | iso}}`.

An unknown word, a missing or extra argument, an unknown form, or a question the record cannot answer is an error naming where it is, and nothing is written, posted or run. `\{{` writes a literal `{{`; `${{ ... }}` is left alone.

A file is filled in place, so `\{{now}}` in it becomes `{{now}}`: stamp a file once, as a second stamping would fill what was meant to stay. Keep the unstamped text if you mean to stamp it again.

Exit status: 0 filled; 2 a placeholder not filled (or, with --check, one left); with a command, the command's own (127 where it is not found).";

const RUN_HELP: &str = "Run a command, timed: say how long it should take, run it, keep how long it took.

Where --queue or the configuration asks, it waits its turn first; inside another timed run it never waits, since it could wait on the run it is inside (where --queue asked, it says so once). Outside a window that its class's `defer` names, it is held for that window in place of running, and says its number.

Exit status: the command's own (127 where it is not found, 128 plus the signal where one ended it); 75 its wait ran out (--max-wait, `[queue] max_wait`) under `then = fail`, and it was not run; 79 it was taken out of the queue as it waited (`lt queue leave`), and not run; 77 its class deferred it to a window, held for it and not run (the window's drain starts it); 2 lt's own error.";

/// When `lt await` wakes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum AwaitUntil {
    Estimate,
    Ended,
    Started,
}

const AWAIT_HELP: &str = "Sleep until a run ends, reaches its estimate, or starts, and say why it woke: one line (one a run with --all), or --json.

A run is named by its id (any unique beginning of at least 4 characters; `lt run`'s first line ends `(run ID)`, and `lt queue` shows it), by a kind (the run of that kind going or waiting in this checkout, the latest if several), as `#N` (the run held for later as #N, through its window), or by nothing (the last run started or queued here, whatever its state). A run of another checkout of yours is found by its id alone.

It starts nothing, stops nothing and writes nothing: it reads what lt keeps of runs going, waiting and ended.

Exit status: 0 the run ended (or was lost: its lt gone with no end kept; or, held, was stopped); with --status, the run's own exit (1 where lost or stopped); 75 the estimate (and --past) passed and it is still going; 124 --max passed; 77 it will not run (it left the queue unrun, its class deferred it to a window, or, held, it was cancelled or left for good; with --window, the opening closed with runs still held); 2 not found, or words that cannot be read.";

#[derive(Parser)]
#[command(
    name = "lt",
    version = VERSION,
    about = "Time from the clock, estimates from the record, issues from a copy kept current",
    long_about = "Time from the clock, estimates from the record, issues from a copy kept current.\n\n\
                  An agent should never type a time, quote a length it has not been given, or read an issue \
                  from memory: `lt now`, `lt estimate` and `lt issue view` answer instead, and `lt stamp` fills \
                  placeholders like {{now}} and {{ends ci}} in a text before it is posted or kept.\n\n\
                  `linear-time` is the same program, for a machine where `lt` is taken.",
    propagate_version = true
)]
pub(super) struct Cli {
    #[command(subcommand)]
    pub(super) cmd: Cmd,
}

#[derive(Subcommand)]
pub(super) enum Cmd {
    /// The time now, in the project's zone
    Now {
        /// How to write it (datetime where not given)
        #[arg(value_enum)]
        form: Option<Form>,
    },
    /// Run a command, timed: say how long it should take, run it, keep how long it took
    #[command(long_about = RUN_HELP)]
    Run {
        /// What kind of run this is (`ci`, `test`, `deploy`); without one, the command is its own kind
        kind: Option<String>,
        /// How many of its unit the run holds (files, seeds, days), so runs of other sizes inform it
        #[arg(long)]
        units: Option<f64>,
        /// A note kept with the run
        #[arg(long)]
        note: Option<String>,
        /// Print nothing of its own: only the command's output (as the shims run it)
        #[arg(long)]
        quiet: bool,
        /// Fill placeholders in the command's arguments first, each by itself (all, or it is not run)
        #[arg(long)]
        stamp: bool,
        #[command(flatten)]
        queue: QueueFlags,
        #[command(flatten)]
        background: BackgroundFlags,
        /// Run it now, whatever its class's `defer` says
        #[arg(long, conflicts_with = "held_run")]
        now: bool,
        /// What it is for, kept where its class's `defer` holds it for later (default: `deferred:
        /// the class NAME`)
        #[arg(long = "for", value_name = "TEXT", conflicts_with = "held_run")]
        for_: Option<String>,
        /// Start the run held for later as #N, now, in place of a kind and a command (what a
        /// drain does for each of a window's runs)
        #[arg(long, value_name = "N", hide = true, conflicts_with_all = ["kind", "units", "note", "stamp"])]
        held_run: Option<String>,
        /// The drain's own: which drain starts it (`drain:WINDOW`), kept in its history, which
        /// then reads that its window's `until` holds for it; not given, a person by hand
        #[arg(long, value_name = "WHO", hide = true, requires = "held_run")]
        held_by: Option<String>,
        /// The command, after --
        #[arg(
            last = true,
            required_unless_present = "held_run",
            value_name = "COMMAND"
        )]
        command: Vec<String>,
    },
    /// The queue: what is running and waiting through it, and the machine's load and free disk;
    /// and runs held for later, for a window
    Queue {
        #[command(subcommand)]
        cmd: Option<QueueCmd>,
        /// One queue alone (`default` is `[queue]`'s; others are `[queues.NAME]`)
        #[arg(long, value_name = "NAME", global = true)]
        queue: Option<String>,
        /// As JSON: one object per queue; for `hold`, its number and its window's plan; for
        /// `held`, the plans; for `show`, the run; for `mine` and `summary`, what they list;
        /// elsewhere it changes nothing
        #[arg(long, global = true)]
        json: bool,
    },
    /// Sleep until a run ends, reaches its estimate, or starts; say why it woke
    #[command(long_about = AWAIT_HELP)]
    Await {
        /// A run: its id (or a unique beginning of it), a kind going or waiting here, or `#N`, a
        /// run held for later; none, the last run started here
        #[arg(value_name = "RUN")]
        runs: Vec<String>,
        /// When to wake: at the run's estimated end, or sooner if it ends (estimate); only at
        /// its end (ended); when it starts (started)
        #[arg(long, value_enum, default_value = "estimate")]
        until: AwaitUntil,
        /// The longest the wait lasts, whatever the mode (`[await] max`; built in 4 h)
        #[arg(long, value_name = "DUR")]
        max: Option<String>,
        /// How far past the estimate `estimate` goes on: a duration, or a share of the estimate
        /// (`20%`) (`[await] past`; built in none)
        #[arg(long, value_name = "DUR")]
        past: Option<String>,
        /// With several runs: wake at the first to end (the default)
        #[arg(long, conflicts_with = "all")]
        any: bool,
        /// With several runs: wake when every one has
        #[arg(long)]
        all: bool,
        /// The last run started here (what naming none does)
        #[arg(long, conflicts_with_all = ["runs", "kind", "id"])]
        last: bool,
        /// A kind, taken as a kind alone (where a name could also be an id's beginning)
        #[arg(long, value_name = "K")]
        kind: Vec<String>,
        /// An id or its beginning, taken as an id alone
        #[arg(long, value_name = "I")]
        id: Vec<String>,
        /// A window of runs held for later, in place of a run: its opening (`--until started`),
        /// or its runs over (`ended`), or its plan's end (`estimate`)
        #[arg(long, value_name = "W", conflicts_with_all = ["runs", "kind", "id", "last", "all"])]
        window: Option<String>,
        /// Exit with the run's own exit where it ended (1 where it was lost)
        #[arg(long)]
        status: bool,
        /// As JSON: why it woke, its exit, and each run
        #[arg(long)]
        json: bool,
    },
    /// How long a run will take, from the runs before, and when it would end if started now
    Estimate {
        /// A kind, as given to `lt run`
        kind: Option<String>,
        /// How many of its unit the run would hold
        #[arg(long)]
        units: Option<f64>,
        /// The minutes alone, to a tenth (`12.5`), for scripts; exits 2 where there is no estimate
        #[arg(long, conflicts_with = "json")]
        bare: bool,
        /// The estimate as JSON: minutes, low, high, runs, basis, rung, now, ends, zone, machine
        /// (`null` where there is no estimate)
        #[arg(long)]
        json: bool,
        /// Say how it was made: the rung of the ladder, the gate's scores, the neighbours used
        /// (when each ran, how long it took, how far it is and why), and what it rests on: the
        /// asked run's own runs, or borrowed ones (the newest five)
        #[arg(long, conflicts_with = "bare")]
        explain: bool,
        #[command(flatten)]
        background: BackgroundFlags,
        /// A command to estimate, after -- (instead of or beside a kind)
        #[arg(last = true, value_name = "COMMAND")]
        command: Vec<String>,
    },
    /// Every kind's runs: how many, how long, how far the estimates fell
    Stats {
        /// One kind alone
        kind: Option<String>,
    },
    /// Keep a run that was not started through `lt run`, ending now
    Add {
        /// Its kind, as `lt run` would be given it
        kind: String,
        /// How long it took, in minutes (`42`, `2.5`)
        minutes: f64,
        /// How many of its unit it held (files, seeds, days)
        #[arg(long)]
        units: Option<f64>,
        /// A note kept with it
        #[arg(long)]
        note: Option<String>,
    },
    /// How far the estimates would have been off, run by run, compared with a plain median
    Backtest {
        /// Read a summarised month's runs whole from its archive, where `over = "archive"` kept
        /// one
        #[arg(long)]
        archived: bool,
    },
    /// Rebuild the estimates' prefix tree from every run kept (it is otherwise kept up to
    /// date by itself); `lt model build` rebuilds the model of nearest neighbours
    Rebuild {
        /// Read a summarised month's runs whole from its archive, where `over = "archive"` kept
        /// one
        #[arg(long)]
        archived: bool,
    },
    /// The model of estimates: building it, what it holds, throwing it away
    Model {
        #[command(subcommand)]
        cmd: ModelCmd,
    },
    /// The record of runs: how large it is against its caps, and bringing it under them
    Log {
        #[command(subcommand)]
        cmd: LogCmd,
    },
    /// Fill the placeholders in files ({{now}}, {{estimate ci}}, ...), or `-` from standard input to output
    #[command(long_about = STAMP_LONG)]
    Stamp {
        /// Fill nothing: fail if any placeholder is left unfilled
        #[arg(long, conflicts_with = "command")]
        check: bool,
        /// With a command: print it as it would run, each argument quoted, and run nothing
        #[arg(long, requires = "command")]
        dry_run: bool,
        /// With a command: fill its standard input too
        #[arg(long, requires = "command")]
        stdin: bool,
        /// Fill lt's own placeholders and leave any other `{{word}}` as it is (another tool's
        /// template); ours still fail loudly, and with --check only ours count as left
        #[arg(long)]
        known: bool,
        /// Estimates from runs made at the background's priority (`lt run --background`),
        /// whose history is kept apart
        #[arg(long)]
        background: bool,
        /// Files filled in place (each whole or not at all), or `-`
        #[arg(required_unless_present = "command", value_name = "FILE")]
        files: Vec<String>,
        /// A command whose arguments are filled, each by itself, and then run (after --)
        #[arg(last = true, value_name = "COMMAND")]
        command: Vec<String>,
    },
    /// A tracker's issues and pull requests, read from a local copy and written through to it
    #[cfg(feature = "issues")]
    Issue {
        /// Which tracker (`[trackers.NAME]`): the default where not given
        #[arg(long, global = true, value_name = "NAME")]
        tracker: Option<String>,
        /// A write's outcome as one JSON object (`"sent": false` where it was queued),
        /// `pending` as JSON, and `view`'s item as the JSON the copy keeps (its times in UTC);
        /// `list` and `search` print text whatever it says
        #[arg(long, global = true)]
        json: bool,
        /// What a read shows of writes not yet sent, for this call ([requests] pending)
        #[arg(long, global = true, value_name = "MODE")]
        pending: Option<crate::requests::Pending>,
        #[command(subcommand)]
        cmd: IssueCmd,
    },
    /// A tracker's issues and pull requests (not in this build: it needs the `issues` feature)
    #[cfg(not(feature = "issues"))]
    Issue {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Shims: programs timed at every call, defined, grouped, switched, exported and imported
    Shims {
        #[command(subcommand)]
        cmd: ShimsCmd,
    },
    /// Write linear-time.toml in the working directory
    Init,
    /// Your own state for this checkout (its copies, shims and runs in flight), kept outside
    /// the project
    State {
        #[command(subcommand)]
        cmd: StateCmd,
    },
    /// Look at everything lt depends on from here, and say what is wrong and how to mend it
    #[command(
        after_help = "One line per check: ok, info, warn or fail, what was looked at, and where it is not well why it \
                            matters and the command or edit that mends it. It changes nothing.\n\n\
                            Exit status: 2 something that stops lt working; else 0, warnings and all (1 for \
                            warnings with --strict).\n\n\
                            `lt doctor --explain` lists every check; `lt doctor --explain ID` says what one looks at and \
                            every way it can fail, with the mend for each. `lt config --for -- CMD` says what would \
                            govern one command."
    )]
    Doctor {
        /// The slower checks too, and those that talk to a tracker
        #[arg(long)]
        all: bool,
        /// Only these checks (an id, or an area: `shims`, `trust`, `tracker`)
        #[arg(long, value_name = "ID", num_args = 1..)]
        only: Vec<String>,
        /// Not these checks
        #[arg(long, value_name = "ID", num_args = 1..)]
        skip: Vec<String>,
        /// Run nothing: what a check looks at and how it can fail (with no ID, every check)
        #[arg(long, value_name = "ID", num_args = 0..=1, default_missing_value = "")]
        explain: Option<String>,
        /// One JSON array, one object per finding (id, status, what, why, fix, file, line)
        #[arg(long)]
        json: bool,
        /// Nothing that talks to a tracker, even with --all
        #[arg(long)]
        offline: bool,
        /// As from this directory
        #[arg(long, value_name = "DIR")]
        at: Option<std::path::PathBuf>,
        /// A warning ends 1 (a problem ends 2 either way), for a script that wants advice to fail
        #[arg(long)]
        strict: bool,
    },
    /// The configuration in force, every key; `files`: the files it was read from; `--for -- CMD`:
    /// what would govern that command run here now
    #[command(
        args_conflicts_with_subcommands = true,
        after_help = "With --for, nothing is run or changed: it says how the command would be reached (the shim and the level \
                      it is defined at, timed or let through, the real program), what it would be kept as, its estimate, \
                      where it would queue and why (queue, class and the rule that matched, group and tier, limits, whether \
                      it would start now or wait and behind what), what it says, and what trust holds back. The answers \
                      are those a real run acts on. `lt config --for -- lt run [KIND] [flags] -- CMD` says what `lt run` \
                      would make of it. The machine's load is read now: a run a moment later may meet another."
    )]
    Config {
        /// Beside each key (or each setting, with --for), the file and line it came from
        #[arg(long)]
        origin: bool,
        /// What would govern the command after `--`, run here now
        #[arg(long = "for", requires = "command")]
        for_: bool,
        /// With --for: as from this directory
        #[arg(long, value_name = "DIR", requires = "for_")]
        at: Option<std::path::PathBuf>,
        /// With --for: one JSON object
        #[arg(long, requires = "for_")]
        json: bool,
        /// The command, after `--`
        #[arg(last = true, value_name = "CMD")]
        command: Vec<String>,
        #[command(subcommand)]
        cmd: Option<ConfigCmd>,
    },
    /// Trust a project's or a directory's linear-time.toml in full (what it runs and where it
    /// posts), after saying what that allows
    Allow {
        /// The directory whose linear-time.toml to allow (default: every level found here)
        dir: Option<std::path::PathBuf>,
        /// Without asking (where there is no terminal to ask at)
        #[arg(long)]
        yes: bool,
    },
    /// Stop trusting a linear-time.toml allowed before
    Deny {
        /// The directory whose linear-time.toml to deny (default: every level found here)
        dir: Option<std::path::PathBuf>,
    },
    /// A shell's completions for lt, printed
    Completions {
        /// The shell they are for
        #[arg(value_enum)]
        shell: clap_complete::Shell,
    },
}

#[cfg(feature = "issues")]
#[derive(Args, Clone, Default)]
#[allow(clippy::struct_excessive_bools)] // each is a command-line switch, as clap reads them
pub struct Filters {
    /// Open ones alone: what `list` shows unless `--closed` or `--all` is given (`search`
    /// looks at both unless told)
    #[arg(long, conflicts_with_all = ["closed", "all"])]
    pub open: bool,
    /// Closed (and merged) ones alone
    #[arg(long, conflicts_with = "all")]
    pub closed: bool,
    /// Open and closed alike
    #[arg(long)]
    pub all: bool,
    /// Issues alone
    #[arg(long, conflicts_with = "prs")]
    pub issues: bool,
    /// Pull requests alone
    #[arg(long)]
    pub prs: bool,
    /// Carrying a label that holds this text (may be repeated)
    #[arg(long, value_name = "TEXT")]
    pub label: Vec<String>,
    /// Carrying no label that holds this text (may be repeated)
    #[arg(long, value_name = "TEXT")]
    pub no_label: Vec<String>,
    /// In a milestone whose title holds this text
    #[arg(long, value_name = "TEXT")]
    pub milestone: Option<String>,
    /// Updated on or after this day (YYYY-MM-DD), in the project's zone
    #[arg(long, value_name = "DAY")]
    pub since: Option<String>,
    /// The first N, newest first
    #[arg(long, value_name = "N")]
    pub limit: Option<usize>,
}

#[cfg(feature = "issues")]
#[derive(Subcommand)]
pub enum IssueCmd {
    /// Where the tracker's copy is kept: in your own state for this checkout, never the project
    Path,
    /// An issue or pull request with every comment, from the copy (no call unless it is stale)
    View {
        /// Its key: a number (`412` or `#412`) or the tracker's own (`notes-3`)
        key: String,
        /// From the tracker itself, refreshing the copy on the way
        #[arg(long)]
        live: bool,
        /// Its times as the tracker stored them (UTC), not in the project's zone
        #[arg(long)]
        utc: bool,
    },
    /// The copy's issues and pull requests, a line each
    List {
        #[command(flatten)]
        filters: Filters,
    },
    /// Those of the copy holding every word (or matching /regex/), with the lines that matched
    Search {
        /// Words, each found anywhere without regard to case, or /regex/
        #[arg(required = true, value_name = "WORD")]
        words: Vec<String>,
        #[command(flatten)]
        filters: Filters,
        /// Search the title, the body or the comments alone
        #[arg(long = "in", value_parser = ["title", "body", "comments", "all"], default_value = "all")]
        within: String,
        /// Lines of context about each matching line
        #[arg(short = 'C', default_value_t = 0)]
        context: usize,
        /// Titles alone, no matching lines
        #[arg(long)]
        titles: bool,
        /// Search archived items' text too, where `[issues.archive] search = false` leaves it out
        #[arg(long)]
        archived: bool,
    },
    /// Post a comment (its placeholders filled as it goes)
    Comment {
        /// The item: a number (`412` or `#412`) or the tracker's own key
        key: String,
        /// The comment's file, or - for standard input (the file is rewritten with what was
        /// posted, once it is)
        body: String,
    },
    /// Open an issue (refused if an open issue has the title)
    Create {
        /// Its title
        title: String,
        /// The body's file, or - for standard input (its placeholders filled)
        body: String,
        /// A label to give it (may be repeated)
        #[arg(long)]
        label: Vec<String>,
        /// The milestone to put it in, by title
        #[arg(long)]
        milestone: Option<String>,
        /// Someone to assign it to, by login (may be repeated)
        #[arg(long)]
        assignee: Vec<String>,
    },
    /// Change an issue's or pull request's title, body, labels, assignees or milestone
    Edit {
        /// The item: a number or the tracker's own key
        key: String,
        /// A new title
        #[arg(long)]
        title: Option<String>,
        /// A new body from a file, or - for standard input (its placeholders filled)
        #[arg(long, value_name = "FILE")]
        body_file: Option<String>,
        /// A label to add (may be repeated)
        #[arg(long)]
        add_label: Vec<String>,
        /// A label to remove (may be repeated)
        #[arg(long)]
        remove_label: Vec<String>,
        /// Someone to assign, by login (may be repeated)
        #[arg(long)]
        add_assignee: Vec<String>,
        /// Someone to unassign (may be repeated)
        #[arg(long)]
        remove_assignee: Vec<String>,
        /// The milestone to put it in, by title
        #[arg(long)]
        milestone: Option<String>,
    },
    /// Add and remove labels: +name adds, -name removes
    Label {
        /// The item: a number or the tracker's own key
        key: String,
        /// `+name` to add a label, `-name` to remove one
        #[arg(
            required = true,
            allow_hyphen_values = true,
            value_name = "+LABEL|-LABEL"
        )]
        changes: Vec<String>,
    },
    /// Close an issue
    Close {
        /// The item: a number or the tracker's own key
        key: String,
        /// Why: done, or not to be done
        #[arg(value_parser = ["completed", "not planned"], default_value = "completed")]
        reason: String,
    },
    /// Link an issue as a sub-issue of another
    Sub {
        /// The parent, by number or key
        parent: String,
        /// The one that becomes its sub-issue
        child: String,
    },
    /// Refresh the copy of these issues or pull requests (a write does this by itself)
    Refresh {
        /// The items, by number or key
        #[arg(required = true, value_name = "KEY")]
        keys: Vec<String>,
    },
    /// What waits: writes not yet sent, in the order they will be, and refreshes not yet made
    Pending {
        /// Send what waits now
        #[arg(long)]
        send: bool,
        /// Take the write queued as N out, never to be sent (and, for a create, every write
        /// queued for its item goes with it: where the create was made, use --made)
        #[arg(long, value_name = "N", conflicts_with = "send")]
        drop: Option<u64>,
        /// The create queued as N was made, as KEY (you looked, and it is there): kept as sent,
        /// and the writes queued for it go to KEY
        #[arg(long, num_args = 2, value_names = ["N", "KEY"], conflicts_with_all = ["send", "drop", "resend"])]
        made: Option<Vec<String>>,
        /// Send these writes too, which may have been posted already (a failure that may have
        /// reached the tracker): only once you have looked and found they were not
        #[arg(long, value_name = "N", num_args = 1.., conflicts_with = "drop")]
        resend: Vec<u64>,
        /// With --resend: the tracker a write queued before lt kept which tracker each is for
        /// was meant for, as `lt issue pending` names it; it must be the one configured now
        #[arg(long, value_name = "TRACKER", requires = "resend")]
        to: Option<String>,
    },
    /// Query the copy by SQL, read-only: tables issues, comments, labels, assignees, links
    Sql {
        /// The query: SELECT, EXPLAIN or SHOW
        #[arg(required_unless_present_any = ["file", "schema", "view"])]
        query: Option<String>,
        /// Read the query from a file (- for standard input)
        #[arg(short = 'f', long, value_name = "FILE", conflicts_with = "query")]
        file: Option<String>,
        /// Every table and column, its type and what it is
        #[arg(long, conflicts_with_all = ["query", "file", "view"])]
        schema: bool,
        /// Run a query saved in the tracker's [trackers.NAME.views]
        #[arg(long, value_name = "NAME", conflicts_with_all = ["query", "file"])]
        view: Option<String>,
        /// How to write the rows
        #[arg(long, value_parser = ["table", "csv", "json", "ndjson"], default_value = "table")]
        format: String,
        /// Bring the copy up to date with the tracker first, however fresh it is
        #[arg(long, conflicts_with = "offline")]
        live: bool,
        /// Read the copy as it is, without bringing it up to date, however old
        #[arg(long)]
        offline: bool,
    },
    /// The index `lt issue sql` reads beside the copy ([trackers.NAME.index]): status, rebuild, drop
    Index {
        #[command(subcommand)]
        cmd: IndexCmd,
    },
    /// Bring the copy up to date with the tracker (the first sync makes it)
    Sync {
        /// Fetch every item again, not only what changed since the last
        #[arg(long)]
        full: bool,
    },
    /// The copy at a glance: its age, its items loose and archived, the archive's last check,
    /// and what waits to be sent or refreshed
    Status,
    /// Roll the copy's old items into its archive now, by the rules `[issues.archive]` gives
    /// (whatever `min_items` and `every` say): every reading command answers as before
    Archive {
        /// Say what would go, into which archive, and the bytes it frees; write nothing
        #[arg(long)]
        dry_run: bool,
    },
    /// Write archived items loose in the copy again (a write through lt does it by itself)
    Unarchive {
        /// Their keys
        #[arg(required = true)]
        keys: Vec<String>,
    },
    /// Where the copy's pages are exported (`pages = "DIR"`): the pages lt keeps there, and the
    /// files there that are not lt's
    Pages {
        /// Give the directory to lt to write its pages in, files of yours there or not (lt
        /// never writes over or removes a file it did not write)
        #[arg(long)]
        claim: bool,
    },
}

/// How a run waits its turn (`[queue]`): flags over its shim's keys over its group's.
#[derive(Args, Clone, Default)]
pub struct QueueFlags {
    /// Wait its turn: in whatever class matches (`--queue`), in this class (`--queue=heavy`),
    /// or in whatever class matches, starting beside a full class where the record says it
    /// ends sooner and slows no run going past the class's `max_slowdown` (`--queue=auto`)
    #[arg(long, num_args = 0..=1, require_equals = true, value_name = "CLASS", default_missing_value = "")]
    pub queue: Option<String>,
    /// Never wait, whatever the configuration says
    #[arg(long, conflicts_with = "queue")]
    pub no_queue: bool,
    /// Nothing else of its class beside it
    #[arg(long)]
    pub exclusive: bool,
    /// Wait at most this long (`30 min`, `2 h`; default `[queue] max_wait`, 2 h)
    #[arg(long, value_name = "DURATION")]
    pub max_wait: Option<String>,
    /// When the wait is over: run anyway (the default), or fail with exit status 75
    #[arg(long, value_enum)]
    pub then: Option<crate::queue::Then>,
    /// Its group, whose tiers give its priority (default: `LINEAR_TIME_GROUP`, then `[queue] group`)
    #[arg(long, value_name = "GROUP")]
    pub group: Option<String>,
}

impl QueueFlags {
    pub fn ask(&self) -> Result<crate::queue::Ask> {
        use crate::queue::{Ask, Sel};
        let max_wait = match &self.max_wait {
            None => None,
            Some(t) => Some(crate::queue::seconds(t).ok_or_else(|| {
                crate::error::Error(format!(
                    "--max-wait {t:?}: a number and a unit (\"30 min\", \"2 h\")"
                ))
            })?),
        };
        Ok(Ask {
            sel: if self.no_queue {
                Some(Sel::Off)
            } else {
                self.queue.as_ref().map(|c| {
                    if c.is_empty() {
                        Sel::Match
                    } else if c == "auto" {
                        Sel::Auto
                    } else {
                        Sel::Class(c.clone())
                    }
                })
            },
            exclusive: self.exclusive.then_some(true),
            max_wait,
            then: self.then,
            priority: None,
            group: self.group.clone(),
        })
    }
}

#[derive(Subcommand)]
pub enum QueueCmd {
    /// What is running and waiting in each queue, with its class, group and priority, and the
    /// machine's load per core and free disk (the default)
    Status,
    /// Wait until a run of this class could start, and run nothing: for a script that only
    /// wants to wait its turn
    Wait {
        /// The class (default: whatever matches nothing: `default`)
        class: Option<String>,
        #[command(flatten)]
        flags: QueueFlags,
    },
    /// Take waiting runs out of the queue: by default every one started by the shell that
    /// runs this. An agent whose commands each run in a shell of their own names its group
    /// (`--group "$LINEAR_TIME_GROUP"`, where the group is its own) or `--pid`. Each run
    /// taken out exits with status 79 and runs nothing; a run already going is left alone
    Leave {
        /// Only the waiting `lt` with this process id (`lt queue` shows it)
        #[arg(long, conflicts_with_all = ["session", "group"])]
        pid: Option<u32>,
        /// Every waiting run of this terminal session, whoever started it
        #[arg(long, conflicts_with = "group")]
        session: bool,
        /// Every waiting run of this group that runs as you
        #[arg(long, value_name = "GROUP")]
        group: Option<String>,
    },
    /// Hold a run for later, to be started inside a window (`[queue.windows.NAME]`): says its
    /// number and the window's plan, with each held run's estimate and what will not fit
    Hold {
        /// The window (needed where more than one is set)
        #[arg(long, value_name = "NAME")]
        window: Option<String>,
        /// What the run is for, for whoever reads it later
        #[arg(long = "for", value_name = "TEXT")]
        for_: String,
        /// Who asked for it (any name the project gives meaning to)
        #[arg(long, value_name = "NAME")]
        asker: Option<String>,
        /// Notes for whoever starts or reads it later: the file is kept whole with it (UTF-8
        /// text, at most 256 KiB), never changed after, and shown only by `lt queue notes N`
        #[arg(long, value_name = "FILE")]
        notes: Option<std::path::PathBuf>,
        /// A kind, as given to `lt run`
        kind: String,
        /// The command and its arguments, after `--`
        #[arg(last = true, required = true)]
        command: Vec<String>,
    },
    /// What is held for each window (or the one named by --window), with the plan: each run's
    /// estimate, when it would start and end if the window opens on time, and the warnings
    Held {
        /// One window alone
        #[arg(long, value_name = "NAME")]
        window: Option<String>,
        /// Remove the directory of half-written run N (no run.json, older than an hour), as
        /// `lt doctor` names it
        #[arg(long, value_name = "N", conflicts_with = "window")]
        remove_half: Option<String>,
    },
    /// One held run whole: what it runs, where, what for, and what has happened to it
    Show {
        /// Its number (`3` or `#3`, as `lt queue held` shows it)
        id: String,
    },
    /// Take a held run out before it runs; with --running, stop one that is going
    Cancel {
        /// Its number (`3` or `#3`)
        id: String,
        /// Who cancels it, kept with it
        #[arg(long, value_name = "NAME")]
        by: Option<String>,
        /// Set aside a run this lt cannot read whole (a later lt's): it no longer counts as held
        #[arg(long, conflicts_with = "running")]
        force: bool,
        /// Stop a held run that is going, as a stop of `lt run` stops one: TERM to its starter,
        /// which passes it on to the command (its group, where it has one of its own) and sweeps
        /// what is left once it has ended. Exits 1 where something of it may still run. One being
        /// started (claimed, its command not begun) is stopped before its command: taken out of
        /// the queue, nothing signalled, and `lt queue retry` holds it again
        #[arg(long)]
        running: bool,
    },
    /// Hold a run that ended (or was stopped) again, for its window's next drain: at most
    /// `[queue.held] max_retries` times (1 unless set)
    Retry {
        /// Its number (`3` or `#3`)
        id: String,
        /// Who asks, kept with it
        #[arg(long, value_name = "NAME")]
        by: Option<String>,
    },
    /// Start the window's held runs now, in their order, `at_once` at a time, if it is open
    /// (else say when it opens): each as `lt run` runs one, its output kept for `lt queue log`
    Drain {
        /// One window alone
        #[arg(long, value_name = "NAME")]
        window: Option<String>,
        /// Go on waiting, one a user: start each checkout's drain as its window opens, whatever
        /// is held meanwhile (what a login item runs); stop it to end it
        #[arg(long, conflicts_with = "window")]
        wait: bool,
        /// With --wait: where another waiter is going, stand by and take over when it ends,
        /// rather than end (what the printed unit runs)
        #[arg(long, requires = "wait")]
        stand_by: bool,
        /// Print a unit that keeps `--wait` going for you (launchd or systemd); it installs
        /// nothing, and says where it goes and what loads it
        #[arg(long, value_name = "launchd|systemd", conflicts_with_all = ["window", "wait"])]
        print_unit: Option<String>,
        /// This checkout as a drain would see it now, as JSON: what the waiter asks
        #[arg(long, hide = true, conflicts_with_all = ["window", "wait", "print_unit"])]
        look: bool,
    },
    /// A held run's notes, whole, as they were given when it was held
    Notes {
        /// Its number (`3` or `#3`)
        #[arg(required_unless_present = "template")]
        id: Option<String>,
        /// The project's template for notes (`[queue.held] notes_template`), to start from
        #[arg(long, conflicts_with = "id")]
        template: bool,
    },
    /// A held run's output, as its drain kept it: its last attempt's, unless asked
    Log {
        /// Its number (`3` or `#3`)
        id: String,
        /// This attempt's output (from 1)
        #[arg(long, value_name = "K")]
        attempt: Option<u64>,
        /// Every attempt's output, each headed by its number
        #[arg(long, conflicts_with = "attempt")]
        all: bool,
    },
    /// Keep the watcher's account of a held run that is over (FILE: UTF-8 text, at most
    /// 256 KiB; one a run, replaced whole by a later one), or, with no FILE, print the one kept
    Report {
        /// Its number (`3` or `#3`)
        id: String,
        /// The account, kept whole with the run and readable by you alone
        file: Option<std::path::PathBuf>,
        /// Who reports, kept with it
        #[arg(long, value_name = "NAME", requires = "file")]
        by: Option<String>,
    },
    /// The held runs an asker asked for, and how each stands: held, going, or over (with its
    /// exit, how long it took against its estimate, and its report's first lines)
    Mine {
        /// Only those that are over and not yet acknowledged (`lt queue ack N`)
        #[arg(long)]
        unseen: bool,
        /// Who asks (else `LINEAR_TIME_ASKER`; one or the other is needed)
        #[arg(long, value_name = "NAME")]
        asker: Option<String>,
    },
    /// Mark a held run that is over as read: it leaves `mine --unseen` until a retry of it is over
    Ack {
        /// Its number (`3` or `#3`)
        id: String,
        /// Who acknowledges it, kept with it
        #[arg(long, value_name = "NAME")]
        by: Option<String>,
    },
    /// One opening of a window: each run started in it, what was left and why, and what is
    /// still held (by default the latest opening whose `until` has passed)
    Summary {
        /// The window (needed where more than one is set)
        #[arg(long, value_name = "NAME")]
        window: Option<String>,
        /// The opening that opens on this date (YYYY-MM-DD, in the project's zone)
        #[arg(long, value_name = "DATE")]
        on: Option<String>,
    },
}

#[derive(Subcommand)]
pub enum ModelCmd {
    /// Build it now from the whole record (it is otherwise rebuilt when due and quick enough):
    /// the project's, or the user's or a directory's. Exits 2 where too few runs ended well
    /// to build one (`[timer.model] min_runs`)
    Build {
        #[command(flatten)]
        level: LevelArgs,
    },
    /// When each was built, from how many runs, its size and weights, and each family's
    /// method: every model asked for here, or one
    Status {
        #[command(flatten)]
        level: LevelArgs,
    },
    /// Throw one away: estimates come from the prefix tree until it is built again
    Drop {
        #[command(flatten)]
        level: LevelArgs,
    },
}

/// `--background` and `--no-background`: a run at the background's priority, or not, over
/// what its shim or queue's class says.
#[derive(Args, Clone, Default)]
pub struct BackgroundFlags {
    /// At the background's priority, yielding to everything else (macOS's background class;
    /// nice 19 and idle I/O on Linux); its history is kept apart from the usual runs'
    #[arg(long, conflicts_with = "no_background")]
    pub background: bool,
    /// At the usual priority, whatever its shim or queue's class says
    #[arg(long)]
    pub no_background: bool,
}

impl BackgroundFlags {
    pub fn ask(&self) -> Option<bool> {
        if self.background {
            Some(true)
        } else if self.no_background {
            Some(false)
        } else {
            None
        }
    }
}

#[derive(Subcommand)]
pub enum LogCmd {
    /// Its files, runs and size, the caps, and whether it is over one
    Status {
        #[command(flatten)]
        level: LevelArgs,
    },
    /// Summarise (or drop, as `over` says) the oldest months until it is under its caps
    Compact {
        #[command(flatten)]
        level: LevelArgs,
    },
    /// Close the runs started here and gone before their end was kept (an lt killed, a machine
    /// stopped, an older lt's short calls): never one of another machine, one whose lt is
    /// there, or one whose command left processes running
    CloseGone {
        /// Only those begun more than this many days ago
        #[arg(long, value_name = "DAYS", default_value_t = 1.0)]
        older: f64,
        /// Say what would be closed, and close nothing
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Subcommand)]
pub enum StateCmd {
    /// Where this checkout's state is kept
    Path,
    /// What of the old layout (a project's .linear-time/issues or shims) is here
    OldLayout {
        /// You have looked: not said at a run again (lt doctor still names it)
        #[arg(long)]
        seen: bool,
    },
    /// Every state of this user: its directory, whether its checkout is here, gone, not
    /// mounted now or replaced, its root, the writes waiting in it and its identity
    List,
    /// Remove a state of this user and its caches, by its full path as `lt state list` gives it
    Remove {
        /// The directory, as lt named it
        dir: std::path::PathBuf,
        /// Remove it even where writes wait in it, or its checkout is here and uses it
        #[arg(long)]
        force: bool,
    },
    /// Take the state a checkout of this repository left where its root was (it moved, was
    /// renamed, or was set aside when another checkout was found there) for this one: shows
    /// what it holds, and takes it only with --yes
    Adopt {
        /// The directory, as lt named it
        dir: std::path::PathBuf,
        /// Take it, having seen what it holds
        #[arg(long)]
        yes: bool,
    },
}

#[cfg(feature = "issues")]
#[derive(Subcommand)]
pub enum IndexCmd {
    /// What exists, its size beside the JSON's, how fresh, and what the configuration asks for
    Status,
    /// Build it again whole from the JSON (for a hand edit that kept a file's size and time)
    Rebuild,
    /// Throw it away: nothing is lost, the next query or sync builds it again
    Drop,
}

/// A shim's options, for `lt shims add`.
#[derive(Args, Clone, Default)]
#[allow(clippy::struct_excessive_bools)] // each is a command-line switch, as clap reads them
pub struct ShimOpts {
    /// Its group, for switching and exporting several at once
    #[arg(long)]
    pub group: Option<String>,
    /// Timed only when the first argument is one of these (comma-separated)
    #[arg(long, value_delimiter = ',', value_name = "ARG,...")]
    pub only: Vec<String>,
    /// Untimed when an argument is this, or matches it written /regex/ (may be repeated)
    #[arg(long, allow_hyphen_values = true, value_name = "ARG")]
    pub skip: Vec<String>,
    /// Kept as this kind: {0} the name, {1} to {9} the arguments (`cargo-{1}`)
    #[arg(long, value_name = "TEMPLATE")]
    pub kind: Option<String>,
    /// What it says on standard error: before (estimate), after (took), both, or none (the
    /// default: some tools read their child's error output)
    #[arg(long, value_enum)]
    pub say: Option<crate::shims::Say>,
    /// A link to a small script (readable; the default) or to lt itself (no shell started)
    #[arg(long, value_enum)]
    pub style: Option<crate::shims::Style>,
    /// The real program's absolute path (default: the next of its name on PATH)
    #[arg(long, value_name = "PATH")]
    pub real: Option<String>,
    /// A call shorter than this is not kept, where it names no kind (default: `[timer]
    /// min_seconds`, 12)
    #[arg(long, value_name = "SECONDS")]
    pub min_seconds: Option<f64>,
    /// Untimed when standard output is not a terminal
    #[arg(long)]
    pub tty_only: bool,
    /// Its runs at the background's priority (`--background`) or the usual one
    /// (`--no-background`), over their queue's class
    #[command(flatten)]
    pub background: BackgroundFlags,
    /// Inside a timed run already: keep it (as a child; the default) or pass it through untimed
    #[arg(long, value_enum)]
    pub nested: Option<crate::shims::Nested>,
    /// Fill placeholders in its arguments: off (the default), known (ours alone; another tool's
    /// braces left), strict. Waits for `lt allow` at a project's level
    #[arg(long, value_enum)]
    pub stamp: Option<crate::shims::StampMode>,
    /// Defined switched off
    #[arg(long)]
    pub disabled: bool,
    /// Its runs wait their turn: in whatever class matches (`--queue`), in this class
    /// (`--queue=heavy`), or decided by auto (`--queue=auto`). Exempting or `auto` waits for
    /// `lt allow` at a project's level
    #[arg(long, num_args = 0..=1, require_equals = true, value_name = "CLASS", default_missing_value = "")]
    pub queue: Option<String>,
    /// Its runs never wait, whatever the classes say (`queue = false`)
    #[arg(long, conflicts_with = "queue")]
    pub no_queue: bool,
    /// Nothing else of its class beside its runs
    #[arg(long)]
    pub exclusive: bool,
    /// Its runs wait at most this long (`30 min`, `2 h`)
    #[arg(long, value_name = "DURATION")]
    pub max_wait: Option<String>,
    /// When the wait is over: run anyway, or fail with exit status 75
    #[arg(long, value_enum)]
    pub then: Option<crate::queue::Then>,
    /// Its runs' priority among waiters (its group's tiers give one otherwise); above 0 waits
    /// for `lt allow` at a project's level
    #[arg(long, allow_negative_numbers = true)]
    pub priority: Option<i32>,
    /// Its runs go now, whatever their class's `defer` says (`defer = false`). Waits for `lt
    /// allow` at a project's level
    #[arg(long)]
    pub no_defer: bool,
}

impl ShimOpts {
    pub(super) fn shim(&self, runs: Vec<String>) -> Result<crate::shims::Shim> {
        let mut d = crate::shims::Shim::named("x");
        d.group.clone_from(&self.group);
        d.only.clone_from(&self.only);
        d.skip.clone_from(&self.skip);
        d.kind.clone_from(&self.kind);
        d.say = self.say.unwrap_or_default();
        d.style = self.style.unwrap_or_default();
        if let Some(r) = &self.real {
            d.real.clone_from(r);
        }
        d.min_seconds = self.min_seconds;
        d.tty_only = self.tty_only;
        d.background = self.background.ask();
        d.nested = self.nested.unwrap_or_default();
        d.enabled = !self.disabled;
        d.defer = !self.no_defer;
        d.stamp = self.stamp.unwrap_or_default();
        d.runs = runs;
        d.queue = if self.no_queue {
            Some(crate::shims::QueueKey::On(false))
        } else {
            self.queue.as_ref().map(|q| {
                if q.is_empty() {
                    crate::shims::QueueKey::On(true)
                } else {
                    crate::shims::QueueKey::Class(q.clone())
                }
            })
        };
        d.exclusive = self.exclusive.then_some(true);
        if let Some(t) = &self.max_wait
            && crate::queue::seconds(t).is_none()
        {
            crate::bail!("--max-wait {t:?}: a number and a unit (\"30 min\", \"2 h\")");
        }
        d.max_wait.clone_from(&self.max_wait);
        d.then = self.then;
        d.priority = self.priority;
        Ok(d)
    }
}

/// Which level a command acts on: the shims' file it writes, the model or the record it reads.
#[derive(Args, Clone, Default)]
pub struct LevelArgs {
    /// The user's level: for every project
    #[arg(long, conflicts_with_all = ["project", "at"])]
    pub user: bool,
    /// The project's level (the default inside one)
    #[arg(long, conflicts_with = "at")]
    pub project: bool,
    /// The level of this directory (it holds a linear-time.toml)
    #[arg(long = "at", value_name = "DIR")]
    pub at: Option<std::path::PathBuf>,
}

impl LevelArgs {
    pub(super) fn at(&self) -> crate::shims::At {
        self.name_the_place();
        match (&self.at, self.user) {
            (Some(d), _) => crate::shims::At::Dir(d.clone()),
            (None, true) => crate::shims::At::User,
            (None, false) => crate::shims::At::Project,
        }
    }

    pub(super) fn pick(&self) -> crate::timer::Pick {
        use crate::timer::Pick;
        self.name_the_place();
        match (&self.at, self.user, self.project) {
            (Some(d), _, _) => Pick::At(d.clone()),
            (None, true, _) => Pick::User,
            (None, false, true) => Pick::Project,
            _ => Pick::Default,
        }
    }

    pub(super) fn given(&self) -> bool {
        self.user || self.project || self.at.is_some()
    }

    /// A directory given with `--at` is one the person named: lt may write there.
    fn name_the_place(&self) {
        if let Some(d) = &self.at {
            crate::fsutil::named(d, true);
        }
    }
}

/// Which shims a switch names.
#[derive(Args, Clone)]
pub struct Which {
    /// The shims, by name
    pub names: Vec<String>,
    /// Every shim of this group (enable and disable switch the group itself)
    #[arg(long, conflicts_with = "names")]
    pub group: Option<String>,
    /// Every shim
    #[arg(long, conflicts_with_all = ["names", "group"])]
    pub all: bool,
}

#[derive(Subcommand)]
pub enum ConfigCmd {
    /// The levels found, in order, which is the project's, and which are allowed
    Files,
}

#[derive(Subcommand)]
pub enum ShimsCmd {
    /// Define shims: one or many with the same options, a new name for a longer command
    /// (`lt shims add ci --kind ci -- make -j4 ci`), or a batch from a file (--from)
    Add {
        /// The programs (or new names) to define, each with the options given
        names: Vec<String>,
        #[command(flatten)]
        level: LevelArgs,
        // Boxed: the options are most of the enum's size.
        #[command(flatten)]
        opts: Box<ShimOpts>,
        /// Definitions from a file of `[shims.NAME]` tables, as `lt shims export` writes
        #[arg(long, value_name = "FILE", conflicts_with = "names")]
        from: Option<std::path::PathBuf>,
        /// The longer command this name stands for, after --
        #[arg(last = true, value_name = "COMMAND")]
        runs: Vec<String>,
    },
    /// Remove definitions from one level's file, by name or --group
    Remove {
        /// The shims, by name
        names: Vec<String>,
        /// Every shim of this group
        #[arg(long, conflicts_with = "names")]
        group: Option<String>,
        #[command(flatten)]
        level: LevelArgs,
    },
    /// Switch shims on: by name, --group or --all (read at each run: no install needed)
    Enable {
        #[command(flatten)]
        which: Which,
        #[command(flatten)]
        level: LevelArgs,
    },
    /// Switch shims off, so their programs run untimed (`LINEAR_TIME_SHIMS=off`: all, one shell)
    Disable {
        #[command(flatten)]
        which: Which,
        #[command(flatten)]
        level: LevelArgs,
    },
    /// Write the files the definitions ask for, remove lt's that none asks for, say what to put on PATH
    Install {
        /// In the user's own directory, for every project
        #[arg(long, conflicts_with = "dir")]
        user: bool,
        /// In this directory
        #[arg(long, value_name = "DIR")]
        dir: Option<std::path::PathBuf>,
    },
    /// Remove every file lt wrote in the shims' directory, and nothing else
    Uninstall {
        /// From the user's own directory
        #[arg(long, conflicts_with = "dir")]
        user: bool,
        /// From this directory
        #[arg(long, value_name = "DIR")]
        dir: Option<std::path::PathBuf>,
    },
    /// Each shim: its group, whether installed and on, and the real program it runs
    List,
    /// As list, and what is wrong: the directory not first on PATH, no real program, a stranger's file
    Status,
    /// Each group with its shims, and whether it is on
    Groups,
    /// The definitions as a file of their own, to keep in a repository or pass round
    Export {
        /// This group's definitions alone
        #[arg(long)]
        group: Option<String>,
        /// One level's definitions (default: what applies here, every level combined)
        #[command(flatten)]
        level: LevelArgs,
        /// Write to this file (default: standard output)
        #[arg(short = 'o', long, value_name = "FILE")]
        output: Option<std::path::PathBuf>,
    },
    /// Definitions from a file: checked whole, what would change said, then made
    Import {
        /// A file of `[shims.NAME]` tables, as `lt shims export` writes (or one of
        /// `examples/shims/` in linear-time's repository)
        file: std::path::PathBuf,
        /// Add new and change those of the same name (the default)
        #[arg(long, conflicts_with = "replace")]
        merge: bool,
        /// Make the definitions (or --group's) exactly the file's: those not in it are removed
        #[arg(long)]
        replace: bool,
        /// Put every imported shim in this group (and with --replace, replace this group alone)
        #[arg(long)]
        group: Option<String>,
        /// Say what would change, and change nothing
        #[arg(long)]
        dry_run: bool,
        #[command(flatten)]
        level: LevelArgs,
    },
    /// The directory the shims are installed in (this checkout's, or with --user yours)
    Path {
        /// The user's directory, which serves every project
        #[arg(long)]
        user: bool,
    },
    /// The line that puts the shims first on PATH, for a shell: `eval "$(lt shims env)"`
    Env {
        /// The user's directory, which serves every project
        #[arg(long)]
        user: bool,
    },
}
