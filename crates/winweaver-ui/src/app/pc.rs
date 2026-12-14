//! This PC: the read in its thread, the checks, the plans, the elevated run, the scripts and the reports.

use crate::*;

impl WinWeaver {
    /// Reads this PC: every rule into a new profile tab, or the selection into the open profile.
    pub(crate) fn read_pc(&mut self, shell: &mut Shell<WinWeaver>, only_selection: bool) {
        let active = match shell.docs.get(shell.active) {
            Some(Doc::Profile(doc)) => Some((doc.profile.clone(), doc.draft_key.clone())),
            _ => None,
        };
        let job = match (only_selection, active) {
            (true, Some((base, doc))) => PcJob::Selection { doc, base },
            (true, None) => {
                shell.status = tr("Read the selection: open a profile first").to_owned();
                return;
            }
            (false, Some((base, _))) => PcJob::NewProfile { base },
            // Without a profile in front the read of the whole PC starts from an empty one.
            (false, None) => PcJob::NewProfile {
                base: Profile::new("This PC", self.catalog.version()),
            },
        };
        let ids = if only_selection {
            self.selection_ids(shell)
        } else {
            thispc::whole_pc_rules(&self.catalog)
        };
        let base = match &job {
            PcJob::Selection { base, .. } | PcJob::NewProfile { base } => base.clone(),
            _ => return,
        };
        let plan = thispc::plan(&self.catalog, &base, &ids);
        self.start_pc_read(shell, job, plan, !only_selection);
    }

    /// Compares the selected rules of the profile with this PC.
    pub(crate) fn check_on_pc(&mut self, shell: &mut Shell<WinWeaver>) {
        let ids = self.selection_ids(shell);
        let Some(Doc::Profile(doc)) = shell.docs.get(shell.active) else {
            return;
        };
        let plan = thispc::plan(&self.catalog, &doc.profile, &ids);
        let job = PcJob::Check {
            doc: doc.draft_key.clone(),
        };
        self.start_pc_read(shell, job, plan, false);
    }

    /// Starts a read of this PC in a thread of its own, one at a time; `poll_pc_read` takes its
    /// report.
    pub(crate) fn start_pc_read(
        &mut self,
        shell: &mut Shell<WinWeaver>,
        job: PcJob,
        plan: thispc::Plan,
        read_system: bool,
    ) {
        if self.full.pc_read.is_some() {
            shell.status = tr("This PC is being read; wait until the read ends").to_owned();
            return;
        }
        let Some(machine) = self.full.pc.clone() else {
            shell.status = tr("This PC can be read on Windows only").to_owned();
            return;
        };
        let checks = plan.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let started = std::thread::Builder::new()
            .name("this-pc".to_owned())
            .spawn(move || {
                let time = clock::now_utc_iso();
                let _ = tx.send(thispc::run(&*machine, &checks, read_system, &time));
            });
        if let Err(e) = started {
            shell.status = trf("This PC could not be read: {e}", &[("e", &e)]);
            return;
        }
        self.full.pc_read = Some(PcRead {
            job,
            plan,
            report: rx,
        });
        shell.status = tr("This PC is being read").to_owned();
    }

    /// Takes the report of a finished read of this PC.
    pub(crate) fn poll_pc_read(&mut self, shell: &mut Shell<WinWeaver>, ctx: &egui::Context) {
        let Some(read) = &self.full.pc_read else {
            return;
        };
        match read.report.try_recv() {
            Ok(report) => {
                if let Some(read) = self.full.pc_read.take() {
                    self.finish_pc_read(shell, read.job, &read.plan, &report);
                    if shell.settings.extra.pol_with_pc {
                        self.open_system_pols_behind(shell);
                    }
                }
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.full.pc_read = None;
                shell.status = tr("The read of this PC failed; the log names the error").to_owned();
            }
        }
    }

    /// Puts the report of a read of this PC where its job wants it.
    pub(crate) fn finish_pc_read(
        &mut self,
        shell: &mut Shell<WinWeaver>,
        job: PcJob,
        plan: &thispc::Plan,
        report: &Report,
    ) {
        let readings = thispc::judge(&self.catalog, plan, &report.results);
        match job {
            PcJob::Check { doc } => self.finish_check(shell, &doc, plan, report, &readings),
            PcJob::NewProfile { base } => {
                self.finish_capture(shell, None, &base, plan, report, &readings)
            }
            PcJob::Selection { doc, base } => {
                self.finish_capture(shell, Some(&doc), &base, plan, report, &readings)
            }
        }
    }

