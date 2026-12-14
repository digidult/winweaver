//! A catalog file (`.wwcatalog`): the rules and groups of one import, read, checked, changed
//! and written.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::catalog::search::SearchIndex;
use crate::catalog::{
    Action, Catalog, Group, Level, Param, Phase, ROOT_POLICIES, Rule, TREE_ROOTS, check, embedded,
};
use crate::i18n::{CatalogTexts, GroupText, RuleText};
use crate::jsonfile;

use super::rules::{cut, safe_key, safe_text, slug};
use super::{CATALOG_FORMAT, CATALOG_MAX, CATALOG_VERSION};

/// The texts of a catalog file in one language, in the form of the translation files of the
/// catalog: the texts of its groups and of its rules. A file of version 1 held a group as its
/// title and a rule as its title and summary; such a file is still read.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LangTexts {
    #[serde(default, deserialize_with = "groups_of")]
    pub groups: IndexMap<String, GroupText>,
    #[serde(default, deserialize_with = "rules_of")]
    pub rules: IndexMap<String, RuleText>,
}

fn groups_of<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<IndexMap<String, GroupText>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Either {
        Title(String),
        Text(GroupText),
    }
    let raw: IndexMap<String, Either> = IndexMap::deserialize(d)?;
    Ok(raw
        .into_iter()
        .map(|(id, e)| {
            let text = match e {
                Either::Title(title) => GroupText {
                    title: Some(title),
                    summary: None,
                },
                Either::Text(t) => t,
            };
            (id, text)
        })
        .collect())
}

fn rules_of<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<IndexMap<String, RuleText>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Either {
        Pair(String, String),
        Text(Box<RuleText>),
    }
    let raw: IndexMap<String, Either> = IndexMap::deserialize(d)?;
    Ok(raw
        .into_iter()
        .map(|(id, e)| {
            let text = match e {
                Either::Pair(title, summary) => RuleText {
                    title: Some(title),
                    summary: (!summary.is_empty()).then_some(summary),
                    ..RuleText::default()
                },
                Either::Text(t) => *t,
            };
            (id, text)
        })
        .collect())
}

/// The forms of a registry key a catalog writes: the machine, the default user profile, the user
/// of the first sign-in and the users.
const KEY_ROOTS: [&str; 4] = ["HKLM:\\", "DU:\\", "HKCU:\\", "HKU:\\"];

/// What `CatalogFile::copy_from` takes of another catalog file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyWhat<'a> {
    /// A policy (or its Disabled rule) with its Disabled rule `<id>.off`.
    Policy(&'a str),
    /// A group with the groups under it and their policies.
    Group(&'a str),
}

/// A catalog file: the rules and groups of one import of policy templates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CatalogFile {
    pub format: String,
    pub version: u32,
    pub kind: String,
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub windows: String,
    #[serde(default)]
    pub created: String,
    /// An example: a catalog file that comes with the program. It is listed among the imports
    /// and loaded only once the user turns it on, never because it is in the folder.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub example: bool,
    pub groups: Vec<Group>,
    pub rules: Vec<Rule>,
    /// Texts in other languages than English, by language code.
    #[serde(default)]
    pub texts: IndexMap<String, LangTexts>,
    /// Policies the import left out, and why.
    #[serde(default)]
    pub skipped: Vec<(String, String)>,
}

impl CatalogFile {
    /// Reads a catalog file (plain JSON) and checks every record.
    pub fn load(path: &Path) -> Result<Self, String> {
        let mut file: Self = jsonfile::read(path, CATALOG_MAX).map_err(|e| e.to_string())?;
        file.check()?;
        file.version = CATALOG_VERSION;
        Ok(file)
    }

    /// Reads the text of a catalog file under its name and checks every record, as `load`.
    pub fn parse(text: &str, name: &str) -> Result<Self, String> {
        if text.len() as u64 > CATALOG_MAX {
            return Err(format!("{name}: too large"));
        }
        let mut file: Self = jsonfile::parse(text, name).map_err(|e| e.to_string())?;
        file.check()?;
        file.version = CATALOG_VERSION;
        Ok(file)
    }

