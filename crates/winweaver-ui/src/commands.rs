//! The command bar of each tab as data: the window draws the items, the menu and the keyboard
//! name their keys, and every key text lives here once.

#[cfg(feature = "pc")]
use winweaver_core::users::Operation;
#[cfg(feature = "full")]
use ww::commands::{cmd, cmd_if, when};
use ww::commands::{keyed, toggle};

#[cfg(feature = "mcp")]
use crate::McpAct;
use crate::i18n::tr;
use crate::{Act, Doc, FileAct, ProfileAct, Shell, ShellAct, ShellDoc, WinWeaver, icons};
#[cfg(feature = "full")]
use crate::{
    CatalogAct, CatalogRef, DiffAct, ImportAct, PolAct, RegFileAct, RegistryAct, ScriptKind,
    UsersAct, regfileview, regview,
};

/// The keys of the commands of WinWeaver beyond the ones of WW, each named once.
pub mod keys {
    use eframe::egui::{Key, Modifiers};

    pub use ww::keys::*;

    #[cfg(not(target_arch = "wasm32"))]
    pub const GUIDE: Keys = Keys::new("F1", Modifiers::NONE, Key::F1);
    /// A browser opens its own help at F1; Alt+I is free in Chrome, Edge and Firefox, also with
    /// the access keys of its Russian and Ukrainian menus.
    #[cfg(target_arch = "wasm32")]
    pub const GUIDE: Keys = Keys::new("Alt+I", Modifiers::ALT, Key::I);
    pub const CHECK: Keys = Keys::new("F7", Modifiers::NONE, Key::F7);
    pub const BUILD: Keys = Keys::new("F9", Modifiers::NONE, Key::F9);
    #[cfg(feature = "full")]
    pub const BOOKMARK: Keys = Keys::new("Ctrl+B", Modifiers::CTRL, Key::B);
    pub const FOLD: Keys = Keys::new("Ctrl+D", Modifiers::CTRL, Key::D);
    pub const BACK: Keys = Keys::new("Alt+Left", Modifiers::ALT, Key::ArrowLeft);
    pub const FORWARD: Keys = Keys::new("Alt+Right", Modifiers::ALT, Key::ArrowRight);
    #[cfg(feature = "full")]
    pub const RENAME: Keys = Keys::new("F2", Modifiers::NONE, Key::F2);
}

/// An item of the command bar of WinWeaver.
pub type Item = ww::commands::Item<Act>;

/// The menus of the command bar.
#[cfg(feature = "full")]
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Menu {
    ThisPc,
    CompareProfile,
    Catalogs,
    CompareCatalog,
    RegFileApply,
    Pol,
    CopyTo,
    PolRoot,
    ToRegFile,
    ToCatalog,
}

#[cfg(feature = "full")]
impl Menu {
    const ALL: [Menu; 10] = [
        Menu::ThisPc,
        Menu::CompareProfile,
        Menu::Catalogs,
        Menu::CompareCatalog,
        Menu::RegFileApply,
        Menu::Pol,
        Menu::CopyTo,
        Menu::PolRoot,
        Menu::ToRegFile,
        Menu::ToCatalog,
    ];

    /// The menu by the number of its button.
    pub fn from_id(id: usize) -> Option<Menu> {
        Self::ALL.get(id).copied()
    }

    /// The button of the command bar that opens the menu, with the least width of the menu.
    pub fn item(self) -> Item {
        let (icon, label, width) = match self {
            Menu::ThisPc => {
                let (icon, label) = this_pc_title();
                (icon, label, 300.0)
            }
            Menu::CompareProfile => (icons::COMPARE, tr("Compare"), 220.0),
            Menu::Catalogs => (icons::PACKAGE, tr("Catalogs"), 300.0),
            Menu::CompareCatalog => (icons::COMPARE, tr("Compare"), 300.0),
            Menu::RegFileApply => (icons::THIS_PC, tr("Apply to this PC"), 280.0),
            Menu::Pol => (icons::SCRIPT, tr("Group Policy"), 280.0),
            Menu::CopyTo => (icons::DUPLICATE, tr("Copy to"), 280.0),
            Menu::PolRoot => (icons::REGISTRY, tr("Root"), 300.0),
            Menu::ToRegFile => (icons::PAGE, tr("To .reg"), 300.0),
            Menu::ToCatalog => (icons::PACKAGE, tr("To a catalog"), 280.0),
        };
        ww::commands::menu(icon, label, width, self as usize)
    }
}

#[cfg(feature = "full")]
/// The icon and the name of the menu This PC: with the feature pc it reads, checks and changes
/// this PC; without it (a browser) it saves the scripts and the registry files to run on a PC.
pub(crate) fn this_pc_title() -> (&'static str, &'static str) {
    if cfg!(feature = "pc") {
        (icons::THIS_PC, tr("This PC"))
    } else {
        (icons::SCRIPT, tr("Scripts"))
    }
}

