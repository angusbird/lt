// SPDX-License-Identifier: MIT OR Apache-2.0
//! `lt issue sql`: the copy queried by SQL, through DataFusion (the `sql` feature).
//!
//! The tables are read from the index beside the copy (`index.rs`, on by default with
//! `level = "tables"`), which each query checks against every item's JSON by size, time and
//! SHA-256 and builds again where it differs, so it is never staler than the copy; with
//! `level = "none"` they are built in memory from the copy's models at each query, on one
//! thread. The queries are read-only:
//! DataFusion's SQL options refuse every DDL statement (`CREATE EXTERNAL TABLE` above all), every
//! DML statement (`COPY`, `INSERT`) and every other statement (`SET`, transactions), so a query
//! can read the tables and nothing else: no file, no network. `SELECT`, `EXPLAIN` and `SHOW`
//! are what it takes. Bodies and comments are data in a column: never run, never stamped.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use super::copy;
use super::model::Item;
use crate::bail;
use crate::error::{Error, Result};
use datafusion::arrow::array::{
    Array, ArrayRef, BooleanBuilder, ListBuilder, RecordBatch, StringBuilder,
    TimestampMicrosecondBuilder, UInt64Builder,
};
use datafusion::arrow::datatypes::{DataType, Field, Schema, TimeUnit};
use datafusion::catalog::TableProvider;
use datafusion::datasource::MemTable;
use datafusion::execution::context::{SQLOptions, SessionConfig, SessionContext};

/// The output formats.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Format {
    Table,
    Csv,
    Json,
    Ndjson,
}

/// One column: its name, type, and one line of what it is.
struct Col(&'static str, DataType, &'static str);

fn utc() -> DataType {
    DataType::Timestamp(TimeUnit::Microsecond, Some("UTC".into()))
}

fn list() -> DataType {
    DataType::List(Arc::new(Field::new("item", DataType::Utf8, true)))
}

#[expect(
    clippy::too_many_lines,
    reason = "the tables' columns as one list, which is the schema `lt issue sql` documents"
)]
fn tables() -> Vec<(&'static str, &'static str, Vec<Col>)> {
    use DataType::{UInt64, Utf8};
    vec![
        (
            "issues",
            "one row per item: an issue, a pull request, a ticket",
            vec![
                Col("key", Utf8, "its key in the tracker: 412, PROJ-12, notes-3"),
                Col(
                    "number",
                    UInt64,
                    "its number, where the tracker numbers its items",
                ),
                Col("tracker", Utf8, "the tracker's name ([trackers.NAME])"),
                Col(
                    "kind",
                    Utf8,
                    "issue, pull request, or the tracker's own word",
                ),
                Col("title", Utf8, "its title"),
                Col("state", Utf8, "open or closed"),
                Col(
                    "native_state",
                    Utf8,
                    "the tracker's word: merged, draft, closed (not planned)",
                ),
                Col("author", Utf8, "who opened it"),
                Col("created_at", utc(), "when it was opened (UTC)"),
                Col("updated_at", utc(), "when it last changed (UTC)"),
                Col("closed_at", utc(), "when it was closed (UTC)"),
                Col("milestone", Utf8, "its milestone's title"),
                Col(
                    "labels",
                    list(),
                    "its labels (a list: 'bug' = ANY(labels), or the labels table)",
                ),
                Col("assignees", list(), "who it is assigned to (a list)"),
                Col("comments", UInt64, "how many comments it has"),
                Col("parent", Utf8, "the key of the item it is a sub-item of"),
                Col("body", Utf8, "its body, as written"),
                Col("url", Utf8, "its address, where it has one"),
                Col(
                    "extra",
                    Utf8,
                    "what else the tracker said, as JSON text (a pull request's branches, merge time)",
                ),
                Col(
                    "pending",
                    DataType::Boolean,
                    "whether it rests on a write not yet sent (lt issue pending)",
                ),
            ],
        ),
        (
            "comments",
            "one row a comment, review, review comment or commit",
            vec![
                Col("key", Utf8, "the item it is on"),
                Col("number", UInt64, "that item's number"),
                Col("id", Utf8, "its id in the tracker"),
                Col("kind", Utf8, "comment, review, review comment, commit"),
                Col("author", Utf8, "who wrote it"),
                Col("created_at", utc(), "when it was written (UTC)"),
                Col("updated_at", utc(), "when it was last edited (UTC)"),
                Col("body", Utf8, "what it says"),
                Col(
                    "note",
                    Utf8,
                    "what the tracker says of it: approved, on a file's line",
                ),
                Col("url", Utf8, "its address"),
                Col(
                    "pending",
                    DataType::Boolean,
                    "whether it is a write not yet sent (lt issue pending)",
                ),
            ],
        ),
        (
            "labels",
            "one row a label on an item: issues.labels unnested",
            vec![
                Col("key", Utf8, "the item"),
                Col("number", UInt64, "its number"),
                Col("label", Utf8, "the label"),
            ],
        ),
        (
            "assignees",
            "one row an assignee of an item: issues.assignees unnested",
            vec![
                Col("key", Utf8, "the item"),
                Col("number", UInt64, "its number"),
                Col("assignee", Utf8, "who"),
            ],
        ),
        (
            "links",
            "one row a relation between two items of the tracker",
            vec![
                Col(
                    "from_key",
                    Utf8,
                    "the parent, the one that mentions, the one that closes",
                ),
                Col(
                    "to_key",
                    Utf8,
                    "the sub-item, the one mentioned, the one closed",
                ),
                Col("kind", Utf8, "sub-item, mentions or closes"),
            ],
        ),
    ]
}

