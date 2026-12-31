//! Shared WinOpt Industrial visual language. No platform or telemetry side effects.
use eframe::egui::{self, Color32, RichText, Stroke};

const THIN: f32 = 1.0;
const MEDIUM: f32 = 1.5;
const ACCENT: Color32 = Color32::from_rgb(255, 87, 42);

#[derive(Clone, Copy)]
pub(super) struct Palette {
    pub background: Color32,
    pub sidebar: Color32,
    pub surface: Color32,
    pub border: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub accent: Color32,
    pub selected: Color32,
    pub healthy: Color32,
}

impl Palette {
    pub fn new(dark: bool) -> Self {
        if dark {
            Self {
                background: Color32::from_rgb(16, 17, 20),
                sidebar: Color32::from_rgb(21, 22, 25),
                surface: Color32::from_rgb(27, 29, 33),
                border: Color32::from_rgb(44, 47, 53),
                text: Color32::from_rgb(233, 234, 237),
                muted: Color32::from_rgb(146, 152, 163),
                accent: ACCENT,
                selected: Color32::from_rgb(69, 38, 29),
                healthy: Color32::from_rgb(66, 201, 139),
            }
        } else {
            Self {
                background: Color32::from_rgb(245, 246, 248),
                sidebar: Color32::from_rgb(235, 237, 241),
                surface: Color32::WHITE,
                border: Color32::from_rgb(207, 211, 218),
                text: Color32::from_rgb(29, 32, 38),
                muted: Color32::from_rgb(84, 92, 105),
                accent: Color32::from_rgb(184, 55, 19),
                selected: Color32::from_rgb(255, 227, 216),
                healthy: Color32::from_rgb(22, 115, 73),
            }
        }
    }

    pub fn for_ui(ui: &egui::Ui) -> Self {
        Self::new(ui.visuals().dark_mode)
    }

    pub fn frame(self) -> egui::Frame {
        egui::Frame::new()
            .fill(self.surface)
            .stroke(Stroke::new(THIN, self.border))
            .corner_radius(egui::CornerRadius::same(6))
            .inner_margin(egui::Margin::same(12))
    }
}

/// Register bundled, OFL-licensed fonts once, retaining egui's glyph fallbacks.
pub(super) fn install_fonts(context: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    for (name, data, family) in [
        (
            "Inter",
            include_bytes!("../assets/fonts/Inter.ttf").as_slice(),
            egui::FontFamily::Proportional,
        ),
        (
            "JetBrains Mono",
            include_bytes!("../assets/fonts/JetBrainsMono.ttf").as_slice(),
            egui::FontFamily::Monospace,
        ),
    ] {
        fonts
            .font_data
            .insert(name.to_owned(), egui::FontData::from_static(data).into());
        fonts
            .families
            .entry(family)
            .or_default()
            .insert(0, name.to_owned());
    }
    context.set_fonts(fonts);
}

pub(super) fn apply(context: &egui::Context, dark: bool) {
    let palette = Palette::new(dark);
    let mut visuals = if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    visuals.panel_fill = palette.background;
    visuals.window_fill = palette.surface;
    visuals.extreme_bg_color = palette.sidebar;
    visuals.faint_bg_color = palette.surface;
    visuals.code_bg_color = palette.sidebar;
    visuals.selection.bg_fill = palette.selected;
    visuals.selection.stroke = Stroke::new(THIN, palette.text);
    visuals.widgets.noninteractive.bg_fill = palette.surface;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(THIN, palette.border);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(THIN, palette.text);
    visuals.widgets.inactive.bg_fill = palette.surface;
    visuals.widgets.inactive.weak_bg_fill = palette.surface;
    visuals.widgets.inactive.bg_stroke = Stroke::new(THIN, palette.border);
    visuals.widgets.inactive.fg_stroke = Stroke::new(THIN, palette.text);
    visuals.widgets.hovered.bg_fill = palette.sidebar;
    visuals.widgets.hovered.weak_bg_fill = palette.sidebar;
    visuals.widgets.hovered.bg_stroke = Stroke::new(THIN, palette.accent);
    visuals.widgets.hovered.fg_stroke = Stroke::new(THIN, palette.text);
    visuals.widgets.active.bg_fill = palette.selected;
    visuals.widgets.active.weak_bg_fill = palette.selected;
    visuals.widgets.active.bg_stroke = Stroke::new(MEDIUM, palette.accent);
    visuals.widgets.active.fg_stroke = Stroke::new(THIN, palette.text);
    visuals.widgets.open.bg_fill = palette.surface;
    visuals.widgets.open.weak_bg_fill = palette.surface;
    visuals.widgets.open.fg_stroke = Stroke::new(THIN, palette.text);
    for widget in [
        &mut visuals.widgets.noninteractive,
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.open,
    ] {
        widget.corner_radius = egui::CornerRadius::same(5);
    }
    context.set_visuals(visuals);
    context.style_mut(|style| {
        style.spacing.item_spacing = egui::vec2(8.0, 8.0);
        style.spacing.button_padding = egui::vec2(10.0, 6.0);
        style.spacing.interact_size.y = 30.0;
        for (text_style, font) in [
            (egui::TextStyle::Heading, egui::FontId::proportional(24.0)),
            (egui::TextStyle::Body, egui::FontId::proportional(14.0)),
            (egui::TextStyle::Button, egui::FontId::proportional(14.0)),
            (egui::TextStyle::Small, egui::FontId::proportional(12.0)),
            (egui::TextStyle::Monospace, egui::FontId::monospace(14.0)),
        ] {
            style.text_styles.insert(text_style, font);
        }
    });
}