    /// The text of the file, as `save` writes it.
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        jsonfile::write_atomic(path, &self.to_json()).map_err(|e| e.to_string())
    }

    /// A new policy of the file, empty, in a group of it: the id `admx.<file>.<name>`, the phase of
    /// the machine, the level optional, as the editor and the MCP server start one.
    pub fn new_policy(&self, group: &str, name: &str) -> Result<Rule, String> {
        let id = format!("admx.{}.{}", slug(&self.id), slug(name));
        if self.rules.iter().any(|r| r.id == id) {
            return Err(format!("{id} is there already"));
        }
        if !self.groups.iter().any(|g| g.id == group) {
            return Err(format!("the file has no group {group}"));
        }
        Ok(Rule {
            id,
            group: group.to_owned(),
            phase: Phase::Specialize,
            title: cut(name.trim(), 300),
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
            params: IndexMap::new(),
            requires: Vec::new(),
            conflicts: Vec::new(),
            actions: Vec::new(),
        })
    }

    /// Puts a policy into the file, a new one or in place of the one of its id, and checks the
    /// whole file; when the check fails the file stays as it was.
    pub fn put_rule(&mut self, rule: Rule) -> Result<(), String> {
        let mut next = self.clone();
        match next.rules.iter_mut().find(|r| r.id == rule.id) {
            Some(r) => *r = rule,
            None => next.rules.push(rule),
        }
        next.check()?;
        *self = next;
        Ok(())
    }

    /// Puts a policy into the file with its translations by language code (they replace the ones
    /// it had), as `put_rule`: the whole file is checked and a failure changes nothing.
    pub fn put_rule_with_texts(
        &mut self,
        rule: Rule,
        texts: IndexMap<String, RuleText>,
    ) -> Result<(), String> {
        let mut next = self.clone();
        next.set_rule_texts(&rule.id, texts);
        next.put_rule(rule)?;
        *self = next;
        Ok(())
    }

    /// Puts a group in place of the group of its id, with its translations by language code; the
    /// whole file is checked and a failure changes nothing.
    pub fn put_group(
        &mut self,
        group: Group,
        texts: IndexMap<String, GroupText>,
    ) -> Result<(), String> {
        let mut next = self.clone();
        let id = group.id.clone();
        match next.groups.iter_mut().find(|g| g.id == id) {
            Some(g) => *g = group,
            None => return Err(format!("the file has no group {id}")),
        }
        next.set_group_texts(&id, texts);
        next.check()?;
        *self = next;
        Ok(())
    }

    /// Gives a policy of the file a new id, with its Disabled rule `<id>.off`: their ids, the
    /// rules of the file that need or conflict with them and their translations. The new id is an
    /// id of an import (`admx.` and the characters of an id) that no rule of the file has; the
    /// whole file is checked and a failure changes nothing. The pairs of the old and the new ids,
    /// none when the id stays.
    pub fn rename_rule(&mut self, old: &str, new: &str) -> Result<Vec<(String, String)>, String> {
        let base = old.strip_suffix(".off").unwrap_or(old);
        let new = new.trim();
        let new_base = new.strip_suffix(".off").unwrap_or(new);
        if !self.rules.iter().any(|r| r.id == base) {
            return Err(format!("the file has no policy {base}"));
        }
        if new_base == base {
            return Ok(Vec::new());
        }
        import_id(new_base)?;
        let mut pairs = vec![(base.to_owned(), new_base.to_owned())];
        let off = format!("{base}.off");
        if self.rules.iter().any(|r| r.id == off) {
            pairs.push((off, format!("{new_base}.off")));
        }
        if let Some((_, taken)) = pairs
            .iter()
            .find(|(_, n)| self.rules.iter().any(|r| r.id == *n))
        {
            return Err(format!("{taken} is there already"));
        }
        let mut next = self.clone();
        next.rename_rules(&pairs);
        next.check()?;
        *self = next;
        Ok(pairs)
    }

    /// Gives a group of the file a new id: its id, the parent of the groups in it, the group of
    /// its policies and its translations, as `rename_rule`.
    pub fn rename_group(&mut self, old: &str, new: &str) -> Result<(), String> {
        let new = new.trim();
        if !self.groups.iter().any(|g| g.id == old) {
            return Err(format!("the file has no group {old}"));
        }
        if new == old {
            return Ok(());
        }
        import_id(new)?;
        if self.groups.iter().any(|g| g.id == new) {
            return Err(format!("{new} is there already"));
        }
        let mut next = self.clone();
        next.rename_groups(&[(old.to_owned(), new.to_owned())]);
        next.check()?;
        *self = next;
        Ok(())
    }

    /// Gives the file a new id, and every id of its groups and rules that is `admx.<old id>` or
    /// starts with `admx.<old id>.` the new one in its place: the ids the program gives to a new
    /// catalog (`custom-1`) and to its policies (`admx.custom-1.<title>`) become names of the
    /// user. The new id is a word of the characters of an id without a dot; no other rule or
    /// group of the file may have a new id already. The pairs of the old and the new rule ids.
    pub fn rename_id(&mut self, new: &str) -> Result<Vec<(String, String)>, String> {
        let new = new.trim();
        if !check::is_safe_id(new) || new.contains('.') || new.len() > 80 {
            return Err(format!(
                "{new} is not an id: lower case letters, digits, hyphens and underscores"
            ));
        }
        if new == self.id {
            return Ok(Vec::new());
        }
        let (from, to) = (format!("admx.{}", self.id), format!("admx.{new}"));
        let moved = |id: &str| -> Option<String> {
            if id == from {
                return Some(to.clone());
            }
            let rest = id.strip_prefix(&from)?.strip_prefix('.')?;
            Some(format!("{to}.{rest}"))
        };
        let rules: Vec<(String, String)> = self
            .rules
            .iter()
            .filter_map(|r| Some((r.id.clone(), moved(&r.id)?)))
            .collect();
        let groups: Vec<(String, String)> = self
            .groups
            .iter()
            .filter_map(|g| Some((g.id.clone(), moved(&g.id)?)))
            .collect();
        let old_rules: HashSet<&str> = rules.iter().map(|(o, _)| o.as_str()).collect();
        let old_groups: HashSet<&str> = groups.iter().map(|(o, _)| o.as_str()).collect();
        let kept_rule = |id: &str| {
            self.rules
                .iter()
                .any(|r| r.id == id && !old_rules.contains(id))
        };
        let kept_group = |id: &str| {
            self.groups
                .iter()
                .any(|g| g.id == id && !old_groups.contains(id))
        };
        if let Some((_, taken)) = rules.iter().find(|(_, n)| kept_rule(n)) {
            return Err(format!("{taken} is there already"));
        }
        if let Some((_, taken)) = groups.iter().find(|(_, n)| kept_group(n)) {
            return Err(format!("{taken} is there already"));
        }
        let mut next = self.clone();
        next.id = new.to_owned();
        next.rename_rules(&rules);
        next.rename_groups(&groups);
        next.check()?;
        *self = next;
        Ok(rules)
    }

    /// Gives rules new ids everywhere in the file: their ids, the rules that need or conflict
    /// with them and their translations.
    fn rename_rules(&mut self, pairs: &[(String, String)]) {
        let map: HashMap<&str, &str> = pairs
            .iter()
            .map(|(o, n)| (o.as_str(), n.as_str()))
            .collect();
        let renamed = |id: &mut String| {
            if let Some(n) = map.get(id.as_str()) {
                *id = (*n).to_owned();
            }
        };
        for r in &mut self.rules {
            renamed(&mut r.id);
            r.requires.iter_mut().for_each(renamed);
            r.conflicts.iter_mut().for_each(renamed);
        }
        for lang in self.texts.values_mut() {
            lang.rules = std::mem::take(&mut lang.rules)
                .into_iter()
                .map(|(id, t)| (map.get(id.as_str()).map_or(id, |n| (*n).to_owned()), t))
                .collect();
        }
    }

    /// Gives groups new ids everywhere in the file: their ids, the parents of the groups, the
    /// groups of the rules and their translations.
    fn rename_groups(&mut self, pairs: &[(String, String)]) {
        let map: HashMap<&str, &str> = pairs
            .iter()
            .map(|(o, n)| (o.as_str(), n.as_str()))
            .collect();
        let renamed = |id: &mut String| {
            if let Some(n) = map.get(id.as_str()) {
                *id = (*n).to_owned();
            }
        };
        for g in &mut self.groups {
            renamed(&mut g.id);
            if let Some(p) = g.parent.as_mut() {
                renamed(p);
            }
        }
        for r in &mut self.rules {
            renamed(&mut r.group);
        }
        for lang in self.texts.values_mut() {
            lang.groups = std::mem::take(&mut lang.groups)
                .into_iter()
                .map(|(id, t)| (map.get(id.as_str()).map_or(id, |n| (*n).to_owned()), t))
                .collect();
        }
    }

    /// Takes a policy out of the file with its Disabled rule `<id>.off`, and the conflicts that
    /// name them.
    pub fn remove_rule(&mut self, id: &str) -> Result<(), String> {
        let base = id.strip_suffix(".off").unwrap_or(id).to_owned();
        let off = format!("{base}.off");
        let before = self.rules.len();
        self.rules.retain(|r| r.id != base && r.id != off);
        if self.rules.len() == before {
            return Err(format!("the file has no policy {id}"));
        }
        for r in &mut self.rules {
            r.conflicts.retain(|c| c != &base && c != &off);
        }
        Ok(())
    }

    /// Takes a group out of the file with every group under it, their policies, the conflicts
    /// that name those policies and the texts of all of them in other languages. The top group
    /// of the file (the one under the root of the policies) stays, since the file is the import;
    /// the count of the rules removed.
    pub fn remove_group(&mut self, id: &str) -> Result<usize, String> {
        let Some(group) = self.groups.iter().find(|g| g.id == id) else {
            return Err(format!("the file has no group {id}"));
        };
        if group.parent.as_deref() == Some(ROOT_POLICIES) || group.parent.is_none() {
            return Err("the top group of the file stays: remove the file instead".to_owned());
        }
        let mut gone: Vec<String> = vec![id.to_owned()];
        let mut i = 0;
        while i < gone.len() {
            let parent = gone[i].clone();
            gone.extend(
                self.groups
                    .iter()
                    .filter(|g| g.parent.as_deref() == Some(parent.as_str()))
                    .map(|g| g.id.clone()),
            );
            i += 1;
        }
        let rules: Vec<String> = self
            .rules
            .iter()
            .filter(|r| gone.contains(&r.group))
            .map(|r| r.id.clone())
            .collect();
        self.groups.retain(|g| !gone.contains(&g.id));
        self.rules.retain(|r| !rules.contains(&r.id));
        for r in &mut self.rules {
            r.conflicts.retain(|c| !rules.contains(c));
        }
        for texts in self.texts.values_mut() {
            texts.groups.retain(|g, _| !gone.contains(g));
            texts.rules.retain(|r, _| !rules.contains(r));
        }
        Ok(rules.len())
    }

    /// Copies a policy or a group of another catalog file into the group `into` of this one,
    /// so a catalog of only the policies needed can be made and passed on. A policy keeps its
    /// id (the same policy in two catalogs is one rule of the program, an alias in the other
    /// tree) and replaces a copy made before; a group is made again under `into` by its title,
    /// the groups under it too (a group of the same title there takes them), and the copied
    /// rules keep only the conflicts with rules of this file. Their texts in other languages
    /// come along. The whole file is checked and a failure changes nothing; the count of the
    /// policies copied.
    pub fn copy_from(
        &mut self,
        source: &CatalogFile,
        what: CopyWhat<'_>,
        into: &str,
    ) -> Result<usize, String> {
        let mut next = self.clone();
        if !next.groups.iter().any(|g| g.id == into) {
            return Err(format!("the file has no group {into}"));
        }
        // The groups of the source made again, each with the group of this file it became.
        let mut groups: Vec<(String, String)> = Vec::new();
        let rules: Vec<&Rule> = match what {
            CopyWhat::Policy(id) => {
                let base = id.strip_suffix(".off").unwrap_or(id);
                let off = format!("{base}.off");
                let found: Vec<&Rule> = source
                    .rules
                    .iter()
                    .filter(|r| r.id == base || r.id == off)
                    .collect();
                if found.is_empty() {
                    return Err(format!("the catalog has no policy {id}"));
                }
                found
            }
            CopyWhat::Group(gid) => {
                let Some(top) = source.groups.iter().find(|g| g.id == gid) else {
                    return Err(format!("the catalog has no group {gid}"));
                };
                let mut queue = vec![(top, into.to_owned())];
                while let Some((group, parent)) = queue.pop() {
                    let same = next.groups.iter().find(|x| {
                        x.parent.as_deref() == Some(parent.as_str()) && x.title == group.title
                    });
                    let made = match same {
                        Some(x) => x.id.clone(),
                        None => next.new_group(&parent, &group.title)?,
                    };
                    if let Some(g) = next.groups.iter_mut().find(|x| x.id == made) {
                        g.summary.clone_from(&group.summary);
                    }
                    for child in source
                        .groups
                        .iter()
                        .filter(|c| c.parent.as_deref() == Some(group.id.as_str()))
                    {
                        queue.push((child, made.clone()));
                    }
                    groups.push((group.id.clone(), made));
                }
                source
                    .rules
                    .iter()
                    .filter(|r| groups.iter().any(|(s, _)| *s == r.group))
                    .collect()
            }
        };
        let mut count = 0;
        for rule in rules {
            let mut copy = rule.clone();
            copy.group = groups
                .iter()
                .find(|(s, _)| *s == rule.group)
                .map_or_else(|| into.to_owned(), |(_, t)| t.clone());
            if !copy.id.ends_with(".off") {
                count += 1;
            }
            match next.rules.iter_mut().find(|r| r.id == copy.id) {
                Some(r) => *r = copy,
                None => next.rules.push(copy),
            }
            for (lang, texts) in &source.texts {
                if let Some(t) = texts.rules.get(&rule.id) {
                    let mine = next.texts.entry(lang.clone()).or_default();
                    mine.rules.insert(rule.id.clone(), t.clone());
                }
            }
        }
        for (from, to) in &groups {
            for (lang, texts) in &source.texts {
                if let Some(title) = texts.groups.get(from) {
                    let mine = next.texts.entry(lang.clone()).or_default();
                    mine.groups.insert(to.clone(), title.clone());
                }
            }
        }
        let ids: HashSet<String> = next.rules.iter().map(|r| r.id.clone()).collect();
        for rule in &mut next.rules {
            rule.conflicts.retain(|c| ids.contains(c));
        }
        next.check()?;
        *self = next;
        Ok(count)
    }

    /// Moves policies (each with its Disabled rule `<id>.off`) and groups (with what they hold)
    /// into the group `into`; a group may also go right under a root of the tree, as the form of
    /// a group allows, a policy only into a group of the file. A group never goes into itself or
    /// a group inside it, and one whose ancestor moves too stays under its ancestor. The whole
    /// file is checked and a failure changes nothing; the count of the policies and groups moved.
    pub fn move_into(
        &mut self,
        rules: &[String],
        groups: &[String],
        into: &str,
    ) -> Result<usize, String> {
        let root = TREE_ROOTS.contains(&into);
        if !root && !self.groups.iter().any(|g| g.id == into) {
            return Err(format!("the file has no group {into}"));
        }
        if root && !rules.is_empty() {
            return Err("a policy goes into a group of the file".to_owned());
        }
        let parent_of = |id: &str| {
            self.groups
                .iter()
                .find(|g| g.id == id)
                .and_then(|g| g.parent.clone())
        };
        // Whether a group is `top` or inside it.
        let inside = |group: &str, top: &str| {
            let mut next = Some(group.to_owned());
            for _ in 0..=self.groups.len() {
                match next {
                    Some(g) if g == top => return true,
                    Some(g) => next = parent_of(&g),
                    None => return false,
                }
            }
            false
        };
        let mut next = self.clone();
        let mut count = 0;
        for g in groups {
            if !self.groups.iter().any(|x| x.id == *g) {
                return Err(format!("the file has no group {g}"));
            }
            if inside(into, g) {
                return Err(format!(
                    "the group {g} cannot go into itself or into a group inside it"
                ));
            }
            let ancestor = groups
                .iter()
                .any(|a| a != g && parent_of(g).is_some_and(|p| inside(&p, a)));
            if ancestor {
                continue;
            }
            if let Some(x) = next.groups.iter_mut().find(|x| x.id == *g) {
                x.parent = Some(into.to_owned());
                count += 1;
            }
        }
        let mut moved: Vec<&str> = Vec::new();
        for id in rules {
            let base = id.strip_suffix(".off").unwrap_or(id);
            if moved.contains(&base) {
                continue;
            }
            let off = format!("{base}.off");
            let mut found = false;
            for r in next
                .rules
                .iter_mut()
                .filter(|r| r.id == base || r.id == off)
            {
                r.group = into.to_owned();
                found = true;
            }
            if !found {
                return Err(format!("the file has no policy {id}"));
            }
            moved.push(base);
            count += 1;
        }
        next.check()?;
        *self = next;
        Ok(count)
    }

    /// A new group of the file under one of its groups; its id.
    pub fn new_group(&mut self, parent: &str, title: &str) -> Result<String, String> {
        let title = title.trim();
        if title.is_empty() || !safe_text(title, 200) {
            return Err("a title of 1 to 200 safe characters is needed".to_owned());
        }
        if !self.groups.iter().any(|g| g.id == parent) {
            return Err(format!("the file has no group {parent}"));
        }
        let base = format!("{parent}.{}", slug(title));
        let mut id = base.clone();
        let mut n = 2;
        while self.groups.iter().any(|g| g.id == id) {
            id = format!("{base}-{n}");
            n += 1;
        }
        let order = 1000 + self.groups.len() as u32;
        self.groups.push(Group {
            id: id.clone(),
            title: title.to_owned(),
            order,
            summary: String::new(),
            parent: Some(parent.to_owned()),
        });
        Ok(id)
    }

    /// The checks of a catalog file: the ids of an import, every group under a root of the tree or
    /// a group of the file, the references to rules of the file or of the built-in catalog, the
    /// checks of the built-in catalog for every rule (its mechanism and its root, its parameters,
    /// its placeholders, never a parameter in code), safe texts for the registry and the answer
    /// file and keys of the forms a catalog writes. A rule without actions yet (a policy the
    /// editor just made) is only checked for its place.
    pub fn check(&self) -> Result<(), String> {
        if self.format != CATALOG_FORMAT || self.version > CATALOG_VERSION || self.kind != "admx" {
            return Err("not a catalog file of this version".to_owned());
        }
        let groups: HashSet<&str> = self.groups.iter().map(|g| g.id.as_str()).collect();
        for g in &self.groups {
            if !g.id.starts_with("admx.") || !check::is_safe_id(&g.id) {
                return Err(format!("the group id {} is not an import id", g.id));
            }
            match g.parent.as_deref() {
                Some(p) if TREE_ROOTS.contains(&p) || groups.contains(p) => {}
                _ => return Err(format!("the group {} has no parent in the file", g.id)),
            }
            // The chain of parents reaches a root of the tree: a cycle would hang the tree.
            let mut next = g.parent.as_deref();
            let mut steps = 0;
            while let Some(p) = next.filter(|p| !TREE_ROOTS.contains(p)) {
                steps += 1;
                if steps > self.groups.len() {
                    return Err(format!("the group {} is inside itself", g.id));
                }
                next = self
                    .groups
                    .iter()
                    .find(|x| x.id == p)
                    .and_then(|x| x.parent.as_deref());
            }
        }
        let builtin = embedded::cached();
        let known = |id: &str| builtin.is_some_and(|c| c.rule(id).is_some());
        let ids: HashSet<&str> = self.rules.iter().map(|r| r.id.as_str()).collect();
        for r in &self.rules {
            if !r.id.starts_with("admx.") || !check::is_safe_id(&r.id) {
                return Err(format!("the rule id {} is not an import id", r.id));
            }
            if !groups.contains(r.group.as_str()) {
                return Err(format!("the rule {} has no group in the file", r.id));
            }
            if let Some(other) = r
                .requires
                .iter()
                .chain(&r.conflicts)
                .find(|c| !ids.contains(c.as_str()) && !known(c))
            {
                return Err(format!(
                    "the rule {} refers to the unknown rule {other}",
                    r.id
                ));
            }
            for a in &r.actions {
                check_action(r, a)?;
            }
            for p in r.params.values() {
                let texts: Vec<&str> = match p {
                    Param::Enum { values, .. } => {
                        values.iter().filter_map(|v| v.value.as_str()).collect()
                    }
                    Param::Text { default, .. } => vec![default.as_str()],
                    Param::List { default, .. } => default.iter().map(String::as_str).collect(),
                    Param::Int { .. } => Vec::new(),
                };
                if texts.iter().any(|t| !safe_text(t, 16383)) {
                    return Err(format!("the rule {} has an unsafe parameter text", r.id));
                }
            }
        }
        for (code, lang) in &self.texts {
            if code.len() > 16 || !check::is_safe_id(code) {
                return Err(format!("{code} is not a language code"));
            }
            let groups = lang
                .groups
                .values()
                .flat_map(|g| [&g.title, &g.summary])
                .filter_map(|t| t.as_deref());
            let mut texts = groups.chain(lang.rules.values().flat_map(RuleText::all_texts));
            if texts.any(|t| !readable(t)) {
                return Err(format!("a text in {code} holds a control character"));
            }
        }
        let catalog = self.as_catalog()?;
        let written = self.rules.iter().filter(|r| !r.actions.is_empty());
        match check::check_rules(&catalog, written).into_iter().next() {
            Some(problem) => Err(problem),
            None => Ok(()),
        }
    }

    /// The file as a catalog of its own: the roots of the tree, its groups and its rules, whose
    /// references to the built-in catalog are left out. What the checks of the built-in catalog
    /// read.
    fn as_catalog(&self) -> Result<Catalog, String> {
        let ids: HashSet<&str> = self.rules.iter().map(|r| r.id.as_str()).collect();
        let mut groups: Vec<Group> = match embedded::cached() {
            Some(c) => c
                .groups()
                .iter()
                .filter(|g| TREE_ROOTS.contains(&g.id.as_str()))
                .cloned()
                .collect(),
            None => Vec::new(),
        };
        groups.extend(self.groups.iter().cloned());
        let rules = self
            .rules
            .iter()
            .map(|r| {
                let mut r = r.clone();
                r.requires.retain(|c| ids.contains(c.as_str()));
                r.conflicts.retain(|c| ids.contains(c.as_str()));
                r
            })
            .collect();
        Catalog::from_parts("file", groups, rules).map_err(|e| e.to_string())
    }

    /// The rules of the file that run code of their own during the installation or on this PC:
    /// scripts, commands and programs, and settings of the answer file, which can run commands
    /// too. An import of such a file asks first, and an MCP client never writes them.
    pub fn code_rules(&self) -> Vec<&Rule> {
        self.rules.iter().filter(|r| r.runs_code()).collect()
    }

    /// Sets the translations of a rule of the file by language code; a language without a text
    /// for the rule leaves it out, and a language without any text leaves the file.
    pub fn set_rule_texts(&mut self, id: &str, texts: IndexMap<String, RuleText>) {
        for lang in self.texts.values_mut() {
            lang.rules.shift_remove(id);
        }
        for (code, text) in texts.into_iter().filter(|(_, t)| !t.is_empty()) {
            let lang = self.texts.entry(code).or_default();
            lang.rules.insert(id.to_owned(), text);
        }
        self.texts
            .retain(|_, l| !l.groups.is_empty() || !l.rules.is_empty());
    }

    /// Sets the translations of a group of the file by language code, as `set_rule_texts`.
    pub fn set_group_texts(&mut self, id: &str, texts: IndexMap<String, GroupText>) {
        for lang in self.texts.values_mut() {
            lang.groups.shift_remove(id);
        }
        let empty = GroupText::default();
        for (code, text) in texts.into_iter().filter(|(_, t)| *t != empty) {
            let lang = self.texts.entry(code).or_default();
            lang.groups.insert(id.to_owned(), text);
        }
        self.texts
            .retain(|_, l| !l.groups.is_empty() || !l.rules.is_empty());
    }

    /// The index of the full search of the rules of the file in a language: their fields, the
    /// titles of their groups and their texts in the language.
    pub fn search_index(&self, lang: &str) -> SearchIndex {
        let texts = self.texts.get(lang);
        let groups = |rule: &Rule| {
            let mut out = Vec::new();
            let mut next = Some(rule.group.as_str());
            let mut steps = 0;
            while let Some(id) = next {
                let Some(g) = self.groups.iter().find(|g| g.id == id) else {
                    break;
                };
                out.push(g.title.clone());
                let own = texts.and_then(|t| t.groups.get(id));
                if let Some(t) = own.and_then(|t| t.title.as_deref()) {
                    out.push(t.to_owned());
                }
                steps += 1;
                if steps > self.groups.len() {
                    break;
                }
                next = g.parent.as_deref();
            }
            out
        };
        SearchIndex::of_rules(&self.rules, groups, |rule| {
            texts.and_then(|t| t.rules.get(&rule.id))
        })
    }

    /// The translation of the file into a language, in the form of the translations of the
    /// catalog; `None` for a language the file has no texts in.
    pub fn catalog_texts(&self, code: &str) -> Option<CatalogTexts> {
        let lang = self.texts.get(code)?;
        Some(CatalogTexts {
            code: code.to_owned(),
            groups: lang.groups.clone(),
            rules: lang.rules.clone(),
            ..CatalogTexts::default()
        })
    }
}

