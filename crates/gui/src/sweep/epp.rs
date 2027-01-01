mod guided;
mod study;
use super::{Output, ProcessRow, Sweep, egui, runner};
pub(super) use guided::Guided;
use serde_json::Value;

#[derive(Clone, PartialEq, Eq)]
struct Request {
    study_budget: Option<u8>,
    target: u8,
    seconds: u64,
    database: String,
    recorder: Option<String>,
    process: Option<(u32, u64, String)>,
}

impl Request {
    fn configure(&self, cmd: &mut std::process::Command, expected: Option<u8>) {
        cmd.arg("--cpu-epp-trial").arg(self.target.to_string());
        if let Some(budget) = self.study_budget {
            cmd.args(["--study", "--max-fps-loss"])
                .arg(budget.to_string());
        } else {
            cmd.arg("--seconds").arg(self.seconds.to_string());
        }
        if let Some((pid, start, name)) = &self.process {
            cmd.arg("--until-exit")
                .arg(pid.to_string())
                .arg(start.to_string())
                .arg(name);
        }
        if let Some(path) = &self.recorder {
            cmd.arg("--measure-presentmon").arg(path);
        }
        if let Some(old) = expected {
            cmd.arg("--expected-ac")
                .arg(old.to_string())
                .arg("--approved")
                .arg("--database")
                .arg(&self.database);
        }
    }
}

pub(super) struct Panel {
    verified: bool,
    target: u8,
    seconds: u64,
    until_exit: bool,
    measured: bool,
    study: bool,
    budget: u8,
    reviewed: Option<(Request, u8)>,
    pending: Option<(Request, Option<u8>)>,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            verified: false,
            target: 15,
            seconds: 60,
            until_exit: false,
            measured: false,
            study: false,
            budget: 1,
            reviewed: None,
            pending: None,
        }
    }
}

fn preview(request: &Request, bytes: &[u8]) -> Option<u8> {
    let data: Value = serde_json::from_slice(bytes).ok()?;
    let old = data["original_ac"].as_u64()?;
    let mode_matches = match request.study_budget {
        Some(budget) => {
            request.process.is_some()
                && request.recorder.is_some()
                && data["study"] == true
                && data["max_fps_loss_percent"].as_f64() == Some(f64::from(budget))
                && data["max_captures"] == 30
                && data["max_temporary_changes"] == 8
                && data["seconds_per_capture"] == 30
                && data["settle_seconds"] == 5
                && data["keep_setting"] == false
        }
        None => {
            data.get("study").is_none()
                && data["measured"] == request.recorder.is_some()
                && data["seconds"] == request.seconds
        }
    };
    (data["preview"] == true
        && mode_matches
        && data["until_exit"] == serde_json::json!(request.process)
        && data["balanced_active"] == true
        && data["ac_power"] == true
        && data["proposed_ac"] == request.target
        && old <= 100
        && old != u64::from(request.target))
    .then_some(old as u8)
}

fn restored(request: &Request, old: u8, bytes: &[u8]) -> Option<Value> {
    let text = std::str::from_utf8(bytes).ok()?;
    let mut lines = text.lines();
    let applied: Value = serde_json::from_str(lines.next()?).ok()?;
    let end: Value = serde_json::from_str(lines.next()?).ok()?;
    let id = applied["trial"].as_str()?;
    if id.is_empty()
        || lines.next().is_some()
        || end["trial"] != id
        || applied["measured"] != request.recorder.is_some()
        || applied["until_exit"] != serde_json::json!(request.process)
        || applied["applied_ac"] != request.target
        || applied["seconds"] != request.seconds
        || end["restored_ac_epp"] != old
    {
        return None;
    }
    end["reason"].as_str()?;
    Some(end)
}

