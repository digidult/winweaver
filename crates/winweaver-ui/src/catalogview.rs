//! The tab of a catalog of policy templates (`docs/spec/01-ui.md` section 8): an import, or a
//! catalog file opened like any document without importing it. Its tree has the rows of a profile
//! but no check boxes; the detail shows a policy, its parameters and registry values. The search
//! of the tab filters the policies.

use std::collections::HashSet;
use std::path::PathBuf;

use eframe::egui;
use winweaver_core::admx::CatalogFile;
use winweaver_core::catalog::{Group, Rule};
use winweaver_core::i18n::CatalogTexts;

use crate::ShellAct;
use crate::i18n::{tr, trf};
use crate::{Act, CatalogAct, ProfileAct, Search, style, tree, widgets};
use winweaver_core::catalog::search::SearchIndex;

/// An open tab of a catalog.
pub struct CatalogDoc {
    /// The id of the import, or of the file.
    pub id: String,
    /// The name when the tab was opened.
    pub name: String,
    /// A catalog file opened without importing it, and its path.
    pub file: Option<Box<CatalogFile>>,
    pub path: Option<PathBuf>,
    /// The selected rule.
    pub sel: Option<String>,
    /// The selected group, when no rule is.
    pub group: Option<String>,
    pub expanded: HashSet<String>,
    pub search: Search,
    /// The selected row is scrolled to the middle at the next frame.
    pub reveal: bool,
    /// The selected row follows into view at the next frame.
    pub follow: bool,
    /// The index of the full search of the file opened without importing it, with its language.
    pub index: std::cell::RefCell<Option<(String, SearchIndex)>>,
}

impl CatalogDoc {
    /// The tab of an import.
    pub fn new(file: &CatalogFile) -> Self {
        Self {
            id: file.id.clone(),
            name: file.name.clone(),
            file: None,
            path: None,
            sel: None,
            group: None,
            expanded: roots(file).map(|g| g.id.clone()).collect(),
            search: Search::default(),
            reveal: false,
            follow: false,
            index: std::cell::RefCell::default(),
        }
    }

    /// The tab of a catalog file that is not imported.
    pub fn from_file(file: CatalogFile, path: PathBuf) -> Self {
        let mut doc = Self::new(&file);
        doc.file = Some(Box::new(file));
        doc.path = Some(path);
        doc
    }

    /// The catalog the tab shows: its own file, or the import of the same id.
    pub fn catalog<'a>(&'a self, imports: &'a [CatalogFile]) -> Option<&'a CatalogFile> {
        match &self.file {
            Some(f) => Some(&**f),
            None => imports.iter().find(|f| f.id == self.id),
        }
    }
}

/// The groups of a file whose parent is outside it.
fn roots(file: &CatalogFile) -> impl Iterator<Item = &Group> {
    file.groups.iter().filter(|g| {
        !file
            .groups
            .iter()
            .any(|p| g.parent.as_deref() == Some(p.id.as_str()))
    })
}

pub(crate) fn group_title<'a>(file: &'a CatalogFile, lang: &str, group: &'a Group) -> &'a str {
    file.texts
        .get(lang)
        .and_then(|t| t.groups.get(&group.id))
        .and_then(|t| t.title.as_deref())
        .unwrap_or(&group.title)
}

/// The title and the summary of a policy of a file in a language, the English ones where the
/// file has none.
pub(crate) fn rule_texts<'a>(
    file: &'a CatalogFile,
    lang: &str,
    rule: &'a Rule,
) -> (&'a str, &'a str) {
    let text = file.texts.get(lang).and_then(|t| t.rules.get(&rule.id));
    (
        text.and_then(|t| t.title.as_deref()).unwrap_or(&rule.title),
        text.and_then(|t| t.summary.as_deref())
            .unwrap_or(&rule.summary),
    )
}

/// The translation of one policy of a file, in the form the cards of a rule read: every text of
/// the policy in the language, its parameters and their values too.
pub(crate) fn rule_translation(
    file: &CatalogFile,
    lang: &str,
    rule: &Rule,
) -> Option<CatalogTexts> {
    let text = file.texts.get(lang)?.rules.get(&rule.id)?;
    Some(CatalogTexts {
        code: lang.to_owned(),
        rules: std::iter::once((rule.id.clone(), text.clone())).collect(),
        ..CatalogTexts::default()
    })
}