/// The checks of an action of a catalog file beyond the ones of the built-in catalog: the forms
/// of its registry keys and safe texts where the registry, a script or the answer file takes
/// them.
pub(super) fn check_action(r: &Rule, a: &Action) -> Result<(), String> {
    let unsafe_text = || Err(format!("the rule {} writes an unsafe text", r.id));
    let texts: Vec<&str> = match a {
        Action::Reg {
            path, name, value, ..
        } => {
            let mut texts = vec![name.as_str()];
            match value {
                Value::Number(_) => {}
                Value::String(s) => texts.push(s),
                Value::Array(items) if items.iter().all(Value::is_string) => {
                    texts.extend(items.iter().filter_map(Value::as_str));
                }
                // The bytes of a binary value.
                Value::Array(items)
                    if items.iter().all(|v| v.as_u64().is_some_and(|b| b < 256)) => {}
                _ => {
                    return Err(format!(
                        "the rule {} writes a value of an unknown shape",
                        r.id
                    ));
                }
            }
            check_key(r, path)?;
            texts
        }
        Action::RegRemove { path, name, .. } => {
            check_key(r, path)?;
            vec![name.as_str()]
        }
        Action::RegList { path, prefix, .. } => {
            check_key(r, path)?;
            vec![prefix.as_str()]
        }
        Action::XmlSetting {
            pass,
            component,
            path,
            value,
        } => vec![pass.as_str(), component, path, value],
        Action::XmlOobe { element, value } => vec![element.as_str(), value],
        Action::XmlPeCommand {
            command,
            description,
        }
        | Action::XmlSpecializeCommand {
            command,
            description,
        } => vec![command.as_str(), description],
        Action::Service { name, .. } | Action::Feature { name, .. } => vec![name.as_str()],
        Action::Exe { file, args } => std::iter::once(file.as_str())
            .chain(args.iter().map(String::as_str))
            .collect(),
        Action::Capability { pattern } => vec![pattern.as_str()],
        Action::Appx { names } => names.iter().map(String::as_str).collect(),
        // The lines of a script may hold tabs; a line break inside a line is refused.
        Action::Ps { script } => {
            if script
                .lines()
                .iter()
                .any(|l| !safe_text(&l.replace('\t', " "), 16383))
            {
                return unsafe_text();
            }
            Vec::new()
        }
    };
    if texts.iter().any(|t| !safe_text(t, 16383)) {
        return unsafe_text();
    }
    Ok(())
}

/// Whether a text is an id of an import: `admx.` and the characters of an id after it, within
/// the length of an id.
pub(super) fn import_id(id: &str) -> Result<(), String> {
    let rest = id.strip_prefix("admx.").unwrap_or_default();
    if rest.is_empty() || !check::is_safe_id(id) || id.len() > 200 || id.ends_with('.') {
        return Err(format!(
            "{id} is not an id of an import: admx. and lower case letters, digits, dots, hyphens and underscores"
        ));
    }
    Ok(())
}

/// A text of a translation: within the limit, no control character but a line break and a tab.
fn readable(text: &str) -> bool {
    text.chars().count() <= 16383
        && !text
            .chars()
            .any(|c| c.is_control() && c != '\n' && c != '\t')
}

/// A registry key of a catalog: one of its forms (`HKLM:\`, `DU:\`, `HKCU:\`, `HKU:\`) and a
/// safe key after it.
fn check_key(r: &Rule, path: &str) -> Result<(), String> {
    let key = KEY_ROOTS.iter().find_map(|root| path.strip_prefix(root));
    if key.is_some_and(safe_key) {
        Ok(())
    } else {
        Err(format!(
            "the rule {} writes an unsafe registry key or value name",
            r.id
        ))
    }
}