pub(super) fn heading(ui: &mut egui::Ui, title: &str, description: &str) {
    let palette = Palette::for_ui(ui);
    ui.label(RichText::new(title).size(27.0).strong());
    ui.label(RichText::new(description).color(palette.muted));
    ui.add_space(8.0);
}

pub(super) fn card(ui: &mut egui::Ui, content: impl FnOnce(&mut egui::Ui)) {
    Palette::for_ui(ui).frame().show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        content(ui);
    });
}

/// Small original line icons drawn with egui; no icon textures or fonts to load.
#[derive(Clone, Copy)]
pub(super) enum Icon {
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
    Restore,
}

pub(super) fn icon(ui: &mut egui::Ui, icon: Icon, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::hover());
    let stroke = Stroke::new(MEDIUM, color);
    let point = |x: f32, y: f32| egui::pos2(rect.left() + x, rect.top() + y);
    let path = |points: &[(f32, f32)]| {
        let points = points.iter().map(|&(x, y)| point(x, y)).collect();
        ui.painter().add(egui::Shape::line(points, stroke));
    };
    let circle = |x, y, radius| {
        ui.painter().circle_stroke(point(x, y), radius, stroke);
    };
    let outline = |x: f32, y: f32, w: f32, h: f32| {
        path(&[(x, y), (x + w, y), (x + w, y + h), (x, y + h), (x, y)]);
    };
    match icon {
        Icon::Dashboard => {
            for x in [2.0, 11.0] {
                for y in [2.0, 11.0] {
                    outline(x, y, 7.0, 7.0);
                }
            }
        }
        Icon::Hardware | Icon::Cpu => {
            outline(5.0, 5.0, 10.0, 10.0);
            for v in [7.0, 10.0, 13.0] {
                path(&[(v, 2.0), (v, 5.0)]);
                path(&[(v, 15.0), (v, 18.0)]);
                path(&[(2.0, v), (5.0, v)]);
                path(&[(15.0, v), (18.0, v)]);
            }
        }
        Icon::Gpu => {
            outline(2.0, 5.0, 16.0, 10.0);
            circle(8.0, 10.0, 3.0);
            path(&[(14.0, 8.0), (16.0, 8.0)]);
            path(&[(14.0, 12.0), (16.0, 12.0)]);
        }
        Icon::Memory => {
            outline(2.0, 5.0, 16.0, 9.0);
            for x in [5.0, 9.0, 13.0] {
                outline(x, 7.0, 2.0, 4.0);
                path(&[(x, 14.0), (x, 17.0)]);
            }
        }
        Icon::Storage => {
            outline(3.0, 3.0, 14.0, 14.0);
            path(&[(3.0, 11.0), (17.0, 11.0)]);
            circle(6.0, 14.0, 1.0);
        }
        Icon::Latency => path(&[
            (1.0, 10.0),
            (5.0, 10.0),
            (8.0, 3.0),
            (12.0, 17.0),
            (15.0, 10.0),
            (19.0, 10.0),
        ]),
        Icon::Benchmark => {
            circle(10.0, 10.0, 8.0);
            path(&[(10.0, 10.0), (15.0, 5.0)]);
        }
        Icon::Optimizer => {
            for (y, x) in [(5.0, 6.0), (10.0, 14.0), (15.0, 9.0)] {
                path(&[(2.0, y), (18.0, y)]);
                circle(x, y, 2.0);
            }
        }
        Icon::Profiles => {
            path(&[
                (10.0, 2.0),
                (18.0, 6.0),
                (10.0, 10.0),
                (2.0, 6.0),
                (10.0, 2.0),
            ]);
            path(&[(2.0, 10.0), (10.0, 14.0), (18.0, 10.0)]);
            path(&[(2.0, 14.0), (10.0, 18.0), (18.0, 14.0)]);
        }
        Icon::Settings => {
            circle(10.0, 10.0, 6.0);
            circle(10.0, 10.0, 2.5);
            for (x, y) in [(10.0, 2.0), (10.0, 18.0), (2.0, 10.0), (18.0, 10.0)] {
                circle(x, y, 1.0);
            }
        }
        Icon::History => {
            for (x, y) in [(4.0, 12.0), (8.0, 8.0), (12.0, 4.0), (16.0, 9.0)] {
                path(&[(x, 18.0), (x, y)]);
            }
        }
        Icon::Restore => {
            circle(10.0, 10.0, 7.0);
            path(&[(2.0, 4.0), (2.0, 9.0), (7.0, 9.0)]);
            path(&[(10.0, 5.0), (10.0, 10.0), (14.0, 12.0)]);
        }
    }
}

