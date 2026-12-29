use super::{Output, ProcessRow, Sweep, egui, runner};
use serde_json::Value;

#[derive(Clone, PartialEq, Eq)]
struct Request {
    target: u8,
    seconds: u64,
    database: String,
    process: Option<(u32, u64, String)>,
}

pub(super) struct Panel {
    target: u8,
    seconds: u64,
    until_exit: bool,
    reviewed: Option<(Request, u8)>,
    pending: Option<(Request, Option<u8>)>,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            target: 15,
            seconds: 60,
            until_exit: false,
            reviewed: None,
            pending: None,
        }
    }
}

fn preview(request: &Request, bytes: &[u8]) -> Option<u8> {
    let data: Value = serde_json::from_slice(bytes).ok()?;
    let old = data["original_ac"].as_u64()?;
    (data["preview"] == true
        && data["until_exit"] == serde_json::json!(request.process)
        && data["balanced_active"] == true
        && data["ac_power"] == true
        && data["seconds"] == request.seconds
        && data["proposed_ac"] == request.target
        && old <= 100
        && old != u64::from(request.target))
    .then_some(old as u8)
}

fn restored(request: &Request, old: u8, bytes: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(bytes).ok()?;
    let mut lines = text.lines();
    let applied: Value = serde_json::from_str(lines.next()?).ok()?;
    let end: Value = serde_json::from_str(lines.next()?).ok()?;
    let id = applied["trial"].as_str()?;
    if id.is_empty()
        || lines.next().is_some()
        || end["trial"] != id
        || applied["until_exit"] != serde_json::json!(request.process)
        || applied["applied_ac"] != request.target
        || applied["seconds"] != request.seconds
        || end["restored_ac_epp"] != old
    {
        return None;
    }
    Some(end["reason"].as_str()?.to_owned())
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
            if let Some(reason) = restored(&request, old, bytes) {
                let label = match (ru, reason.as_str()) {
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
    pub(super) fn epp_controls(
        &mut self,
        ui: &mut egui::Ui,
        ru: bool,
        db: &str,
        capturing: bool,
        selected: Option<&ProcessRow>,
    ) {
        egui::CollapsingHeader::new(if ru {
            "Balanced · проба настроек процессора"
        } else {
            "Balanced · CPU preference trial"
        })
        .id_salt("balanced-epp")
        .show(ui, |ui| self.epp_form(ui, ru, db, capturing, selected));
    }

    fn epp_form(
        &mut self,
        ui: &mut egui::Ui,
        ru: bool,
        db: &str,
        capturing: bool,
        selected: Option<&ProcessRow>,
    ) {
        ui.label(if ru{"Только от сети. Чем ниже EPP, тем сильнее приоритет производительности. Возможны рост нагрева и шума. Проба действует на всю систему."}
                else{"AC only. Lower EPP favors performance and may increase heat and fan noise. This trial affects the whole system."});
        let target = ui.add(egui::Slider::new(&mut self.epp.target, 0..=100).text("EPP"));
        let duration = ui.add(
            egui::Slider::new(&mut self.epp.seconds, 10..=600).text(if ru {
                "Секунды"
            } else {
                "Seconds"
            }),
        );
        ui.checkbox(
            &mut self.epp.until_exit,
            if ru {
                "Вернуть исходный EPP при выходе из выбранного приложения"
            } else {
                "Restore EPP when the selected app exits"
            },
        );
        let process = if self.epp.until_exit {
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
            process,
            target: self.epp.target,
            seconds: self.epp.seconds,
            database: db.into(),
        };
        if target.changed()
            || duration.changed()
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
            ui.strong(format!(
                "EPP {old} → {} · {} {}",
                request.target,
                request.seconds,
                if ru { "с" } else { "s" }
            ));
            ui.label(if ru{"Автооткат по таймеру, при отмене или смене питания. При сбое откройте центр восстановления."}
                    else{"Restores on timeout, cancellation or power change. Use Restore Center after a crash."});
            ui.small(db);
        }
        let label = match (ru, expected.is_some()) {
            (true, false) => "Проверить без изменений",
            (false, false) => "Preview without changes",
            (true, true) => "Разрешить временное изменение EPP",
            (false, true) => "Approve temporary EPP change",
        };
        if ui
            .add_enabled(!capturing && !db.is_empty(), egui::Button::new(label))
            .clicked()
        {
            let launch = runner().and_then(|mut cmd| {
                cmd.arg("--cpu-epp-trial")
                    .arg(request.target.to_string())
                    .arg("--seconds")
                    .arg(request.seconds.to_string());
                if let Some((pid, start, name)) = &request.process {
                    cmd.arg("--until-exit")
                        .arg(pid.to_string())
                        .arg(start.to_string())
                        .arg(name);
                }
                if let Some(old) = expected {
                    cmd.arg("--expected-ac")
                        .arg(old.to_string())
                        .arg("--approved")
                        .arg("--database")
                        .arg(db);
                }
                self.start(cmd)
            });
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
            target: 15,
            seconds: 60,
            database: "test.db".into(),
            process: None,
        }
    }
    #[test]
    fn requires_matching_preview_on_ac() {
        let text = r#"{"preview":true,"balanced_active":true,"ac_power":true,"seconds":60,"original_ac":33,"proposed_ac":15}"#;
        assert_eq!(preview(&request(), text.as_bytes()), Some(33));
        let mut guarded = request();
        guarded.process = Some((21, 80, "game.exe".into()));
        assert_eq!(preview(&guarded, text.as_bytes()), None);
        let mut data: Value = serde_json::from_str(text).unwrap();
        data["until_exit"] = serde_json::json!([21, 80, "game.exe"]);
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
        let text = r#"{"trial":"a","applied_ac":15,"seconds":60}
{"trial":"a","restored_ac_epp":33,"reason":"cancelled"}"#;
        assert_eq!(
            restored(&request(), 33, text.as_bytes()).as_deref(),
            Some("cancelled")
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
