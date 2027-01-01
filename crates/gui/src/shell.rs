use super::{Language, Section, WinOptApp, design::*};
use eframe::egui::*;

impl Section {
    fn visible(self, expert: bool) -> bool {
        expert || self != Self::History
    }
    fn icon(self) -> &'static [&'static [(i8, i8)]] {
        use Section::*;
        match self {
            Hardware => &[
                &[(1, 1), (7, 1), (7, 7), (1, 7), (1, 1)],
                &[(10, 1), (15, 1), (15, 7), (10, 7), (10, 1)],
                &[(1, 10), (7, 10), (7, 15), (1, 15), (1, 10)],
                &[(10, 10), (15, 10), (15, 15), (10, 15), (10, 10)],
            ],
            Dashboard => &[
                &[(1, 2), (15, 2), (15, 12), (1, 12), (1, 2)],
                &[(8, 12), (8, 15)],
                &[(4, 15), (12, 15)],
            ],
            Cpu => &[
                &[(3, 3), (13, 3), (13, 13), (3, 13), (3, 3)],
                &[(6, 0), (6, 3)],
                &[(10, 0), (10, 3)],
                &[(6, 13), (6, 16)],
                &[(10, 13), (10, 16)],
                &[(0, 6), (3, 6)],
                &[(0, 10), (3, 10)],
                &[(13, 6), (16, 6)],
                &[(13, 10), (16, 10)],
            ],
            Gpu => &[],
            Memory => &[
                &[(1, 4), (15, 4), (15, 12), (1, 12), (1, 4)],
                &[(5, 6), (5, 10)],
                &[(8, 6), (8, 10)],
                &[(11, 6), (11, 10)],
            ],
            Storage => &[
                &[
                    (1, 9),
                    (4, 3),
                    (12, 3),
                    (15, 9),
                    (15, 14),
                    (1, 14),
                    (1, 9),
                    (15, 9),
                ],
                &[(11, 11), (13, 11)],
            ],
            Latency => &[&[(0, 9), (4, 9), (6, 2), (10, 14), (12, 8), (16, 8)]],
            Benchmark => &[&[(2, 15), (2, 9)], &[(7, 15), (7, 2)], &[(12, 15), (12, 6)]],
            Optimizer => &[
                &[(0, 4), (16, 4)],
                &[(5, 1), (5, 7)],
                &[(0, 12), (16, 12)],
                &[(11, 9), (11, 15)],
            ],
            Profiles => &[&[(1, 4), (6, 4), (8, 6), (15, 6), (15, 14), (1, 14), (1, 4)]],
            Settings => &[
                &[(8, 0), (15, 4), (15, 12), (8, 16), (1, 12), (1, 4), (8, 0)],
                &[(8, 5), (11, 8), (8, 11), (5, 8), (8, 5)],
            ],
            History => &[
                &[
                    (8, 1),
                    (13, 3),
                    (15, 8),
                    (13, 13),
                    (8, 15),
                    (3, 13),
                    (1, 8),
                    (3, 3),
                    (8, 1),
                ],
                &[(8, 4), (8, 8), (11, 10)],
            ],
            RestoreCenter => &[
                &[(1, 2), (1, 7), (6, 7)],
                &[
                    (1, 7),
                    (4, 3),
                    (9, 2),
                    (14, 5),
                    (15, 10),
                    (12, 14),
                    (6, 14),
                    (3, 12),
                ],
            ],
        }
    }
    pub(super) fn paint(self, ui: &Ui, at: Pos2, color: Color32) {
        self.draw_icon(ui, at, color, 16.);
    }
    pub(super) fn draw_icon(self, ui: &Ui, at: Pos2, color: Color32, size: f32) {
        let scale = size / 16.;
        let pen = Stroke::new(1.4_f32 * scale.sqrt(), color);
        let painter = ui.painter();
        if self == Self::Gpu {
            painter.rect_stroke(
                Rect::from_min_max(at + vec2(1., 3.) * scale, at + vec2(15., 13.) * scale),
                scale,
                pen,
                StrokeKind::Middle,
            );
            let center = at + vec2(10., 8.) * scale;
            painter.circle_stroke(center, 3.2 * scale, pen);
            for i in 0..5 {
                let angle = std::f32::consts::TAU * i as f32 / 5.;
                painter.line_segment(
                    [
                        center + Vec2::angled(angle - 0.8) * scale,
                        center + Vec2::angled(angle) * scale * 3.1,
                    ],
                    Stroke::new(scale * 0.68, color),
                );
            }
            painter.line_segment([at + vec2(0., 1.) * scale, at + vec2(0., 15.) * scale], pen);
            painter.line_segment(
                [at + vec2(4., 14.5) * scale, at + vec2(10., 14.5) * scale],
                pen,
            );
            return;
        }
        if self == Self::Memory {
            for i in 0..6 {
                let x = at.x + (3. + i as f32 * 2.) * scale;
                painter.vline(x, at.y + 12. * scale..=at.y + 14. * scale, pen);
            }
        }
        for path in self.icon() {
            let point = |&(x, y): &(i8, i8)| at + vec2(x as f32, y as f32) * scale;
            for pair in path.windows(2) {
                ui.painter().line_segment(
                    [point(&pair[0]), point(&pair[1])],
                    Stroke::new(1.45_f32 * scale.sqrt(), color),
                );
            }
        }
    }
}
impl WinOptApp {
    fn title(&self, s: Section) -> &'static str {
        match s {
            Section::Optimizer => self.tr("Оптимизация", "Optimization"),
            Section::Dashboard => self.tr("Обзор системы", "System overview"),
            Section::Storage => self.tr("Диски и сеть", "Disks and network"),
            Section::Latency => self.tr("Диагностика", "Diagnostics"),
            Section::Benchmark => self.tr("Бенчмарк", "Benchmark"),
            _ => self.localizer.text(s.text_key()),
        }
    }
    fn help(&mut self, ui: &mut Ui, locked: bool) {
        use Section::*;
        let tip=match self.selected_section{
 Dashboard=>self.tr("Нажмите на название компонента, чтобы увидеть подробности. Прочерк означает, что показания недоступны. Выберите задачу ниже.","Select a component heading for details. A dash means no reading is available. Choose a task below."),
 Cpu=>self.tr("Общая загрузка усредняется по всем потокам. Если игра тормозит, проверьте отдельные потоки и посмотрите, какие программы занимают процессор.","Overall usage averages all threads. Check individual threads and running apps if a game stutters."),
 Gpu=>self.tr("Сравните загрузку и занятую видеопамять в одной сцене. Если память почти заполнена, уменьшите качество текстур и повторите замер.","Compare utilization and video memory in the same scene. If memory is nearly full, try lower texture quality and measure again."),
 Memory=>self.tr("Смотрите на доступную память во время работы. Если её мало, откройте диагностику и отсортируйте программы по памяти.","Check the memory available during your workload. If little is left, sort applications by memory in Diagnostics."),
 Storage=>self.tr("Свободное место показывает, сколько ещё можно записать. Скорость сети показывает текущий обмен данными. Для проверки задержки откройте диагностику.","Free space shows remaining storage. Network rates show current traffic. Check network latency in Diagnostics."),
 Hardware=>self.tr("Здесь собраны характеристики компьютера. Чтобы увидеть, как меняется нагрузка во время работы, вернитесь к обзору.","These are your computer specifications. Return to Overview for live readings."),
 Latency=>self.tr("Запустите игру и нажмите «Измерить нагрузку за 15 секунд». Сохраните исходный замер, измените один параметр и повторите ту же сцену.","Run your game and measure activity for 15 seconds. Save a baseline, change one setting and repeat the same scene."),
 Benchmark=>self.tr("Выберите игру и начните запись. Пройдите одну и ту же сцену до и после изменения. Затем сравните частоту кадров и редкие просадки. Готовую запись можно перетащить в окно.","Select the game and start capture. Repeat the same scene before and after a change. Compare FPS and dips. You can also drop a capture here."),
 Optimizer=>self.tr("Выберите профиль и нажмите «Включить профиль». Для игры вне списка откройте «Своя программа». Для сравнения схем используйте «Замеры и настройки».","Select a preset and choose Enable profile. For other games use Custom app. Compare power plans under Tests and settings."),
 Profiles=>self.tr("Профиль запоминает программу и схему питания. Перетащите файл программы сюда или выберите её в бенчмарке. Сохранение профиля не меняет Windows.","Profiles store an app and a power plan. Drop the app here or select it in Benchmark. Saving a profile does not change Windows."),
 Settings=>self.tr("На ноутбуке опрос видеокарты может расходовать заряд. Его можно выключить или увеличить интервал обновления. Автозапуск открывает WinOpt в трее.","GPU polling may use battery power. Turn it off or increase the update interval. Startup opens WinOpt in the tray."),
 History=>self.tr("Здесь видны последние измерения. При паузе или смене частоты обновления начинается новая серия.","These are recent readings. Pausing or changing the update interval starts a new series."),
 RestoreCenter=>self.tr("После прерванной оптимизации проверьте незавершённые операции. Сверьте исходное значение перед откатом. Проверка сама по себе ничего не меняет.","After an interruption, inspect pending changes. Check the original value before restoring. Inspection alone makes no changes.")
 };
        let label = if self.selected_section == Dashboard {
            self.tr("С чего начать?", "Get started")
        } else {
            self.tr("Как пользоваться?", "How to use")
        };
        ui.menu_button(label, |ui| {
            ui.set_width(310.);
            ui.spacing_mut().item_spacing.y = 9.;
            ui.add(Label::new(tip).wrap());
            if !locked {
                for (page, text) in [
                    (
                        Optimizer,
                        self.tr(
                            "Выбрать профиль оптимизации",
                            "Choose an optimization profile",
                        ),
                    ),
                    (
                        Latency,
                        self.tr("Узнать, что нагружает ПК", "Find resource-heavy apps"),
                    ),
                    (
                        Benchmark,
                        self.tr("Проверить плавность игры", "Measure game smoothness"),
                    ),
                    (
                        RestoreCenter,
                        self.tr("Вернуть прежние настройки", "Restore settings"),
                    ),
                ] {
                    if page != self.selected_section && ui.button(text).clicked() {
                        self.selected_section = page;
                        if page == Optimizer && !self.busy() {
                            self.manual = false;
                            self.custom_app = false;
                        }
                        ui.close_menu();
                    }
                }
            }
        });
    }
    fn navigate(&mut self, ctx: &Context, compact: bool, locked: bool) {
        let p = Palette::new(self.prefs.dark);

        let expert = self.prefs.expert;
        let current = self.selected_section;
        let visible = |s: &Section| s.visible(expert) || *s == current;
        if !locked
            && ctx.input_mut(|i| {
                i.consume_key(Modifiers::CTRL, Key::Tab)
                    || i.consume_key(Modifiers::CTRL | Modifiers::SHIFT, Key::Tab)
            })
        {
            let list: Vec<_> = Section::ALL.into_iter().filter(visible).collect();
            let index = list
                .iter()
                .position(|s| *s == self.selected_section)
                .unwrap_or_default();
            let step = if ctx.input(|i| i.modifiers.shift) {
                list.len() - 1
            } else {
                1
            };
            self.selected_section = list[(index + step) % list.len()];
        }
        SidePanel::left("navigation")
            .resizable(false)
            .exact_width(if compact { 58. } else { 228. })
            .frame(
                Frame::new()
                    .fill(p.rail)
                    .inner_margin(Margin::symmetric(10, 12)),
            )
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 3.;
                if !compact {
                    ui.horizontal(|ui| {
                        ui.add_space(12.);
                        ui.label(RichText::new("WinOpt").font(bold(29.)).color(p.ink));
                    });
                    ui.add_space(23.);
                }
                ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.add_enabled_ui(!locked, |ui| {
                            for s in Section::ALL.into_iter().filter(visible) {
                                let group = match s {
                                    Section::Dashboard => Some(self.tr("СИСТЕМА", "SYSTEM")),
                                    Section::Latency => Some(self.tr("АНАЛИЗ", "ANALYSIS")),
                                    Section::Optimizer => Some(self.tr("УПРАВЛЕНИЕ", "MANAGEMENT")),
                                    _ => None,
                                };
                                if let Some(g) = group {
                                    if s != Section::Dashboard {
                                        ui.add_space(14.);
                                    }
                                    if !compact {
                                        ui.horizontal(|ui| {
                                            ui.add_space(12.);
                                            ui.label(
                                                RichText::new(g)
                                                    .font(bold(13.))
                                                    .extra_letter_spacing(1.2)
                                                    .color(p.muted),
                                            );
                                        });
                                        ui.add_space(5.);
                                    }
                                }
                                let active = self.selected_section == s;
                                let label = if s == Section::Dashboard {
                                    self.localizer.text(s.text_key())
                                } else {
                                    self.title(s)
                                };
                                let (r, response) = ui.allocate_exact_size(
                                    vec2(ui.available_width(), 38.),
                                    Sense::click(),
                                );
                                let t = ctx.animate_bool(response.id, response.hovered());
                                if active || t > 0. {
                                    ui.painter().rect_filled(
                                        r,
                                        6.,
                                        if active {
                                            p.chosen
                                        } else {
                                            p.rail.lerp_to_gamma(p.control, t)
                                        },
                                    );
                                }
                                if response.has_focus() {
                                    ui.painter().rect_stroke(
                                        r,
                                        6.,
                                        Stroke::new(1_f32, p.accent),
                                        StrokeKind::Inside,
                                    );
                                }
                                if active {
                                    ui.painter().rect_filled(
                                        Rect::from_center_size(
                                            r.left_center() + vec2(2.5, 0.),
                                            vec2(5., 36.),
                                        ),
                                        2.,
                                        p.accent,
                                    );
                                }
                                s.draw_icon(
                                    ui,
                                    r.left_center()
                                        + if compact {
                                            vec2(10., -9.)
                                        } else {
                                            vec2(16., -9.)
                                        },
                                    p.ink,
                                    18.,
                                );
                                if !compact {
                                    ui.painter().text(
                                        r.left_center() + vec2(52., 0.),
                                        Align2::LEFT_CENTER,
                                        label.to_uppercase(),
                                        FontId::proportional(14.),
                                        if active || response.hovered() {
                                            p.ink
                                        } else {
                                            p.ink.gamma_multiply(0.88)
                                        },
                                    );
                                }
                                response.widget_info(|| {
                                    WidgetInfo::selected(
                                        WidgetType::SelectableLabel,
                                        !locked,
                                        active,
                                        label,
                                    )
                                });
                                if response.clicked() {
                                    if s == Section::Optimizer
                                        && !self.auto.running()
                                        && !self.busy()
                                    {
                                        self.manual = false;
                                        self.custom_app = false;
                                    }
                                    self.selected_section = s;
                                }
                                if compact {
                                    response.on_hover_text(label);
                                }
                            }
                        });
                    });
            });
    }
    pub(super) fn shell(&mut self, ctx: &Context) {
        let locked = self.busy();
        if self.profile_editor.running() {
            self.selected_section = Section::Profiles;
        } else if locked {
            self.selected_section = Section::Optimizer;
        }
        let compact = ctx.screen_rect().width() < 1150.;
        self.navigate(
            ctx,
            compact,
            locked
                || self.pending.is_some()
                || self.profile_editor.running()
                || self.confirm.is_some(),
        );
        let p = Palette::new(self.prefs.dark);
        let pad = if compact { 12 } else { 16 };
        CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(p.canvas)
                    .inner_margin(Margin::symmetric(pad, 12)),
            )
            .show(ctx, |ui| {
                if self.pending.is_some() {
                    ui.disable();
                }
                let ru = self.localizer.language() == Language::Russian;
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(self.title(self.selected_section))
                            .font(bold(if compact { 22. } else { 29. }))
                            .color(p.ink),
                    );
                    ui.add_space(12.);
                    let paused = self.monitoring.paused();
                    let forced = paused && self.prefs.live;
                    let failed = self.latest().is_some_and(|r| r.telemetry.is_err());
                    let status_color = if failed {
                        ui.visuals().error_fg_color
                    } else if paused {
                        p.muted
                    } else {
                        p.good
                    };
                    let (dot, _) = ui.allocate_exact_size(vec2(11., 11.), Sense::hover());
                    ui.painter().circle_filled(dot.center(), 5.5, status_color);
                    let status = if failed {
                        self.tr("Ошибка опроса", "Sampling error")
                    } else if paused {
                        self.tr("Пауза", "Paused")
                    } else if self.latest().is_none() {
                        self.tr("Опрос…", "Sampling…")
                    } else {
                        self.tr("Мониторинг", "Monitoring")
                    };
                    if ui
                        .add_enabled(
                            !forced,
                            Button::new(RichText::new(status).size(15.).color(p.ink)).frame(false),
                        )
                        .on_disabled_hover_text(self.tr("Автоматическая пауза", "Automatic pause"))
                        .on_hover_text(format!(
                            "{} · {} s",
                            self.tr("Включить или приостановить опрос", "Toggle monitoring"),
                            if self.prefs.slow { 10 } else { 2 }
                        ))
                        .clicked()
                    {
                        self.prefs.live = !self.prefs.live;
                    }
                    self.help(ui, locked || self.confirm.is_some());
                    let space = ui.available_size_before_wrap().x;
                    if space > 241. {
                        ui.add_space(space - 241.);
                    } else if space < 226. {
                        ui.end_row();
                    }
                    ui.visuals_mut().widgets.inactive.weak_bg_fill = p.rail;
                    ui.visuals_mut().widgets.inactive.bg_stroke = Stroke::new(1_f32, p.control);
                    let was_expert = self.prefs.expert;
                    let can_switch = !locked
                        && !self.capture_running
                        && !self.automatic_active()
                        && self.confirm.is_none();
                    ComboBox::from_id_salt("experience")
                        .width(130.)
                        .selected_text(if self.prefs.expert {
                            self.tr("Эксперт", "Expert")
                        } else {
                            self.tr("Обычный", "Standard")
                        })
                        .show_ui(ui, |ui| {
                            ui.add_enabled_ui(can_switch, |ui| {
                                ui.selectable_value(
                                    &mut self.prefs.expert,
                                    false,
                                    if ru { "Обычный" } else { "Standard" },
                                );
                                ui.selectable_value(
                                    &mut self.prefs.expert,
                                    true,
                                    if ru { "Эксперт" } else { "Expert" },
                                );
                            });
                            if !can_switch {
                                ui.label(if ru {
                                    "Сначала остановите текущую задачу."
                                } else {
                                    "Stop the current task first."
                                });
                            }
                            ui.separator();
                            ui.checkbox(
                                &mut self.prefs.dark,
                                if ru {
                                    "Тёмная тема"
                                } else {
                                    "Dark theme"
                                },
                            );
                        });
                    if was_expert != self.prefs.expert {
                        self.auto = Default::default();
                        self.restore_report = None;
                        if !self.prefs.expert {
                            self.restore_database_path = super::simple::database();
                        }
                    }
                    ComboBox::from_id_salt("language")
                        .width(70.)
                        .selected_text(if ru { "RU" } else { "EN" })
                        .show_ui(ui, |ui| {
                            for (lang, label) in [
                                (Language::Russian, "Русский"),
                                (Language::English, "English"),
                            ] {
                                if ui
                                    .selectable_label(lang == self.localizer.language(), label)
                                    .clicked()
                                {
                                    let _ = self.localizer.set_language(lang);
                                }
                            }
                        });
                });
                ui.add_space(12.);
                if let Some(error) = &self.prefs_error {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
                let page = self.selected_section;
                if let Some(error) = &self.task_error {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
                if page == Section::Profiles
                    && let Some(error) = &self.power_error
                {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
                if let Some(msg) = self.notice.clone() {
                    ui.horizontal_wrapped(|ui| {
                        ui.colored_label(p.good, msg);
                        if ui.small_button(self.tr("Скрыть", "Dismiss")).clicked() {
                            self.notice = None;
                        }
                    });
                }

                if matches!(
                    page,
                    Section::Dashboard
                        | Section::Cpu
                        | Section::Memory
                        | Section::Gpu
                        | Section::Storage
                ) && let Some(Err(e)) = self.latest().map(|s| &s.telemetry)
                {
                    ui.colored_label(ui.visuals().error_fg_color, e);
                }
                ScrollArea::vertical()
                    .id_salt(page as u8)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.set_max_width(ui.available_width().min(1380.));
                        ui.spacing_mut().text_edit_width =
                            (ui.available_width() * 0.43).clamp(128., 380.);
                        if page == Section::Dashboard {
                            self.dashboard(ui);
                        } else {
                            surface(ui, |ui| match page {
                                Section::Hardware => self.hardware(ui),
                                Section::Cpu => self.cpu(ui),
                                Section::Gpu => self.gpu(ui),
                                Section::Memory => self.memory(ui),
                                Section::Storage => self.storage(ui),
                                Section::Latency => self.latency(ui),
                                Section::Benchmark => self.benchmark(ui),
                                Section::Optimizer => self.optimization_page(ui),
                                Section::Profiles => self.profiles(ui),
                                Section::Settings => self.settings(ui),
                                Section::History => self.history(ui),
                                Section::RestoreCenter => self.restore_center(ui),
                                Section::Dashboard => {}
                            });
                        }
                        ui.add_space(16.);
                    });
            });
        self.confirmation(ctx);
        self.pilot_confirm(ctx);
    }
}

