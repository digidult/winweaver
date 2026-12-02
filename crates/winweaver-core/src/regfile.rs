//! Registry files (`.reg`) as regedit writes and reads them: the header, the keys to make or to
//! delete, the values of every type and their deletions. Comment and blank lines keep their places
//! and a line the program does not read is kept as it is, so a file opened and saved again loses
//! no line. A file is also made from an apply or return plan (`apply::Plan`): its registry steps
//! become keys and values, the steps a registry file cannot hold become comments.

use std::io::Read;
use std::path::Path;

use serde_json::Value;

use crate::apply::{self, Op, Plan};
use crate::catalog::{Level, RegKind, values};
use crate::jsonfile;
use crate::registry::{self, Data, Registry};

pub const EXTENSION: &str = "reg";
pub const HEADER: &str = "Windows Registry Editor Version 5.00";
pub const HEADER_4: &str = "REGEDIT4";
/// The largest file the program reads.
pub const MAX_BYTES: u64 = 32 * 1024 * 1024;
/// The width at which a long hexadecimal value goes on in the next line, as regedit writes it.
const WIDTH: usize = 76;

/// One line of a registry file (a value of several lines joined by `\` is one).
#[derive(Debug, Clone, PartialEq)]
pub enum Line {
    Blank,
    /// A comment with its `;`.
    Comment(String),
    /// A key to make (`[path]`) or to delete with everything under it (`[-path]`).
    Key {
        path: String,
        delete: bool,
    },
    /// A value of the key above it; `None` deletes it (`"name"=-`). The name is empty for the
    /// default value (`@`).
    Value {
        name: String,
        data: Option<Data>,
    },
    /// A line the program does not read, kept as it is.
    Other(String),
}

impl Line {
    /// A line of a file from its text, as the file is read.
    pub fn parse(text: &str) -> Self {
        line_of(text)
    }
}

/// A change of the registry a line of a registry file makes.
#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    CreateKey(String),
    /// Deletes a key with everything under it.
    DeleteKey(String),
    Set {
        key: String,
        name: String,
        data: Data,
    },
    DeleteValue {
        key: String,
        name: String,
    },
}

/// Makes the changes in a registry, in their order: the number made and the errors, one a change
/// that failed.
pub fn apply_changes(reg: &dyn Registry, changes: &[Change]) -> (usize, Vec<String>) {
    let mut done = 0;
    let mut errors = Vec::new();
    for change in changes {
        let result = match change {
            Change::CreateKey(key) => reg.create_key(key),
            Change::DeleteKey(key) => reg.delete_key(key),
            Change::Set { key, name, data } => reg.set(key, name, data),
            Change::DeleteValue { key, name } => reg.delete_value(key, name),
        };
        match result {
            Ok(()) => done += 1,
            Err(e) => errors.push(e),
        }
    }
    (done, errors)
}

/// The changes of the registry the lines of a registry file make: the values set or deleted and
/// the keys deleted. A key made without a value is no change of its own; a Disabled rule of a list
/// writes only `[-key]` and `[key]`, which is one.
pub fn changes_in(lines: &[Line]) -> usize {
    lines
        .iter()
        .filter(|l| matches!(l, Line::Value { .. } | Line::Key { delete: true, .. }))
        .count()
}

/// A registry file: its header and its lines.
#[derive(Debug, Clone, PartialEq)]
pub struct RegFile {
    pub header: String,
    pub lines: Vec<Line>,
}

impl Default for RegFile {
    fn default() -> Self {
        Self {
            header: HEADER.to_owned(),
            lines: Vec::new(),
        }
    }
}

/// A quoted text of a registry file from its start: the text and the rest after the closing quote.
fn quoted(text: &str) -> Option<(String, &str)> {
    let rest = text.strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = rest.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '\\' => out.push(chars.next()?.1),
            '"' => return Some((out, &rest[i + 1..])),
            c => out.push(c),
        }
    }
    None
}

fn escape(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"")
}

fn hex_bytes(text: &str) -> Option<Vec<u8>> {
    text.split(',')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(|p| u8::from_str_radix(p, 16).ok())
        .collect()
}

