use super::{Output, ProcessRow, Sweep, egui, runner};
use crate::{Diagnostics, Section, WinOptApp};
use serde_json::Value;
use winopt_optimizer::MAX_FOCUS_JOBS;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Selection {
    game: u32,
    game_start: u64,
    job: u32,
    job_start: u64,
    adaptive: bool,
    pressure: bool,
    eco: bool,
    extra: [(u32, u64); MAX_FOCUS_JOBS - 1],
    seconds: u32,
}
impl Selection {
    fn new(game: &ProcessRow, job: &ProcessRow, seconds: u32) -> Self {
        Self {
            game: game.pid,
            game_start: game.started,
            job: job.pid,
            job_start: job.started,
            adaptive: false,
            pressure: false,
            eco: false,
            extra: Default::default(),
            seconds,
        }
    }
    fn ids(self) -> impl Iterator<Item = u32> {
        std::iter::once(self.job).chain(
            self.extra
                .into_iter()
                .map(|(pid, _)| pid)
                .filter(|pid| *pid != 0),
        )
    }
    fn closed(self, end: &Value) -> bool {
        let (Some(restored), Some(exited)) = (end["restored"].as_array(), end["exited"].as_array())
        else {
            return false;
        };
        let ids = restored.iter().chain(exited);
        restored.len() + exited.len() == self.ids().count()
            && self.ids().all(|pid| ids.clone().any(|id| *id == pid))
            && end["event"]
                == if restored.is_empty() {
                    "job_exited"
                } else {
                    "restored_verified"
                }
    }
    fn matches_preview(self, r: &Value, approved: bool) -> bool {
        r["event"] == "preview"
            && r["game_pid"] == self.game
            && r["job_pid"] == self.job
            && (self.seconds != 0
                || r["job_pids"].as_array().is_some_and(|ids| {
                    ids.iter()
                        .map(|v| v.as_u64())
                        .eq(self.ids().map(|id| Some(u64::from(id))))
                }))
            && r["adaptive"].as_bool().unwrap_or(false) == self.adaptive
            && r["pressure"].as_bool().unwrap_or(false) == self.pressure
            && (if self.eco {
                r["eco_masks"]
                    .as_str()
                    .is_some_and(|m| winopt_diag::valid_eco_masks(m, self.ids().count()))
            } else {
                r["eco_masks"].is_null() || r["eco_masks"] == ""
            })
            && r["seconds"] == self.seconds
            && r["approved"] == approved
            && r["original"] == "Normal"
            && r["proposed"] == "BelowNormal"
    }
}

pub(super) enum JobView {
    Guided,
    Manual { capturing: bool },
}

pub(super) struct Picker {
    index: Option<usize>,
    checked: Vec<usize>,
    measured: bool,
    focused: bool,
    adaptive: bool,
    pressure: bool,
    eco: bool,
    recorder: String,
    expand: bool,
    seconds: u32,
    reviewed: Option<(Selection, String, Option<String>)>,
    pending: Option<(Selection, bool)>,
}
impl Default for Picker {
    fn default() -> Self {
        Self {
            index: None,
            checked: Vec::new(),
            measured: false,
            focused: false,
            adaptive: false,
            pressure: false,
            eco: false,
            recorder: String::new(),
            expand: false,
            seconds: 60,
            reviewed: None,
            pending: None,
        }
    }
}
fn comparison_text(r: &Value, selection: Selection, ru: bool) -> Option<String> {
    if r["event"] != "priority_comparison"
        || r["game_pid"] != selection.game
        || r["job_pid"] != selection.job
        || r["restore"]["event"] != "restored_verified"
        || r["restore"]["reason"] != "cancelled"
    {
        return None;
    }
    let label = if ru {
        "Приоритет восстановлен."
    } else {
        "Priority restored."
    };
    let mut result = format!("{label} {}", pair_text(r, ru)?);
    let load = &r["cpu_load"];
    if !load.is_null() {
        let a = &load["normal"];
        let b = &load["below_normal"];
        let before = a["job_threads"].as_f64()?;
        let after = b["job_threads"].as_f64()?;
        let first = a["concurrent_seconds"].as_f64()?;
        let second = b["concurrent_seconds"].as_f64()?;
        let hint = match (load["status"].as_str()?, ru) {
            ("observed", true) => "Это загрузка CPU, а не скорость выполнения задачи.",
            ("observed", false) => "CPU usage does not measure job throughput.",
            ("limited_overlap", true) => {
                "Мало совместной нагрузки. Повторите с активной фоновой задачей."
            }
            ("limited_overlap", false) => "Little overlap. Repeat with an active job.",
            ("power_changed", true) => "Источник питания менялся. Повторите замер.",
            ("power_changed", false) => "Power source changed. Repeat the test.",
            ("power_unknown", true) => "Не удалось подтвердить стабильность питания.",
            ("power_unknown", false) => "Power source stability unknown.",
            (_, true) => "Недостаточно данных CPU для сравнения.",
            (_, false) => "Incomplete CPU sampling.",
        };
        result.push_str(&if ru {
            format!("\nФоновая задача · потоков CPU в среднем {before:.2} → {after:.2} · совместная нагрузка {first:.1} → {second:.1} с. {hint}")
        }else{
            format!("\nBackground job · average CPU threads {before:.2} → {after:.2} · concurrent load {first:.1} → {second:.1} s. {hint}")
        });
    }
    Some(result)
}

