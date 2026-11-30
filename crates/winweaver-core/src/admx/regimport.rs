//! Registry files (`.reg`) imported into a catalog file: every policy a file holds becomes a rule
//! of registry actions in one group of the file, described by the comments above it
//! (`regfile::RuleNotes`, the convention the export writes too). A file of the program (with
//! `; Rule <id>` blocks) gives a policy a rule; a file written by a person a policy each comment
//! block above a key or a value (blank lines between them or not), and each key without a comment
//! above it. Whatever a catalog cannot hold is left out with its reason, never a failure of the
//! import.

use serde_json::Value;

use crate::catalog::{Action, Level, Phase, ROOT_POLICIES, RegKind, Rule, TREE_ROOTS, check};
use crate::regfile::{
    DEFAULT_USER, LEFT_TO_SCRIPTS, LIST_REPLACES, Line, MADE_BY, NOT_A_KEY, NOT_IN_FILE, RegFile,
    RuleNotes,
};
use crate::registry::{self, Data};

use super::SUMMARY_MAX;
use super::file::{CatalogFile, check_action, import_id};
use super::rules::{cut, safe_key, slug};

/// What an import of a registry file brought.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RegImport {
    /// The policies imported, the replaced ones among them.
    pub rules: usize,
    /// The policies of the same id and the same actions as one of the file, whose texts the
    /// import updated.
    pub replaced: usize,
    /// What was left out (a line, a policy) and why.
    pub left_out: Vec<(String, String)>,
}

/// A key or a value of a registry file, with the open key of a value.
enum Item {
    Key {
        path: String,
        delete: bool,
    },
    Value {
        key: Option<(String, bool)>,
        name: String,
        data: Option<Data>,
    },
}

/// A policy of a registry file: the id and the texts of its comments, the comments of the file
/// that describe no key (they go into its note) and its keys and values with their line numbers.
#[derive(Default)]
struct Piece {
    id: Option<String>,
    notes: RuleNotes,
    more: Vec<String>,
    items: Vec<(usize, Item)>,
}

/// The kind of key of an action, which gives the phase of its rule: the machine, the default user
/// profile and the other users, the user of the first sign-in.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Machine,
    DefaultUser,
    CurrentUser,
}

impl Class {
    const ALL: [Class; 3] = [Class::Machine, Class::DefaultUser, Class::CurrentUser];

    fn of(path: &str) -> Class {
        if path.starts_with("HKLM:") {
            Class::Machine
        } else if path.starts_with("HKCU:") {
            Class::CurrentUser
        } else {
            Class::DefaultUser
        }
    }

    fn phase(self) -> Phase {
        match self {
            Class::Machine => Phase::Specialize,
            Class::DefaultUser => Phase::DefaultUser,
            Class::CurrentUser => Phase::UserFirstLogon,
        }
    }
}

/// The text of a comment line without its `;`.
fn bare(comment: &str) -> &str {
    comment.trim().trim_start_matches(';').trim()
}

/// Whether a comment line is the `; Rule <id>` of a policy the program wrote.
fn rule_line(comment: &str) -> bool {
    RuleNotes::parse([comment]).0.is_some()
}

/// The comments of a block the import reads, without the ones the program writes for itself: the
/// notes of a step a registry file cannot hold go to `notes`, the rules left to the scripts to
/// `left_out`.
fn sort_block(
    block: &[&str],
    notes: &mut Vec<String>,
    left_out: &mut Vec<(String, String)>,
) -> Vec<String> {
    let mut kept: Vec<String> = Vec::new();
    let mut scripts = false;
    for raw in block {
        let text = bare(raw);
        if scripts && !text.is_empty() {
            let (rule, why) = text.split_once(':').unwrap_or((text, ""));
            left_out.push((rule.trim().to_owned(), why.trim().to_owned()));
            continue;
        }
        if text.starts_with(MADE_BY) {
            // The title of the file goes with the line that names the program.
            kept.pop();
        } else if DEFAULT_USER.iter().any(|d| d.trim() == text) || text.starts_with(LIST_REPLACES) {
        } else if text.starts_with(NOT_IN_FILE) || text.starts_with(NOT_A_KEY) {
            notes.push(text.to_owned());
        } else if text == LEFT_TO_SCRIPTS {
            scripts = true;
        } else {
            kept.push((*raw).to_owned());
        }
    }
    kept
}

