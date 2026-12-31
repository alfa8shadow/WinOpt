//! Dashboard presentation over the existing sampled data, never synthetic values.
use super::{GpuProbeResult, Section, TextKey, WinOptApp, bytes_to_gib, industrial};
use eframe::egui;
use industrial::{Icon, Palette};

impl WinOptApp {
    pub(super) fn dashboard(&mut self, ui: &mut egui::Ui) {
        self.heading(
            ui,
            self.localizer.text(TextKey::Dashboard),
            self.localizer.text(TextKey::DashboardDescription),
        );
        if self.monitoring.paused() {
            industrial::secondary(
                ui,
                self.tr("Мониторинг приостановлен", "Monitoring paused"),
            );
        }

        if ui.available_width() >= 700.0 {
            ui.columns(3, |columns| {
                self.cpu_metric(&mut columns[0]);
                self.memory_metric(&mut columns[1]);
                self.gpu_metric(&mut columns[2]);
            });
        } else {
            self.cpu_metric(ui);
            self.memory_metric(ui);
            self.gpu_metric(ui);
        }
        ui.add_space(4.0);
        if ui.available_width() >= 760.0 {
            let width = ui.available_width() - ui.spacing().item_spacing.x;
            let chart_width = width * 0.66;
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(
                    egui::vec2(chart_width, 0.0),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_max_width(chart_width);
                        self.cpu_chart_card(ui);
                    },
                );
                ui.allocate_ui_with_layout(
                    egui::vec2(width - chart_width, 0.0),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_max_width(width - chart_width);
                        self.memory_detail(ui);
                        self.gpu_detail(ui);
                    },
                );
            });
        } else {
            self.cpu_chart_card(ui);
            self.memory_detail(ui);
            self.gpu_detail(ui);
        }

        industrial::card(ui, |ui| {
            industrial::metric_header(
                ui,
                Icon::Optimizer,
                self.localizer.text(TextKey::PowerPlan),
            );
            let name = self.power_status.as_ref().and_then(|power| {
                power.active_guid.as_ref().map(|active_guid| {
                    power
                        .plans
                        .iter()
                        .find(|plan| plan.guid.eq_ignore_ascii_case(active_guid))
                        .map(|plan| plan.name.as_str())
                        .unwrap_or(active_guid)
                })
            });
            ui.strong(name.unwrap_or(self.localizer.text(TextKey::Unknown)));
            ui.horizontal_wrapped(|ui| {
                if ui
                    .button(self.tr("Измерить нагрузку и сеть", "Measure activity and network"))
                    .clicked()
                {
                    self.selected_section = Section::Latency;
                }
                if ui
                    .button(self.tr("Проанализировать игру", "Analyze game"))
                    .clicked()
                {
                    self.selected_section = Section::Benchmark;
                }
                if ui
                    .button(self.tr("Подобрать схему питания", "Compare power plans"))
                    .clicked()
                {
                    self.selected_section = Section::Optimizer;
                }
            });
        });
    }

    fn cpu_chart_card(&self, ui: &mut egui::Ui) {
        industrial::card(ui, |ui| {
            industrial::metric_header(
                ui,
                Icon::Latency,
                self.tr("Нагрузка процессора", "CPU utilization"),
            );
            self.cpu_plot(ui);
        });
    }

    fn cpu_metric(&self, ui: &mut egui::Ui) {
        industrial::card(ui, |ui| {
            ui.set_min_height(132.0);
            industrial::metric_header(ui, Icon::Cpu, self.localizer.text(TextKey::Cpu));
            if let Some(Ok(sample)) = self.latest().map(|reading| &reading.telemetry) {
                industrial::metric_value(ui, &format!("{:.1}%", sample.cpu.usage_percent));
                industrial::secondary(
                    ui,
                    format!(
                        "{}: {}",
                        self.tr("Логические процессоры", "Logical processors"),
                        sample.cpu.logical_processors
                    ),
                );
            } else {
                industrial::metric_value(ui, "—");
                industrial::secondary(ui, self.localizer.text(TextKey::WaitingForCpuMemory));
            }
            let values: Vec<_> = self
                .readings
                .iter()
                .map(|reading| {
                    reading
                        .telemetry
                        .as_ref()
                        .ok()
                        .map(|sample| sample.cpu.usage_percent)
                })
                .collect();
            industrial::sparkline(ui, &values);
        });
    }

    fn memory_metric(&self, ui: &mut egui::Ui) {
        industrial::card(ui, |ui| {
            ui.set_min_height(132.0);
            industrial::metric_header(ui, Icon::Memory, self.localizer.text(TextKey::Memory));
            if let Some(Ok(sample)) = self.latest().map(|reading| &reading.telemetry) {
                industrial::metric_value(ui, &format!("{:.1}%", sample.memory.usage_percent));
                industrial::secondary(
                    ui,
                    format!(
                        "{:.1} / {:.1} GiB",
                        bytes_to_gib(sample.memory.used_bytes),
                        bytes_to_gib(sample.memory.total_bytes),
                    ),
                );
            } else {
                industrial::metric_value(ui, "—");
                industrial::secondary(ui, self.localizer.text(TextKey::Unknown));
            }
            let values: Vec<_> = self
                .readings
                .iter()
                .map(|reading| {
                    reading
                        .telemetry
                        .as_ref()
                        .ok()
                        .map(|sample| sample.memory.usage_percent)
                })
                .collect();
            industrial::sparkline(ui, &values);
        });
    }

    fn gpu_metric(&self, ui: &mut egui::Ui) {
        industrial::card(ui, |ui| {
            ui.set_min_height(132.0);
            industrial::metric_header(ui, Icon::Gpu, self.localizer.text(TextKey::Gpu));
            if !self.prefs.live_gpu {
                industrial::metric_value(ui, "—");
                industrial::secondary(
                    ui,
                    self.tr("Датчики GPU отключены", "GPU sensors disabled"),
                );
                return;
            }
            match self.latest().and_then(|reading| reading.gpu.as_ref()) {
                Some(GpuProbeResult::Available(adapters)) => {
                    if let Some(gpu) = adapters.first() {
                        let value = gpu
                            .utilization_percent
                            .map_or_else(|| "—".to_owned(), |value| format!("{value}%"));
                        industrial::metric_value(ui, &value);
                        industrial::secondary(ui, &gpu.name);
                        if adapters.len() > 1 {
                            industrial::secondary(
                                ui,
                                format!(
                                    "{}: {}",
                                    self.tr("Обнаружено видеокарт", "GPU adapters detected"),
                                    adapters.len()
                                ),
                            );
                        }
                        let values: Vec<_> = self
                            .readings
                            .iter()
                            .map(|reading| match &reading.gpu {
                                Some(GpuProbeResult::Available(adapters)) => adapters
                                    .first()
                                    .filter(|adapter| adapter.name == gpu.name)
                                    .and_then(|adapter| adapter.utilization_percent)
                                    .map(|value| value as f32),
                                _ => None,
                            })
                            .collect();
                        industrial::sparkline(ui, &values);
                    } else {
                        industrial::metric_value(ui, "—");
                        industrial::secondary(ui, self.localizer.text(TextKey::Unknown));
                    }
                }
                Some(GpuProbeResult::Unavailable { reason })
                | Some(GpuProbeResult::Unsupported { reason }) => {
                    industrial::metric_value(ui, "—");
                    industrial::secondary(ui, self.localizer.text(TextKey::MissingComponent));
                    ui.label(reason);
                }
                None => {
                    industrial::metric_value(ui, "—");
                    industrial::secondary(ui, self.localizer.text(TextKey::WaitingForCpuMemory));
                }
            }
        });
    }

    fn memory_detail(&self, ui: &mut egui::Ui) {
        industrial::card(ui, |ui| {
            industrial::metric_header(
                ui,
                Icon::Memory,
                self.localizer.text(TextKey::MemoryInUse),
            );
            if let Some(Ok(sample)) = self.latest().map(|reading| &reading.telemetry) {
                ui.add(
                    egui::ProgressBar::new(sample.memory.usage_percent / 100.0)
                        .fill(Palette::for_ui(ui).healthy)
                        .show_percentage(),
                );
                industrial::secondary(
                    ui,
                    format!(
                        "{}: {:.1} GiB",
                        self.localizer.text(TextKey::MemoryAvailable),
                        bytes_to_gib(sample.memory.available_bytes)
                    ),
                );
            } else {
                industrial::secondary(ui, self.localizer.text(TextKey::Unknown));
            }
        });
    }

    fn gpu_detail(&self, ui: &mut egui::Ui) {
        industrial::card(ui, |ui| {
            industrial::metric_header(
                ui,
                Icon::Gpu,
                self.tr("Температура GPU", "GPU temperature"),
            );
            let gpu = if self.prefs.live_gpu {
                match self.latest().and_then(|reading| reading.gpu.as_ref()) {
                    Some(GpuProbeResult::Available(adapters)) => adapters.first(),
                    _ => None,
                }
            } else {
                None
            };
            let temperature = gpu.and_then(|gpu| gpu.temperature_celsius);
            industrial::metric_value(
                ui,
                &temperature.map_or_else(|| "—".to_owned(), |value| format!("{value} °C")),
            );
            if let Some(memory) = gpu.and_then(|gpu| gpu.memory.as_ref())
                && let Some(used) = memory.used_bytes
            {
                industrial::secondary(
                    ui,
                    format!(
                        "VRAM: {:.1} / {:.1} GiB",
                        bytes_to_gib(used),
                        bytes_to_gib(memory.total_bytes)
                    ),
                );
            }
        });
    }
}
