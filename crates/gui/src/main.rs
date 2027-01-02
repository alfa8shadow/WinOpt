#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod capture;
mod charts;
mod comparison;
mod dashboard;
mod design;
mod monitoring;
mod pilot;
mod preferences;
mod profiles;
mod recorder;
mod reports;
mod shell;
mod simple;
#[cfg(windows)]
mod startup;
mod sweep;
mod work;
use preferences::Preferences;
#[cfg(windows)]
mod tray;

use eframe::egui;
use egui_plot::{Line, Plot};
use std::{
    collections::VecDeque,
    path::Path,
    thread::{self, JoinHandle},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use sysinfo::{ProcessesToUpdate, System};
use tracing::info;
use winopt_benchmark::{
    FpsRecord, FrameRecord, PresentMonFormat, TimingReport, diagnose_presentmon_elevation,
    read_timings_for,
};
use winopt_gpu::{GpuProbeResult, GpuSampler};
use winopt_hardware::HardwareReport;
use winopt_i18n::{Language, Localizer, TextKey};
use winopt_network::{NetworkObservation, NetworkSampler};
use winopt_optimizer::{AdaptiveHardwareContext, AutomaticSafetyPolicy, assess_automatic};
use winopt_osinfo::OsReport;
use winopt_power::{PowerPlanState, get_state, set_active};
use winopt_recovery::{RecoveryReport, detect_pending};
use winopt_registry::{RegistryData, WindowsRegistry};
use winopt_rollback::TransactionIntent;
use winopt_storage::Storage;
use winopt_telemetry::{TelemetrySample, TelemetrySampler};

const HISTORY_LIMIT: usize = 60;

fn main() -> eframe::Result<()> {
    // The child protocol uses stdin for cancellation and stdout for JSON.
    // Dispatch before GUI logging or startup preferences can affect either.
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() == Some("--diag") {
        if let Err(error) = recorder::diagnostics(args.collect()) {
            eprintln!("{error:#}");
            std::process::exit(1);
        }
        return Ok(());
    }
    let _ = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::INFO)
        .try_init();
    info!("starting WinOpt live controlled desktop application");

    #[cfg(windows)]
    let start_in_background = std::env::args()
        .skip(1)
        .any(|argument| argument == "--background");
    #[cfg(not(windows))]
    let start_in_background = false;

    let viewport = egui::ViewportBuilder::default()
        .with_inner_size([1280., 830.])
        .with_min_inner_size([460., 340.])
        .with_visible(!start_in_background);
    #[cfg(windows)]
    let viewport = viewport.with_icon(egui::IconData {
        rgba: tray::create_icon_pixels(32),
        width: 32,
        height: 32,
    });
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "WinOpt",
        options,
        Box::new(move |creation_context| {
            WinOptApp::new(start_in_background, &creation_context.egui_ctx)
                .map(|app| Box::new(app) as Box<dyn eframe::App>)
        }),
    )
}

fn bytes_to_gib(bytes: u64) -> f64 {
    bytes as f64 / (1024.0 * 1024.0 * 1024.0)
}

struct TelemetryReading {
    frequency: Option<u64>,
    sampled_at: SystemTime,
    elapsed_seconds: f64,
    telemetry: Result<TelemetrySample, String>,
    gpu: Option<GpuProbeResult>,
    network: Result<NetworkObservation, String>,
}

#[derive(Clone)]
struct ProcessRow {
    pid: u32,
    started: u64,
    name: String,
    executable: String,
}

