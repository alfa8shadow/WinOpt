// Keep profile previews separate from expert trials and from persistent approval.
use super::{EppOriginal, Output, Panel, Request, egui};
use crate::{Language, Section, WinOptApp, pilot, recorder};

#[derive(Default)]
pub(in crate::sweep) struct Guided {
    pub(in crate::sweep) open: bool,
    background: bool,
    sets: bool,
    extended: bool,
    all_apps: bool,
    panel: Panel,
    message: String,
    last: Option<Request>,
}

impl Guided {
    pub(in crate::sweep) fn running(&self) -> bool {
        self.panel.running()
    }
    pub(in crate::sweep) fn finish(&mut self, out: Option<Output>, cancelled: bool, ru: bool) {
        self.last = self.panel.pending.as_ref().map(|(r, _)| r.clone());
        self.message = self.panel.finish(out, cancelled, ru);
    }
    fn review(&mut self, request: &Request) -> Option<EppOriginal> {
        if self.last.as_ref() != Some(request) {
            self.message.clear();
            self.panel.clear_review();
        }
        self.panel
            .reviewed
            .as_ref()
            .filter(|(r, _)| r == request)
            .map(|(_, old)| *old)
    }
}

impl WinOptApp {
    pub(crate) fn open_profile_check(&mut self) {
        self.sweep.guided = Guided {
            open: true,
            ..Default::default()
        };
        self.benchmark_selected_process = None;
        self.process_filter.clear();
        self.refresh_benchmark_processes();
    }

    pub(crate) fn open_cpu_sets(&mut self) {
        self.sweep.guided = Guided {
            open: true,
            sets: true,
            ..Default::default()
        };
        self.sweep.sets = Default::default();
        self.benchmark_selected_process = None;
        self.process_filter.clear();
        self.work(
            || {
                (
                    winopt_diag::cpu_sets::physical_cores(),
                    crate::work::processes(),
                )
            },
            |app, (cores, rows)| match (cores, rows) {
                (Ok(list), Ok(processes)) => {
                    app.sweep.sets.cores = list;
                    app.benchmark_processes = processes;
                }
                (Err(_), _) => {}
                (_, Err(e)) => app.task_error = Some(e),
            },
        );
    }

    pub(crate) fn open_background_check(&mut self) {
        self.open_profile_check();
        self.sweep.guided.background = true;
        self.sweep.open_background_session();
    }