impl Panel {
    pub(super) fn running(&self) -> bool {
        self.pending.is_some()
    }
    pub(super) fn clear_review(&mut self) {
        self.reviewed = None;
    }
    pub(super) fn progress(&self, ru: bool, stopping: bool) -> String {
        match (&self.pending, ru, stopping) {
            (_, true, true) => "Отмена. Дождитесь проверки восстановления.".into(),
            (_, false, true) => "Stopping. Wait for recovery verification.".into(),
            (Some((r,Some(_))),_,_) if r.study_budget.is_some()=>if ru{"Перейдите в игру за 15 с. Повторяйте одну сцену без переключения окон. До 30 записей с проверкой отката."}else{"Switch to the game within 15 s. Repeat the same scene without switching windows. Up to 30 captures with verified restoration."}.into(),
            (Some((r,Some(_))),_,_) if r.recorder.is_some()=>if ru{"Перейдите в игру за 15 с. Повторите одну сцену без переключения окон, два замера по 30 с. После записи дождитесь отката."}else{"Switch to the game within 15 s. Repeat the same scene for two 30 s captures and wait for rollback."}.into(),
            (Some((r, Some(old))), true, _) => format!(
                "Проба CPU · EPP {old} → {} · до {} с с последующим откатом",
                r.target, r.seconds
            ),
            (Some((r, Some(old))), false, _) => format!(
                "CPU trial · EPP {old} → {} · up to {} s, then restore",
                r.target, r.seconds
            ),
            (_, true, _) => "Проверяем питание и текущий EPP…".into(),
            _ => "Checking supply and current EPP…".into(),
        }
    }

    pub(super) fn finish(&mut self, out: Option<Output>, cancelled: bool, ru: bool) -> String {
        let Some((request, expected)) = self.pending.take() else {
            return String::new();
        };
        let bytes = out
            .as_ref()
            .filter(|o| o.status.success())
            .map(|o| o.stdout.as_slice())
            .unwrap_or_default();
        if let Some(old) = expected {
            if request.study_budget.is_some() {
                if let Some(output) = out.as_ref().filter(|o| o.status.code() == Some(1))
                    && let Some(message) = study::stopped(&request, old, &output.stdout, ru)
                {
                    return message;
                }
                if let Some(message) = study::result(&request, old, bytes, ru, cancelled) {
                    return message;
                }
            } else if request.recorder.is_some()
                && let Ok(event) = serde_json::from_slice::<Value>(bytes)
                && event["event"] == "baseline_rejected"
            {
                let detail = event["error"].as_str().unwrap_or_default();
                return if ru {
                    format!("Первый замер отклонён. EPP не изменялся. {detail}")
                } else {
                    format!("Baseline rejected. EPP unchanged. {detail}")
                };
            }
            if request.study_budget.is_none()
                && let Some(end) = restored(&request, old, bytes)
            {
                self.verified = true;
                let reason = end["reason"].as_str().unwrap_or_default();
                if request.recorder.is_some()
                    && reason == "completed"
                    && let Some(message) = super::background::pair_text(&end["comparison"], ru)
                {
                    return if ru {
                        format!("Восстановлен EPP {old}. {message}")
                    } else {
                        format!("Restored EPP {old}. {message}")
                    };
                }
                if reason == "capture_failed"
                    && let Some(detail) = end["capture_error"].as_str()
                {
                    return if ru {
                        format!(
                            "Восстановлен EPP {old}. Замеры несопоставимы. Повторите в одной сцене без смены режима экрана.\n{detail}"
                        )
                    } else {
                        format!(
                            "Restored EPP {old}. Cannot compare captures. Repeat in the same scene without switching display modes.\n{detail}"
                        )
                    };
                }
                let label = match (ru, reason) {
                    (true, "capture_failed" | "completed") if request.recorder.is_some() => {
                        "Нет пригодной пары замеров"
                    }
                    (false, "capture_failed" | "completed") if request.recorder.is_some() => {
                        "No usable capture pair"
                    }
                    (true, "completed") => "Проба завершена",
                    (false, "completed") => "Trial complete",
                    (true, "process_lost") => "Процесс завершился или стал недоступен",
                    (false, "process_lost") => "Process exited or became unavailable",
                    (true, "power_changed") => "Питание или схема изменились",
                    (false, "power_changed") => "Power source or plan changed",
                    (true, _) => "Проба остановлена",
                    (false, _) => "Trial stopped",
                };
                return if ru {
                    format!("{label}. Восстановлен EPP {old}.")
                } else {
                    format!("{label}. Restored EPP {old}.")
                };
            }
            let details = out
                .as_ref()
                .map(|o| String::from_utf8_lossy(&o.stderr))
                .unwrap_or_default();
            return if ru {
                format!(
                    "Результат пробы не подтверждён. Проверьте центр восстановления и базу {}. {details}",
                    request.database
                )
            } else {
                format!(
                    "Trial outcome unconfirmed. Check Restore Center with {}. {details}",
                    request.database
                )
            };
        }
        if cancelled {
            return String::new();
        }
        if let Some(old) = preview(&request, bytes) {
            self.reviewed = Some((request, old));
            return String::new();
        }
        let data = serde_json::from_slice::<Value>(bytes).unwrap_or_default();
        if request.recorder.is_some()
            && data["preview"] != true
            && let Some(output) = out.as_ref()
        {
            let detail = String::from_utf8_lossy(&output.stderr);
            return if ru {
                format!(
                    "Проверьте PresentMon, права на запись кадров и выбранный процесс. {detail}"
                )
            } else {
                format!("Check PresentMon, capture permissions and the selected app. {detail}")
            };
        }
        let blocked = if request.process.is_some() && data["preview"] != true {
            (
                "Не удалось проверить процесс или EPP. Обновите список в бенчмарке и выберите приложение заново.",
                "Process or EPP unavailable. Refresh the Benchmark list and select the app again.",
            )
        } else if data["preview"] != true {
            (
                "Не удалось прочитать EPP схемы Balanced.",
                "Could not read the Balanced EPP setting.",
            )
        } else if data["balanced_active"] != true {
            (
                "Сначала выберите стандартную схему Balanced.",
                "Activate the standard Balanced plan first.",
            )
        } else if data["ac_power"] != true {
            (
                "Питание от сети не подтверждено.",
                "AC power could not be confirmed.",
            )
        } else if data["original_ac"] == request.target {
            (
                "Уже установлено это значение EPP.",
                "This EPP value is already in use.",
            )
        } else {
            (
                "Не удалось проверить параметры пробы.",
                "Could not verify the trial settings.",
            )
        };
        if ru { blocked.0 } else { blocked.1 }.into()
    }
}

