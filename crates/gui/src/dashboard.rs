use super::{GpuProbeResult, Section, TelemetryReading, WinOptApp, bytes_to_gib, design::*};
use eframe::egui::*;
use winopt_gpu::GpuSample;

fn chart_height(ui: &Ui) -> f32 {
    (ui.ctx().screen_rect().height() - 706.).clamp(124., 180.)
}
fn adapter(s: &TelemetryReading, i: usize) -> Option<&GpuSample> {
    match s.gpu.as_ref()? {
        GpuProbeResult::Available(list) => list.get(i),
        _ => None,
    }
}
fn percent(v: Option<f32>) -> String {
    v.map_or_else(|| "—".into(), |v| format!("{v:.1}%"))
}
fn gib(v: Option<u64>) -> String {
    v.map_or_else(|| "—".into(), |v| format!("{:.2} GiB", bytes_to_gib(v)))
}
fn title(ui: &mut Ui, section: Section, label: &str, color: Color32) {
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(16., 16.), Sense::hover());
        section.paint(ui, r.min, color);
        ui.label(RichText::new(label).size(17.).color(colors(ui).ink));
    });
}
fn reading(ui: &mut Ui, model: &str, load: Option<f32>, color: Color32) {
    ui.add(Label::new(RichText::new(model).color(colors(ui).muted)).truncate())
        .on_hover_text(model);
    ui.label(
        RichText::new(percent(load))
            .monospace()
            .size(30.)
            .color(color),
    );
}
fn threads(ui: &mut Ui, values: &[f32], count: usize) {
    let (r, response) = ui.allocate_exact_size(vec2(ui.available_width(), 30.), Sense::hover());
    let p = colors(ui);
    let n = count.max(1);
    let w = r.width() / n as f32;
    for i in 0..count {
        let left = r.left() + w * i as f32;
        let right = left + (w * 0.78).min(30.);
        let base = Rect::from_min_max(pos2(left, r.top()), pos2(right, r.bottom()));
        ui.painter().rect_filled(base, 2., p.control);
        if let Some(v) = values.get(i).filter(|v| **v > 0.) {
            ui.painter().rect_filled(
                Rect::from_min_max(
                    pos2(left, r.bottom() - r.height() * (*v / 100.).min(1.)),
                    base.max,
                ),
                2.,
                p.accent,
            );
        }
    }
    if let Some(h) = response.hover_pos() {
        let i = ((h.x - r.left()) / w) as usize;
        if let Some(v) = values.get(i) {
            response.on_hover_text(format!("CPU {i:02}   {v:.1}%"));
        }
    }
}
impl WinOptApp {
    fn sample(&self) -> Option<&winopt_telemetry::TelemetrySample> {
        self.latest()?.telemetry.as_ref().ok()
    }
    pub(super) fn empty(&self) -> &'static str {
        if self.monitoring.paused() {
            self.tr("Мониторинг приостановлен", "Monitoring paused")
        } else {
            self.tr("Ожидание данных…", "Waiting for data…")
        }
    }
    fn processor(&self, ui: &mut Ui, detail: bool) {
        let color = colors(ui).accent;
        let cpu = self.sample().map(|s| &s.cpu);
        title(ui, Section::Cpu, self.tr("Процессор", "Processor"), color);
        reading(
            ui,
            &self.hardware.cpu.name,
            cpu.map(|c| c.usage_percent),
            color,
        );
        self.chart(ui, if detail { 190. } else { 122. }, color, |s| {
            Some(s.telemetry.as_ref().ok()?.cpu.usage_percent)
        });
        let count = cpu.map_or(self.hardware.cpu.logical_processors, |c| {
            c.logical_processors
        });
        let cores = self
            .hardware
            .cpu
            .physical_cores
            .map_or_else(|| "—".into(), |n| n.to_string());
        row(
            ui,
            self.tr("Ядра / потоки", "Cores / threads"),
            format!("{cores} / {count}"),
        );
        let freq = self
            .latest()
            .and_then(|s| s.frequency)
            .map_or_else(|| "—".into(), |mhz| format!("{mhz} MHz"));
        row(ui, self.tr("Частота CPU 0", "CPU 0 clock"), freq);
        let values = cpu.map_or(&[][..], |c| c.per_core_usage_percent.as_slice());
        threads(ui, values, count);
        if self.readings.len() >= 4
            && self.readings.iter().rev().take(4).all(|s| {
                s.telemetry.as_ref().is_ok_and(|t| {
                    t.cpu.usage_percent == 0.
                        && t.cpu.per_core_usage_percent.iter().all(|v| *v == 0.)
                })
            })
        {
            ui.colored_label(ui.visuals().warn_fg_color,self.tr("Счётчики CPU возвращают только нули","CPU counters report only zeros")).on_hover_text(self.tr("Проверьте доступность счётчиков производительности Windows. Значения показаны как получены.","Check Windows performance counter availability. Readings are shown as reported."));
        }
        if detail {
            muted(
                ui,
                self.tr(
                    "Температура и мощность CPU недоступны в текущем источнике.",
                    "This source does not report CPU temperature or power.",
                ),
            );
            let cols = (ui.available_width() / 165.).floor().clamp(1., 5.) as usize;
            for chunk in values.chunks(cols).enumerate() {
                ui.columns(cols, |columns| {
                    for (j, &v) in chunk.1.iter().enumerate() {
                        let col = &mut columns[j];
                        row(
                            col,
                            &format!("CPU {:02}", chunk.0 * cols + j),
                            percent(Some(v)),
                        );
                        bar(col, Some(v / 100.), color);
                    }
                });
            }
        }
    }
    fn gpu_status(&self) -> (&'static str, Option<&str>) {
        if !self.prefs.live_gpu {
            return (
                self.tr("Опрос выключен · Настроить", "Polling disabled · Settings"),
                None,
            );
        }
        match self.latest().and_then(|s| s.gpu.as_ref()) {
            Some(GpuProbeResult::Unavailable { reason }) => (
                self.tr(
                    "Не удалось получить данные видеокарты",
                    "Could not read GPU data",
                ),
                Some(reason),
            ),
            Some(GpuProbeResult::Unsupported { reason }) => (
                self.tr(
                    "Опрос видеокарты не поддерживается",
                    "GPU monitoring is unsupported",
                ),
                Some(reason),
            ),
            Some(GpuProbeResult::Available(_)) => {
                (self.tr("Нет данных адаптера", "No adapter data"), None)
            }
            None => (self.empty(), None),
        }
    }
    fn graphics(&self, ui: &mut Ui, i: usize) {
        let color = colors(ui).blue;
        let gpu = self.latest().and_then(|s| adapter(s, i));
        let (reason, diagnostic) = self.gpu_status();
        title(ui, Section::Gpu, self.tr("Видеокарта", "Graphics"), color);
        let Some(gpu) = gpu else {
            ui.label(reason);
            if let Some(message) = diagnostic {
                ui.collapsing(
                    self.tr("Технические подробности", "Technical details"),
                    |ui| {
                        ui.add(Label::new(message).wrap());
                    },
                );
            }
            return;
        };
        reading(
            ui,
            &gpu.name,
            gpu.utilization_percent.map(|v| v as f32),
            color,
        );
        self.chart(ui, 190., color, |s| {
            let a = adapter(s, i)?;
            (a.name == gpu.name).then_some(a.utilization_percent? as f32)
        });
        let mem = gpu.memory.as_ref();
        row(
            ui,
            self.tr("Температура", "Temperature"),
            gpu.temperature_celsius
                .map_or_else(|| "—".into(), |n| format!("{n} °C")),
        );
        row(
            ui,
            self.tr("Видеопамять", "VRAM"),
            format!(
                "{} / {}",
                gib(mem.and_then(|m| m.used_bytes)),
                gib(mem.map(|m| m.total_bytes))
            ),
        );
        bar(
            ui,
            mem.and_then(|m| {
                if m.total_bytes > 0 {
                    Some(m.used_bytes? as f32 / m.total_bytes as f32)
                } else {
                    None
                }
            }),
            color,
        );
        muted(ui, format!("{:?}", gpu.vendor));
        if !gpu.unsupported_metrics.is_empty() {
            muted(
                ui,
                format!(
                    "{} · {}",
                    self.tr("Недоступно", "Unsupported"),
                    gpu.unsupported_metrics.join(", ")
                ),
            );
        }
    }
    fn ram(&self, ui: &mut Ui, detail: bool) {
        let color = colors(ui).memory;
        let m = self.sample().map(|s| &s.memory);
        title(
            ui,
            Section::Memory,
            self.tr("Оперативная память", "Memory"),
            color,
        );
        reading(
            ui,
            self.tr("Использование физической памяти", "Physical memory usage"),
            m.filter(|m| m.total_bytes > 0).map(|m| m.usage_percent),
            color,
        );
        self.chart(ui, if detail { 190. } else { 122. }, color, |s| {
            let m = &s.telemetry.as_ref().ok()?.memory;
            (m.total_bytes > 0).then_some(m.usage_percent)
        });
        for (label, v) in [
            (self.tr("Занято", "Used"), m.map(|m| m.used_bytes)),
            (
                self.tr("Доступно", "Available"),
                m.map(|m| m.available_bytes),
            ),
            (self.tr("Всего", "Total"), m.map(|m| m.total_bytes)),
        ] {
            row(ui, label, gib(v));
        }
    }
}
impl WinOptApp {
    fn metric(&self, ui: &mut Ui, label: &str, value: String, h: f32) -> Response {
        let p = colors(ui);
        let (r, response) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
        let font = FontId::proportional(if r.width() < 220. { 11.5 } else { 12.5 });
        let fg = if value == "—" { p.muted } else { p.ink };
        let right = ui.painter().text(
            r.right_center(),
            Align2::RIGHT_CENTER,
            &value,
            FontId::monospace(13.),
            fg,
        );
        let mut area = r;
        area.max.x = (right.left() - 6.).max(r.left());
        let text = ui
            .painter()
            .layout_no_wrap(label.to_uppercase(), font, p.ink);
        let clipped = text.size().x > area.width();
        ui.painter().with_clip_rect(area).galley(
            r.left_center() - vec2(0., text.size().y / 2.),
            text,
            p.ink,
        );
        if value == "—" {
            response.on_hover_text(format!(
                "{label} · {}",
                self.tr("Нет показаний датчика", "Reading unavailable")
            ))
        } else if clipped {
            response.on_hover_text(format!("{label}   {value}"))
        } else {
            response
        }
    }
}
fn heading_link(
    ui: &mut Ui,
    section: Section,
    title: &str,
    model: Option<&str>,
    color: Color32,
) -> bool {
    let p = colors(ui);
    let (r, resp) = ui.allocate_exact_size(
        vec2(
            ui.available_width(),
            if model.is_some() { 52. } else { 30. },
        ),
        Sense::click(),
    );
    let size = if model.is_some() { 36. } else { 24. };
    let at = r.left_center() + vec2(4., -size / 2.);
    if section == Section::Latency {
        let p = ui.painter();
        let pen = Stroke::new(1.6_f32, color);
        p.vline(at.x + 12., at.y + 7.0..=at.y + 12., pen);
        p.hline(at.x + 4.0..=at.x + 20., at.y + 12., pen);
        for x in [4., 20.] {
            p.vline(at.x + x, at.y + 12.0..=at.y + 17., pen);
        }
        for center in [vec2(12., 4.), vec2(4., 20.), vec2(20., 20.)] {
            p.circle_stroke(at + center, 3., pen);
        }
    } else {
        section.draw_icon(ui, at, color, size);
    }
    let x = r.left() + size + 18.;
    let y = r.center().y;
    let large = model.is_some();
    let shade = if resp.hovered() || resp.has_focus() {
        if large { color } else { p.blue }
    } else {
        p.ink
    };
    ui.painter().text(
        pos2(x, y - if large { 12. } else { 0. }),
        Align2::LEFT_CENTER,
        title,
        bold(if large { 21. } else { 17. }),
        shade,
    );
    if let Some(model) = model {
        let text = ui
            .painter()
            .layout_no_wrap(model.into(), FontId::proportional(15.), p.muted);
        ui.painter()
            .with_clip_rect(r)
            .galley(pos2(x, y + 3.), text, p.muted);
    }
    resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, title));
    resp.on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(model.unwrap_or(title))
        .clicked()
}
fn gauge(ui: &Ui, r: Rect, ratio: Option<f32>, color: Color32) {
    let center = r.center() + vec2(0., 12.);
    let radius = r.width().min(r.height() * 1.25) * 0.44;
    let start = std::f32::consts::PI * 0.84;
    let sweep = std::f32::consts::PI * 1.32;
    let arc = |fraction: f32, tint: Color32| {
        let points = (0..=48)
            .map(|i| center + Vec2::angled(start + sweep * fraction * i as f32 / 48.) * radius)
            .collect();
        ui.painter()
            .add(Shape::line(points, Stroke::new(radius * 0.22, tint)));
    };
    let p = colors(ui);
    arc(1., p.control.lerp_to_gamma(p.muted, 0.12));
    if let Some(v) = ratio
        && v > 0.
    {
        arc(v.min(1.), color);
    }
    let text = ratio.map_or_else(|| "— %".into(), |v| format!("{:.0}%", 100. * v));
    ui.painter().text(
        center,
        Align2::CENTER_CENTER,
        text,
        bold((radius * 0.42).min(21.)),
        p.ink,
    );
}