/// The rules that hold every word of the search and the groups above them.
pub(crate) fn matches(
    file: &CatalogFile,
    index: &SearchIndex,
    words: &[String],
) -> (HashSet<String>, HashSet<String>) {
    let mut rules = HashSet::new();
    let mut groups = HashSet::new();
    for rule in &file.rules {
        if !index.matches(&rule.id, words) {
            continue;
        }
        rules.insert(rule.id.clone());
        let mut next = Some(rule.group.clone());
        while let Some(g) = next {
            if !groups.insert(g.clone()) {
                break;
            }
            next = file
                .groups
                .iter()
                .find(|x| x.id == g)
                .and_then(|x| x.parent.clone());
        }
    }
    (rules, groups)
}

/// What the search lets through: everything, or the matching rules and their groups.
pub(crate) struct Filter {
    pub(crate) words: bool,
    pub(crate) rules: HashSet<String>,
    pub(crate) groups: HashSet<String>,
}

/// A row of the tree of a catalog: a group or a policy.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TreeKey {
    Group(String),
    Rule(String),
}

/// How the rows of a catalog tree are drawn.
pub(crate) struct RowStyle<'a> {
    /// The language of the titles; the titles of the file for one it has no texts in.
    pub(crate) lang: &'a str,
    /// A search: only the groups and the rules it lets through, every group open.
    pub(crate) filter: Option<&'a Filter>,
    /// The count of the rules of a group at its right.
    pub(crate) counts: bool,
    /// A `.off` rule drawn muted.
    pub(crate) mute_off: bool,
    /// The marks of the rows of the editor: every row with a check box, on for a marked one;
    /// `None` for no check box.
    pub(crate) marks: Option<&'a HashSet<TreeKey>>,
}

/// The check box of a row: none outside the editor, on for a marked row.
fn mark(style: &RowStyle, key: TreeKey) -> tree::Check {
    match style.marks {
        None => tree::Check::None,
        Some(marks) if marks.contains(&key) => tree::Check::On,
        Some(_) => tree::Check::Off,
    }
}

/// The rows of the tree under a group: the group, the groups in it and its policies.
pub(crate) fn catalog_rows(
    rows: &mut Vec<tree::Row<TreeKey>>,
    file: &CatalogFile,
    expanded: &HashSet<String>,
    style: &RowStyle,
    group: &Group,
    depth: usize,
) {
    let filtered = style.filter.filter(|f| f.words);
    if filtered.is_some_and(|f| !f.groups.contains(&group.id)) {
        return;
    }
    let open = filtered.is_some() || expanded.contains(&group.id);
    let rules: Vec<&Rule> = file
        .rules
        .iter()
        .filter(|r| r.group == group.id)
        .filter(|r| filtered.is_none_or(|f| f.rules.contains(&r.id)))
        .collect();
    rows.push(tree::Row {
        key: TreeKey::Group(group.id.clone()),
        depth,
        title: group_title(file, style.lang, group).to_owned(),
        right: if style.counts {
            rules.len().to_string()
        } else {
            String::new()
        },
        check: mark(style, TreeKey::Group(group.id.clone())),
        open: Some(open),
        muted: false,
        icon: None,
        switch: None,
    });
    if !open {
        return;
    }
    for child in file
        .groups
        .iter()
        .filter(|g| g.parent.as_deref() == Some(group.id.as_str()))
    {
        catalog_rows(rows, file, expanded, style, child, depth + 1);
    }
    for rule in rules {
        rows.push(tree::Row {
            key: TreeKey::Rule(rule.id.clone()),
            depth: depth + 1,
            title: rule_texts(file, style.lang, rule).0.to_owned(),
            right: String::new(),
            check: mark(style, TreeKey::Rule(rule.id.clone())),
            open: None,
            muted: style.mute_off && rule.id.ends_with(".off"),
            icon: None,
            switch: None,
        });
    }
}