impl Sweep {
    fn launch_trial(&mut self, request: &Request, expected: Option<u8>) -> std::io::Result<()> {
        runner().and_then(|mut cmd| {
            request.configure(&mut cmd, expected);
            self.start(cmd)
        })
    }
    pub(crate) fn simple_start(
        &mut self,
        row: &ProcessRow,
        db: String,
        expected: Option<u8>,
    ) -> std::io::Result<()> {
        let request = Request {
            study_budget: None,
            target: 15,
            seconds: 600,
            database: db,
            recorder: None,
            process: Some((row.pid, row.started, row.name.clone())),
        };
        self.launch_trial(&request, expected)?;
        self.epp.pending = Some((request, expected));
        self.approved = false;
        self.epp.verified = false;
        Ok(())
    }
    pub(crate) fn simple_review(&self) -> Option<u8> {
        self.epp.reviewed.as_ref().map(|(_, old)| *old)
    }
    pub(crate) fn simple_verified(&self) -> bool {
        self.epp.verified
    }
    pub(crate) fn simple_status(&self) -> &str {
        &self.status
    }
    pub(crate) fn simple_stop(&mut self) {
        self.pipe.take();
    }

    pub(super) fn epp_controls(
        &mut self,
        ui: &mut egui::Ui,
        ru: bool,
        db: &str,
        capturing: bool,
        selected: Option<&ProcessRow>,
        recorder: &str,
    ) {
        egui::CollapsingHeader::new(if ru {
            "Balanced · проба настроек процессора"
        } else {
            "Balanced · CPU preference trial"
        })
        .id_salt("balanced-epp")
        .show(ui, |ui| {
            self.epp_form(ui, ru, db, capturing, selected, recorder)
        });
    }

