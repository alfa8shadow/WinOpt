use crate::{WinOptApp, design, egui};
use serde_json::Value;

fn advice(code: &str, ru: bool) -> &'static str {
    let (r, e) = match code {
        "no_ac" => (
            "Питание от сети не обнаружено. Для проверки профилей подключите зарядное устройство.",
            "No external power detected. Connect the charger before testing profiles.",
        ),
        "weak_supply" => (
            "По данным Windows, мощности источника питания недостаточно. Проверьте адаптер и кабель.",
            "Windows reports insufficient external power. Check your adapter and cable.",
        ),
        "changed" => (
            "Во время проверки изменились условия питания. Повторите замер после стабилизации.",
            "Power conditions changed during the check. Wait for steady power and try again.",
        ),
        "discharging_on_ac" => (
            "Аккумулятор разряжается даже при подключённом питании. Проверьте адаптер и повторите замер.",
            "Battery discharging on external power. Check your adapter and repeat the test.",
        ),
        "other_plan" => (
            "Для профилей процессора нужна схема «Сбалансированная». Текущая схема сохранена.",
            "CPU profiles require the Balanced plan. Your current plan is unchanged.",
        ),
        "saver_on" => (
            "Windows экономит энергию. Для сравнения повторяйте замеры при одном и том же режиме питания.",
            "Energy saver is active. Compare runs using the same power mode.",
        ),
        "ac_balanced" => (
            "Питание от сети и схема «Сбалансированная» подтверждены. Перед применением WinOpt проверит условия ещё раз.",
            "External power and the Balanced plan are confirmed. WinOpt checks again before applying a profile.",
        ),
        _ => (
            "Не удалось подтвердить условия питания. Проверьте подключение и доступность схемы питания Windows.",
            "Power conditions could not be verified. Check the power connection and Windows power plan.",
        ),
    };
    if ru { r } else { e }
}

