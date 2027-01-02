use eframe::egui::{self, *};

#[derive(Clone, Copy)]
pub(super) struct Palette {
    pub canvas: Color32,
    pub rail: Color32,
    pub panel: Color32,
    pub control: Color32,
    pub ink: Color32,
    pub muted: Color32,
    pub accent: Color32,
    pub blue: Color32,
    pub memory: Color32,
    pub good: Color32,
    pub chosen: Color32,
}

impl Palette {
    pub fn new(dark: bool) -> Self {
        let c = |a: u32, b: u32| {
            let [_, r, g, b] = if dark { a } else { b }.to_be_bytes();
            Color32::from_rgb(r, g, b)
        };
        Self {
            canvas: c(0x0d1016, 0xeef1f6),
            rail: c(0x13161d, 0xf8f9fc),
            panel: c(0x171b23, 0xffffff),
            control: c(0x2b313d, 0xe6eaf1),
            ink: c(0xf1f3f8, 0x1d2330),
            muted: c(0xb4bdcc, 0x505e71),
            accent: c(0xff8969, 0xb63b1b),
            blue: c(0x7dcdff, 0x105fa5),
            memory: c(0xbfadff, 0x6746ad),
            good: c(0x6ae8c5, 0x006d50),
            chosen: c(0x503934, 0xffded2),
        }
    }
}
pub(super) fn colors(ui: &Ui) -> Palette {
    Palette::new(ui.visuals().dark_mode)
}
pub(super) fn install(ctx: &Context, dark: bool) {
    let p = Palette::new(dark);
    let mut v = if dark {
        Visuals::dark()
    } else {
        Visuals::light()
    };
    v.panel_fill = p.canvas;
    v.window_fill = p.panel;
    v.extreme_bg_color = p.canvas;
    v.faint_bg_color = p.control.gamma_multiply(0.45);
    v.window_corner_radius = 10.into();
    v.window_stroke = Stroke::new(1_f32, p.muted.gamma_multiply(0.24));
    v.warn_fg_color = if dark {
        Color32::from_rgb(255, 195, 112)
    } else {
        Color32::from_rgb(143, 80, 0)
    };
    v.error_fg_color = if dark {
        Color32::from_rgb(255, 139, 145)
    } else {
        Color32::from_rgb(170, 32, 49)
    };
    v.hyperlink_color = p.blue;
    v.selection.bg_fill = p.chosen;
    v.selection.stroke = Stroke::new(1.5_f32, p.accent);
    for (w, fill, fg, stroke) in [
        (
            &mut v.widgets.noninteractive,
            p.panel,
            p.ink,
            v.window_stroke,
        ),
        (&mut v.widgets.inactive, p.control, p.ink, Stroke::NONE),
        (
            &mut v.widgets.hovered,
            p.control.lerp_to_gamma(p.ink, 0.09),
            p.ink,
            Stroke::new(1_f32, p.accent),
        ),
        (
            &mut v.widgets.active,
            p.chosen,
            p.accent,
            Stroke::new(1.5_f32, p.accent),
        ),
        (
            &mut v.widgets.open,
            p.chosen,
            p.accent,
            Stroke::new(1_f32, p.accent),
        ),
    ] {
        w.bg_fill = fill;
        w.weak_bg_fill = fill;
        w.fg_stroke = Stroke::new(1.4_f32, fg);
        w.bg_stroke = stroke;
        w.corner_radius = 6.into();
        w.expansion = 0.;
    }
    ctx.style_mut(|s| {
        s.visuals = v;
        s.animation_time = 0.13;
        s.spacing.item_spacing = vec2(12., 8.);
        s.spacing.button_padding = vec2(12., 7.);
        s.spacing.interact_size.y = 30.;
        s.spacing.window_margin = Margin::same(16);
        s.spacing.combo_width = 156.;
        for (style, size) in [
            (TextStyle::Small, 12.),
            (TextStyle::Body, 14.),
            (TextStyle::Button, 14.),
            (TextStyle::Heading, 18.),
        ] {
            s.text_styles.insert(style, FontId::proportional(size));
        }
        s.text_styles
            .insert(TextStyle::Monospace, FontId::monospace(14.));
    });
}
pub(super) fn surface(ui: &mut Ui, body: impl FnOnce(&mut Ui)) {
    Frame::new()
        .stroke(Stroke::new(1_f32, colors(ui).muted.gamma_multiply(0.14)))
        .fill(colors(ui).panel)
        .corner_radius(10)
        .inner_margin(16)
        .shadow(egui::epaint::Shadow {
            offset: [0, 3],
            blur: 12,
            spread: 0,
            color: Color32::from_black_alpha(if ui.visuals().dark_mode { 42 } else { 14 }),
        })
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            body(ui);
        });
}
pub(super) fn muted(ui: &mut Ui, text: impl Into<String>) {
    ui.colored_label(colors(ui).muted, text.into());
}
pub(super) fn row(ui: &mut Ui, key: &str, val: impl Into<String>) {
    let val = val.into();
    ui.horizontal_wrapped(|ui| {
        muted(ui, key);
        let width = ui
            .painter()
            .layout_no_wrap(val.clone(), FontId::monospace(14.), colors(ui).ink)
            .size()
            .x;
        ui.add_space((ui.available_size_before_wrap().x - width - 1.).max(0.));
        ui.monospace(val);
    });
}
pub(super) fn bar(ui: &mut Ui, value: Option<f32>, color: Color32) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 5.), Sense::hover());
    ui.painter().rect_filled(r, 2., colors(ui).control);
    if let Some(v) = value.filter(|v| *v > 0.) {
        ui.painter().rect_filled(
            Rect::from_min_size(r.min, vec2(r.width() * v.min(1.), r.height())),
            2.,
            color,
        );
    }
}
pub(super) fn switch(ui: &mut Ui, on: &mut bool, label: &str) -> Response {
    let p = colors(ui);
    let mut response = ui
        .horizontal(|ui| {
            let (r, response) = ui.allocate_exact_size(vec2(34., 20.), Sense::click());
            let t = ui.ctx().animate_bool(response.id, *on);
            ui.painter()
                .rect_filled(r, 10., p.control.lerp_to_gamma(p.accent, t));
            if response.has_focus() || response.hovered() {
                ui.painter().rect_stroke(
                    r.expand(2.),
                    12.,
                    Stroke::new(1_f32, p.accent),
                    StrokeKind::Outside,
                );
            }
            ui.painter().circle_filled(
                r.left_center() + vec2(10. + 14. * t, 0.),
                7.,
                p.ink.lerp_to_gamma(p.canvas, t),
            );
            let text = ui.add(Label::new(label).sense(Sense::click()));
            response.union(text)
        })
        .inner;
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response
}

