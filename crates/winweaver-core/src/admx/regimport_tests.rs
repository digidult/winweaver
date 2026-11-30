//! The tests of the import of registry files into a catalog file and of the moves of its policies
//! and groups.

use serde_json::Value;

use super::*;
use crate::admx::{Templates, to_catalog_file};
use crate::apply::{Op, Plan, Step};

fn mine() -> CatalogFile {
    to_catalog_file(&Templates::default(), "mine", "Mine", "", "now")
}

fn parse(lines: &[&str]) -> RegFile {
    RegFile::parse(&(lines.join("\r\n") + "\r\n")).unwrap()
}

fn rule<'a>(file: &'a CatalogFile, id: &str) -> &'a Rule {
    file.rules
        .iter()
        .find(|r| r.id == id)
        .unwrap_or_else(|| panic!("{id} in {:?}", ids(file)))
}

fn ids(file: &CatalogFile) -> Vec<&str> {
    file.rules.iter().map(|r| r.id.as_str()).collect()
}

fn dword(path: &str, name: &str, n: u32) -> Action {
    Action::Reg {
        path: path.to_owned(),
        name: name.to_owned(),
        kind: RegKind::DWord,
        value: Value::from(n),
        default: None,
        why: String::new(),
    }
}

/// A rule exported with every labelled field and a summary of two paragraphs comes back with
/// them: its id, its texts, its level, its values, the user part as a rule of its own.
#[test]
fn an_exported_rule_comes_back_with_its_fields() {
    let long = "A long first paragraph that the export wraps at one hundred characters, so the \
                import joins its lines again with a space between them and keeps it one paragraph.";
    let notes = RuleNotes {
        title: "Telemetry off".to_owned(),
        summary: format!("{long}\nThe second paragraph."),
        effect: "No data leaves the PC.".to_owned(),
        risk: "Some diagnostics stop.".to_owned(),
        note: "Checked on 24H2.".to_owned(),
        versions: "Windows 10 and 11".to_owned(),
        rollback: "Remove the value.".to_owned(),
        verify: "Read the value back.".to_owned(),
        tags: vec!["privacy".to_owned(), "telemetry".to_owned()],
        level: Some(Level::Recommended),
    };
    let step = |op| Step {
        rule: "admx.mine.telemetry".to_owned(),
        op,
    };
    let plan = Plan {
        format: String::new(),
        version: 1,
        nonce: String::new(),
        purpose: "apply".to_owned(),
        steps: vec![
            step(Op::SetValue {
                path: "HKLM:\\SOFTWARE\\Policies\\Mine".to_owned(),
                name: "Telemetry".to_owned(),
                kind: RegKind::DWord,
                data: Value::from(0),
            }),
            step(Op::SetValue {
                path: "HKU:\\UnattendDefault\\Software\\Mine".to_owned(),
                name: "Show".to_owned(),
                kind: RegKind::String,
                data: Value::from("no"),
            }),
        ],
        skipped: vec![("admx.other".to_owned(), "a script".to_owned())],
    };
    let exported = RegFile::from_plan_described(&plan, "Apply Mine", &|_| Some(notes.clone()));
    let text = exported.to_text();
    assert!(text.contains("; Effect: No data leaves the PC."), "{text}");
    assert!(text.contains("; Level: recommended"), "{text}");
    assert!(
        text.contains("\r\n;\r\n"),
        "an empty comment line parts the paragraphs"
    );
    let reg = RegFile::parse(&text).unwrap();
    let mut file = mine();
    let done = file.import_reg(&reg, "Apply.reg", "admx.mine").unwrap();
    assert_eq!((done.rules, done.replaced), (2, 0), "{:?}", done.left_out);
    assert_eq!(
        done.left_out,
        vec![("admx.other".to_owned(), "a script".to_owned())],
        "the header, the default user lines and the rules left to the scripts are no policy"
    );
    let machine = rule(&file, "admx.mine.telemetry");
    assert_eq!(machine.title, notes.title);
    assert_eq!(machine.summary, notes.summary);
    assert_eq!(machine.effect, notes.effect);
    assert_eq!(machine.risk, notes.risk);
    assert_eq!(machine.note, notes.note);
    assert_eq!(machine.versions, notes.versions);
    assert_eq!(machine.rollback, notes.rollback);
    assert_eq!(machine.verify, notes.verify);
    assert_eq!(machine.tags, notes.tags);
    assert_eq!(machine.level, Level::Recommended);
    assert_eq!(machine.phase, Phase::Specialize);
    assert_eq!(machine.group, "admx.mine");
    assert_eq!(
        machine.actions,
        vec![dword("HKLM:\\SOFTWARE\\Policies\\Mine", "Telemetry", 0)]
    );
    let user = rule(&file, "admx.mine.telemetry-user");
    assert_eq!(user.phase, Phase::DefaultUser);
    assert_eq!(user.title, notes.title);
    assert!(matches!(
        &user.actions[..],
        [Action::Reg { path, kind: RegKind::String, value, .. }]
            if path == "DU:\\Software\\Mine" && value == "no"
    ));
    assert_eq!(file.skipped.len(), 1);
    assert!(file.skipped[0].0.starts_with("Apply.reg: "));
}