pub(super) fn pair_text(r: &Value, ru: bool) -> Option<String> {
    let d = &r["delta_during_minus_before"];
    let fps = d["average_fps"].as_f64()?;
    let low = d["one_percent_low_fps"].as_f64()?;
    let p99 = d["p99_frametime_ms"].as_f64()?;
    let stalls = d["frames_at_least_50_ms"].as_i64()?;
    let mut message = if ru {
        format!(
            "Изменение за одну пару замеров · FPS {fps:+.1} · 1% Low {low:+.1} · P99 {p99:+.2} мс · кадров ≥50 мс {stalls:+}. Для времени кадра меньше значит лучше. Повторите в той же сцене."
        )
    } else {
        format!(
            "Change in one pair · FPS {fps:+.1} · 1% low {low:+.1} · P99 {p99:+.2} ms · frames ≥50 ms {stalls:+}. Lower frame time is better. Repeat in the same scene."
        )
    };
    let mut has_input = false;
    for field in ["display", "click_to_photon", "input_to_photon"] {
        let pair = &r["latency"][field];
        if pair["status"] != "measured" {
            continue;
        }
        let label = match (field, pair["source"].as_str()?) {
            ("display", "cpu_to_display") => {
                if ru {
                    "CPU → показ"
                } else {
                    "CPU to display"
                }
            }
            ("display", "present_to_display") => {
                if ru {
                    "Present → показ"
                } else {
                    "Present to display"
                }
            }
            ("click_to_photon", "click_to_photon") => {
                if ru {
                    "Оценка от клика до показа"
                } else {
                    "Estimated click to display"
                }
            }
            ("input_to_photon", "input_to_photon") => {
                if ru {
                    "Оценка от ввода до показа"
                } else {
                    "Estimated input to display"
                }
            }
            _ => continue,
        };
        let before = pair["before_p95_ms"].as_f64()?;
        let during = pair["during_p95_ms"].as_f64()?;
        let delta = pair["delta_p95_ms"].as_f64()?;
        let n = pair["before_count"].as_u64()?;
        let m = pair["during_count"].as_u64()?;
        let unit = if ru { "мс" } else { "ms" };
        message.push_str(&format!(
            "\n{label} P95 · {before:.2} → {during:.2} {unit} ({delta:+.2} {unit}, n = {n} → {m})"
        ));
        has_input |= field != "display";
    }
    if !has_input {
        message.push_str(if ru {
            "\nНедостаточно данных для сравнения задержки ввода."
        } else {
            "\nInsufficient data to compare input latency."
        });
    }
    Some(message)
}

impl Picker {
    pub(super) fn set_recorder(&mut self, path: &str) {
        if self.recorder != path {
            path.clone_into(&mut self.recorder);
            if self.measured {
                self.reviewed = None;
            }
        }
    }

    pub(super) fn running(&self) -> bool {
        self.pending.is_some()
    }
    pub(super) fn progress(&self, ru: bool, cancel: bool) -> String {
        let Some((selection, apply)) = self.pending else {
            return String::new();
        };
        if self.measured && apply && !cancel {
            return if ru {
                "Перейдите в игру за 15 с. Два замера по 30 с без переключения окон. Дождитесь проверки отката."
            } else {
                "Switch to the game within 15 s. Keep it active for two 30 s captures. Wait for restore verification."
            }
            .into();
        }
        match (ru, apply, cancel) {
            (true, false, _) => "Проверяем процессы без изменения приоритета…".into(),
            (false, false, _) => "Checking processes without changing priority…".into(),
            (true, true, true) => "Отмена. Дождитесь проверки восстановления.".into(),
            (false, true, true) => "Cancelling. Wait for restore verification.".into(),
            (true, true, false) if selection.seconds == 0 => format!(
                "Слежение за игрой · PID {}. Выбрано задач: {}. Приоритет снижается только при активном окне игры.",
                selection.game,
                selection.ids().count()
            ),
            (false, true, false) if selection.seconds == 0 => format!(
                "Watching game PID {}. Selected jobs: {}. Priority drops only while the game is in focus.",
                selection.game,
                selection.ids().count()
            ),
            (true, true, false) => format!(
                "Проба приоритета · PID {} · до {} с",
                selection.job, selection.seconds
            ),
            (false, true, false) => format!(
                "Priority trial · PID {} · up to {} s",
                selection.job, selection.seconds
            ),
        }
    }