pub(super) fn field(ui: &mut Ui, label: &str, value: &mut String) -> bool {
    if ui.available_width() < 410. {
        muted(ui, label);
        return ui
            .add(TextEdit::singleline(value).desired_width(f32::INFINITY))
            .changed();
    }
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(
            vec2(170., 28.),
            Layout::left_to_right(Align::Center),
            |ui| muted(ui, label),
        );
        ui.add(
            TextEdit::singleline(value)
                .margin(Margin::symmetric(8, 6))
                .desired_width((ui.available_width() - 18.).min(540.)),
        )
        .changed()
    })
    .inner
}

// Fade a component tint into the common surface without a texture or extra frame.
pub(super) fn wash(ui: &Ui, tint: Color32) {
    let origin = ui.min_rect().min - vec2(16., 16.);
    let width = ui.available_width() + 32.;
    let mut mesh = Mesh::default();
    let strength = if ui.visuals().dark_mode { 0.128 } else { 0.065 };
    for (i, (y, inset)) in [
        (0., 10.),
        (1., 6.),
        (3., 3.),
        (6., 1.),
        (10., 0.),
        (162., 0.),
    ]
    .into_iter()
    .enumerate()
    {
        let color = tint.gamma_multiply(strength * (1. - y / 162.));
        mesh.colored_vertex(origin + vec2(inset, y), color);
        mesh.colored_vertex(origin + vec2(width - inset, y), color.gamma_multiply(0.35));
        if i > 0 {
            let n = i as u32 * 2;
            mesh.add_triangle(n - 2, n - 1, n);
            mesh.add_triangle(n, n - 1, n + 1);
        }
    }
    ui.painter().add(mesh);
}

pub(super) fn fonts(ctx: &Context) {
    let mut defs = FontDefinitions::default();
    for (name, family, data) in [
        (
            "inter",
            FontFamily::Proportional,
            include_bytes!("../assets/fonts/Inter.ttf").as_slice(),
        ),
        (
            "jetbrains",
            FontFamily::Monospace,
            include_bytes!("../assets/fonts/JetBrainsMono.ttf").as_slice(),
        ),
    ] {
        defs.font_data
            .insert(name.into(), FontData::from_static(data).into());
        defs.families
            .entry(family)
            .or_default()
            .insert(0, name.into());
    }
    if let Some(dir) = std::env::var_os("WINDIR")
        && let Ok(data) = std::fs::read(std::path::PathBuf::from(dir).join("Fonts/segoeuib.ttf"))
    {
        defs.font_data
            .insert("bold".into(), FontData::from_owned(data).into());
    }
    let mut bold = defs.families[&FontFamily::Proportional].clone();
    if defs.font_data.contains_key("bold") {
        bold.insert(0, "bold".into());
    }
    defs.families
        .insert(FontFamily::Name("heading".into()), bold);
    ctx.set_fonts(defs);
}
pub(super) fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("heading".into()))
}
