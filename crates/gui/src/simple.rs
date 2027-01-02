use super::*;
use crate::sweep::epp::EppOriginal;
use egui::{RichText, Ui};
use std::sync::mpsc;
use winopt_profiles::{PROFILE_SCHEMA_VERSION, PerformanceProfile, ProfileKind};

pub(super) fn database() -> String {
    "winopt-transactions.db".into()
}

#[derive(Default)]
pub(super) struct Auto {
    apps: Option<Vec<ProcessRow>>,
    filter: String,
    selected: Option<ProcessRow>,
    plan: String,
    session: profiles::Editor,
    trial: Option<Stage>,
    message: String,
}

enum Stage {
    Preview(Option<EppOriginal>),
    Ready(EppOriginal),
    Running(EppOriginal),
    Waiting(
        EppOriginal,
        mpsc::Sender<()>,
        JoinHandle<Result<ProcessRow, String>>,
    ),
    Stopping,
}

impl Auto {
    pub(super) fn running(&self) -> bool {
        self.session.running()
            || matches!(
                self.trial,
                Some(Stage::Running(_) | Stage::Waiting(..) | Stage::Stopping | Stage::Preview(_))
            )
    }
    fn start_plan(&mut self, app: &ProcessRow) -> Result<(), String> {
        let path = Preferences::path()
            .map_err(|e| e.to_string())?
            .with_file_name("session-auto.json");
        let profile = PerformanceProfile {
            schema_version: PROFILE_SCHEMA_VERSION,
            id: "auto".into(),
            kind: ProfileKind::Custom,
            name: app.name.clone(),
            power_plan_guid: Some(self.plan.clone()),
            executable_paths: vec![app.executable.clone()],
        };
        let bytes = serde_json::to_vec_pretty(&profile).map_err(|e| e.to_string())?;
        preferences::write_file(&path, &bytes).map_err(|e| e.to_string())?;
        self.session
            .start_auto(path.to_str().ok_or("Invalid path")?, &profile, &database())
            .map_err(|e| e.to_string())
    }
}

fn new_instance(previous: &ProcessRow, current: &ProcessRow) -> bool {
    current
        .executable
        .eq_ignore_ascii_case(&previous.executable)
        && current.pid != 0
        && current.started > previous.started
        && current.started > 0
}
fn watch(previous: ProcessRow, old: EppOriginal, ctx: egui::Context) -> Result<Stage, String> {
    use sysinfo::{ProcessRefreshKind, UpdateKind};
    let (send, stop) = mpsc::channel();
    let task = thread::Builder::new()
        .name("winopt-auto".into())
        .spawn(move || {
            let mut seen_exit = false;
            let mut system = System::new().map_err(|e| e.to_string())?;
            while matches!(
                stop.recv_timeout(Duration::from_secs(8)),
                Err(mpsc::RecvTimeoutError::Timeout)
            ) {
                system.refresh_processes_specifics(
                    ProcessesToUpdate::All,
                    true,
                    ProcessRefreshKind::nothing()
                        .with_exe(UpdateKind::OnlyIfNotSet)
                        .without_tasks(),
                );
                let mut present = false;
                for p in system.processes().values() {
                    if let Some(path) = p
                        .exe()
                        .and_then(Path::to_str)
                        .filter(|s| s.eq_ignore_ascii_case(&previous.executable))
                    {
                        present = true;
                        let row = ProcessRow {
                            pid: p.pid().as_u32(),
                            name: p.name().to_string_lossy().into_owned(),
                            started: p.start_time(),
                            executable: path.into(),
                        };
                        if seen_exit && new_instance(&previous, &row) {
                            ctx.request_repaint();
                            return Ok(row);
                        }
                    }
                }
                if !present {
                    seen_exit = true;
                }
            }
            Err("Stopped".into())
        })
        .map_err(|e| e.to_string())?;
    Ok(Stage::Waiting(old, send, task))
}
fn eligible(old: EppOriginal, approved: Option<EppOriginal>) -> bool {
    let change = match old.class1 {
        Some(other) => other <= 100 && (other > 15 || old.base != 100),
        None => old.base > 15,
    };
    change && old.base <= 100 && approved.is_none_or(|v| v == old)
}