/// The tab: the tree on the left, the selected policy on the right.
#[allow(clippy::too_many_arguments)]
pub fn catalog_view(
    ui: &mut egui::Ui,
    file: &CatalogFile,
    doc: &CatalogDoc,
    catalog: &winweaver_core::catalog::Catalog,
    texts: Option<&CatalogTexts>,
    imports: &[CatalogFile],
    settings: &crate::Settings,
    acts: &mut Vec<Act>,
) {
    let lang = crate::i18n::current();
    let words = doc.search.words();
    let (rules, groups) = if words.is_empty() {
        (HashSet::new(), HashSet::new())
    } else if doc.file.is_some() {
        // A file opened without importing it never changes: its index stays while its language
        // does.
        let mut cache = doc.index.borrow_mut();
        if cache.as_ref().is_none_or(|(l, _)| *l != lang) {
            *cache = Some((lang.clone(), file.search_index(&lang)));
        }
        match cache.as_ref() {
            Some((_, index)) => matches(file, index, &words),
            None => (HashSet::new(), HashSet::new()),
        }
    } else {
        matches(file, &catalog.search_index(texts), &words)
    };
    let filter = Filter {
        words: !words.is_empty(),
        rules,
        groups,
    };
    let style = RowStyle {
        lang: &lang,
        filter: Some(&filter),
        counts: true,
        mute_off: false,
        marks: None,
    };
    let mut rows = Vec::new();
    for root in roots(file) {
        catalog_rows(&mut rows, file, &doc.expanded, &style, root, 0);
    }
    let key = match (&doc.sel, &doc.group) {
        (Some(r), _) => Some(TreeKey::Rule(r.clone())),
        (None, Some(g)) => Some(TreeKey::Group(g.clone())),
        _ => None,
    };
    let selected = key.and_then(|k| rows.iter().position(|r| r.key == k));
    let scroll = tree::Scroll::wanted(doc.reveal, doc.follow);
    if selected.is_none() && scroll != tree::Scroll::None {
        acts.push(Act::Shell(ShellAct::Revealed));
    }
    widgets::side_panel(ui, "catalog-tree", 380.0, |ui| {
        if filter.words && filter.rules.is_empty() {
            ui.weak(tr("Nothing matches the search."));
        }
        let id = egui::Id::new(("catalog-tree", doc.id.as_str()));
        let out = tree::show(ui, id, &rows, selected, scroll);
        for event in out.events {
            match event {
                tree::Event::Select(k) => acts.push(Act::Catalog(CatalogAct::Select(Some(k)))),
                tree::Event::Expand(TreeKey::Group(g), open) => {
                    acts.push(Act::Catalog(CatalogAct::Expand(g, open)));
                }
                _ => {}
            }
        }
        if out.moved {
            acts.push(Act::Shell(ShellAct::Follow));
        }
        if out.scrolled {
            acts.push(Act::Shell(ShellAct::Revealed));
        }
    });
    egui::CentralPanel::default().show(ui, |ui| {
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                detail(ui, file, &lang, doc, catalog, imports, settings, acts)
            });
    });
}