/// The items without a separator at the start, at the end or after another one: the items left
/// out where an act needs this PC leave none behind.
#[cfg(feature = "full")]
fn tidy(items: Vec<Item>) -> Vec<Item> {
    let mut out: Vec<Item> = Vec::with_capacity(items.len());
    for item in items {
        let separator = matches!(item, Item::Separator);
        if separator && out.last().is_none_or(|l| matches!(l, Item::Separator)) {
            continue;
        }
        out.push(item);
    }
    if matches!(out.last(), Some(Item::Separator)) {
        out.pop();
    }
    out
}

fn new_profile() -> Item {
    keyed(icons::NEW, tr("New"), &keys::NEW, FileAct::NewProfile(None))
}

fn open() -> Item {
    keyed(icons::OPEN, tr("Open"), &keys::OPEN, ShellAct::Open)
}

fn save() -> Item {
    keyed(icons::SAVE, tr("Save"), &keys::SAVE, ShellAct::Save)
}

/// The switch of a profile tab that shows only the rules that are on.
fn only_on(shell: &Shell<WinWeaver>) -> Item {
    let on = matches!(shell.active_doc(), Some(Doc::Profile(d)) if d.only_on);
    toggle(icons::ONLY_ON, tr("Only on"), on, ProfileAct::OnlyOn)
}

#[cfg(feature = "full")]
fn save_as() -> Item {
    keyed(icons::SAVE, tr("Save as"), &keys::SAVE_AS, ShellAct::SaveAs)
}

impl WinWeaver {
    /// The command bar of the active tab in the light edition: the profile alone.
    #[cfg(not(feature = "full"))]
    pub(crate) fn tab_commands(&self, shell: &Shell<WinWeaver>) -> Vec<Item> {
        match shell.docs.get(shell.active) {
            Some(Doc::Profile(_)) => vec![
                new_profile(),
                open(),
                save(),
                Item::Separator,
                keyed(icons::CHECK, tr("Check"), &keys::CHECK, ProfileAct::Check),
                keyed(icons::HAMMER, tr("Build"), &keys::BUILD, ProfileAct::Build),
                Item::Separator,
                only_on(shell),
            ],
            Some(Doc::Shell(ShellDoc::Settings(_))) => Vec::new(),
            _ => vec![new_profile(), open()],
        }
    }

    /// Whether the diff in front changes a rule a PC can apply.
    #[cfg(feature = "full")]
    fn diff_applicable(&self, shell: &Shell<WinWeaver>) -> bool {
        match shell.docs.get(shell.active) {
            Some(Doc::Diff(d)) => {
                let ids: Vec<String> = d.diff.rules.keys().cloned().collect();
                winweaver_core::export::applicable(&self.catalog, &ids)
            }
            _ => false,
        }
    }

    /// The command bar of the active tab, in its order; without the feature pc (a browser) the
    /// commands that need this PC are left out.
    #[cfg(feature = "full")]
    pub(crate) fn tab_commands(&self, shell: &Shell<WinWeaver>) -> Vec<Item> {
        tidy(self.all_tab_commands(shell))
    }

