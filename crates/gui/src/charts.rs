use super::{TelemetryReading, WinOptApp, design::colors};
use eframe::egui::*;

fn gradient(mesh: &mut Mesh, a: Pos2, b: Pos2, bottom: f32, color: Color32) {
    let n = mesh.vertices.len() as u32;
    for v in [a, b] {
        mesh.colored_vertex(v, color.gamma_multiply(0.27));
    }
    for v in [b, a] {
        mesh.colored_vertex(pos2(v.x, bottom), color.gamma_multiply(0.015));
    }
    mesh.add_triangle(n, n + 1, n + 2);
    mesh.add_triangle(n, n + 2, n + 3);
}

impl WinOptApp {
    pub(super) fn chart(
        &self,
        ui: &mut Ui,
        height: f32,
        color: Color32,
        metric: impl Fn(&TelemetryReading) -> Option<f32>,
    ) {
        let (area, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        if !ui.is_rect_visible(area) || area.width() < 80. {
            return;
        }
        let p = colors(ui);
        let r = Rect::from_min_max(area.min + vec2(44., 9.), area.max - vec2(2., 9.));
        let paint = ui.painter();
        // A faint tint belongs to the grid. Data fills only span actual samples.
        let mut background = Mesh::default();
        for point in [r.left_top(), r.right_top()] {
            background.colored_vertex(point, Color32::TRANSPARENT);
        }
        for point in [r.right_bottom(), r.left_bottom()] {
            background.colored_vertex(
                point,
                color.gamma_multiply(if ui.visuals().dark_mode { 0.072 } else { 0.04 }),
            );
        }
        background.add_triangle(0, 1, 2);
        background.add_triangle(0, 2, 3);
        paint.add(background);
        let grid = Stroke::new(
            1_f32,
            p.muted.lerp_to_gamma(color, 0.35).gamma_multiply(0.27),
        );
        let font = FontId::proportional(11.5);
        let steps = if height >= 165. { 10 } else { 5 };
        for i in 0..=steps {
            let y = r.bottom() - r.height() * i as f32 / steps as f32;
            paint.hline(r.x_range(), y, grid);
            paint.text(
                pos2(r.left() - 8., y),
                Align2::RIGHT_CENTER,
                format!("{} %", i * 100 / steps),
                font.clone(),
                p.ink.gamma_multiply(0.85),
            );
        }
        let cols = (r.width() / 32.).round().clamp(6., 24.) as usize;
        for i in 0..=cols {
            paint.vline(
                r.left() + r.width() * i as f32 / cols as f32,
                r.y_range(),
                grid,
            );
        }
        let end = self.latest().map_or(0., |s| s.elapsed_seconds);
        let span = self
            .readings
            .front()
            .map_or(0., |s| end - s.elapsed_seconds)
            .max(if self.prefs.slow { 60. } else { 12. });
        let mut mesh = Mesh::default();
        let mut previous = None;
        let mut segments = Vec::new();
        let mut closest = None;
        let mut distance = f32::MAX;
        let hover = response.hover_pos();
        for s in &self.readings {
            let ago = end - s.elapsed_seconds;
            let x = r.right() - r.width() * (ago / span) as f32;
            let v = metric(s).filter(|v| v.is_finite());
            if let Some(h) = hover
                && (x - h.x).abs() < distance
            {
                distance = (x - h.x).abs();
                closest = Some((x, ago, v));
            }
            let Some(v) = v else {
                previous = None;
                continue;
            };
            let point = pos2(x, r.bottom() - r.height() * v.clamp(0., 100.) / 100.);
            if let Some(a) = previous {
                gradient(&mut mesh, a, point, r.bottom(), color);
                segments.push(Shape::line_segment([a, point], Stroke::new(1.7_f32, color)));
            } else {
                segments.push(Shape::circle_filled(point, 2., color));
            }
            previous = Some(point);
        }
        if !mesh.is_empty() {
            paint.add(mesh);
        }
        paint.extend(segments);
        if let Some(v) = previous {
            paint.circle_filled(v, 3., color);
        }
        if let Some((x, ago, v)) = closest
            && distance <= (r.width() / ((self.readings.len() as f32).max(4.))).max(10.)
        {
            paint.vline(x, r.y_range(), Stroke::new(1_f32, p.muted));
            let value = v.map_or_else(|| "—".into(), |v| format!("{v:.1}%"));
            response.on_hover_text(format!("−{ago:.1} {}   {value}", self.tr("с", "s")));
        }
    }
}

// Include endpoints and local extrema in their original order, never averages.
pub(super) fn envelope(n: usize, budget: usize, value: impl Fn(usize) -> f64) -> Vec<[f64; 2]> {
    let bucket = n.div_ceil(budget.max(1)).max(1);
    if bucket <= 4 {
        return (0..n).map(|i| [i as f64, value(i)]).collect();
    }
    let mut out = Vec::with_capacity(4 * budget);
    for start in (0..n).step_by(bucket) {
        let end = (start + bucket).min(n) - 1;
        let (mut lo, mut hi) = (start, start);
        for i in start + 1..=end {
            if value(i) < value(lo) {
                lo = i;
            }
            if value(i) > value(hi) {
                hi = i;
            }
        }
        for i in [start, lo.min(hi), lo.max(hi), end] {
            let point = [i as f64, value(i)];
            if out.last() != Some(&point) {
                out.push(point);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn envelope_keeps_spikes_and_order() {
        let samples = envelope(1000, 10, |i| match i {
            27 => 95.,
            28 => 1.,
            _ => 10.,
        });
        assert!(samples.contains(&[27., 95.]) && samples.contains(&[28., 1.]));
        assert!(samples.windows(2).all(|p| p[0][0] < p[1][0]));
        assert!(samples.len() <= 40);
    }

    #[test]
    fn fill_preserves_both_peak_coordinates() {
        let mut mesh = Mesh::default();
        let a = pos2(0., 90.);
        let b = pos2(1., 0.);
        gradient(&mut mesh, a, b, 100., Color32::WHITE);
        assert_eq!(mesh.vertices[0].pos, a);
        assert_eq!(mesh.vertices[1].pos, b);
        assert_eq!(mesh.indices.len(), 6);
    }
}
