use super::{Output, ProcessRow, Sweep, egui, runner};
use std::collections::BTreeSet;
use winopt_diag::cpu_sets::{Core, classes, matches_preview, targets};
use winopt_optimizer::{MAX_FOCUS_JOBS, supports_background_trial};

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Mode {
    #[default]
    Auto,
    Performance,
    Split,
    Custom,
}

#[derive(Default)]
pub(super) struct Sets {
    pub(super) cores: Vec<Core>,
    mode: Mode,
    chosen: BTreeSet<u32>,
    jobs: BTreeSet<(u32, u64)>,
    reviewed: Option<(Vec<String>, String)>,
    pending: Option<(Vec<String>, bool)>,
    message: String,
}

impl Sets {
    pub(super) fn running(&self) -> bool {
        self.pending.is_some()
    }

    pub(super) fn finish(&mut self, out: Option<Output>, cancelled: bool, ru: bool) {
        let Some((args, apply)) = self.pending.take() else {
            return;
        };
        self.reviewed = None;
        let tr = |r, e| if ru { r } else { e };
        let fail = if apply {
            tr(
                "Сеанс прерван. Если возврат не подтверждён, перезапустите выбранные программы.",
                "Session interrupted. Restart selected apps if restoration was not verified.",
            )
        } else {
            tr(
                "Проверка не прошла. Обновите список. Защищённые процессы могут запрещать доступ.",
                "Preview failed. Refresh the list. Protected processes may deny access.",
            )
        };
        self.message = fail.into();
        let Some(out) = out else { return };
        if !out.status.success() {
            self.message
                .push_str(&format!(" {}", String::from_utf8_lossy(&out.stderr).trim()));
            return;
        }
        let Ok(data) = serde_json::from_slice::<serde_json::Value>(&out.stdout) else {
            return;
        };
        if !apply && !cancelled && data["event"] == "preview" {
            if let Some(token) = data["review"]
                .as_str()
                .filter(|v| matches_preview(&self.cores, &args, v))
            {
                self.reviewed = Some((args, token.to_owned()));
                self.message.clear();
            }
        } else if apply
            && data["event"] == "restored"
            && let Some(n) = data["activations"].as_u64()
        {
            self.message = if ru {
                format!(
                    "Сеанс завершён. Исходные наборы проверены для работающих процессов. Применений: {n}."
                )
            } else {
                format!(
                    "Session ended. Original sets verified for surviving processes. Applications: {n}."
                )
            };
        } else if !apply && cancelled {
            self.message.clear();
        }
    }

    pub(super) fn clear_selection(&mut self) {
        if !self.running() {
            self.jobs.clear();
            self.reviewed = None;
            self.message.clear();
        }
    }

    pub(super) fn progress(&self, ru: bool) -> &'static str {
        match (ru, self.pending.as_ref().is_some_and(|p| p.1)) {
            (true, true) => {
                "Сеанс CPU Sets. Перейдите в игру. При потере фокуса WinOpt возвращает исходные наборы."
            }
            (false, true) => {
                "CPU Set session. Switch to the game. Losing focus restores the original sets."
            }
            (true, false) => "Проверяем процессы и наборы без изменений…",
            (false, false) => "Checking processes and sets without changes…",
        }
    }
}