/// The data after the `=` of a value line; `Some(None)` for a deletion.
fn data_of_text(text: &str) -> Option<Option<Data>> {
    let text = text.trim();
    if text == "-" {
        return Some(None);
    }
    if text.starts_with('"') {
        let (s, rest) = quoted(text)?;
        return rest.trim().is_empty().then_some(Some(Data::Sz(s)));
    }
    let lower = text.to_ascii_lowercase();
    if let Some(n) = lower.strip_prefix("dword:") {
        return u32::from_str_radix(n.trim(), 16)
            .ok()
            .map(|n| Some(Data::Dword(n)));
    }
    if let Some(bytes) = lower.strip_prefix("hex:") {
        return hex_bytes(bytes).map(|b| Some(Data::Binary(b)));
    }
    let rest = lower.strip_prefix("hex(")?;
    let (kind, bytes) = rest.split_once("):")?;
    let kind = u32::from_str_radix(kind, 16).ok()?;
    hex_bytes(bytes).map(|b| Some(Data::from_raw(kind, &b)))
}

fn value_of_line(line: &str) -> Option<Line> {
    let (name, rest) = match line.strip_prefix('@') {
        Some(rest) => (String::new(), rest),
        None => quoted(line)?,
    };
    let data = rest.trim_start().strip_prefix('=')?;
    Some(Line::Value {
        name,
        data: data_of_text(data)?,
    })
}

fn line_of(text: &str) -> Line {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Line::Blank;
    }
    if trimmed.starts_with(';') {
        return Line::Comment(text.trim_end().to_owned());
    }
    if let Some(inner) = trimmed.strip_prefix('[').and_then(|t| t.strip_suffix(']')) {
        return match inner.strip_prefix('-') {
            Some(path) => Line::Key {
                path: path.to_owned(),
                delete: true,
            },
            None => Line::Key {
                path: inner.to_owned(),
                delete: false,
            },
        };
    }
    if (trimmed.starts_with('"') || trimmed.starts_with('@'))
        && let Some(value) = value_of_line(trimmed)
    {
        return value;
    }
    Line::Other(text.trim_end().to_owned())
}

/// `hex(k):aa,bb,...` of a value, in lines of at most `WIDTH` characters after the name.
fn hex_text(prefix: &str, kind: &str, bytes: &[u8]) -> String {
    let mut out = format!("{prefix}{kind}");
    let mut width = out.len();
    for (i, b) in bytes.iter().enumerate() {
        let part = if i + 1 < bytes.len() {
            format!("{b:02x},")
        } else {
            format!("{b:02x}")
        };
        if width + part.len() > WIDTH && i + 1 < bytes.len() {
            out.push_str("\\\r\n  ");
            width = 2;
        }
        width += part.len();
        out.push_str(&part);
    }
    out
}

/// The text of a value line, as regedit writes it.
pub fn value_text(name: &str, data: Option<&Data>) -> String {
    let name = if name.is_empty() {
        "@".to_owned()
    } else {
        format!("\"{}\"", escape(name))
    };
    let prefix = format!("{name}=");
    match data {
        None => format!("{prefix}-"),
        // A text of several lines has no quoted form: regedit writes it as hex(1).
        Some(Data::Sz(s)) if !s.contains(['\r', '\n']) => format!("{prefix}\"{}\"", escape(s)),
        Some(Data::Dword(n)) => format!("{prefix}dword:{n:08x}"),
        Some(Data::Binary(b)) => hex_text(&prefix, "hex:", b),
        Some(other) => {
            let (kind, bytes) = other.to_raw();
            hex_text(&prefix, &format!("hex({kind:x}):"), &bytes)
        }
    }
}

