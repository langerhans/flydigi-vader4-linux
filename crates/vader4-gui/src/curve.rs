//! Interactive response-curve editor: drag the inner points, double-click to reset.

use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, Ui, Vec2};
use vader4_core::model::CurvePoint;

use crate::theme;

/// Draws an editable curve. The first and last points are fixed; inner points can be dragged
/// (x stays between its neighbours). Returns `true` when the curve changed.
pub fn editor(ui: &mut Ui, id_salt: &str, curve: &mut [CurvePoint]) -> bool {
    let width = ui.available_width().clamp(220.0, 340.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, width * 0.62), Sense::hover());
    let plot = rect.shrink(14.0);
    let painter = ui.painter_at(rect);
    let id = ui.make_persistent_id(id_salt);

    painter.rect_filled(rect, 8.0, theme::BG);
    painter.rect_stroke(rect, 8.0, Stroke::new(1.0_f32, theme::CARD_STROKE));
    let grid = Stroke::new(1.0_f32, Color32::from_rgb(36, 40, 49));
    for i in 1..4 {
        let f = i as f32 / 4.0;
        let x = plot.left() + f * plot.width();
        let y = plot.bottom() - f * plot.height();
        painter.line_segment([Pos2::new(x, plot.top()), Pos2::new(x, plot.bottom())], grid);
        painter.line_segment([Pos2::new(plot.left(), y), Pos2::new(plot.right(), y)], grid);
    }
    painter.line_segment(
        [plot.left_bottom(), plot.right_top()],
        Stroke::new(1.0_f32, Color32::from_rgb(58, 64, 77)),
    );

    let to_screen = |p: CurvePoint| -> Pos2 {
        Pos2::new(
            plot.left() + f32::from(p.x.min(100)) / 100.0 * plot.width(),
            plot.bottom() - f32::from(p.y.min(100)) / 100.0 * plot.height(),
        )
    };
    let from_screen = |pos: Pos2| -> (u8, u8) {
        let x = ((pos.x - plot.left()) / plot.width() * 100.0).round().clamp(0.0, 100.0);
        let y = ((plot.bottom() - pos.y) / plot.height() * 100.0).round().clamp(0.0, 100.0);
        (x as u8, y as u8)
    };

    let mut changed = false;
    let n = curve.len();

    // Background interaction: double-click resets inner points onto the straight line.
    let bg = ui.interact(rect, id.with("bg"), Sense::click());
    if bg.double_clicked() && n > 2 {
        let (a, b) = (curve[0], curve[n - 1]);
        for (i, p) in curve.iter_mut().enumerate().take(n - 1).skip(1) {
            let t = i as f32 / (n - 1) as f32;
            p.x = (f32::from(a.x) + t * (f32::from(b.x) - f32::from(a.x))).round() as u8;
            p.y = (f32::from(a.y) + t * (f32::from(b.y) - f32::from(a.y))).round() as u8;
        }
        changed = true;
    }

    let mut hovered_label = None;
    for i in 1..n.saturating_sub(1) {
        let center = to_screen(curve[i]);
        let handle = Rect::from_center_size(center, Vec2::splat(18.0));
        let resp = ui.interact(handle, id.with(i), Sense::drag());
        if resp.dragged() {
            if let Some(pos) = resp.interact_pointer_pos() {
                let (x, y) = from_screen(pos);
                let (lo, hi) = (curve[i - 1].x, curve[i + 1].x);
                let new = CurvePoint {
                    x: x.clamp(lo, hi.max(lo)),
                    y,
                };
                if new != curve[i] {
                    curve[i] = new;
                    changed = true;
                }
            }
        }
        if resp.hovered() || resp.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
            hovered_label = Some((to_screen(curve[i]), curve[i]));
        }
    }

    let pts: Vec<Pos2> = curve.iter().map(|p| to_screen(*p)).collect();
    painter.add(egui::Shape::line(pts.clone(), Stroke::new(2.5_f32, theme::ACCENT)));
    for (i, p) in pts.iter().enumerate() {
        if i == 0 || i == n - 1 {
            painter.circle_filled(*p, 3.5, theme::MUTED);
        } else {
            painter.circle(*p, 6.0, Color32::WHITE, Stroke::new(2.0_f32, theme::ACCENT));
        }
    }
    if let Some((pos, p)) = hovered_label {
        painter.text(
            pos + Vec2::new(10.0, -10.0),
            Align2::LEFT_BOTTOM,
            format!("{}% → {}%", p.x, p.y),
            FontId::proportional(12.0),
            theme::TEXT,
        );
    }
    painter.text(
        rect.right_bottom() + Vec2::new(-8.0, -2.0),
        Align2::RIGHT_BOTTOM,
        "input →",
        FontId::proportional(10.5),
        theme::MUTED,
    );
    painter.text(
        rect.left_top() + Vec2::new(6.0, 2.0),
        Align2::LEFT_TOP,
        "↑ output",
        FontId::proportional(10.5),
        theme::MUTED,
    );
    theme::hint(ui, "Drag the points to shape the response · double-click to reset");
    changed
}
