use serde::{Deserialize, Serialize};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Language {
    Russian,
    English,
}

impl Language {
    pub fn code(self) -> &'static str {
        match self {
            Self::Russian => "ru",
            Self::English => "en",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Russian => "Русский",
            Self::English => "English",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocaleFile {
    pub language: Language,
    pub path: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextKey {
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
    Sections,
    LiveControlled,
    NoWindowsChanges,
    DashboardDescription,
    WaitingForCpuMemory,
    HardwareDescription,
    CpuUsage,
    MemoryAvailable,
    MemoryInUse,
    CpuDescription,
    GpuDescription,
    MemoryDescription,
    StorageDescription,
    DiskReadRate,
    DiskWriteRate,
    DiskCapacity,
    LatencyDescription,
    BenchmarkDescription,
    OptimizerDescription,
    ProfilesDescription,
    SettingsDescription,
    HistoryDescription,
    RestoreDescription,
    Language,
    Russian,
    English,
    RefreshProcesses,
    StartCapture,
    StopCapture,
    PresentMonFile,
    Summarize,
    NoMeasurement,
    NoPendingTransactions,
    RestoreDetectionOnly,
    NoDatabaseOpened,
    MissingComponent,
    Unknown,
    MeasuredFrames,
    AverageFps,
    MedianFps,
    Low1Fps,
    Low01Fps,
    Elapsed,
    Apply,
    Restore,
    Inspect,
    Refresh,
    ExistingDatabase,
    ExplicitApproval,
    ElevationRequired,
    NoElevationRequested,
    CaptureUnavailable,
    CaptureRunning,
    CaptureStopped,
    TargetGuid,
    TransactionDatabase,
    RegistrySetting,
    ImportProfile,
    ExportProfile,
    PowerPlan,
    HelpBenchmark,
    HelpBenchmarkText,
    HelpMetrics,
    HelpMetricsText,
    HelpOptimizer,
    HelpOptimizerText,
    HelpRegistry,
    HelpRegistryText,
    FrametimeGraph,
    P95Frametime,
    P99Frametime,
    FrametimeVariance,
}

impl TextKey {
    pub fn russian(self) -> &'static str {
        match self {
            Self::Dashboard => "Обзор",
            Self::Hardware => "Оборудование",
            Self::Cpu => "Процессор",
            Self::Gpu => "Видеокарта",
            Self::Memory => "Память",
            Self::Storage => "Накопители",
            Self::Latency => "Задержки",
            Self::Benchmark => "Тест",
            Self::Optimizer => "Оптимизатор",
            Self::Profiles => "Профили",
            Self::Settings => "Настройки",
            Self::History => "История",
            Self::RestoreCenter => "Восстановление",
            Self::Sections => "Разделы",
            Self::LiveControlled => "LIVE — КОНТРОЛИРУЕМЫЙ",
            Self::NoWindowsChanges => "Настройки Windows сейчас не изменяются",
            Self::DashboardDescription => {
                "Текущие измеренные показатели CPU и памяти. Графики содержат только реальные данные этой сессии."
            }
            Self::WaitingForCpuMemory => "Ожидание первого измерения CPU и памяти…",
            Self::HardwareDescription => {
                "Обнаруженное оборудование и параметры ОС; недоступные поля остаются неизвестными."
            }
            Self::CpuUsage => "Загрузка CPU",
            Self::MemoryAvailable => "Доступно памяти",
            Self::MemoryInUse => "Используется памяти",
            Self::CpuDescription => {
                "Текущая загрузка CPU. Топология отображается только при подтверждённых данных ОС."
            }
            Self::GpuDescription => {
                "Метрики GPU считываются только через доступный интерфейс. Недоступные данные не являются нулевыми."
            }
            Self::MemoryDescription => {
                "Физическая память и доступный объём считываются из ОС. Неизмеренные показатели не используются."
            }
            Self::StorageDescription => {
                "Свободное место и интервальная скорость чтения/записи каждого тома. Скорости — реальные счётчики ОС."
            }
            Self::DiskReadRate => "Чтение",
            Self::DiskWriteRate => "Запись",
            Self::DiskCapacity => "Занято",
            Self::LatencyDescription => "Измерения задержки требуют отдельного источника данных.",
            Self::BenchmarkDescription => {
                "Импортируйте реальный CSV/JSON PresentMon. WinOpt не создаёт синтетические результаты."
            }
            Self::OptimizerDescription => {
                "Сначала выберите игру в бенчмарке. Сравнение схем и ручные изменения требуют подтверждения."
            }
            Self::ProfilesDescription => {
                "Сохраните схему питания для игры или программы. Создание профиля не меняет настройки Windows."
            }
            Self::SettingsDescription => "Язык, режим безопасности и системные параметры WinOpt.",
            Self::HistoryDescription => {
                "Измерения и операции только из этой сессии или сохранённой базы."
            }
            Self::RestoreDescription => "Просмотр и восстановление сохранённых транзакций.",
            Self::Language => "Язык",
            Self::Russian => "Русский",
            Self::English => "Английский",
            Self::RefreshProcesses => "Обновить процессы",
            Self::StartCapture => "Начать захват",
            Self::StopCapture => "Остановить захват",
            Self::PresentMonFile => "Файл PresentMon",
            Self::Summarize => "Показать измерения",
            Self::NoMeasurement => "Измерение не загружено.",
            Self::NoPendingTransactions => "Незавершённые транзакции не найдены.",
            Self::RestoreDetectionOnly => "Проверка выполнена: восстановление не запускалось.",
            Self::NoDatabaseOpened => "База транзакций не открыта.",
            Self::MissingComponent => "Компонент недоступен",
            Self::Unknown => "неизвестно",
            Self::MeasuredFrames => "Измерено кадров",
            Self::AverageFps => "Средний FPS",
            Self::MedianFps => "Медианный FPS",
            Self::Low1Fps => "1% Low FPS",
            Self::Low01Fps => "0.1% Low FPS",
            Self::Elapsed => "Продолжительность",
            Self::Apply => "Применить",
            Self::Restore => "Восстановить",
            Self::Inspect => "Проверить",
            Self::Refresh => "Обновить",
            Self::ExistingDatabase => "Существующая база данных",
            Self::ExplicitApproval => "Требуется явное подтверждение",
            Self::ElevationRequired => "Требуются права администратора",
            Self::NoElevationRequested => "Повышение прав не запрашивается автоматически",
            Self::CaptureUnavailable => "Захват недоступен",
            Self::CaptureRunning => "Захват выполняется",
            Self::CaptureStopped => "Захват остановлен",
            Self::TargetGuid => "Целевой GUID",
            Self::TransactionDatabase => "База транзакций",
            Self::RegistrySetting => "Параметр реестра",
            Self::ImportProfile => "Импортировать профиль",
            Self::ExportProfile => "Экспортировать профиль",
            Self::PowerPlan => "Схема питания",
            Self::HelpBenchmark => "Как записать игру",
            Self::HelpBenchmarkText => {
                "Запустите игру и выберите её в списке. Проверьте путь к PresentMon, задайте длительность и нажмите «Начать запись». Вернитесь в игру. После завершения нажмите «Проанализировать запись»."
            }
            Self::HelpMetrics => "Как читать показатели",
            Self::HelpMetricsText => {
                "Средний FPS показывает, сколько кадров в секунду выводит игра. 1% Low и 0,1% Low помогают заметить просадки. P99 — время, за которое укладываются 99% кадров. Меньшее время обычно означает более плавную игру."
            }
            Self::HelpOptimizer => "Как выбирается схема питания",
            Self::HelpOptimizerText => {
                "Для сравнения повторите одну сцену при одинаковой нагрузке. WinOpt проверит частоту кадров и задержки. Если замеры не подтверждают улучшение, оставьте исходную схему."
            }
            Self::HelpRegistry => "Как вернуть исходное значение реестра",
            Self::HelpRegistryText => {
                "Перед записью WinOpt сохраняет исходное значение и его тип, затем проверяет результат. Для отмены откройте «Восстановление» и проверьте незавершённые операции."
            }
            Self::FrametimeGraph => "Время кадра",
            Self::P95Frametime => "Время кадра P95",
            Self::P99Frametime => "Время кадра P99",
            Self::FrametimeVariance => "Разброс времени кадра",
        }
    }

    pub fn english(self) -> &'static str {
        match self {
            Self::Dashboard => "Dashboard",
            Self::Hardware => "Hardware",
            Self::Cpu => "CPU",
            Self::Gpu => "GPU",
            Self::Memory => "Memory",
            Self::Storage => "Storage",
            Self::Latency => "Latency",
            Self::Benchmark => "Benchmark",
            Self::Optimizer => "Optimizer",
            Self::Profiles => "Profiles",
            Self::Settings => "Settings",
            Self::History => "History",
            Self::RestoreCenter => "Restore Center",
            Self::Sections => "Sections",
            Self::LiveControlled => "LIVE — CONTROLLED",
            Self::NoWindowsChanges => "Windows settings are not changed",
            Self::DashboardDescription => {
                "Current measured CPU and memory telemetry. Charts contain only real samples collected in this session."
            }
            Self::WaitingForCpuMemory => "Waiting for the first CPU and memory sample…",
            Self::HardwareDescription => {
                "Detected machine and operating-system information; unavailable fields remain unknown."
            }
            Self::CpuUsage => "CPU usage",
            Self::MemoryAvailable => "Available memory",
            Self::MemoryInUse => "Memory in use",
            Self::CpuDescription => {
                "Live CPU utilization. Topology details are shown only when reported by the operating system."
            }
            Self::GpuDescription => {
                "GPU metrics are read only through an available interface. Unsupported values are not inferred."
            }
            Self::MemoryDescription => {
                "Physical memory and availability come from live OS telemetry. Unprobed values are omitted."
            }
            Self::StorageDescription => {
                "Free capacity and interval read/write rates for each volume. Rates are measured OS counters."
            }
            Self::DiskReadRate => "Read",
            Self::DiskWriteRate => "Write",
            Self::DiskCapacity => "Used",
            Self::LatencyDescription => {
                "Latency measurements require a separate explicitly configured source."
            }
            Self::BenchmarkDescription => {
                "Import real PresentMon CSV or JSON. WinOpt does not create synthetic results."
            }
            Self::OptimizerDescription => {
                "Candidates are applied only after explicit approval and original-state backup."
            }
            Self::ProfilesDescription => {
                "Save a power plan for a game or application. Creating a profile leaves Windows settings unchanged."
            }
            Self::SettingsDescription => "WinOpt language, safety and application settings.",
            Self::HistoryDescription => {
                "Measurements and operations from this session or a saved database."
            }
            Self::RestoreDescription => "Inspect and restore saved transactions.",
            Self::Language => "Language",
            Self::Russian => "Russian",
            Self::English => "English",
            Self::RefreshProcesses => "Refresh processes",
            Self::StartCapture => "Start capture",
            Self::StopCapture => "Stop capture",
            Self::PresentMonFile => "PresentMon file",
            Self::Summarize => "Summarize",
            Self::NoMeasurement => "No measurement loaded.",
            Self::NoPendingTransactions => "No pending transactions found.",
            Self::RestoreDetectionOnly => "Detection complete: no restore operation was performed.",
            Self::NoDatabaseOpened => "No transaction database opened.",
            Self::MissingComponent => "Component unavailable",
            Self::Unknown => "unknown",
            Self::MeasuredFrames => "Measured frames",
            Self::AverageFps => "Average FPS",
            Self::MedianFps => "Median FPS",
            Self::Low1Fps => "1% Low FPS",
            Self::Low01Fps => "0.1% Low FPS",
            Self::Elapsed => "Elapsed",
            Self::Apply => "Apply",
            Self::Restore => "Restore",
            Self::Inspect => "Inspect",
            Self::Refresh => "Refresh",
            Self::ExistingDatabase => "Existing database",
            Self::ExplicitApproval => "Explicit approval required",
            Self::ElevationRequired => "Administrator privileges required",
            Self::NoElevationRequested => "Elevation is never requested silently",
            Self::CaptureUnavailable => "Capture unavailable",
            Self::CaptureRunning => "Capture running",
            Self::CaptureStopped => "Capture stopped",
            Self::TargetGuid => "Target GUID",
            Self::TransactionDatabase => "Transaction database",
            Self::RegistrySetting => "Registry setting",
            Self::ImportProfile => "Import profile",
            Self::ExportProfile => "Export profile",
            Self::PowerPlan => "Power plan",
            Self::HelpBenchmark => "How to benchmark",
            Self::HelpBenchmarkText => {
                "Select a game and PresentMon executable. Set duration and start capture from an elevated shell. Then import and validate the real CSV."
            }
            Self::HelpMetrics => "How to read metrics",
            Self::HelpMetricsText => {
                "Average FPS measures mean frame rate. 1% and 0.1% Low expose weak sections. P95/Время кадра P99 describe tail latency and variance describes spread."
            }
            Self::HelpOptimizer => "Why a candidate is proposed",
            Self::HelpOptimizerText => {
                "A candidate is proposed only after a compatible mechanism is detected. Inspect its value, risk and original state before approval."
            }
            Self::HelpRegistry => "Registry safety",
            Self::HelpRegistryText => {
                "Before apply, WinOpt stores hive, key, value name, type and exact value. Verification follows apply and rollback restores the exact original state."
            }
            Self::FrametimeGraph => "Frametime graph",
            Self::P95Frametime => "Время кадра P95",
            Self::P99Frametime => "Время кадра P99",
            Self::FrametimeVariance => "Frametime variance",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Localizer {
    language: Language,
    settings_path: PathBuf,
}

impl Localizer {
    pub fn new() -> Self {
        let settings_path = locale_settings_path();
        let language = load_language(&settings_path).unwrap_or_else(detect_windows_language);
        Self {
            language,
            settings_path,
        }
    }

    pub fn language(&self) -> Language {
        self.language
    }

    pub fn set_language(&mut self, language: Language) -> Result<(), String> {
        if let Some(parent) = self.settings_path.parent() {
            fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        fs::write(
            &self.settings_path,
            serde_json::to_vec_pretty(&LanguagePreference { language })
                .map_err(|error| error.to_string())?,
        )
        .map_err(|error| error.to_string())?;
        self.language = language;
        Ok(())
    }

    pub fn text(&self, key: TextKey) -> &'static str {
        match self.language {
            Language::Russian => key.russian(),
            Language::English => key.english(),
        }
    }
}

impl Default for Localizer {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct LanguagePreference {
    language: Language,
}

fn locale_settings_path() -> PathBuf {
    if let Ok(appdata) = env::var("APPDATA") {
        return Path::new(&appdata).join("WinOpt").join("locale.json");
    }
    if let Ok(userprofile) = env::var("USERPROFILE") {
        return Path::new(&userprofile).join(".winopt").join("locale.json");
    }
    PathBuf::from(".winopt-locale.json")
}

fn load_language(path: &Path) -> Option<Language> {
    let bytes = fs::read(path).ok()?;
    serde_json::from_slice::<LanguagePreference>(&bytes)
        .ok()
        .map(|preference| preference.language)
}

fn detect_windows_language() -> Language {
    if let Ok(output) = std::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "(Get-Culture).Name",
        ])
        .output()
        && output.status.success()
        && String::from_utf8_lossy(&output.stdout)
            .trim()
            .to_ascii_lowercase()
            .starts_with("ru")
    {
        return Language::Russian;
    }
    let value = env::var("LANG")
        .ok()
        .or_else(|| env::var("LC_ALL").ok())
        .or_else(|| env::var("LANGUAGE").ok())
        .unwrap_or_default();
    if value.to_ascii_lowercase().starts_with("ru") {
        Language::Russian
    } else {
        let culture = env::var("WinOptCulture").unwrap_or_default();
        if culture.to_ascii_lowercase().starts_with("ru") {
            Language::Russian
        } else {
            Language::English
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translations_have_all_keys() {
        for key in [
            TextKey::Dashboard,
            TextKey::Hardware,
            TextKey::Cpu,
            TextKey::Gpu,
            TextKey::Memory,
            TextKey::Storage,
            TextKey::Benchmark,
            TextKey::Optimizer,
            TextKey::Profiles,
            TextKey::Settings,
            TextKey::RestoreCenter,
        ] {
            assert!(!key.russian().is_empty());
            assert!(!key.english().is_empty());
        }
    }

    #[test]
    fn languages_round_trip_through_preference_json() {
        let preference = LanguagePreference {
            language: Language::Russian,
        };
        let json = serde_json::to_vec(&preference).expect("language preference serializes");
        let decoded: LanguagePreference =
            serde_json::from_slice(&json).expect("language preference deserializes");
        assert_eq!(decoded.language, Language::Russian);
    }
}