impl RegFile {
    /// The changes of the lines `range` of the file, every line for `None`. A value is set in the
    /// key above it, which is made first when its line is outside the range; a value before any
    /// key or under a deleted key changes nothing, as regedit does.
    pub fn changes(&self, range: Option<std::ops::Range<usize>>) -> Vec<Change> {
        let range = range.unwrap_or(0..self.lines.len());
        let mut out = Vec::new();
        let mut key: Option<(&str, bool)> = None;
        let mut made = false;
        for (i, line) in self.lines.iter().enumerate() {
            if let Line::Key { path, delete } = line {
                key = Some((path.as_str(), *delete));
                made = false;
            }
            if !range.contains(&i) {
                continue;
            }
            match line {
                Line::Key { path, delete } => {
                    out.push(if *delete {
                        Change::DeleteKey(path.clone())
                    } else {
                        Change::CreateKey(path.clone())
                    });
                    made = true;
                }
                Line::Value { name, data } => {
                    let Some((path, false)) = key else {
                        continue;
                    };
                    if !made {
                        out.push(Change::CreateKey(path.to_owned()));
                        made = true;
                    }
                    let (key, name) = (path.to_owned(), name.clone());
                    out.push(match data {
                        Some(data) => Change::Set {
                            key,
                            name,
                            data: data.clone(),
                        },
                        None => Change::DeleteValue { key, name },
                    });
                }
                Line::Blank | Line::Comment(_) | Line::Other(_) => {}
            }
        }
        out
    }

