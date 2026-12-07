//! Identidade visual da interface (cores do ícone: índigo → verde-água).

use egui::{Color32, CornerRadius, Frame, Margin, RichText, Stroke, Ui};

pub const ACCENT: Color32 = Color32::from_rgb(20, 184, 166);
pub const ACCENT_STRONG: Color32 = Color32::from_rgb(13, 148, 136);
pub const INDIGO: Color32 = Color32::from_rgb(79, 70, 229);
pub const OK: Color32 = Color32::from_rgb(34, 197, 94);
pub const WARN: Color32 = Color32::from_rgb(245, 158, 11);
pub const ERROR: Color32 = Color32::from_rgb(239, 68, 68);
pub const MUTED: Color32 = Color32::from_rgb(148, 163, 184);

const BG: Color32 = Color32::from_rgb(15, 23, 42);
const PANEL: Color32 = Color32::from_rgb(17, 24, 39);
const CARD: Color32 = Color32::from_rgb(30, 41, 59);
const CARD_BORDER: Color32 = Color32::from_rgb(51, 65, 85);

/// Aplica o tema escuro do multidesk.
pub fn apply(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = egui::vec2(8.0, 8.0);
        style.spacing.button_padding = egui::vec2(12.0, 6.0);
        style.spacing.interact_size.y = 28.0;

        let v = &mut style.visuals;
        v.panel_fill = PANEL;
        v.window_fill = PANEL;
        v.extreme_bg_color = BG;
        v.faint_bg_color = CARD;
        v.hyperlink_color = ACCENT;
        v.selection.bg_fill = ACCENT_STRONG;
        v.selection.stroke = Stroke::new(1.0, Color32::WHITE);

        let radius = CornerRadius::same(6);
        for w in [
            &mut v.widgets.noninteractive,
            &mut v.widgets.inactive,
            &mut v.widgets.hovered,
            &mut v.widgets.active,
            &mut v.widgets.open,
        ] {
            w.corner_radius = radius;
        }
        v.widgets.inactive.weak_bg_fill = Color32::from_rgb(51, 65, 85);
        v.widgets.inactive.bg_fill = Color32::from_rgb(51, 65, 85);
        v.widgets.hovered.weak_bg_fill = Color32::from_rgb(71, 85, 105);
        v.widgets.hovered.bg_fill = Color32::from_rgb(71, 85, 105);
        v.widgets.active.weak_bg_fill = ACCENT_STRONG;
        v.widgets.active.bg_fill = ACCENT_STRONG;
    });
}

/// Moldura de "cartão" usada para agrupar seções.
pub fn card() -> Frame {
    Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0, CARD_BORDER))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(14))
}

/// Cartão com título.
pub fn section<R>(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    card()
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(title).strong().size(15.0));
            ui.add_space(4.0);
            add(ui)
        })
        .inner
}

/// "Pílula" colorida de status.
pub fn pill(ui: &mut Ui, text: &str, color: Color32) {
    Frame::new()
        .fill(color.gamma_multiply(0.18))
        .stroke(Stroke::new(1.0, color))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(10, 3))
        .show(ui, |ui| {
            ui.label(RichText::new(text).color(color).strong());
        });
}

/// Botão de destaque (ação principal).
pub fn primary_button(ui: &mut Ui, text: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(text).strong().color(Color32::WHITE))
            .fill(ACCENT_STRONG)
            .min_size(egui::vec2(150.0, 34.0)),
    )
}

/// Botão de parada.
pub fn danger_button(ui: &mut Ui, text: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(text).strong().color(Color32::WHITE))
            .fill(Color32::from_rgb(185, 28, 28))
            .min_size(egui::vec2(150.0, 34.0)),
    )
}

/// Texto de ajuda discreto.
pub fn hint(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).color(MUTED).size(12.5));
}

/// Bolinha de status (desenhada, sem depender de fonte) seguida de um texto.
pub fn status_line(ui: &mut Ui, text: &str, color: Color32, filled: bool) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        // Em layouts da direita para a esquerda, a ordem de inserção se inverte.
        let rtl = ui.layout().prefer_right_to_left();
        if rtl {
            ui.label(RichText::new(text).color(color));
        }
        let (rect, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
        if filled {
            ui.painter().circle_filled(rect.center(), 4.5, color);
        } else {
            ui.painter().circle_stroke(rect.center(), 4.0, Stroke::new(1.5, color));
        }
        if !rtl {
            ui.label(RichText::new(text).color(color));
        }
    });
}

/// Medidor horizontal de nível de áudio (0.0–1.0).
pub fn level_meter(ui: &mut Ui, label: &str, level: f32) {
    ui.horizontal(|ui| {
        ui.add_sized([150.0, 16.0], egui::Label::new(RichText::new(label).color(MUTED).size(12.5)));
        let (rect, _) = ui.allocate_exact_size(egui::vec2(160.0, 8.0), egui::Sense::hover());
        let painter = ui.painter();
        painter.rect_filled(rect, CornerRadius::same(3), ui.visuals().extreme_bg_color);
        // Escala aproximadamente logarítmica: fala comum aparece bem.
        let shown = (level.clamp(0.0, 1.0).sqrt() * rect.width()).max(0.0);
        if shown > 0.5 {
            let color = if level > 0.9 { WARN } else { OK };
            let bar = egui::Rect::from_min_size(rect.min, egui::vec2(shown, rect.height()));
            painter.rect_filled(bar, CornerRadius::same(3), color);
        }
    });
}
