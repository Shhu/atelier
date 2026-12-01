//! Help › Check for Updates…, the automatic check (shortly after the start,
//! at most once a day, Edit › Preferences turns it off), and the update's
//! window: the notice with the release notes, the download's progress,
//! Restart Now (through Quit: unsaved documents are asked about first).

use std::path::PathBuf;
use std::sync::{Arc, mpsc};

use super::dialogs::{DialogSpec, floating_dialog, gap_between_blocks, help};
use super::*;
use crate::ai::models::Progress;
use crate::i18n::{Message, t, tm};
use crate::update::{self, Failure, Installed, Platform, Relaunch, Release, Version};

/// How long after the start the automatic check waits (s), and how often
/// it looks again whether a day has passed.
const AUTO_DELAY: f64 = 8.0;
const AUTO_AGAIN: f64 = 3600.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Origin {
    /// Says nothing unless it finds a version (not one skipped).
    Automatic,
    /// Help › Check for Updates…: says what it found, or why it failed.
    Manual,
}

struct Check {
    origin: Origin,
    done: mpsc::Receiver<Result<Option<Release>, Message>>,
}

struct Job {
    version: Version,
    progress: Arc<Progress>,
    done: mpsc::Receiver<Result<Installed, Failure>>,
}

#[derive(Debug)]
enum Dialog {
    /// "Atelier X is available", its notes: Update Now, Later, Skip.
    Notice(Release),
    /// Downloading or installing: Cancel.
    Installing(Version),
    /// Installed: Restart Now, Later.
    Ready(Version, Relaunch),
    /// macOS: the disk image is open, for the user to drag the app.
    DiskImage(Version, PathBuf),
    UpToDate,
    /// Why it failed; with the release page to download by hand, or not.
    Failed { message: String, page: bool },
}

pub(super) struct Updates {
    pub settings: update::Settings,
    /// Where the settings are kept (none in tests).
    store: Option<crate::store::Store>,
    fetch: update::Fetch,
    platform: Platform,
    check: Option<Check>,
    job: Option<Job>,
    dialog: Option<Dialog>,
    /// A version an automatic check found, shown once nothing else is.
    waiting: Option<Release>,
    /// When the automatic check looks next (the window's time, s).
    next_auto: f64,
    /// Restart Now: the new version starts once the window has closed;
    /// forgotten if the close is cancelled.
    pub restart: Option<Relaunch>,
}

impl Default for Updates {
    fn default() -> Self {
        // Tests never read or write the user's settings.
        let mut store = (!cfg!(test))
            .then(|| crate::store::Store::new(update::settings_file(), crate::store::JSON));
        let settings = store.as_mut().map(update::load).unwrap_or_default();
        Self {
            settings,
            store,
            fetch: update::github(),
            platform: Platform::current(),
            check: None,
            job: None,
            dialog: None,
            waiting: None,
            next_auto: AUTO_DELAY,
            restart: None,
        }
    }
}

impl Updates {
    /// Its window is open (it takes the keyboard).
    pub(super) fn modal(&self) -> bool {
        self.dialog.is_some()
    }

    fn save(&mut self) {
        if let Some(store) = &mut self.store
            && let Some(kept) = update::save(store, &self.settings)
        {
            self.settings = kept;
        }
    }
}

impl AtelierApp {
    /// Help › Check for Updates….
    pub(super) fn check_for_updates(&mut self) {
        if let Some(job) = &self.updates.job {
            self.updates.dialog = Some(Dialog::Installing(job.version));
            return;
        }
        match &mut self.updates.check {
            Some(check) => check.origin = Origin::Manual,
            None => self.start_check(Origin::Manual),
        }
        self.status.set(t!("update-status-checking"));
    }

    /// Edit › Preferences › Check for Updates Automatically.
    pub(super) fn toggle_automatic_updates(&mut self) {
        let settings = &mut self.updates.settings;
        settings.automatic = !settings.automatic;
        self.updates.save();
    }