fn display(ui: &mut egui::Ui, v: &Value, ru: bool) {
    let tr = |r, e| if ru { r } else { e };
    let missing = tr("Нет данных", "Unavailable");
    let supply = match v["external_supply"].as_str() {
        Some("adequate") => tr("От сети", "External"),
        Some("inadequate") => tr("Недостаточная мощность", "Insufficient power"),
        Some("absent") => tr("Сеть не подключена", "Disconnected"),
        _ => missing,
    };
    let battery = match v["battery"].as_str() {
        Some("charging") => tr("Заряжается", "Charging"),
        Some("discharging") => tr("Разряжается", "Discharging"),
        Some("idle") => tr("Без зарядки", "Idle"),
        Some("absent") => tr("Нет батареи", "Not present"),
        _ => missing,
    };
    let charge = v["charge_percent"]
        .as_u64()
        .map_or_else(|| battery.to_owned(), |n| format!("{n}% · {battery}"));
    design::row(ui, tr("Питание", "Power source"), supply);
    design::row(ui, tr("Аккумулятор", "Battery"), charge);
    let flag = |key: &str| match v[key].as_bool() {
        Some(true) => tr("Да", "Yes"),
        Some(false) => tr("Нет", "No"),
        None => missing,
    };
    design::row(
        ui,
        tr("Экономия энергии Windows", "Windows energy saver"),
        flag("energy_saver"),
    );
    design::row(
        ui,
        tr("Сбалансированная схема", "Balanced plan"),
        flag("balanced_active"),
    );
    if v["balanced_active"] == true {
        let value = |key: &str| {
            v[key]
                .as_u64()
                .map_or_else(|| missing.to_string(), |n| n.to_string())
        };
        if v["class1_required"] == true {
            design::row(
                ui,
                tr(
                    "EPP от сети · класс 0 / класс 1",
                    "AC EPP · class 0 / class 1",
                ),
                format!(
                    "{} / {}",
                    value("balanced_ac_epp"),
                    value("balanced_ac_epp1")
                ),
            );
        } else {
            design::row(ui, tr("EPP от сети", "AC EPP"), value("balanced_ac_epp"));
        }
    }
    let cpu = v["cpu_percent"]
        .as_f64()
        .map_or_else(|| missing.to_owned(), |n| format!("{n:.1}%"));
    design::row(ui, tr("Загрузка процессора", "CPU usage"), cpu);
    let topology = &v["cpu_topology"];
    let arch = topology["architecture"].as_str().unwrap_or(missing);
    let t = &v["cpu_sets"];
    let cores = t
        .get("cores")
        .unwrap_or(&topology["physical_cores"])
        .as_u64()
        .map_or_else(|| "—".into(), |n| n.to_string());
    let threads = t
        .get("threads")
        .unwrap_or(&v["logical_processors"])
        .as_u64()
        .map_or_else(|| "—".into(), |n| n.to_string());
    design::row(
        ui,
        tr(
            "Архитектура · ядра / потоки",
            "Architecture · cores / threads",
        ),
        format!("{arch} · {cores} / {threads}"),
    );
    if let Some(classes) = t["classes"].as_array() {
        design::row(
            ui,
            tr("Ядра с SMT / группы CPU", "SMT cores / CPU groups"),
            format!("{} / {}", t["smt_cores"], t["groups"]),
        );
        let list = classes
            .iter()
            .map(|c| format!("{} × {}", c[0], c[1]))
            .collect::<Vec<_>>()
            .join(" · ");
        design::row(
            ui,
            tr("Класс Windows × ядра", "Windows class × cores"),
            list,
        );
        if classes.len() > 1 {
            ui.label(tr("Чем выше класс, тем производительнее ядра по оценке Windows. Распределением потоков управляет Windows.","Higher classes favor performance. Windows handles thread placement."));
        }
    } else {
        design::row(ui, "CPU Sets", missing);
    }
    if let Some(n) = v["balanced_ac_boost"].as_u64() {
        design::row(
            ui,
            tr("Сбалансированная · Boost от сети", "Balanced · AC Boost"),
            n.to_string(),
        );
    }
    if t.is_null()
        && let Some(smt) = topology["smt_observed"].as_bool()
    {
        design::row(
            ui,
            "SMT / Hyper-Threading",
            if smt {
                tr("Обнаружено", "Detected")
            } else {
                tr("Не обнаружено", "Not detected")
            },
        );
    }
    if topology["intel_hybrid"] == true {
        ui.small(tr("Гибридный процессор Intel.", "Intel hybrid processor."));
    }
    if let (Some(a), Some(t)) = (v["available_bytes"].as_f64(), v["ram_bytes"].as_f64()) {
        let unit = tr("ГиБ", "GiB");
        design::row(
            ui,
            tr("Доступно памяти", "Available RAM"),
            format!("{:.1} / {:.1} {unit}", a / 1073741824., t / 1073741824.),
        );
        if a <= 0.1 * t {
            ui.label(tr(
                "Доступно не более 10% памяти. Проверьте расход памяти приложениями под нагрузкой.",
                "At most 10% of memory is available. Check app memory usage under load.",
            ));
        }
    }
    ui.label(advice(v["power_check"].as_str().unwrap_or_default(), ru));
}

impl WinOptApp {
    pub(crate) fn device_check(&mut self, ui: &mut egui::Ui, ru: bool) {
        let tr = |r, e| if ru { r } else { e };
        let enabled = !self.busy()
            && self.pending.is_none()
            && !self.capture_running
            && self.confirm.is_none();
        let mut run = false;
        ui.horizontal_wrapped(|ui| {
            ui.heading(tr("Питание и нагрузка", "Power and load"));
            let label = if self.reports.device.is_some() {
                tr("Проверить ещё раз", "Check again")
            } else {
                tr("Проверить компьютер", "Check computer")
            };
            run = ui.add_enabled(enabled, egui::Button::new(label)).clicked();
        });
        design::muted(
            ui,
            tr(
                "Разовый замер питания, процессора и памяти. Настройки не изменятся.",
                "One-time power, CPU and RAM check. No settings are changed.",
            ),
        );
        if run {
            self.reports.device = None;
            self.work(
                || winopt_diag::device::check().map_err(|e| e.to_string()),
                |app, result| match result {
                    Ok(v) => app.reports.device = Some(v),
                    Err(e) => app.task_error = Some(e),
                },
            );
        }
        let mut close = false;
        if let Some(data) = &self.reports.device {
            display(ui, data, ru);
            ui.horizontal_wrapped(|ui| {
                if ui
                    .button(tr("Копировать результат", "Copy result"))
                    .on_hover_text(tr(
                        "Только показатели этой проверки, без путей и списка программ.",
                        "Only this check's readings, without paths or app names.",
                    ))
                    .clicked()
                {
                    ui.ctx().copy_text(format!("{data:#}"));
                }
                close = ui.button(tr("Скрыть", "Dismiss")).clicked();
            });
        }
        if close {
            self.reports.device = None;
        }
        ui.separator();
    }
}