    #[cfg(feature = "full")]
    fn all_tab_commands(&self, shell: &Shell<WinWeaver>) -> Vec<Item> {
        match shell.docs.get(shell.active) {
            Some(Doc::Profile(_)) => vec![
                new_profile(),
                open(),
                save(),
                Item::Separator,
                keyed(icons::CHECK, tr("Check"), &keys::CHECK, ProfileAct::Check),
                keyed(icons::HAMMER, tr("Build"), &keys::BUILD, ProfileAct::Build),
                only_on(shell),
                Item::Separator,
                Menu::ThisPc.item(),
                Menu::CompareProfile.item(),
                Menu::ToRegFile.item(),
                Item::Separator,
                Menu::Catalogs.item(),
                Menu::Pol.item(),
            ],
            Some(Doc::Diff(_)) => vec![
                open(),
                save(),
                keyed(icons::SAVE, tr("Save as"), &keys::SAVE_AS, DiffAct::SaveAs),
                Item::Separator,
                cmd(icons::CHECK, tr("Apply"), DiffAct::Apply),
                Item::Separator,
                when(
                    icons::SCRIPT,
                    tr("Script"),
                    self.diff_applicable(shell),
                    DiffAct::SaveScript(ScriptKind::Apply),
                ),
                when(
                    icons::REGISTRY,
                    tr("Registry file"),
                    self.diff_applicable(shell),
                    DiffAct::SaveReg(false),
                ),
            ],
            Some(Doc::Markdown(_)) | Some(Doc::Bookmarks(_)) => vec![open()],
            Some(Doc::Compare(_)) => vec![
                keyed(
                    icons::SAVE,
                    tr("Save the report"),
                    &keys::SAVE,
                    CatalogAct::CompareSave,
                ),
                cmd(icons::BOOK, tr("As a page"), CatalogAct::ComparePage),
            ],
            #[cfg(feature = "mcp")]
            Some(Doc::Mcp(_)) => {
                use wwmcp::ui::McpAct as Panel;
                let running = self.full.mcp.running();
                vec![
                    open(),
                    save_as(),
                    Item::Separator,
                    when(
                        icons::START,
                        tr("Start"),
                        !running,
                        McpAct::Panel(Panel::Start),
                    ),
                    when(icons::STOP, tr("Stop"), running, McpAct::Panel(Panel::Stop)),
                ]
            }
            // A browser opens no theme file (the window of W# has no dialog there).
            Some(Doc::Shell(ShellDoc::Theme(_))) => vec![
                #[cfg(not(target_arch = "wasm32"))]
                keyed(
                    icons::OPEN,
                    tr("Open"),
                    &keys::OPEN,
                    ShellAct::OpenThemeFile,
                ),
                save(),
                save_as(),
            ],
            Some(Doc::Catalog(c)) if c.file.is_some() => vec![
                open(),
                Item::Separator,
                cmd(icons::IMPORT, tr("Import"), CatalogAct::ImportOpen),
                Menu::CompareCatalog.item(),
                cmd(
                    icons::EDIT,
                    tr("Edit"),
                    CatalogAct::Edit(CatalogRef::Tab(shell.active)),
                ),
                Menu::CopyTo.item(),
                Menu::Pol.item(),
            ],
            Some(Doc::Catalog(c)) => vec![
                open(),
                Item::Separator,
                cmd_if(
                    icons::SHOW,
                    tr("Show in the profile"),
                    c.sel
                        .clone()
                        .map(|rule| ProfileAct::ShowInProfile(c.id.clone(), rule).into()),
                ),
                cmd(icons::EXPORT, tr("Export"), ImportAct::Export(c.id.clone())),
                Menu::CompareCatalog.item(),
                cmd(
                    icons::EDIT,
                    tr("Edit"),
                    CatalogAct::Edit(CatalogRef::Import(c.id.clone())),
                ),
                Menu::CopyTo.item(),
                Menu::Pol.item(),
            ],
            Some(Doc::CatalogEdit(_)) => vec![
                save(),
                Item::Separator,
                cmd(
                    icons::IMPORT,
                    tr("Import registry files"),
                    CatalogAct::ImportReg(None),
                ),
            ],
            Some(Doc::RegFile(d)) => {
                let key = d.selected_key();
                vec![
                    open(),
                    save(),
                    save_as(),
                    Item::Separator,
                    cmd(
                        icons::FOLDER,
                        tr("New key"),
                        RegFileAct::New(regfileview::EditKind::Key),
                    ),
                    when(
                        icons::ADD,
                        tr("New value"),
                        key.is_some(),
                        RegFileAct::New(regfileview::EditKind::Value),
                    ),
                    when(
                        icons::EDIT,
                        tr("Edit"),
                        d.target().is_some(),
                        RegFileAct::Edit,
                    ),
                    cmd_if(
                        icons::DELETE,
                        tr("Delete"),
                        d.remove_question().map(Act::from),
                    ),
                    Item::Separator,
                    #[cfg(feature = "pc")]
                    cmd_if(
                        icons::REGISTRY,
                        tr("Open in the registry"),
                        key.map(|(_, path)| RegistryAct::Open(path, d.selected_value()).into()),
                    ),
                    #[cfg(feature = "pc")]
                    Menu::RegFileApply.item(),
                    Menu::ToCatalog.item(),
                    Item::Separator,
                    if shell.settings.extra.regfile_tree {
                        cmd(icons::PAGE, tr("List"), RegFileAct::Outline(false))
                    } else {
                        cmd(icons::FOLDER, tr("Tree"), RegFileAct::Outline(true))
                    },
                ]
            }
            Some(Doc::Users(d)) => {
                let one = d.selected_user().is_some();
                let unlocked = d.unlocked();
                #[cfg(feature = "pc")]
                let create = Operation::Create {
                    update_existing: false,
                };
                let mut items = vec![
                    save(),
                    save_as(),
                    Item::Separator,
                    cmd(icons::ADD, tr("Add"), UsersAct::Add),
                    cmd(icons::IMPORT, tr("Import"), UsersAct::ImportFile),
                    when(icons::DUPLICATE, tr("Duplicate"), one, UsersAct::Duplicate),
                    cmd_if(
                        icons::DELETE,
                        tr("Remove"),
                        d.remove_question().map(Act::from),
                    ),
                    when(icons::UP, tr("Up"), one, UsersAct::Move(false)),
                    when(icons::DOWN, tr("Down"), one, UsersAct::Move(true)),
                    Item::Separator,
                ];
                if unlocked {
                    items.extend([
                        cmd(icons::UNLOCKED, tr("Lock"), UsersAct::Lock),
                        when(icons::KEY, tr("Password"), one, UsersAct::SetPassword),
                        cmd(
                            icons::MASTER_KEY,
                            tr("Master password"),
                            UsersAct::SetMaster,
                        ),
                    ]);
                } else {
                    items.push(cmd(icons::LOCKED, tr("Unlock"), UsersAct::Unlock));
                }
                items.extend([
                    Item::Separator,
                    cmd(icons::CHECK, tr("Check"), UsersAct::Check),
                    #[cfg(feature = "pc")]
                    cmd(icons::THIS_PC, tr("Read this PC"), UsersAct::ReadPc),
                    #[cfg(feature = "pc")]
                    when(
                        icons::START,
                        tr("Create on this PC"),
                        unlocked,
                        UsersAct::AskRun(create, true),
                    ),
                    #[cfg(feature = "pc")]
                    when(
                        icons::KEY,
                        tr("Apply passwords"),
                        unlocked,
                        UsersAct::AskRun(Operation::Passwords, true),
                    ),
                    cmd(icons::SCRIPT, tr("Script"), UsersAct::Script),
                ]);
                items
            }
            Some(Doc::Registry(d)) => vec![
                cmd(icons::REFRESH, tr("Refresh"), RegistryAct::Refresh),
                Item::Separator,
                cmd(
                    icons::FOLDER,
                    tr("New key"),
                    RegistryAct::New(regview::EditKind::NewKey, ""),
                ),
                cmd(
                    icons::ADD,
                    tr("New value"),
                    RegistryAct::New(regview::EditKind::NewValue, "REG_SZ"),
                ),
                when(
                    icons::EDIT,
                    tr("Edit"),
                    d.selected().is_some(),
                    RegistryAct::Edit,
                ),
                keyed(
                    icons::RENAME,
                    tr("Rename"),
                    &keys::RENAME,
                    RegistryAct::Rename,
                ),
                cmd(icons::DELETE, tr("Delete"), RegistryAct::AskDelete),
                Item::Separator,
                cmd(icons::STAR, tr("Bookmark"), RegistryAct::Bookmark),
                cmd(icons::FIND, tr("Find"), RegistryAct::Search),
                cmd(icons::LOCKED, tr("Permissions"), RegistryAct::Rights),
                Menu::Pol.item(),
            ],
            Some(Doc::Pol(d)) => {
                #[cfg(feature = "pc")]
                let key = d.sel.as_ref().map(|k| d.pol.full_key(k));
                let known = d.pol.scope.hive().is_some();
                vec![
                    open(),
                    save(),
                    save_as(),
                    #[cfg(feature = "pc")]
                    cmd(icons::REFRESH, tr("Read again"), PolAct::Refresh),
                    Item::Separator,
                    cmd(icons::FOLDER, tr("New key"), PolAct::NewEntry(true)),
                    when(
                        icons::ADD,
                        tr("New value"),
                        d.sel.is_some(),
                        PolAct::NewEntry(false),
                    ),
                    when(icons::EDIT, tr("Edit"), d.entry.is_some(), PolAct::Edit),
                    when(
                        icons::DELETE,
                        tr("Remove"),
                        d.entry.is_some() || d.sel.is_some(),
                        PolAct::AskRemove,
                    ),
                    Item::Separator,
                    Menu::PolRoot.item(),
                    cmd(icons::IMPORT, tr("Add a file"), PolAct::AddFile),
                    when(icons::EXPORT, tr("To .reg"), known, PolAct::ExportReg),
                    #[cfg(feature = "pc")]
                    cmd_if(
                        icons::REGISTRY,
                        tr("Open in the registry"),
                        key.filter(|_| known)
                            .map(|k| RegistryAct::Open(k, None).into()),
                    ),
                    Menu::Pol.item(),
                ]
            }
            Some(Doc::Shell(ShellDoc::Settings(_) | ShellDoc::Page(_))) => Vec::new(),
            None => vec![new_profile(), open()],
        }
    }
}

#[cfg(all(test, feature = "full"))]
mod tests {
    use super::*;

    #[test]
    fn the_items_left_out_leave_no_separator_behind() {
        let shape = |items: &[Item]| -> String {
            items
                .iter()
                .map(|i| match i {
                    Item::Separator => '|',
                    _ => 'x',
                })
                .collect()
        };
        let items = vec![
            Item::Separator,
            open(),
            Item::Separator,
            Item::Separator,
            save(),
            Item::Separator,
        ];
        assert_eq!(shape(&tidy(items)), "x|x");
        assert!(tidy(vec![Item::Separator, Item::Separator]).is_empty());
    }
}