    fn start_check(&mut self, origin: Origin) {
        let (send, done) = mpsc::channel();
        let fetch = Arc::clone(&self.updates.fetch);
        let platform = self.updates.platform;
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let _job = crate::diag::job("Update check");
            let _ = send.send(update::check(&fetch, Version::current(), platform));
            ctx.request_repaint();
        });
        self.updates.check = Some(Check { origin, done });
    }

    /// Each frame: the automatic check when due, what the check and the
    /// install found, and the window.
    pub(super) fn updates_frame(&mut self, ctx: &egui::Context) {
        self.automatic_check(ctx);
        self.check_ended();
        self.install_ended(ctx);
        // An automatic notice never comes over something else.
        if self.updates.dialog.is_none()
            && self.updates.waiting.is_some()
            && !self.modal_open()
            && !egui::Popup::is_any_open(ctx)
            && !ctx.input(|i| i.pointer.any_down())
        {
            self.updates.dialog = self.updates.waiting.take().map(Dialog::Notice);
        }
        self.update_window(ctx);
    }

    fn automatic_check(&mut self, ctx: &egui::Context) {
        // Never any network in tests.
        if cfg!(test) {
            return;
        }
        let time = ctx.input(|i| i.time);
        let next = self.updates.next_auto;
        if time < next {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(next - time));
            return;
        }
        self.updates.next_auto = time + AUTO_AGAIN;
        // Another window may have checked meanwhile, or changed the setting.
        if let Some(store) = &mut self.updates.store {
            self.updates.settings = update::load(store);
        }
        let now = update::now();
        let updates = &self.updates;
        if updates.check.is_some() || updates.job.is_some() || !updates.settings.due(now) {
            return;
        }
        // Counted from its start: at most one a day, even offline.
        self.updates.settings.last_check = now;
        self.updates.save();
        self.start_check(Origin::Automatic);
    }

    fn check_ended(&mut self) {
        let Some(check) = &self.updates.check else {
            return;
        };
        let result = match check.done.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => {
                self.ctx.request_repaint_after(std::time::Duration::from_millis(200));
                return;
            }
            Err(mpsc::TryRecvError::Disconnected) => Err(tm!(
                "update-error-check",
                error = tm!("ai-error-download-interrupted")
            )),
        };
        let origin = check.origin;
        self.updates.check = None;
        let manual = origin == Origin::Manual;
        if manual && *self.status == t!("update-status-checking") {
            self.status.clear();
        }
        let updates = &mut self.updates;
        match result {
            Ok(Some(release)) if manual => updates.dialog = Some(Dialog::Notice(release)),
            Ok(Some(release)) => {
                if !updates.settings.skips(release.version) {
                    updates.waiting = Some(release);
                }
            }
            Ok(None) if manual => updates.dialog = Some(Dialog::UpToDate),
            Ok(None) => {}
            Err(e) => {
                crate::diag::warn(e.clone());
                if manual {
                    updates.dialog = Some(Dialog::Failed {
                        message: e.shown,
                        page: false,
                    });
                }
            }
        }
    }

    /// Update Now: downloads and installs on a worker thread.
    fn start_install(&mut self, release: Release) {
        let progress = Arc::new(Progress::default());
        let shared = Arc::clone(&progress);
        let (send, done) = mpsc::channel();
        let platform = self.updates.platform;
        let ctx = self.ctx.clone();
        let version = release.version;
        std::thread::spawn(move || {
            let _job = crate::diag::job("Update");
            let _ = send.send(update::install(&release, platform, &shared));
            ctx.request_repaint();
        });
        self.updates.job = Some(Job {
            version,
            progress,
            done,
        });
        self.updates.dialog = Some(Dialog::Installing(version));
    }

    fn install_ended(&mut self, ctx: &egui::Context) {
        let Some(job) = &self.updates.job else {
            return;
        };
        let result = match job.done.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
                return;
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                Err(Failure::Failed(tm!("ai-error-download-interrupted")))
            }
        };
        let version = job.version;
        self.updates.job = None;
        let dialog = match result {
            Ok(Installed::Replaced(relaunch)) => Dialog::Ready(version, relaunch),
            Ok(Installed::DiskImage(path)) => Dialog::DiskImage(version, path),
            Err(Failure::Cancelled) => {
                self.status.set(t!("update-status-cancelled"));
                self.updates.dialog = None;
                return;
            }
            Err(Failure::NotYet) => Dialog::Failed {
                message: t!("update-flatpak-empty"),
                page: false,
            },
            Err(Failure::NotWritable(folder)) => {
                let message = tm!("update-error-folder", folder = folder.display().to_string());
                crate::diag::warn(message.clone());
                Dialog::Failed {
                    message: message.shown,
                    page: true,
                }
            }
            Err(Failure::Failed(why)) => {
                let message = tm!("update-error-install", error = why);
                crate::diag::error(message.clone());
                Dialog::Failed {
                    message: message.shown,
                    // Flatpak's own errors: the release page wouldn't help.
                    page: self.updates.platform != Platform::Flatpak,
                }
            }
        };
        self.updates.dialog = Some(dialog);
    }

    /// Restart Now: Quit, unsaved documents asked about first; the new
    /// version starts once the window has closed.
    fn restart_now(&mut self, relaunch: Relaunch) {
        self.updates.restart = Some(relaunch);
        self.run(Action::Quit);
    }

    /// The window closes for good: the restart asked, if any, follows.
    pub(super) fn window_closes(&mut self) {
        if let Some(relaunch) = self.updates.restart.take() {
            update::relaunch_after_exit(relaunch);
        }
    }

    /// The close stopped (cancelled, refused, a save that didn't happen):
    /// no restart then, even at a later Quit.
    pub(super) fn close_stopped(&mut self) {
        self.updates.restart = None;
    }

    fn update_window(&mut self, ctx: &egui::Context) {
        let Some(dialog) = self.updates.dialog.take() else {
            return;
        };
        let center = ctx.content_rect().center();
        let spec = |ok: String| DialogSpec {
            pivot: egui::Align2::CENTER_CENTER,
            width: 460.0,
            ok,
            cancel: false,
            ..DialogSpec::new("update", t!("update-title"), center)
        };
        let current = Version::current().to_string();
        match dialog {
            Dialog::Notice(release) => {
                let installs = self.updates.platform.asset_name().is_some();
                let version = release.version.to_string();
                let out = floating_dialog(
                    ctx,
                    DialogSpec {
                        other: Some(t!("update-skip")),
                        cancel: true,
                        cancel_label: Some(t!("update-later")),
                        ..spec(match installs {
                            true => t!("update-now"),
                            false => t!("update-open-page"),
                        })
                    },
                    |ui| {
                        ui.label(
                            egui::RichText::new(t!("update-available", version = version.as_str()))
                                .font(ui_kit::bold(16.0)),
                        );
                        ui.label(
                            egui::RichText::new(t!("update-current", version = current.as_str()))
                                .color(ui_kit::color::LABEL),
                        );
                        notes(ui, &release.notes);
                        if !installs {
                            help(ui, &t!("update-by-hand"));
                        }
                    },
                );
                if out.ok && installs {
                    self.start_install(release);
                } else if out.ok {
                    ctx.open_url(egui::OpenUrl::new_tab(&release.page));
                } else if out.other {
                    self.updates.settings.skipped = Some(version);
                    self.updates.save();
                } else if !out.cancel {
                    self.updates.dialog = Some(Dialog::Notice(release));
                }
            }
            Dialog::Installing(version) => {
                let fraction = self.updates.job.as_ref().map_or(0.0, |j| j.progress.fraction());
                let out = floating_dialog(ctx, spec(t!("dialog-cancel")), |ui| {
                    let version = version.to_string();
                    ui.label(match self.updates.platform {
                        Platform::Flatpak => t!("update-installing", version = version.as_str()),
                        _ => t!("update-downloading", version = version.as_str()),
                    });
                    ui.add(
                        egui::ProgressBar::new(fraction)
                            .desired_width(ui.available_width())
                            .show_percentage(),
                    );
                });
                if out.ok || out.cancel {
                    if let Some(job) = self.updates.job.take() {
                        job.progress
                            .cancel
                            .store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                    self.status.set(t!("update-status-cancelled"));
                } else if self.updates.job.is_some() {
                    self.updates.dialog = Some(Dialog::Installing(version));
                }
            }
            Dialog::Ready(version, relaunch) => {
                let shown = version.to_string();
                let out = floating_dialog(
                    ctx,
                    DialogSpec {
                        cancel: true,
                        cancel_label: Some(t!("update-later")),
                        ..spec(t!("update-restart"))
                    },
                    |ui| {
                        ui.add(
                            egui::Label::new(t!("update-installed", version = shown.as_str()))
                                .wrap(),
                        );
                        gap_between_blocks(ui);
                        help(ui, &t!("update-restart-hint"));
                    },
                );
                if out.ok {
                    self.restart_now(relaunch);
                } else if out.cancel {
                    self.status.set(t!("update-status-next-start", version = shown.as_str()));
                } else {
                    self.updates.dialog = Some(Dialog::Ready(version, relaunch));
                }
            }
            Dialog::DiskImage(version, path) => {
                let shown = version.to_string();
                let out = floating_dialog(ctx, spec(t!("dialog-ok")), |ui| {
                    ui.add(egui::Label::new(t!("update-mac-drag", version = shown.as_str())).wrap());
                    gap_between_blocks(ui);
                    help(ui, &t!("update-mac-saved", path = path.display().to_string()));
                });
                if !out.ok && !out.cancel {
                    self.updates.dialog = Some(Dialog::DiskImage(version, path));
                }
            }
            Dialog::UpToDate => {
                let out = floating_dialog(ctx, spec(t!("dialog-ok")), |ui| {
                    ui.label(egui::RichText::new(t!("update-up-to-date")).font(ui_kit::bold(16.0)));
                    ui.label(
                        egui::RichText::new(t!("update-current", version = current.as_str()))
                            .color(ui_kit::color::LABEL),
                    );
                });
                if !out.ok && !out.cancel {
                    self.updates.dialog = Some(Dialog::UpToDate);
                }
            }
            Dialog::Failed { message, page } => {
                let out = floating_dialog(
                    ctx,
                    DialogSpec {
                        other: page.then(|| t!("update-open-page")),
                        ..spec(t!("dialog-ok"))
                    },
                    |ui| {
                        ui.add(egui::Label::new(message.as_str()).wrap());
                    },
                );
                if out.other {
                    ctx.open_url(egui::OpenUrl::new_tab(update::RELEASES_PAGE));
                } else if !out.ok && !out.cancel {
                    self.updates.dialog = Some(Dialog::Failed { message, page });
                }
            }
        }
    }
}