    /// Reads the text of a registry file; it starts with the header of regedit.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut raw = text.lines();
        let header = loop {
            match raw.next() {
                Some(l) if l.trim().is_empty() => continue,
                Some(l) => break l.trim().to_owned(),
                None => return Err("an empty file".to_owned()),
            }
        };
        if header != HEADER && header != HEADER_4 {
            return Err(
                "not a registry file: the first line is not the header of regedit".to_owned(),
            );
        }
        let mut lines = Vec::new();
        // A value that goes on in the next lines is collected in one text, each line added at
        // its end: the time is linear in the size of the value, whatever the number of lines.
        let mut joined = String::new();
        let mut continued = false;
        for l in raw {
            if continued {
                joined.push_str(l.trim_start());
            } else {
                joined.clear();
                joined.push_str(l);
            }
            let end = joined.trim_end();
            // A line that goes on is a value (it holds `=`) and no comment; both stay true of
            // the text collected, so only its end is looked at from the second line on.
            let value = continued || (!end.trim_start().starts_with(';') && end.contains('='));
            if value && end.ends_with('\\') {
                let cut = end.len() - 1;
                joined.truncate(cut);
                continued = true;
                continue;
            }
            lines.push(line_of(&joined));
            continued = false;
        }
        if continued {
            lines.push(line_of(&joined));
        }
        Ok(Self { header, lines })
    }

    /// Reads a file in UTF-16 with its mark (as regedit writes it) or in UTF-8.
    pub fn load(path: &Path) -> Result<Self, String> {
        let name = jsonfile::display_name(path);
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .and_then(|f| f.take(MAX_BYTES + 1).read_to_end(&mut bytes))
            .map_err(|e| format!("{name}: {e}"))?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(format!(
                "{name}: larger than a registry file the program reads"
            ));
        }
        let text = jsonfile::decode_bom(&bytes)
            .ok_or_else(|| format!("{name}: neither UTF-8 nor UTF-16 with its mark"))?;
        Self::parse(&text).map_err(|e| format!("{name}: {e}"))
    }

    /// The text of the file, lines ended by CR LF as regedit ends them.
    pub fn to_text(&self) -> String {
        let mut out = format!("{}\r\n", self.header);
        for line in &self.lines {
            match line {
                Line::Blank => {}
                Line::Comment(t) | Line::Other(t) => out.push_str(t),
                Line::Key { path, delete } => {
                    out.push('[');
                    if *delete {
                        out.push('-');
                    }
                    out.push_str(path);
                    out.push(']');
                }
                Line::Value { name, data } => out.push_str(&value_text(name, data.as_ref())),
            }
            out.push_str("\r\n");
        }
        out
    }

    /// Writes the file: UTF-16 LE with its mark for the header of version 5, as regedit does.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let text = self.to_text();
        let bytes: Vec<u8> = if self.header == HEADER {
            let mut b = vec![0xFF, 0xFE];
            b.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
            b
        } else {
            text.into_bytes()
        };
        ww_base::files::write(path, &bytes).map_err(|e| e.to_string())
    }

    /// The registry steps of a plan as a registry file; the steps a registry file cannot hold
    /// and the skipped ones as comments. The default user profile is the hive the apply script
    /// loads at `HKEY_USERS\UnattendDefault`, which the comment at the top tells how to load.
    pub fn from_plan(plan: &Plan, title: &str) -> Self {
        Self::from_plan_described(plan, title, &|_| None)
    }

    /// The registry steps of a plan as a registry file, as `from_plan`, with the title and the
    /// description `describe` gives a rule in comments under its id.
    pub fn from_plan_described(plan: &Plan, title: &str, describe: &Describe<'_>) -> Self {
        let mut file = Self::default();
        file.note(title);
        file.note(&format!("{MADE_BY} {}", crate::BUILD));
        file.add_plan(plan, describe);
        file.lines.push(Line::Blank);
        file
    }

    /// The lines of the rules of a plan, as a registry file holds them after its header: every
    /// rule with its id, title and description in comments and its keys and values, the steps a
    /// registry file cannot hold and the rules left out as comments; how to load the hive of the
    /// default user profile when the plan writes it. What a rule copied into an open registry
    /// file adds to it.
    pub fn plan_lines(plan: &Plan, describe: &Describe<'_>) -> Vec<Line> {
        let mut file = Self::default();
        file.add_plan(plan, describe);
        file.lines
    }

    /// Adds the lines of the rules of a plan.
    fn add_plan(&mut self, plan: &Plan, describe: &Describe<'_>) {
        let file = self;
        if plan.uses_default_user() {
            for text in DEFAULT_USER {
                file.note(text);
            }
        }
        let mut key: Option<String> = None;
        let mut rule = String::new();
        for step in &plan.steps {
            if step.rule != rule {
                rule = step.rule.clone();
                file.lines.push(Line::Blank);
                file.note(&format!("Rule {rule}"));
                if let Some(notes) = describe(&rule) {
                    file.describe(&notes);
                }
                key = None;
            }
            let value = |name: &str, data: Option<Data>| Line::Value {
                name: name.to_owned(),
                data,
            };
            match &step.op {
                Op::SetValue {
                    path,
                    name,
                    kind,
                    data,
                } => {
                    if file.open(&mut key, path) {
                        file.lines.push(value(name, Some(data_of(*kind, data))));
                    }
                }
                Op::DeleteValue { path, name } => {
                    if file.open(&mut key, path) {
                        file.lines.push(value(name, None));
                    }
                }
                Op::SetList {
                    path,
                    kind,
                    names,
                    values,
                    additive,
                } => {
                    // Without `additive` the other values of the key go first.
                    let clear = registry::normalize(path).filter(|_| !additive);
                    if let Some(full) = clear {
                        file.note(&format!("{LIST_REPLACES}: the key is made anew"));
                        file.lines.push(Line::Key {
                            path: full,
                            delete: true,
                        });
                        key = None;
                    }
                    if file.open(&mut key, path) {
                        for (n, v) in names.iter().zip(values) {
                            let data = data_of(*kind, &Value::from(v.as_str()));
                            file.lines.push(value(n, Some(data)));
                        }
                    }
                }
                Op::ServiceStart { name, start } => {
                    if file.open(&mut key, &apply::service_key(name)) {
                        file.lines.push(value("Start", Some(Data::Dword(*start))));
                    }
                }
                Op::Run { file: exe, args } => {
                    file.note(&format!("{NOT_IN_FILE} {exe} {}", args.join(" ")));
                    key = None;
                }
                Op::RemoveCapability { pattern } => {
                    file.note(&format!(
                        "{NOT_IN_FILE} removing the capabilities {pattern}"
                    ));
                    key = None;
                }
                Op::RemoveApps { names } => {
                    file.note(&format!(
                        "{NOT_IN_FILE} removing the apps {}",
                        names.join(", ")
                    ));
                    key = None;
                }
                Op::DeleteKey { path } => {
                    if let Some(full) = registry::normalize(path) {
                        file.lines.push(Line::Key {
                            path: full,
                            delete: true,
                        });
                    }
                    key = None;
                }
                other => {
                    file.note(&format!("{NOT_IN_FILE} {}", other.describe()));
                    key = None;
                }
            }
        }
        if !plan.skipped.is_empty() {
            file.lines.push(Line::Blank);
            file.note(LEFT_TO_SCRIPTS);
            for (rule, why) in &plan.skipped {
                file.note(&format!("  {rule}: {why}"));
            }
        }
    }

    /// The texts of a rule as comments (`RuleNotes`): the title on a line, the description in
    /// lines of at most 100 characters with an empty comment line between two paragraphs, then
    /// every labelled field that is not empty, wrapped the same way.
    fn describe(&mut self, notes: &RuleNotes) {
        if !notes.title.trim().is_empty() {
            self.note(notes.title.trim());
        }
        self.paragraphs("", &notes.summary);
        for (label, text) in notes.fields() {
            self.paragraphs(label, &text);
        }
    }

    /// A text as comment lines of at most 100 characters, an empty comment line between two of
    /// its paragraphs; the first line starts with `<label>: ` when a label is given.
    fn paragraphs(&mut self, label: &str, text: &str) {
        let mut first = true;
        for paragraph in text.lines().map(str::trim).filter(|p| !p.is_empty()) {
            let mut line = String::new();
            if first && !label.is_empty() {
                line = format!("{label}:");
            } else if !first {
                self.lines.push(Line::Comment(";".to_owned()));
            }
            first = false;
            for word in paragraph.split_whitespace() {
                if !line.is_empty() && line.chars().count() + 1 + word.chars().count() > 100 {
                    self.note(&line);
                    line.clear();
                }
                if !line.is_empty() {
                    line.push(' ');
                }
                line.push_str(word);
            }
            if !line.is_empty() {
                self.note(&line);
            }
        }
    }

    /// Adds a comment line, whatever the text holds: a line break (or another control
    /// character but a tab) would end the comment and begin a line of its own, so it is a space.
    pub(crate) fn note(&mut self, text: &str) {
        let text: String = text
            .chars()
            .map(|c| if c.is_control() && c != '\t' { ' ' } else { c })
            .collect();
        self.lines.push(Line::Comment(format!("; {text}")));
    }

    /// Opens the key of a step, unless it is the key open already; false, with a comment, for a
    /// path that is not one of the registry.
    fn open(&mut self, key: &mut Option<String>, path: &str) -> bool {
        let Some(path) = registry::normalize(path) else {
            self.note(&format!("{NOT_A_KEY} {path}"));
            return false;
        };
        if key.as_deref() != Some(path.as_str()) {
            self.lines.push(Line::Key {
                path: path.clone(),
                delete: false,
            });
            *key = Some(path);
        }
        true
    }
}

