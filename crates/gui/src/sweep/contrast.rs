use eframe::egui;
use serde_json::Value;

fn pair(data: &Value, key: &str) -> Option<(f64, f64)> {
    let read = |group: &str| data[group][key].as_f64().filter(|v| *v >= 0.);
    Some((read("near")?, read("rest")?))
}

pub(super) fn show(ui: &mut egui::Ui, data: &Value, ru: bool) {
    let tr = |r, e| if ru { r } else { e };
    let (Some(n), Some(m)) = (
        data["near"]["windows"].as_u64(),
        data["rest"]["windows"].as_u64(),
    ) else {
        ui.small(tr(
            "Мало отдельных интервалов для сравнения нагрузки. Повторите запись в той же сцене.",
            "Not enough separate intervals to compare load. Repeat the same scene.",
        ));
        return;
    };
    if n < 2 || m < 3 {
        return;
    }
    ui.separator();
    ui.strong(tr(
        "Что менялось рядом с длинными кадрами",
        "Load near long frames",
    ));
    ui.label(if ru{format!("Сначала среднее рядом с длинными кадрами ({n} интервалов), затем за остальную запись ({m}).")}else{format!("Average near long frames ({n} intervals) vs. the rest of the capture ({m}).")});
    let core = pair(data, "peak_core_percent").filter(|(a, b)| *a <= 100. && *b <= 100.);
    let ram = pair(data, "available_bytes");
    let io = pair(data, "game_bytes_per_second");
    for (name, values, scale, unit) in [
        (tr("Самое загруженное ядро", "Busiest core"), core, 1., "%"),
        (
            tr("Свободная память", "Available RAM"),
            ram,
            1073741824.,
            tr("ГиБ", "GiB"),
        ),
        (
            tr("Чтение и запись игры", "Game I/O"),
            io,
            1048576.,
            tr("МиБ/с", "MiB/s"),
        ),
    ] {
        if let Some((a, b)) = values {
            ui.label(format!(
                "{name} · {:.2} {unit} / {:.2} {unit}",
                a / scale,
                b / scale
            ));
        }
    }
    // These are prompts for follow-up measurements, never an optimization decision.
    if core.is_some_and(|(a, b)| a >= 90. && a - b >= 10.) {
        ui.label(tr(
            "Проверьте фоновые задачи и повторите сцену с тем же лимитом FPS.",
            "Check background tasks and replay with the same FPS cap.",
        ));
    }
    if ram.is_some_and(|(a, b)| a < 1073741824. && a < b) {
        ui.label(tr(
            "Проверьте расход памяти приложениями и активность подкачки.",
            "Check app memory use and paging activity.",
        ));
    }
    if io.is_some_and(|(a, b)| a > b * 2. && a >= 1048576.) {
        ui.label(tr(
            "Сверьте с активностью диска. Счётчики игры включают кэш и другие виды ввода-вывода.",
            "Compare with disk activity. Game counters include cache and non-disk I/O.",
        ));
    }
}

#[test]
fn no_pair_when_a_counter_is_missing() {
    let v = serde_json::json!({"near":{"a":0,"b":null},"rest":{"a":12,"b":20}});
    assert_eq!(pair(&v, "a"), Some((0., 12.)));
    assert_eq!(pair(&v, "b"), None);
    assert_eq!(pair(&v, "c"), None);
}