/// A file written by a person: a comment block above a key or a value describes a policy, a block
/// with nothing right under it goes into a note, a key without a comment is a policy of its own.
#[test]
fn comments_of_a_person_describe_keys_and_values() {
    let reg = parse(&[
        "Windows Registry Editor Version 5.00",
        "",
        "; Settings of the office PCs",
        "",
        "; Turn off the tips",
        "; Windows shows no tips on the lock screen.",
        "; Risk: none",
        "[HKEY_LOCAL_MACHINE\\SOFTWARE\\Policies\\Microsoft\\Windows\\CloudContent]",
        "\"DisableSoftLanding\"=dword:00000001",
        "; Hide the consumer features",
        "; level: Baseline",
        "\"DisableWindowsConsumerFeatures\"=dword:00000001",
        "",
        "[HKEY_CURRENT_USER\\Software\\Mine]",
        "\"Text\"=\"hello\"",
        "\"Gone\"=-",
    ]);
    let mut file = mine();
    let done = file.import_reg(&reg, "office.reg", "admx.mine").unwrap();
    assert_eq!(done.rules, 3, "{:?} {:?}", done.left_out, ids(&file));
    assert!(done.left_out.is_empty(), "{:?}", done.left_out);
    let tips = rule(&file, "admx.mine.turn-off-the-tips");
    assert_eq!(tips.summary, "Windows shows no tips on the lock screen.");
    assert_eq!(tips.risk, "none");
    assert_eq!(tips.note, "Settings of the office PCs");
    assert_eq!(tips.actions.len(), 1);
    let hide = rule(&file, "admx.mine.hide-the-consumer-features");
    assert_eq!(hide.level, Level::Baseline);
    let path = "HKLM:\\SOFTWARE\\Policies\\Microsoft\\Windows\\CloudContent";
    assert_eq!(
        hide.actions,
        vec![dword(path, "DisableWindowsConsumerFeatures", 1)],
        "the value keeps the open key"
    );
    let user = rule(&file, "admx.mine.mine");
    assert_eq!(
        user.title, "Mine",
        "the last segment of a key of two values"
    );
    assert_eq!(user.phase, Phase::UserFirstLogon);
    assert!(matches!(
        &user.actions[..],
        [Action::Reg { path, .. }, Action::RegRemove { name, .. }]
            if path == "HKCU:\\Software\\Mine" && name == "Gone"
    ));
    assert!(file.groups.len() == 1, "flat: no group is made");
}