#[derive(Default)]
struct Diagnostics {
    counters: Option<winopt_telemetry::counters::Counters>,
    target: String,
    job: Option<JoinHandle<std::io::Result<Measurement>>>,
    error: Option<String>,
    link: Option<winopt_network::link::LinkReport>,
    activity: Option<winopt_telemetry::activity::Activity>,
    by_memory: bool,
    baseline: Option<winopt_telemetry::activity::Activity>,
    comparison: Option<winopt_telemetry::activity::Comparison>,
}
enum Measurement {
    Counters(winopt_telemetry::counters::Counters),
    Link(winopt_network::link::LinkReport),
    Activity(winopt_telemetry::activity::Activity),
}
impl Diagnostics {
    fn show(&mut self, ui: &mut egui::Ui, ru: bool) {
        if self.job.as_ref().is_some_and(|j| j.is_finished())
            && let Some(j) = self.job.take()
        {
            match j.join() {
                Ok(Ok(Measurement::Counters(r))) => self.counters = Some(r),
                Ok(Ok(Measurement::Link(r))) => self.link = Some(r),
                Ok(Ok(Measurement::Activity(r))) => {
                    self.by_memory = false;
                    if let Some(first) = &self.baseline {
                        match winopt_telemetry::activity::compare(first, &r) {
                            Ok(report) => self.comparison = Some(report),
                            Err(e) => self.error = Some(e.to_string()),
                        }
                    }
                    self.activity = Some(r)
                }
                Ok(Err(e)) => self.error = Some(e.to_string()),
                Err(_) => self.error = Some("Measurement stopped".into()),
            }
        }
        ui.heading(if ru {
            "Активность системы"
        } else {
            "Activity and network"
        });
        ui.add_enabled_ui(self.job.is_none(), |ui| {
            if ui
                .button(if ru {
                    "Снять показатели Windows и видеопамяти"
                } else {
                    "Read Windows counters and GPU memory"
                })
                .clicked()
            {
                self.error = None;
                self.counters = None;
                self.job = Some(thread::spawn(|| {
                    winopt_telemetry::counters::snapshot().map(Measurement::Counters)
                }));
            }

            if ui
                .button(match (ru, self.baseline.is_some()) {
                    (true, false) => "Измерить нагрузку за 15 секунд",
                    (false, false) => "Measure activity for 15 seconds",
                    (true, true) => "Сравнить с исходной нагрузкой · 15 с",
                    (false, true) => "Compare against baseline · 15 s",
                })
                .clicked()
            {
                self.error = None;
                self.activity = None;
                self.comparison = None;
                self.job = Some(thread::spawn(|| {
                    winopt_telemetry::activity::observe(15).map(Measurement::Activity)
                }));
            }
            self.baseline_controls(ui, ru);
            ui.add_space(12.);
            ui.heading(if ru {
                "Соединение"
            } else {
                "Connection"
            });
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.target)
                        .hint_text("IPv4")
                        .desired_width(140.),
                );
                if ui
                    .button(if ru {
                        "Проверить сеть · 12 запросов"
                    } else {
                        "Test link · 12 probes"
                    })
                    .clicked()
                {
                    self.error = None;
                    self.link = None;
                    if let Ok(ip) = self.target.trim().parse() {
                        self.job = Some(thread::spawn(move || {
                            winopt_network::link::measure(ip, 12).map(Measurement::Link)
                        }));
                    } else {
                        self.error = Some(
                            if ru {
                                "Введите IPv4-адрес"
                            } else {
                                "Enter an IPv4 address"
                            }
                            .into(),
                        );
                    }
                }
            });
        });
        if self.job.is_some() {
            ui.label(if ru {
                "Идёт измерение…"
            } else {
                "Measuring…"
            });
        }
        if let Some(e) = &self.error {
            ui.label(e);
        }
        if let Some(report) = &self.comparison {
            comparison::show(ui, report, ru);
        }
        if let Some(c) = &self.counters {
            let value = |v: Option<u64>| v.map_or_else(|| "—".to_owned(), |x| x.to_string());
            ui.small(&c.captured_utc);
            ui.label(format!(
                "DPC {}% · ISR {}% · {} {}",
                value(c.dpc_percent),
                value(c.interrupt_percent),
                if ru {
                    "Чтений страниц/с"
                } else {
                    "Page reads/s"
                },
                value(c.page_reads_per_second)
            ));
            ui.small(if ru {
                "Доля процессорного времени не показывает длительность отдельных прерываний."
            } else {
                "CPU time shares do not measure individual interrupt latency."
            });
            let gib = |v: Option<u64>| {
                v.map_or_else(
                    || "—".to_owned(),
                    |x| format!("{:.2}", x as f64 / 1073741824.),
                )
            };
            let committed = gib(c.commit_bytes);
            let limit = gib(c.commit_limit_bytes.filter(|v| *v > 0));
            let pages = value(c.pages_input_per_second);
            ui.label(if ru {
                format!(
                    "Выделено / лимит · {committed} / {limit} ГиБ · загружено страниц/с {pages}"
                )
            } else {
                format!("Committed / limit · {committed} / {limit} GiB · pages input/s {pages}")
            });
            ui.small(if ru {
                "Разовый снимок. Загрузка страниц также возможна при чтении файлов программ."
            } else {
                "Single snapshot. Page reads can also come from application files."
            });
            for a in &c.adapters {
                ui.label(format!(
                    "{} · {} · {} Hz",
                    a.name.as_deref().unwrap_or("—"),
                    a.driver.as_deref().unwrap_or("—"),
                    value(a.refresh_hz.map(u64::from))
                ));
            }
            for d in &c.disks {
                let rate = |v: Option<u64>| {
                    v.map_or_else(|| "—".to_owned(), |x| format!("{:.2}", x as f64 / 1048576.))
                };
                let queue = value(d.queue);
                let read = rate(d.read_bps);
                let write = rate(d.write_bps);
                ui.label(if ru {
                    format!(
                        "{} · очередь {queue} · чтение / запись {read} / {write} МиБ/с",
                        d.name
                    )
                } else {
                    format!(
                        "{} · queue {queue} · read / write {read} / {write} MiB/s",
                        d.name
                    )
                });
            }
            if !c.missing.is_empty() {
                ui.label(format!(
                    "{} · {}",
                    if ru {
                        "Нет данных"
                    } else {
                        "Unavailable"
                    },
                    c.missing.join(", ")
                ));
            }
            egui::Grid::new("gpu_memory").striped(true).show(ui, |ui| {
                for label in [
                    if ru { "Процесс" } else { "Process" },
                    "PID",
                    "VRAM · MiB",
                    if ru {
                        "Общая · MiB"
                    } else {
                        "Shared · MiB"
                    },
                ] {
                    ui.strong(label);
                }
                ui.end_row();
                for a in c.gpu_processes.iter().take(10) {
                    ui.label(a.name.as_deref().unwrap_or("—"))
                        .on_hover_text(&a.adapter);
                    ui.label(a.pid.to_string());
                    for b in [a.dedicated_bytes, a.shared_bytes] {
                        ui.label(
                            b.map_or_else(|| "—".into(), |x| format!("{:.1}", x as f64 / 1048576.)),
                        );
                    }
                    ui.end_row();
                }
            });
        }
        if let Some(l) = &self.link {
            ui.label(format!(
                "{}    ICMP    {}/{}    P50 {} ms    P95 {} ms    Δ {} ms",
                l.target,
                l.received,
                l.sent,
                l.median_ms.map_or("—".into(), |x| x.to_string()),
                l.p95_ms.map_or("—".into(), |x| x.to_string()),
                l.mean_successive_difference_ms
                    .map_or("—".into(), |x| format!("{x:.1}"))
            ));
            ui.small(if ru{"Узел может блокировать ICMP. Пропущенные ответы не доказывают потерю игровых пакетов."}else{"A host may block ICMP. Missing replies alone do not prove game packet loss."});
        }
        if let Some(a) = &mut self.activity {
            if ui
                .checkbox(
                    &mut self.by_memory,
                    if ru {
                        "Сортировать по памяти"
                    } else {
                        "Order by memory"
                    },
                )
                .changed()
            {
                if self.by_memory {
                    a.processes
                        .sort_by_key(|r| std::cmp::Reverse(r.peak_ram_bytes));
                } else {
                    a.processes
                        .sort_by(|x, y| y.peak_cpu_percent.total_cmp(&x.peak_cpu_percent));
                }
            }
            egui::Grid::new("activity").striped(true).show(ui, |ui| {
                for label in [
                    if ru { "Процесс" } else { "Process" },
                    "PID",
                    "CPU max",
                    "RAM max · MiB",
                    "I/O · MiB",
                ] {
                    ui.strong(label);
                }
                ui.end_row();
                for p in a.processes.iter().take(10) {
                    ui.label(&p.name);
                    ui.label(p.pid.to_string());
                    ui.label(format!("{:.1}%", p.peak_cpu_percent));
                    ui.label((p.peak_ram_bytes >> 20).to_string());
                    ui.label((p.io_bytes >> 20).to_string());
                    ui.end_row();
                }
            });
        }
        ui.separator();
    }
}
#[derive(Clone, Copy)]
enum Action {
    Power,
    RestorePower,
    Registry,
    RestoreRegistry,
}
struct WinOptApp {
    pending: Option<work::Pending>,
    task_error: Option<String>,
    notice: Option<String>,
    confirm: Option<Action>,
    sweep: sweep::Sweep,
    diagnostics: Diagnostics,
    reports: reports::Reports,
    monitoring: monitoring::Controller,
    hidden: bool,
    prefs: Preferences,
    prefs_error: Option<String>,
    localizer: Localizer,
    readings: VecDeque<TelemetryReading>,
    selected_section: Section,
    hardware: HardwareReport,
    os: OsReport,
    restore_database_path: String,
    restore_report: Option<RecoveryReport>,
    restore_error: Option<String>,
    process_filter: String,
    loaded_apps: bool,
    benchmark_path: String,
    benchmark_pid: String,
    benchmark_chain: String,
    timings: Option<TimingReport>,
    benchmark_summary: Option<FpsRecord>,
    benchmark_frames: Option<Vec<FrameRecord>>,
    benchmark_error: Option<String>,
    benchmark_processes: Vec<ProcessRow>,
    benchmark_selected_process: Option<usize>,
    presentmon_executable: String,
    capture_output: String,
    capture_duration: u32,
    capture_status: Option<String>,
    capture_running: bool,
    active_capture: Option<capture::Job>,
    power_status: Option<PowerPlanState>,
    power_error: Option<String>,
    power_database_path: String,
    power_target_guid: String,
    power_approved: bool,
    profile_approved: bool,
    power_transaction_id: Option<String>,
    registry_transaction_id: Option<String>,
    registry_hive: String,
    registry_key: String,
    registry_value_name: String,
    registry_kind: String,
    registry_value: String,
    registry_database: String,
    registry_approved: bool,
    registry_status_text: Option<String>,
    manual: bool,
    custom_app: bool,
    pilot: pilot::Pilot,
    auto: simple::Auto,
    profile_editor: profiles::Editor,
    automatic_enabled: bool,
    automatic_policy: AutomaticSafetyPolicy,
    automatic_status_text: Option<String>,
    #[cfg(windows)]
    tray: Option<tray::TrayIntegration>,
    #[cfg(windows)]
    startup_enabled: bool,
    #[cfg(windows)]
    startup_status_text: Option<String>,
    #[cfg(windows)]
    tray_status_text: Option<String>,
    #[cfg(windows)]
    exit_requested: bool,
}