/// The texts of a rule by its id, for the comments of a registry file.
pub type Describe<'a> = dyn Fn(&str) -> Option<RuleNotes> + 'a;

/// The labels of the fields of a rule in the comments of a registry file, as the export writes
/// them; the import matches them without case.
pub const LABELS: [&str; 8] = [
    "Effect", "Risk", "Note", "Versions", "Rollback", "Verify", "Tags", "Level",
];

/// The texts of a rule in the comments of a registry file, the one convention of the export and
/// the import (`docs/spec/02-documents.md`): `; Rule <id>` (optional), the first line without a
/// label is the title, the lines after it the summary; `; <Label>: text` starts a field that the
/// next lines go on with; consecutive lines join with a space and an empty comment line (`;`)
/// parts two paragraphs.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RuleNotes {
    pub title: String,
    pub summary: String,
    pub effect: String,
    pub risk: String,
    pub note: String,
    pub versions: String,
    pub rollback: String,
    pub verify: String,
    pub tags: Vec<String>,
    /// The level, written only when it is not optional.
    pub level: Option<Level>,
}

impl RuleNotes {
    /// The labelled fields that are not empty, in the order of `LABELS`.
    pub fn fields(&self) -> Vec<(&'static str, String)> {
        let level = self.level.filter(|l| *l != Level::Optional).map(level_word);
        let texts = [
            self.effect.clone(),
            self.risk.clone(),
            self.note.clone(),
            self.versions.clone(),
            self.rollback.clone(),
            self.verify.clone(),
            self.tags.join(", "),
            level.unwrap_or_default().to_owned(),
        ];
        LABELS
            .iter()
            .zip(texts)
            .filter(|(_, t)| !t.trim().is_empty())
            .map(|(l, t)| (*l, t))
            .collect()
    }