#[allow(clippy::too_many_arguments)]
fn detail(
    ui: &mut egui::Ui,
    file: &CatalogFile,
    lang: &str,
    doc: &CatalogDoc,
    catalog: &winweaver_core::catalog::Catalog,
    imports: &[CatalogFile],
    settings: &crate::Settings,
    acts: &mut Vec<Act>,
) {
    let Some(rule) = doc
        .sel
        .as_deref()
        .and_then(|id| file.rules.iter().find(|r| r.id == id))
    else {
        if let Some(group) = doc
            .group
            .as_deref()
            .and_then(|g| file.groups.iter().find(|x| x.id == g))
        {
            ui.heading(group_title(file, lang, group));
            crate::views::id_line(ui, &group.id);
            ui.weak(trf(
                "{n} policies",
                &[(
                    "n",
                    &file.rules.iter().filter(|r| r.group == group.id).count(),
                )],
            ));
            group_links(ui, file, lang, group, acts);
            return;
        }
        ui.heading(&file.name);
        ui.weak(trf(
            "{rules} rules, {skipped} skipped",
            &[
                ("rules", &file.rules.len()),
                ("skipped", &file.skipped.len()),
            ],
        ));
        if let Some(path) = &doc.path {
            ui.weak(trf(
                "Opened from {path}, not imported",
                &[("path", &path.display())],
            ));
        }
        ui.add_space(6.0);
        ui.label(tr("Select a policy in the tree."));
        return;
    };
    // The policy in the cards of the profile view: the head, the parameters, the description.
    let texts = rule_translation(file, lang, rule);
    let (title, _) = rule_texts(file, lang, rule);
    crate::views::header(ui, |ui| {
        ui.label(style::strong(ui, title, 18.0));
        crate::views::id_line(ui, &rule.id);
        ui.horizontal_wrapped(|ui| {
            let mechanism = winweaver_core::catalog::Catalog::mechanism(rule);
            style::chip(ui, tr(crate::views::mechanism_title(mechanism)), true);
            style::chip(ui, crate::views::phase_title(rule.phase), false);
            style::chip(ui, tr(crate::views::level_title(rule.level)), false);
        });
        if doc.file.is_none() {
            ui.add_space(8.0);
            if ui.button(tr("Show in the profile tree")).clicked() {
                acts.push(Act::Profile(ProfileAct::ShowInProfile(
                    file.id.clone(),
                    rule.id.clone(),
                )));
            }
        }
    });
    if !rule.params.is_empty() {
        crate::views::block(ui, |ui| {
            style::section_title(ui, tr("Parameters"));
            ui.add_space(4.0);
            egui::Grid::new(("catalog-params", rule.id.as_str()))
                .num_columns(2)
                .spacing([14.0, 6.0])
                .show(ui, |ui| {
                    for (name, param) in &rule.params {
                        ui.label(egui::RichText::new(name).monospace());
                        ui.label(match &texts {
                            Some(t) => t.param_title(rule, name),
                            None => param.title(),
                        });
                        ui.end_row();
                    }
                });
        });
    }
    let link = crate::views::RuleLink::Catalog(file);
    // The same policy in the other loaded imports.
    let others: Vec<&CatalogFile> = imports
        .iter()
        .filter(|f| f.id != file.id && f.rules.iter().any(|r| r.id == rule.id))
        .collect();
    if !others.is_empty() {
        crate::views::block(ui, |ui| {
            style::section_title(ui, tr("In other catalogs"));
            ui.add_space(4.0);
            for f in others {
                let text = trf("Show in the catalog {name}", &[("name", &f.name)]);
                if ui.link(text).clicked() {
                    acts.push(Act::Catalog(CatalogAct::OpenAt(
                        f.id.clone(),
                        rule.id.clone(),
                    )));
                }
            }
        });
    }
    crate::views::rule_description(ui, catalog, texts.as_ref(), rule, settings, link, acts);
}

/// The group above a group, the groups in it and its policies, as links of the tree of the tab.
fn group_links(
    ui: &mut egui::Ui,
    file: &CatalogFile,
    lang: &str,
    group: &Group,
    acts: &mut Vec<Act>,
) {
    let find = |id: &str| file.groups.iter().find(|g| g.id == id);
    if let Some(parent) = group.parent.as_deref().and_then(find) {
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.weak(tr("In the group"));
            if ui.link(group_title(file, lang, parent)).clicked() {
                acts.push(Act::Catalog(CatalogAct::Reveal(TreeKey::Group(
                    parent.id.clone(),
                ))));
            }
        });
    }
    let inside = Some(group.id.as_str());
    let children: Vec<&Group> = file
        .groups
        .iter()
        .filter(|g| g.parent.as_deref() == inside)
        .collect();
    let in_group = |r: &&Rule| r.group == group.id;
    let policies: Vec<&Rule> = file.rules.iter().filter(in_group).collect();
    if !children.is_empty() {
        ui.add_space(8.0);
        style::section_title(ui, tr("Groups in it"));
        ui.add_space(4.0);
        for g in children {
            if ui.link(group_title(file, lang, g)).clicked() {
                acts.push(Act::Catalog(CatalogAct::Reveal(TreeKey::Group(
                    g.id.clone(),
                ))));
            }
        }
    }
    if !policies.is_empty() {
        ui.add_space(8.0);
        style::section_title(ui, tr("Policies"));
        ui.add_space(4.0);
        for r in policies {
            if ui.link(rule_texts(file, lang, r).0).clicked() {
                acts.push(Act::Catalog(CatalogAct::Reveal(TreeKey::Rule(
                    r.id.clone(),
                ))));
            }
        }
    }
}