impl WinOptApp {
    fn tr(&self, ru: &'static str, en: &'static str) -> &'static str {
        if self.localizer.language() == Language::Russian {
            ru
        } else {
            en
        }
    }

    fn new(
        start_in_background: bool,
        egui_context: &egui::Context,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let (prefs, prefs_error) = match Preferences::load() {
            Ok(prefs) => (prefs, None),
            Err(error) => (Preferences::default(), Some(error.to_string())),
        };
        let monitoring = monitoring::Controller::start(egui_context.clone())?;
        let localizer = Localizer::new();

        #[cfg(windows)]
        let (tray, tray_status_text) = match tray::TrayIntegration::new(egui_context) {
            Ok(tray) => (Some(tray), None),
            Err(error) => (None, Some(error)),
        };

        #[cfg(windows)]
        let (startup_enabled, startup_status_text) = match startup::status() {
            Ok(status) => (
                status.enabled,
                status.warning(localizer.language() == Language::Russian),
            ),
            Err(error) => (false, Some(error)),
        };

        #[cfg(windows)]
        if start_in_background && tray.is_none() {
            // Do not leave an invisible process running when Windows cannot
            // create its tray icon; show the UI and explain the problem.
            egui_context.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        }
        #[cfg(not(windows))]
        let _ = (start_in_background, egui_context);

        design::fonts(egui_context);
        design::install(egui_context, prefs.dark);
        Ok(Self {
            pending: None,
            task_error: None,
            notice: None,
            confirm: None,
            sweep: Default::default(),
            diagnostics: Diagnostics::default(),
            reports: Default::default(),
            prefs,
            prefs_error,
            monitoring,
            #[cfg(windows)]
            hidden: start_in_background && tray.is_some(),
            #[cfg(not(windows))]
            hidden: false,
            localizer,
            readings: VecDeque::with_capacity(HISTORY_LIMIT),
            selected_section: Section::Dashboard,
            hardware: HardwareReport::detect(),
            os: OsReport::detect(),
            restore_database_path: simple::database(),
            restore_report: None,
            restore_error: None,
            process_filter: String::new(),
            loaded_apps: false,
            benchmark_path: String::new(),
            benchmark_pid: String::new(),
            benchmark_chain: String::new(),
            timings: None,
            benchmark_summary: None,
            benchmark_frames: None,
            benchmark_error: None,
            benchmark_processes: Vec::new(),
            benchmark_selected_process: None,
            presentmon_executable: recorder::BUILTIN.into(),
            capture_output: String::new(),
            capture_duration: 60,
            capture_status: None,
            capture_running: false,
            active_capture: None,
            power_status: get_state().ok(),
            power_error: None,
            power_database_path: "winopt-transactions.db".into(),
            power_target_guid: String::new(),
            power_approved: false,
            profile_approved: false,
            power_transaction_id: None,
            registry_transaction_id: None,
            registry_hive: "HKCU".to_owned(),
            registry_key: String::new(),
            registry_value_name: String::new(),
            registry_kind: "dword".to_owned(),
            registry_value: String::new(),
            registry_database: String::new(),
            registry_approved: false,
            registry_status_text: None,
            manual: false,
            custom_app: false,
            pilot: pilot::Pilot::resume(egui_context),
            auto: Default::default(),
            profile_editor: profiles::Editor::default(),
            automatic_enabled: false,
            automatic_policy: AutomaticSafetyPolicy::Conservative,
            automatic_status_text: None,
            #[cfg(windows)]
            tray,
            #[cfg(windows)]
            startup_enabled,
            #[cfg(windows)]
            startup_status_text,
            #[cfg(windows)]
            tray_status_text,
            #[cfg(windows)]
            exit_requested: false,
        })
    }

    fn refresh_readings(&mut self) {
        let live_view = matches!(
            self.selected_section,
            Section::Dashboard
                | Section::Cpu
                | Section::Memory
                | Section::Gpu
                | Section::Storage
                | Section::History
        ) || (self.selected_section == Section::Optimizer && self.manual);
        self.monitoring.collect(live_view, &mut self.readings);
    }

    fn latest(&self) -> Option<&TelemetryReading> {
        self.readings.back()
    }

    fn introduction(&self, ui: &mut egui::Ui, description: &str) {
        design::muted(ui, description);
        ui.add_space(8.0);
    }

    fn hardware(&self, ui: &mut egui::Ui) {
        use design::*;
        ui.heading(&self.hardware.cpu.name);
        row(
            ui,
            self.tr("Производитель", "Vendor"),
            &self.hardware.cpu.vendor,
        );
        row(
            ui,
            self.tr("Физические ядра", "Physical cores"),
            display_option(self.hardware.cpu.physical_cores),
        );
        row(
            ui,
            self.tr("Логические процессоры", "Logical processors"),
            self.hardware.cpu.logical_processors.to_string(),
        );
        ui.add_space(16.);
        ui.heading(&self.os.name);
        row(
            ui,
            self.tr("Версия", "Version"),
            display_option(self.os.version.as_deref()),
        );
        row(
            ui,
            self.tr("Ядро", "Kernel"),
            display_option(self.os.kernel.as_deref()),
        );
        row(
            ui,
            self.tr("Архитектура", "Architecture"),
            display_option(self.os.architecture.as_deref()),
        );
    }
    fn storage(&self, ui: &mut egui::Ui) {
        use design::*;
        let p = colors(ui);
        let Some(last) = self.latest() else {
            muted(ui, self.empty());
            return;
        };
        if let Ok(sample) = &last.telemetry {
            if sample.disks.is_empty() {
                muted(ui, self.tr("Доступных томов нет", "No volumes reported"));
            }
            for disk in &sample.disks {
                let total = disk.total_bytes;
                let available = disk.available_bytes.min(total);
                let used = total - available;
                let ratio = (total > 0).then_some(used as f32 / total as f32);
                ui.heading(format!(
                    "{}   {}   {}",
                    disk.mount_point,
                    if disk.name != disk.mount_point {
                        &disk.name
                    } else {
                        ""
                    },
                    disk.file_system
                ));
                row(
                    ui,
                    self.tr("Занято", "Used"),
                    ratio.map_or_else(
                        || "—".into(),
                        |r| {
                            format!(
                                "{:.1}%    {:.1} / {:.1} GiB",
                                r * 100.,
                                bytes_to_gib(used),
                                bytes_to_gib(total)
                            )
                        },
                    ),
                );
                bar(ui, ratio, p.good);
                row(
                    ui,
                    self.tr("Свободно", "Available"),
                    if total > 0 {
                        format!("{:.1} GiB", bytes_to_gib(available))
                    } else {
                        "—".into()
                    },
                );
                row(
                    ui,
                    self.tr("Чтение / запись", "Read / write"),
                    format!(
                        "{:.2} / {:.2} MiB/s",
                        disk.read_bytes_per_second / 1048576.,
                        disk.write_bytes_per_second / 1048576.
                    ),
                );
                ui.add_space(16.);
            }
        }
        ui.heading(self.tr("Сетевые интерфейсы", "Network interfaces"));
        muted(
            ui,
            self.tr(
                "Счётчики Windows по интерфейсам, без разбивки по процессам и TCP-соединениям.",
                "Windows interface counters exclude process and TCP attribution.",
            ),
        );
        match &last.network {
            Ok(n) if n.interfaces.is_empty() => muted(
                ui,
                n.reason
                    .as_deref()
                    .unwrap_or(self.tr("Нет интерфейсов", "No interfaces reported")),
            ),
            Ok(n) => {
                for net in &n.interfaces {
                    ui.add_space(8.);
                    ui.colored_label(p.blue, &net.name);
                    let rate = |v: Option<u64>| {
                        v.map_or_else(|| "—".into(), |v| format!("{:.2}", v as f64 / 1048576.))
                    };
                    row(
                        ui,
                        self.tr("Приём / отдача", "Receive / send"),
                        format!(
                            "{} / {} MiB/s",
                            rate(net.received_bytes_per_second),
                            rate(net.transmitted_bytes_per_second)
                        ),
                    );
                    row(
                        ui,
                        self.tr("Всего принято / отправлено", "Total received / sent"),
                        format!(
                            "{:.2} / {:.2} GiB",
                            bytes_to_gib(net.total_received_bytes),
                            bytes_to_gib(net.total_transmitted_bytes)
                        ),
                    );
                }
            }
            Err(e) => {
                ui.colored_label(ui.visuals().error_fg_color, e);
            }
        }
    }
    fn latency(&mut self, ui: &mut egui::Ui) {
        let ru = self.localizer.language() == Language::Russian;
        self.device_check(ui, ru);
        self.reports(ui, ru);
        self.diagnostics.show(ui, ru);
        ui.add_space(12.);
        self.measured_background_jobs(ui, ru);
        ui.heading(if ru {
            "Плавность и задержки"
        } else {
            "Frame pacing and latency"
        });
        ui.label(if ru{"Загрузите запись одной игры и одной сцены. Начало измерения зависит от формата записи. Подробности — в бенчмарке."}else{"Load a single game and scene. Present-to-display covers only part of input latency."});
        if ui
            .button(if ru {
                "Открыть бенчмарк ›"
            } else {
                "Open benchmark ›"
            })
            .clicked()
        {
            self.selected_section = Section::Benchmark;
        }
        let Some(t) = &self.timings else {
            return;
        };
        let m = &t.pacing;
        if let Some(limit) = m.threshold_ms {
            ui.separator();
            ui.heading(if ru {
                format!("{} эпизодов · {} длинных кадров", m.episodes, m.long_frames)
            } else {
                format!("{} episodes · {} long frames", m.episodes, m.long_frames)
            });
            ui.label(if ru {
                format!("Порог {limit:.2} мс · Кадров от 50 мс — {}", m.over_50_ms)
            } else {
                format!(
                    "Threshold {limit:.2} ms · Frames ≥ 50 ms — {}",
                    m.over_50_ms
                )
            });
        } else {
            ui.label(if ru {
                "Для анализа нужно 120 кадров."
            } else {
                "At least 120 frames required."
            });
        }
        use winopt_benchmark::GpuBottleneck::*;
        let (r, e) = match t.gpu_assessment.classification {
            LikelyGpuBound => (
                "Время GPU близко к длительности кадра. Сравните ту же сцену с меньшим качеством теней.",
                "GPU time approaches the frame interval. Compare the same scene with reduced shadows.",
            ),
            LikelyCpuOrSubmissionBound => (
                "Проверьте ограничитель FPS, загрузку отдельных ядер и фоновые задачи.",
                "Check frame caps, individual CPU cores and background work.",
            ),
            MixedOrUnclear => (
                "Нет однозначного ограничения по GPU.",
                "GPU evidence is mixed.",
            ),
            InsufficientData => (
                "Недостаточно данных о времени GPU.",
                "Insufficient GPU timing data.",
            ),
        };
        ui.label(if ru { r } else { e });
        self.frametime_plot(ui);
        if !m.worst.is_empty() {
            egui::Grid::new("spikes").striped(true).show(ui, |ui| {
                for h in if ru {
                    ["Время, с", "Кадр, мс", "GPU, мс", "До показа, мс"]
                } else {
                    ["Time, s", "Frame, ms", "GPU, ms", "Display, ms"]
                } {
                    ui.strong(h);
                }
                ui.end_row();
                for spike in &m.worst {
                    ui.label(format!("{:.3}", spike.timestamp_seconds));
                    ui.label(format!("{:.2}", spike.frametime_ms));
                    for value in [spike.gpu_ms, spike.display_ms] {
                        ui.label(value.map_or_else(|| "—".into(), |v| format!("{v:.2}")));
                    }
                    ui.end_row();
                }
            });
        }
    }

    fn clear_analysis(&mut self) {
        self.timings = None;
        self.benchmark_frames = None;
        self.benchmark_summary = None;
        self.benchmark_error = None;
    }

    fn start_benchmark_capture(&mut self) {
        let Some(index) = self.benchmark_selected_process else {
            self.capture_status = Some("Select a running process first.".to_owned());
            return;
        };
        let Some(process) = self.benchmark_processes.get(index).cloned() else {
            self.capture_status = Some("Selected process is no longer available.".to_owned());
            return;
        };
        let executable = self.presentmon_executable.trim().to_owned();
        let output = if self.capture_output.trim().is_empty() {
            match unix_ms() {
                Ok(now) => format!("winopt-capture-{}-{now}.csv", std::process::id()),
                Err(e) => {
                    self.capture_status = Some(e);
                    return;
                }
            }
        } else {
            self.capture_output.trim().to_owned()
        };
        if executable.is_empty() {
            self.capture_status =
                Some("Select the Intel PresentMon console executable.".to_owned());
            return;
        }
        self.capture_status = Some(format!(
            "{} · {} (PID {})",
            self.tr(
                "Проверка PresentMon и запись",
                "Checking PresentMon and recording"
            ),
            process.name,
            process.pid
        ));
        self.active_capture = Some(capture::Job::start(
            executable,
            output,
            process,
            self.capture_duration,
        ));
        self.capture_running = true;
    }

    fn stop_benchmark_capture(&mut self) {
        if let Some(capture) = &self.active_capture {
            capture.cancel();
            self.capture_status = Some(self.tr("Остановка записи…", "Stopping recording…").into());
        }
    }

    fn process_picker(&mut self, ui: &mut egui::Ui) {
        if ui
            .button(self.tr("Обновить список процессов", "Refresh running processes"))
            .clicked()
        {
            self.refresh_benchmark_processes();
        }
        let hint = self.tr("Название игры или PID", "Game name or PID");
        ui.add(egui::TextEdit::singleline(&mut self.process_filter).hint_text(hint));
        let query = self.process_filter.trim().to_lowercase();
        egui::ScrollArea::vertical()
            .max_height(180.0)
            .show(ui, |ui| {
                for (index, process) in self.benchmark_processes.iter().enumerate() {
                    if !query.is_empty()
                        && !process.name.to_lowercase().contains(&query)
                        && process.pid.to_string() != query
                    {
                        continue;
                    }
                    let selected = self.benchmark_selected_process == Some(index);
                    if ui
                        .selectable_label(selected, format!("{}  ·  {}", process.name, process.pid))
                        .on_hover_text(&process.executable)
                        .clicked()
                    {
                        self.sweep.reset_background();
                        self.benchmark_selected_process = Some(index);
                    }
                }
            });
    }
    fn benchmark(&mut self, ui: &mut egui::Ui) {
        if !self.loaded_apps && self.pending.is_none() {
            self.refresh_benchmark_processes();
        }
        self.introduction(ui, self.tr("Выберите игру для записи или перетащите сюда готовый файл PresentMon (.csv или .json).","Choose a running game or drop a PresentMon capture here (.csv or .json)."));
        if self.automatic_active() {
            ui.label(self.tr(
                "Для новой записи выключите активный профиль в разделе «Оптимизация».",
                "Stop optimization before starting a new capture.",
            ));
        }
        if !self.capture_running
            && self.pending.is_none()
            && let Some(path) = ui
                .ctx()
                .input(|i| i.raw.dropped_files.first().and_then(|f| f.path.clone()))
        {
            if path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("csv") || e.eq_ignore_ascii_case("json"))
            {
                self.benchmark_path = path.display().to_string();
                self.benchmark_pid.clear();
                self.benchmark_chain.clear();
                self.import_capture();
            } else {
                self.benchmark_error = Some(
                    self.tr(
                        "Выберите запись CSV или JSON.",
                        "Select a CSV or JSON capture.",
                    )
                    .into(),
                );
            }
        }
        egui::CollapsingHeader::new(self.localizer.text(TextKey::HelpBenchmark))
            .default_open(false)
            .show(ui, |ui| {
                ui.label(self.localizer.text(TextKey::HelpBenchmarkText));
            });
        egui::CollapsingHeader::new(self.localizer.text(TextKey::HelpMetrics))
            .default_open(false)
            .show(ui, |ui| {
                ui.label(self.localizer.text(TextKey::HelpMetricsText));
            });
        ui.add_space(8.);
        ui.heading(self.tr("Запись игры", "Game capture"));
        let presentmon_diagnostic = diagnose_presentmon_elevation(&self.presentmon_executable);
        if let Some(blocker) = &presentmon_diagnostic.exact_blocker {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                if self.localizer.language() == Language::Russian {
                    "Для записи через PresentMon требуются права администратора.".to_string()
                } else {
                    format!("Capture unavailable: {blocker}")
                },
            );
            ui.label(self.tr(
                "Загрузить готовую запись можно без повышения прав.",
                "No elevation was requested silently.",
            ));
        } else {
            ui.label(self.tr(
                "Проверка прав пройдена.",
                "PresentMon capture process is elevated.",
            ));
        }
        self.process_picker(ui);
        if let Some(process) = self
            .benchmark_selected_process
            .and_then(|i| self.benchmark_processes.get(i))
        {
            ui.strong(format!("{} · PID {}", process.name, process.pid));
            if ui
                .button(self.tr("Перейти к подбору схемы", "Compare power plans"))
                .clicked()
            {
                self.manual = !self.automatic_active();
                self.selected_section = Section::Optimizer;
            }
        }
        let missing = !crate::recorder::available(self.presentmon_executable.trim());
        let options = egui::CollapsingHeader::new(self.tr(
            "Где находится PresentMon и куда сохранить запись",
            "PresentMon and recording location",
        ))
        .default_open(missing || self.prefs.expert);
        if missing {
            ui.label(self.tr(
                "Укажите файл PresentMon для новой записи.",
                "Select the PresentMon executable to record.",
            ));
        }
        options.show(ui, |ui| {
            self.recorder_choice(ui);
            design::field(
                ui,
                self.tr("Файл для записи CSV", "Capture CSV"),
                &mut self.capture_output,
            );
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(self.tr("Длительность, с", "Duration, s"));
            ui.add(egui::DragValue::new(&mut self.capture_duration).range(1..=3600));
            if ui
                .add_enabled(
                    !self.busy()
                        && !self.automatic_active()
                        && !self.capture_running
                        && !missing
                        && presentmon_diagnostic.exact_blocker.is_none()
                        && self.benchmark_selected_process.is_some(),
                    egui::Button::new(self.tr("Начать запись", "Start capture")),
                )
                .clicked()
            {
                self.start_benchmark_capture();
            }
            if ui
                .add_enabled(
                    self.capture_running,
                    egui::Button::new(self.tr("Остановить запись", "Stop capture")),
                )
                .clicked()
            {
                self.stop_benchmark_capture();
            }
        });
        if let Some(status) = &self.capture_status {
            ui.label(status);
        }
        ui.add_space(12.);
        ui.heading(self.tr("Анализ записи", "Analyze capture"));
        let mut changed = design::field(
            ui,
            self.tr("Файл PresentMon", "PresentMon file"),
            &mut self.benchmark_path,
        );
        ui.collapsing(self.tr("Выбор процесса и цепочки вывода", "Process and swap chain selection"), |ui| {
            ui.small(self.tr(
                "Если в файле несколько потоков, укажите ProcessID и при необходимости SwapChainAddress из записи.",
                "For a file with multiple streams, enter the recorded ProcessID and, if needed, SwapChainAddress.",
            ));
            ui.horizontal_wrapped(|ui| {
                ui.label("ProcessID");
                changed |= ui.add(egui::TextEdit::singleline(&mut self.benchmark_pid).desired_width(80.)).changed();
                ui.label("SwapChainAddress");
                changed |= ui.add(egui::TextEdit::singleline(&mut self.benchmark_chain).desired_width(140.)).changed();
            });
        });
        if changed {
            self.clear_analysis();
        }
        if ui
            .button(self.tr("Проанализировать запись", "Summarize measured file"))
            .clicked()
        {
            self.import_capture();
        }
        if let Some(error) = &self.benchmark_error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        if let Some(summary) = &self.benchmark_summary {
            ui.label(format!(
                "{}: {}",
                self.localizer.text(TextKey::MeasuredFrames),
                summary.frame_count
            ));
            ui.label(format!(
                "{}: {:.2}",
                self.localizer.text(TextKey::AverageFps),
                summary.average_fps
            ));
            ui.label(format!(
                "{}: {:.2}",
                self.localizer.text(TextKey::MedianFps),
                summary.median_fps
            ));
            ui.label(format!(
                "{}: {:.2}",
                self.localizer.text(TextKey::Low1Fps),
                summary.one_percent_low_fps
            ));
            ui.label(format!(
                "{}: {:.2}",
                self.localizer.text(TextKey::Low01Fps),
                summary.point_one_percent_low_fps
            ));
            ui.label(format!(
                "{}: {:.2}",
                self.localizer.text(TextKey::P95Frametime),
                summary.p95_frametime_ms
            ));
            ui.label(format!(
                "{}: {:.2}",
                self.localizer.text(TextKey::P99Frametime),
                summary.p99_frametime_ms
            ));
            ui.label(format!(
                "{}: {:.3}",
                self.localizer.text(TextKey::FrametimeVariance),
                summary.frametime_variance_ms2
            ));
            ui.label(format!(
                "{}: {:.2} s",
                self.localizer.text(TextKey::Elapsed),
                summary.elapsed_seconds
            ));
            if let Some(t) = &self.timings {
                let ru = self.localizer.language() == Language::Russian;
                ui.separator();
                ui.strong(if ru {
                    "Задержки по этапам, мс"
                } else {
                    "Stage timings, ms"
                });
                egui::Grid::new("timing_report")
                    .striped(true)
                    .show(ui, |ui| {
                        for label in ["", "P50", "P95", "P99", if ru { "Кадры" } else { "Frames" }]
                        {
                            ui.label(label);
                        }
                        ui.end_row();
                        for (label, data) in [
                            (
                                if ru {
                                    "Present › показ"
                                } else {
                                    "Present to display"
                                },
                                &t.present_to_display,
                            ),
                            (
                                if ru {
                                    "До конца рендера"
                                } else {
                                    "Present to render complete"
                                },
                                &t.present_to_render_complete,
                            ),
                            (
                                if ru {
                                    "CPU › показ"
                                } else {
                                    "CPU to display"
                                },
                                &t.cpu_to_display,
                            ),
                            (
                                if ru {
                                    "Клик › показ"
                                } else {
                                    "Click to photon"
                                },
                                &t.click_to_photon,
                            ),
                            (
                                if ru {
                                    "Ввод › показ"
                                } else {
                                    "Input to photon"
                                },
                                &t.input_to_photon,
                            ),
                            ("GPU", &t.gpu),
                            (if ru { "Работа GPU" } else { "GPU busy" }, &t.gpu_busy),
                            (
                                if ru {
                                    "Ожидание GPU"
                                } else {
                                    "GPU wait"
                                },
                                &t.gpu_wait,
                            ),
                            (if ru { "Работа CPU" } else { "CPU busy" }, &t.cpu_busy),
                            (
                                if ru {
                                    "Ожидание CPU"
                                } else {
                                    "CPU wait"
                                },
                                &t.cpu_wait,
                            ),
                            (
                                if ru {
                                    "Задержка GPU"
                                } else {
                                    "GPU latency"
                                },
                                &t.gpu_latency,
                            ),
                            (
                                if ru {
                                    "Интервал показа"
                                } else {
                                    "Display interval"
                                },
                                &t.between_display_change,
                            ),
                            ("Present API", &t.present_api),
                        ] {
                            ui.label(label);
                            if let Some(d) = data {
                                for x in [d.p50_ms, d.p95_ms, d.p99_ms] {
                                    ui.label(format!("{x:.2}"));
                                }
                                ui.label(format!("{}/{}", d.count, t.frames));
                            } else {
                                ui.label("—");
                            }
                            ui.end_row();
                        }
                    });
                ui.small(if ru {
                    "Данные о вводе доступны только для зарегистрированных событий. Программные измерения не включают весь аппаратный путь."
                } else {
                    "Input samples cover recorded events only. Software timing excludes part of the hardware path."
                });
            }
            self.frametime_plot(ui);
            ui.label(self.tr(
                "Сводка получена из выбранного файла.",
                "Summary from the selected file.",
            ));
        } else if self.benchmark_error.is_none() {
            ui.label(self.tr(
                "Запись PresentMon не загружена.",
                "No PresentMon measurement has been loaded.",
            ));
        }
    }

    fn optimizer(&mut self, ui: &mut egui::Ui) {
        let russian_ui = self.localizer.language() == Language::Russian;
        if self.benchmark_selected_process.is_none() {
            self.introduction(ui, self.localizer.text(TextKey::OptimizerDescription));
        } else if !self.busy()
            && self.sweep.check_open()
            && ui
                .button(self.tr("К проверке профиля", "Back to profile test"))
                .clicked()
        {
            self.manual = false;
            self.custom_app = false;
            return;
        }
        egui::CollapsingHeader::new(self.localizer.text(TextKey::HelpOptimizer))
            .default_open(false)
            .show(ui, |ui| {
                ui.label(self.localizer.text(TextKey::HelpOptimizerText));
            });
        self.sweep_controls(ui);
        if self.busy() {
            return;
        }
        let ru = self.localizer.language() == Language::Russian;
        ui.add_space(12.);
        ui.heading(self.tr("Схемы питания Windows", "Windows power plans"));
        if ui
            .button(if ru {
                "Обновить список схем"
            } else {
                "Refresh power plans"
            })
            .clicked()
        {
            self.power_approved = false;
            self.work(get_state, |app, result| match result {
                Ok(state) => {
                    app.power_status = Some(state);
                    app.power_error = None;
                }
                Err(e) => app.power_error = Some(e.to_string()),
            });
        }
        match &self.power_status {
            Some(state) => {
                match state.installed(winopt_power::BALANCED_GUID) {
                    Some(plan) if plan.active => {
                        ui.label(if ru {
                            "Сбалансированная схема уже активна."
                        } else {
                            "Balanced is already active."
                        });
                    }
                    Some(plan) => {
                        if ui
                            .button(if ru {
                                "Выбрать сбалансированную схему"
                            } else {
                                "Select Balanced"
                            })
                            .clicked()
                        {
                            self.power_target_guid.clone_from(&plan.guid);
                            self.power_approved = false;
                        }
                    }
                    None => {
                        ui.label(if ru {
                            "Стандартная сбалансированная схема отсутствует."
                        } else {
                            "The standard Balanced plan is unavailable."
                        });
                    }
                }
                for plan in &state.plans {
                    let label = if plan.active {
                        format!("{} · {}", plan.name, self.tr("активна", "active"))
                    } else {
                        plan.name.to_owned()
                    };
                    if ui
                        .selectable_label(self.power_target_guid == plan.guid, label)
                        .clicked()
                    {
                        self.power_target_guid.clone_from(&plan.guid);
                        self.power_approved = false;
                    }
                }
            }
            None => {
                ui.label(if ru {
                    "Не удалось получить список схем."
                } else {
                    "Power-plan state is unavailable."
                });
            }
        }
        ui.add_space(12.);
        if design::field(
            ui,
            self.tr("GUID схемы", "Target GUID"),
            &mut self.power_target_guid,
        ) {
            self.power_approved = false;
        }
        if design::field(
            ui,
            self.tr("База восстановления", "Transaction database"),
            &mut self.power_database_path,
        ) {
            self.power_approved = false;
            self.profile_approved = false;
        }
        let mut id = self.power_transaction_id.clone().unwrap_or_default();
        if design::field(ui, self.tr("Номер операции", "Transaction ID"), &mut id) {
            self.power_approved = false;
            self.power_transaction_id = (!id.trim().is_empty()).then(|| id.trim().to_owned());
        }
        ui.checkbox(
            &mut self.power_approved,
            if ru {
                "Разрешаю изменение или восстановление параметра питания"
            } else {
                "I approve changing or restoring this power setting"
            },
        );
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    self.power_approved && !self.power_target_guid.trim().is_empty(),
                    egui::Button::new(self.tr("Применить выбранную схему", "Apply selected plan")),
                )
                .clicked()
            {
                self.confirm = Some(Action::Power);
            }
            if ui
                .add_enabled(
                    self.power_approved && self.power_transaction_id.is_some(),
                    egui::Button::new(self.tr("Восстановить по номеру", "Restore by ID")),
                )
                .clicked()
            {
                self.confirm = Some(Action::RestorePower);
            }
        });
        if let Some(error) = &self.power_error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        ui.separator();
        if !self.prefs.expert {
            return;
        }
        ui.heading(self.tr(
            "Предварительный отбор без изменений",
            "Automatic candidate assessment (read-only)",
        ));
        ui.label(
            if russian_ui{"Оценка показывает совместимость без применения изменений."}else{"This GUI section evaluates candidate eligibility only. It never applies a system change."},
        );
        ui.checkbox(
            &mut self.automatic_enabled,
            if russian_ui {
                "Включить оценку доступных вариантов"
            } else {
                "Enable read-only automatic candidate assessment"
            },
        );
        ui.horizontal_wrapped(|ui| {
            ui.label(self.tr("Ограничения", "Safety:"));
            ui.selectable_value(
                &mut self.automatic_policy,
                AutomaticSafetyPolicy::Conservative,
                if russian_ui {
                    "Осторожный"
                } else {
                    "Conservative"
                },
            );
            ui.selectable_value(
                &mut self.automatic_policy,
                AutomaticSafetyPolicy::LowRisk,
                if russian_ui {
                    "Низкий риск"
                } else {
                    "Low risk"
                },
            );
            ui.selectable_value(
                &mut self.automatic_policy,
                AutomaticSafetyPolicy::Balanced,
                if russian_ui {
                    "Баланс"
                } else {
                    "Balanced"
                },
            );
        });
        if ui
            .button(self.tr(
                "Проверить варианты",
                "Assess candidates (no system changes)",
            ))
            .clicked()
        {
            let context = AdaptiveHardwareContext {
                cpu_vendor: self.hardware.cpu.vendor.clone(),
                logical_processors: self.hardware.cpu.logical_processors,
                physical_cores: self.hardware.cpu.physical_cores,
                memory_gib: self.hardware.memory.total_bytes / (1024 * 1024 * 1024),
                gpu_vendor: match self.latest().and_then(|reading| reading.gpu.as_ref()) {
                    Some(GpuProbeResult::Available(adapters)) => {
                        let mut vendors: Vec<_> = adapters
                            .iter()
                            .map(|gpu| format!("{:?}", gpu.vendor))
                            .collect();
                        vendors.sort();
                        vendors.dedup();
                        vendors.join(", ")
                    }
                    _ => "Unknown".to_owned(),
                },
                ac_power: None,
            };
            let active = self
                .power_status
                .as_ref()
                .and_then(|state| state.active_guid.clone())
                .unwrap_or_else(|| "unknown".to_owned());
            let candidates = winopt_optimizer::adaptive_candidates(&context, &active, &[]);
            let assessment = assess_automatic(
                self.automatic_enabled,
                self.automatic_policy,
                &candidates,
                &[],
            );
            self.automatic_status_text = Some(format!(
                "{} Eligible: {}; excluded: {}. This action is read-only. For a measured automatic power-plan sweep, use WinOpt.exe --diag --automatic-run with explicit approval and a measured workload.",
                assessment.message,
                assessment.eligible_candidate_ids.join(", "),
                assessment.excluded_candidate_ids.join(", ")
            ));
        }
        if let Some(status) = &self.automatic_status_text {
            ui.label(status);
        }
        ui.label(self.tr(
            "При восстановлении проверяются сохранённые значения и текущая схема.",
            "Restore actions check the saved transaction and the current plan.",
        ));
    }

    #[cfg(windows)]
    fn startup_control(&mut self, ui: &mut egui::Ui) {
        let russian = self.localizer.language() == Language::Russian;
        let can_change_startup = self.tray.is_some() || self.startup_enabled;
        let mut desired = self.startup_enabled;
        let label = if russian {
            "Запускать WinOpt вместе с Windows (в свёрнутом виде)"
        } else {
            "Start WinOpt with Windows (hidden in the tray)"
        };
        if ui
            .add_enabled(can_change_startup, egui::Checkbox::new(&mut desired, label))
            .changed()
        {
            match startup::set_enabled(desired) {
                Ok(status) => {
                    self.startup_enabled = status.enabled;
                    self.startup_status_text =
                        status.warning(self.localizer.language() == Language::Russian);
                }
                Err(error) => {
                    self.startup_enabled = startup::status()
                        .map(|status| status.enabled)
                        .unwrap_or(false);
                    self.startup_status_text = Some(error);
                }
            }
        }

        if let Some(status) = &self.startup_status_text {
            if status.contains("os error 5") {
                ui.colored_label(ui.visuals().warn_fg_color,self.tr("Windows запретила доступ к автозапуску. Вы можете запускать WinOpt вручную.","Windows denied startup access. You can still start WinOpt manually.")).on_hover_text(status);
            } else {
                ui.colored_label(ui.visuals().warn_fg_color, status);
            }
        }
        if self.tray.is_none() {
            ui.label(if russian {
                "Автозапуск недоступен, пока не удалось создать значок системного трея."
            } else {
                "Startup cannot be enabled until the system-tray icon can be created."
            });
        }
    }
    fn settings(&mut self, ui: &mut egui::Ui) {
        let russian_ui = self.localizer.language() == Language::Russian;
        if self.prefs.expert {
            self.introduction(ui, self.localizer.text(TextKey::SettingsDescription));
            egui::CollapsingHeader::new(self.localizer.text(TextKey::HelpRegistry))
                .default_open(false)
                .show(ui, |ui| {
                    ui.label(self.localizer.text(TextKey::HelpRegistryText));
                });
        }
        ui.heading(self.tr("Мониторинг", "Monitoring"));
        design::switch(ui,
            &mut self.prefs.live_gpu,
            if russian_ui {"Показывать показатели видеокарты"} else {"Poll GPU during live monitoring"},
        ).on_hover_text(self.tr("На ноутбуке запрос датчиков может разбудить дискретную видеокарту. Ручная диагностика доступна отдельно.", "Reading sensors may wake a laptop's discrete GPU. Manual diagnostics remain available."));
        design::switch(
            ui,
            &mut self.prefs.slow,
            if russian_ui {
                "Обновлять показатели каждые 10 секунд вместо 2"
            } else {
                "Sample every 10 seconds instead of 2"
            },
        );
        if self.prefs.expert {
            design::switch(
                ui,
                &mut self.prefs.pause_unfocused,
                if russian_ui {
                    "Приостанавливать мониторинг при переходе в игру или другое окно"
                } else {
                    "Pause monitoring when another app has focus"
                },
            );
        }
        ui.label(self.tr("Во время записи кадров и при сворачивании окна мониторинг приостанавливается автоматически.","Monitoring pauses during frame capture and while minimized."));
        if self.prefs.expert {
            ui.separator();
            ui.heading(self.localizer.text(TextKey::Language));
            ui.horizontal_wrapped(|ui| {
                if ui
                    .selectable_label(
                        self.localizer.language() == Language::Russian,
                        self.localizer.text(TextKey::Russian),
                    )
                    .clicked()
                {
                    let _ = self.localizer.set_language(Language::Russian);
                }
                if ui
                    .selectable_label(
                        self.localizer.language() == Language::English,
                        self.localizer.text(TextKey::English),
                    )
                    .clicked()
                {
                    let _ = self.localizer.set_language(Language::English);
                }
            });
            ui.separator();
            ui.heading(self.tr("Параметр реестра", "Registry setting"));
            if self.automatic_active() {
                ui.label(self.tr(
                    "Перед изменением реестра выключите активный профиль оптимизации.",
                    "Stop optimization before editing the registry.",
                ));
            } else {
                let tr = |ru, en| if russian_ui { ru } else { en };
                for (label, field) in [
                    (tr("Раздел", "Hive"), &mut self.registry_hive),
                    (tr("Путь", "Key"), &mut self.registry_key),
                    (
                        tr("Имя параметра", "Value name"),
                        &mut self.registry_value_name,
                    ),
                    (tr("Тип", "Type"), &mut self.registry_kind),
                    (
                        tr("Новое значение", "Proposed value"),
                        &mut self.registry_value,
                    ),
                    (tr("База данных", "Database"), &mut self.registry_database),
                ] {
                    if design::field(ui, label, field) {
                        self.registry_approved = false;
                    }
                }
                ui.checkbox(
                    &mut self.registry_approved,
                    if russian_ui {
                        "Разрешаю эту операцию с реестром"
                    } else {
                        "I approve this Registry operation"
                    },
                );
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .button(self.tr("Проверить значение", "Inspect value"))
                        .clicked()
                    {
                        self.run_action(None);
                    }
                    if ui
                        .add_enabled(
                            self.registry_approved,
                            egui::Button::new(self.tr("Записать значение", "Apply value")),
                        )
                        .clicked()
                    {
                        self.confirm = Some(Action::Registry);
                    }
                    if ui
                        .add_enabled(
                            self.registry_approved && self.registry_transaction_id.is_some(),
                            egui::Button::new(self.tr("Восстановить значение", "Restore value")),
                        )
                        .clicked()
                    {
                        self.confirm = Some(Action::RestoreRegistry);
                    }
                });
                if let Some(status) = &self.registry_status_text {
                    ui.label(status);
                }
            }
        }
        #[cfg(windows)]
        {
            ui.separator();
            let russian = self.localizer.language() == Language::Russian;
            ui.heading(if russian {
                "Запуск вместе с Windows"
            } else {
                "Startup and system tray"
            });
            ui.label(if russian {
                "При закрытии окна WinOpt продолжает работать в трее. Чтобы полностью выйти, откройте меню значка рядом с часами."
            } else {
                "At Windows sign-in, WinOpt starts with its window hidden and stays available from the tray. Closing the window hides it; Exit WinOpt in the tray menu fully quits the application."
            });

            if let Some(error) = &self.tray_status_text {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }

            self.startup_control(ui);
        }

        #[cfg(not(windows))]
        {
            ui.separator();
            ui.label(
                "Windows startup and system-tray integration are available on Windows builds.",
            );
        }
    }

    fn history(&self, ui: &mut egui::Ui) {
        design::muted(
            ui,
            self.tr(
                "Последние 60 измерений текущей серии. Время указано в UTC.",
                "Latest 60 samples in this series. Times are UTC.",
            ),
        );
        if self.readings.is_empty() {
            ui.label(self.empty());
            return;
        }
        let compact = ui.available_width() < 530.;
        egui::Grid::new("log")
            .striped(true)
            .spacing([16., 10.])
            .show(ui, |ui| {
                for label in [
                    "UTC",
                    "CPU",
                    self.tr("Доступно / всего", "Available / total"),
                ] {
                    design::muted(ui, label);
                }
                ui.end_row();
                for r in self.readings.iter().rev() {
                    let ts = r
                        .sampled_at
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs();
                    ui.monospace(format!(
                        "{:02}:{:02}:{:02}",
                        ts / 3600 % 24,
                        ts / 60 % 60,
                        ts % 60
                    ))
                    .on_hover_text(format!("{ts} UTC"));
                    match &r.telemetry {
                        Ok(s) => {
                            ui.monospace(format!("{:5.1}%", s.cpu.usage_percent));
                            let a = s.memory.available_bytes / 1048576;
                            let b = s.memory.total_bytes / 1048576;
                            ui.monospace(if compact {
                                format!("{a}/{b} MiB")
                            } else {
                                format!("{a:6} / {b:6} MiB")
                            });
                        }
                        Err(e) => {
                            ui.label("—");
                            ui.label("—").on_hover_text(e);
                        }
                    }
                    ui.end_row();
                }
            });
    }
    fn restore_center(&mut self, ui: &mut egui::Ui) {
        if self.automatic_active() {
            ui.label(self.tr(
                "Перед восстановлением остановите оптимизацию.",
                "Stop optimization before restoring.",
            ));
            if ui
                .button(self.tr("К оптимизации", "Open optimization"))
                .clicked()
            {
                self.selected_section = Section::Optimizer;
            }
            return;
        }
        if let Ok(path) = pilot::journal() {
            let quick = path.display().to_string();
            ui.horizontal_wrapped(|ui| {
                for (path, label) in [
                    (quick, self.tr("Автооптимизация", "Automatic changes")),
                    (
                        simple::database(),
                        self.tr("Ручные изменения", "Manual changes"),
                    ),
                ] {
                    if ui
                        .selectable_label(path == self.restore_database_path, label)
                        .clicked()
                    {
                        self.restore_database_path = path;
                        self.restore_report = None;
                        self.restore_error = None;
                    }
                }
            });
        }
        if self.prefs.expert {
            self.introduction(ui, self.localizer.text(TextKey::RestoreDescription));
            if design::field(
                ui,
                self.tr("База восстановления", "Transaction database"),
                &mut self.restore_database_path,
            ) {
                self.restore_report = None;
                self.restore_error = None;
            }
        } else {
            ui.label(self.tr(
                "Если работа WinOpt прервалась, проверьте, остались ли изменения Windows.",
                "Check for changes left after an interruption.",
            ));
        }
        if ui
            .button(self.tr(
                "Проверить незавершённые операции",
                "Inspect pending records (read-only)",
            ))
            .clicked()
        {
            self.inspect_history(None);
        }
        if let Some(error) = &self.restore_error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        let ru = self.localizer.language() == Language::Russian;
        let mut close_intent = None;
        if let Some(report) = &self.restore_report {
            if report.has_pending_transactions() {
                for transaction in &report.pending_transactions {
                    ui.group(|ui| {
                        ui.label(format!(
                            "{} — {:?}",
                            transaction.intent.transaction_id, transaction.state
                        ));
                        ui.label(&transaction.intent.description);
                        let id = &transaction.intent.transaction_id;
                        if report.closable_intents.contains(id) {
                            ui.label(if ru {"Нет записанного плана или снимка. Закрытие меняет только журнал."} else {"No recorded plan or snapshot. Closing updates history only."});
                            if ui.button(if ru {"Закрыть пустую заявку"} else {"Close empty intent"}).clicked() {
                                close_intent = Some(id.clone());
                            }
                        } else if let Some(newer) = report.blocked_by_newer.get(id) {
                            ui.label(if ru {format!("Сначала проверьте более позднее изменение этого параметра · {newer}")} else {format!("Review the newer change to this setting first · {newer}")});
                        } else if !report.reviewable_restores.contains(id) {
                            ui.label(if ru {"История неполная или формат операции не поддерживается. Доступен только просмотр."} else {"Incomplete history or unsupported operation. Review only."});
                        } else if let [op] = transaction.operations.as_slice() {
                            if op.setting_id==winopt_power::epp::CLASS_KEY {
                                let boost=op.original_value.as_array().is_some_and(|a| a.len()==3);
                                ui.label(match (ru,boost){
                                   (true,true)=>"От сети · [EPP класса 0, EPP класса 1, Boost]",
                                   (true,false)=>"От сети · [EPP класса 0, EPP класса 1]",
                                   (false,true)=>"AC · [Class 0 EPP, class 1 EPP, Boost]",
                                   (false,false)=>"AC · [Class 0 EPP, class 1 EPP]",
                                });
                            }
                            if op.setting_id==winopt_power::boost::KEY {
                                ui.label(if ru {"Сбалансированная · от сети [EPP, режим Boost]"}else{"Balanced · AC [EPP, Boost mode]"});
                            }
                            if op.setting_id==winopt_power::epp::KEY {
                                ui.label(if ru {"Balanced · предпочтение энергосбережения CPU от сети"}else{"Balanced · CPU energy preference on AC"});
                            }
                            ui.label(format!("{} › {}", op.original_value, op.proposed_value));
                            if ui
                                .button(if ru {
                                    "Перейти к подтверждению отката"
                                } else {
                                    "Review restore"
                                })
                                .clicked()
                            {
                                if winopt_recovery::restore::is_power_operation(&op.setting_id) {
                                    self.power_database_path =
                                        self.restore_database_path.trim().to_owned();
                                    self.power_transaction_id =
                                        Some(transaction.intent.transaction_id.clone());
                                    self.power_approved = false;
                                    self.profile_approved = false;
                                    if self.prefs.expert {self.manual=true; self.selected_section=Section::Optimizer;}else{self.confirm=Some(Action::RestorePower);}
                                } else if op.setting_id.starts_with("registry:") {
                                    self.registry_database =
                                        self.restore_database_path.trim().to_owned();
                                    self.registry_transaction_id =
                                        Some(transaction.intent.transaction_id.clone());
                                    self.registry_approved = false;
                                    self.prefs.expert = true;
                                    self.selected_section = Section::Settings;
                                }
                            }
                        }
                        ui.label(format!(
                            "{} {}",if ru {"Сохранено снимков:"}else{"Recorded snapshots:"},
                            transaction.snapshots.len()
                        ));
                    });
                }
            } else {
                ui.label(self.tr(
                    "Незавершённых операций нет.",
                    "No pending transactions were found in the inspected database.",
                ));
            }
            ui.label(self.tr(
                "Просмотр не меняет настройки Windows.",
                "Detection only: no restore operation was performed.",
            ));
        } else if self.prefs.expert && self.restore_error.is_none() {
            ui.label(self.tr(
                "Откройте базу с историей изменений.",
                "No transaction database has been opened.",
            ));
        }

        if close_intent.is_some() {
            self.inspect_history(close_intent);
        }
    }
    fn frametime_plot(&self, ui: &mut egui::Ui) {
        let Some(frames) = &self.benchmark_frames else {
            ui.label(self.localizer.text(TextKey::NoMeasurement));
            return;
        };
        if frames.is_empty() {
            ui.label(self.localizer.text(TextKey::NoMeasurement));
            return;
        }
        let budget = ui.available_width().max(128.) as usize;

        ui.strong(self.localizer.text(TextKey::FrametimeGraph));
        let color = design::colors(ui).blue;
        Plot::new("winopt-frametime")
            .height(220.0)
            .allow_zoom(true)
            .allow_drag(true)
            .show(ui, |plot_ui| {
                let bounds = plot_ui.plot_bounds();
                let (start, end) = if plot_ui.auto_bounds().x {
                    (0, frames.len())
                } else {
                    (
                        (bounds.min()[0].floor() as usize)
                            .saturating_sub(1)
                            .min(frames.len()),
                        (bounds.max()[0].ceil() as usize)
                            .saturating_add(2)
                            .min(frames.len()),
                    )
                };
                let mut points = charts::envelope(end.saturating_sub(start), budget, |i| {
                    frames[start + i].frame_time_ms
                });
                for point in &mut points {
                    point[0] += start as f64;
                }
                plot_ui.line(
                    Line::new(points)
                        .width(1.5_f32)
                        .color(color)
                        .name("Frametime (ms)"),
                );
            });
    }
}