    /// The id of `; Rule <id>` and the texts of the comment lines of a block (each with its `;`).
    pub fn parse<'a>(comments: impl IntoIterator<Item = &'a str>) -> (Option<String>, Self) {
        let mut notes = Self::default();
        let mut id = None;
        // The field the lines go on with (`None` for the title and the summary), and whether an
        // empty line parted a paragraph.
        let mut field: Option<usize> = None;
        let mut paragraph = false;
        let mut first = true;
        for raw in comments {
            let text = raw.trim().trim_start_matches(';').trim();
            if text.is_empty() {
                paragraph = true;
                continue;
            }
            if first
                && let Some(rest) = text.strip_prefix("Rule ")
                && !rest.trim().is_empty()
                && !rest.trim().contains(char::is_whitespace)
            {
                id = Some(rest.trim().to_owned());
                first = false;
                continue;
            }
            first = false;
            let labelled = text.split_once(':').and_then(|(label, rest)| {
                let i = LABELS
                    .iter()
                    .position(|l| l.eq_ignore_ascii_case(label.trim()))?;
                Some((i, rest.trim()))
            });
            let (target, text) = match labelled {
                Some((i, rest)) => {
                    field = Some(i);
                    paragraph = false;
                    (Some(i), rest)
                }
                None => (field, text),
            };
            let slot = match target {
                None if notes.title.is_empty() && notes.summary.is_empty() => {
                    notes.title = text.to_owned();
                    paragraph = false;
                    continue;
                }
                None => &mut notes.summary,
                Some(0) => &mut notes.effect,
                Some(1) => &mut notes.risk,
                Some(2) => &mut notes.note,
                Some(3) => &mut notes.versions,
                Some(4) => &mut notes.rollback,
                Some(5) => &mut notes.verify,
                Some(6) => {
                    let words = text.split(',').map(str::trim).filter(|w| !w.is_empty());
                    notes.tags.extend(words.map(str::to_owned));
                    continue;
                }
                Some(_) => {
                    match level_of(text) {
                        Some(level) => notes.level = Some(level),
                        None if !text.is_empty() => join(&mut notes.note, "Level: ", text, true),
                        None => {}
                    }
                    continue;
                }
            };
            join(slot, "", text, paragraph);
            paragraph = false;
        }
        (id, notes)
    }
}

/// Adds a line to a text: after a space, or after a line break for a new paragraph.
fn join(text: &mut String, prefix: &str, line: &str, paragraph: bool) {
    if line.is_empty() {
        return;
    }
    if !text.is_empty() {
        text.push(if paragraph { '\n' } else { ' ' });
    }
    text.push_str(prefix);
    text.push_str(line);
}

fn level_word(level: Level) -> &'static str {
    match level {
        Level::Optional => "optional",
        Level::Baseline => "baseline",
        Level::Recommended => "recommended",
        Level::Risky => "risky",
    }
}

fn level_of(text: &str) -> Option<Level> {
    [
        Level::Optional,
        Level::Baseline,
        Level::Recommended,
        Level::Risky,
    ]
    .into_iter()
    .find(|l| level_word(*l).eq_ignore_ascii_case(text.trim()))
}

/// The comments the export writes for itself, which the import does not copy into a rule.
pub(crate) const MADE_BY: &str = "Made by WinWeaver";
pub(crate) const NOT_IN_FILE: &str = "Not in a registry file:";
pub(crate) const NOT_A_KEY: &str = "Not a key of the registry:";
pub(crate) const LIST_REPLACES: &str = "The list replaces the values of its key";
pub(crate) const LEFT_TO_SCRIPTS: &str = "Left to the stand-alone scripts:";

