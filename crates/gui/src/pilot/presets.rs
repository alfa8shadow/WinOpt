use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    Games,
    Work,
    Boost,
    Save,
}

impl Mode {
    fn title(self, ru: bool) -> &'static str {
        match (self, ru) {
            (Self::Save, true) => "Энергосбережение",
            (Self::Save, false) => "Energy saving",
            (Self::Games, true) => "Игры",
            (Self::Games, false) => "Gaming",
            (Self::Work, true) => "Работа",
            (Self::Work, false) => "Work",
            (Self::Boost, true) => "Максимальная производительность",
            (Self::Boost, false) => "Maximum performance",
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
                "Самый высокий приоритет скорости. Возможен дополнительный нагрев."
            }
            (Self::Boost, false) => "Highest speed preference. May increase heat.",
            (Self::Save, true) => {
                "Процессор экономит энергию. Тяжёлые задачи могут занять больше времени."
            }
            (Self::Save, false) => "Favors lower power consumption. Heavy tasks may take longer.",
        }
    }
    pub(super) const ALL: [Self; 4] = [Self::Games, Self::Work, Self::Boost, Self::Save];
    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Games => "games",
            Self::Work => "work",
            Self::Boost => "boost",
            Self::Save => "save",
        }
    }
    pub(super) fn recommended(self) -> Plan {
        Plan {
            boost: Boost::Profile,
            ..self.preset()
        }
    }
    pub(super) fn boost(self) -> u8 {
        match self {
            Self::Save => 0,
            Self::Work | Self::Games => 1,
            Self::Boost => 2,
        }
    }
    pub(super) fn boost_label(self, ru: bool) -> &'static str {
        match (self.boost(), ru) {
            (0, true) => "Отключить турборежим",
            (0, false) => "Disable CPU boost",
            (1, true) => "Включить обычный турборежим",
            (1, false) => "Enable standard CPU boost",
            (_, true) => "Запросить усиленный турборежим",
            (_, false) => "Request aggressive CPU boost",
        }
    }
    pub(super) fn preset(self) -> Plan {
        let target = match self {
            Self::Games => 15,
            Self::Work => 25,
            Self::Boost => 5,
            Self::Save => 80,
        };
        Plan {
            mode: self,
            boost: Boost::Keep,
            original_ac1: None,
            target,
            minutes: 0,
            remember: true,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Boost {
    Keep,
    Profile,
    Reviewed(u8),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Plan {
    pub(super) boost: Boost,
    /// Captured during preview only. A single-class approval must never expand on resume.
    pub(super) original_ac1: Option<u8>,
    pub(super) mode: Mode,
    pub(super) target: u8,
    pub(super) minutes: u8,
    pub(super) remember: bool,
}
impl Default for Plan {
    fn default() -> Self {
        Mode::Games.preset()
    }
}
impl Plan {
    pub(super) fn p_cap(self) -> Option<u8> {
        match self.mode {
            Mode::Work => None,
            Mode::Save => Some(self.target.saturating_sub(60)),
            Mode::Games | Mode::Boost => Some(self.target),
        }
    }
    pub(super) fn targets(self) -> (u8, Option<u8>) {
        winopt_power::epp::targets(self.target, self.original_ac1, self.p_cap())
    }
    pub(super) fn transition(self) -> Option<(u8, u8)> {
        match self.boost {
            Boost::Reviewed(old) if old != self.mode.boost() => Some((old, self.mode.boost())),
            _ => None,
        }
    }
    pub(super) fn seconds(self) -> Option<u64> {
        (self.minutes > 0).then_some(u64::from(self.minutes) * 60)
    }
    pub(super) fn duration(self, ru: bool) -> String {
        if self.minutes == 0 {
            return if ru {
                "Без таймера"
            } else {
                "No timer"
            }
            .into();
        }
        format!("{} {}", self.minutes, if ru { "мин" } else { "min" })
    }
    pub(super) fn automatic(self) -> bool {
        self.mode == Mode::Games
    }
    pub(super) fn title(self, ru: bool) -> &'static str {
        self.mode.title(ru)
    }
    pub(super) fn valid(self) -> bool {
        let range = if self.mode == Mode::Save {
            60..=95
        } else {
            5..=35
        };
        !matches!(self.boost,Boost::Reviewed(n) if n>6)
            && self.original_ac1.is_none_or(|n| n <= 100)
            && range.contains(&self.target)
            && self.target.is_multiple_of(5)
            && self.minutes <= 10
            && !(self.remember && self.minutes > 0)
    }
    pub(super) fn improves(self, old: u8) -> bool {
        if self.original_ac1.is_some() {
            return (old, self.original_ac1) != self.targets() || self.transition().is_some();
        }
        if old == self.target {
            return self.transition().is_some();
        }
        if self.mode == Mode::Save {
            old < self.target
        } else {
            old > self.target
        }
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
        if !locked
            && self.show_profile_check(
                ui,
                plan.title(ru),
                plan.target,
                plan.mode == Mode::Save,
                plan.p_cap(),
            )
        {
            return;
        }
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
                    plan = mode.recommended();
                }
                design::muted(ui, mode.description(ru));
            };
            let count = match ui.available_width() {
                w if w >= 1080. => 4,
                w if w >= 556. => 2,
                _ => 1,
            };
            for row in Mode::ALL.chunks(count) {
                ui.columns(count, |columns| {
                    for (column, &mode) in columns.iter_mut().zip(row) {
                        item(column, mode);
                    }
                });
            }
        });
        ui.separator();
        if plan.automatic() {
            ui.horizontal_wrapped(|ui|{
                ui.label(tr("Распознавание игр","Game detection"));
                explain(ui,tr("Раз в 8 секунд WinOpt ищет запущенные игры, например CS2, Dota 2 и Fortnite. Если игра не распознаётся, откройте «Своя программа».","WinOpt checks for supported games like CS2, Dota 2 and Fortnite every 8 seconds. Use Custom app for other games."));
            });
        }
        ui.add_enabled_ui(!locked, |ui| {
            ui.horizontal_wrapped(|ui|{
                let mut enabled=plan.boost!=Boost::Keep;
                if ui.checkbox(&mut enabled,plan.mode.boost_label(ru)).changed(){
                    plan.boost=if enabled {Boost::Profile}else{Boost::Keep};
                }
                explain(ui,tr("Windows может повышать частоту выше базовой. Это увеличивает расход энергии и нагрев. Снимите отметку, чтобы сохранить текущий режим. На некоторых процессорах обычный и усиленный режимы работают одинаково.","Windows may raise clocks above base frequency, increasing heat and power use. Clear to keep the current mode. Standard and aggressive modes may behave identically on some CPUs."));
            });
            egui::CollapsingHeader::new(tr("Настроить профиль", "Customize profile"))
                .id_salt("preset-tuning")
                .show(ui, |ui| {
                    let saving=plan.mode==Mode::Save;
                    ui.horizontal_wrapped(|ui|{
                        ui.label(if saving {tr("Экономия энергии","Energy savings")}else{tr("Приоритет скорости процессора","CPU performance preference")});
                        explain(ui,if saving {tr("Правее — процессор экономит больше энергии, но может медленнее справляться с задачами.","Move right to favor lower power use at the cost of speed.")}else{tr("Сдвиньте вправо, чтобы процессор быстрее реагировал на нагрузку. Он может расходовать больше энергии и сильнее нагреваться.","Move right to favor faster CPU response under load. This may increase power use and heat.")});
                    });
                    let mut level=if saving {(plan.target-60)/5}else{(35-plan.target)/5};
                    ui.spacing_mut().slider_width=(ui.available_width()-185.).clamp(85.,340.);
                    ui.horizontal_wrapped(|ui|{
                        ui.label(tr("Меньше","Less"));
                        ui.add(egui::Slider::new(&mut level,0..=if saving{7}else{6}).show_value(false));
                        ui.label(tr("Больше","More"));
                    });
                    plan.target=if saving {60+level*5}else{35-level*5};
                    if let Some(cap) = plan.p_cap() {
                        ui.small(format!("{} · E = 100 · P ≤ {cap}   |   {} · EPP {}",tr("Гибридный CPU","Hybrid CPU"),tr("Один класс","Single class"),plan.target));
                        ui.small(tr("Если EPP P-ядер уже ниже, он сохранится.","A lower P-core EPP is preserved."));
                    } else { ui.small(format!("EPP {} · {}",plan.target,tr("Для всех ядер","All cores"))); }
                    let mut timed=plan.minutes>0;
                    if ui.checkbox(&mut timed,tr("Таймер отключения","Turn off on a timer")).changed(){
                        plan.minutes=if timed {10}else{0};
                        if timed {plan.remember=false;}
                    }
                    if timed {
                        ui.horizontal_wrapped(|ui|{
                            ui.label(tr("Длительность","Duration"));
                            ui.add(egui::Slider::new(&mut plan.minutes,1..=10).suffix(tr(" мин"," min")));
                        });
                    }
                    if ui
                        .add_enabled(
                            plan != plan.mode.recommended(),
                            egui::Button::new(tr("Сбросить настройки профиля", "Reset profile")),
                        )
                        .clicked()
                    {
                        plan = plan.mode.recommended();
                    }
                });
        });
        if plan.minutes == 0 {
            ui.add_enabled(
                !locked,
                egui::Checkbox::new(
                    &mut plan.remember,
                    tr(
                        "Возобновлять профиль при запуске WinOpt",
                        "Resume profile when WinOpt starts",
                    ),
                ),
            );
            #[cfg(windows)]
            self.startup_control(ui);
            ui.label(if plan.automatic() {
                tr(
                    "Работает до выхода из игры. Затем WinOpt ждёт следующую игру.",
                    "Runs until the game exits, then waits for another game.",
                )
            } else {
                tr(
                    "Без таймера. Работает до выключения профиля или выхода из WinOpt.",
                    "No timer. Runs until you turn it off or quit WinOpt.",
                )
            });
        } else {
            let when = if plan.automatic() {
                tr("На одну игру, максимум", "One game, up to")
            } else {
                tr("Отключение через", "Turn off after")
            };
            ui.label(format!("{when} {}.", plan.duration(ru)));
        }
        if !locked {
            plan.original_ac1 = None;
            if matches!(plan.boost, Boost::Reviewed(_)) {
                plan.boost = Boost::Profile;
            }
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
                "Для всего компьютера при питании от сети. При переходе на батарею вернём исходные настройки.",
                "Applies system-wide on AC power. Battery power restores the original settings.",
            ),
        );
        ui.horizontal_wrapped(|ui| {
            let label = if locked {
                tr("Выключить и восстановить", "Turn off and restore")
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
            if !locked
                && ui
                    .add_enabled(
                        ready && !self.pilot.running(),
                        egui::Button::new(tr("Проверить EPP в игре", "Test EPP in game"))
                            .min_size(egui::vec2(140., 36.)),
                    )
                    .clicked()
            {
                self.open_profile_check();
            }
            if !locked && plan.mode == Mode::Games && ui.add_enabled(
                ready && !self.automatic_active(),
                egui::Button::new(tr("Фоновые задачи во время игры", "Background tasks while playing"))
            ).on_hover_text(tr("Снизить приоритет архиватора или кодировщика, пока вы играете. Можно использовать отдельно от профиля питания.", "Lower an archiver or encoder's priority while playing, independently of the power preset.")).clicked() {
                self.open_background_check();
            }
            if !locked && plan.mode==Mode::Games && ui.add_enabled(ready && !self.automatic_active(),egui::Button::new(tr("Ядра процессора","CPU Sets"))).clicked() {
                self.open_cpu_sets();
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