/// `terms`, kept with `[trackers.NAME.index] level = "tables+text"`.
fn terms_table() -> (&'static str, &'static str, Vec<Col>) {
    (
        "terms",
        "one row a word of an item's text (with index level = \"tables+text\")",
        vec![
            Col("key", DataType::Utf8, "the item"),
            Col("number", DataType::UInt64, "its number"),
            Col("field", DataType::Utf8, "title, body or comments"),
            Col("term", DataType::Utf8, "the word, in lower case"),
        ],
    )
}

/// A table's schema, by its name.
pub(crate) fn schema_of(name: &str) -> Option<Arc<Schema>> {
    tables()
        .into_iter()
        .chain([terms_table()])
        .find(|(n, ..)| *n == name)
        .map(|(_, _, cols)| {
            Arc::new(Schema::new(
                cols.iter()
                    .map(|Col(n, t, _)| Field::new(*n, t.clone(), true))
                    .collect::<Vec<_>>(),
            ))
        })
}

/// `terms` for these items: each distinct word (letters and digits, two or more) of each
/// field named, in lower case.
fn terms_items(items: &[&Item], fields: &[String]) -> Result<RecordBatch> {
    let (mut key, mut num, mut field, mut term) = (
        StringBuilder::new(),
        UInt64Builder::new(),
        StringBuilder::new(),
        StringBuilder::new(),
    );
    for item in items {
        for f in fields {
            let texts: Vec<&str> = match f.as_str() {
                "title" => vec![item.title.as_str()],
                "body" => vec![item.body.as_str()],
                _ => item.comments.iter().map(|c| c.body.as_str()).collect(),
            };
            let mut words = BTreeSet::new();
            for t in &texts {
                for w in t.split(|c: char| !c.is_alphanumeric()) {
                    if w.chars().count() >= 2 {
                        words.insert(w.to_lowercase());
                    }
                }
            }
            for w in words {
                key.append_value(&item.key);
                num.append_option(item.number);
                field.append_value(f);
                term.append_value(w);
            }
        }
    }
    batch(
        &terms_table().2,
        vec![
            Arc::new(key.finish()),
            Arc::new(num.finish()),
            Arc::new(field.finish()),
            Arc::new(term.finish()),
        ],
    )
}

