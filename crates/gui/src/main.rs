#[cfg(windows)]
mod startup;
mod sweep;
#[cfg(windows)]
mod tray;

use eframe::egui;
use egui_plot::{Line, Plot};
use std::{
    collections::VecDeque,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use sysinfo::{ProcessesToUpdate, System};
use tracing::info;
use winopt_benchmark::{
    FpsRecord, FrameRecord, PresentMonCapture, PresentMonFormat, TimingReport,
    diagnose_presentmon_elevation, read_timings,
};
use winopt_gpu::{GpuProbeResult, GpuSampler};
use winopt_hardware::HardwareReport;
use winopt_i18n::{Language, Localizer, TextKey};
use winopt_network::{NetworkObservation, NetworkSampler};
use winopt_optimizer::{AdaptiveHardwareContext, AutomaticSafetyPolicy, assess_automatic};
use winopt_osinfo::OsReport;
use winopt_power::{PowerPlanState, get_state, set_active};
use winopt_profiles::{built_in_profiles, load_profile, save_profile};
use winopt_recovery::{RecoveryReport, detect_pending};
use winopt_registry::{RegistryData, WindowsRegistry};
use winopt_rollback::TransactionIntent;
use winopt_storage::Storage;
use winopt_telemetry::{TelemetrySample, TelemetrySampler};

const HISTORY_LIMIT: usize = 60;
const SAMPLE_INTERVAL: Duration = Duration::from_secs(2);

fn main() -> eframe::Result<()> {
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

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_visible(!start_in_background),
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
    sampled_at: SystemTime,
    elapsed_seconds: f64,
    telemetry: Result<TelemetrySample, String>,
    gpu: GpuProbeResult,
    network: Result<NetworkObservation, String>,
}

#[derive(Clone)]
struct ProcessRow {
    pid: u32,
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
                    self.activity = Some(r)
                }
                Ok(Err(e)) => self.error = Some(e.to_string()),
                Err(_) => self.error = Some("Measurement stopped".into()),
            }
        }
        ui.heading(if ru {
            "Нагрузка и сеть"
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
                .button(if ru {
                    "Измерить нагрузку за 15 секунд"
                } else {
                    "Measure activity for 15 seconds"
                })
                .clicked()
            {
                self.error = None;
                self.activity = None;
                self.job = Some(thread::spawn(|| {
                    winopt_telemetry::activity::observe(15).map(Measurement::Activity)
                }));
            }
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
            for a in &c.adapters {
                ui.label(format!(
                    "{} · {} · {} Hz",
                    a.name.as_deref().unwrap_or("—"),
                    a.driver.as_deref().unwrap_or("—"),
                    value(a.refresh_hz.map(u64::from))
                ));
            }
            for d in &c.disks {
                ui.label(format!(
                    "{} · {} {}",
                    d.name,
                    if ru {
                        "Очередь диска"
                    } else {
                        "Disk queue"
                    },
                    value(d.queue)
                ));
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
struct WinOptApp {
    sweep: sweep::Sweep,
    diagnostics: Diagnostics,
    telemetry_thread: Option<JoinHandle<()>>,
    telemetry_shutdown: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    hidden: bool,
    dark: bool,
    expert: bool,
    live: bool,
    receiver: Receiver<TelemetryReading>,
    localizer: Localizer,
    readings: VecDeque<TelemetryReading>,
    selected_section: Section,
    hardware: HardwareReport,
    os: OsReport,
    restore_database_path: String,
    restore_report: Option<RecoveryReport>,
    restore_error: Option<String>,
    process_filter: String,
    benchmark_path: String,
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
    active_capture: Option<PresentMonCapture>,
    power_status: Option<PowerPlanState>,
    power_error: Option<String>,
    power_database_path: String,
    power_target_guid: String,
    power_approved: bool,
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
    profile_path: String,
    profile_status_text: Option<String>,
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
        let (sender, receiver) = mpsc::sync_channel(8);
        let telemetry_shutdown = Arc::new(AtomicBool::new(false));
        let paused = Arc::new(AtomicBool::new(start_in_background));
        let worker_paused = Arc::clone(&paused);
        let worker_shutdown = Arc::clone(&telemetry_shutdown);
        let telemetry_thread = thread::Builder::new()
            .name("winopt-telemetry".to_owned())
            .spawn(move || {
                while worker_paused.load(Ordering::Acquire) {
                    if worker_shutdown.load(Ordering::Acquire) {
                        return;
                    }
                    thread::park();
                }
                let mut sampler = match TelemetrySampler::new() {
                    Ok(sampler) => sampler,
                    Err(error) => {
                        let _ = sender.try_send(TelemetryReading {
                            sampled_at: SystemTime::now(),
                            elapsed_seconds: 0.0,
                            telemetry: Err(error.to_string()),
                            gpu: GpuProbeResult::Unavailable {
                                reason: "CPU and memory telemetry could not be initialized"
                                    .to_owned(),
                            },
                            network: Err("Network telemetry was not initialized".to_owned()),
                        });
                        return;
                    }
                };
                let mut gpu_sampler = GpuSampler::new();
                let mut network_sampler = NetworkSampler::new().ok();
                let started_at = Instant::now();
                let mut next_sample = Instant::now() + SAMPLE_INTERVAL;
                loop {
                    // Respect the cadence even if park_timeout wakes spuriously.
                    loop {
                        if worker_shutdown.load(Ordering::Acquire) {
                            return;
                        }
                        if worker_paused.load(Ordering::Acquire) {
                            thread::park();
                            next_sample = Instant::now();
                            continue;
                        }
                        let now = Instant::now();
                        if now >= next_sample {
                            break;
                        }
                        thread::park_timeout(next_sample.saturating_duration_since(now));
                    }
                    let reading = TelemetryReading {
                        sampled_at: SystemTime::now(),
                        elapsed_seconds: started_at.elapsed().as_secs_f64(),
                        telemetry: sampler.sample().map_err(|error| error.to_string()),
                        gpu: gpu_sampler.sample(),
                        network: network_sampler
                            .as_mut()
                            .map(|network| network.sample())
                            .ok_or_else(|| {
                                "Network telemetry provider could not be initialized".to_owned()
                            }),
                    };
                    if matches!(
                        sender.try_send(reading),
                        Err(mpsc::TrySendError::Disconnected(_))
                    ) {
                        break;
                    }
                    next_sample += SAMPLE_INTERVAL;
                    let now = Instant::now();
                    if next_sample <= now {
                        // Skip missed samples instead of issuing a burst that could disturb gameplay.
                        next_sample = now + SAMPLE_INTERVAL;
                    }
                }
            })?;

        let localizer = Localizer::new();

        #[cfg(windows)]
        let (tray, tray_status_text) = match tray::TrayIntegration::new() {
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

        Ok(Self {
            sweep: Default::default(),
            diagnostics: Diagnostics::default(),
            dark: true,
            expert: false,
            live: true,
            telemetry_thread: Some(telemetry_thread),
            telemetry_shutdown,
            paused,
            #[cfg(windows)]
            hidden: start_in_background && tray.is_some(),
            #[cfg(not(windows))]
            hidden: false,
            receiver,
            localizer,
            readings: VecDeque::with_capacity(HISTORY_LIMIT),
            selected_section: Section::Dashboard,
            hardware: HardwareReport::detect(),
            os: OsReport::detect(),
            restore_database_path: "winopt-transactions.db".into(),
            restore_report: None,
            restore_error: None,
            process_filter: String::new(),
            benchmark_path: String::new(),
            timings: None,
            benchmark_summary: None,
            benchmark_frames: None,
            benchmark_error: None,
            benchmark_processes: Vec::new(),
            benchmark_selected_process: None,
            presentmon_executable:
                r"C:\Program Files\NVIDIA Corporation\FrameViewSDK\bin\PresentMon_x64.exe"
                    .to_owned(),
            capture_output: "winopt-capture.csv".to_owned(),
            capture_duration: 60,
            capture_status: None,
            capture_running: false,
            active_capture: None,
            power_status: get_state().ok(),
            power_error: None,
            power_database_path: "winopt-transactions.db".into(),
            power_target_guid: String::new(),
            power_approved: false,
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
            profile_path: String::new(),
            profile_status_text: None,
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
        while let Ok(reading) = self.receiver.try_recv() {
            self.readings.push_back(reading);
            while self.readings.len() > HISTORY_LIMIT {
                self.readings.pop_front();
            }
        }
    }

    fn latest(&self) -> Option<&TelemetryReading> {
        self.readings.back()
    }

    fn heading(&self, ui: &mut egui::Ui, title: &str, description: &str) {
        ui.heading(title);
        ui.label(description);
        ui.add_space(8.0);
    }

    fn dashboard(&mut self, ui: &mut egui::Ui) {
        self.heading(
            ui,
            self.localizer.text(TextKey::Dashboard),
            self.localizer.text(TextKey::DashboardDescription),
        );
        let ru = self.localizer.language() == Language::Russian;
        if !self.live {
            ui.label(if ru {
                "Мониторинг приостановлен"
            } else {
                "Monitoring paused"
            });
        }
        ui.horizontal_wrapped(|ui| {
            if ui
                .button(if ru {
                    "Измерить нагрузку и сеть"
                } else {
                    "Measure activity and network"
                })
                .clicked()
            {
                self.selected_section = Section::Latency;
            }
            if ui
                .button(if ru {
                    "Проанализировать игру"
                } else {
                    "Analyze game"
                })
                .clicked()
            {
                self.selected_section = Section::Benchmark;
            }
            if ui
                .button(if ru {
                    "Подобрать схему питания"
                } else {
                    "Compare power plans"
                })
                .clicked()
            {
                self.selected_section = Section::Optimizer;
            }
        });
        ui.columns(3, |columns| {
            columns[0].group(|ui| {
                ui.strong(self.localizer.text(TextKey::Cpu));
                if let Some(Ok(sample)) = self.latest().map(|reading| &reading.telemetry) {
                    ui.heading(format!("{:.1}%", sample.cpu.usage_percent));
                    ui.label(format!(
                        "{}: {}",
                        self.localizer.text(TextKey::CpuUsage),
                        sample.cpu.logical_processors
                    ));
                } else {
                    ui.label(self.localizer.text(TextKey::WaitingForCpuMemory));
                }
            });
            columns[1].group(|ui| {
                ui.strong(self.localizer.text(TextKey::Memory));
                if let Some(Ok(sample)) = self.latest().map(|reading| &reading.telemetry) {
                    ui.heading(format!("{:.1}%", sample.memory.usage_percent));
                    ui.label(format!(
                        "{} / {} MiB",
                        sample.memory.used_bytes / (1024 * 1024),
                        sample.memory.total_bytes / (1024 * 1024)
                    ));
                    ui.label(format!(
                        "{}: {} MiB",
                        self.localizer.text(TextKey::MemoryAvailable),
                        sample.memory.available_bytes / (1024 * 1024)
                    ));
                } else {
                    ui.label(self.localizer.text(TextKey::Unknown));
                }
            });
            columns[2].group(|ui| {
                ui.strong(self.localizer.text(TextKey::Gpu));
                match self.latest().map(|reading| &reading.gpu) {
                    Some(GpuProbeResult::Available(adapters)) => {
                        if let Some(gpu) = adapters.first() {
                            ui.heading(gpu.name.clone());
                            ui.label(match gpu.temperature_celsius {
                                Some(value) => format!("{value} °C"),
                                None => self.localizer.text(TextKey::Unknown).to_owned(),
                            });
                        }
                        if adapters.len() > 1 {
                            ui.label(format!("{} GPU adapters detected", adapters.len()));
                        }
                    }
                    Some(GpuProbeResult::Unavailable { reason }) => {
                        ui.label(format!(
                            "{}: {reason}",
                            self.localizer.text(TextKey::MissingComponent)
                        ));
                    }
                    Some(GpuProbeResult::Unsupported { reason }) => {
                        ui.label(format!(
                            "{}: {reason}",
                            self.localizer.text(TextKey::MissingComponent)
                        ));
                    }
                    None => {
                        ui.label(self.localizer.text(TextKey::WaitingForCpuMemory));
                    }
                }
            });
        });
        ui.add_space(10.0);
        ui.group(|ui| {
            ui.strong("CPU");
            self.cpu_plot(ui);
        });
        if let Some(power) = &self.power_status {
            ui.group(|ui| {
                ui.strong(self.localizer.text(TextKey::PowerPlan));
                if let Some(active_guid) = &power.active_guid {
                    let name = power
                        .plans
                        .iter()
                        .find(|plan| plan.guid.eq_ignore_ascii_case(active_guid))
                        .map(|plan| plan.name.as_str())
                        .unwrap_or(active_guid);
                    ui.label(name);
                } else {
                    ui.label(self.localizer.text(TextKey::Unknown));
                }
            });
        }
    }

    fn hardware(&self, ui: &mut egui::Ui) {
        self.heading(
            ui,
            self.localizer.text(TextKey::Hardware),
            self.localizer.text(TextKey::HardwareDescription),
        );
        ui.label(format!("CPU: {}", self.hardware.cpu.name));
        ui.label(format!("Vendor: {}", self.hardware.cpu.vendor));
        ui.label(format!(
            "Physical cores: {}",
            display_option(self.hardware.cpu.physical_cores)
        ));
        ui.label(format!(
            "OS: {} {}",
            self.os.name,
            display_option(self.os.version.as_deref())
        ));
        ui.label(format!(
            "Kernel: {}",
            display_option(self.os.kernel.as_deref())
        ));
        ui.label(format!(
            "Architecture: {}",
            display_option(self.os.architecture.as_deref())
        ));
    }

    fn cpu(&self, ui: &mut egui::Ui) {
        self.heading(
            ui,
            self.localizer.text(TextKey::Cpu),
            self.localizer.text(TextKey::CpuDescription),
        );
        if let Some(Ok(sample)) = self.latest().map(|reading| &reading.telemetry) {
            ui.label(format!("Observed usage: {:.1}%", sample.cpu.usage_percent));
            ui.label(format!(
                "Logical processors: {}",
                sample.cpu.logical_processors
            ));
            ui.add_space(6.0);
            ui.label(self.tr(
                "Загрузка логических процессоров",
                "Per-logical-processor utilization",
            ));
            ui.columns(4, |columns| {
                for (index, usage) in sample.cpu.per_core_usage_percent.iter().enumerate() {
                    columns[index % 4].add(
                        egui::ProgressBar::new((*usage / 100.0).clamp(0.0, 1.0))
                            .text(format!("CPU {index:02}: {usage:.1}%")),
                    );
                }
            });
            self.cpu_plot(ui);
        } else {
            ui.label(self.tr(
                "Нет данных о загрузке процессора.",
                "No valid CPU sample is currently available.",
            ));
        }
    }

    fn gpu(&self, ui: &mut egui::Ui) {
        self.heading(
            ui,
            self.localizer.text(TextKey::Gpu),
            "Detected GPU adapters and vendor-supported live metrics. Unsupported values are never estimated.",
        );
        match self.latest().map(|reading| &reading.gpu) {
            Some(GpuProbeResult::Available(adapters)) => {
                for gpu in adapters {
                    ui.group(|ui| {
                        ui.strong(&gpu.name);
                        ui.label(format!("Vendor: {:?}", gpu.vendor));
                        ui.label(format!(
                            "Utilization: {}",
                            gpu.utilization_percent.map_or_else(
                                || "not reported".to_owned(),
                                |value| format!("{value}%")
                            )
                        ));
                        ui.label(format!(
                            "Temperature: {}",
                            gpu.temperature_celsius.map_or_else(
                                || "not reported".to_owned(),
                                |value| format!("{value} °C")
                            )
                        ));
                        if let Some(memory) = &gpu.memory {
                            match memory.used_bytes {
                                Some(used) => ui.label(format!(
                                    "Memory: {} / {} MiB",
                                    used / (1024 * 1024),
                                    memory.total_bytes / (1024 * 1024)
                                )),
                                None => ui.label(format!(
                                    "Adapter memory reported: {} MiB (usage unavailable)",
                                    memory.total_bytes / (1024 * 1024)
                                )),
                            };
                        } else {
                            ui.label(self.tr(
                                "Нет данных о видеопамяти.",
                                "GPU memory usage is not reported.",
                            ));
                        }
                        if !gpu.unsupported_metrics.is_empty() {
                            ui.label(format!(
                                "Unsupported metrics: {}",
                                gpu.unsupported_metrics.join(", ")
                            ));
                        }
                    });
                }
            }
            Some(GpuProbeResult::Unavailable { reason }) => {
                ui.label(format!("GPU probe unavailable: {reason}"));
            }
            Some(GpuProbeResult::Unsupported { reason }) => {
                ui.label(format!("GPU telemetry unsupported: {reason}"));
            }
            None => {
                ui.label(self.tr("Ожидание данных GPU…", "Waiting for the first GPU probe…"));
            }
        }
    }

    fn memory(&self, ui: &mut egui::Ui) {
        self.heading(
            ui,
            self.localizer.text(TextKey::Memory),
            self.localizer.text(TextKey::MemoryDescription),
        );
        if let Some(Ok(sample)) = self.latest().map(|reading| &reading.telemetry) {
            ui.label(format!(
                "Installed: {} MiB",
                sample.memory.total_bytes / (1024 * 1024)
            ));
            ui.label(format!(
                "In use: {} MiB ({:.1}%)",
                sample.memory.used_bytes / (1024 * 1024),
                sample.memory.usage_percent
            ));
            ui.label(format!(
                "Available: {} MiB",
                sample.memory.available_bytes / (1024 * 1024)
            ));
            self.memory_plot(ui);
        } else {
            ui.label(self.tr(
                "Нет данных о памяти.",
                "No valid memory sample is currently available.",
            ));
        }
    }

    fn storage(&self, ui: &mut egui::Ui) {
        self.heading(
            ui,
            self.localizer.text(TextKey::Storage),
            self.localizer.text(TextKey::StorageDescription),
        );

        match self.latest().map(|reading| &reading.telemetry) {
            Some(Ok(sample)) if sample.disks.is_empty() => {
                ui.label(self.tr(
                    "Windows не сообщила о локальных томах.",
                    "No local disk volumes were reported by Windows.",
                ));
            }
            Some(Ok(sample)) => {
                for disk in &sample.disks {
                    ui.group(|ui| {
                        ui.horizontal(|ui| {
                            ui.strong(if disk.mount_point.is_empty() {
                                &disk.name
                            } else {
                                &disk.mount_point
                            });
                            if !disk.name.is_empty() && disk.name != disk.mount_point {
                                ui.label(&disk.name);
                            }
                            if !disk.file_system.is_empty() {
                                ui.label(format!("({})", disk.file_system));
                            }
                        });
                        let total = disk.total_bytes;
                        let available = disk.available_bytes.min(total);
                        let used = total.saturating_sub(available);
                        let used_percent = if total == 0 {
                            0.0
                        } else {
                            (used as f64 / total as f64).clamp(0.0, 1.0)
                        };
                        ui.add(egui::ProgressBar::new(used_percent as f32).text(format!(
                            "{}: {:.1}% · {:.1} / {:.1} GiB",
                            self.localizer.text(TextKey::DiskCapacity),
                            used_percent * 100.0,
                            bytes_to_gib(used),
                            bytes_to_gib(total)
                        )));
                        ui.horizontal(|ui| {
                            ui.label(format!(
                                "{}: {:.2} MiB/s",
                                self.localizer.text(TextKey::DiskReadRate),
                                disk.read_bytes_per_second / (1024.0 * 1024.0)
                            ));
                            ui.separator();
                            ui.label(format!(
                                "{}: {:.2} MiB/s",
                                self.localizer.text(TextKey::DiskWriteRate),
                                disk.write_bytes_per_second / (1024.0 * 1024.0)
                            ));
                        });
                        ui.label(format!("Available: {:.1} GiB", bytes_to_gib(available)));
                    });
                }
            }
            Some(Err(error)) => {
                ui.label(format!("Disk telemetry unavailable: {error}"));
            }
            None => {
                ui.label(self.tr("Ожидание данных диска…", "Waiting for disk telemetry…"));
            }
        }

        ui.add_space(12.0);
        ui.separator();
        ui.heading(self.tr("Сетевые интерфейсы", "Network interfaces"));
        match self.latest().map(|reading| &reading.network) {
            Some(Ok(observation)) if !observation.interfaces.is_empty() => {
                for interface in &observation.interfaces {
                    ui.group(|ui| {
                        ui.strong(&interface.name);
                        let rx_rate = interface
                            .received_bytes_per_second
                            .map(|rate| format!("{:.2}", rate as f64 / (1024.0 * 1024.0)))
                            .unwrap_or_else(|| "n/a".to_owned());
                        let tx_rate = interface
                            .transmitted_bytes_per_second
                            .map(|rate| format!("{:.2}", rate as f64 / (1024.0 * 1024.0)))
                            .unwrap_or_else(|| "n/a".to_owned());
                        ui.horizontal(|ui| {
                            ui.label(format!("↓ {rx_rate} MiB/s"));
                            ui.separator();
                            ui.label(format!("↑ {tx_rate} MiB/s"));
                        });
                        ui.label(format!(
                            "Received total: {:.2} GiB · Sent total: {:.2} GiB",
                            interface.total_received_bytes as f64 / (1024.0 * 1024.0 * 1024.0),
                            interface.total_transmitted_bytes as f64 / (1024.0 * 1024.0 * 1024.0)
                        ));
                    });
                }
                ui.label(
                    "Rates use per-interface OS byte counters; TCP connections and per-process attribution are not included.",
                );
            }
            Some(Ok(observation)) => {
                ui.label(
                    observation
                        .reason
                        .as_deref()
                        .unwrap_or("No network interfaces were reported."),
                );
            }
            Some(Err(error)) => {
                ui.label(format!("Network telemetry unavailable: {error}"));
            }
            None => {
                ui.label(self.tr("Ожидание данных сети…", "Waiting for network telemetry…"));
            }
        }
    }

    fn latency(&mut self, ui: &mut egui::Ui) {
        let ru = self.localizer.language() == Language::Russian;
        self.diagnostics.show(ui, ru);
        ui.heading(if ru {
            "Плавность и задержки"
        } else {
            "Frame pacing and latency"
        });
        ui.label(if ru{"Загрузите запись одной игры и одной сцены. Начало измерения зависит от формата записи. Подробности — в бенчмарке."}else{"Load a single game and scene. Present-to-display covers only part of input latency."});
        if ui
            .button(if ru {
                "Открыть бенчмарк →"
            } else {
                "Open benchmark →"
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

    fn refresh_benchmark_processes(&mut self) {
        let mut system = match System::new() {
            Ok(system) => system,
            Err(error) => {
                self.capture_status = Some(format!("Process enumeration failed: {error}"));
                return;
            }
        };
        system.refresh_processes(ProcessesToUpdate::All, true);
        let mut processes: Vec<_> = system
            .processes()
            .values()
            .filter_map(|process| {
                process.exe().map(|path| ProcessRow {
                    pid: process.pid().as_u32(),
                    name: process.name().to_string_lossy().into_owned(),
                    executable: path.display().to_string(),
                })
            })
            .collect();
        processes.sort_by(|left, right| {
            left.name
                .to_ascii_lowercase()
                .cmp(&right.name.to_ascii_lowercase())
                .then(left.pid.cmp(&right.pid))
        });
        self.benchmark_selected_process = None;
        self.benchmark_processes = processes;
        self.capture_status = Some(format!(
            "Enumerated {} running processes.",
            self.benchmark_processes.len()
        ));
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
        let output = self.capture_output.trim().to_owned();
        if executable.is_empty() || output.is_empty() {
            self.capture_status =
                Some("PresentMon executable and capture output are required.".to_owned());
            return;
        }
        let arguments = vec![
            "--output_file".to_owned(),
            output.clone(),
            "--process_id".to_owned(),
            process.pid.to_string(),
            "--timed".to_owned(),
            self.capture_duration.to_string(),
            "--terminate_after_timed".to_owned(),
        ];
        match PresentMonCapture::start(&executable, &output, &arguments) {
            Ok(capture) => {
                self.active_capture = Some(capture);
                self.capture_running = true;
                self.benchmark_path = output;
                self.capture_status = Some(format!(
                    "Capture started for {} (PID {}).",
                    process.name, process.pid
                ));
            }
            Err(error) => {
                self.capture_running = false;
                self.capture_status = Some(format!("Capture failed to start: {error}"));
            }
        }
    }

    fn stop_benchmark_capture(&mut self) {
        if let Some(capture) = &mut self.active_capture {
            match capture.stop() {
                Ok(()) => {
                    self.capture_running = false;
                    self.capture_status =
                        Some("Capture stopped; validate and import the output CSV.".to_owned());
                }
                Err(error) => {
                    self.capture_status = Some(format!("Capture stop failed: {error}"));
                }
            }
        }
    }

    fn benchmark(&mut self, ui: &mut egui::Ui) {
        self.heading(
            ui,
            self.localizer.text(TextKey::Benchmark),
            self.localizer.text(TextKey::BenchmarkDescription),
        );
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
        let presentmon_diagnostic = diagnose_presentmon_elevation(&self.presentmon_executable);
        if let Some(blocker) = &presentmon_diagnostic.exact_blocker {
            ui.colored_label(
                egui::Color32::YELLOW,
                format!("Capture unavailable: {blocker}"),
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
                        .selectable_label(
                            selected,
                            format!(
                                "{} — {} — {}",
                                process.pid, process.name, process.executable
                            ),
                        )
                        .clicked()
                    {
                        self.benchmark_selected_process = Some(index);
                    }
                }
            });
        if let Some(process) = self
            .benchmark_selected_process
            .and_then(|i| self.benchmark_processes.get(i))
        {
            ui.strong(format!("{} · PID {}", process.name, process.pid));
            if ui
                .button(self.tr("Перейти к подбору схемы", "Compare power plans"))
                .clicked()
            {
                self.selected_section = Section::Optimizer;
            }
        }
        ui.horizontal(|ui| {
            ui.label(self.tr("Путь к PresentMon.exe", "PresentMon executable:"));
            ui.text_edit_singleline(&mut self.presentmon_executable);
        });
        ui.horizontal(|ui| {
            ui.label(self.tr("Файл для записи CSV", "Capture CSV:"));
            ui.text_edit_singleline(&mut self.capture_output);
            ui.label(self.tr("Секунды", "Duration seconds:"));
            ui.add(egui::DragValue::new(&mut self.capture_duration).range(1..=3600));
        });
        if ui
            .add_enabled(
                !self.busy() && !self.capture_running,
                egui::Button::new(self.tr("Начать запись", "Start real capture")),
            )
            .clicked()
            && !self.capture_running
        {
            self.start_benchmark_capture();
        }
        if ui
            .button(self.tr("Остановить запись", "Stop capture"))
            .clicked()
            && self.capture_running
        {
            self.stop_benchmark_capture();
        }
        if let Some(status) = &self.capture_status {
            ui.label(status);
        }
        if self.capture_running
            && let Some(capture) = &mut self.active_capture
            && !capture.is_running()
        {
            self.capture_running = false;
            self.capture_status =
                Some("Capture process completed; validate and import the output CSV.".to_owned());
        }
        ui.horizontal(|ui| {
            ui.label(self.tr("Файл PresentMon", "PresentMon file:"));
            ui.text_edit_singleline(&mut self.benchmark_path);
        });
        if ui
            .button(self.tr("Проанализировать запись", "Summarize measured file"))
            .clicked()
        {
            self.timings = None;
            self.benchmark_frames = None;
            let path = self.benchmark_path.trim();
            if path.is_empty() {
                self.benchmark_summary = None;
                self.benchmark_error = Some("Enter a PresentMon file path.".to_owned());
            } else {
                let format = match Path::new(path)
                    .extension()
                    .and_then(|extension| extension.to_str())
                {
                    Some(extension) if extension.eq_ignore_ascii_case("json") => {
                        PresentMonFormat::Json
                    }
                    _ => PresentMonFormat::Csv,
                };
                match read_timings(path, format) {
                    Ok((frames, timings)) => match FpsRecord::from_frames(&frames) {
                        Ok(summary) => {
                            self.timings = Some(timings);
                            self.benchmark_summary = Some(summary);
                            self.benchmark_frames = Some(frames);
                            self.benchmark_error = None;
                        }
                        Err(error) => {
                            self.benchmark_summary = None;
                            self.benchmark_frames = None;
                            self.benchmark_error = Some(error.to_string());
                        }
                    },
                    Err(error) => {
                        self.benchmark_summary = None;
                        self.benchmark_error = Some(error.to_string());
                    }
                }
            }
        }
        if let Some(error) = &self.benchmark_error {
            ui.colored_label(egui::Color32::YELLOW, error);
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
                                    "Present → показ"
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
                                    "CPU → показ"
                                } else {
                                    "CPU to display"
                                },
                                &t.cpu_to_display,
                            ),
                            (
                                if ru {
                                    "Клик → показ"
                                } else {
                                    "Click to photon"
                                },
                                &t.click_to_photon,
                            ),
                            (
                                if ru {
                                    "Ввод → показ"
                                } else {
                                    "Input to photon"
                                },
                                &t.input_to_photon,
                            ),
                            ("GPU", &t.gpu),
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
        } else if self.benchmark_error.is_none() {
            ui.label(self.tr(
                "Запись PresentMon не загружена.",
                "No PresentMon measurement has been loaded.",
            ));
        }
        ui.label(self.tr(
            "Сводка получена из выбранного файла.",
            "This summarizes the selected file; it does not claim WinOpt performed a run.",
        ));
    }

    fn optimizer(&mut self, ui: &mut egui::Ui) {
        let russian_ui = self.localizer.language() == Language::Russian;
        self.heading(
            ui,
            self.localizer.text(TextKey::Optimizer),
            self.localizer.text(TextKey::OptimizerDescription),
        );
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
        if ui
            .button(if ru {
                "Обновить список схем"
            } else {
                "Refresh power plans"
            })
            .clicked()
        {
            match get_state() {
                Ok(state) => {
                    self.power_status = Some(state);
                    self.power_error = None;
                }
                Err(error) => self.power_error = Some(error.to_string()),
            }
        }
        match &self.power_status {
            Some(state) => {
                for plan in &state.plans {
                    let label = if plan.active {
                        format!("● {}", plan.name)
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
        ui.separator();
        ui.checkbox(
            &mut self.power_approved,
            if ru {
                "Разрешаю обратимое изменение схемы питания"
            } else {
                "I approve this reversible power-plan change"
            },
        );
        ui.horizontal(|ui| {
            ui.label(if ru {
                "GUID выбранной схемы"
            } else {
                "Target GUID:"
            });
            ui.text_edit_singleline(&mut self.power_target_guid);
        });
        ui.horizontal(|ui| {
            ui.label(if ru {
                "База восстановления"
            } else {
                "Transaction database:"
            });
            ui.text_edit_singleline(&mut self.power_database_path);
        });
        if ui
            .button(if ru {
                "Применить выбранную схему"
            } else {
                "Apply approved power plan"
            })
            .clicked()
        {
            self.apply_power_plan_from_gui();
        }
        ui.horizontal(|ui| {
            ui.label(if ru {
                "Номер операции"
            } else {
                "Transaction ID:"
            });
            let text = self.power_transaction_id.as_deref().unwrap_or("");
            let mut editable = text.to_owned();
            if ui.text_edit_singleline(&mut editable).changed() {
                self.power_transaction_id =
                    (!editable.trim().is_empty()).then(|| editable.trim().to_owned());
            }
        });
        if ui
            .button(if ru {
                "Вернуть прежнюю схему"
            } else {
                "Restore approved transaction"
            })
            .clicked()
        {
            self.restore_power_plan_from_gui();
        }
        if let Some(error) = &self.power_error {
            ui.colored_label(egui::Color32::YELLOW, error);
        }
        ui.separator();
        if !self.expert {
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
        ui.horizontal(|ui| {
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
                gpu_vendor: match self.latest().map(|reading| &reading.gpu) {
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
                "{} Eligible: {}; excluded: {}. This action is read-only. For a measured automatic power-plan sweep, use winopt-diag --automatic-run with explicit approval and a measured workload.",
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

    fn apply_power_plan_from_gui(&mut self) {
        self.power_error = None;
        if !self.power_approved {
            self.power_error = Some("Explicit approval is required.".to_owned());
            return;
        }
        self.power_approved = false;
        let _writer = match winopt_recovery::writer::acquire() {
            Ok(f) => f,
            Err(e) => {
                self.power_error = Some(e.to_string());
                return;
            }
        };
        let target = self.power_target_guid.trim().to_owned();
        let database = self.power_database_path.trim().to_owned();
        if target.is_empty() || database.is_empty() {
            self.power_error =
                Some("Target GUID and transaction database path are required.".to_owned());
            return;
        }
        let state = match get_state() {
            Ok(state) => state,
            Err(error) => {
                self.power_error = Some(error.to_string());
                return;
            }
        };
        let Some(original) = state.active_guid else {
            self.power_error = Some("No active power plan was reported.".to_owned());
            return;
        };
        if original.eq_ignore_ascii_case(&target) {
            self.power_error = Some("Target plan is already active.".to_owned());
            return;
        }
        let now = match unix_ms() {
            Ok(now) => now,
            Err(error) => {
                self.power_error = Some(error);
                return;
            }
        };
        let transaction_id = format!("power-{now}");
        let mut storage = match Storage::open(Path::new(&database)) {
            Ok(storage) => storage,
            Err(error) => {
                self.power_error = Some(error.to_string());
                return;
            }
        };
        if let Err(error) = storage.create_intent(&TransactionIntent {
            transaction_id: transaction_id.clone(),
            description: format!("Set active power plan to {target}; original was {original}"),
            created_at_unix_ms: now,
        }) {
            self.power_error = Some(error.to_string());
            return;
        }
        let original_value = serde_json::json!(original);
        let proposed_value = serde_json::json!(target);
        if let Err(error) = storage.prepare_change(
            &transaction_id,
            "power.active_scheme",
            &original_value,
            &proposed_value,
            now,
        ) {
            self.power_error = Some(error.to_string());
            return;
        }
        if !get_state()
            .ok()
            .and_then(|v| v.active_guid)
            .is_some_and(|id| id.eq_ignore_ascii_case(&original))
        {
            if let Err(e) = storage.cancel_before_write(&transaction_id, now) {
                self.power_error = Some(e.to_string());
                return;
            }
            self.power_error = Some("Could not confirm original plan. Nothing changed.".into());
            return;
        }
        if let Err(error) = set_active(&target) {
            let rollback = rollback_power_plan_gui(
                &mut storage,
                &transaction_id,
                &original_value,
                &proposed_value,
                now,
            );
            self.power_error = Some(match rollback {
                Ok(()) => format!("Power-plan apply failed: {error}; original plan restored."),
                Err(rollback_error) => {
                    format!("Power-plan apply failed: {error}; rollback failed: {rollback_error}")
                }
            });
            return;
        }
        let verified = match get_state() {
            Ok(state) => state.active_guid,
            Err(error) => {
                let rollback = rollback_power_plan_gui(
                    &mut storage,
                    &transaction_id,
                    &original_value,
                    &proposed_value,
                    now,
                );
                self.power_error = Some(match rollback {
                    Ok(()) => format!(
                        "Power-plan verification could not run: {error}; original plan restored."
                    ),
                    Err(rollback_error) => format!(
                        "Power-plan verification could not run: {error}; rollback failed: {rollback_error}"
                    ),
                });
                return;
            }
        };
        if verified
            .as_deref()
            .map(|guid| guid.eq_ignore_ascii_case(&target))
            != Some(true)
        {
            let rollback = rollback_power_plan_gui(
                &mut storage,
                &transaction_id,
                &original_value,
                &proposed_value,
                now,
            );
            self.power_error = Some(match rollback {
                Ok(()) => "Power-plan verification failed; original plan restored.".to_owned(),
                Err(error) => {
                    format!("Power-plan verification failed; rollback also failed: {error}")
                }
            });
            return;
        }
        let applied_value = serde_json::json!(target);
        if let Err(error) = storage.record_setting_operation(
            &transaction_id,
            winopt_storage::SettingOperationInput {
                setting_id: "power.active_scheme",
                original_value: &original_value,
                proposed_value: &proposed_value,
                applied_value: Some(&applied_value),
                status: "applied_verified",
                recorded_at_unix_ms: unix_ms().unwrap_or(now),
            },
        ) {
            let rollback = rollback_power_plan_gui(
                &mut storage,
                &transaction_id,
                &original_value,
                &proposed_value,
                now,
            );
            self.power_error = Some(match rollback {
                Ok(()) => format!(
                    "Power-plan result could not be stored: {error}; original plan restored."
                ),
                Err(rollback_error) => format!(
                    "Power-plan result could not be stored: {error}; rollback failed: {rollback_error}"
                ),
            });
            return;
        }
        if let Err(error) = storage.mark_verified(&transaction_id, now) {
            let rollback = rollback_power_plan_gui(
                &mut storage,
                &transaction_id,
                &original_value,
                &proposed_value,
                now,
            );
            self.power_error = Some(match rollback {
                Ok(()) => {
                    format!("Could not verify transaction state: {error}; original plan restored.")
                }
                Err(rollback_error) => format!(
                    "Could not verify transaction state: {error}; rollback failed: {rollback_error}"
                ),
            });
            return;
        }
        if let Err(error) = storage.commit(&transaction_id, now) {
            let rollback = rollback_power_plan_gui(
                &mut storage,
                &transaction_id,
                &original_value,
                &proposed_value,
                now,
            );
            self.power_error = Some(match rollback {
                Ok(()) => format!("Could not commit transaction: {error}; original plan restored."),
                Err(rollback_error) => format!(
                    "Could not commit transaction: {error}; rollback failed: {rollback_error}"
                ),
            });
            return;
        }
        self.power_transaction_id = Some(transaction_id);
        self.power_status = get_state().ok();
    }

    fn restore_power_plan_from_gui(&mut self) {
        self.power_error = None;
        if !self.power_approved {
            self.power_error = Some("Explicit approval is required.".to_owned());
            return;
        }
        let database = self.power_database_path.trim().to_owned();
        let Some(transaction_id) = self.power_transaction_id.clone() else {
            self.power_error = Some("Transaction ID is required.".to_owned());
            return;
        };
        self.power_approved = false;
        self.power_error = restore_record(&database, &transaction_id, true).err();
        self.power_status = get_state().ok();
    }

    fn profiles(&mut self, ui: &mut egui::Ui) {
        let russian_ui = self.localizer.language() == Language::Russian;
        self.heading(
            ui,
            self.localizer.text(TextKey::Profiles),
            self.localizer.text(TextKey::ProfilesDescription),
        );
        for profile in built_in_profiles() {
            ui.label(format!(
                "{} — {}",
                profile.name,
                profile
                    .power_plan_guid
                    .as_deref()
                    .unwrap_or("No implemented operation")
            ));
        }
        ui.separator();
        ui.horizontal(|ui| {
            ui.label(self.tr("Профиль JSON", "Profile JSON:"));
            ui.text_edit_singleline(&mut self.profile_path);
        });
        if ui
            .button(self.tr("Посмотреть профиль", "Import profile"))
            .clicked()
        {
            match load_profile(&self.profile_path) {
                Ok(profile) => {
                    self.profile_status_text = Some(format!(
                        "Imported {} ({}).",
                        profile.name,
                        profile
                            .power_plan_guid
                            .as_deref()
                            .unwrap_or("no implemented operation")
                    ));
                }
                Err(error) => self.profile_status_text = Some(format!("Import failed: {error}")),
            }
        }
        if ui
            .button(self.tr(
                "Экспортировать игровой баланс",
                "Export Balanced Gaming profile",
            ))
            .clicked()
        {
            let profile = built_in_profiles()
                .into_iter()
                .find(|profile| profile.id == "balanced-gaming");
            match profile {
                Some(profile) => match save_profile(&self.profile_path, &profile) {
                    Ok(()) => {
                        self.profile_status_text =
                            Some(format!("Exported profile to {}.", self.profile_path));
                    }
                    Err(error) => {
                        self.profile_status_text = Some(format!("Export failed: {error}"));
                    }
                },
                None => {
                    self.profile_status_text = Some("Balanced profile unavailable.".to_owned());
                }
            }
        }
        ui.checkbox(
            &mut self.power_approved,
            if russian_ui {
                "Разрешаю применить профиль"
            } else {
                "I approve profile application"
            },
        );
        ui.horizontal(|ui| {
            ui.label(self.tr("База для восстановления", "Profile transaction database:"));
            ui.text_edit_singleline(&mut self.power_database_path);
        });
        if ui
            .button(self.tr("Применить профиль", "Apply imported profile"))
            .clicked()
        {
            if !self.power_approved {
                self.profile_status_text =
                    Some("Explicit profile approval is required.".to_owned());
            } else {
                match load_profile(&self.profile_path) {
                    Ok(profile) => match profile.power_plan_guid {
                        Some(guid) => {
                            self.power_target_guid = guid;
                            self.apply_power_plan_from_gui();
                            self.profile_status_text =
                                Some(self.power_error.clone().unwrap_or_else(|| {
                                    self.tr("Схема проверена.", "Power plan verified.")
                                        .to_owned()
                                }));
                        }
                        None => {
                            self.profile_status_text = Some(format!(
                                "Profile '{}' has no implemented reversible operation.",
                                profile.name
                            ));
                        }
                    },
                    Err(error) => {
                        self.profile_status_text = Some(format!("Profile apply failed: {error}"));
                    }
                }
            }
        }
        if let Some(status) = &self.profile_status_text {
            ui.label(status);
        }
    }

    fn inspect_registry_from_gui(&mut self) {
        match WindowsRegistry.inspect(
            &self.registry_hive,
            &self.registry_key,
            &self.registry_value_name,
        ) {
            Ok(state) => {
                self.registry_status_text = Some(
                    serde_json::to_string_pretty(&state)
                        .unwrap_or_else(|_| "Registry state could not be serialized.".to_owned()),
                );
            }
            Err(error) => {
                self.registry_status_text = Some(format!("Registry inspection failed: {error}"));
            }
        }
    }

    fn rollback_registry_from_gui(&mut self) {
        let Some(transaction_id) = self.registry_transaction_id.clone() else {
            self.registry_status_text =
                Some("No Registry transaction ID is available for rollback.".to_owned());
            return;
        };
        if !self.registry_approved {
            self.registry_status_text = Some("Confirm the restore operation first.".into());
            return;
        }
        self.registry_approved = false;
        self.registry_status_text = Some(
            match restore_record(&self.registry_database, &transaction_id, false) {
                Ok(()) => "Original value verified.".into(),
                Err(e) => e,
            },
        );
    }

    fn apply_registry_from_gui(&mut self) {
        self.registry_status_text = None;
        if !self.registry_approved {
            self.registry_status_text = Some("Explicit Registry approval is required.".to_owned());
            return;
        }
        self.registry_approved = false;
        let _writer = match winopt_recovery::writer::acquire() {
            Ok(f) => f,
            Err(e) => {
                self.registry_status_text = Some(e.to_string());
                return;
            }
        };
        let proposed = match self.registry_kind.to_ascii_lowercase().as_str() {
            "dword" => match self.registry_value.parse::<u32>() {
                Ok(value) => RegistryData::U32(value),
                Err(error) => {
                    self.registry_status_text = Some(format!("Invalid REG_DWORD value: {error}"));
                    return;
                }
            },
            "qword" => match self.registry_value.parse::<u64>() {
                Ok(value) => RegistryData::U64(value),
                Err(error) => {
                    self.registry_status_text = Some(format!("Invalid REG_QWORD value: {error}"));
                    return;
                }
            },
            "sz" | "string" => RegistryData::String(self.registry_value.clone()),
            "expand_sz" | "expandstring" => RegistryData::ExpandString(self.registry_value.clone()),
            "binary" => match base64::Engine::decode(
                &base64::engine::general_purpose::STANDARD,
                self.registry_value.as_bytes(),
            ) {
                Ok(bytes) => RegistryData::Binary(bytes),
                Err(error) => {
                    self.registry_status_text =
                        Some(format!("Invalid base64 REG_BINARY value: {error}"));
                    return;
                }
            },
            kind => {
                self.registry_status_text = Some(format!("Unsupported GUI Registry kind: {kind}"));
                return;
            }
        };
        let original = match WindowsRegistry.inspect(
            &self.registry_hive,
            &self.registry_key,
            &self.registry_value_name,
        ) {
            Ok(state) => state,
            Err(error) => {
                self.registry_status_text =
                    Some(format!("Original Registry inspection failed: {error}"));
                return;
            }
        };
        let now = match unix_ms() {
            Ok(now) => now,
            Err(error) => {
                self.registry_status_text = Some(error);
                return;
            }
        };
        let transaction_id = format!("registry-{now}");
        let mut storage = match Storage::open(&self.registry_database) {
            Ok(storage) => storage,
            Err(error) => {
                self.registry_status_text =
                    Some(format!("Transaction database open failed: {error}"));
                return;
            }
        };
        if let Err(error) = storage.create_intent(&TransactionIntent {
            transaction_id: transaction_id.clone(),
            description: format!(
                "Registry {}\\{}\\{}",
                original.hive, original.key, original.value_name
            ),
            created_at_unix_ms: now,
        }) {
            self.registry_status_text = Some(format!("Transaction intent failed: {error}"));
            return;
        }
        let original_json = match serde_json::to_value(&original) {
            Ok(value) => value,
            Err(error) => {
                self.registry_status_text =
                    Some(format!("Original snapshot serialization failed: {error}"));
                return;
            }
        };
        let proposed_json = match serde_json::to_value(&proposed) {
            Ok(value) => value,
            Err(error) => {
                self.registry_status_text =
                    Some(format!("Proposed value serialization failed: {error}"));
                return;
            }
        };
        let setting_id = format!(
            "registry:{}:{}:{}",
            original.hive, original.key, original.value_name
        );
        if let Err(error) = storage.prepare_change(
            &transaction_id,
            &setting_id,
            &original_json,
            &proposed_json,
            now,
        ) {
            self.registry_status_text = Some(format!("Snapshot persistence failed: {error}"));
            return;
        }
        if !WindowsRegistry
            .inspect(&original.hive, &original.key, &original.value_name)
            .is_ok_and(|v| v == original)
        {
            if let Err(e) = storage.cancel_before_write(&transaction_id, now) {
                self.registry_status_text = Some(e.to_string());
                return;
            }
            self.registry_status_text =
                Some("Could not confirm original registry state. Nothing changed.".into());
            return;
        }
        if let Err(error) = WindowsRegistry.set(
            &original.hive,
            &original.key,
            &original.value_name,
            &proposed,
        ) {
            let rollback_state = storage.require_rollback(&transaction_id, now);
            let failure_state = storage.mark_failed(&transaction_id, now);
            self.registry_status_text = Some(format!(
                "Registry apply failed: {error}; rollback state: {}; failure state: {}",
                rollback_state
                    .err()
                    .map_or_else(|| "recorded".to_owned(), |error| error.to_string()),
                failure_state
                    .err()
                    .map_or_else(|| "recorded".to_owned(), |error| error.to_string())
            ));
            return;
        }
        match WindowsRegistry.inspect(&original.hive, &original.key, &original.value_name) {
            Ok(verified) if registry_matches_value(&verified, &proposed) => {
                let verified_json = match serde_json::to_value(&verified) {
                    Ok(value) => value,
                    Err(error) => {
                        let rollback = rollback_registry_gui(
                            &mut storage,
                            &transaction_id,
                            &original,
                            &proposed,
                            (&original_json, &proposed_json),
                            &setting_id,
                            now,
                        );
                        self.registry_status_text = Some(format!(
                            "Registry changed but verification serialization failed: {error}; rollback: {}",
                            rollback.err().unwrap_or_else(|| "restored".to_owned())
                        ));
                        return;
                    }
                };
                if let Err(error) = storage.record_setting_operation(
                    &transaction_id,
                    winopt_storage::SettingOperationInput {
                        setting_id: &setting_id,
                        original_value: &original_json,
                        proposed_value: &proposed_json,
                        applied_value: Some(&verified_json),
                        status: "applied_verified",
                        recorded_at_unix_ms: now,
                    },
                ) {
                    let rollback = rollback_registry_gui(
                        &mut storage,
                        &transaction_id,
                        &original,
                        &proposed,
                        (&original_json, &proposed_json),
                        &setting_id,
                        now,
                    );
                    self.registry_status_text = Some(format!(
                        "Registry changed but outcome could not be stored: {error}; rollback: {}",
                        rollback.err().unwrap_or_else(|| "restored".to_owned())
                    ));
                    return;
                }
                if let Err(error) = storage.mark_verified(&transaction_id, now) {
                    let rollback = rollback_registry_gui(
                        &mut storage,
                        &transaction_id,
                        &original,
                        &proposed,
                        (&original_json, &proposed_json),
                        &setting_id,
                        now,
                    );
                    self.registry_status_text = Some(format!(
                        "Could not verify Registry transaction: {error}; rollback: {}",
                        rollback.err().unwrap_or_else(|| "restored".to_owned())
                    ));
                    return;
                }
                if let Err(error) = storage.commit(&transaction_id, now) {
                    let rollback = rollback_registry_gui(
                        &mut storage,
                        &transaction_id,
                        &original,
                        &proposed,
                        (&original_json, &proposed_json),
                        &setting_id,
                        now,
                    );
                    self.registry_status_text = Some(format!(
                        "Could not commit Registry transaction: {error}; rollback: {}",
                        rollback.err().unwrap_or_else(|| "restored".to_owned())
                    ));
                    return;
                }
                self.registry_transaction_id = Some(transaction_id);
                self.registry_status_text = Some("Registry value applied and verified.".to_owned());
            }
            Ok(_) => {
                let rollback = rollback_registry_gui(
                    &mut storage,
                    &transaction_id,
                    &original,
                    &proposed,
                    (&original_json, &proposed_json),
                    &setting_id,
                    now,
                );
                self.registry_status_text = Some(match rollback {
                    Ok(()) => "Registry verification failed; original value restored.".to_owned(),
                    Err(error) => format!("Registry verification failed; rollback failed: {error}"),
                });
            }
            Err(error) => {
                let rollback = rollback_registry_gui(
                    &mut storage,
                    &transaction_id,
                    &original,
                    &proposed,
                    (&original_json, &proposed_json),
                    &setting_id,
                    now,
                );
                self.registry_status_text = Some(match rollback {
                    Ok(()) => format!("Registry verification failed: {error}; original restored."),
                    Err(rollback_error) => format!(
                        "Registry verification failed: {error}; rollback failed: {rollback_error}"
                    ),
                });
            }
        }
    }

    fn settings(&mut self, ui: &mut egui::Ui) {
        let russian_ui = self.localizer.language() == Language::Russian;
        self.heading(
            ui,
            self.localizer.text(TextKey::Settings),
            self.localizer.text(TextKey::SettingsDescription),
        );
        egui::CollapsingHeader::new(self.localizer.text(TextKey::HelpRegistry))
            .default_open(false)
            .show(ui, |ui| {
                ui.label(self.localizer.text(TextKey::HelpRegistryText));
            });
        ui.label(format!("{}:", self.localizer.text(TextKey::Language)));
        ui.horizontal(|ui| {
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
        if self.expert {
            ui.heading(self.tr("Параметр реестра", "Registry setting"));
            ui.horizontal(|ui| {
                ui.label(self.tr("Раздел", "Hive:"));
                ui.text_edit_singleline(&mut self.registry_hive);
                ui.label(self.tr("Путь", "Key:"));
                ui.text_edit_singleline(&mut self.registry_key);
            });
            ui.horizontal(|ui| {
                ui.label(self.tr("Имя параметра", "Value:"));
                ui.text_edit_singleline(&mut self.registry_value_name);
                ui.label(self.tr("Тип", "Type:"));
                ui.text_edit_singleline(&mut self.registry_kind);
            });
            ui.horizontal(|ui| {
                ui.label(self.tr("Новое значение", "Proposed:"));
                ui.text_edit_singleline(&mut self.registry_value);
                ui.label(self.tr("База данных", "Database:"));
                ui.text_edit_singleline(&mut self.registry_database);
            });
            ui.checkbox(
                &mut self.registry_approved,
                if russian_ui {
                    "Разрешаю эту операцию с реестром"
                } else {
                    "I approve this Registry operation"
                },
            );
            if ui
                .button(self.tr("Проверить значение", "Inspect Registry value"))
                .clicked()
            {
                self.inspect_registry_from_gui();
            }
            if ui
                .button(self.tr("Записать значение", "Apply approved Registry value"))
                .clicked()
            {
                self.apply_registry_from_gui();
            }
            if ui
                .button(self.tr(
                    "Восстановить значение",
                    "Rollback last Registry transaction",
                ))
                .clicked()
            {
                self.rollback_registry_from_gui();
            }
            if let Some(status) = &self.registry_status_text {
                ui.label(status);
            }
        }
        #[cfg(windows)]
        {
            ui.separator();
            let russian = self.localizer.language() == Language::Russian;
            ui.heading(if russian {
                "Автозапуск и системный трей"
            } else {
                "Startup and system tray"
            });
            ui.label(if russian {
                "При входе в Windows WinOpt запускается скрытым окном и остаётся доступен через значок в трее. Закрытие окна скрывает его в трей; пункт Exit WinOpt полностью завершает программу."
            } else {
                "At Windows sign-in, WinOpt starts with its window hidden and stays available from the tray. Closing the window hides it; Exit WinOpt in the tray menu fully quits the application."
            });

            if let Some(error) = &self.tray_status_text {
                ui.colored_label(egui::Color32::YELLOW, error);
            }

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
                ui.colored_label(egui::Color32::YELLOW, status);
            }
            if self.tray.is_none() {
                ui.label(if russian {
                    "Автозапуск недоступен, пока не удалось создать значок системного трея."
                } else {
                    "Startup cannot be enabled until the system-tray icon can be created."
                });
            }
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
        self.heading(
            ui,
            self.localizer.text(TextKey::History),
            self.localizer.text(TextKey::HistoryDescription),
        );
        if self.readings.is_empty() {
            ui.label(self.tr(
                "В этой сессии ещё нет измерений.",
                "No samples collected in this session yet.",
            ));
            return;
        }
        egui::ScrollArea::vertical().show(ui, |ui| {
            for reading in self.readings.iter().rev() {
                let timestamp = reading
                    .sampled_at
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs();
                if let Ok(sample) = &reading.telemetry {
                    ui.label(format!(
                        "{timestamp} UTC — CPU {:.1}% — memory available {} MiB / {} MiB",
                        sample.cpu.usage_percent,
                        sample.memory.available_bytes / (1024 * 1024),
                        sample.memory.total_bytes / (1024 * 1024)
                    ));
                } else {
                    ui.label(format!("{timestamp} UTC — telemetry sample unavailable"));
                }
            }
        });
    }

    fn restore_center(&mut self, ui: &mut egui::Ui) {
        self.heading(
            ui,
            self.localizer.text(TextKey::RestoreCenter),
            self.localizer.text(TextKey::RestoreDescription),
        );
        ui.horizontal(|ui| {
            ui.label(self.tr("Путь к существующей базе", "Existing database path:"));
            if ui
                .text_edit_singleline(&mut self.restore_database_path)
                .changed()
            {
                self.restore_report = None;
                self.restore_error = None;
            }
        });
        if ui
            .button(self.tr(
                "Проверить незавершённые операции",
                "Inspect pending records (read-only)",
            ))
            .clicked()
        {
            let path = self.restore_database_path.trim();
            if path.is_empty() {
                self.restore_report = None;
                self.restore_error = Some("Enter an existing database path.".to_owned());
            } else {
                match Storage::open_read_only(Path::new(path)) {
                    Ok(storage) => match detect_pending(&storage) {
                        Ok(report) => {
                            self.restore_report = Some(report);
                            self.restore_error = None;
                        }
                        Err(error) => {
                            self.restore_report = None;
                            self.restore_error = Some(error.to_string());
                        }
                    },
                    Err(error) => {
                        self.restore_report = None;
                        self.restore_error = Some(error.to_string());
                    }
                }
            }
        }
        if let Some(error) = &self.restore_error {
            ui.colored_label(egui::Color32::YELLOW, error);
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
                        if transaction.operations.is_empty(){
                        if transaction.state==winopt_rollback::TransactionState::Intent && transaction.snapshots.is_empty(){
                        ui.label(if ru{"Нет записанного плана или снимка. Закрытие меняет только журнал."}else{"No recorded plan or snapshot. Closing updates history only."});
                        if ui.button(if ru{"Закрыть пустую заявку"}else{"Close empty intent"}).clicked(){close_intent=Some(transaction.intent.transaction_id.clone());}
                        }else{
                        ui.label(if ru{"Журнал неполный. Для отката недостаточно данных."}else{"Incomplete history. Insufficient data for restore."});
                        }
                        }else if let [op] = transaction.operations.as_slice() {
                            ui.label(format!("{} → {}", op.original_value, op.proposed_value));
                            if ui
                                .button(if ru {
                                    "Перейти к подтверждению отката"
                                } else {
                                    "Review restore"
                                })
                                .clicked()
                            {
                                if op.setting_id == "power.active_scheme" {
                                    self.power_database_path =
                                        self.restore_database_path.trim().to_owned();
                                    self.power_transaction_id =
                                        Some(transaction.intent.transaction_id.clone());
                                    self.power_approved = false;
                                    self.selected_section = Section::Optimizer;
                                } else if op.setting_id.starts_with("registry:") {
                                    self.registry_database =
                                        self.restore_database_path.trim().to_owned();
                                    self.registry_transaction_id =
                                        Some(transaction.intent.transaction_id.clone());
                                    self.registry_approved = false;
                                    self.expert = true;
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
        } else if self.restore_error.is_none() {
            ui.label(self.tr(
                "Откройте базу с историей изменений.",
                "No transaction database has been opened.",
            ));
        }

        if let Some(id) = close_intent {
            let path = self.restore_database_path.trim();
            let result = (|| -> Result<RecoveryReport, String> {
                let _writer = winopt_recovery::writer::acquire().map_err(|e| e.to_string())?;
                Storage::cancel_empty_intent(path, &id, unix_ms()?).map_err(|e| e.to_string())?;
                let db = Storage::open_read_only(path).map_err(|e| e.to_string())?;
                detect_pending(&db).map_err(|e| e.to_string())
            })();
            match result {
                Ok(report) => {
                    self.restore_report = Some(report);
                    self.restore_error = None;
                }
                Err(error) => {
                    self.restore_report = None;
                    self.restore_error = Some(error);
                }
            }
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
        let points: Vec<[f64; 2]> = frames
            .iter()
            .enumerate()
            .map(|(index, frame)| [index as f64, frame.frame_time_ms])
            .collect();
        ui.strong(self.localizer.text(TextKey::FrametimeGraph));
        Plot::new("winopt-frametime")
            .height(220.0)
            .allow_zoom(true)
            .allow_drag(true)
            .show(ui, |plot_ui| {
                plot_ui.line(Line::new(points).name("Frametime (ms)"));
            });
    }

    fn cpu_plot(&self, ui: &mut egui::Ui) {
        let points: Vec<[f64; 2]> = self
            .readings
            .iter()
            .filter_map(|reading| {
                reading
                    .telemetry
                    .as_ref()
                    .ok()
                    .map(|sample| [reading.elapsed_seconds, sample.cpu.usage_percent as f64])
            })
            .collect();
        if !points.is_empty() {
            Plot::new("cpu-live-history")
                .height(180.0)
                .allow_zoom(false)
                .allow_drag(false)
                .show(ui, |plot_ui| {
                    plot_ui.line(
                        Line::new(points)
                            .name(format!("{} (%)", self.localizer.text(TextKey::CpuUsage))),
                    )
                });
        }
    }

    fn memory_plot(&self, ui: &mut egui::Ui) {
        let points: Vec<[f64; 2]> = self
            .readings
            .iter()
            .filter_map(|reading| {
                reading.telemetry.as_ref().ok().map(|sample| {
                    let used = sample
                        .memory
                        .total_bytes
                        .saturating_sub(sample.memory.available_bytes);
                    [reading.elapsed_seconds, (used / (1024 * 1024)) as f64]
                })
            })
            .collect();
        if !points.is_empty() {
            Plot::new("memory-live-history")
                .height(180.0)
                .allow_zoom(false)
                .allow_drag(false)
                .show(ui, |plot_ui| {
                    plot_ui.line(Line::new(points).name(format!(
                        "{} (MiB)",
                        self.localizer.text(TextKey::MemoryInUse)
                    )))
                });
        }
    }
}

impl Drop for WinOptApp {
    fn drop(&mut self) {
        self.telemetry_shutdown.store(true, Ordering::Release);
        if let Some(worker) = self.telemetry_thread.take() {
            worker.thread().unpark();
            // Dropping the handle detaches the worker; the shutdown flag makes it exit promptly.
        }
    }
}

impl eframe::App for WinOptApp {
    fn update(&mut self, context: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_sweep();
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
                        self.exit_requested = true;
                        context.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                }
            }

            let close_requested = context.input(|input| input.viewport().close_requested());
            if close_requested && self.tray.is_some() && !self.exit_requested {
                context.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.hidden = true;
                context.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            }
        }

        let pause = self.busy()
            || !self.live
            || self.hidden
            || context.input(|i| i.viewport().minimized.unwrap_or(false));
        if self.paused.swap(pause, Ordering::AcqRel) != pause
            && let Some(worker) = &self.telemetry_thread
        {
            worker.thread().unpark();
            self.readings.clear();
        }
        // Keep polling the native tray, but skip charts, layout and probes when hidden.
        context.request_repaint_after(Duration::from_secs(1));
        if self.hidden || context.input(|i| i.viewport().minimized.unwrap_or(false)) {
            return;
        }
        let ru = self.localizer.language() == Language::Russian;
        let mut visuals = if self.dark {
            egui::Visuals::dark()
        } else {
            egui::Visuals::light()
        };
        let accent = egui::Color32::from_rgb(255, 87, 42);
        let ink = if self.dark {
            egui::Color32::from_rgb(243, 241, 234)
        } else {
            egui::Color32::from_rgb(27, 25, 24)
        };
        let paper = if self.dark {
            egui::Color32::from_rgb(22, 22, 23)
        } else {
            egui::Color32::from_rgb(247, 245, 238)
        };
        visuals.panel_fill = paper;
        visuals.override_text_color = Some(ink);
        visuals.selection.bg_fill = if self.dark {
            egui::Color32::from_rgb(126, 46, 24)
        } else {
            egui::Color32::from_rgb(255, 192, 163)
        };
        visuals.widgets.hovered.bg_stroke = egui::Stroke::new(1.5_f32, accent);
        visuals.widgets.active.bg_stroke = egui::Stroke::new(2_f32, accent);
        context.set_visuals(visuals);
        context.style_mut(|style| {
            style.spacing.item_spacing = egui::vec2(10., 10.);
            style.spacing.button_padding = egui::vec2(10., 7.);
            style.spacing.interact_size.y = 30.;
            style
                .text_styles
                .insert(egui::TextStyle::Heading, egui::FontId::proportional(23.));
        });
        egui::TopBottomPanel::top("safety-status").show(context, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(egui::RichText::new("WINOPT").size(21.).strong());
                ui.colored_label(accent, "◼");
                ui.toggle_value(
                    &mut self.live,
                    if ru {
                        "Мониторинг"
                    } else {
                        "Monitoring"
                    },
                );
                ui.toggle_value(&mut self.expert, if ru { "Эксперт" } else { "Expert" });
                if ui
                    .button(match (ru, self.dark) {
                        (true, true) => "Светлая тема",
                        (true, false) => "Тёмная тема",
                        (false, true) => "Light theme",
                        _ => "Dark theme",
                    })
                    .clicked()
                {
                    self.dark = !self.dark;
                }
                if ui.button(if ru { "EN" } else { "RU" }).clicked() {
                    let _ = self.localizer.set_language(if ru {
                        Language::English
                    } else {
                        Language::Russian
                    });
                }
            });
        });
        egui::SidePanel::left("navigation")
            .resizable(false)
            .exact_width(199.)
            .show(context, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for (i, section) in Section::ALL.into_iter().enumerate() {
                        if !self.expert
                            && matches!(
                                section,
                                Section::Cpu
                                    | Section::Memory
                                    | Section::Gpu
                                    | Section::Storage
                                    | Section::History
                            )
                        {
                            continue;
                        }
                        let active = self.selected_section == section;
                        let label = self.localizer.text(section.text_key());
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(format!("{:02}", i + 1))
                                    .monospace()
                                    .color(if active {
                                        accent
                                    } else {
                                        ui.visuals().weak_text_color()
                                    }),
                            );
                            if ui.selectable_label(active, label).clicked() {
                                self.selected_section = section;
                            }
                        });
                    }
                });
            });
        egui::CentralPanel::default().show(context, |ui| {
            if self.busy() {
                self.selected_section = Section::Optimizer;
            }
            egui::ScrollArea::vertical().show(ui, |ui| match self.selected_section {
                Section::Dashboard => self.dashboard(ui),
                Section::Hardware => self.hardware(ui),
                Section::Cpu => self.cpu(ui),
                Section::Gpu => self.gpu(ui),
                Section::Memory => self.memory(ui),
                Section::Storage => self.storage(ui),
                Section::Latency => self.latency(ui),
                Section::Benchmark => self.benchmark(ui),
                Section::Optimizer => self.optimizer(ui),
                Section::Profiles => self.profiles(ui),
                Section::Settings => self.settings(ui),
                Section::History => self.history(ui),
                Section::RestoreCenter => self.restore_center(ui),
            });
        });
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
    let mut storage = Storage::open(database).map_err(|e| e.to_string())?;
    winopt_recovery::restore::restore_saved(&mut storage, id, power, unix_ms()?)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

fn registry_state_matches(
    left: &winopt_registry::RegistryState,
    right: &winopt_registry::RegistryState,
) -> bool {
    left.hive.eq_ignore_ascii_case(&right.hive)
        && left.key.eq_ignore_ascii_case(&right.key)
        && left.value_name.eq_ignore_ascii_case(&right.value_name)
        && left.existed == right.existed
        && left.kind == right.kind
        && left.value == right.value
}

fn registry_matches_value(state: &winopt_registry::RegistryState, value: &RegistryData) -> bool {
    state.existed && state.kind == registry_kind(value) && state.value.as_ref() == Some(value)
}

fn rollback_registry_gui(
    storage: &mut Storage,
    transaction_id: &str,
    original: &winopt_registry::RegistryState,
    proposed: &RegistryData,
    (original_value, proposed_value): (&serde_json::Value, &serde_json::Value),
    setting_id: &str,
    timestamp: u64,
) -> Result<(), String> {
    let mut persistence_errors = Vec::new();
    if let Err(error) = storage.require_rollback(transaction_id, timestamp) {
        persistence_errors.push(format!("rollback intent: {error}"));
    }
    let current = WindowsRegistry
        .inspect(&original.hive, &original.key, &original.value_name)
        .map_err(|error| format!("could not inspect before rollback: {error}"));
    let restore_result = match &current {
        Ok(current) if registry_state_matches(current, original) => Ok(()),
        Ok(current) if registry_matches_value(current, proposed) => WindowsRegistry
            .restore_if_unchanged(original, proposed)
            .map_err(|error| error.to_string()),
        Ok(_) => Err("current registry value conflicts with both snapshot and proposal".to_owned()),
        Err(error) => Err(error.clone()),
    };
    let observed = WindowsRegistry
        .inspect(&original.hive, &original.key, &original.value_name)
        .map_err(|error| error.to_string());
    let restored = restore_result.is_ok()
        && observed
            .as_ref()
            .is_ok_and(|observed| registry_state_matches(observed, original));
    if let Err(error) = &restore_result {
        persistence_errors.push(format!("registry restore: {error}"));
    }
    if !restored && restore_result.is_ok() {
        persistence_errors.push("restored registry value did not match its snapshot".to_owned());
    }
    let observed_json = observed
        .as_ref()
        .ok()
        .and_then(|state| serde_json::to_value(state).ok());
    if let Err(error) = storage.record_setting_operation(
        transaction_id,
        winopt_storage::SettingOperationInput {
            setting_id,
            original_value,
            proposed_value,
            applied_value: observed_json.as_ref(),
            status: if restored {
                "restored_verified"
            } else {
                "rollback_failed"
            },
            recorded_at_unix_ms: timestamp,
        },
    ) {
        persistence_errors.push(format!("rollback outcome: {error}"));
    }
    let state_result = if restored {
        storage.mark_rolled_back(transaction_id, timestamp)
    } else {
        storage.mark_failed(transaction_id, timestamp)
    };
    if let Err(error) = state_result {
        persistence_errors.push(format!("final transaction state: {error}"));
    }
    if restored && persistence_errors.is_empty() {
        Ok(())
    } else {
        Err(persistence_errors.join("; "))
    }
}

fn registry_kind(value: &RegistryData) -> Option<winopt_registry::RegistryKind> {
    use winopt_registry::RegistryKind;
    match value {
        RegistryData::U32(_) => Some(RegistryKind::DWord),
        RegistryData::U64(_) => Some(RegistryKind::QWord),
        RegistryData::String(_) => Some(RegistryKind::String),
        RegistryData::ExpandString(_) => Some(RegistryKind::ExpandString),
        RegistryData::Binary(_) => Some(RegistryKind::Binary),
        RegistryData::MultiString(_) => Some(RegistryKind::MultiString),
        RegistryData::Other { type_code, .. } => Some(RegistryKind::Other(*type_code)),
    }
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
        Self::Hardware,
        Self::Cpu,
        Self::Gpu,
        Self::Memory,
        Self::Storage,
        Self::Latency,
        Self::Benchmark,
        Self::Optimizer,
        Self::Profiles,
        Self::Settings,
        Self::History,
        Self::RestoreCenter,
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