/// The policies of a registry file, by its comments; the lines read into none are left out.
fn pieces(reg: &RegFile, left_out: &mut Vec<(String, String)>) -> Vec<Piece> {
    let lines = &reg.lines;
    let program = lines
        .iter()
        .any(|l| matches!(l, Line::Comment(c) if rule_line(c)));
    let mut pieces: Vec<Piece> = Vec::new();
    // The comments that describe no key yet, for the next policy.
    let mut loose: Vec<String> = Vec::new();
    let mut key: Option<(String, bool)> = None;
    // Whether the comments right above started the policy the next key belongs to.
    let mut fresh = false;
    let mut i = 0;
    while i < lines.len() {
        // The header is the first line of the file.
        let n = i + 2;
        match &lines[i] {
            Line::Comment(_) => {
                let start = i;
                while matches!(lines.get(i), Some(Line::Comment(_))) {
                    i += 1;
                }
                let block: Vec<&str> = lines[start..i]
                    .iter()
                    .filter_map(|l| match l {
                        Line::Comment(c) => Some(c.as_str()),
                        _ => None,
                    })
                    .collect();
                let mut notes = Vec::new();
                let kept = sort_block(&block, &mut notes, left_out);
                // A person may leave a blank line between a comment and the key it describes; a
                // file of the program never does.
                let next = if program {
                    lines.get(i)
                } else {
                    lines[i..].iter().find(|l| !matches!(l, Line::Blank))
                };
                let describes = matches!(next, Some(Line::Key { .. } | Line::Value { .. }));
                let starts = if program {
                    kept.iter()
                        .find(|c| !bare(c).is_empty())
                        .is_some_and(|c| rule_line(c))
                } else {
                    describes && kept.iter().any(|c| !bare(c).is_empty())
                };
                if starts {
                    let (id, parsed) = RuleNotes::parse(kept.iter().map(String::as_str));
                    pieces.push(Piece {
                        id,
                        notes: parsed,
                        more: std::mem::take(&mut loose),
                        items: Vec::new(),
                    });
                    if program || matches!(next, Some(Line::Key { .. })) {
                        key = None;
                    }
                    fresh = true;
                } else {
                    let texts = kept
                        .iter()
                        .map(|c| bare(c).to_owned())
                        .filter(|c| !c.is_empty());
                    // Inside a policy of the program, a comment above its keys is part of it.
                    match pieces.last_mut() {
                        Some(p) if program && describes => p.more.extend(texts),
                        _ => loose.extend(texts),
                    }
                }
                match pieces.last_mut() {
                    Some(p) => p.more.extend(notes),
                    None => loose.extend(notes),
                }
                continue;
            }
            Line::Key { path, delete } => {
                if pieces.is_empty() || (!program && !fresh) {
                    pieces.push(Piece {
                        more: std::mem::take(&mut loose),
                        ..Piece::default()
                    });
                }
                key = Some((path.clone(), *delete));
                if let Some(p) = pieces.last_mut() {
                    let item = Item::Key {
                        path: path.clone(),
                        delete: *delete,
                    };
                    p.items.push((n, item));
                }
                fresh = false;
            }
            Line::Value { name, data } => {
                match pieces.last_mut() {
                    Some(p) => p.items.push((
                        n,
                        Item::Value {
                            key: key.clone(),
                            name: name.clone(),
                            data: data.clone(),
                        },
                    )),
                    None => left_out.push((format!("line {n}"), "a value outside a key".into())),
                }
                fresh = false;
            }
            Line::Blank => {}
            Line::Other(_) => {
                left_out.push((format!("line {n}"), "not read".to_owned()));
                fresh = false;
            }
        }
        i += 1;
    }
    if let Some(last) = pieces.last_mut() {
        last.more.append(&mut loose);
    }
    pieces
}

