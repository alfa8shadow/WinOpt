//! Fixed, read-only diagnostic commands. Paths are individual arguments.
use super::{WinOptApp, egui, sweep};
mod device;

#[derive(Default)]
pub(super) struct Reports {
    device: Option<serde_json::Value>,
    choice: usize,
    first: String,
    second: String,
    output: String,
}
const REPORTS: &[(&str, &str, &str)] = &[
    ("--json", "Сведения о системе", "System inventory"),
    (
        "--presentmon-status",
        "Проверить PresentMon",
        "Check PresentMon",
    ),
    (
        "--compare-workload",
        "Сравнить рабочую нагрузку",
        "Compare workload",
    ),
    (
        "--compare-activity",
        "Сравнить два отчёта активности",
        "Compare activity files",
    ),
    (
        "--profile-detect",
        "Найти активные профили в папке",
        "Match profiles in a folder",
    ),
    ("--profiles", "Встроенные профили", "Built-in profiles"),
    ("--candidates", "Доступные изменения", "Available changes"),
    (
        "--automatic-status",
        "Условия автооптимизации",
        "Automatic selection status",
    ),
    ("--knowledge", "База знаний", "Knowledge base"),
    ("--processes", "Процессы", "Processes"),
    ("--power-status", "Схемы питания", "Power plans"),
    ("--help", "Справка по всем командам", "All commands"),
];

impl WinOptApp {
    pub(super) fn reports(&mut self, ui: &mut egui::Ui, ru: bool) {
        let label = |index: usize| {
            if ru {
                REPORTS[index].1
            } else {
                REPORTS[index].2
            }
        };
        egui::CollapsingHeader::new(self.tr("Отчёты и инструменты", "Reports and tools")).show(
            ui,
            |ui| {
                let form = &mut self.reports;
                egui::ComboBox::from_id_salt("report")
                    .selected_text(label(form.choice))
                    .show_ui(ui, |ui| {
                        for index in 0..REPORTS.len() {
                            if ui
                                .selectable_value(&mut form.choice, index, label(index))
                                .changed()
                            {
                                form.output.clear();
                                form.first.clear();
                                form.second.clear();
                            }
                        }
                    });
                let command = REPORTS[form.choice].0;
                let mut args = vec![command.to_owned()];
                let mut valid = true;
                let mut field = |name: &str, value: &mut String| {
                    if super::design::field(ui, name, value) {
                        form.output.clear();
                    }
                    valid &= !value.trim().is_empty();
                    args.push(value.trim().to_owned());
                };
                match command {
                    "--compare-workload" => field(
                        if ru {
                            "Метрики JSON"
                        } else {
                            "Metrics JSON"
                        },
                        &mut form.first,
                    ),
                    "--profile-detect" => field(
                        if ru {
                            "Папка профилей"
                        } else {
                            "Profile directory"
                        },
                        &mut form.first,
                    ),
                    "--compare-activity" => {
                        field(
                            if ru { "До · JSON" } else { "Before · JSON" },
                            &mut form.first,
                        );
                        field(
                            if ru {
                                "После · JSON"
                            } else {
                                "After · JSON"
                            },
                            &mut form.second,
                        );
                    }
                    "--presentmon-status" => {
                        ui.label(self.presentmon_executable.trim());
                        args.extend([
                            "--executable".into(),
                            self.presentmon_executable.trim().to_owned(),
                        ]);
                    }
                    _ => {}
                }
                let run = ui
                    .add_enabled(
                        valid && !self.capture_running && !self.busy(),
                        egui::Button::new(if ru {
                            "Получить отчёт"
                        } else {
                            "Run report"
                        }),
                    )
                    .clicked();
                if !self.reports.output.is_empty() {
                    if ui
                        .button(if ru {
                            "Копировать отчёт"
                        } else {
                            "Copy report"
                        })
                        .clicked()
                    {
                        ui.ctx().copy_text(self.reports.output.clone());
                    }
                    egui::ScrollArea::both().max_height(280.).show(ui, |ui| {
                        ui.monospace(&self.reports.output);
                    });
                }
                if run {
                    self.work(
                        move || match sweep::runner().and_then(|mut cmd| cmd.args(args).output()) {
                            Ok(out) => String::from_utf8_lossy(if out.status.success() {
                                &out.stdout
                            } else {
                                &out.stderr
                            })
                            .into_owned(),
                            Err(e) => e.to_string(),
                        },
                        |app, text| app.reports.output = text,
                    );
                }
            },
        );
    }
}