impl WinOptApp {
    fn refresh_apps(&mut self) {
        self.auto = Auto::default();
        self.auto.apps = Some(Vec::new());
        self.work(
            || (work::processes(), get_state().ok()),
            |app, (rows, state)| {
                app.power_status = state;
                match rows {
                    Ok(mut rows) => {
                        rows.sort_by_key(|r| std::cmp::Reverse(r.started));
                        let mut paths = std::collections::HashSet::new();
                        let win = std::env::var("WINDIR").ok().map(|p| p.to_ascii_lowercase());
                        rows.retain(|p| {
                            let path = p.executable.to_ascii_lowercase();
                            p.pid != 0
                                && p.started != 0
                                && path.ends_with(".exe")
                                && !p.name.eq_ignore_ascii_case("WinOpt.exe")
                                && !p.name.to_ascii_lowercase().starts_with("winopt-")
                                && !win
                                    .as_ref()
                                    .is_some_and(|dir| Path::new(&path).starts_with(dir))
                                && paths.insert(path)
                        });
                        rows.sort_by_cached_key(|r| r.name.to_lowercase());
                        app.auto.apps = Some(rows);
                    }
                    Err(e) => app.task_error = Some(e),
                }
            },
        );
    }
    fn trial_step(&mut self, stage: Stage, ctx: &egui::Context) -> Result<Option<Stage>, String> {
        let row = self.auto.selected.as_ref().ok_or("Missing application")?;
        match stage {
            Stage::Waiting(old, stop, job) if job.is_finished() => {
                let next = job.join().map_err(|_| "Watcher stopped")??;
                drop(stop);
                self.sweep
                    .simple_start(&next, database(), None)
                    .map_err(|e| e.to_string())?;
                self.auto.message.clear();
                self.auto.selected = Some(next);
                Ok(Some(Stage::Preview(Some(old))))
            }
            Stage::Preview(approval) => {
                let Some(old) = self.sweep.simple_review() else {
                    return Err(self.tr("Проверка не пройдена. Подключите питание, выберите сбалансированную схему и проверьте, что программа открыта.","Check AC power, the Balanced plan and that the app is running.").into());
                };
                if !eligible(old, approval) {
                    return Err(self.tr("Настройки изменились или процессор уже настроен на производительность. Изменений нет.","Settings changed or the CPU already favors performance. No changes.").into());
                }
                if approval.is_some() {
                    self.sweep
                        .simple_start(row, database(), Some(old))
                        .map_err(|e| e.to_string())?;
                    Ok(Some(Stage::Running(old)))
                } else {
                    Ok(Some(Stage::Ready(old)))
                }
            }
            Stage::Running(old) if self.sweep.simple_verified() => {
                self.auto.message = self
                    .tr(
                        "Исходные настройки процессора восстановлены.",
                        "Original CPU settings restored.",
                    )
                    .into();
                watch(row.clone(), old, ctx.clone()).map(Some)
            }
            Stage::Stopping if self.sweep.simple_verified() => {
                self.auto.message = self
                    .tr(
                        "Режим выключен. Настройки восстановлены.",
                        "Off. Settings restored.",
                    )
                    .into();
                Ok(None)
            }
            Stage::Stopping | Stage::Running(_) => Err(self.sweep.simple_status().to_owned()),
            other => Ok(Some(other)),
        }
    }
    pub(super) fn poll_auto(&mut self, ctx: &egui::Context) {
        let ru = self.localizer.language() == Language::Russian;
        if self.auto.session.poll(ru) {
            self.auto.message = self.auto.session.auto_status(ru).into();
            self.restore_report = None;
        }
        if self.auto.running() {
            ctx.request_repaint_after(Duration::from_secs(if self.busy() { 1 } else { 5 }));
        }
        if !self.busy()
            && let Some(stage) = self.auto.trial.take()
        {
            match self.trial_step(stage, ctx) {
                Ok(next) => self.auto.trial = next,
                Err(e) => self.task_error = Some(e),
            }
        }
    }
    fn auto_state(&self) -> &str {
        if self.auto.session.running() {
            return self
                .auto
                .session
                .auto_status(self.localizer.language() == Language::Russian);
        }
        match self.auto.trial {
            Some(Stage::Preview(_)) => self.tr(
                "Проверяем питание и настройки процессора…",
                "Checking power and CPU settings…",
            ),
            Some(Stage::Running(_)) => self.tr(
                "Режим производительности · до 10 минут",
                "Performance session · up to 10 minutes",
            ),
            Some(Stage::Waiting(..)) => {
                self.tr("Ожидание следующего запуска", "Waiting for next launch")
            }
            Some(Stage::Stopping) => self.tr("Возвращаем настройки…", "Restoring settings…"),
            _ if !self.prefs.live => self.tr("Мониторинг выключен", "Monitoring is off"),
            _ if self.prefs.pause_unfocused => self.tr(
                "WinOpt приостанавливает мониторинг при переходе в другое окно.",
                "WinOpt pauses monitoring when you switch windows.",
            ),
            _ => self.tr(
                "Настройте автоматическую паузу и режим для игры.",
                "Set up automatic pause and game mode.",
            ),
        }
    }
    pub(super) fn auto_banner(&mut self, ui: &mut Ui) {
        let p = design::colors(ui);
        design::wash(ui, p.accent);
        let active = self.auto.running();
        let name = if active {
            self.auto.selected.as_ref().map(|s| s.name.clone())
        } else {
            None
        };
        ui.horizontal(|ui| {
            let width = (ui.available_width() - 165.).max(130.);
            ui.allocate_ui_with_layout(
                egui::vec2(width, 54.),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.spacing_mut().item_spacing.y = 4.;
                    ui.label(
                        RichText::new(name.as_deref().unwrap_or(
                            self.tr("Автопауза и игровой режим", "Auto pause and game mode"),
                        ))
                        .font(design::bold(20.)),
                    );
                    design::muted(ui, self.auto_state());
                },
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_sized(
                        [138., 38.],
                        egui::Button::new(self.tr("Настроить", "Configure")).fill(p.chosen),
                    )
                    .clicked()
                {
                    self.manual = false;
                    self.selected_section = Section::Optimizer;
                }
            });
        });
    }
    pub(super) fn optimization_page(&mut self, ui: &mut Ui) {
        let active = self.pilot.running() || self.pilot.saved();
        let locked = active || self.auto.running() || self.busy();
        ui.add_enabled_ui(!locked, |ui| {
            ui.horizontal_wrapped(|ui| {
                let mode = if active {
                    0
                } else if self.manual {
                    2
                } else if self.custom_app || self.auto.running() {
                    1
                } else {
                    0
                };
                for (i, title) in [
                    self.tr("Готовые профили", "Presets"),
                    self.tr("Своя программа", "Custom app"),
                    self.tr("Замеры и настройки", "Tests and settings"),
                ]
                .into_iter()
                .enumerate()
                {
                    if ui.selectable_label(mode == i, title).clicked() {
                        self.manual = i == 2;
                        self.custom_app = i == 1;
                    }
                }
            });
        });
        ui.add_space(12.);
        if active {
            self.preset_page(ui);
        } else if self.manual {
            self.optimizer(ui);
        } else if self.capture_running {
            ui.label(self.tr(
                "Перед включением профиля завершите запись в бенчмарке.",
                "Finish benchmark capture before enabling a profile.",
            ));
            if ui.button(self.tr("К записи", "Open capture")).clicked() {
                self.selected_section = Section::Benchmark;
            }
        } else if self.custom_app || self.auto.running() {
            self.simple_page(ui);
        } else {
            self.preset_page(ui);
        }
    }
    pub(super) fn simple_page(&mut self, ui: &mut Ui) {
        let ru = self.localizer.language() == Language::Russian;
        let tr = |r, e| if ru { r } else { e };
        ui.spacing_mut().item_spacing.y = 10.;
        let p = design::colors(ui);
        design::wash(ui, p.accent);
        self.game_picker(ui, ru);
        ui.add_space(18.);
        ui.label(RichText::new(tr("Автопауза", "Automatic pause")).font(design::bold(20.)));
        design::switch(
            ui,
            &mut self.prefs.pause_unfocused,
            tr(
                "Приостанавливать мониторинг при переходе в другое окно",
                "Pause monitoring when another app has focus",
            ),
        );
        design::muted(
            ui,
            tr(
                "Когда вы вернётесь в WinOpt, показания обновятся автоматически.",
                "Readings resume automatically when you return to WinOpt.",
            ),
        );
        ui.add_space(16.);
    }
    fn game_picker(&mut self, ui: &mut Ui, ru: bool) {
        let tr = |r, e| if ru { r } else { e };
        let p = design::colors(ui);
        ui.label(
            RichText::new(if self.auto.running() {
                tr("Состояние режима", "Mode status")
            } else {
                tr("Выберите программу", "Select an application")
            })
            .font(design::bold(20.)),
        );
        if !self.auto.message.is_empty() {
            ui.label(&self.auto.message);
        }
        if self.auto.running() {
            if let Some(row) = &self.auto.selected {
                ui.strong(&row.name);
            }
            ui.label(self.auto_state());
            if !matches!(self.auto.trial, Some(Stage::Stopping | Stage::Preview(_)))
                && ui.button(tr("Остановить", "Stop")).clicked()
            {
                if self.auto.session.running() {
                    self.auto.session.stop_auto();
                } else if self.busy() {
                    self.sweep.simple_stop();
                    self.auto.trial = Some(Stage::Stopping);
                } else {
                    self.auto.trial = None;
                    self.auto.message = tr("Игровой режим выключен.", "Game mode off.").into();
                }
            }
            return;
        }
        if self.auto.apps.is_none() {
            self.refresh_apps();
            return;
        }
        ui.label(tr(
            "Запустите игру и выберите её ниже. WinOpt проверит доступные настройки без изменений в Windows.",
            "Start your game and select it below. WinOpt will check available options without changing Windows.",
        ));
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.auto.filter)
                    .hint_text(tr("Поиск по названию", "Search by name")),
            );
            if ui.button(tr("Обновить список", "Refresh list")).clicked() {
                self.refresh_apps();
            }
        });
        let query = self.auto.filter.to_lowercase();
        let mut found = false;
        let mut picked = false;
        egui::ScrollArea::vertical()
            .id_salt("apps")
            .max_height(172.)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for row in self
                    .auto
                    .apps
                    .iter()
                    .flatten()
                    .filter(|r| r.name.to_lowercase().contains(&query))
                {
                    found = true;
                    if ui
                        .selectable_label(
                            self.auto
                                .selected
                                .as_ref()
                                .is_some_and(|s| s.pid == row.pid),
                            &row.name,
                        )
                        .on_hover_text(&row.executable)
                        .clicked()
                    {
                        picked = true;
                        self.auto.selected = Some(row.clone());
                        self.auto.trial = None;
                        self.auto.message.clear();
                        self.task_error = None;
                    }
                }
                if !found {
                    ui.label(tr(
                        "Программа не найдена. Проверьте название и обновите список.",
                        "App not found. Check the name and refresh.",
                    ));
                }
            });
        let Some(row) = self.auto.selected.clone() else {
            return;
        };
        ui.add_space(6.);
        ui.label(
            RichText::new(&row.name)
                .font(design::bold(18.))
                .color(p.blue),
        )
        .on_hover_text(&row.executable);
        let Some(state) = &self.power_status else {
            ui.label(tr("Схемы питания недоступны.", "Power plans unavailable."));
            return;
        };
        let balanced = state
            .installed(winopt_power::BALANCED_GUID)
            .is_some_and(|p| p.active);
        let alternatives: Vec<_> = state.plans.iter().filter(|p| !p.active).collect();
        if !balanced && alternatives.is_empty() {
            ui.label(tr(
                "Для этой схемы нет доступных изменений.",
                "No changes available for this plan.",
            ));
            return;
        }
        if balanced
            && !alternatives.is_empty()
            && ui
                .radio_value(
                    &mut self.auto.plan,
                    String::new(),
                    tr(
                        "Приоритет производительности процессора",
                        "Favor CPU performance",
                    ),
                )
                .changed()
        {
            self.auto.trial = None;
        }
        for plan in alternatives {
            if ui
                .radio_value(&mut self.auto.plan, plan.guid.clone(), &plan.name)
                .changed()
            {
                self.auto.trial = None;
            }
        }
        if self.auto.plan.is_empty() {
            if !balanced {
                return;
            }
            ui.label(tr("Сейчас и при следующих запусках программы WinOpt повысит приоритет производительности процессора для всего ПК. Возможны нагрев и шум.","Now and on subsequent launches, Windows will favor CPU performance system-wide. Heat and fan noise may increase."));
            ui.label(tr("Исходные настройки вернутся через 10 минут, при выходе из программы или при переходе на батарею.","Settings are restored after 10 minutes, on app exit or on battery power."));
        } else {
            ui.label(tr("При запуске программы WinOpt включит выбранную схему для всего ПК. После выхода или отключения питания вернёт прежнюю.","WinOpt will switch the whole PC to this plan while the app runs and restore it on exit or loss of AC power."));
        }
        design::muted(
            ui,
            tr(
                "Только от сети. Разрешение действует до остановки или выхода из WinOpt.",
                "AC only. Permission ends when you stop or quit WinOpt.",
            ),
        );
        let old = if let Some(Stage::Ready(old)) = self.auto.trial {
            Some(old)
        } else {
            None
        };
        if let Some(v) = old {
            ui.colored_label(
                p.good,
                tr(
                    "Проверка пройдена. Можно включить игровой режим.",
                    "Ready to enable game mode.",
                ),
            );
            ui.label(v.transition(15, Some(15), ru));
        }
        let check = self.auto.plan.is_empty() && old.is_none();
        let label = if check {
            tr("Проверить совместимость", "Check compatibility")
        } else {
            tr("Включить игровой режим", "Enable game mode")
        };
        if (check && picked)
            || ui
                .add_sized(
                    [268., 38.],
                    egui::Button::new(label).fill(design::colors(ui).chosen),
                )
                .clicked()
        {
            self.auto.message.clear();
            self.task_error = None;
            self.restore_report = None;
            self.restore_database_path = database();
            if self.auto.plan.is_empty() {
                match self.sweep.simple_start(&row, database(), old) {
                    Ok(()) => {
                        self.auto.trial = Some(old.map_or(Stage::Preview(None), Stage::Running))
                    }
                    Err(e) => self.task_error = Some(e.to_string()),
                }
            } else if let Err(e) = self.auto.start_plan(&row) {
                self.task_error = Some(e);
            }
            ui.ctx().request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn approval_is_scoped_to_the_reviewed_value() {
        let single = |base| EppOriginal { base, class1: None };
        let both = |a, b| EppOriginal {
            base: a,
            class1: Some(b),
        };
        assert!(eligible(single(33), Some(single(33))));
        assert!(!eligible(single(34), Some(single(33))));
        assert!(!eligible(single(15), None));
        assert!(!eligible(single(10), None));
        assert!(!eligible(single(101), None));
        assert!(eligible(both(15, 42), None));
        assert!(eligible(both(15, 15), None));
        assert!(!eligible(both(100, 5), None));
        assert!(!eligible(both(33, 50), Some(single(33))));
        assert!(!eligible(both(33, 50), Some(both(33, 49))));
        assert!(eligible(both(33, 50), Some(both(33, 50))));
    }
    #[test]
    fn no_restart_for_same_session_or_different_path() {
        let p = ProcessRow {
            pid: 42,
            started: 30,
            name: "game.exe".into(),
            executable: r"C:\Game.exe".into(),
        };
        let mut q = p.clone();
        assert!(!new_instance(&p, &q));
        q.started += 1;
        assert!(new_instance(&p, &q));
        q.executable = r"D:\Game.exe".into();
        assert!(!new_instance(&p, &q));
    }
}