/// The action of a value of a registry file, or why a catalog cannot hold it.
fn action_of(path: &str, name: &str, data: Option<&Data>) -> Result<Action, String> {
    let Some(form) = registry::catalog_form(path) else {
        return Err(format!(
            "the key {path} is not under HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER, HKEY_CLASSES_ROOT or HKEY_USERS"
        ));
    };
    let key = form.split_once(":\\").map_or("", |(_, k)| k);
    if !safe_key(key) {
        return Err(format!("the key {path} has unsafe characters"));
    }
    let reg = |kind: RegKind, value: Value| Action::Reg {
        path: form.clone(),
        name: name.to_owned(),
        kind,
        value,
        default: None,
        why: String::new(),
    };
    let action = match data {
        None => Action::RegRemove {
            path: form.clone(),
            name: name.to_owned(),
            default: None,
        },
        Some(Data::Dword(n)) => reg(RegKind::DWord, Value::from(*n)),
        Some(Data::Qword(n)) => reg(RegKind::QWord, Value::from(*n)),
        Some(Data::Sz(s)) => reg(RegKind::String, Value::from(s.as_str())),
        Some(Data::ExpandSz(s)) => reg(RegKind::ExpandString, Value::from(s.as_str())),
        Some(Data::MultiSz(items)) => reg(RegKind::MultiString, Value::from(items.clone())),
        Some(Data::Binary(bytes)) => reg(
            RegKind::Binary,
            Value::Array(bytes.iter().map(|b| Value::from(*b)).collect()),
        ),
        Some(other) => {
            return Err(format!(
                "a value of the type {} has no kind in a catalog",
                other.type_name()
            ));
        }
    };
    let probe = Rule {
        id: "admx.probe".to_owned(),
        group: String::new(),
        phase: Phase::Specialize,
        title: String::new(),
        level: Level::Optional,
        default: false,
        tags: Vec::new(),
        doc: String::new(),
        summary: String::new(),
        effect: String::new(),
        risk: String::new(),
        versions: String::new(),
        rollback: String::new(),
        verify: String::new(),
        note: String::new(),
        params: Default::default(),
        requires: Vec::new(),
        conflicts: Vec::new(),
        actions: Vec::new(),
    };
    if check_action(&probe, &action).is_err() {
        return Err("its name or its value holds unsafe characters".to_owned());
    }
    let literal = action.literal_fields();
    let filled = action.placeholder_fields();
    let texts = literal
        .iter()
        .map(|(_, t)| *t)
        .chain(filled.iter().map(|(_, t)| t.as_str()));
    if texts
        .into_iter()
        .any(|t| !check::placeholders(t).is_empty())
    {
        return Err(
            "a word in braces in its key, name or value would be read as a parameter".to_owned(),
        );
    }
    Ok(action)
}

/// The last segment of a key.
fn last_segment(path: &str) -> &str {
    path.trim_end_matches('\\')
        .rsplit('\\')
        .next()
        .unwrap_or(path)
}

/// A text of a rule from a text of a file: no control character but a line break, cut to the
/// limit.
fn clean(text: &str, limit: usize) -> String {
    cut(text.trim(), limit)
}