impl Sweep {
    pub(super) fn sets_mode(&mut self, ui: &mut egui::Ui, ru: bool) -> bool {
        let tr = |r, e| if ru { r } else { e };
        let state = &mut self.sets;
        let levels = classes(&state.cores);
        let before = state.mode;
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(
                &mut state.mode,
                Mode::Auto,
                tr("Автоматически", "Automatic"),
            );
            ui.add_enabled_ui(levels.is_some(), |ui| {
                ui.selectable_value(
                    &mut state.mode,
                    Mode::Performance,
                    tr("Только P-ядра", "P-cores only"),
                );
                ui.selectable_value(
                    &mut state.mode,
                    Mode::Split,
                    tr("Разделить нагрузку", "Split workload"),
                );
            });
            ui.add_enabled_ui(!state.cores.is_empty(), |ui| {
                ui.selectable_value(
                    &mut state.mode,
                    Mode::Custom,
                    tr("Выбрать ядра", "Custom cores"),
                );
            });
        });
        if before != state.mode {
            state.clear_selection();
        }
        if levels.is_none() && !state.cores.is_empty() {
            ui.small(tr(
                "Два класса ядер не обнаружены. Доступен ручной выбор.",
                "Two distinct classes not detected. Manual selection is available.",
            ));
        }
        if state.mode == Mode::Auto {
            ui.label(tr(
                "Распределением управляет Windows. WinOpt ничего не меняет.",
                "Windows manages scheduling. WinOpt makes no changes.",
            ));
            return false;
        }
        true
    }

    pub(super) fn sets_form(
        &mut self,
        ui: &mut egui::Ui,
        ru: bool,
        game: &ProcessRow,
        rows: &[ProcessRow],
    ) {
        let tr = |r, e| if ru { r } else { e };
        let state = &mut self.sets;
        let levels = classes(&state.cores);
        let mut jobs = Vec::new();
        if state.mode == Mode::Split {
            ui.label(tr("Игра получит P-ядра. Выберите до четырёх фоновых задач для E-ядер. Не выбирайте запись или трансляцию.","The game gets P-cores. Select up to four background jobs for E-cores. Avoid recording and streaming."));
            for row in rows.iter().filter(|p| {
                p.pid != game.pid && p.started != 0 && supports_background_trial(&p.name)
            }) {
                let key = (row.pid, row.started);
                let mut checked = state.jobs.contains(&key);
                if ui
                    .add_enabled(
                        checked || state.jobs.len() < MAX_FOCUS_JOBS,
                        egui::Checkbox::new(
                            &mut checked,
                            format!("{} · PID {}", row.name, row.pid),
                        ),
                    )
                    .on_hover_text(&row.executable)
                    .changed()
                {
                    if checked {
                        state.jobs.insert(key);
                    } else {
                        state.jobs.remove(&key);
                    }
                    state.reviewed = None;
                    state.message.clear();
                }
                if checked {
                    jobs.push(row);
                }
            }
            if jobs.is_empty() || jobs.len() != state.jobs.len() {
                ui.small(tr(
                    "Нужна задача 7-Zip, WinRAR, HandBrakeCLI или FFmpeg.",
                    "Select a 7-Zip, WinRAR, HandBrakeCLI or FFmpeg job.",
                ));
                return;
            }
        }

        if state.mode == Mode::Custom {
            ui.label(tr(
                "Ядра игры · все потоки выбранного ядра включаются вместе",
                "Game cores · includes all threads of each selected core",
            ));
            ui.horizontal_wrapped(|ui| {
                for core in &state.cores {
                    let prefix = match levels {
                        Some((_, high)) if high == core.class => "P",
                        Some(_) => "E",
                        None => "CPU",
                    };
                    let mut selected = state.chosen.contains(&core.key());
                    let label =
                        format!("{prefix} {}.{} ×{}", core.group, core.index, core.ids.len());
                    if ui
                        .add_enabled(!core.reserved, egui::Checkbox::new(&mut selected, label))
                        .changed()
                    {
                        if selected {
                            state.chosen.insert(core.key());
                        } else {
                            state.chosen.remove(&core.key());
                        }
                        state.reviewed = None;
                        state.message.clear();
                    }
                }
            });
        }
        let mode = match state.mode {
            Mode::Auto => return,
            Mode::Performance => "performance".to_owned(),
            Mode::Split => "split".to_owned(),
            Mode::Custom => format!(
                "custom={}",
                state
                    .chosen
                    .iter()
                    .map(u32::to_string)
                    .collect::<Vec<_>>()
                    .join(",")
            ),
        };
        let Ok((game_ids, job_ids)) = targets(&state.cores, &mode) else {
            ui.small(tr("Выберите доступные ядра.", "Select available cores."));
            return;
        };
        let count = game_ids.len();
        let mut args = vec![mode];
        for row in std::iter::once(game).chain(jobs) {
            args.extend([
                row.pid.to_string(),
                row.started.to_string(),
                row.name.clone(),
            ]);
        }
        ui.strong(format!(
            "{} · {count}",
            tr(
                "Логических процессоров для игры",
                "Logical processors for game"
            )
        ));
        if !job_ids.is_empty() {
            ui.small(format!(
                "{} · {}",
                tr(
                    "Логических процессоров для фоновых задач",
                    "Logical processors for background jobs"
                ),
                job_ids.len()
            ));
        }
        if !state.message.is_empty() {
            ui.label(&state.message);
        }
        let token = state
            .reviewed
            .as_ref()
            .filter(|(prior, _)| *prior == args)
            .map(|p| p.1.clone());
        if token.is_some() {
            ui.label(tr("Проверено. Наборы будут действовать только при активном окне игры. Не завершайте PowerShell принудительно.","Verified. Applies while the game has focus. Do not force-close PowerShell."));
        }
        let button = if token.is_some() {
            tr("Применить на время игры", "Apply while playing")
        } else {
            tr("Проверить без изменений", "Preview without changes")
        };
        if ui
            .add_enabled(game.started != 0, egui::Button::new(button))
            .clicked()
        {
            let apply = token.is_some();
            state.reviewed = None;
            state.message.clear();
            let result = runner().and_then(|mut cmd| {
                cmd.arg("--cpu-sets").args(&args);
                if let Some(token) = token {
                    cmd.arg("--approved").arg(token);
                }
                self.start(cmd)
            });
            match result {
                Ok(()) => self.sets.pending = Some((args, apply)),
                Err(e) => self.sets.message = e.to_string(),
            }
        }
    }
}