    /// The capture of a read: a new profile tab, or the profile of the tab named by `target`.
    pub(crate) fn finish_capture(
        &mut self,
        shell: &mut Shell<WinWeaver>,
        target: Option<&str>,
        base: &Profile,
        plan: &thispc::Plan,
        report: &Report,
        readings: &[thispc::Reading],
    ) {
        let (mut profile, summary) =
            thispc::capture(&self.catalog, base, readings, report.system.as_ref());
        let mut issues = capture_issues(&summary);
        if !report.admin && plan.admin_checks() > 0 {
            issues.push(admin_issue());
        }
        if !plan.excluded.is_empty() {
            issues.push(Issue {
                severity: Severity::Info,
                target: Target::Profile,
                text: trf(
                    "This PC: {n} rules act only during installation or at a first sign-in and were not read",
                    &[("n", &plan.excluded.len())],
                ),
            });
        }
        let catalog = &self.catalog;
        if let Some(key) = target {
            let Some(doc) = profile_doc(&mut shell.docs, key) else {
                shell.status = tr("Read this PC: the tab of the profile was closed").to_owned();
                return;
            };
            doc.profile = profile;
            doc.refresh(catalog);
            doc.issues = issues;
            shell.status = trf(
                "Read the selection on this PC: {summary}",
                &[("summary", &capture_line(&summary))],
            );
        } else {
            profile.name = thispc::pc_profile_name(&report.computer);
            profile.created = clock::now_utc_iso();
            profile.modified = String::new();
            let mut doc = ProfileDoc::new(profile, None, catalog);
            doc.dirty = true;
            doc.issues = issues;
            shell.open_tab(Doc::Profile(Box::new(doc)));
            let line = capture_line(&summary);
            shell.status = if summary.forms.is_empty() {
                trf("Read this PC: {summary}", &[("summary", &line)])
            } else {
                trf(
                    "Read this PC: {summary}; forms: {forms}",
                    &[("summary", &line), ("forms", &summary.forms.join(", "))],
                )
            };
        }
    }

    /// The result of a check of the rules of the tab named by `key`, listed in its messages.
    pub(crate) fn finish_check(
        &mut self,
        shell: &mut Shell<WinWeaver>,
        key: &str,
        plan: &thispc::Plan,
        report: &Report,
        readings: &[thispc::Reading],
    ) {
        let mut issues = Vec::new();
        if !report.admin && plan.admin_checks() > 0 {
            issues.push(admin_issue());
        }
        let Some(doc) = profile_doc(&mut shell.docs, key) else {
            shell.status = tr("Check on this PC: the tab of the profile was closed").to_owned();
            return;
        };
        let mut differ = 0;
        for r in readings {
            let on = doc.resolution.in_effect(&r.rule);
            // A rule on that Windows holds with another choice or another list differs too.
            let other = on
                && r.verdict == Verdict::InEffect
                && !r.other_params(&self.catalog, &doc.profile).is_empty();
            let agrees = !other
                && match r.verdict {
                    Verdict::InEffect | Verdict::AsDefault => on || r.verdict == Verdict::AsDefault,
                    Verdict::Partly | Verdict::NotInEffect => !on,
                    Verdict::NotReadable => true,
                };
            if !agrees {
                differ += 1;
            }
            issues.push(Issue {
                severity: if agrees {
                    Severity::Info
                } else {
                    Severity::Warning
                },
                target: Target::Rule(r.rule.clone()),
                text: if other {
                    tr("This PC: in effect with other values of its parameters than the profile has")
                        .to_owned()
                } else if on {
                    trf(
                        "This PC: {verdict} (on in the profile)",
                        &[("verdict", &verdict_text(r.verdict))],
                    )
                } else {
                    trf(
                        "This PC: {verdict} (off in the profile)",
                        &[("verdict", &verdict_text(r.verdict))],
                    )
                },
            });
        }
        issues.sort_by_key(|i| i.severity);
        doc.issues = issues;
        shell.status = trf(
            "Checked {n} rules on this PC: {differ} differ from the profile",
            &[("n", &readings.len()), ("differ", &differ)],
        );
    }