/// A comment a blank line parts from its key describes the key all the same; the comment above
/// another comment goes into the note.
#[test]
fn a_comment_describes_the_key_after_a_blank_line() {
    let reg = parse(&[
        "Windows Registry Editor Version 5.00",
        "",
        "; Tweaks of the lab",
        "",
        "; No lock screen",
        "",
        "[HKEY_LOCAL_MACHINE\\SOFTWARE\\Policies\\Microsoft\\Windows\\Personalization]",
        "\"NoLockScreen\"=dword:00000001",
    ]);
    let mut file = mine();
    let done = file.import_reg(&reg, "lab.reg", "admx.mine").unwrap();
    assert_eq!(done.rules, 1, "{:?} {:?}", done.left_out, ids(&file));
    let lock = rule(&file, "admx.mine.no-lock-screen");
    assert_eq!(lock.title, "No lock screen");
    assert_eq!(lock.note, "Tweaks of the lab");
    // The same file again leaves the list of what was left out as it is.
    let before = file.skipped.len();
    file.import_reg(&reg, "lab.reg", "admx.mine").unwrap();
    assert_eq!(file.skipped.len(), before);
}

/// Without a comment, every key is a policy, named after its only value or its last segment.
#[test]
fn a_file_without_comments_gives_a_policy_a_key() {
    let reg = parse(&[
        "Windows Registry Editor Version 5.00",
        "[HKEY_LOCAL_MACHINE\\SOFTWARE\\A]",
        "\"One\"=dword:00000001",
        "[HKEY_LOCAL_MACHINE\\SOFTWARE\\B]",
        "\"X\"=dword:00000001",
        "\"Y\"=dword:00000002",
    ]);
    let mut file = mine();
    let done = file.import_reg(&reg, "plain.reg", "admx.mine").unwrap();
    assert_eq!(done.rules, 2);
    assert_eq!(rule(&file, "admx.mine.one").title, "One");
    assert_eq!(rule(&file, "admx.mine.b").actions.len(), 2);
}

/// A file of regedit in its old format with every type a catalog holds, and the lines and types
/// it cannot hold left out with their reasons while the rest comes in.
#[test]
fn a_file_of_regedit_comes_in_and_the_rest_is_left_out() {
    let reg = parse(&[
        "REGEDIT4",
        "[HKEY_CLASSES_ROOT\\.mine]",
        "@=\"minefile\"",
        "[HKEY_USERS\\S-1-5-21\\Software\\Types]",
        "\"Path\"=hex(2):25,00,54,00,45,00,4d,00,50,00,25,00,00,00",
        "\"Lines\"=hex(7):61,00,00,00,62,00,00,00,00,00",
        "\"Big\"=hex(b):01,00,00,00,00,00,00,00",
        "\"Bytes\"=hex:01,ff",
        "\"Nothing\"=hex(0):",
        "\"Braces\"=\"{name}\"",
        "something else",
        "[-HKEY_LOCAL_MACHINE\\SOFTWARE\\Old]",
        "[HKEY_LOCAL_MACHINE\\SOFTWARE\\Empty]",
        "[HKEY_CURRENT_CONFIG\\Software\\X]",
        "\"Y\"=dword:00000001",
    ]);
    let mut file = mine();
    let done = file.import_reg(&reg, "regedit.reg", "admx.mine").unwrap();
    assert_eq!(done.rules, 2, "{:?}", done.left_out);
    let classes = rule(&file, "admx.mine.mine");
    assert!(matches!(
        &classes.actions[..],
        [Action::Reg { path, name, .. }] if path == "HKLM:\\SOFTWARE\\Classes\\.mine" && name.is_empty()
    ));
    assert_eq!(classes.phase, Phase::Specialize);
    let types = rule(&file, "admx.mine.types");
    assert_eq!(types.phase, Phase::DefaultUser);
    let kinds: Vec<RegKind> = types
        .actions
        .iter()
        .filter_map(|a| match a {
            Action::Reg { kind, .. } => Some(*kind),
            _ => None,
        })
        .collect();
    assert_eq!(
        kinds,
        vec![
            RegKind::ExpandString,
            RegKind::MultiString,
            RegKind::QWord,
            RegKind::Binary
        ]
    );
    let why: Vec<&str> = done.left_out.iter().map(|(_, w)| w.as_str()).collect();
    assert_eq!(done.left_out.len(), 6, "{why:?}");
    assert!(why.iter().any(|w| w.contains("REG_NONE")));
    assert!(why.iter().any(|w| w.contains("parameter")));
    assert!(why.contains(&"not read"));
    assert!(why.iter().any(|w| w.contains("deletion of the key")));
    assert!(why.iter().any(|w| w.contains("has no value")));
    assert!(why.iter().any(|w| w.contains("HKEY_CURRENT_CONFIG")));
    assert_eq!(file.skipped.len(), 6);
}