/// The rules of a policy, one a kind of key (the machine, the default user profile and the other
/// users, the current user), each with the id it asks for; the values a catalog cannot hold go
/// to `left_out`.
fn rules_of(
    piece: Piece,
    file_id: &str,
    into: &str,
    used: &[String],
    left_out: &mut Vec<(String, String)>,
) -> Vec<Rule> {
    let mut parts: Vec<(Class, Vec<Action>)> = Vec::new();
    let mut values: Vec<(String, String)> = Vec::new();
    let mut first_key: Option<String> = None;
    for (n, item) in &piece.items {
        let line = format!("line {n}");
        match item {
            Item::Key { path, delete: true } => left_out.push((
                line,
                format!("the deletion of the key {path}: a catalog removes values, not keys"),
            )),
            Item::Key {
                path,
                delete: false,
            } => {
                first_key.get_or_insert_with(|| path.clone());
                if !used.iter().any(|u| u.eq_ignore_ascii_case(path)) {
                    left_out.push((
                        line,
                        format!("the key {path} has no value: a catalog holds values"),
                    ));
                }
            }
            Item::Value { key: None, .. } => {
                left_out.push((line, "a value outside a key".to_owned()));
            }
            Item::Value {
                key: Some((_, true)),
                ..
            } => left_out.push((line, "a value under a deleted key".to_owned())),
            Item::Value {
                key: Some((path, false)),
                name,
                data,
            } => {
                first_key.get_or_insert_with(|| path.clone());
                values.push((path.clone(), name.clone()));
                match action_of(path, name, data.as_ref()) {
                    Ok(action) => {
                        let class = Class::of(action.registry_path().unwrap_or_default());
                        match parts.iter_mut().find(|(c, _)| *c == class) {
                            Some((_, actions)) => actions.push(action),
                            None => parts.push((class, vec![action])),
                        }
                    }
                    Err(why) => left_out.push((line, why)),
                }
            }
        }
    }
    let notes = &piece.notes;
    let title = if !notes.title.trim().is_empty() {
        notes.title.clone()
    } else if let [(path, name)] = values.as_slice() {
        if name.is_empty() {
            last_segment(path).to_owned()
        } else {
            name.clone()
        }
    } else if let Some(path) = &first_key {
        last_segment(path).to_owned()
    } else {
        piece.id.clone().unwrap_or_default()
    };
    if parts.is_empty() {
        if !notes.title.trim().is_empty() || piece.id.is_some() {
            left_out.push((title, "no value a catalog holds".to_owned()));
        }
        return Vec::new();
    }
    let base = match &piece.id {
        Some(id) if import_id(id).is_ok() => id.clone(),
        Some(id) => format!("admx.{}.{}", slug(file_id), slug(id)),
        None => format!("admx.{}.{}", slug(file_id), slug(&title)),
    };
    let mut note = notes.note.trim().to_owned();
    for more in &piece.more {
        if !note.is_empty() {
            note.push('\n');
        }
        note.push_str(more);
    }
    parts.sort_by_key(|(c, _)| Class::ALL.iter().position(|x| x == c));
    let users = parts.iter().any(|(c, _)| *c == Class::DefaultUser);
    parts
        .into_iter()
        .enumerate()
        .map(|(k, (class, actions))| {
            let suffix = match class {
                _ if k == 0 => "",
                Class::CurrentUser if users => "-current-user",
                _ => "-user",
            };
            let mut id = format!("{base}{suffix}");
            if import_id(&id).is_err() {
                id = format!("admx.{}.{}{suffix}", slug(file_id), slug(&title));
            }
            Rule {
                id,
                group: into.to_owned(),
                phase: class.phase(),
                title: clean(&title.replace(['\n', '\r'], " "), 300),
                level: notes.level.unwrap_or(Level::Optional),
                default: false,
                tags: notes
                    .tags
                    .iter()
                    .take(30)
                    .map(|t| clean(&t.replace('\n', " "), 80))
                    .collect(),
                doc: String::new(),
                summary: clean(&notes.summary, SUMMARY_MAX),
                effect: clean(&notes.effect, SUMMARY_MAX),
                risk: clean(&notes.risk, SUMMARY_MAX),
                versions: clean(&notes.versions, SUMMARY_MAX),
                rollback: clean(&notes.rollback, SUMMARY_MAX),
                verify: clean(&notes.verify, SUMMARY_MAX),
                note: clean(&note, SUMMARY_MAX),
                params: Default::default(),
                requires: Vec::new(),
                conflicts: Vec::new(),
                actions,
            }
        })
        .collect()
}