    /// The rules a command of This PC covers: the selection, or every rule for the whole profile.
    fn pc_rules(&self, shell: &Shell<WinWeaver>, whole: bool) -> Vec<String> {
        if whole {
            export::all_rules(&self.catalog)
        } else {
            self.selection_ids(shell)
        }
    }

    /// Saves a stand-alone script of the selection, or of the whole profile, of the profile in
    /// front.
    pub(crate) fn save_script(
        &mut self,
        shell: &mut Shell<WinWeaver>,
        kind: ScriptKind,
        whole: bool,
    ) {
        let ids = self.pc_rules(shell, whole);
        let Some(Doc::Profile(doc)) = shell.docs.get(shell.active) else {
            shell.status = tr("Save a script: the active tab is not a profile").to_owned();
            return;
        };
        let profile = doc.profile.clone();
        let stem = file_stem(&profile.name);
        self.save_scripts_of(shell, &profile, &ids, kind, &stem);
    }

    /// Saves a stand-alone script of the rules `ids` of a profile into a folder the user picks; an
    /// apply or return script gets the undo script next to it.
    pub(crate) fn save_scripts_of(
        &mut self,
        shell: &mut Shell<WinWeaver>,
        profile: &Profile,
        ids: &[String],
        kind: ScriptKind,
        stem: &str,
    ) {
        let version = winweaver_core::BUILD;
        let made = match export::scripts(&self.catalog, profile, ids, kind, stem, version) {
            Ok(m) => m,
            Err(e) => {
                shell.status = trf("Script not made: {e}", &[("e", &e)]);
                return;
            }
        };
        let summary = match &made.done {
            export::Done::Script(plan) => summary_of(plan),
            export::Done::Audit(n) => trf("{n} rules checked", &[("n", n)]),
        };
        let start = output_dir();
        let dialog =
            crate::dialogs::FileDialog::new().set_title(tr("Choose the folder for the script"));
        let dialog = crate::dialogs::in_folder(dialog, &start);
        let Some(dir) = dialog.pick_folder() else {
            return;
        };
        for (i, file) in made.files.iter().enumerate() {
            if let Err(e) = write_file(&dir.join(&file.name), &file.bytes) {
                shell.status = if i == 0 {
                    trf("Script not saved: {e}", &[("e", &e)])
                } else {
                    trf("Undo script not saved: {e}", &[("e", &e)])
                };
                return;
            }
        }
        let path = dir.join(&made.files[0].name);
        shell.status = trf(
            "Saved {path} ({summary}); run it as administrator, first on a test PC",
            &[("path", &path.display()), ("summary", &summary)],
        );
        shell.shown_file = Some((shell.status.clone(), path));
    }

    /// Saves the registry steps of the apply or the return of the selection, or of the whole
    /// profile, as a registry file, as the scripts are saved; the steps a registry file cannot hold
    /// are comments in it.
    pub(crate) fn save_plan_reg(
        &mut self,
        shell: &mut Shell<WinWeaver>,
        revert: bool,
        whole: bool,
    ) {
        let ids = self.pc_rules(shell, whole);
        let Some(Doc::Profile(doc)) = shell.docs.get(shell.active) else {
            shell.status = tr("Save a registry file: the active tab is not a profile").to_owned();
            return;
        };
        let profile = doc.profile.clone();
        let stem = file_stem(&profile.name);
        self.save_reg_of(shell, &profile, &ids, revert, &stem);
    }

    /// Saves the registry file of the apply or the return of the rules `ids` of a profile.
    pub(crate) fn save_reg_of(
        &mut self,
        shell: &mut Shell<WinWeaver>,
        profile: &Profile,
        ids: &[String],
        revert: bool,
        stem: &str,
    ) {
        let texts = texts_for(&self.texts, &i18n::current());
        let reg = export::reg(&self.catalog, texts, profile, ids, revert, stem);
        if reg.changes == 0 {
            let text =
                tr("Nothing for a registry file: the selection changes nothing in the registry");
            shell.status = text.to_owned();
            return;
        }
        let start = output_dir();
        let dialog = crate::dialogs::FileDialog::new()
            .set_title(tr("Save the registry file"))
            .add_filter(tr("Registry files"), &[regfile::EXTENSION])
            .set_file_name(reg.name.clone());
        let dialog = crate::dialogs::in_folder(dialog, &start);
        let Some(path) = dialog.save_file() else {
            return;
        };
        let path = reg_extension(path);
        if let Err(e) = reg.file.save(&path) {
            shell.status = trf("Registry file not saved: {e}", &[("e", &e)]);
            return;
        }
        shell.status = trf(
            "Saved {path} ({n} registry changes); import it as administrator, first on a test PC",
            &[("path", &path.display()), ("n", &reg.changes)],
        );
        shell.shown_file = Some((shell.status.clone(), path));
    }