    pub(crate) fn show_profile_check(
        &mut self,
        ui: &mut egui::Ui,
        title: &str,
        target: u8,
        saving: bool,
        p_cap: Option<u8>,
    ) -> bool {
        if !self.sweep.guided.open {
            return false;
        }
        let ru = self.localizer.language() == Language::Russian;
        let tr = |r, e| if ru { r } else { e };
        let background = self.sweep.guided.background;
        let sets = self.sweep.guided.sets;
        if sets {
            ui.heading(tr("Ядра процессора для игры", "Game CPU Sets"));
            if self.sweep.sets.running() {
                ui.label(self.sweep.sets.progress(ru));
                if ui
                    .add_enabled(
                        self.sweep.pipe.is_some(),
                        egui::Button::new(tr("Остановить и восстановить", "Stop and restore")),
                    )
                    .clicked()
                {
                    self.sweep.pipe.take();
                }
                return true;
            }
        } else if background {
            ui.heading(tr(
                "Фоновые задачи во время игры",
                "Background tasks while playing",
            ));
            if self.sweep.background.running() {
                ui.label(
                    self.sweep
                        .background
                        .progress(ru, self.sweep.pipe.is_none()),
                );
                if ui
                    .add_enabled(
                        self.sweep.pipe.is_some(),
                        egui::Button::new(tr("Остановить и восстановить", "Stop and restore")),
                    )
                    .clicked()
                {
                    self.sweep.pipe.take();
                }
                return true;
            }
        } else {
            ui.heading(format!("{} · {title}", tr("Проверка в игре", "Game test")));
        }
        if self.sweep.guided.running() {
            ui.label(
                self.sweep
                    .guided
                    .panel
                    .progress(ru, self.sweep.pipe.is_none()),
            );
            if ui
                .add_enabled(
                    self.sweep.pipe.is_some(),
                    egui::Button::new(tr("Отменить", "Cancel")),
                )
                .clicked()
            {
                self.sweep.pipe.take();
            }
            return true;
        }
        if ui
            .button(tr("Назад к профилям", "Back to profiles"))
            .clicked()
        {
            self.sweep.guided = Default::default();
            return true;
        }
        if sets {
            ui.label(tr("Выберите игру. CPU Sets подсказывают Windows, на каких ядрах выполнять её потоки. Игра может задавать собственные правила. Ограничение числа ядер иногда снижает FPS.","Choose a game. CPU Sets guide Windows thread scheduling. Games can override these defaults. Using fewer cores can reduce FPS."));
            let selected = self.sweep.sets_mode(ui, ru);
            if self.pending.is_none() && self.sweep.sets.cores.is_empty() {
                ui.label(tr(
                    "Карта ядер недоступна. Настройки не изменены.",
                    "CPU Set map unavailable. Settings unchanged.",
                ));
                if ui.button(tr("Повторить проверку", "Retry")).clicked() {
                    self.open_cpu_sets();
                }
                return true;
            }
            if !selected {
                return true;
            }
        } else if background {
            ui.label(tr("Выберите игру, затем отметьте до четырёх фоновых задач, которые могут работать медленнее. Пока окно игры активно, Windows будет реже отдавать процессор этим задачам при конкуренции за ресурсы. Схема питания и приоритет самой игры сохранятся.", "Choose the game, then up to four jobs that can run slower. When the game has focus and tasks compete for CPU time, Windows gives those jobs lower priority. Game priority and power settings stay unchanged."));
            if !self.sweep.status.is_empty() {
                ui.strong(&self.sweep.status);
            }
        } else {
            ui.label(tr("Запустите игру и выберите её в списке. Повторите одну и ту же сцену. WinOpt сравнит плавность до и во время изменения, затем вернёт исходную настройку.","Start a game and select it below. Repeat the same scene. WinOpt compares frame pacing before and during the change, then restores your original setting."));
        }
        if self.busy() || self.automatic_active() || self.capture_running || self.confirm.is_some()
        {
            ui.label(tr(
                "Сначала завершите текущую задачу.",
                "Finish the current task first.",
            ));
            return true;
        }
        if self.pending.is_some() {
            ui.spinner();
            return true;
        }
        if background {
            self.sweep.cpu_policy(ui, ru);
        }
        ui.horizontal_wrapped(|ui| {
            let was_all = self.sweep.guided.all_apps;
            ui.selectable_value(
                &mut self.sweep.guided.all_apps,
                false,
                tr("Распознанные игры", "Recognized games"),
            );
            ui.selectable_value(
                &mut self.sweep.guided.all_apps,
                true,
                tr("Все программы", "All apps"),
            );
            if was_all != self.sweep.guided.all_apps {
                self.benchmark_selected_process = None;
                self.sweep.guided.panel.clear_review();
            }
        });
        if self.sweep.guided.all_apps {
            self.process_picker(ui);
        } else {
            let mut found = false;
            for (i, p) in self.benchmark_processes.iter().enumerate() {
                if let Some(name) = pilot::game_name(&p.executable) {
                    found = true;
                    if ui
                        .selectable_label(
                            self.benchmark_selected_process == Some(i),
                            format!("{name} · {}", p.pid),
                        )
                        .on_hover_text(&p.executable)
                        .clicked()
                    {
                        self.sweep.reset_background();
                        self.benchmark_selected_process = Some(i);
                    }
                }
            }
            if !found {
                ui.label(tr(
                    "Игр из списка пока нет. Если игра уже запущена, откройте «Все программы».",
                    "No recognized games. If your game is running, choose All apps.",
                ));
            }
            if ui.button(tr("Обновить список", "Refresh list")).clicked() {
                self.benchmark_selected_process = None;
                self.refresh_benchmark_processes();
            }
        }
        if self.pending.is_some() {
            self.sweep.guided.panel.clear_review();
            return true;
        }
        let Some(row) = self
            .benchmark_selected_process
            .and_then(|i| self.benchmark_processes.get(i))
        else {
            self.sweep.guided.panel.clear_review();
            if self.sweep.guided.all_apps
                && let Some(status) = &self.capture_status
            {
                ui.label(status);
            }
            return true;
        };
        if !self.sweep.guided.all_apps && pilot::game_name(&row.executable).is_none() {
            self.benchmark_selected_process = None;
            self.sweep.guided.panel.clear_review();
            return true;
        }
        ui.strong(format!("{} · PID {}", row.name, row.pid));
        ui.separator();
        if sets {
            self.sweep.sets_form(ui, ru, row, &self.benchmark_processes);
            return true;
        }
        if background {
            self.sweep.background_job_picker(
                ui,
                ru,
                row,
                &self.benchmark_processes,
                &self.diagnostics,
                crate::sweep::background::JobView::Guided,
            );
            return true;
        }
        ui.strong(tr("Диагностика без изменений", "Read-only diagnostics"));
        let available = recorder::available(self.presentmon_executable.trim());
        let mut mode = None;
        ui.horizontal_wrapped(|ui| {
            if ui
                .button(tr("Нагрузка · 15 с", "Process load · 15 s"))
                .clicked()
            {
                mode = Some(crate::sweep::Run::Load);
            }
            if ui
                .add_enabled(
                    available,
                    egui::Button::new(tr("Кадры и нагрузка · 30 с", "Frames and load · 30 s")),
                )
                .clicked()
            {
                mode = Some(crate::sweep::Run::Quick);
            }
        });
        if let Some(mode) = mode {
            let game = row.clone();
            match self.launch_sweep(&game, mode) {
                Ok(()) => {
                    self.manual = true;
                    self.sweep.guided.panel.clear_review();
                    self.power_approved = false;
                    self.profile_approved = false;
                }
                Err(e) => self.task_error = Some(e.to_string()),
            }
            return true;
        }
        ui.small(tr("Первый замер покажет, какие программы занимают процессор и память. Результаты откроются в «Замеры и настройки».","The first test shows which programs use CPU and memory. Results open in Tests and settings."));
        if !available {
            ui.label(tr(
                "Для записи кадров нужен PresentMon. Встроенная версия доступна в Windows.",
                "Frame capture requires PresentMon. The bundled version is available on Windows.",
            ));
            return true;
        }
        ui.small(tr("Для записи кадров перейдите в игру за 15 секунд. Запись сохранится в winopt-captures.","For frame capture switch to the game within 15 seconds. The capture stays in winopt-captures."));
        ui.separator();
        ui.strong(tr("Сравнить с профилем", "Compare with profile"));
        let Ok(path) = pilot::journal() else {
            ui.label(tr(
                "Журнал восстановления недоступен.",
                "Recovery journal unavailable.",
            ));
            return true;
        };
        let Some(database) = path.to_str() else {
            ui.label(tr("Недопустимый путь журнала.", "Invalid journal path."));
            return true;
        };
        let check = &mut self.sweep.guided;
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut check.extended, false, tr("Два замера", "Two captures"));
            ui.selectable_value(
                &mut check.extended,
                true,
                tr("Серия с повторной проверкой", "Repeated study"),
            );
        });
        if check.extended {
            ui.label(tr("Зациклите сцену. Около 9 минут за серию. При улучшении серия повторится. До 30 записей по 30 секунд и 8 временных изменений с проверкой отката. Допустимая потеря среднего FPS — 1%.","Loop the scene. Each pass takes about 9 minutes. A gain triggers another pass. Up to 30 captures of 30 seconds and 8 temporary changes with verified rollback. Average FPS loss limit is 1%."));
        } else {
            ui.label(tr(
                "Две записи по 30 секунд. Одной пары мало для уверенного вывода.",
                "Two 30-second captures. A single pair cannot establish a reliable gain.",
            ));
        }
        let request = Request {
            p_cap,
            study_budget: check.extended.then_some(1),
            target,
            seconds: 60,
            database: database.into(),
            recorder: Some(self.presentmon_executable.trim().into()),
            process: Some((row.pid, row.started, row.name.clone())),
        };
        let expected = check.review(&request);
        if !check.message.is_empty() {
            ui.label(&check.message);
            if ui
                .button(tr("Открыть восстановление", "Open recovery"))
                .clicked()
            {
                self.restore_database_path = database.into();
                self.restore_report = None;
                self.restore_error = None;
                self.selected_section = Section::RestoreCenter;
                return true;
            }
        }
        if let Some(old) = expected {
            if old.class1.is_none()
                && ((saving && old.base >= target) || (!saving && old.base <= target))
            {
                ui.label(tr(
                    "Текущая настройка уже соответствует цели профиля.",
                    "Your setting already meets the profile goal.",
                ));
                return true;
            }
            ui.strong(old.transition(target, p_cap, ru));
            ui.small(tr("Чем ниже EPP, тем сильнее приоритет производительности. Чем выше, тем важнее экономия энергии.", "Lower EPP favors performance. Higher EPP favors energy savings."));
            ui.label(tr("Изменение действует на весь ПК при питании от сети. Возможны нагрев или снижение скорости. Записи останутся в winopt-captures. Профиль не сохраняется. После запуска перейдите в игру за 15 секунд.","Affects the whole PC on AC power. Heat may increase or apps may slow down. Recordings remain in winopt-captures. The profile is not saved. Switch to the game within 15 seconds."));
        }
        let action = if expected.is_some() {
            tr(
                "Разрешить временные изменения и начать",
                "Approve temporary changes and start",
            )
        } else {
            tr("Проверить без изменений", "Check without changes")
        };
        if ui.button(action).clicked() {
            check.panel.clear_review();
            check.message.clear();
            let result = super::runner().and_then(|mut cmd| {
                if expected.is_some()
                    && let Some(parent) = path.parent()
                {
                    std::fs::create_dir_all(parent)?;
                }
                request.configure(&mut cmd, expected);
                self.sweep.start(cmd)
            });
            match result {
                Ok(()) => {
                    self.sweep.guided.panel.pending = Some((request, expected));
                    self.power_approved = false;
                    self.profile_approved = false;
                    self.restore_database_path = database.into();
                    self.restore_report = None;
                    self.restore_error = None;
                }
                Err(e) => self.task_error = Some(e.to_string()),
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn changing_game_profile_or_study_discards_review() {
        let request = Request {
            p_cap: None,
            study_budget: None,
            target: 15,
            seconds: 60,
            database: "test.db".into(),
            recorder: Some("@builtin".into()),
            process: Some((42, 10, "game.exe".into())),
        };
        for changed in [
            Request {
                target: 5,
                ..request.clone()
            },
            Request {
                process: Some((42, 11, "game.exe".into())),
                ..request.clone()
            },
            Request {
                study_budget: Some(1),
                ..request.clone()
            },
            Request {
                database: "other.db".into(),
                ..request.clone()
            },
        ] {
            let mut check = Guided {
                last: Some(request.clone()),
                ..Default::default()
            };
            let old = EppOriginal {
                base: 33,
                class1: Some(45),
            };
            check.panel.reviewed = Some((request.clone(), old));
            assert_eq!(check.review(&request), Some(old));
            assert_eq!(check.review(&changed), None);
            assert_eq!(check.review(&request), None);
        }
    }
}