impl eframe::App for WinOptApp {
    fn update(&mut self, context: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_work(context);
        self.poll_sweep();
        self.poll_auto(context);
        self.pilot.poll();
        if self
            .profile_editor
            .poll(self.localizer.language() == Language::Russian)
        {
            self.power_status = get_state().ok();
            self.power_approved = false;
            self.profile_approved = false;
        }
        if let Some(result) = self.active_capture.as_mut().and_then(capture::Job::poll) {
            self.capture_running = false;
            self.active_capture = None;
            self.capture_status = Some(match result {
                Ok(path) => {
                    self.benchmark_path = path;
                    self.benchmark_pid.clear();
                    self.benchmark_chain.clear();
                    self.clear_analysis();
                    self.tr(
                        "Запись завершена. Проверьте полученный CSV.",
                        "Recording finished. Check the output CSV.",
                    )
                    .into()
                }
                Err(error) => format!(
                    "{} · {error}",
                    self.tr("Запись не завершена", "Recording incomplete")
                ),
            });
        }
        self.refresh_readings();

        #[cfg(windows)]
        {
            if let Some(action) = self
                .tray
                .as_ref()
                .and_then(tray::TrayIntegration::poll_action)
            {
                match action {
                    tray::TrayAction::ShowWindow => {
                        self.hidden = false;
                        context.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                        context.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                        context.send_viewport_cmd(egui::ViewportCommand::Focus);
                    }
                    tray::TrayAction::ExitApplication => {
                        if self.pending.is_some() {
                            self.task_error = Some(
                                self.tr(
                                    "Дождитесь завершения операции перед выходом.",
                                    "Wait for the operation to finish before exiting.",
                                )
                                .into(),
                            );
                            return;
                        }
                        self.exit_requested = true;
                        context.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                }
            }

            let close_requested = context.input(|input| input.viewport().close_requested());
            if close_requested && self.pending.is_some() && self.tray.is_none() {
                context.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
            if close_requested && self.tray.is_some() && !self.exit_requested {
                context.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.hidden = true;
                context.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            }
        }

        let hidden = self.hidden || context.input(|i| i.viewport().minimized.unwrap_or(false));
        let busy = self.busy() || self.capture_running;
        let cadence = self
            .prefs
            .cadence(hidden, context.input(|i| i.focused), busy);
        if self.monitoring.configure(cadence, self.prefs.live_gpu) {
            self.readings.clear();
        }
        if hidden {
            if busy {
                context.request_repaint_after(Duration::from_secs(1));
            }
            return;
        }
        let before = self.prefs;
        let page_before = self.selected_section;
        self.shell(context);
        if self.selected_section != page_before {
            self.power_approved = false;
            self.registry_approved = false;
            self.profile_approved = false;
            context.request_repaint();
        }
        if before.live != self.prefs.live
            || before.live_gpu != self.prefs.live_gpu
            || before.slow != self.prefs.slow
        {
            context.request_repaint();
        }
        if self.pending.is_some() {
            context.request_repaint_after(Duration::from_millis(100));
            egui::Modal::new(egui::Id::new("working")).show(context, |ui| {
                ui.label(self.tr("Выполняется операция…", "Working…"));
            });
        }
        if before.dark != self.prefs.dark {
            design::install(context, self.prefs.dark);
        }
        if before != self.prefs {
            self.prefs_error = self.prefs.save().err().map(|e| e.to_string());
            context.request_repaint();
        }
        if !busy && (self.capture_running || self.busy()) {
            // Activate the capture pause immediately, even when live monitoring is off.
            context.request_repaint();
        }
        if self.capture_running
            || self.busy()
            || (self.selected_section == Section::Latency && self.diagnostics.job.is_some())
        {
            context.request_repaint_after(Duration::from_secs(1));
        }
    }
}

fn rollback_power_plan_gui(
    storage: &mut Storage,
    transaction_id: &str,
    original_value: &serde_json::Value,
    proposed_value: &serde_json::Value,
    timestamp: u64,
) -> Result<(), String> {
    winopt_recovery::restore::compensate_power(
        storage,
        transaction_id,
        original_value,
        proposed_value,
        timestamp,
    )
    .map(|_| ())
    .map_err(|e| e.to_string())
}

fn restore_record(database: &str, id: &str, power: bool) -> Result<(), String> {
    let _writer = winopt_recovery::writer::acquire().map_err(|e| e.to_string())?;
    let mut storage = Storage::open_for_restore(database).map_err(|e| e.to_string())?;
    winopt_recovery::restore::restore_saved(&mut storage, id, power, unix_ms()?)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

fn unix_ms() -> Result<u64, String> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| error.to_string())
        .and_then(|duration| u64::try_from(duration.as_millis()).map_err(|error| error.to_string()))
}

fn display_option<T: ToString>(value: Option<T>) -> String {
    value.map_or_else(|| "unknown".to_owned(), |value| value.to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
    Dashboard,
    Hardware,
    Cpu,
    Gpu,
    Memory,
    Storage,
    Latency,
    Benchmark,
    Optimizer,
    Profiles,
    Settings,
    History,
    RestoreCenter,
}

impl Section {
    const ALL: [Self; 13] = [
        Self::Dashboard,
        Self::Cpu,
        Self::Gpu,
        Self::Memory,
        Self::Storage,
        Self::Hardware,
        Self::Latency,
        Self::Benchmark,
        Self::History,
        Self::Optimizer,
        Self::Profiles,
        Self::RestoreCenter,
        Self::Settings,
    ];

    fn text_key(self) -> TextKey {
        match self {
            Self::Dashboard => TextKey::Dashboard,
            Self::Hardware => TextKey::Hardware,
            Self::Cpu => TextKey::Cpu,
            Self::Gpu => TextKey::Gpu,
            Self::Memory => TextKey::Memory,
            Self::Storage => TextKey::Storage,
            Self::Latency => TextKey::Latency,
            Self::Benchmark => TextKey::Benchmark,
            Self::Optimizer => TextKey::Optimizer,
            Self::Profiles => TextKey::Profiles,
            Self::Settings => TextKey::Settings,
            Self::History => TextKey::History,
            Self::RestoreCenter => TextKey::RestoreCenter,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigation_contains_each_requested_section() {
        assert_eq!(Section::ALL.len(), 13);
        let localizer = Localizer::new();
        let labels: Vec<_> = Section::ALL
            .iter()
            .map(|section| localizer.text(section.text_key()))
            .collect();
        assert_eq!(labels.len(), 13);
        assert!(labels.iter().all(|label| !label.is_empty()));
    }
}