    /// Opens the report of an audit script made on another PC and reads it into a new profile.
    pub(crate) fn open_report(&mut self, shell: &mut Shell<WinWeaver>) {
        let title = tr("Open an audit report");
        // The dialog of the page: the report comes to a later frame and opens as any file does.
        #[cfg(target_arch = "wasm32")]
        {
            let _ = shell;
            let filters = vec![super::web::kind(tr("Audit report"), &["json"])];
            self.pick_for(super::web::Purpose::Open, title, filters);
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let Some(path) = crate::dialogs::FileDialog::new()
                .set_title(title)
                .add_filter(tr("Audit report"), &["json"])
                .pick_file()
            else {
                return;
            };
            match Report::load(&path) {
                Ok(report) => self.open_report_from(shell, report, &path),
                Err(e) => shell.status = trf("Report not read: {e}", &[("e", &e)]),
            }
        }
    }

    /// Reads an audit report into a new profile, on the base of the open profile.
    pub(crate) fn open_report_from(
        &mut self,
        shell: &mut Shell<WinWeaver>,
        report: Report,
        path: &Path,
    ) {
        let base = match shell.docs.get(shell.active) {
            Some(Doc::Profile(doc)) => doc.profile.clone(),
            _ => Profile::parse(PRESETS[0].1, PRESETS[0].0)
                .unwrap_or_else(|_| Profile::from_defaults(PRESETS[0].0, &self.catalog)),
        };
        let mut ids: Vec<String> = Vec::new();
        for r in &report.results {
            if !ids.contains(&r.rule) {
                ids.push(r.rule.clone());
            }
        }
        let plan = thispc::plan(&self.catalog, &base, &ids);
        let readings = thispc::judge(&self.catalog, &plan, &report.results);
        let (mut profile, summary) =
            thispc::capture(&self.catalog, &base, &readings, report.system.as_ref());
        profile.name = if report.computer.is_empty() {
            "Audit report".to_owned()
        } else {
            report.computer.clone()
        };
        let mut doc = ProfileDoc::new(profile, None, &self.catalog);
        doc.dirty = true;
        doc.issues = capture_issues(&summary);
        shell.open_tab(Doc::Profile(Box::new(doc)));
        shell.status = trf(
            "Read the report {path}: {summary}",
            &[
                ("path", &path.display()),
                ("summary", &capture_line(&summary)),
            ],
        );
    }

    /// Prepares the native apply or return of the selection and asks for the confirmation.
    pub(crate) fn plan_native(&mut self, shell: &mut Shell<WinWeaver>, revert: bool) {
        if self.full.running.is_some() {
            shell.status = tr("A change of this PC is running; wait for its report").to_owned();
            return;
        }
        let ids = self.selection_ids(shell);
        let Some(Doc::Profile(doc)) = shell.docs.get(shell.active) else {
            shell.status = tr("Open a profile first").to_owned();
            return;
        };
        let nonce = match winweaver_core::userstore::random_hex(20) {
            Ok(n) => n,
            Err(e) => {
                shell.status = e;
                return;
            }
        };
        let plan = if revert {
            winweaver_core::apply::plan_revert(&self.catalog, &ids, &nonce)
        } else {
            winweaver_core::apply::plan_apply(&self.catalog, &doc.profile, &ids, &nonce)
        };
        if plan.steps.is_empty() {
            shell.status = trf(
                "Nothing to change natively; {n} steps are left to the stand-alone script",
                &[("n", &plan.skipped.len())],
            );
            return;
        }
        self.full.confirm = Some(plan);
    }