/// Puts a rule of an import into a file: a new rule under a free id, or in place of the rule of
/// its id with the same actions, whose texts it updates (the texts it lacks stay) and whose place,
/// links and level stay unless the import names a level. Whether it replaced one.
fn place(file: &mut CatalogFile, mut rule: Rule, level_named: bool) -> bool {
    let base = rule.id.clone();
    let mut n = 2;
    loop {
        match file.rules.iter_mut().find(|r| r.id == rule.id) {
            None => {
                file.rules.push(rule);
                return false;
            }
            Some(old) if old.actions == rule.actions => {
                let keep = |new: &mut String, old: &String| {
                    if new.is_empty() {
                        new.clone_from(old);
                    }
                };
                keep(&mut rule.title, &old.title);
                keep(&mut rule.summary, &old.summary);
                keep(&mut rule.effect, &old.effect);
                keep(&mut rule.risk, &old.risk);
                keep(&mut rule.versions, &old.versions);
                keep(&mut rule.rollback, &old.rollback);
                keep(&mut rule.verify, &old.verify);
                keep(&mut rule.note, &old.note);
                keep(&mut rule.doc, &old.doc);
                if rule.tags.is_empty() {
                    rule.tags.clone_from(&old.tags);
                }
                if !level_named {
                    rule.level = old.level;
                }
                rule.group.clone_from(&old.group);
                rule.default = old.default;
                rule.requires = std::mem::take(&mut old.requires);
                rule.conflicts = std::mem::take(&mut old.conflicts);
                *old = rule;
                return true;
            }
            Some(_) => {
                rule.id = format!("{base}-{n}");
                n += 1;
            }
        }
    }
}

/// The root of the tree a group of a file is under, `None` when its chain of parents leaves the
/// file or goes round.
fn root_of<'a>(file: &'a CatalogFile, group: &'a str) -> Option<&'a str> {
    let mut next = group;
    for _ in 0..=file.groups.len() {
        if TREE_ROOTS.contains(&next) {
            return Some(next);
        }
        next = file
            .groups
            .iter()
            .find(|g| g.id == next)?
            .parent
            .as_deref()?;
    }
    None
}

impl CatalogFile {
    /// Imports a registry file (named `source`, for the notes of what is left out) into the group
    /// `into` of the file: every policy it holds becomes a rule of its registry values there, flat,
    /// described by its comments (`regfile::RuleNotes`). A policy of the machine and of the users
    /// is two rules (the second with `-user` in its id), each with the phase of its keys. A rule
    /// of an id the file has with the same actions replaces it; another one takes a free id
    /// (`-2`, `-3`). What a catalog cannot hold is left out with its reason, also in `skipped`.
    /// The whole file is checked and a failure changes nothing.
    pub fn import_reg(
        &mut self,
        reg: &RegFile,
        source: &str,
        into: &str,
    ) -> Result<RegImport, String> {
        if !self.groups.iter().any(|g| g.id == into) {
            return Err(format!("the file has no group {into}"));
        }
        let mut left_out = Vec::new();
        let pieces = pieces(reg, &mut left_out);
        let used: Vec<String> = pieces
            .iter()
            .flat_map(|p| &p.items)
            .filter_map(|(_, item)| match item {
                Item::Value {
                    key: Some((path, false)),
                    ..
                } => Some(path.clone()),
                _ => None,
            })
            .collect();
        let mut made: Vec<(Rule, bool)> = Vec::new();
        for piece in pieces {
            let level_named = piece.notes.level.is_some();
            let rules = rules_of(piece, &self.id, into, &used, &mut left_out);
            made.extend(rules.into_iter().map(|r| (r, level_named)));
        }
        if root_of(self, into) != Some(ROOT_POLICIES)
            && let Some((rule, named)) = made.first()
        {
            let mut trial = self.clone();
            place(&mut trial, rule.clone(), *named);
            trial.check()?;
        }
        let mut result = RegImport::default();
        let mut next = self.clone();
        for (rule, named) in &made {
            result.replaced += usize::from(place(&mut next, rule.clone(), *named));
            result.rules += 1;
        }
        if next.check().is_err() {
            // One rule the checks refuse leaves out only itself.
            result = RegImport::default();
            next = self.clone();
            for (rule, named) in made {
                let mut trial = next.clone();
                let title = rule.title.clone();
                let replaced = place(&mut trial, rule, named);
                match trial.check() {
                    Ok(()) => {
                        next = trial;
                        result.rules += 1;
                        result.replaced += usize::from(replaced);
                    }
                    Err(e) => left_out.push((title, e)),
                }
            }
        }
        // The same file imported again names what it leaves out once.
        for (what, why) in &left_out {
            let entry = (format!("{source}: {what}"), why.clone());
            if !next.skipped.contains(&entry) {
                next.skipped.push(entry);
            }
        }
        result.left_out = left_out;
        *self = next;
        Ok(result)
    }
}

#[cfg(test)]
#[path = "regimport_tests.rs"]
mod tests;