/// The release's notes, as written (plain text), in a box that scrolls.
fn notes(ui: &mut egui::Ui, text: &str) {
    let text = text.trim();
    if text.is_empty() {
        return;
    }
    gap_between_blocks(ui);
    egui::Frame::new()
        .fill(ui_kit::color::BG1)
        .stroke(egui::Stroke::new(1.0, ui_kit::color::LINE))
        .corner_radius(8)
        .inner_margin(egui::Margin::same(10))
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .max_height(240.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.add(egui::Label::new(text).wrap().selectable(true));
                });
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable as _;

    type H = Harness<'static, AtelierApp>;

    fn harness(docs: Vec<Document>) -> H {
        i18n::set_lang(Lang::En);
        let mut h = Harness::builder()
            .with_size([1400.0, 1000.0])
            .build_eframe(move |cc| {
                let mut app = AtelierApp::new(cc, None);
                app.updates.platform = Platform::Windows;
                for doc in docs {
                    app.add_tab(doc);
                }
                app
            });
        h.run_steps(2);
        h
    }

    /// GitHub's list of releases, with one release of `version`.
    fn releases(version: &str) -> Vec<u8> {
        let url = format!("https://github.com/Shhu/atelier/releases/download/v{version}/atelier.exe");
        serde_json::json!([{
            "tag_name": format!("v{version}"),
            "draft": false,
            "prerelease": false,
            "html_url": format!("https://github.com/Shhu/atelier/releases/tag/v{version}"),
            "body": "## What's new\r\n\r\n- Faster brushes.",
            "assets": [{
                "name": "atelier.exe",
                "browser_download_url": url,
                "size": 1000,
                "digest": format!("sha256:{}", "ab".repeat(32)),
            }],
        }])
        .to_string()
        .into_bytes()
    }

    /// The releases come from `json`, counted.
    fn fake(h: &mut H, json: Vec<u8>) -> Arc<std::sync::atomic::AtomicUsize> {
        let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = Arc::clone(&asked);
        h.state_mut().updates.fetch = Arc::new(move || {
            count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Ok(json.clone())
        });
        asked
    }

    /// Runs frames until the check has ended.
    fn settle(h: &mut H) {
        for _ in crate::testing::patience() {
            h.run_steps(1);
            if h.state().updates.check.is_none() {
                h.run_steps(2);
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("the check never ended");
    }

    fn check_from_the_help_menu(h: &mut H) {
        h.get_by_label(&t!("ui3-menu-help")).click();
        h.run_steps(4);
        h.get_by_label(&t!("update-menu-check")).click();
        h.run_steps(1);
        settle(h);
    }

    fn click(h: &mut H, label: &str) {
        h.get_by_label(label).click();
        h.run_steps(2);
    }

    fn newer() -> String {
        let v = Version::current();
        Version(v.0, v.1, v.2 + 1).to_string()
    }

    fn shows(h: &H, text: &str) -> bool {
        h.query_by_label_contains(text).is_some()
    }

    #[test]
    fn a_manual_check_says_atelier_is_up_to_date() {
        let mut h = harness(Vec::new());
        let asked = fake(&mut h, releases(env!("CARGO_PKG_VERSION")));
        check_from_the_help_menu(&mut h);
        assert_eq!(asked.load(std::sync::atomic::Ordering::Relaxed), 1);
        assert!(matches!(h.state().updates.dialog, Some(Dialog::UpToDate)));
        assert!(shows(&h, &t!("update-up-to-date")));
        click(&mut h, &t!("dialog-ok"));
        assert!(h.state().updates.dialog.is_none());
    }

    #[test]
    fn a_manual_check_that_fails_says_why() {
        let mut h = harness(Vec::new());
        h.state_mut().updates.fetch = Arc::new(|| Err(Message::from("offline for the test")));
        check_from_the_help_menu(&mut h);
        let Some(Dialog::Failed { message, page }) = &h.state().updates.dialog else {
            panic!("{:?}", h.state().updates.dialog);
        };
        assert!(message.contains("offline for the test"), "{message}");
        assert!(!page);
        click(&mut h, &t!("dialog-ok"));
        assert!(h.state().updates.dialog.is_none());
    }

    /// A newer version: its notes, Later closes; Skip This Version is
    /// remembered, and the automatic checks then say nothing of it (a
    /// manual one still shows it).
    #[test]
    fn later_and_skip_this_version() {
        let mut h = harness(Vec::new());
        let version = newer();
        fake(&mut h, releases(&version));
        check_from_the_help_menu(&mut h);
        assert!(shows(&h, &t!("update-available", version = version.as_str())));
        assert!(shows(&h, "Faster brushes."));
        click(&mut h, &t!("update-later"));
        assert!(h.state().updates.dialog.is_none());
        assert_eq!(h.state().updates.settings.skipped, None);

        check_from_the_help_menu(&mut h);
        click(&mut h, &t!("update-skip"));
        assert!(h.state().updates.dialog.is_none());
        assert_eq!(h.state().updates.settings.skipped.as_deref(), Some(version.as_str()));

        h.state_mut().start_check(Origin::Automatic);
        settle(&mut h);
        assert!(h.state().updates.dialog.is_none() && h.state().updates.waiting.is_none());
        check_from_the_help_menu(&mut h);
        assert!(matches!(h.state().updates.dialog, Some(Dialog::Notice(_))));
    }

    /// An automatic check says nothing when it finds nothing or fails; what
    /// it finds waits for the other windows to close.
    #[test]
    fn automatic_checks_are_quiet_and_wait_their_turn() {
        let mut h = harness(Vec::new());
        fake(&mut h, releases(env!("CARGO_PKG_VERSION")));
        h.state_mut().start_check(Origin::Automatic);
        settle(&mut h);
        assert!(h.state().updates.dialog.is_none());
        h.state_mut().updates.fetch = Arc::new(|| Err(Message::from("offline")));
        h.state_mut().start_check(Origin::Automatic);
        settle(&mut h);
        assert!(h.state().updates.dialog.is_none());

        fake(&mut h, releases(&newer()));
        h.state_mut().workspace.clear_recent = true;
        h.state_mut().start_check(Origin::Automatic);
        settle(&mut h);
        assert!(h.state().updates.dialog.is_none());
        assert!(h.state().updates.waiting.is_some());
        h.state_mut().workspace.clear_recent = false;
        h.run_steps(2);
        assert!(matches!(h.state().updates.dialog, Some(Dialog::Notice(_))));
    }

    /// Edit › Preferences turns the automatic check off and on.
    #[test]
    fn the_automatic_check_is_a_preference() {
        let mut h = harness(Vec::new());
        assert!(h.state().updates.settings.automatic);
        h.get_by_label(&t!("menu-edit")).click();
        h.run_steps(4);
        h.get_by_label(&format!("{} ⏵", t!("uip-menu-preferences")))
            .hover();
        h.run_steps(4);
        h.get_by_label_contains(&t!("update-menu-automatic"))
            .click();
        h.run_steps(2);
        assert!(!h.state().updates.settings.automatic);
    }

    fn closes(h: &H) -> bool {
        h.output().viewport_output.values().any(|v| {
            v.commands
                .iter()
                .any(|c| matches!(c, egui::ViewportCommand::Close))
        })
    }

    /// The window's close as the system sends it after Quit's command.
    fn close_window(h: &mut H) {
        let viewport = h.input_mut().viewports.entry(egui::ViewportId::ROOT);
        viewport
            .or_default()
            .events
            .push(egui::ViewportEvent::Close);
        h.run_steps(2);
    }

    /// Restart Now quits the way Quit does: an unsaved document is asked
    /// about first; cancelled, the window stays and no restart follows a
    /// later Quit; once the documents are dealt with, the new version is
    /// started after the window has closed.
    #[test]
    fn restart_now_asks_about_unsaved_documents_first() {
        let mut doc = Document::new(image::RgbaImage::new(8, 8), None);
        doc.modified = true;
        let mut h = harness(vec![doc]);
        let exe = PathBuf::from("/opt/atelier/atelier.exe");
        let ready = |h: &mut H| {
            let relaunch = Relaunch::Exe(exe.clone());
            h.state_mut().updates.dialog = Some(Dialog::Ready(Version(9, 9, 9), relaunch));
            h.run_steps(2);
        };
        ready(&mut h);
        h.get_by_label(&t!("update-restart")).click();
        h.step();
        assert!(closes(&h));
        close_window(&mut h);
        assert!(matches!(h.state().confirm, Some(Confirm::Close)));
        click(&mut h, &t!("dialog-cancel"));
        assert!(h.state().confirm.is_none());
        assert_eq!(h.state().updates.restart, None);
        assert_eq!(update::relaunch_asked(), None);

        ready(&mut h);
        click(&mut h, &t!("update-restart"));
        close_window(&mut h);
        assert!(matches!(h.state().confirm, Some(Confirm::Close)));
        click(&mut h, &t!("dialog-confirm-dont-save"));
        assert_eq!(h.state().tab_count(), 0);
        // The close goes on, and this time goes through.
        close_window(&mut h);
        assert_eq!(update::relaunch_asked(), Some(Relaunch::Exe(exe)));
    }

    /// Later: nothing restarts, the new version is for the next start.
    #[test]
    fn restart_later_leaves_the_window_open() {
        let mut h = harness(Vec::new());
        let relaunch = Relaunch::Exe(PathBuf::from("/opt/atelier/atelier.exe"));
        h.state_mut().updates.dialog = Some(Dialog::Ready(Version(9, 9, 9), relaunch));
        h.run_steps(2);
        h.get_by_label(&t!("update-later")).click();
        h.step();
        assert!(!closes(&h));
        assert!(h.state().updates.dialog.is_none() && h.state().updates.restart.is_none());
        close_window(&mut h);
        assert_eq!(update::relaunch_asked(), None);
    }

    /// Update Now with a file the checks refuse (no network: its address
    /// is never reached) says why, with the release page.
    #[test]
    fn a_refused_update_says_why() {
        let mut h = harness(Vec::new());
        let version = newer();
        let json = String::from_utf8(releases(&version)).unwrap();
        let json = json.replace(&format!("sha256:{}", "ab".repeat(32)), "");
        fake(&mut h, json.into_bytes());
        check_from_the_help_menu(&mut h);
        click(&mut h, &t!("update-now"));
        for _ in crate::testing::patience() {
            h.run_steps(1);
            if h.state().updates.job.is_none() {
                break;
            }
        }
        h.run_steps(2);
        let Some(Dialog::Failed { message, page }) = &h.state().updates.dialog else {
            panic!("{:?}", h.state().updates.dialog);
        };
        assert!(message.contains(&t!("update-error-no-digest")), "{message}");
        assert!(page);
    }
}
