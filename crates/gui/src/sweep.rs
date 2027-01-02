use super::*;
mod background;
mod contrast;
pub(super) mod epp;
mod sets;
use std::process::{ChildStdin, Command, Output, Stdio};

#[derive(Clone, PartialEq, Eq)]
enum Run {
    Load,
    Quick,
    Compare,
    Plan(String),
}

pub(super) struct Sweep {
    worker: Option<JoinHandle<std::io::Result<Output>>>,
    pipe: Option<ChildStdin>,
    approved: bool,
    mode: Run,
    gpu_limits: bool,
    background: background::Picker,
    sets: sets::Sets,
    epp: epp::Panel,
    guided: epp::Guided,
    report: Option<serde_json::Value>,
    budget: u8,
    candidates: u8,
    status: String,
}
impl Default for Sweep {
    fn default() -> Self {
        Self {
            worker: None,
            pipe: None,
            approved: false,
            mode: Run::Compare,
            gpu_limits: false,
            background: Default::default(),
            sets: Default::default(),
            epp: Default::default(),
            guided: Default::default(),
            report: None,
            budget: 1,
            candidates: 1,
            status: String::new(),
        }
    }
}
impl WinOptApp {
    pub(super) fn busy(&self) -> bool {
        self.sweep.worker.is_some() || self.profile_editor.running()
    }
    pub(super) fn poll_sweep(&mut self) {
        if !self
            .sweep
            .worker
            .as_ref()
            .is_some_and(|job| job.is_finished())
        {
            return;
        }
        let cancelled = self.sweep.pipe.take().is_none();
        let Some(worker) = self.sweep.worker.take() else {
            return;
        };
        let ru = self.localizer.language() == Language::Russian;
        let result = worker.join();
        if self.sweep.sets.running() {
            self.sweep
                .sets
                .finish(result.ok().and_then(Result::ok), cancelled, ru);
            return;
        }
        if self.sweep.guided.running() {
            self.sweep
                .guided
                .finish(result.ok().and_then(Result::ok), cancelled, ru);
            return;
        }
        if self.sweep.epp.running() {
            self.sweep.status =
                self.sweep
                    .epp
                    .finish(result.ok().and_then(Result::ok), cancelled, ru);
            return;
        }
        if self.sweep.background.running() {
            self.sweep.status =
                self.sweep
                    .background
                    .finish(result.ok().and_then(Result::ok), cancelled, ru);
            return;
        }
        if cancelled && matches!(self.sweep.mode, Run::Quick | Run::Load) {
            self.sweep.status = self
                .tr(
                    "Замер отменён. Настройки не изменены.",
                    "Measurement cancelled. No settings changed.",
                )
                .into();
            return;
        }
        self.sweep.status = match result {
            Ok(Ok(out)) if out.status.success() => {
                match serde_json::from_slice::<serde_json::Value>(&out.stdout) {
                    Ok(r) if r["status"] == "game_load" => {
                        self.sweep.report = Some(r);
                        String::new()
                    }
                    Ok(r) if r["status"] == "quick_check" => {
                        if let Some(path) = r["capture"].as_str() {
                            self.benchmark_path = path.to_owned();
                            self.benchmark_summary = None;
                            self.timings = None;
                            self.benchmark_frames = None;
                            self.benchmark_error = None;
                        }
                        self.sweep.report = Some(r);
                        String::new()
                    }
                    Ok(r) if matches!(self.sweep.mode, Run::Plan(_)) => {
                        self.power_status = get_state().ok();
                        self.power_approved = false;
                        self.profile_approved = false;
                        let id = r["transaction_id"].as_str().unwrap_or("—");
                        let decision = r["decision"]["decision"].as_str().unwrap_or("—");
                        let message = if r["rollback"]["verified"] == true {
                            self.tr("Исходная схема восстановлена", "Original plan restored")
                        } else if decision == "Keep"
                            && r.get("rollback") == Some(&serde_json::Value::Null)
                            && id != "—"
                        {
                            self.power_transaction_id = Some(id.to_owned());
                            self.tr("Схема сохранена", "Plan retained")
                        } else {
                            self.tr("Проверьте журнал восстановления", "Check recovery history")
                        };
                        format!("{message} · {decision} · {id}")
                    }
                    Ok(r) => {
                        self.power_status = get_state().ok();
                        if let Some(id) = r["apply_transaction"]["transaction_id"].as_str() {
                            self.power_transaction_id = Some(id.to_owned());
                            let name = r["selected_candidate"]["name"].as_str().unwrap_or("—");
                            let selected = &r["selected_candidate"];
                            let timing = match (
                                ru,
                                selected["input_p95_checked"] == true,
                                selected["click_p95_checked"] == true,
                            ) {
                                (true, true, true) => "Проверили P95 задержки ввода и кликов.",
                                (true, true, false) => {
                                    "Проверили P95 задержки ввода. Для кликов данных недостаточно."
                                }
                                (true, false, true) => {
                                    "Проверили P95 задержки кликов. Для общего ввода данных недостаточно."
                                }
                                (true, false, false) => {
                                    "Недостаточно данных для оценки задержки ввода."
                                }
                                (false, true, true) => "Checked P95 input and click latency.",
                                (false, true, false) => {
                                    "Checked P95 input latency. Insufficient click data."
                                }
                                (false, false, true) => {
                                    "Checked P95 click latency. Insufficient general input data."
                                }
                                (false, false, false) => {
                                    "Insufficient data to assess input latency."
                                }
                            };
                            if ru {
                                format!("Сохранена схема {name}. Операция {id}. {timing}")
                            } else {
                                format!("Kept {name}. Transaction {id}. {timing}")
                            }
                        } else if r["status"] == "winner_not_confirmed" {
                            if ru {
                                "Повторный тест не подтвердил улучшение. Оставлена исходная схема."
                                    .into()
                            } else {
                                "The gain did not repeat. The original plan remains active.".into()
                            }
                        } else if ru {
                            "Изменений нет. Подходящая схема не найдена.".into()
                        } else {
                            "No change. No qualifying plan found.".into()
                        }
                    }
                    Err(e) => e.to_string(),
                }
            }
            Ok(Ok(out)) => String::from_utf8_lossy(&out.stderr).into_owned(),
            Ok(Err(e)) => e.to_string(),
            Err(_) => "Runner stopped. Check recovery history.".into(),
        };
    }
    fn launch_sweep(&mut self, game: &ProcessRow, mode: Run) -> std::io::Result<()> {
        let mut cmd = runner()?;
        let db = Path::new(self.power_database_path.trim());
        let seconds = match &mode {
            Run::Load => {
                cmd.arg("--game-load");
                if self.sweep.gpu_limits {
                    cmd.arg("--gpu");
                }
                "15"
            }
            Run::Quick => {
                cmd.args(["--quick-check", "--capture-dir", "winopt-captures"]);
                "30"
            }
            Run::Plan(guid) => {
                cmd.args([
                    "--experiment-run",
                    "--approved",
                    "--candidate-power-plan",
                    guid,
                    "--database",
                ])
                .arg(db)
                .arg("--max-fps-loss")
                .arg(self.sweep.budget.to_string())
                .args(["--repetitions", "3", "--settle-seconds", "5"])
                .arg("--capture-dir")
                .arg(db.with_extension("captures"));
                "30"
            }
            Run::Compare => {
                cmd.args(["--automatic-run", "--approved", "--enabled"])
                    .arg("--database")
                    .arg(db)
                    .arg("--max-fps-loss")
                    .arg(self.sweep.budget.to_string())
                    .arg("--max-candidates")
                    .arg(self.sweep.candidates.to_string())
                    .args(["--repetitions", "3"])
                    .arg("--capture-dir")
                    .arg(db.with_extension("captures"));
                "30"
            }
        };
        if mode != Run::Load {
            cmd.arg("--presentmon")
                .arg(self.presentmon_executable.trim());
        }
        cmd.arg("--process-id")
            .arg(game.pid.to_string())
            .arg("--expect-game")
            .arg(game.started.to_string())
            .arg(&game.name)
            .args(["--timed", seconds]);
        self.sweep.start(cmd)?;
        self.sweep.mode = mode;
        self.sweep.approved = false;
        self.sweep.reset_background();
        self.sweep.report = None;
        Ok(())
    }
    pub(super) fn sweep_controls(&mut self, ui: &mut egui::Ui) {
        let ru = self.localizer.language() == Language::Russian;
        ui.heading(if ru {
            "Диагностика игры и питание"
        } else {
            "Game diagnostics and power"
        });
        if self.busy() {
            if self.sweep.epp.running() {
                ui.label(self.sweep.epp.progress(ru, self.sweep.pipe.is_none()));
            } else if self.sweep.background.running() {
                ui.label(
                    self.sweep
                        .background
                        .progress(ru, self.sweep.pipe.is_none()),
                );
            } else if self.sweep.mode == Run::Load {
                ui.label(if ru {
                    "Измеряем нагрузку процессов, 15 секунд."
                } else {
                    "Sampling process load for 15 seconds."
                });
            } else if self.sweep.mode == Run::Quick {
                ui.label(if ru {
                    "Перейдите в игру за 15 с и оставьте её активной на 30 с записи."
                } else {
                    "Switch to the game within 15 s and keep it active for the 30 s capture."
                });
            } else {
                ui.label(if ru{"Перейдите в игру за 15 с. Повторяйте одну сцену, не переключая окна. Дождитесь окончания отката при отмене."}else{"Switch to the game within 15 s. Repeat the same scene without switching windows. Wait for rollback after cancellation."});
            }
            if ui
                .add_enabled(
                    self.sweep.pipe.is_some(),
                    egui::Button::new(if ru { "Отменить" } else { "Cancel" }),
                )
                .clicked()
            {
                self.sweep.pipe.take();
            }
            return;
        }
        if !self.sweep.status.is_empty() {
            ui.label(&self.sweep.status);
        }
        if let Some(report) = &self.sweep.report {
            show_quick(ui, report, ru);
        }
        let process = self
            .benchmark_selected_process
            .and_then(|i| self.benchmark_processes.get(i))
            .cloned();
        self.sweep.epp_controls(
            ui,
            ru,
            self.power_database_path.trim(),
            self.capture_running,
            process.as_ref(),
            self.presentmon_executable.trim(),
        );
        if self.busy() {
            self.power_approved = false;
            self.profile_approved = false;
            return;
        }
        if ui
            .button(if ru {
                "Выбрать процесс в бенчмарке"
            } else {
                "Select process in Benchmark"
            })
            .clicked()
        {
            self.selected_section = Section::Benchmark;
        }
        if let Some(p) = process {
            ui.strong(format!("{} · PID {}", p.name, p.pid));
            if p.started == 0 {
                ui.label(if ru {
                    "Не удалось проверить время запуска. Обновите список и выберите игру заново."
                } else {
                    "Start time unavailable. Refresh the list and reselect the game."
                });
                return;
            }
            self.sweep
                .quick_job_links(ui, ru, &p, &self.benchmark_processes, self.capture_running);
            ui.checkbox(&mut self.sweep.gpu_limits, if ru {"Проверить нагрев и ограничения NVIDIA"} else {"Check NVIDIA temperature and limits"})
                .on_hover_text(if ru {"Только на время замера нагрузки. Обращение к датчикам может разбудить дискретную видеокарту."}else{"Only during the load check. Reading sensors can wake a discrete GPU."});
            if ui
                .add_enabled(
                    !self.capture_running,
                    egui::Button::new(if ru {
                        "Нагрузка без прав администратора · 15 с"
                    } else {
                        "Process load without admin rights · 15 s"
                    }),
                )
                .clicked()
            {
                if let Err(e) = self.launch_sweep(&p, Run::Load) {
                    self.sweep.status = e.to_string();
                }
                return;
            }
            ui.small(if ru {
                "CPU, память и ввод-вывод. Без записи кадров и сохранения файлов."
            } else {
                "CPU, memory and I/O. No frame recording or saved files."
            });
            self.recorder_choice(ui);
            self.sweep
                .background
                .set_recorder(self.presentmon_executable.trim());
            self.sweep.background_controls(
                ui,
                ru,
                &p,
                &self.benchmark_processes,
                &self.diagnostics,
                self.capture_running,
            );
            if self.busy() {
                return;
            }
            let can_record = !self.capture_running
                && crate::recorder::available(self.presentmon_executable.trim());
            ui.label(if ru{"Один замер без изменения настроек. CSV сохраняется в winopt-captures. Имена фоновых процессов видны в отчёте."}else{"One read-only check. CSV is stored in winopt-captures. Background process names appear in the report."});
            if ui
                .add_enabled(
                    can_record,
                    egui::Button::new(if ru {
                        "Быстрая диагностика · 30 с"
                    } else {
                        "Quick check · 30 s"
                    }),
                )
                .clicked()
            {
                if let Err(e) = self.launch_sweep(&p, Run::Quick) {
                    self.sweep.status = e.to_string();
                }
                return;
            }
            ui.separator();
            ui.strong(if ru {
                "Глубокое сравнение схем питания"
            } else {
                "In-depth power plan comparison"
            });
            ui.label(if ru{"Используйте повторяемую сцену вне матча. Около 8 минут на схему и ещё 8 минут на повторную проверку лидера. Данные останутся на диске."}else{"Use a repeatable scene outside a match. Allow about 8 minutes per plan plus 8 minutes to retest the winner. Captures stay on disk."});
            ui.label(if ru {
                "База для восстановления"
            } else {
                "Recovery database"
            });
            ui.text_edit_singleline(&mut self.power_database_path);
            ui.add(
                egui::Slider::new(&mut self.sweep.candidates, 1..=4).text(if ru {
                    "Лимит схем"
                } else {
                    "Plan limit"
                }),
            );
            ui.add(
                egui::Slider::new(&mut self.sweep.budget, 0..=10).text(if ru {
                    "Допустимая потеря FPS ради задержки, %"
                } else {
                    "FPS loss allowed for display latency, %"
                }),
            );
            if self.prefs.expert {
                let title = self.tr("Проверить конкретную схему", "Test a specific plan");
                let consent = self.tr(
                    "Запуск разрешает временные переключения и сохранение выбранной схемы при положительном результате. При отмене дождитесь отката.",
                    "Starting permits temporary changes and keeping the selected plan if it wins. Wait for rollback after cancellation.",
                );
                ui.collapsing(title, |ui| {
                    ui.label(consent);
                    let ready = !self.busy()
                        && !self.capture_running
                        && !self.automatic_active()
                        && crate::recorder::available(self.presentmon_executable.trim())
                        && !self.power_database_path.trim().is_empty();
                    let mut selected = None;
                    let mut available = false;
                    for plan in self
                        .power_status
                        .iter()
                        .flat_map(|state| &state.plans)
                        .filter(|plan| !plan.active)
                    {
                        available = true;
                        let action = self.tr("Разрешить и запустить", "Approve and run");
                        let label = format!("{action} · {}", plan.name);
                        if ui
                            .add_enabled(ready, egui::Button::new(label))
                            .on_hover_text(&plan.guid)
                            .clicked()
                        {
                            selected = Some(plan.guid.clone());
                        }
                    }
                    if !available {
                        ui.label(
                            self.tr("Обновите список схем ниже.", "Refresh the plan list below."),
                        );
                    }
                    if let Some(guid) = selected
                        && let Err(e) = self.launch_sweep(&p, Run::Plan(guid))
                    {
                        self.sweep.status = e.to_string();
                    }
                });
                if self.busy() {
                    return;
                }
            }
            ui.checkbox(
                &mut self.sweep.approved,
                if ru {
                    "Разрешаю менять схему во время теста и сохранить победителя"
                } else {
                    "Allow plan changes during tests and keep the winner"
                },
            );
            let ready = self.sweep.approved
                && !self.capture_running
                && crate::recorder::available(self.presentmon_executable.trim())
                && !self.power_database_path.trim().is_empty();
            if ui
                .add_enabled(
                    ready,
                    egui::Button::new(if ru {
                        "Начать сравнение"
                    } else {
                        "Start comparison"
                    }),
                )
                .clicked()
            {
                self.sweep.approved = false;
                if let Err(e) = self.launch_sweep(&p, Run::Compare) {
                    self.sweep.status = e.to_string();
                }
            }
        }
        ui.separator();
    }
}