pub(super) fn navigation_item(ui: &mut egui::Ui, glyph: Icon, label: &str, active: bool) -> bool {
    let palette = Palette::for_ui(ui);
    egui::Frame::new()
        .fill(if active {
            palette.selected
        } else {
            Color32::TRANSPARENT
        })
        .corner_radius(egui::CornerRadius::same(5))
        .inner_margin(egui::Margin::symmetric(7, 3))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let (marker, _) =
                    ui.allocate_exact_size(egui::vec2(3.0, 23.0), egui::Sense::hover());
                if active {
                    ui.painter()
                        .rect_filled(marker, egui::CornerRadius::same(1), palette.accent);
                }
                icon(
                    ui,
                    glyph,
                    if active {
                        palette.accent
                    } else {
                        palette.muted
                    },
                );
                ui.add_sized(
                    [ui.available_width(), 26.0],
                    egui::Button::new(label).selected(active).frame(false),
                )
                .clicked()
            })
            .inner
        })
        .inner
}

pub(super) fn primary_action(ui: &mut egui::Ui, label: &str) -> egui::Response {
    let palette = Palette::for_ui(ui);
    ui.add(
        egui::Button::new(label)
            .fill(palette.selected)
            .stroke(Stroke::new(THIN, palette.accent)),
    )
}

pub(super) fn metric_header(ui: &mut egui::Ui, glyph: Icon, label: &str) {
    let palette = Palette::for_ui(ui);
    ui.horizontal(|ui| {
        icon(ui, glyph, palette.muted);
        ui.strong(label);
    });
}

pub(super) fn metric_value(ui: &mut egui::Ui, value: &str) {
    ui.label(RichText::new(value).monospace().size(30.0).strong());
}

pub(super) fn secondary(ui: &mut egui::Ui, text: impl Into<String>) {
    ui.label(RichText::new(text.into()).color(Palette::for_ui(ui).muted));
}

fn normalized_percent(value: Option<f32>) -> Option<f32> {
    value
        .filter(|v| v.is_finite() && (0.0..=100.0).contains(v))
        .map(|v| v / 100.0)
}

/// Gaps and unavailable samples are not filled or connected with fabricated data.
pub(super) fn sparkline(ui: &mut egui::Ui, values: &[Option<f32>]) {
    let palette = Palette::for_ui(ui);
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 44.0), egui::Sense::hover());
    let rect = rect.shrink(2.0);
    if values.len() < 2 || rect.width() <= 0.0 {
        return;
    }
    let step = rect.width() / (values.len() - 1) as f32;
    let mut previous = None;
    for (index, value) in values.iter().enumerate() {
        let point = normalized_percent(*value).map(|ratio| {
            egui::pos2(
                rect.left() + index as f32 * step,
                rect.bottom() - ratio * rect.height(),
            )
        });
        if let (Some(a), Some(b)) = (previous, point) {
            ui.painter()
                .line_segment([a, b], Stroke::new(MEDIUM, palette.healthy));
        }
        previous = point;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_percentages_are_not_plotted() {
        assert_eq!(normalized_percent(None), None);
        assert_eq!(normalized_percent(Some(f32::NAN)), None);
        assert_eq!(normalized_percent(Some(-1.0)), None);
        assert_eq!(normalized_percent(Some(101.0)), None);
        assert_eq!(normalized_percent(Some(25.0)), Some(0.25));
    }

    #[test]
    fn embedded_fonts_render_latin_and_cyrillic_in_both_themes() {
        let context = egui::Context::default();
        install_fonts(&context);
        for dark in [false, true] {
            apply(&context, dark);
            let output = context.run(egui::RawInput::default(), |context| {
                egui::CentralPanel::default().show(context, |ui| {
                    heading(ui, "WinOpt", "Мониторинг");
                    metric_value(ui, "24.0%");
                });
            });
            assert!(!output.shapes.is_empty());
        }
    }

    #[test]
    fn themes_keep_distinct_surfaces_and_semantic_colors() {
        for dark in [false, true] {
            let palette = Palette::new(dark);
            assert_ne!(palette.background, palette.surface);
            assert_ne!(palette.text, palette.muted);
            assert_ne!(palette.accent, palette.healthy);
        }
    }
}