/// The import twice replaces the policies it made, with no copy; a policy of the same id and
/// other values takes a free id.
#[test]
fn an_import_again_replaces_its_policies() {
    let lines = [
        "Windows Registry Editor Version 5.00",
        "; First",
        "[HKEY_LOCAL_MACHINE\\SOFTWARE\\A]",
        "\"One\"=dword:00000001",
        "; Second",
        "[HKEY_LOCAL_MACHINE\\SOFTWARE\\B]",
        "\"Two\"=dword:00000002",
    ];
    let mut file = mine();
    file.import_reg(&parse(&lines), "a.reg", "admx.mine")
        .unwrap();
    let before = file.rules.len();
    let done = file
        .import_reg(&parse(&lines), "a.reg", "admx.mine")
        .unwrap();
    assert_eq!((done.rules, done.replaced), (2, 2));
    assert_eq!(file.rules.len(), before, "no copy");
    let mut other = lines;
    other[3] = "\"One\"=dword:00000005";
    let done = file
        .import_reg(&parse(&other), "a.reg", "admx.mine")
        .unwrap();
    assert_eq!((done.rules, done.replaced), (2, 1));
    assert!(
        ids(&file).contains(&"admx.mine.first-2"),
        "{:?}",
        ids(&file)
    );
}

/// An import into a group the file lacks fails and changes nothing.
#[test]
fn an_import_into_an_unknown_group_changes_nothing() {
    let reg = parse(&[
        "Windows Registry Editor Version 5.00",
        "[HKEY_LOCAL_MACHINE\\SOFTWARE\\A]",
        "\"One\"=dword:00000001",
    ]);
    let mut file = mine();
    let before = file.clone();
    assert!(file.import_reg(&reg, "a.reg", "admx.none").is_err());
    assert_eq!(file, before);
}

/// Policies move with their Disabled rules, groups with what they hold; a group never goes into
/// a group inside it, and a failure changes nothing.
#[test]
fn policies_and_groups_move_between_groups() {
    let mut file = mine();
    let a = file.new_group("admx.mine", "A").unwrap();
    let b = file.new_group(&a, "B").unwrap();
    let mut on = file.new_policy("admx.mine", "P").unwrap();
    on.actions = vec![dword("HKLM:\\SOFTWARE\\P", "On", 1)];
    let mut off = on.clone();
    off.id = format!("{}.off", on.id);
    off.actions = vec![dword("HKLM:\\SOFTWARE\\P", "On", 0)];
    let id = on.id.clone();
    file.put_rule(on).unwrap();
    file.put_rule(off).unwrap();
    let moved = file.move_into(std::slice::from_ref(&id), &[], &b).unwrap();
    assert_eq!(moved, 1);
    assert!(file.rules.iter().all(|r| r.group == b), "with its .off");
    let before = file.clone();
    assert!(file.move_into(&[], std::slice::from_ref(&a), &b).is_err());
    assert!(file.move_into(&[], std::slice::from_ref(&a), &a).is_err());
    assert!(
        file.move_into(std::slice::from_ref(&id), &[], ROOT_POLICIES)
            .is_err()
    );
    assert_eq!(file, before, "nothing changed");
    // A group and its child: the child stays under it.
    let moved = file
        .move_into(&[], &[a.clone(), b.clone()], ROOT_POLICIES)
        .unwrap();
    assert_eq!(moved, 1);
    let parent = |g: &str| {
        file.groups
            .iter()
            .find(|x| x.id == g)
            .unwrap()
            .parent
            .clone()
    };
    assert_eq!(parent(&a).as_deref(), Some(ROOT_POLICIES));
    assert_eq!(parent(&b), Some(a.clone()));
}