/// `--schema`: every table and column, its type and what it is.
pub fn schema_text() -> String {
    let mut out = vec![
        "Times are timestamps in UTC; to read one in another zone, e.g.".to_string(),
        "  SELECT updated_at AT TIME ZONE 'Europe/Paris' FROM issues".to_string(),
        String::new(),
    ];
    for (name, what, cols) in tables().into_iter().chain([terms_table()]) {
        out.push(format!("{name}: {what}"));
        for Col(c, t, w) in cols {
            let ty = match t {
                DataType::UInt64 => "integer".to_string(),
                DataType::Utf8 => "text".to_string(),
                DataType::Boolean => "boolean".to_string(),
                DataType::Timestamp(..) => "timestamp (UTC)".to_string(),
                DataType::List(_) => "list of text".to_string(),
                other => other.to_string(),
            };
            out.push(format!("  {c:<13} {ty:<16} {w}"));
        }
        out.push(String::new());
    }
    out.join("\n")
}

fn micros(t: Option<&str>) -> Option<i64> {
    t.and_then(|t| t.parse::<jiff::Timestamp>().ok())
        .map(jiff::Timestamp::as_microsecond)
}

#[derive(Default)]
struct Builders {
    // issues
    key: StringBuilder,
    number: UInt64Builder,
    tracker: StringBuilder,
    kind: StringBuilder,
    title: StringBuilder,
    state: StringBuilder,
    native: StringBuilder,
    author: StringBuilder,
    created: TimestampMicrosecondBuilder,
    updated: TimestampMicrosecondBuilder,
    closed: TimestampMicrosecondBuilder,
    milestone: StringBuilder,
    labels: ListBuilder<StringBuilder>,
    assignees: ListBuilder<StringBuilder>,
    comments: UInt64Builder,
    parent: StringBuilder,
    body: StringBuilder,
    url: StringBuilder,
    extra: StringBuilder,
    pending: BooleanBuilder,
    // comments
    c_key: StringBuilder,
    c_number: UInt64Builder,
    c_id: StringBuilder,
    c_kind: StringBuilder,
    c_author: StringBuilder,
    c_created: TimestampMicrosecondBuilder,
    c_updated: TimestampMicrosecondBuilder,
    c_body: StringBuilder,
    c_note: StringBuilder,
    c_url: StringBuilder,
    c_pending: BooleanBuilder,
    // labels, assignees, links
    l_key: StringBuilder,
    l_number: UInt64Builder,
    l_label: StringBuilder,
    a_key: StringBuilder,
    a_number: UInt64Builder,
    a_who: StringBuilder,
    links: BTreeSet<(String, String, &'static str)>,
}

impl Builders {
    fn item(&mut self, item: &Item, tracker: &str) {
        let k = item.key.as_str();
        self.key.append_value(k);
        self.number.append_option(item.number);
        self.tracker.append_value(tracker);
        self.kind.append_value(&item.kind);
        self.title.append_value(&item.title);
        self.state.append_value(&item.state);
        self.native.append_value(&item.native_state);
        self.author.append_option(item.author.as_deref());
        self.created
            .append_option(micros(item.created_at.as_deref()));
        self.updated.append_option(micros(Some(&item.updated_at)));
        self.closed.append_option(micros(item.closed_at.as_deref()));
        self.milestone.append_option(item.milestone.as_deref());
        for l in &item.labels {
            self.labels.values().append_value(l);
            self.l_key.append_value(k);
            self.l_number.append_option(item.number);
            self.l_label.append_value(l);
        }
        self.labels.append(true);
        for a in &item.assignees {
            self.assignees.values().append_value(a);
            self.a_key.append_value(k);
            self.a_number.append_option(item.number);
            self.a_who.append_value(a);
        }
        self.assignees.append(true);
        self.comments
            .append_value(item.comments.iter().filter(|c| c.kind == "comment").count() as u64);
        self.parent.append_option(item.parent.as_deref());
        self.body.append_value(&item.body);
        self.url.append_option(item.url.as_deref());
        self.extra
            .append_option((!item.extra.is_null()).then(|| item.extra.to_string()));
        self.pending
            .append_value(crate::issues::outbox::is_pending(item));
        for c in &item.comments {
            self.c_key.append_value(k);
            self.c_number.append_option(item.number);
            self.c_id.append_option(c.id.as_deref());
            self.c_kind.append_value(&c.kind);
            self.c_author.append_option(c.author.as_deref());
            self.c_created
                .append_option(micros(c.created_at.as_deref()));
            self.c_updated
                .append_option(micros(c.updated_at.as_deref()));
            self.c_body.append_value(&c.body);
            self.c_note.append_option(c.note.as_deref());
            self.c_url.append_option(c.url.as_deref());
            self.c_pending
                .append_value(crate::issues::outbox::is_pending_comment(c));
        }
        // Relations, each kept once whichever end it was seen from.
        if let Some(p) = &item.parent {
            self.links.insert((p.clone(), k.to_string(), "sub-item"));
        }
        for l in item
            .links
            .iter()
            .filter(|l| !l.key.is_empty() && l.key != k)
        {
            let row = match l.kind.as_str() {
                "sub-item" => (k.to_string(), l.key.clone(), "sub-item"),
                "closes" => (k.to_string(), l.key.clone(), "closes"),
                "closed by" => (l.key.clone(), k.to_string(), "closes"),
                "mentioned in" => (l.key.clone(), k.to_string(), "mentions"),
                _ => continue,
            };
            self.links.insert(row);
        }
    }
}

fn batch(cols: &[Col], arrays: Vec<ArrayRef>) -> Result<RecordBatch> {
    let fields: Vec<Field> = cols
        .iter()
        .map(|Col(n, t, _)| Field::new(*n, t.clone(), true))
        .collect();
    RecordBatch::try_new(Arc::new(Schema::new(fields)), arrays)
        .map_err(|e| Error(format!("building a table: {e}")))
}

/// Every item's model in the copy, in the listing order (those whose keys are given, where
/// they are).
pub(crate) fn read_items(dir: &Path, keys: Option<&[String]>) -> Result<Vec<Item>> {
    match keys {
        None => copy::items(dir),
        Some(ks) => ks.iter().map(|k| copy::read_item(dir, k)).collect(),
    }
}

/// Every table, built from the copy's models.
fn build(dir: &Path, tracker: &str) -> Result<Vec<(&'static str, RecordBatch)>> {
    let items = read_items(dir, None)?;
    build_items(items.iter(), tracker, None)
}

/// The tables of these items, in the order given, and `terms` of the fields named where
/// they are.
#[expect(
    clippy::too_many_lines,
    reason = "one column a line, in the order of the table's columns"
)]
pub(crate) fn build_items<'a>(
    items: impl IntoIterator<Item = &'a Item>,
    tracker: &str,
    terms: Option<&[String]>,
) -> Result<Vec<(&'static str, RecordBatch)>> {
    let items: Vec<&Item> = items.into_iter().collect();
    let mut b = Builders::default();
    let tz = |x: TimestampMicrosecondBuilder| x.with_timezone("UTC");
    for t in [
        &mut b.created,
        &mut b.updated,
        &mut b.closed,
        &mut b.c_created,
        &mut b.c_updated,
    ] {
        *t = tz(std::mem::take(t));
    }
    for item in &items {
        b.item(item, tracker);
    }
    let all = tables();
    let mut out = vec![];
    let issues: Vec<ArrayRef> = vec![
        Arc::new(b.key.finish()),
        Arc::new(b.number.finish()),
        Arc::new(b.tracker.finish()),
        Arc::new(b.kind.finish()),
        Arc::new(b.title.finish()),
        Arc::new(b.state.finish()),
        Arc::new(b.native.finish()),
        Arc::new(b.author.finish()),
        Arc::new(b.created.finish()),
        Arc::new(b.updated.finish()),
        Arc::new(b.closed.finish()),
        Arc::new(b.milestone.finish()),
        Arc::new(b.labels.finish()),
        Arc::new(b.assignees.finish()),
        Arc::new(b.comments.finish()),
        Arc::new(b.parent.finish()),
        Arc::new(b.body.finish()),
        Arc::new(b.url.finish()),
        Arc::new(b.extra.finish()),
        Arc::new(b.pending.finish()),
    ];
    out.push(("issues", batch(&all[0].2, issues)?));
    let comments: Vec<ArrayRef> = vec![
        Arc::new(b.c_key.finish()),
        Arc::new(b.c_number.finish()),
        Arc::new(b.c_id.finish()),
        Arc::new(b.c_kind.finish()),
        Arc::new(b.c_author.finish()),
        Arc::new(b.c_created.finish()),
        Arc::new(b.c_updated.finish()),
        Arc::new(b.c_body.finish()),
        Arc::new(b.c_note.finish()),
        Arc::new(b.c_url.finish()),
        Arc::new(b.c_pending.finish()),
    ];
    out.push(("comments", batch(&all[1].2, comments)?));
    out.push((
        "labels",
        batch(
            &all[2].2,
            vec![
                Arc::new(b.l_key.finish()),
                Arc::new(b.l_number.finish()),
                Arc::new(b.l_label.finish()),
            ],
        )?,
    ));
    out.push((
        "assignees",
        batch(
            &all[3].2,
            vec![
                Arc::new(b.a_key.finish()),
                Arc::new(b.a_number.finish()),
                Arc::new(b.a_who.finish()),
            ],
        )?,
    ));
    let (mut f, mut t, mut k) = (
        StringBuilder::new(),
        StringBuilder::new(),
        StringBuilder::new(),
    );
    for (from, to, kind) in &b.links {
        f.append_value(from);
        t.append_value(to);
        k.append_value(kind);
    }
    out.push((
        "links",
        batch(
            &all[4].2,
            vec![
                Arc::new(f.finish()),
                Arc::new(t.finish()),
                Arc::new(k.finish()),
            ],
        )?,
    ));
    if let Some(fields) = terms {
        out.push(("terms", terms_items(&items, fields)?));
    }
    Ok(out)
}