    pub(super) fn finish(&mut self, out: Option<Output>, cancelled: bool, ru: bool) -> String {
        let Some((selected, apply)) = self.pending.take() else {
            return String::new();
        };
        self.reviewed = None;
        let failure = match (ru, apply) {
            (true, true) if selected.eco => {
                "Возврат настроек не подтверждён. Проверьте приоритет и EcoQoS. Если нужно, перезапустите выбранные фоновые программы."
            }
            (false, true) if selected.eco => {
                "Restore unverified. Check priority and EcoQoS. Restart the selected background apps if necessary."
            }
            (true, false) if selected.eco => {
                "Проверка EcoQoS не пройдена. Обновите список или отключите EcoQoS."
            }
            (false, false) if selected.eco => {
                "EcoQoS check failed. Refresh the list or disable EcoQoS."
            }
            (true, true) => {
                "Результат не подтверждён. Проверьте приоритет задачи в диспетчере задач."
            }
            (false, true) => "Unverified result. Check job priority in Task Manager.",
            (true, false) => "Проверка не пройдена. Обновите список процессов и проверьте права.",
            (false, false) => "Preview failed. Refresh the process list and check permissions.",
        };
        let Some(output) = out else {
            return failure.into();
        };
        if !output.status.success() {
            return format!(
                "{failure} {}",
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
        let Ok(events) = serde_json::Deserializer::from_slice(&output.stdout)
            .into_iter::<Value>()
            .collect::<Result<Vec<_>, _>>()
        else {
            return failure.into();
        };
        if self.measured && apply {
            if let [report] = events.as_slice()
                && let Some(message) = comparison_text(report, selected, ru)
            {
                return message;
            }
            return failure.into();
        }
        match events.as_slice() {
            [preview] if !apply && !cancelled && selected.matches_preview(preview, false) => {
                let Some(created) = preview["created"].as_str() else { return failure.into(); };
                if created.split(',').count()!=1+selected.ids().count() || !created.split(',').all(|v| v.parse::<u64>().is_ok_and(|n| n>0)) {
                    return failure.into();
                }
                self.reviewed = Some((selected,created.to_owned(),preview["eco_masks"].as_str().filter(|s|!s.is_empty()).map(str::to_owned)));
                if ru {
                    "Проверка пройдена. Приоритет пока не изменён."
                } else {
                    "Preview verified. Priority unchanged."
                }
            }
            [preview, started, end]
                if apply
                    && selected.matches_preview(preview, true)
                    && started["event"] == "trial_started" =>
            {
                if selected.seconds == 0 {
                    if !selected.closed(end) { return failure.into(); }
                    let Some(count) = end["activations"].as_u64() else { return failure.into() };
                    let exited = end["exited"].as_array().map_or(0,Vec::len);
                    let verified = selected.ids().count() - exited;
                    if selected.eco {
                        let Some(eco)=end["eco_activations"].as_u64() else {return failure.into()};
                        return if ru {format!("Сеанс завершён. Приоритет и EcoQoS проверены у {verified} задач. Завершились: {exited}. Снижений приоритета: {count}. Включений EcoQoS: {eco}.")} else {format!("Session ended. Priority and EcoQoS verified for {verified} jobs. Exited: {exited}. Priority reductions: {count}. EcoQoS activations: {eco}.")};
                    }
                    return if ru { format!("Сеанс завершён. Обычный приоритет проверен у {verified} задач. Завершились: {exited}. Снижений приоритета: {count}.") }
                        else {format!("Session ended. Normal priority verified for {verified} jobs. Exited: {exited}. Priority reductions: {count}.")};
                }
                match (ru, end["event"].as_str()) {
                    (true, Some("restored_verified")) => "Приоритет восстановлен и проверен.",
                    (false, Some("restored_verified")) => "Priority restored and verified.",
                    (true, Some("job_exited")) => {
                        "Фоновая задача завершилась. Временный приоритет больше не действует."
                    }
                    (false, Some("job_exited")) => {
                        "The job exited. Its temporary priority no longer applies."
                    }
                    _ => failure,
                }
            }
            [_] if !apply && cancelled => {
                if ru {
                    "Проверка отменена."
                } else {
                    "Preview cancelled."
                }
            }
            _ => failure,
        }
        .into()
    }
}
fn same_instance(row: &ProcessRow, pid: u32, start: u64, name: &str) -> bool {
    start != 0 && row.pid == pid && row.started == start && row.name.eq_ignore_ascii_case(name)
}

impl Diagnostics {
    fn job_label(&self, row: &ProcessRow, ru: bool) -> String {
        let mut label = format!("{} · PID {}", row.name, row.pid);
        if let Some(load) = self.activity.as_ref().and_then(|a| {
            a.processes
                .iter()
                .find(|p| same_instance(row, p.pid, p.started_unix_s, &p.name))
        }) {
            let title = if ru {
                "CPU за замер"
            } else {
                "Measured CPU"
            };
            label.push_str(&format!(" · {title} {:.1}%", load.window_cpu_percent));
            if let Some(delta) = self.comparison.as_ref().and_then(|c| {
                c.matched
                    .iter()
                    .find(|p| same_instance(row, p.pid, p.started_unix_s, &p.name))
            }) {
                let unit = if ru { "п.п." } else { "pp" };
                label.push_str(&format!(" · Δ {:+.1} {unit}", delta.cpu_delta_pp));
            }
        }
        label
    }
}

impl WinOptApp {
    pub(crate) fn measured_background_jobs(&mut self, ui: &mut egui::Ui, ru: bool) {
        let Some(activity) = self.diagnostics.activity.as_ref() else {
            return;
        };
        let game = self
            .benchmark_selected_process
            .and_then(|i| self.benchmark_processes.get(i));
        let mut jobs: Vec<_> = activity
            .processes
            .iter()
            .filter(|p| {
                p.started_unix_s > 0
                    && p.window_cpu_percent >= 0.05
                    && game.is_none_or(|g| g.pid != p.pid)
                    && winopt_optimizer::supports_background_trial(&p.name)
            })
            .collect();
        if jobs.is_empty() {
            return;
        }
        jobs.sort_by(|a, b| b.window_cpu_percent.total_cmp(&a.window_cpu_percent));
        ui.strong(if ru {
            "Фоновые задачи из последнего замера"
        } else {
            "Background jobs in the last measurement"
        });
        ui.small(if ru {
            "Изменение CPU указано относительно исходного замера. Просмотр не меняет приоритет."
        } else {
            "CPU changes are relative to the baseline. Reviewing a job does not change priority."
        });
        let mut needs_refresh = game.is_none_or(|g| g.started == 0);
        let can_review = !self.capture_running && !self.busy() && !self.automatic_active();
        for job in jobs {
            let Some((index, row)) = self
                .benchmark_processes
                .iter()
                .enumerate()
                .find(|(_, row)| same_instance(row, job.pid, job.started_unix_s, &job.name))
            else {
                needs_refresh = true;
                ui.label(format!(
                    "{} · PID {} · CPU {:.1}%",
                    job.name, job.pid, job.window_cpu_percent
                ));
                continue;
            };
            ui.horizontal_wrapped(|ui| {
                ui.label(self.diagnostics.job_label(row, ru));
                if ui
                    .add_enabled(
                        game.is_some_and(|g| g.started > 0) && can_review,
                        egui::Button::new(if ru {
                            "К проверке"
                        } else {
                            "Review job"
                        }),
                    )
                    .clicked()
                {
                    self.manual = true;
                    self.sweep.choose_measured_job(index);
                    self.selected_section = Section::Optimizer;
                }
            });
        }
        if needs_refresh
            && ui
                .button(if ru {
                    "Обновить список и выбрать игру"
                } else {
                    "Refresh processes and select game"
                })
                .clicked()
        {
            self.refresh_benchmark_processes();
            self.selected_section = Section::Benchmark;
        }
        ui.separator();
    }
}

// A process may appear in multiple overlapping windows around the same stall.
// Keep its peak once. I/O alone is not evidence for a CPU scheduling trial.
fn quick_jobs(report: &Value, game: &ProcessRow, rows: &[ProcessRow]) -> Vec<(usize, f64)> {
    if report["supply"]["state"] == "changed"
        || report["pid"] != game.pid
        || game.started == 0
        || report["game_started_unix_s"] != game.started
        || !report["game_name"]
            .as_str()
            .is_some_and(|s| s.eq_ignore_ascii_case(&game.name))
    {
        return Vec::new();
    }
    if report["status"] == "game_load" {
        return report["top_other_cpu"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|job| {
                let name = job["name"].as_str()?;
                let pid = u32::try_from(job["pid"].as_u64()?).ok()?;
                let start = job["started_unix_s"].as_u64()?;
                let cpu = job["window_cpu_percent"].as_f64()?;
                if pid <= 4
                    || pid == game.pid
                    || !(0.05..=100.).contains(&cpu)
                    || !winopt_optimizer::supports_background_trial(name)
                {
                    return None;
                }
                rows.iter()
                    .position(|row| same_instance(row, pid, start, name))
                    .map(|index| (index, cpu))
            })
            .collect();
    }
    if report["foreground"]["consistent"] != true
        || !report["alignment_slack_s"]
            .as_f64()
            .is_some_and(|s| (0.0..=1.0).contains(&s))
        || report["coverage"]["duration_ok"] != true
        || report["coverage"]["consistent"] != true
    {
        return Vec::new();
    }
    let mut peaks = std::collections::BTreeMap::<usize, f64>::new();
    for spike in report["spikes"].as_array().into_iter().flatten() {
        for window in spike["windows"].as_array().into_iter().flatten() {
            let job = &window["top_other_cpu"];
            let (Some(name), Some(pid), Some(start), Some(cpu)) = (
                job["name"].as_str(),
                job["pid"].as_u64().and_then(|id| u32::try_from(id).ok()),
                job["started_unix_s"].as_u64(),
                job["cpu_percent"].as_f64(),
            ) else {
                continue;
            };
            if pid <= 4
                || pid == game.pid
                || !(0.05..=100.).contains(&cpu)
                || !winopt_optimizer::supports_background_trial(name)
            {
                continue;
            }
            if let Some(index) = rows
                .iter()
                .position(|row| same_instance(row, pid, start, name))
            {
                let peak = peaks.entry(index).or_default();
                *peak = peak.max(cpu);
            }
        }
    }
    let mut jobs: Vec<_> = peaks.into_iter().collect();
    jobs.sort_by(|a, b| b.1.total_cmp(&a.1));
    jobs
}

impl Sweep {
    pub(super) fn quick_job_links(
        &mut self,
        ui: &mut egui::Ui,
        ru: bool,
        game: &ProcessRow,
        rows: &[ProcessRow],
        capturing: bool,
    ) {
        let Some(report) = self.report.as_ref() else {
            return;
        };
        let jobs = quick_jobs(report, game, rows);
        if jobs.is_empty() {
            return;
        }
        ui.small(if report["status"] == "game_load" {
            if ru {"Средняя загрузка CPU за весь замер. Выбор только откроет проверку."} else {"Average CPU over the full observation. Selection only opens review."}
        } else if ru {
            "Пик CPU рядом с длинными кадрами. Совпадение не доказывает причину фриза. Выбор только откроет проверку."
        } else {
            "Peak CPU near long frames. Overlap does not prove a cause. Selecting a job only opens review."
        });
        for (index, peak) in jobs {
            let job = &rows[index];
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("{} · PID {} · CPU {peak:.1}%", job.name, job.pid));
                if ui
                    .add_enabled(
                        !capturing,
                        egui::Button::new(if ru {
                            "К проверке"
                        } else {
                            "Review job"
                        }),
                    )
                    .clicked()
                {
                    self.choose_measured_job(index);
                }
            });
        }
    }

    fn choose_measured_job(&mut self, index: usize) {
        self.reset_background();
        self.background.index = Some(index);
        self.background.expand = true;
        self.approved = false;
        self.status.clear();
    }
    pub(crate) fn reset_background(&mut self) {
        self.sets.clear_selection();
        if !self.background.running() {
            self.background = Picker {
                adaptive: self.background.adaptive,
                pressure: self.background.pressure,
                eco: self.background.eco,
                ..Picker::default()
            };
        }
    }
    pub(in crate::sweep) fn open_background_session(&mut self) {
        self.reset_background();
        self.background.focused = true;
        self.background.expand = true;
        self.status.clear();
    }
    pub(super) fn cpu_policy(&mut self, ui: &mut egui::Ui, ru: bool) {
        let tr = |r, e| if ru { r } else { e };
        let picker = &mut self.background;
        let old = (picker.adaptive, picker.pressure, picker.eco);
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut picker.adaptive,tr("Учитывать нагрузку игры и задач", "Check game and job CPU usage"));
            ui.label("?").on_hover_text(tr("Два замера подряд игра и задача должны использовать хотя бы половину потока каждая. Четыре замера ниже 20% у любой из них возвращают обычный приоритет. Интервал около 0,5 с.","Game and job must each use at least half a thread for two samples. Four samples below 20% for either restore normal priority. Samples are about 0.5 s apart."));
        });
        if !picker.adaptive {
            picker.eco = false;
        }
        if picker.adaptive {
            ui.horizontal_wrapped(|ui|{
                ui.checkbox(&mut picker.eco,tr("Экономить энергию фоновых задач · EcoQoS","Save background task energy · EcoQoS"));
                ui.label("?").on_hover_text(tr("Windows 11 может выбрать более экономичные ядра и частоты. Архивация или кодирование могут замедлиться. При снижении нагрузки или переключении окна вернётся прежний режим.","Windows 11 can favor efficient cores and frequencies. Archiving or encoding may slow down. Lower load or switching windows restores the previous policy."));
            });
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut picker.pressure,tr("Только при общей загрузке CPU от 75%","Only at 75% total CPU usage or higher"));
                ui.label("?").on_hover_text(tr("Загрузка должна держаться от 75% два замера. После четырёх замеров ниже 55% вернётся обычный приоритет. Нужна одна группа процессоров Windows.","Requires two samples at 75% or higher. Four samples below 55% restore normal priority. Requires one Windows processor group."));
            });
            ui.small(tr("Экспериментальный режим. При ограничении одним ядром общая загрузка может оставаться низкой.","Experimental. Total usage may stay low when one core limits performance."));
        }
        if old != (picker.adaptive, picker.pressure, picker.eco) {
            picker.reviewed = None;
            self.status.clear();
        }
    }

    pub(super) fn background_controls(
        &mut self,
        ui: &mut egui::Ui,
        ru: bool,
        game: &ProcessRow,
        processes: &[ProcessRow],
        diagnostics: &Diagnostics,
        capturing: bool,
    ) {
        let expand = std::mem::take(&mut self.background.expand);
        let header = egui::CollapsingHeader::new(if ru {
            "Приоритет фоновой задачи"
        } else {
            "Background job priority"
        })
        .id_salt("background-priority")
        .open(expand.then_some(true));
        header.show(ui, |ui| {
            self.background_job_picker(
                ui,
                ru,
                game,
                processes,
                diagnostics,
                JobView::Manual { capturing },
            );
        });
    }
    pub(super) fn background_job_picker(
        &mut self,
        ui: &mut egui::Ui,
        ru: bool,
        game: &ProcessRow,
        processes: &[ProcessRow],
        diagnostics: &Diagnostics,
        view: JobView,
    ) {
        let guided = matches!(view, JobView::Guided);
        let capturing = matches!(view, JobView::Manual { capturing: true });
        if guided {
            self.background.focused = true;
            self.background.measured = false;
        }
        ui.label(if ru{"Только для архиватора или кодировщика, который может работать медленнее. Не выбирайте запись игры или трансляцию. Приоритет игры не изменится."}else{"Only for archiving or encoding jobs that can run slower. Avoid game recording and streaming. Game priority stays unchanged."});
        let mut found = false;
        for (index, row) in processes.iter().enumerate() {
            if row.pid == game.pid || !winopt_optimizer::supports_background_trial(&row.name) {
                continue;
            }
            found = true;
            let label = diagnostics.job_label(row, ru);
            let changed = if guided {
                let mut selected = self.background.checked.contains(&index);
                let enabled = row.started != 0
                    && (selected || self.background.checked.len() < MAX_FOCUS_JOBS);
                let changed = ui
                    .add_enabled(enabled, egui::Checkbox::new(&mut selected, label))
                    .on_hover_text(&row.executable)
                    .changed();
                if changed {
                    if selected {
                        self.background.checked.push(index);
                    } else {
                        self.background.checked.retain(|i| *i != index);
                    }
                }
                changed
            } else if ui
                .selectable_label(self.background.index == Some(index), label)
                .on_hover_text(&row.executable)
                .clicked()
            {
                self.background.index = Some(index);
                true
            } else {
                false
            };
            if changed {
                self.background.reviewed = None;
                self.status.clear();
            }
        }
        if !found {
            ui.label(if ru{"Нет задач 7-Zip, WinRAR, HandBrakeCLI или FFmpeg. Обновите список и снова выберите игру."}else{"No 7-Zip, WinRAR, HandBrakeCLI or FFmpeg jobs. Refresh the process list and reselect the game."});
            return;
        }
        let indices = if guided {
            let count = self.background.checked.len();
            ui.small(if ru {
                format!("Выбрано задач: {count} из {MAX_FOCUS_JOBS}")
            } else {
                format!("Selected jobs: {count} of {MAX_FOCUS_JOBS}")
            });
            self.background.checked.as_slice()
        } else {
            self.background.index.as_slice()
        };
        let Some(jobs) = indices
            .iter()
            .map(|&i| processes.get(i))
            .collect::<Option<Vec<_>>>()
        else {
            return;
        };
        let Some(&job) = jobs.first() else { return };
        if jobs.len() > MAX_FOCUS_JOBS
            || jobs.iter().any(|row| {
                row.pid == game.pid
                    || row.started == 0
                    || !winopt_optimizer::supports_background_trial(&row.name)
            })
        {
            return;
        }
        if !guided
            && ui
                .checkbox(
                    &mut self.background.focused,
                    if ru {
                        "Пока игра в фокусе"
                    } else {
                        "While the game is focused"
                    },
                )
                .changed()
        {
            self.background.measured = false;
            self.background.reviewed = None;
            self.status.clear();
        }
        if self.background.focused {
            if !guided {
                self.cpu_policy(ui, ru);
            }
            ui.small(if ru {"Без таймера. При переключении окна вернётся обычный приоритет. Выход из игры завершит сеанс."} else {"No timer. Switching away restores normal priority. Closing the game ends the session."});
        } else {
            if ui
                .add(
                    egui::Slider::new(&mut self.background.seconds, 10..=600).text(if ru {
                        "Секунды"
                    } else {
                        "Seconds"
                    }),
                )
                .changed()
            {
                self.background.reviewed = None;
                self.status.clear();
            }
            if ui
                .checkbox(
                    &mut self.background.measured,
                    if ru {
                        "Сравнить кадры до и во время пробы"
                    } else {
                        "Compare frames before and during trial"
                    },
                )
                .changed()
            {
                self.background.reviewed = None;
                self.status.clear();
            }
        }
        if self.background.measured {
            ui.label(if ru {"Два замера по 30 с в одной сцене. CSV сохранятся в winopt-captures. Откат сразу после второго замера."} else {"Two 30 s captures in the same scene. CSV files stay in winopt-captures. Restores after the second capture."});
            if self.background.seconds < 50
                || !crate::recorder::available(&self.background.recorder)
            {
                ui.label(if ru {
                    "Укажите PresentMon и установите таймер от 50 с."
                } else {
                    "Select PresentMon and set the timeout to at least 50 s."
                });
                return;
            }
        }
        let mut selection = Selection::new(
            game,
            job,
            if self.background.focused {
                0
            } else {
                self.background.seconds
            },
        );
        selection.adaptive = self.background.focused && self.background.adaptive;
        selection.pressure = selection.adaptive && self.background.pressure;
        selection.eco = selection.adaptive && self.background.eco;
        for (slot, row) in selection.extra.iter_mut().zip(&jobs[1..]) {
            *slot = (row.pid, row.started);
        }
        let apply = self
            .background
            .reviewed
            .as_ref()
            .is_some_and(|(reviewed, _, _)| *reviewed == selection);
        let button = match (ru, apply) {
            (true, false) => "Проверить без изменений",
            (false, false) => "Preview without changes",
            (true, true) if selection.eco => "Разрешить снижение приоритета и EcoQoS",
            (false, true) if selection.eco => "Allow lower priority and EcoQoS",
            (true, true) if self.background.focused => "Снижать приоритет во время игры",
            (false, true) if self.background.focused => "Lower priority while playing",
            (true, true) if self.background.measured => "Измерить с временным снижением приоритета",
            (false, true) if self.background.measured => "Measure with temporary priority change",
            (true, true) => "Временно снизить приоритет",
            (false, true) => "Temporarily lower priority",
        };
        if apply && self.background.focused {
            if selection.eco {
                ui.label(if ru {"При конкуренции за процессор WinOpt также запросит EcoQoS для выбранных задач. Задачи могут выполняться дольше."} else {"When tasks compete for CPU, WinOpt also requests EcoQoS for the selected jobs. They may take longer."});
            }
            for row in &jobs {
                ui.strong(format!(
                    "{} · PID {} · Normal → BelowNormal",
                    row.name, row.pid
                ));
            }
            ui.label(if ru {"После остановки проверьте сообщение о восстановлении. Не завершайте PowerShell принудительно."} else {"Check the restore message after stopping. Do not force-close PowerShell."});
        } else if apply {
            ui.strong(format!(
                "{} · PID {} · Normal → BelowNormal · {} {}",
                job.name,
                job.pid,
                selection.seconds,
                if ru { "с" } else { "s" }
            ));
            ui.label(if ru{"Автооткат при выходе из игры, отмене или по таймеру. Не завершайте вспомогательный PowerShell принудительно."}else{"Restores on game exit, cancellation or timeout. Do not force-close the PowerShell helper."});
        }
        if ui
            .add_enabled(
                !capturing && game.started != 0 && job.started != 0,
                egui::Button::new(button),
            )
            .clicked()
        {
            let review = self.background.reviewed.take();
            let launch = (|| -> std::io::Result<()> {
                let mut cmd = runner()?;
                cmd.arg("--background-trial")
                    .arg(selection.game.to_string())
                    .arg(selection.job.to_string())
                    .arg(&job.name)
                    .arg("--expect-starts")
                    .arg(selection.game_start.to_string())
                    .arg(selection.job_start.to_string());
                if self.background.focused {
                    cmd.arg("--while-focused");
                    if selection.adaptive {
                        cmd.arg("--adaptive-cpu");
                        if selection.eco {
                            cmd.arg("--eco-qos");
                        }
                        if selection.pressure {
                            cmd.arg("--cpu-pressure");
                        }
                    }
                    for row in &jobs[1..] {
                        cmd.arg("--also-job")
                            .arg(row.pid.to_string())
                            .arg(row.started.to_string())
                            .arg(&row.name);
                    }
                } else {
                    cmd.arg("--seconds").arg(selection.seconds.to_string());
                }
                if self.background.measured {
                    cmd.arg("--measure-presentmon")
                        .arg(&self.background.recorder);
                }
                if let Some((reviewed, created, masks)) = review
                    && reviewed == selection
                {
                    cmd.arg("--expect-created").arg(created).arg("--approved");
                    if let Some(value) = masks {
                        cmd.arg("--expect-eco").arg(value);
                    }
                }
                self.start(cmd)
            })();
            match launch {
                Ok(()) => {
                    self.background.pending = Some((selection, apply));
                    self.approved = false;
                }
                Err(error) => self.status = error.to_string(),
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quick_jobs_require_aligned_cpu_observations_and_match_both_processes() {
        let row = |pid, started, name: &str| ProcessRow {
            pid,
            started,
            name: name.into(),
            executable: String::new(),
        };
        let game = row(10, 55, "game.exe");
        let jobs = [row(20, 66, "7z.exe"), row(21, 77, "ffmpeg.exe")];
        let window = |pid, started, name: &str, cpu| {
            serde_json::json!({"top_other_cpu":{
            "pid":pid,"started_unix_s":started,"name":name,"cpu_percent":cpu}})
        };
        let mut report = serde_json::json!({
            "pid":10,"game_started_unix_s":55,"game_name":"GAME.EXE","alignment_slack_s":0.1,
            "coverage":{"consistent":true,"duration_ok":true},"foreground":{"consistent":true},
            "spikes":[{"windows":[window(20,66,"7z.exe",3.),window(20,66,"7z.exe",9.),
                window(21,78,"ffmpeg.exe",17.),window(21,77,"7z.exe",15.),
                {"top_other_io":{"pid":21,"name":"ffmpeg.exe","started_unix_s":77}}]}]
        });
        assert_eq!(quick_jobs(&report, &game, &jobs), vec![(0, 9.)]);
        assert!(quick_jobs(&report, &row(10, 56, "game.exe"), &jobs).is_empty());
        report["supply"] = serde_json::json!({"state":"changed"});
        assert!(quick_jobs(&report, &game, &jobs).is_empty());
        report["supply"] = serde_json::json!({"state":"adequate"});
        report["foreground"]["consistent"] = serde_json::json!(false);
        assert!(quick_jobs(&report, &game, &jobs).is_empty());
        report["foreground"]["consistent"] = serde_json::json!(true);
        let load = serde_json::json!({"status":"game_load","pid":10,"game_started_unix_s":55,"game_name":"game.exe",
            "top_other_cpu":[{"pid":20,"started_unix_s":66,"name":"7z.exe","window_cpu_percent":3.},
                {"pid":21,"started_unix_s":78,"name":"ffmpeg.exe","window_cpu_percent":8.}]});
        assert_eq!(quick_jobs(&load, &game, &jobs), vec![(0, 3.)]);
        report["alignment_slack_s"] = Value::Null;
        assert!(quick_jobs(&report, &game, &jobs).is_empty());
    }
    #[test]
    fn measured_results_require_a_matching_verified_restore() {
        let selection = Selection {
            game: 10,
            job: 11,
            game_start: 5,
            job_start: 6,
            extra: Default::default(),
            seconds: 60,
            adaptive: false,
            pressure: false,
            eco: false,
        };
        let mut picker = Picker {
            measured: true,
            reviewed: Some((selection, "1,2".into(), None)),
            ..Default::default()
        };
        picker.set_recorder("changed.exe");
        assert!(picker.reviewed.is_none());
        let mut r = serde_json::json!({"event":"priority_comparison","game_pid":10,"job_pid":11,
            "restore":{"event":"restored_verified","reason":"cancelled"},
            "delta_during_minus_before":{"average_fps":1.0,"one_percent_low_fps":2.0,"p99_frametime_ms":-3.0,"frames_at_least_50_ms":-1}});
        assert!(
            comparison_text(&r, selection, true)
                .unwrap()
                .contains("-3.00")
        );
        assert!(
            comparison_text(&r, selection, false)
                .unwrap()
                .contains("Insufficient data")
        );
        r["cpu_load"] = serde_json::json!({"normal":{"job_threads":2.0,"concurrent_seconds":29.0},"below_normal":{"job_threads":0.5,"concurrent_seconds":10.0},"status":"limited_overlap"});
        let text = comparison_text(&r, selection, true).unwrap();
        assert!(text.contains("2.00 → 0.50") && text.contains("Мало совместной нагрузки"));
        r["cpu_load"]["status"] = "power_changed".into();
        assert!(
            comparison_text(&r, selection, false)
                .unwrap()
                .contains("Power source changed")
        );
        r["latency"] = serde_json::json!({"input_to_photon":{
            "source":"input_to_photon","status":"measured","before_p95_ms":10.0,
            "during_p95_ms":8.0,"delta_p95_ms":-2.0,"before_count":60,"during_count":53}});
        let text = comparison_text(&r, selection, true).unwrap();
        assert!(text.contains("-2.00 мс") && text.contains("60 → 53"));
        r["restore"]["event"] = "job_exited".into();
        assert!(comparison_text(&r, selection, false).is_none());
    }
    #[test]
    fn approval_is_scoped_to_the_reviewed_processes_and_duration() {
        let s = Selection {
            game: 100,
            job: 101,
            game_start: 1,
            job_start: 2,
            extra: Default::default(),
            seconds: 60,
            adaptive: false,
            pressure: false,
            eco: false,
        };
        let event = serde_json::json!({"event":"preview","game_pid":100,"job_pid":101,"seconds":60,"approved":false,"original":"Normal","proposed":"BelowNormal"});
        assert!(s.matches_preview(&event, false));
        assert!(!s.matches_preview(&event, true));
        assert!(!Selection { seconds: 120, ..s }.matches_preview(&event, false));
        assert_ne!(s, Selection { job_start: 3, ..s });
        let focused = Selection { seconds: 0, ..s };
        assert!(!focused.matches_preview(&event, false));
        let mut focus_event = event;
        focus_event["seconds"] = 0.into();
        focus_event["job_pids"] = serde_json::json!([101]);
        assert!(focused.matches_preview(&focus_event, false));
        let adaptive = Selection {
            adaptive: true,
            ..focused
        };
        assert!(!adaptive.matches_preview(&focus_event, false));
        focus_event["adaptive"] = true.into();
        assert!(adaptive.matches_preview(&focus_event, false));
        let eco = Selection {
            eco: true,
            ..adaptive
        };
        assert!(!eco.matches_preview(&focus_event, false));
        focus_event["eco_masks"] = "0:0".into();
        assert!(eco.matches_preview(&focus_event, false));
        assert!(!adaptive.matches_preview(&focus_event, false));
        focus_event["eco_masks"] = Value::Null;
        let pressure = Selection {
            pressure: true,
            ..adaptive
        };
        assert!(!pressure.matches_preview(&focus_event, false));
        focus_event["pressure"] = true.into();
        assert!(pressure.matches_preview(&focus_event, false));
        assert!(!adaptive.matches_preview(&focus_event, false));
        focus_event["pressure"] = false.into();
        assert!(!focused.matches_preview(&focus_event, false));
        focus_event["adaptive"] = false.into();
        assert!(!s.matches_preview(&focus_event, false));
        let mut batch = focused;
        batch.extra[0] = (105, 6);
        assert!(!batch.matches_preview(&focus_event, false));
        focus_event["job_pids"] = serde_json::json!([101, 105]);
        assert!(batch.matches_preview(&focus_event, false));
        assert!(!focused.matches_preview(&focus_event, false));
        let mut end =
            serde_json::json!({"event":"restored_verified","restored":[105],"exited":[101]});
        assert!(batch.closed(&end));
        for invalid in [
            serde_json::json!([]),
            serde_json::json!([101]),
            serde_json::json!([105, 105]),
        ] {
            end["restored"] = invalid;
            assert!(!batch.closed(&end));
        }
    }
    #[test]
    #[cfg(windows)]
    fn preview_requires_complete_output_and_cancel_clears_approval() {
        use std::os::windows::process::ExitStatusExt;
        let s = Selection {
            game: 100,
            job: 101,
            game_start: 1,
            job_start: 2,
            extra: Default::default(),
            seconds: 60,
            adaptive: false,
            pressure: false,
            eco: false,
        };
        let preview = serde_json::json!({"event":"preview","game_pid":100,"job_pid":101,"seconds":60,"approved":false,"original":"Normal","proposed":"BelowNormal","created":"123,456"});
        let output = |v: String| {
            Some(Output {
                status: std::process::ExitStatus::from_raw(0),
                stdout: v.into_bytes(),
                stderr: Vec::new(),
            })
        };
        let mut picker = Picker {
            pending: Some((s, false)),
            ..Default::default()
        };
        picker.finish(output(preview.to_string()), false, true);
        assert_eq!(picker.reviewed, Some((s, "123,456".into(), None)));
        for invalid in ["123", "123,0", "123,456,789", "abc,def"] {
            picker.pending = Some((s, false));
            let mut bad = preview.clone();
            bad["created"] = invalid.into();
            picker.finish(output(bad.to_string()), false, true);
            assert!(picker.reviewed.is_none());
        }
        picker.pending = Some((s, false));
        picker.finish(output(preview.to_string()), true, true);
        assert_eq!(picker.reviewed, None);
        let mut applied = preview;
        applied["approved"] = true.into();
        let partial = format!(
            "{applied}\r\n{}",
            serde_json::json!({"event":"trial_started"})
        );
        picker.pending = Some((s, true));
        assert!(
            picker
                .finish(output(partial.clone()), false, false)
                .contains("Unverified")
        );
        picker.pending = Some((s, true));
        let full = format!(
            "{partial}\r\n{}",
            serde_json::json!({"event":"restored_verified"})
        );
        assert!(
            picker
                .finish(output(full), true, false)
                .contains("restored and verified")
        );
    }
    #[test]
    fn measured_job_never_authorizes_a_trial_or_matches_reused_pid() {
        let row = ProcessRow {
            pid: 91,
            started: 55,
            name: "7z.exe".into(),
            executable: String::new(),
        };
        assert!(same_instance(&row, 91, 55, "7Z.EXE"));
        assert!(!same_instance(&row, 91, 56, "7z.exe"));
        assert!(!same_instance(&row, 91, 55, "ffmpeg.exe"));
        let mut sweep = Sweep {
            approved: true,
            ..Sweep::default()
        };
        sweep.background.reviewed = Some((Selection::new(&row, &row, 60), "1,2".into(), None));
        sweep.choose_measured_job(3);
        assert_eq!(sweep.background.index, Some(3));
        assert!(
            sweep.background.reviewed.is_none() && !sweep.approved && !sweep.background.running()
        );
    }
}