impl WinOptApp {
    fn confirmation(&mut self, ctx: &Context) {
        use super::Action::*;
        let Some(action) = self.confirm else { return };
        let (title, target) = match action {
            Power => (
                self.tr(
                    "Сменить схему питания Windows?",
                    "Change Windows power plan?",
                ),
                format!("{}\n{}", self.power_target_guid, self.power_database_path),
            ),
            RestorePower => (
                self.tr("Восстановить питание?", "Restore power setting?"),
                format!(
                    "{}\n{}",
                    self.power_transaction_id.as_deref().unwrap_or("—"),
                    self.power_database_path
                ),
            ),
            Registry => (
                self.tr("Изменить параметр реестра?", "Modify registry value?"),
                format!(
                    "{}\\{}\\{}\n{} › {}\n{}",
                    self.registry_hive,
                    self.registry_key,
                    self.registry_value_name,
                    self.registry_kind,
                    self.registry_value,
                    self.registry_database
                ),
            ),
            RestoreRegistry => (
                self.tr("Восстановить параметр реестра?", "Restore registry value?"),
                format!(
                    "{}\n{}",
                    self.registry_transaction_id.as_deref().unwrap_or("—"),
                    self.registry_database
                ),
            ),
        };
        let mut cancel = false;
        let mut accept = false;
        let dialog = Modal::new(Id::new("review")).show(ctx, |ui| {
            ui.set_width((ctx.screen_rect().width() - 72.).min(440.));
            ui.heading(title);
            ScrollArea::vertical()
                .max_height(ctx.screen_rect().height() * 0.4)
                .show(ui, |ui| {
                    ui.monospace(target);
                });
            ui.horizontal(|ui| {
                cancel = ui.button(self.tr("Отмена", "Cancel")).clicked();
                accept = ui
                    .add(Button::new(self.tr("Подтвердить", "Confirm")).fill(colors(ui).chosen))
                    .clicked();
            });
        });
        if cancel || dialog.should_close() {
            self.confirm = None;
            self.power_approved = false;
            self.registry_approved = false;
        } else if accept {
            self.confirm = None;
            if matches!(action, RestorePower) && !self.prefs.expert {
                self.power_approved = true;
            }
            self.run_action(Some(action));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn standard_keeps_all_tools_except_expert_history() {
        for s in Section::ALL {
            assert_eq!(s.visible(false), s != Section::History);
            assert!(s.visible(true));
        }
    }
    #[test]
    fn compact_and_full_navigation_have_unique_entries() {
        for expert in [false, true] {
            let entries: Vec<_> = Section::ALL
                .into_iter()
                .filter(|s| s.visible(expert))
                .collect();
            for (i, s) in entries.iter().enumerate() {
                assert!(!entries[..i].contains(s));
            }
        }
    }
}