fn show_process_bytes(ui: &mut egui::Ui, rows: &serde_json::Value, field: &str, unit: &str) {
    for row in rows.as_array().into_iter().flatten() {
        if let (Some(name), Some(bytes)) = (row["name"].as_str(), row[field].as_f64()) {
            ui.label(format!(
                "{name} · PID {} · {:.1} {unit}",
                row["pid"],
                bytes / 1048576.
            ));
        }
    }
}

fn show_gpu_limits(ui: &mut egui::Ui, devices: &[serde_json::Value], ru: bool) {
    if devices.is_empty() {
        ui.small(if ru {
            "Датчики NVIDIA недоступны."
        } else {
            "NVIDIA telemetry unavailable."
        });
        return;
    }
    for gpu in devices {
        let name = gpu["name"].as_str().unwrap_or("NVIDIA");
        let value = |key: &str| {
            gpu[key]
                .as_u64()
                .map_or_else(|| "—".into(), |v| v.to_string())
        };
        let peak = value("peak_temperature_c");
        let utilization = value("peak_utilization_percent");
        ui.strong(if ru {
            format!("{name} · пики за замер · {peak} °C · {utilization}%")
        } else {
            format!("{name} · observed peaks · {peak} °C · {utilization}%")
        });
        let ratio =
            |count: &str, observed: &str| match (gpu[count].as_u64(), gpu[observed].as_u64()) {
                (Some(n), Some(m)) if m > 0 => format!("{n}/{m}"),
                _ => "—".to_owned(),
            };
        let thermal = ratio("thermal_samples", "thermal_observed");
        let power = ratio("power_cap_samples", "power_cap_observed");
        ui.label(if ru {
            format!("Отсчёты с ограничениями · нагрев {thermal} · лимит мощности {power}")
        } else {
            format!("Samples reporting limits · thermal {thermal} · power cap {power}")
        });
        if gpu["thermal_samples"].as_u64().is_some_and(|n| n > 0) {
            ui.label(if ru {"Драйвер сообщил о снижении частоты из-за нагрева. Сравните ту же сцену после остывания."}else{"The driver reported thermal slowdown. Compare the same scene after cooling down."});
        }
    }
    ui.small(if ru {
        "Данные всей видеокарты. Прочерк означает отсутствие данных."
    } else {
        "Device-wide observations. A dash means unavailable."
    });
}

