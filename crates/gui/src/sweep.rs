use super::*;
use std::process::{ChildStdin, Command, Output, Stdio};

pub(super) struct Sweep {
    worker: Option<JoinHandle<std::io::Result<Output>>>,
    pipe: Option<ChildStdin>,
    approved: bool,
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
        self.sweep.pipe.take();
        let Some(worker) = self.sweep.worker.take() else {
            return;
        };
        let ru = self.localizer.language() == Language::Russian;
        self.sweep.status = match worker.join() {
            Ok(Ok(out)) if out.status.success() => {
                match serde_json::from_slice::<serde_json::Value>(&out.stdout) {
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
    fn launch_sweep(&mut self, pid: u32) -> std::io::Result<()> {
        let exe = std::env::current_exe()?.with_file_name("winopt-diag.exe");
        let db = Path::new(self.power_database_path.trim());
        let captures = db.with_extension("captures");
        let mut cmd = Command::new(exe);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        let mut child = cmd
            .args([
                "--automatic-run",
                "--approved",
                "--enabled",
                "--cancel-on-eof",
                "--presentmon",
            ])
            .arg(self.presentmon_executable.trim())
            .arg("--database")
            .arg(db)
            .arg("--capture-dir")
            .arg(captures)
            .arg("--process-id")
            .arg(pid.to_string())
            .arg("--max-fps-loss")
            .arg(self.sweep.budget.to_string())
            .arg("--max-candidates")
            .arg(self.sweep.candidates.to_string())
            .args(["--timed", "30", "--repetitions", "3"])
            .stdin(Stdio::piped())
            .stderr(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        self.sweep.pipe = child.stdin.take();
        self.sweep.worker = Some(thread::spawn(move || child.wait_with_output()));
        self.sweep.status.clear();
        Ok(())
    }
    pub(super) fn sweep_controls(&mut self, ui: &mut egui::Ui) {
        let ru = self.localizer.language() == Language::Russian;
        ui.heading(if ru {
            "Подбор схемы питания"
        } else {
            "Power plan comparison"
        });
        if self.busy() {
            ui.label(if ru{"Идёт сравнение. Сохраняйте одинаковую нагрузку. Дождитесь окончания отката при отмене."}else{"Comparing plans. Keep the workload repeatable. Wait for rollback after cancellation."});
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
        ui.label(if ru{"Используйте повторяемую сцену вне матча. Около 8 минут на схему и ещё 8 минут на повторную проверку лидера. Данные останутся на диске."}else{"Use a repeatable scene outside a match. Allow about 8 minutes per plan plus 8 minutes to retest the winner. Captures stay on disk."});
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
            ui.label("PresentMon");
            ui.text_edit_singleline(&mut self.presentmon_executable);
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
                if let Err(e) = self.launch_sweep(p.pid) {
                    self.sweep.status = e.to_string();
                }
            }
        }
        ui.separator();
    }
}