    /// Prepares the undo of a backup file the user picks.
    pub(crate) fn plan_undo(&mut self, shell: &mut Shell<WinWeaver>) {
        let start = output_dir();
        let dialog = crate::dialogs::FileDialog::new()
            .set_title(tr("Choose the backup to restore"))
            .add_filter(tr("Backups"), &["json"]);
        let dialog = crate::dialogs::in_folder(dialog, &start);
        let Some(path) = dialog.pick_file() else {
            return;
        };
        let entries = match winweaver_core::apply::read_backup(&path) {
            Ok(e) => e,
            Err(e) => {
                shell.status = trf("Backup not read: {e}", &[("e", &e)]);
                return;
            }
        };
        let nonce = match winweaver_core::userstore::random_hex(20) {
            Ok(n) => n,
            Err(e) => {
                shell.status = e;
                return;
            }
        };
        let plan = winweaver_core::apply::plan_undo(&entries, &nonce);
        if plan.steps.is_empty() {
            shell.status = tr("The backup holds nothing to restore").to_owned();
            return;
        }
        self.full.confirm = Some(plan);
    }

    /// Writes the confirmed plan into the output folder and runs the elevated helper on it in a
    /// thread; the report comes back through a channel.
    pub(crate) fn run_plan(&mut self, shell: &mut Shell<WinWeaver>) {
        let Some(plan) = self.full.confirm.take() else {
            return;
        };
        let dir = output_dir();
        if let Err(e) = std::fs::create_dir_all(&dir) {
            shell.status = trf("The plan was not written: {e}", &[("e", &e)]);
            return;
        }
        let stamp = clock::now_utc_iso()
            .replace([':', '-'], "")
            .replace('T', "-")
            .trim_end_matches('Z')
            .to_owned();
        let path = dir.join(format!("plan-{stamp}.json"));
        let text = plan.to_json();
        let digest = winweaver_core::apply::digest(text.as_bytes());
        if let Err(e) = write_file(&path, text.as_bytes()) {
            shell.status = trf("The plan was not written: {e}", &[("e", &e)]);
            return;
        }
        let exe = match std::env::current_exe() {
            Ok(p) => p,
            Err(e) => {
                shell.status = e.to_string();
                return;
            }
        };
        self.full.running_skipped = plan.skipped.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let args = vec![
                "--elevated-apply".to_owned(),
                path.display().to_string(),
                digest,
            ];
            let result = winweaver_win::run_elevated(&exe, &args).and_then(|code| {
                let report_path = path.with_file_name(format!("plan-{stamp}-report.json"));
                let read = std::fs::read_to_string(&report_path)
                    .map_err(|e| e.to_string())
                    .and_then(|t| {
                        serde_json::from_str::<winweaver_core::apply::Report>(&t)
                            .map_err(|e| e.to_string())
                    });
                let _ = std::fs::remove_file(&report_path);
                match (code, read) {
                    (0, Ok(report)) => Ok(report),
                    (0, Err(e)) => Err(e),
                    (code, _) => Err(format!("the helper ended with the code {code}")),
                }
            });
            let _ = std::fs::remove_file(&path);
            let _ = tx.send(result);
        });
        self.full.running = Some(rx);
        shell.status = tr("Windows asks for the permission; the change of this PC runs").to_owned();
    }

    /// Takes the report of a finished helper.
    pub(crate) fn poll_running(&mut self, shell: &mut Shell<WinWeaver>, ctx: &egui::Context) {
        let Some(rx) = &self.full.running else {
            return;
        };
        match rx.try_recv() {
            Ok(result) => {
                self.full.running = None;
                let skipped = std::mem::take(&mut self.full.running_skipped);
                match result {
                    Ok(report) => {
                        let mut issues: Vec<Issue> = report
                            .results
                            .iter()
                            .filter(|r| r.status != "ok")
                            .map(|r| Issue {
                                severity: if r.status == "failed" {
                                    Severity::Warning
                                } else {
                                    Severity::Info
                                },
                                target: Target::Rule(r.rule.clone()),
                                // The step and its note are the words of the report, in
                                // English as the report file has them.
                                text: match r.status.as_str() {
                                    "failed" => trf(
                                        "failed: {what} {note}",
                                        &[("what", &r.what), ("note", &r.note)],
                                    ),
                                    "skipped" => trf(
                                        "skipped: {what} {note}",
                                        &[("what", &r.what), ("note", &r.note)],
                                    ),
                                    status => trf(
                                        "{status}: {what} {note}",
                                        &[
                                            ("status", &status),
                                            ("what", &r.what),
                                            ("note", &r.note),
                                        ],
                                    ),
                                },
                            })
                            .collect();
                        issues.extend(skipped.into_iter().map(|(rule, why)| Issue {
                            severity: Severity::Info,
                            target: Target::Rule(rule),
                            text: trf("Left to the stand-alone script: {why}", &[("why", &why)]),
                        }));
                        if let Some(Doc::Profile(doc)) = shell.docs.get_mut(shell.active) {
                            doc.issues = issues;
                        }
                        shell.status = trf(
                            "This PC changed: {ok} done, {failed} failed, {skipped} skipped; backup {backup}",
                            &[
                                ("ok", &report.count("ok")),
                                ("failed", &report.count("failed")),
                                ("skipped", &report.count("skipped")),
                                (
                                    "backup",
                                    &if report.backup.is_empty() {
                                        "-".to_owned()
                                    } else {
                                        report.backup.clone()
                                    },
                                ),
                            ],
                        );
                    }
                    Err(e) => shell.status = trf("This PC was not changed: {e}", &[("e", &e)]),
                }
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(250));
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => self.full.running = None,
        }
    }

    /// The confirmation of a plan, over the window.
    pub(crate) fn confirm_view(&self, ctx: &egui::Context, acts: &mut Vec<Act>) {
        let Some(plan) = &self.full.confirm else {
            return;
        };
        let title = match plan.purpose.as_str() {
            "revert" => tr("Return to Windows defaults"),
            "undo" => tr("Undo a change"),
            _ => tr("Apply to this PC"),
        };
        widgets::Modal::new(title).show(ctx, |ui| {
                ui.label(trf(
                    "{n} changes of this PC run as administrator; Windows asks for the permission first.",
                    &[("n", &plan.changes())],
                ));
                if !plan.skipped.is_empty() {
                    ui.label(trf(
                        "{n} steps are left to the stand-alone script (scripts, the profiles of other users, values without a known Windows default).",
                        &[("n", &plan.skipped.len())],
                    ));
                }
                if plan.uses_default_user() {
                    ui.label(tr("The default user profile changes too: accounts created from now on get its settings."));
                }
                if plan.removals() > 0 {
                    ui.label(trf(
                        "{n} steps remove apps or capabilities of Windows; Undo does not bring them back.",
                        &[("n", &plan.removals())],
                    ));
                }
                if plan.irreversible() > 0 {
                    ui.label(trf(
                        "{n} steps run programs, change accounts or delete copies of the answer file; Undo does not take them back.",
                        &[("n", &plan.irreversible())],
                    ));
                }
                ui.label(tr("Every registry value is saved to a backup in the output folder before its change; Undo restores it."));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button(tr("Change this PC")).clicked() {
                        acts.push(Act::Pc(PcAct::Confirm));
                    }
                    if ui.button(tr("Cancel")).clicked() {
                        acts.push(Act::Pc(PcAct::Cancel));
                    }
                });
            });
    }

    /// Runs an act of the acts of This PC: the read, the check, the scripts, the native apply.
    pub(crate) fn apply_pc(&mut self, shell: &mut Shell<WinWeaver>, act: PcAct) {
        match act {
            PcAct::Read => self.read_pc(shell, false),
            PcAct::ReadSelection => self.read_pc(shell, true),
            PcAct::Check => self.check_on_pc(shell),
            PcAct::SaveScript(kind) => self.save_script(shell, kind, false),
            PcAct::SaveScriptAll(kind) => self.save_script(shell, kind, true),
            PcAct::SaveRegFile(revert) => self.save_plan_reg(shell, revert, false),
            PcAct::SaveRegFileAll(revert) => self.save_plan_reg(shell, revert, true),
            PcAct::PlanNative(revert) => self.plan_native(shell, revert),
            PcAct::PlanUndo => self.plan_undo(shell),
            PcAct::Confirm => self.run_plan(shell),
            PcAct::Cancel => self.full.confirm = None,
        }
    }
}