fn show_load(ui: &mut egui::Ui, r: &serde_json::Value, ru: bool) {
    if let Some(devices) = r["gpu_limits"].as_array() {
        show_gpu_limits(ui, devices, ru);
    }
    let game = &r["game"];
    let Some(name) = game["name"].as_str() else {
        return;
    };
    let (
        Some(cpu),
        Some(ram_bytes),
        Some(io_bytes),
        Some(available_bytes),
        Some(busy),
        Some(duration),
    ) = (
        game["window_cpu_percent"].as_f64(),
        game["peak_ram_bytes"].as_f64(),
        game["io_bytes"].as_f64(),
        r["min_available_bytes"].as_f64(),
        r["core_at_least_90_s"].as_f64(),
        r["duration_s"].as_f64(),
    )
    else {
        ui.label(if ru {
            "Неполный отчёт о нагрузке. Повторите замер."
        } else {
            "Incomplete load report. Repeat the measurement."
        });
        return;
    };
    let ram = ram_bytes / 1048576.;
    let io = io_bytes / 1048576.;
    let available = available_bytes / 1073741824.;
    ui.strong(format!("{name} · PID {} · CPU {cpu:.1}%", r["pid"]));
    ui.label(if ru {
        format!("Пик памяти {ram:.0} МиБ · ввод-вывод {io:.1} МиБ · минимум доступной памяти {available:.1} ГиБ")
    } else {
        format!("Peak RAM {ram:.0} MiB · I/O {io:.1} MiB · minimum available RAM {available:.1} GiB")
    });
    ui.label(if ru {
        format!("Хотя бы один логический процессор загружен на 90% и выше · ≈{busy:.1} из {duration:.1} с")
    } else {
        format!("At least one logical CPU at 90% or more · ≈{busy:.1} of {duration:.1} s")
    });
    if let Some(low) = r["available_at_most_10_percent_s"]
        .as_f64()
        .filter(|v| *v > 0.)
    {
        let longest = r["longest_low_memory_s"].as_f64().unwrap_or_default();
        ui.label(if ru {
            format!("Доступно не более 10% памяти · ≈{low:.1} с суммарно, до {longest:.1} с подряд")
        } else {
            format!(
                "At most 10% RAM available · ≈{low:.1} s total, up to {longest:.1} s continuously"
            )
        });
        ui.small(if ru {"Повторите замер в той же сцене. Проверьте чтение страниц памяти и лимит выделения в разделе задержек."}else{"Repeat in the same scene. Check page reads and the commit limit in Latency."});
    }
    let point = &r["memory_low_point"];
    if let Some(time) = point["elapsed_s"].as_f64() {
        let title = if ru {
            format!("Память в момент минимума · {time:.1} с")
        } else {
            format!("RAM at lowest availability · {time:.1} s")
        };
        egui::CollapsingHeader::new(title).id_salt("game_load_memory").show(ui,|ui|{
            let unit=if ru {"МиБ"}else{"MiB"};
            if let Some(bytes)=point["game_working_set_bytes"].as_f64(){
                ui.strong(format!("{name} · {:.1} {unit}",bytes/1048576.));
            }
            show_process_bytes(ui,&point["top_other_ram"],"working_set_bytes",unit);
            ui.small(if ru {"Рабочие наборы могут включать общие страницы. Не складывайте их для оценки занятой памяти."}else{"Working sets may include shared pages. Adding them can overstate physical RAM usage."});
        });
    }
    if r["top_other_io"]
        .as_array()
        .is_some_and(|rows| !rows.is_empty())
    {
        ui.collapsing(
            if ru {
                "Другие процессы по объёму ввода-вывода"
            } else {
                "Other processes by I/O volume"
            },
            |ui| {
                show_process_bytes(
                    ui,
                    &r["top_other_io"],
                    "io_bytes",
                    if ru { "МиБ" } else { "MiB" },
                );
                ui.small(if ru {
                    "Сумма чтения и записи за весь замер включает кэш и другие устройства."
                } else {
                    "Total reads and writes over the observation include cache and other devices."
                });
            },
        );
    }
    if let Some(rows) = r["top_other_cpu"].as_array().filter(|v| !v.is_empty()) {
        ui.small(if ru {
            "Другие процессы по средней загрузке CPU"
        } else {
            "Other processes by average CPU usage"
        });
        for row in rows {
            if let (Some(name), Some(percent)) =
                (row["name"].as_str(), row["window_cpu_percent"].as_f64())
            {
                let label = if row["pid"] == std::process::id() {
                    if ru {
                        "Интерфейс WinOpt"
                    } else {
                        "WinOpt interface"
                    }
                } else {
                    name
                };
                ui.label(format!("{label} · PID {} · {percent:.1}%", row["pid"]));
            }
        }
    }
    let sampler = &r["sampler"];
    if let (Some(cpu), Some(bytes)) = (
        sampler["window_cpu_percent"].as_f64(),
        sampler["peak_ram_bytes"].as_f64(),
    ) {
        let label = if ru {
            "Измеритель WinOpt"
        } else {
            "WinOpt sampler"
        };
        let unit = if ru { "МиБ" } else { "MiB" };
        ui.small(format!("{label} · CPU {cpu:.2}% · {:.1} {unit}",bytes/1048576.)).on_hover_text(if ru{
            "Средняя нагрузка на процессор и пик памяти процесса замера. Интерфейс учитывается отдельно."
        }else{"Average CPU usage and peak memory of the sampling process. The interface is separate."});
    }
    ui.small(if ru {
        "Этот замер не определяет FPS, задержку или причину фриза."
    } else {
        "This check cannot determine FPS, latency or the cause of a stall."
    });
    ui.separator();
}