    fn epp_form(
        &mut self,
        ui: &mut egui::Ui,
        ru: bool,
        db: &str,
        capturing: bool,
        selected: Option<&ProcessRow>,
        recorder: &str,
    ) {
        ui.label(if ru{"Только от сети. Чем ниже EPP, тем сильнее приоритет производительности. Возможны рост нагрева и шума. Проба действует на всю систему."}
                else{"AC only. Lower EPP favors performance and may increase heat and fan noise. This trial affects the whole system."});
        let target = ui.add(egui::Slider::new(&mut self.epp.target, 0..=100).text("EPP"));
        ui.checkbox(
            &mut self.epp.measured,
            if ru {
                "Сравнить кадры и задержки через PresentMon"
            } else {
                "Compare frames and latency with PresentMon"
            },
        );
        if self.epp.measured {
            ui.checkbox(
                &mut self.epp.study,
                if ru {
                    "Глубокое исследование EPP"
                } else {
                    "Extended EPP study"
                },
            );
        } else {
            self.epp.study = false;
        }
        if self.epp.study {
            ui.label(if ru {"Подготовьте зацикленную сцену. Одна серия занимает около 9 минут. При улучшении серия повторится. До 30 записей по 30 с и 8 временных изменений с проверкой отката после каждого. CSV сохранятся в winopt-captures."} else {"Prepare a looped scene. Each pass takes about 9 minutes. A gain triggers a second pass. Up to 30 captures of 30 s each and 8 temporary changes with verified restoration after each. CSV files stay in winopt-captures."});
            ui.add(
                egui::Slider::new(&mut self.epp.budget, 0..=10)
                    .suffix("%")
                    .text(if ru {
                        "Допустимая потеря среднего FPS"
                    } else {
                        "Allowed average FPS loss"
                    }),
            );
            ui.small(if ru {"Потеря свыше 1% допускается только при снижении задержки показа. Исходный EPP сохраняется."}else{"Loss above 1% requires improved display latency. The original EPP is restored."});
        } else {
            ui.add(
                egui::Slider::new(&mut self.epp.seconds, 10..=600).text(if ru {
                    "Секунды"
                } else {
                    "Seconds"
                }),
            );
        }
        if !self.epp.measured {
            ui.checkbox(
                &mut self.epp.until_exit,
                if ru {
                    "Вернуть исходный EPP при выходе из выбранного приложения"
                } else {
                    "Restore EPP when the selected app exits"
                },
            );
        }
        if self.epp.measured {
            if !self.epp.study {
                ui.label(if ru{"Два замера по 30 с в одной сцене. Откат сразу после записи или при выходе из приложения. CSV сохранятся в winopt-captures."}else{"Two 30 s captures in one scene. Restores after recording or on app exit. CSV files stay in winopt-captures."});
            }
            if !crate::recorder::available(recorder) || (!self.epp.study && self.epp.seconds < 50) {
                self.epp.clear_review();
                ui.label(if self.epp.study {
                    if ru {
                        "Выберите PresentMon в бенчмарке."
                    } else {
                        "Select PresentMon in Benchmark."
                    }
                } else if ru {
                    "Выберите PresentMon в бенчмарке и таймер от 50 с."
                } else {
                    "Select PresentMon in Benchmark and set a timeout of at least 50 s."
                });
                return;
            }
        }
        let process = if self.epp.until_exit || self.epp.measured {
            let Some(row) = selected.filter(|p| p.pid != 0 && p.started != 0) else {
                self.epp.clear_review();
                ui.label(if ru {
                    "Выберите запущенную игру или программу в бенчмарке."
                } else {
                    "Select a running game or app in Benchmark."
                });
                return;
            };
            ui.label(format!("{} · PID {}", row.name, row.pid));
            Some((row.pid, row.started, row.name.clone()))
        } else {
            None
        };
        let request = Request {
            study_budget: self.epp.study.then_some(self.epp.budget),
            recorder: self.epp.measured.then(|| recorder.to_owned()),
            process,
            target: self.epp.target,
            seconds: self.epp.seconds,
            database: db.into(),
        };
        if target.changed()
            || self
                .epp
                .reviewed
                .as_ref()
                .is_some_and(|(r, _)| r != &request)
        {
            self.epp.clear_review();
        }
        let expected = self.epp.reviewed.as_ref().map(|(_, old)| *old);
        if let Some(old) = expected {
            if let Some(budget) = request.study_budget {
                ui.strong(format!(
                    "EPP {old} → {} → {old} · FPS −{budget}% max",
                    request.target
                ));
            } else {
                ui.strong(format!(
                    "EPP {old} → {} · {} {}",
                    request.target,
                    request.seconds,
                    if ru { "с" } else { "s" }
                ));
            }
            ui.label(if ru{"Автооткат по таймеру, при отмене или смене питания. При сбое откройте центр восстановления."}
                    else{"Restores on timeout, cancellation or power change. Use Restore Center after a crash."});
            ui.small(db);
        }
        let label = match (ru, expected.is_some()) {
            (true, false) => "Проверить без изменений",
            (false, false) => "Preview without changes",
            (true, true) if request.study_budget.is_some() => {
                "Разрешить серию временных изменений EPP"
            }
            (false, true) if request.study_budget.is_some() => {
                "Approve repeated temporary EPP changes"
            }
            (true, true) if request.recorder.is_some() => "Измерить с временным изменением EPP",
            (false, true) if request.recorder.is_some() => "Measure with temporary EPP change",
            (true, true) => "Разрешить временное изменение EPP",
            (false, true) => "Approve temporary EPP change",
        };
        if ui
            .add_enabled(!capturing && !db.is_empty(), egui::Button::new(label))
            .clicked()
        {
            let launch = self.launch_trial(&request, expected);
            match launch {
                Ok(()) => {
                    self.epp.pending = Some((request, expected));
                    self.approved = false;
                }
                Err(e) => self.status = e.to_string(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn request() -> Request {
        Request {
            study_budget: None,
            target: 15,
            seconds: 60,
            database: "test.db".into(),
            recorder: None,
            process: None,
        }
    }
    #[test]
    fn study_arguments_require_explicit_approval_and_omit_the_single_trial_timer() {
        let mut r = request();
        r.study_budget = Some(3);
        r.process = Some((23, 123, "game.exe".into()));
        r.recorder = Some("path with spaces/pm.exe".into());
        let mut preview = std::process::Command::new("winopt-diag");
        r.configure(&mut preview, None);
        let args = preview.get_args().collect::<Vec<_>>();
        assert_eq!(
            args,
            [
                "--cpu-epp-trial",
                "15",
                "--study",
                "--max-fps-loss",
                "3",
                "--until-exit",
                "23",
                "123",
                "game.exe",
                "--measure-presentmon",
                "path with spaces/pm.exe"
            ]
        );
        let mut approved = std::process::Command::new("winopt-diag");
        r.configure(&mut approved, Some(50));
        let full = approved.get_args().collect::<Vec<_>>();
        assert!(full.starts_with(&args));
        assert_eq!(
            full[args.len()..],
            ["--expected-ac", "50", "--approved", "--database", "test.db"]
        );
    }

    #[test]
    fn requires_matching_preview_on_ac() {
        let text = r#"{"preview":true,"measured":false,"balanced_active":true,"ac_power":true,"seconds":60,"original_ac":33,"proposed_ac":15}"#;
        assert_eq!(preview(&request(), text.as_bytes()), Some(33));
        let mut guarded = request();
        guarded.process = Some((21, 80, "game.exe".into()));
        assert_eq!(preview(&guarded, text.as_bytes()), None);
        let mut data: Value = serde_json::from_str(text).unwrap();
        data["until_exit"] = serde_json::json!([21, 80, "game.exe"]);
        assert_eq!(preview(&guarded, data.to_string().as_bytes()), Some(33));
        guarded.recorder = Some("pm.exe".into());
        assert_eq!(preview(&guarded, data.to_string().as_bytes()), None);
        data["measured"] = true.into();
        assert_eq!(preview(&guarded, data.to_string().as_bytes()), Some(33));
        data["until_exit"][1] = serde_json::json!(81);
        assert_eq!(preview(&guarded, data.to_string().as_bytes()), None);
        for change in [
            text.replace("true", "false"),
            text.replace("60", "30"),
            text.replace("33", "15"),
            text.replace("15", "12"),
            text.replace("33", "101"),
        ] {
            assert_eq!(preview(&request(), change.as_bytes()), None);
        }
    }
    #[test]
    fn verifies_both_runner_messages_before_reporting_restore() {
        let text = r#"{"trial":"a","measured":false,"applied_ac":15,"seconds":60}
{"trial":"a","restored_ac_epp":33,"reason":"cancelled"}"#;
        assert_eq!(
            restored(&request(), 33, text.as_bytes()).unwrap()["reason"],
            "cancelled"
        );
        assert!(restored(&request(), 32, text.as_bytes()).is_none());
        assert!(
            restored(
                &request(),
                33,
                text.replacen("\"a\"", "\"b\"", 1).as_bytes()
            )
            .is_none()
        );
        assert!(restored(&request(), 33, b"").is_none());
    }
}