impl WinOptApp {
    fn overview_cpu(&self, ui: &mut Ui) -> bool {
        let cpu = self.sample().map(|s| &s.cpu);
        let p = colors(ui);
        let count = cpu.map_or(self.hardware.cpu.logical_processors, |c| {
            c.logical_processors
        });
        let values = cpu.map_or(&[][..], |c| c.per_core_usage_percent.as_slice());
        let click = heading_link(
            ui,
            Section::Cpu,
            self.tr("Процессор", "Processor"),
            Some(&self.hardware.cpu.name),
            p.accent,
        );
        ui.add_space(12.);
        self.chart(ui, chart_height(ui), p.accent, |s| {
            Some(s.telemetry.as_ref().ok()?.cpu.usage_percent)
        });
        ui.add_space(10.);
        ui.separator();
        ui.add_space(8.);
        let readings = |ui: &mut Ui| {
            let freq = self
                .latest()
                .and_then(|r| r.frequency)
                .map_or_else(|| "—".into(), |v| format!("{v} MHz"));
            let cores = self
                .hardware
                .cpu
                .physical_cores
                .map_or_else(|| "—".into(), |n| n.to_string());
            let zeros = self.readings.len() >= 4
                && self.readings.iter().rev().take(4).all(|s| {
                    s.telemetry.as_ref().is_ok_and(|t| {
                        t.cpu.usage_percent == 0.
                            && t.cpu.per_core_usage_percent.iter().all(|v| *v == 0.)
                    })
                });
            let response = self.metric(
                ui,
                self.tr("Загрузка", "Utilization"),
                percent(cpu.map(|c| c.usage_percent)),
                28.,
            );
            if zeros {
                ui.painter()
                    .circle_filled(response.rect.center(), 3., ui.visuals().warn_fg_color);
                response.on_hover_text(self.tr(
                    "Счётчики CPU возвращают только нули",
                    "CPU counters report only zeros",
                ));
            }
            for (label, v) in [
                (self.tr("Базовая частота", "Base clock"), "—".into()),
                (self.tr("Частота CPU 0", "CPU 0 clock"), freq),
                (
                    self.tr("Ядра / потоки", "Cores / threads"),
                    format!("{cores} / {count}"),
                ),
                (self.tr("Температура", "Temperature"), "—".into()),
                (self.tr("Энергопотребление", "Power draw"), "—".into()),
            ] {
                self.metric(ui, label, v, 28.);
            }
        };
        let lanes = |ui: &mut Ui| {
            ui.label(
                RichText::new(format!(
                    "{} · {count}",
                    self.tr("ЗАГРУЗКА ПОТОКОВ", "THREAD UTILIZATION")
                ))
                .size(12.)
                .color(p.ink),
            );
            ui.add_space(4.);
            ScrollArea::vertical()
                .id_salt("cpu-lanes")
                .max_height(148.)
                .auto_shrink([false, false])
                .show_rows(ui, 18.5, count, |ui, range| {
                    for i in range {
                        let (r, res) = ui.allocate_exact_size(
                            vec2(ui.available_width() - 5., 18.5),
                            Sense::hover(),
                        );
                        let usage = values.get(i).copied();
                        let label = format!("{} {}", self.tr("Поток", "Thread"), i + 1);
                        ui.painter().text(
                            r.left_center(),
                            Align2::LEFT_CENTER,
                            label,
                            FontId::proportional(12.),
                            p.ink,
                        );
                        let track = Rect::from_min_max(
                            r.left_center() + vec2(61., -3.),
                            r.right_center() - vec2(44., -3.),
                        );
                        if track.width() > 0. {
                            ui.painter().rect_filled(track, 3., p.control);
                            if let Some(v) = usage
                                && v > 0.
                            {
                                let mut fill = track;
                                fill.max.x = track.left() + track.width() * (v / 100.).min(1.);
                                ui.painter().rect_filled(fill, 3., p.accent);
                            }
                        }
                        ui.painter().text(
                            r.right_center(),
                            Align2::RIGHT_CENTER,
                            usage.map_or_else(|| "—".into(), |v| format!("{v:.0}%")),
                            FontId::monospace(12.),
                            p.ink,
                        );
                        res.on_hover_text(format!("CPU {i:02}   {}", percent(usage)));
                    }
                });
        };
        if ui.available_width() >= 410. {
            ui.columns(2, |cols| {
                let x = cols[1].min_rect().left() - 6.;
                let y = cols[0].cursor().top();
                cols[0]
                    .painter()
                    .vline(x, y..=y + 170., Stroke::new(1_f32, p.control));
                readings(&mut cols[0]);
                lanes(&mut cols[1]);
            });
        } else {
            readings(ui);
            ui.add_space(10.);
            lanes(ui);
        }
        click
    }
    fn overview_gpu(&self, ui: &mut Ui) -> bool {
        let p = colors(ui);
        let index = match self.latest().and_then(|s| s.gpu.as_ref()) {
            Some(GpuProbeResult::Available(adapters)) => adapters
                .iter()
                .position(|a| a.utilization_percent.is_some())
                .unwrap_or_default(),
            _ => 0,
        };
        let gpu = self.latest().and_then(|s| adapter(s, index));
        let (reason, _) = self.gpu_status();
        let click = heading_link(
            ui,
            Section::Gpu,
            self.tr("Видеокарта", "Graphics card"),
            Some(gpu.map_or(reason, |g| &g.name)),
            p.blue,
        );
        ui.add_space(12.);
        self.chart(ui, chart_height(ui), p.blue, |s| {
            let a = adapter(s, index)?;
            (a.name == gpu?.name).then_some(a.utilization_percent? as f32)
        });
        ui.add_space(10.);
        ui.separator();
        ui.add_space(8.);
        let mem = gpu.and_then(|g| g.memory.as_ref());
        let unit = |v: Option<u32>, u: &str| v.map_or_else(|| "—".into(), |v| format!("{v} {u}"));
        for (key, v) in [
            (
                self.tr("Загрузка", "Utilization"),
                unit(gpu.and_then(|g| g.utilization_percent), "%"),
            ),
            (
                self.tr("Частота ядра", "Core clock"),
                unit(gpu.and_then(|g| g.graphics_mhz), "MHz"),
            ),
            (
                self.tr("Частота памяти", "Memory clock"),
                unit(gpu.and_then(|g| g.memory_mhz), "MHz"),
            ),
            (
                self.tr("Объём памяти", "Total memory"),
                gib(mem.map(|m| m.total_bytes)),
            ),
            (
                self.tr("Используемая память", "Used memory"),
                gib(mem.and_then(|m| m.used_bytes)),
            ),
            (
                self.tr("Температура", "Temperature"),
                unit(gpu.and_then(|g| g.temperature_celsius), "°C"),
            ),
            (
                self.tr("Энергопотребление", "Power draw"),
                gpu.and_then(|g| g.power_mw)
                    .map_or_else(|| "—".into(), |v| format!("{:.1} W", v as f32 / 1000.)),
            ),
        ] {
            self.metric(ui, key, v, 24.);
        }
        click
    }
    fn overview_resource(&self, ui: &mut Ui, index: usize) -> bool {
        let p = colors(ui);
        let disk = self.sample().and_then(|s| s.disks.first());
        let mem = self.sample().map(|s| &s.memory);
        let (section, label) = match index {
            0 => (Section::Memory, self.tr("ОЗУ", "RAM").to_string()),
            1 => (
                Section::Storage,
                format!(
                    "{}  {}",
                    self.tr("ДИСК", "DISK"),
                    disk.map_or("", |d| d.mount_point.as_str())
                ),
            ),
            _ => (Section::Latency, self.tr("СЕТЬ", "NETWORK").to_string()),
        };
        let clicked = heading_link(ui, section, &label, None, p.ink);
        ui.add_space(6.);
        if index == 2 {
            let nets = self
                .latest()
                .and_then(|s| s.network.as_ref().ok())
                .map(|n| n.interfaces.as_slice())
                .unwrap_or_default();
            for down in [false, true] {
                let rate = nets.iter().try_fold(0u64, |sum, n| {
                    sum.checked_add(if down {
                        n.received_bytes_per_second?
                    } else {
                        n.transmitted_bytes_per_second?
                    })
                });
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(24., 38.), Sense::hover());
                    let c = r.center();
                    let d = if down { 1. } else { -1. };
                    for a in [-1., 1.] {
                        ui.painter().line_segment(
                            [c + vec2(a * 6., d), c + vec2(0., d * 7.)],
                            Stroke::new(1.5_f32, p.ink),
                        );
                    }
                    ui.painter()
                        .vline(c.x, (c.y - 7.)..=(c.y + 7.), Stroke::new(1.5_f32, p.ink));
                    self.metric(
                        ui,
                        if down {
                            self.tr("Загрузка", "Download")
                        } else {
                            self.tr("Отдача", "Upload")
                        },
                        rate.filter(|_| !nets.is_empty()).map_or_else(
                            || "—".into(),
                            |v| format!("{:.2} MiB/s", v as f64 / 1048576.),
                        ),
                        38.,
                    );
                });
            }
        } else {
            let data = if index == 0 {
                mem.map(|m| (m.used_bytes, m.available_bytes, m.total_bytes))
            } else {
                disk.map(|d| {
                    (
                        d.total_bytes.saturating_sub(d.available_bytes),
                        d.available_bytes,
                        d.total_bytes,
                    )
                })
            }
            .filter(|d| d.2 != 0);
            ui.horizontal(|ui| {
                let width = (ui.available_width() * 0.36).min(106.);
                let (r, _) = ui.allocate_exact_size(vec2(width, 86.), Sense::hover());
                gauge(
                    ui,
                    r,
                    data.map(|(used, _, total)| used as f32 / total as f32),
                    if index == 0 { p.memory } else { p.good },
                );
                ui.vertical(|ui| {
                    let fmt = |v: Option<u64>| {
                        v.map_or_else(|| "—".into(), |v| format!("{:.1} GiB", bytes_to_gib(v)))
                    };
                    self.metric(ui, self.tr("Занято", "Used"), fmt(data.map(|d| d.0)), 26.);
                    self.metric(
                        ui,
                        if index == 0 {
                            self.tr("Доступно", "Available")
                        } else {
                            self.tr("Свободно", "Free")
                        },
                        fmt(data.map(|d| d.1)),
                        26.,
                    );
                    self.metric(ui, self.tr("Всего", "Total"), fmt(data.map(|d| d.2)), 26.);
                });
            });
        }
        clicked
    }
    pub(super) fn dashboard(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing = vec2(16., 12.);
        if self.auto.running() {
            surface(ui, |ui| self.auto_banner(ui));
        } else {
            surface(ui, |ui| self.pilot_bar(ui));
        }
        let wide = ui.available_width() >= 908.;
        let mut next = None;
        let mut main = |ui: &mut Ui, left: bool| {
            surface(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.;
                let p = colors(ui);
                wash(ui, if left { p.accent } else { p.blue });
                ui.set_min_height(257. + chart_height(ui));
                if left {
                    if self.overview_cpu(ui) {
                        next = Some(Section::Cpu);
                    }
                } else if self.overview_gpu(ui) {
                    next = Some(if self.prefs.live_gpu {
                        Section::Gpu
                    } else {
                        Section::Settings
                    });
                }
            });
        };
        ui.spacing_mut().item_spacing = vec2(16., 12.);
        if wide {
            ui.columns(2, |cols| {
                main(&mut cols[0], true);
                main(&mut cols[1], false);
            });
        } else {
            main(ui, true);
            main(ui, false);
        }
        surface(ui, |ui| {
            wash(ui, colors(ui).muted.gamma_multiply(0.35));
            ui.spacing_mut().item_spacing = vec2(32., 0.);
            let mut block = |ui: &mut Ui, i: usize| {
                ui.spacing_mut().item_spacing = vec2(10., 0.);
                if self.overview_resource(ui, i) {
                    next = Some(if i == 0 {
                        Section::Memory
                    } else {
                        Section::Storage
                    });
                }
            };
            if wide {
                ui.columns(3, |cols| {
                    for (i, col) in cols.iter_mut().enumerate() {
                        if i > 0 {
                            let start = col.cursor().min;
                            col.painter().vline(
                                start.x - 16.,
                                start.y..=start.y + 122.,
                                Stroke::new(1_f32, colors(col).control),
                            );
                        }
                        block(col, i);
                    }
                });
            } else {
                for i in 0..3 {
                    block(ui, i);
                    if i < 2 {
                        ui.add_space(16.);
                    }
                }
            }
        });
        surface(ui, |ui| {
            wash(ui, colors(ui).muted.gamma_multiply(0.3));
            ui.spacing_mut().item_spacing = vec2(12., 8.);
            ui.horizontal_wrapped(|ui| {
                let p = colors(ui);
                let (r, _) = ui.allocate_exact_size(vec2(20., 22.), Sense::hover());
                let line = [
                    (12., 0.),
                    (2., 13.),
                    (9., 13.),
                    (7., 22.),
                    (18., 8.),
                    (11., 8.),
                    (12., 0.),
                ];
                ui.painter().add(Shape::line(
                    line.map(|(x, y)| r.min + vec2(x, y)).to_vec(),
                    Stroke::new(1.45_f32, p.ink),
                ));
                ui.label(RichText::new(self.tr("ПЛАН ЭЛЕКТРОПИТАНИЯ", "POWER PLAN")).size(12.5));
                if let Some(state) = &self.power_status {
                    let active = state
                        .plans
                        .iter()
                        .find(|p| p.active)
                        .map_or("—", |p| p.name.as_str());
                    ComboBox::from_id_salt("overview-power")
                        .width(176.)
                        .truncate()
                        .selected_text(active)
                        .show_ui(ui, |ui| {
                            for plan in &state.plans {
                                if ui.selectable_label(plan.active, &plan.name).clicked() {
                                    self.manual = !self.auto.running() && !self.pilot.running();
                                    self.power_target_guid.clone_from(&plan.guid);
                                    self.power_approved = false;
                                    next = Some(Section::Optimizer);
                                }
                            }
                        })
                        .response
                        .on_hover_text(self.tr(
                            "Выбрать схему для проверки в оптимизаторе",
                            "Select a plan for review in Optimizer",
                        ));
                } else {
                    ui.label("—");
                }
                if wide {
                    ui.separator();
                    ui.add_space((ui.available_size_before_wrap().x - 510.).clamp(0., 56.));
                }
                ui.label(RichText::new(self.tr("БЫСТРЫЕ ЗАДАЧИ", "QUICK TASKS")).size(12.5));
                for (s, label) in [
                    (Section::Optimizer, self.tr("Оптимизация", "Optimize")),
                    (Section::Latency, self.tr("Нагрузка", "Activity")),
                    (Section::Benchmark, self.tr("Бенчмарк", "Benchmark")),
                ] {
                    let w = ui
                        .painter()
                        .layout_no_wrap(label.into(), FontId::proportional(14.), p.ink)
                        .size()
                        .x
                        + 45.;
                    let (r, response) = ui.allocate_exact_size(vec2(w, 34.), Sense::click());
                    let style = ui.style().interact(&response);
                    ui.painter().rect(
                        r,
                        6.,
                        if response.hovered() {
                            style.bg_fill
                        } else {
                            p.rail
                        },
                        if response.has_focus() || response.hovered() {
                            style.bg_stroke
                        } else {
                            Stroke::new(1_f32, p.muted.gamma_multiply(0.26))
                        },
                        StrokeKind::Inside,
                    );
                    s.paint(ui, r.left_center() + vec2(10., -8.), p.ink);
                    ui.painter().text(
                        r.left_center() + vec2(33., 0.),
                        Align2::LEFT_CENTER,
                        label,
                        FontId::proportional(14.),
                        p.ink,
                    );
                    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, label));
                    if response.clicked() {
                        if s == Section::Optimizer && !self.busy() {
                            self.manual = false;
                            self.custom_app = false;
                        }
                        next = Some(s);
                    }
                }
            });
        });
        if let Some(s) = next {
            self.selected_section = s;
        }
    }
    pub(super) fn cpu(&self, ui: &mut Ui) {
        self.processor(ui, true);
    }
    pub(super) fn memory(&self, ui: &mut Ui) {
        self.ram(ui, true);
    }
    pub(super) fn gpu(&mut self, ui: &mut Ui) {
        if !self.prefs.live_gpu {
            title(
                ui,
                Section::Gpu,
                self.tr("Датчики видеокарты", "Graphics sensors"),
                colors(ui).blue,
            );
            muted(
                ui,
                self.tr(
                    "Опрос GPU выключен в настройках.",
                    "GPU polling is disabled in Settings.",
                ),
            );
            muted(
                ui,
                self.tr(
                    "На ноутбуке опрос может разбудить дискретную видеокарту.",
                    "Polling may wake a laptop’s discrete graphics adapter.",
                ),
            );
            if ui
                .button(self.tr("Открыть настройки", "Open settings"))
                .clicked()
            {
                self.selected_section = Section::Settings;
            }
            return;
        }
        let count = match self.latest().and_then(|s| s.gpu.as_ref()) {
            Some(GpuProbeResult::Available(list)) => list.len(),
            _ => 0,
        };
        for i in 0..count.max(1) {
            self.graphics(ui, i);
            ui.add_space(16.);
        }
    }
}
