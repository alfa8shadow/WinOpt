use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    Games,
    Work,
    Boost,
}

impl Mode {
    fn title(self, ru: bool) -> &'static str {
        match (self, ru) {
            (Self::Games, true) => "Игры",
            (Self::Games, false) => "Gaming",
            (Self::Work, true) => "Работа",
            (Self::Work, false) => "Work",
            (Self::Boost, true) => "Быстрый старт",
            (Self::Boost, false) => "Quick boost",
        }
    }
    fn description(self, ru: bool) -> &'static str {
        match (self, ru) {
            (Self::Games, true) => {
                "Включается при запуске поддерживаемой игры и выключается после выхода."
            }
            (Self::Games, false) => "Starts with a supported game and stops when you quit it.",
            (Self::Work, true) => {
                "Умеренный режим для обработки фото, сборки проектов и других задач."
            }
            (Self::Work, false) => {
                "A moderate setting for editing photos, building projects and other tasks."
            }
            (Self::Boost, true) => {
                "На короткое время отдаёт больше приоритета скорости процессора."
            }
            (Self::Boost, false) => "Favors processor performance for a short task.",
        }
    }
    pub(super) fn preset(self) -> Plan {
        let (target, minutes) = match self {
            Self::Games => (15, 10),
            Self::Work => (25, 10),
            Self::Boost => (10, 3),
        };
        Plan {
            mode: self,
            target,
            minutes,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Plan {
    pub(super) mode: Mode,
    pub(super) target: u8,
    pub(super) minutes: u8,
}
impl Default for Plan {
    fn default() -> Self {
        Mode::Games.preset()
    }
}
impl Plan {
    pub(super) fn seconds(self) -> u64 {
        u64::from(self.minutes) * 60
    }
    pub(super) fn duration(self, ru: bool) -> String {
        format!("{} {}", self.minutes, if ru { "мин" } else { "min" })
    }
    pub(super) fn automatic(self) -> bool {
        self.mode == Mode::Games
    }
    pub(super) fn title(self, ru: bool) -> &'static str {
        self.mode.title(ru)
    }
    pub(super) fn valid(self) -> bool {
        (5..=35).contains(&self.target)
            && self.target.is_multiple_of(5)
            && (1..=10).contains(&self.minutes)
    }
}

pub(super) fn explain(ui: &mut Ui, text: &str) {
    let p = design::colors(ui);
    let response = ui
        .scope(|ui| {
            ui.spacing_mut().interact_size = egui::vec2(20., 20.);
            ui.spacing_mut().button_padding = egui::Vec2::ZERO;
            ui.add(
                egui::Button::new(RichText::new("?").font(design::bold(13.)).color(p.muted))
                    .min_size(egui::vec2(20., 20.))
                    .corner_radius(10)
                    .fill(p.control),
            )
        })
        .inner;
    if response.hovered()
        || response.clicked()
        || (response.has_focus() && !ui.input(|i| i.pointer.has_pointer()))
    {
        response.show_tooltip_ui(|ui| {
            ui.set_max_width(315.);
            ui.label(text);
        });
    }
}

impl WinOptApp {
    pub(crate) fn preset_page(&mut self, ui: &mut Ui) {
        let ru = self.localizer.language() == Language::Russian;
        let tr = |r, e| if ru { r } else { e };
        let p = design::colors(ui);
        let locked = self.pilot.running() || self.pilot.saved;
        let mut plan = if locked {
            self.pilot.current
        } else {
            self.pilot.draft
        };
        let original = plan;
        ui.spacing_mut().item_spacing.y = 10.;
        ui.label(RichText::new(tr("Выберите профиль", "Choose a profile")).font(design::bold(19.)));
        ui.add_enabled_ui(!locked, |ui| {
            let mut item = |ui: &mut Ui, mode: Mode| {
                let selected = mode == plan.mode;
                let width = ui.available_width();
                let response = ui.add_sized(
                    [width, 36.],
                    egui::Button::new(
                        RichText::new(mode.title(ru))
                            .font(design::bold(14.))
                            .color(if selected { p.accent } else { p.ink }),
                    )
                    .fill(if selected { p.chosen } else { p.control })
                    .stroke(if selected {
                        egui::Stroke::new(1_f32, p.accent)
                    } else {
                        egui::Stroke::NONE
                    }),
                );
                if response.clicked() && !selected {
                    plan = mode.preset();
                }
                design::muted(ui, mode.description(ru));
            };
            let modes = [Mode::Games, Mode::Work, Mode::Boost];
            if ui.available_width() >= 620. {
                ui.columns(3, |columns| {
                    for (column, mode) in columns.iter_mut().zip(modes) {
                        item(column, mode);
                    }
                });
            } else {
                for mode in modes {
                    item(ui, mode);
                }
            }
        });
        ui.separator();
        let summary = if plan.automatic() {
            tr(
                "WinOpt запомнит выбор и будет ждать игру, пока работает в трее.",
                "WinOpt remembers your choice and watches for games while running in the tray.",
            )
            .to_owned()
        } else {
            format!(
                "{} {}.",
                tr(
                    "Вернём исходную настройку через",
                    "Original setting returns after"
                ),
                plan.duration(ru)
            )
        };
        ui.label(summary);
        if plan.automatic() {
            ui.horizontal_wrapped(|ui|{
                ui.label(tr("Распознавание игр","Game detection"));
                explain(ui,tr("Раз в 8 секунд WinOpt ищет запущенные игры, например CS2, Dota 2 и Fortnite. Если игра не распознаётся, откройте «Своя программа».","WinOpt checks for supported games like CS2, Dota 2 and Fortnite every 8 seconds. Use Custom app for other games."));
            });
        }
        ui.add_enabled_ui(!locked, |ui| {
            egui::CollapsingHeader::new(tr("Настроить профиль", "Customize profile"))
                .id_salt("preset-tuning")
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(tr(
                            "Приоритет скорости процессора",
                            "CPU performance preference",
                        ));
                        explain(ui, tr("Сдвиньте вправо, чтобы процессор быстрее реагировал на нагрузку. Он может расходовать больше энергии и сильнее нагреваться.", "Move right to favor faster CPU response under load. This may increase power use and heat."));
                    });
                    let mut level = (40 - plan.target) / 5;
                    ui.spacing_mut().slider_width = (ui.available_width() - 185.).clamp(85., 340.);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(tr("Умеренный", "Moderate"));
                        ui.add(egui::Slider::new(&mut level, 1..=7).show_value(false));
                        ui.label(tr("Высокий", "High"));
                    });
                    plan.target = 40 - level * 5;
                    if !plan.automatic() {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(tr("Длительность", "Duration"));
                            ui.add(
                                egui::Slider::new(&mut plan.minutes, 1..=10)
                                    .suffix(tr(" мин", " min")),
                            );
                        });
                    }
                    if ui
                        .add_enabled(
                            plan != plan.mode.preset(),
                            egui::Button::new(tr("Сбросить настройки профиля", "Reset profile")),
                        )
                        .clicked()
                    {
                        plan = plan.mode.preset();
                    }
                });
        });
        if !locked {
            self.pilot.draft = plan;
            if original != plan
                && !matches!(self.pilot.status, Status::Interrupted | Status::Pending)
            {
                self.pilot.status = Status::Idle;
            }
        }
        design::muted(
            ui,
            tr(
                "Профиль действует на весь компьютер при питании от сети. Возможны нагрев и шум вентиляторов.",
                "Applies to the whole PC on AC power. Heat and fan noise may increase.",
            ),
        );
        ui.horizontal_wrapped(|ui| {
            let label = if locked {
                tr("Выключить", "Turn off")
            } else {
                tr("Включить профиль", "Enable profile")
            };
            let ready = if locked {
                self.pilot.status != Status::Stopping
            } else {
                !self.capture_running
                    && !self.busy()
                    && !self.auto.running()
                    && self.pending.is_none()
                    && self.confirm.is_none()
            };
            if ui
                .add_enabled(
                    ready,
                    egui::Button::new(RichText::new(label).color(p.canvas).font(design::bold(14.)))
                        .fill(p.accent)
                        .min_size(egui::vec2(170., 36.)),
                )
                .clicked()
            {
                if locked {
                    self.pilot.stop();
                } else {
                    self.pilot.launch(ui.ctx(), plan, None);
                }
            }
            if self.pilot.status != Status::Idle {
                ui.label(self.pilot_message());
            }
            if matches!(self.pilot.status, Status::Interrupted | Status::Pending)
                && !locked
                && ui.button(tr("Восстановление", "Recovery")).clicked()
            {
                self.open_pilot_recovery();
            }
        });
    }
}