fn read_only() -> SQLOptions {
    SQLOptions::new()
        .with_allow_ddl(false)
        .with_allow_dml(false)
        .with_allow_statements(false)
}

/// The tables built in memory from every item's JSON: what a query reads with no index.
pub fn from_json(dir: &Path, tracker: &str) -> Result<Vec<(&'static str, Arc<dyn TableProvider>)>> {
    let mut out: Vec<(&'static str, Arc<dyn TableProvider>)> = vec![];
    for (name, b) in build(dir, tracker)? {
        let table =
            MemTable::try_new(b.schema(), vec![vec![b]]).map_err(|e| Error(e.to_string()))?;
        out.push((name, Arc::new(table)));
    }
    Ok(out)
}

/// The tables of the copy with these items laid in place of theirs (writes not yet sent laid
/// over them), and those not in the copy (pending creates) added: built from the JSON, as a
/// read with waiting writes must see them, whatever the index holds.
pub fn from_laid(
    dir: &Path,
    tracker: &str,
    laid: &std::collections::BTreeMap<String, Item>,
    terms: Option<&[String]>,
) -> Result<Vec<(&'static str, Arc<dyn TableProvider>)>> {
    let mut items = read_items(dir, None)?;
    for i in &mut items {
        if let Some(l) = laid.get(&i.key) {
            i.clone_from(l);
        }
    }
    let have: std::collections::BTreeSet<String> = items.iter().map(|i| i.key.clone()).collect();
    items.extend(laid.values().filter(|i| !have.contains(&i.key)).cloned());
    let mut out: Vec<(&'static str, Arc<dyn TableProvider>)> = vec![];
    for (name, b) in build_items(items.iter(), tracker, terms)? {
        let table =
            MemTable::try_new(b.schema(), vec![vec![b]]).map_err(|e| Error(e.to_string()))?;
        out.push((name, Arc::new(table)));
    }
    Ok(out)
}

/// Run one query over these tables; the result written in `format`, headed (in a table and in
/// JSON) by `as_of`, which says how old the copy is.
pub fn query(
    tables: Vec<(&'static str, Arc<dyn TableProvider>)>,
    views: &std::collections::BTreeMap<String, String>,
    sql: &str,
    format: Format,
    as_of: &str,
    bounds: &crate::config::Index,
) -> Result<String> {
    // On a thread of its own, so a query past its time is left behind and the command ends,
    // whether or not the query ever comes to a point where it could be stopped.
    let (tx, rx) = std::sync::mpsc::channel();
    let (views, sql, as_of) = (views.clone(), sql.to_string(), as_of.to_string());
    let memory = usize::try_from(bounds.query_memory).unwrap_or(usize::MAX);
    std::thread::spawn(move || {
        let _ = tx.send(run_query(tables, &views, &sql, format, &as_of, memory));
    });
    let limit = std::time::Duration::from_millis(bounds.query_timeout_ms);
    match rx.recv_timeout(limit) {
        Ok(r) => r,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => bail!(
            "stopped: the query ran past {} ([trackers.NAME.index] query_timeout)",
            crate::clock::duration(limit.as_secs_f64() / 60.0, false)
        ),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            bail!("the query ended without an answer")
        }
    }
}

fn run_query(
    tables: Vec<(&'static str, Arc<dyn TableProvider>)>,
    views: &std::collections::BTreeMap<String, String>,
    sql: &str,
    format: Format,
    as_of: &str,
    memory: usize,
) -> Result<String> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .map_err(|e| Error(format!("a runtime: {e}")))?;
    rt.block_on(async {
        let config = SessionConfig::new()
            .with_target_partitions(1)
            .with_information_schema(true);
        let runtime = datafusion::execution::runtime_env::RuntimeEnvBuilder::new()
            .with_memory_limit(memory, 1.0)
            .build_arc()
            .map_err(|e| Error(e.to_string()))?;
        let ctx = SessionContext::new_with_config_rt(config, runtime);
        for (name, table) in tables {
            ctx.register_table(name, table)
                .map_err(|e| Error(e.to_string()))?;
        }
        // The saved views, each able to use those before it; a view that names one not yet
        // registered is tried again until none more can be.
        let mut left: Vec<(&String, &String)> = views.iter().collect();
        while !left.is_empty() {
            let mut failed = vec![];
            let mut last_error = None;
            for (name, sql) in &left {
                match ctx.sql_with_options(sql, read_only()).await {
                    Ok(df) => {
                        ctx.register_table(name.as_str(), df.into_view())
                            .map_err(|e| Error(e.to_string()))?;
                    }
                    Err(e) => {
                        last_error = Some(format!("views.{name}: {e}"));
                        failed.push((*name, *sql));
                    }
                }
            }
            if failed.len() == left.len() {
                bail!("{}", last_error.unwrap_or_default());
            }
            left = failed;
        }
        let df = ctx
            .sql_with_options(sql, read_only())
            .await
            .map_err(|e| Error(refusal(&e.to_string())))?;
        let batches = df.collect().await.map_err(|e| Error(e.to_string()))?;
        render(&batches, format, as_of)
    })
}

/// DataFusion's words for a refused statement, said plainly.
fn refusal(e: &str) -> String {
    if e.contains("not supported")
        && (e.contains("DDL") || e.contains("DML") || e.contains("Statement"))
    {
        format!("refused: lt issue sql reads only (SELECT, EXPLAIN, SHOW); {e}")
    } else if e.contains("table 'datafusion.public.terms' not found") {
        format!(
            "{e}: the table terms is kept only with [trackers.NAME.index] level = \"tables+text\""
        )
    } else {
        e.to_string()
    }
}

/// CSV has no lists: each list column written as the table shows it (`[bug, docs]`).
fn lists_as_text(
    b: &RecordBatch,
) -> std::result::Result<RecordBatch, datafusion::arrow::error::ArrowError> {
    use datafusion::arrow::util::display::{ArrayFormatter, FormatOptions};
    if !b
        .schema()
        .fields()
        .iter()
        .any(|f| f.data_type().is_nested())
    {
        return Ok(b.clone());
    }
    let mut fields = vec![];
    let mut columns: Vec<ArrayRef> = vec![];
    for (f, col) in b.schema().fields().iter().zip(b.columns()) {
        if f.data_type().is_nested() {
            let fmt = ArrayFormatter::try_new(col.as_ref(), &FormatOptions::default())?;
            let mut text = StringBuilder::new();
            for i in 0..col.len() {
                if col.is_null(i) {
                    text.append_null();
                } else {
                    text.append_value(fmt.value(i).to_string());
                }
            }
            fields.push(Field::new(f.name(), DataType::Utf8, true));
            columns.push(Arc::new(text.finish()));
        } else {
            fields.push(f.as_ref().clone());
            columns.push(col.clone());
        }
    }
    RecordBatch::try_new(Arc::new(Schema::new(fields)), columns)
}

fn render(batches: &[RecordBatch], format: Format, as_of: &str) -> Result<String> {
    use datafusion::arrow::{csv, json, util::pretty};
    let err = |e: datafusion::arrow::error::ArrowError| Error(e.to_string());
    Ok(match format {
        // No rows: said, where the table alone would be an empty box (`++`).
        Format::Table if batches.iter().all(|b| b.num_rows() == 0) => {
            format!("({as_of})\nno rows\n")
        }
        Format::Table => {
            let table = pretty::pretty_format_batches(batches).map_err(err)?;
            format!("({as_of})\n{table}\n")
        }
        Format::Csv => {
            let mut buf = vec![];
            {
                let mut w = csv::WriterBuilder::new().with_header(true).build(&mut buf);
                for b in batches {
                    w.write(&lists_as_text(b).map_err(err)?).map_err(err)?;
                }
            }
            String::from_utf8_lossy(&buf).into_owned()
        }
        Format::Ndjson => {
            let mut w = json::LineDelimitedWriter::new(vec![]);
            for b in batches {
                w.write(b).map_err(err)?;
            }
            w.finish().map_err(err)?;
            String::from_utf8_lossy(&w.into_inner()).into_owned()
        }
        Format::Json => {
            let mut w = json::ArrayWriter::new(vec![]);
            for b in batches {
                w.write(b).map_err(err)?;
            }
            w.finish().map_err(err)?;
            let rows: serde_json::Value =
                serde_json::from_slice(&w.into_inner()).unwrap_or(serde_json::Value::Array(vec![]));
            let rows = if rows.is_null() {
                serde_json::Value::Array(vec![])
            } else {
                rows
            };
            format!("{}\n", serde_json::json!({"copy": as_of, "rows": rows}))
        }
    })
}

#[cfg(test)]
mod props {
    use super::*;
    use proptest::prelude::*;

    /// Statements that would write, each as its words.
    const WRITES: [&str; 6] = [
        "CREATE EXTERNAL TABLE t STORED AS CSV LOCATION '/etc/hosts'",
        "COPY ( SELECT 1 ) TO 'OUT'",
        "INSERT INTO labels VALUES ( 'x', 1, 'y' )",
        "CREATE TABLE t AS SELECT 1",
        "DROP TABLE issues",
        "SET datafusion.execution.batch_size = 1",
    ];

    fn tables() -> Vec<(&'static str, Arc<dyn TableProvider>)> {
        ["issues", "labels"]
            .into_iter()
            .map(|name| {
                let schema = schema_of(name).expect("a table");
                let t: Arc<dyn TableProvider> =
                    Arc::new(MemTable::try_new(schema, vec![vec![]]).expect("an empty table"));
                (name, t)
            })
            .collect()
    }

    proptest! {
        #![proptest_config(crate::prop_config(64))]

        /// A statement that writes is refused however it is cased or spaced, and writes nothing.
        #[test]
        fn a_write_is_refused_however_written(
            which in 0..WRITES.len(),
            cases in prop::collection::vec(any::<bool>(), 80),
            gaps in prop::collection::vec(prop::sample::select(vec![" ", "  ", "\t", "\n", " \n\t "]), 20),
        ) {
            let dir = tempfile::tempdir().unwrap();
            let out = dir.path().join("out.csv");
            let stmt = WRITES[which].replace("OUT", &out.display().to_string());
            let mut sql = String::new();
            for (i, word) in stmt.split(' ').enumerate() {
                if i > 0 {
                    sql.push_str(gaps[i % gaps.len()]);
                }
                // Keywords in any case; a quoted path or a setting's name as it is.
                if word.starts_with('\'') || word.contains('.') {
                    sql.push_str(word);
                } else {
                    sql.extend(word.chars().enumerate().map(|(j, c)| {
                        if cases[(i * 7 + j) % cases.len()] { c.to_ascii_lowercase() } else { c.to_ascii_uppercase() }
                    }));
                }
            }
            let e = query(tables(), &std::collections::BTreeMap::new(), &sql, Format::Table, "now", &crate::config::Index::default())
                .expect_err("refused");
            let e = e.0.to_lowercase();
            prop_assert!(e.contains("not supported") || e.contains("refused"), "{}: {}", sql, e);
            prop_assert!(!out.exists());
        }
    }
}