fn show_quick(ui: &mut egui::Ui, r: &serde_json::Value, ru: bool) {
    let tr = |r, e| if ru { r } else { e };
    let power = &r["supply"]["state"];
    match power.as_str() {
        Some("changed") => {
            ui.colored_label(ui.visuals().warn_fg_color,tr("Во время замера изменилось питание. Повторите в одном режиме. Сравнение нагрузки и подбор фоновых задач отключены.","Power changed during the measurement. Repeat with a stable supply. Load comparison and background job suggestions are disabled."));
        }
        Some("inadequate") => {
            ui.label(tr(
                "По данным Windows, мощности источника питания недостаточно.",
                "Windows reports insufficient external power.",
            ));
        }
        Some("absent") => {
            ui.label(tr(
                "Замер без питания от сети. Для сравнения повторите в том же режиме.",
                "Measured without AC power. Repeat using the same power source.",
            ));
        }
        Some("adequate") => {
            ui.small(tr(
                "Замер при питании от сети",
                "Measured on external power",
            ));
        }
        _ => {
            ui.small(tr(
                "Условия питания не подтверждены.",
                "Power conditions were not verified.",
            ));
        }
    }
    if r["status"] == "game_load" {
        show_load(ui, r, ru);
        return;
    }
    let coverage = &r["coverage"];
    if coverage["duration_ok"] != true || coverage["consistent"] != true {
        ui.colored_label(ui.visuals().warn_fg_color, if ru {
            "Длительность записи или метки кадров расходятся с измерениями. Повторите запись в той же сцене. Привязка нагрузки отключена."
        } else {
            "Capture duration or frame timestamps disagree with measurements. Repeat the same scene. Load matching is disabled."
        });
        if let Some(path) = r["capture"].as_str() {
            ui.small(path);
        }
        return;
    }
    let s = &r["summary"];
    let t = &r["timings"];
    let label = if ru {
        "Эпизоды длинных кадров"
    } else {
        "Long-frame episodes"
    };
    if let (Some(fps), Some(low), Some(count)) = (
        s["average_fps"].as_f64(),
        s["one_percent_low_fps"].as_f64(),
        t["pacing"]["episodes"].as_u64(),
    ) {
        ui.strong(format!(
            "PID {} · {fps:.1} FPS · 1% Low {low:.1} · {label} {count}",
            r["pid"]
        ));
    }
    let unit = if ru { "мс" } else { "ms" };
    if let Some(p99) = s["p99_frametime_ms"].as_f64() {
        ui.label(if ru {
            format!("Время кадра P99 · {p99:.1} {unit}")
        } else {
            format!("Frame time P99 · {p99:.1} {unit}")
        });
    }
    for (field, label) in [
        (
            "present_to_display",
            if ru {
                "Present → показ"
            } else {
                "Present to display"
            },
        ),
        (
            "cpu_to_display",
            if ru {
                "CPU → показ"
            } else {
                "CPU to display"
            },
        ),
        (
            "click_to_photon",
            if ru {
                "Оценка от клика до показа"
            } else {
                "Estimated click to display"
            },
        ),
        (
            "input_to_photon",
            if ru {
                "Оценка от ввода до показа"
            } else {
                "Estimated input to display"
            },
        ),
    ] {
        if let Some(value) = t[field]["p95_ms"].as_f64() {
            if matches!(field, "click_to_photon" | "input_to_photon")
                && t[field]["count"].as_u64().unwrap_or_default()
                    < winopt_benchmark::MIN_INPUT_OBSERVATIONS as u64
            {
                let count = &t[field]["count"];
                ui.small(if ru {
                    format!("{label} · мало наблюдений для P95 (n = {count})")
                } else {
                    format!("{label} · too few samples for P95 (n = {count})")
                });
                continue;
            }
            ui.label(format!(
                "{label} P95 · {value:.1} {unit} (n = {})",
                t[field]["count"]
            ));
        }
    }
    match t["gpu_assessment"]["classification"].as_str() {
        Some("LikelyGpuBound") => {
            ui.label(if ru {
                "Возможен упор в GPU. Сравните ту же сцену с более низким качеством теней."
            } else {
                "Possible GPU limit. Compare the same scene with lower shadow quality."
            });
        }
        Some("LikelyCpuOrSubmissionBound") => {
            ui.label(if ru {
                "GPU занимает малую часть кадра. Проверьте лимит FPS и загрузку отдельных ядер."
            } else {
                "GPU time is relatively low. Check the FPS cap and per-core load."
            });
        }
        _ => {}
    }
    if let Some(path) = r["capture"].as_str() {
        ui.small(path);
    }
    if r["foreground"]["consistent"] != true {
        ui.label(if ru {
            "Игра потеряла фокус или активное окно неизвестно. Для сопоставления нагрузки с кадрами повторите запись без переключения окон."
        } else {
            "Game focus was lost or unavailable. Repeat without switching windows to correlate load with frames."
        });
    }
    let Some(spikes) = r["spikes"].as_array().filter(|v| !v.is_empty()) else {
        return;
    };
    if !r["alignment_slack_s"]
        .as_f64()
        .is_some_and(|s| (0.0..=1.0).contains(&s))
        || r["foreground"]["consistent"] != true
    {
        ui.label(if ru {
            "Не удалось сопоставить время кадров и нагрузки."
        } else {
            "Frame and load timelines could not be aligned."
        });
    } else {
        if power != "changed" {
            contrast::show(ui, &r["load_contrast"], ru);
        }
        ui.label(if ru {
            "Нагрузка около длинных кадров. Совпадение не доказывает причину."
        } else {
            "Load near long frames. Overlap does not establish cause."
        });
    }
    egui::CollapsingHeader::new(if ru {
        "Длинные кадры и нагрузка"
    } else {
        "Long frames and load"
    })
    .show(ui, |ui| {
        for row in spikes {
            let spike = &row["spike"];
            let (Some(time),Some(ms))=(spike["timestamp_seconds"].as_f64(),spike["frametime_ms"].as_f64()) else{continue;};
            let units = if ru { ("с", "мс") } else { ("s", "ms") };
            ui.strong(format!("{time:.2} {} · {ms:.1} {}", units.0, units.1));
            for w in row["windows"].as_array().into_iter().flatten() {
                let (Some(core),Some(available),Some(from),Some(to))=(w["busy_core_percent"].as_f64(),w["available_bytes"].as_f64(),w["from_s"].as_f64(),w["to_s"].as_f64()) else {continue;};
                let ram=available/1073741824.;
                let mut line = if ru {
                    format!("{from:.1}–{to:.1} с · ядро {core:.0}% · свободно {ram:.1} ГиБ")
                } else {
                    format!("{from:.1}–{to:.1} s · core {core:.0}% · available {ram:.1} GiB")
                };
                let p = &w["top_other_cpu"];
                if let (Some(name), Some(cpu)) = (p["name"].as_str(), p["cpu_percent"].as_f64()) {
                    line.push_str(&format!(" · {name} {cpu:.1}% CPU"));
                }
                ui.label(line);
                let mut io_lines = Vec::new();
                for (data, name) in [
                    (&w["game_io"], Some(if ru {"Игра"} else {"Game"})),
                    (&w["top_other_io"], w["top_other_io"]["name"].as_str()),
                ] {
                    if let (Some(name), Some(read), Some(written)) =
                        (name, data["read_bytes"].as_u64(), data["written_bytes"].as_u64())
                        && to > from && (read > 0 || written > 0)
                    {
                        let scale = (to - from) * 1048576.;
                        io_lines.push(format!("{name} {:.2} / {:.2}", read as f64 / scale, written as f64 / scale));
                    }
                }
                if !io_lines.is_empty() {
                    let label = if ru {"Чтение / запись, МиБ/с"} else {"Read / write, MiB/s"};
                    ui.small(format!("{label} · {}", io_lines.join(" · "))).on_hover_text(if ru {
                        "Счётчики процессов включают кэш и другие виды ввода-вывода. По ним нельзя определить загрузку диска."
                    } else {
                        "Process counters include cached and non-disk I/O. They do not measure disk utilization."
                    });
                }
            }
        }
    });
}

pub(super) fn runner() -> std::io::Result<Command> {
    let mut cmd = Command::new(std::env::current_exe()?);
    cmd.arg("--diag");
    #[cfg(windows)]
    let cmd = {
        use std::os::windows::process::CommandExt;
        let mut cmd = cmd;
        cmd.creation_flags(0x08000000);
        cmd
    };
    Ok(cmd)
}
impl Sweep {
    pub(super) fn check_open(&self) -> bool {
        self.guided.open
    }
    fn start(&mut self, mut cmd: Command) -> std::io::Result<()> {
        let mut child = cmd
            .arg("--cancel-on-eof")
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        self.epp.clear_review();
        self.pipe = child.stdin.take();
        self.worker = Some(thread::spawn(move || child.wait_with_output()));
        self.status.clear();
        Ok(())
    }
}