/// How to bring the default user profile into a registry file of a plan.
pub(crate) const DEFAULT_USER: [&str; 3] = [
    "The values of HKEY_USERS\\UnattendDefault go to the default user profile: load it first with",
    "  reg load HKU\\UnattendDefault C:\\Users\\Default\\NTUSER.DAT",
    "and unload it after the import with  reg unload HKU\\UnattendDefault",
];

/// The data of a value of a plan in the types of regedit.
fn data_of(kind: RegKind, data: &Value) -> Data {
    let number = |v: &Value| values::number(v).unwrap_or(0);
    match kind {
        RegKind::DWord => Data::Dword(number(data) as u32),
        RegKind::QWord => Data::Qword(number(data) as u64),
        RegKind::String => Data::Sz(values::text(data)),
        RegKind::ExpandString => Data::ExpandSz(values::text(data)),
        RegKind::MultiString => Data::MultiSz(values::multi_items(data)),
        RegKind::Binary => Data::Binary(
            data.as_array()
                .map(|items| items.iter().map(|v| number(v) as u8).collect())
                .unwrap_or_default(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file as regedit writes it, with a comment, a line the program does not read, a value
    /// that goes on in the next line and the deletions.
    const SAMPLE: [&str; 13] = [
        "Windows Registry Editor Version 5.00",
        "",
        "; a comment that stays",
        "[HKEY_CURRENT_USER\\Software\\WinWeaver]",
        "@=\"default \\\"quoted\\\" \\\\ text\"",
        "\"Number\"=dword:0000002a",
        "\"Bytes\"=hex:01,02,\\",
        "  ff",
        "\"Lines\"=hex(7):61,00,00,00,62,00,00,00,00,00",
        "\"Gone\"=-",
        "something else",
        "",
        "[-HKEY_CURRENT_USER\\Software\\Old]",
    ];

    #[test]
    fn a_file_a_key_or_a_value_is_applied_to_a_registry() {
        let file = RegFile::parse(&(SAMPLE.join("\r\n") + "\r\n")).unwrap();
        let all = file.changes(None);
        assert_eq!(all.len(), 7, "{all:?}");
        assert_eq!(
            all[0],
            Change::CreateKey("HKEY_CURRENT_USER\\Software\\WinWeaver".to_owned())
        );
        assert!(matches!(&all[6], Change::DeleteKey(k) if k.ends_with("Old")));
        // One value: its key is made first.
        let one = file.changes(Some(4..5));
        assert_eq!(one.len(), 2);
        let reg = registry::MemoryRegistry::default();
        let (done, errors) = apply_changes(&reg, &one);
        assert_eq!((done, errors.len()), (2, 0));
        let key = reg.read("HKEY_CURRENT_USER\\Software\\WinWeaver").unwrap();
        assert_eq!(key.values[0].name, "Number");
        assert_eq!(key.values[0].data, Data::Dword(42));
    }

    #[test]
    fn a_file_is_read_with_its_comments_and_written_back() {
        let file = RegFile::parse(&(SAMPLE.join("\r\n") + "\r\n")).unwrap();
        assert_eq!(file.header, HEADER);
        assert_eq!(file.lines[0], Line::Blank);
        assert_eq!(
            file.lines[1],
            Line::Comment("; a comment that stays".to_owned())
        );
        assert_eq!(
            file.lines[3],
            Line::Value {
                name: String::new(),
                data: Some(Data::Sz("default \"quoted\" \\ text".to_owned())),
            }
        );
        assert_eq!(
            file.lines[4],
            Line::Value {
                name: "Number".to_owned(),
                data: Some(Data::Dword(42)),
            }
        );
        assert_eq!(
            file.lines[5],
            Line::Value {
                name: "Bytes".to_owned(),
                data: Some(Data::Binary(vec![1, 2, 255])),
            }
        );
        assert_eq!(
            file.lines[6],
            Line::Value {
                name: "Lines".to_owned(),
                data: Some(Data::MultiSz(vec!["a".to_owned(), "b".to_owned()])),
            }
        );
        assert!(matches!(&file.lines[7], Line::Value { data: None, .. }));
        assert_eq!(file.lines[8], Line::Other("something else".to_owned()));
        assert!(matches!(&file.lines[10], Line::Key { delete: true, .. }));
        // Written and read again, nothing is lost.
        let again = RegFile::parse(&file.to_text()).unwrap();
        assert_eq!(again, file);
        assert!(RegFile::parse("[HKEY_CURRENT_USER]\r\n").is_err());
        // A text of two lines goes as hex(1) and comes back.
        let two = Data::Sz("a\nb".to_owned());
        let line = value_text("Two", Some(&two));
        assert!(line.starts_with("\"Two\"=hex(1):"), "{line}");
        let text = format!("{HEADER}\r\n[HKEY_CURRENT_USER\\X]\r\n{line}\r\n");
        assert_eq!(
            RegFile::parse(&text).unwrap().lines[1],
            Line::Value {
                name: "Two".to_owned(),
                data: Some(two),
            }
        );
    }

    /// A value of many continuation lines is read as the same value written in one line, and a
    /// file that ends inside a continued value keeps what it has.
    #[test]
    fn a_value_of_many_lines_is_read_as_one() {
        let bytes: Vec<u8> = (0..60_000u32).map(|i| (i % 251) as u8).collect();
        let line = value_text("Big", Some(&Data::Binary(bytes.clone())));
        assert!(line.matches("\\\r\n").count() > 2000, "many lines");
        let head = format!("{HEADER}\r\n[HKEY_CURRENT_USER\\X]\r\n");
        let many = RegFile::parse(&format!("{head}{line}\r\n\"After\"=dword:00000001\r\n"));
        let single = line.replace("\\\r\n  ", "");
        let one = RegFile::parse(&format!("{head}{single}\r\n\"After\"=dword:00000001\r\n"));
        let many = many.unwrap();
        assert_eq!(many, one.unwrap());
        assert_eq!(
            many.lines[1],
            Line::Value {
                name: "Big".to_owned(),
                data: Some(Data::Binary(bytes)),
            }
        );
        assert_eq!(many.lines.len(), 3);
        // The spaces before a continuation and after the `\` are no part of the value, a
        // comment and a line without `=` never go on, and the last line may be left open.
        let odd = [
            HEADER,
            "; a comment \\",
            "\"A\"=hex:01,\\  ",
            "\t02,\\",
            "",
            "path\\",
            "\"B\"=hex:03,\\",
        ];
        let file = RegFile::parse(&odd.join("\r\n")).unwrap();
        let binary = |name: &str, bytes: &[u8]| Line::Value {
            name: name.to_owned(),
            data: Some(Data::Binary(bytes.to_vec())),
        };
        assert_eq!(
            file.lines,
            vec![
                Line::Comment("; a comment \\".to_owned()),
                binary("A", &[1, 2]),
                Line::Other("path\\".to_owned()),
                binary("B", &[3]),
            ]
        );
    }

    #[test]
    fn a_plan_becomes_keys_values_and_comments() {
        let catalog = crate::catalog::Catalog::embedded().unwrap();
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let path = root.join("../../data/presets/office.wwprofile");
        let profile = crate::profile::Profile::load(&path).unwrap();
        let ids: Vec<String> = catalog.rules().iter().map(|r| r.id.clone()).collect();
        let plan = apply::plan_apply(&catalog, &profile, &ids, "n");
        let file = RegFile::from_plan(&plan, "Apply Office");
        let text = file.to_text();
        assert!(text.starts_with(HEADER));
        // The machine, the default user profile, a service, and the app removals as comments.
        assert!(text.contains("[HKEY_LOCAL_MACHINE\\"));
        assert!(text.contains("[HKEY_USERS\\UnattendDefault\\"));
        assert!(text.contains("\"Start\"=dword:"));
        let apps = "; Not in a registry file: removing the apps";
        assert!(text.contains(apps), "{text}");
        assert_eq!(RegFile::parse(&text).unwrap(), file);
    }
}
