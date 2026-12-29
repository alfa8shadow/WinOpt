use super::{Diagnostics, egui};
use winopt_telemetry::activity::Comparison;

impl Diagnostics {
    pub(super) fn baseline_controls(&mut self, ui: &mut egui::Ui, ru: bool) {
        if self.baseline.is_some() {
            ui.small(if ru {
                "Исходный замер хранится в памяти. Начните сравнение и переключитесь в игру."
            } else {
                "Baseline held in memory. Start comparison and switch to your game."
            });
            if ui
                .button(if ru {
                    "Убрать исходный замер"
                } else {
                    "Clear baseline"
                })
                .clicked()
            {
                self.baseline = None;
                self.comparison = None;
            }
        } else if self.activity.is_some() {
            if ui
                .button(if ru {
                    "Взять замер за исходный"
                } else {
                    "Use measurement as baseline"
                })
                .clicked()
            {
                self.baseline = self.activity.take();
                self.comparison = None;
            }
        } else {
            ui.small(if ru {
                "Чтобы сравнить простой и игру, сначала измерьте нагрузку в простое."
            } else {
                "To compare idle and game load, measure idle activity first."
            });
        }
    }
}

pub(super) fn show(ui: &mut egui::Ui, report: &Comparison, ru: bool) {
    ui.separator();
    ui.strong(if ru {
        "Изменение относительно исходного замера"
    } else {
        "Change from baseline"
    });
    let unit = if ru { "п.п." } else { "pp" };
    let core = if ru {
        "загруженное ядро"
    } else {
        "busiest core"
    };
    let ram = if ru {
        "минимум доступной памяти"
    } else {
        "minimum available RAM"
    };
    ui.label(format!(
        "CPU {:+.1} {unit} · {core} {:+.1} {unit} · {ram} {:+.0} MiB",
        report.cpu_delta_pp,
        report.busiest_core_delta_pp,
        report.min_available_delta_bytes as f64 / 1048576.
    ));
    let same = report.matched.len();
    let before = report.unmatched_baseline;
    let now = report.unmatched_current;
    ui.small(if ru{format!("Сопоставлено процессов · {same}. Без пары в исходном замере · {before}, в текущем · {now}.")}else{format!("Matched processes · {same}. Unmatched in baseline · {before}, now · {now}.")});
    if same == 0 {
        return;
    }
    ui.small(if ru{"Сравниваются только те же запуски программ. Рост нагрузки сам по себе не доказывает причину фризов."}else{"Only matching process instances are compared. Higher load alone does not establish a cause of stutter."});
    egui::ScrollArea::horizontal()
        .id_salt("activity-delta-scroll")
        .show(ui, |ui| {
            egui::Grid::new("activity-delta")
                .striped(true)
                .show(ui, |ui| {
                    for col in [
                        if ru { "Процесс" } else { "Process" },
                        "PID",
                        &format!("Δ CPU · {unit}"),
                        "Δ RAM max · MiB",
                        "Δ I/O · MiB/s",
                    ] {
                        ui.strong(col);
                    }
                    ui.end_row();
                    for p in report
                        .matched
                        .iter()
                        .filter(|p| {
                            p.cpu_delta_pp.abs() >= 0.05
                                || p.peak_ram_delta_bytes.abs() >= 524288
                                || p.io_delta_bytes_s.abs() >= 5242.88
                        })
                        .take(10)
                    {
                        ui.label(&p.name);
                        ui.label(p.pid.to_string());
                        ui.label(format!("{:+.1}", p.cpu_delta_pp));
                        ui.label(format!("{:+.0}", p.peak_ram_delta_bytes as f64 / 1048576.));
                        ui.label(format!("{:+.2}", p.io_delta_bytes_s / 1048576.));
                        ui.end_row();
                    }
                });
        });
    ui.separator();
}
