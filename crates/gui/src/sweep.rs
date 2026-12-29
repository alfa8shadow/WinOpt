use super::*;
mod background;
use std::process::{ChildStdin, Command, Output, Stdio};

pub(super) struct Sweep {
    worker: Option<JoinHandle<std::io::Result<Output>>>,
    pipe: Option<ChildStdin>,
    approved: bool,
    quick: bool,
    background: background::Picker,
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
            quick: false,
            background: Default::default(),
            report: None,
            budget: 1,
            candidates: 1,
            status: String::new(),
        }
    }
}
impl WinOptApp {
    pub(super) fn busy(&self) -> bool {
        self.sweep.worker.is_some()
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
        if self.sweep.background.running() {
            self.sweep.status =
                self.sweep
                    .background
                    .finish(result.ok().and_then(Result::ok), cancelled, ru);
            return;
        }
        self.sweep.status = match result {
            Ok(Ok(out)) if out.status.success() => {
                match serde_json::from_slice::<serde_json::Value>(&out.stdout) {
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
                    Ok(r) => {
                        self.power_status = get_state().ok();
                        if let Some(id) = r["apply_transaction"]["transaction_id"].as_str() {
                            self.power_transaction_id = Some(id.to_owned());
                            let name = r["selected_candidate"]["name"].as_str().unwrap_or("—");
                            if ru {
                                format!("Сохранена схема {name}. Операция {id}")
                            } else {
                                format!("Kept {name}. Transaction {id}")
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
    fn launch_sweep(&mut self, game: &ProcessRow, quick: bool) -> std::io::Result<()> {
        let mut cmd = runner()?;
        let db = Path::new(self.power_database_path.trim());
        let captures = if quick {
            std::path::PathBuf::from("winopt-captures")
        } else {
            db.with_extension("captures")
        };
        if quick {
            cmd.arg("--quick-check");
        } else {
            cmd.args(["--automatic-run", "--approved", "--enabled"])
                .arg("--database")
                .arg(db)
                .arg("--max-fps-loss")
                .arg(self.sweep.budget.to_string())
                .arg("--max-candidates")
                .arg(self.sweep.candidates.to_string())
                .args(["--repetitions", "3"]);
        }
        cmd.arg("--presentmon")
            .arg(self.presentmon_executable.trim())
            .arg("--capture-dir")
            .arg(captures)
            .arg("--process-id")
            .arg(game.pid.to_string())
            .arg("--expect-game")
            .arg(game.started.to_string())
            .arg(&game.name)
            .args(["--timed", "30"]);
        self.sweep.start(cmd)?;
        self.sweep.quick = quick;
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
            if self.sweep.background.running() {
                ui.label(
                    self.sweep
                        .background
                        .progress(ru, self.sweep.pipe.is_none()),
                );
            } else if self.sweep.quick {
                ui.label(if ru {
                    "Идёт запись игры и нагрузки, 30 секунд."
                } else {
                    "Recording game and system load for 30 seconds."
                });
            } else {
                ui.label(if ru{"Идёт сравнение. Сохраняйте одинаковую нагрузку. Дождитесь окончания отката при отмене."}else{"Comparing plans. Keep the workload repeatable. Wait for rollback after cancellation."});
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
            ui.label("PresentMon");
            ui.text_edit_singleline(&mut self.presentmon_executable);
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
            let can_record =
                !self.capture_running && Path::new(self.presentmon_executable.trim()).is_file();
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
                if let Err(e) = self.launch_sweep(&p, true) {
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
                && Path::new(self.presentmon_executable.trim()).is_file()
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
                if let Err(e) = self.launch_sweep(&p, false) {
                    self.sweep.status = e.to_string();
                }
            }
        }
        ui.separator();
    }
}

fn show_quick(ui: &mut egui::Ui, r: &serde_json::Value, ru: bool) {
    let coverage = &r["coverage"];
    if coverage["duration_ok"] == false || coverage["consistent"] == false {
        ui.colored_label(egui::Color32::YELLOW, if ru {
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
    ui.strong(format!(
        "PID {} · {:.1} FPS · 1% Low {:.1} · {label} {}",
        r["pid"],
        s["average_fps"].as_f64().unwrap_or_default(),
        s["one_percent_low_fps"].as_f64().unwrap_or_default(),
        t["pacing"]["episodes"]
    ));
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
    let Some(spikes) = r["spikes"].as_array().filter(|v| !v.is_empty()) else {
        return;
    };
    if r["alignment_slack_s"].is_null() {
        ui.label(if ru {
            "Не удалось сопоставить время кадров и нагрузки."
        } else {
            "Frame and load timelines could not be aligned."
        });
    } else {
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
            let time = spike["timestamp_seconds"].as_f64().unwrap_or_default();
            let ms = spike["frametime_ms"].as_f64().unwrap_or_default();
            let units = if ru { ("с", "мс") } else { ("s", "ms") };
            ui.strong(format!("{time:.2} {} · {ms:.1} {}", units.0, units.1));
            for w in row["windows"].as_array().into_iter().flatten() {
                let core = w["busy_core_percent"].as_f64().unwrap_or_default();
                let ram = w["available_bytes"].as_f64().unwrap_or_default() / 1073741824.;
                let from = w["from_s"].as_f64().unwrap_or_default();
                let to = w["to_s"].as_f64().unwrap_or_default();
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

fn runner() -> std::io::Result<Command> {
    let exe = std::env::current_exe()?.with_file_name("winopt-diag.exe");
    let mut cmd = Command::new(exe);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    Ok(cmd)
}
impl Sweep {
    fn start(&mut self, mut cmd: Command) -> std::io::Result<()> {
        let mut child = cmd
            .arg("--cancel-on-eof")
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        self.pipe = child.stdin.take();
        self.worker = Some(thread::spawn(move || child.wait_with_output()));
        self.status.clear();
        Ok(())
    }
}
