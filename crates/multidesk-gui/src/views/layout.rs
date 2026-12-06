//! Editor visual de posição dos monitores.
//!
//! O monitor do host fica no centro; cada cliente é um cartão que pode ser
//! arrastado para uma das quatro bordas (ou de volta à bandeja de "não
//! posicionados"). Mudanças são gravadas e aplicadas ao host em execução.

use std::collections::{BTreeMap, BTreeSet};

use egui::{
    pos2, vec2, Align2, Color32, CornerRadius, FontId, Rect, RichText, Sense, Stroke, StrokeKind, Ui,
};
use multidesk_core::config::Neighbor;
use multidesk_core::input::ScreenSize;
use multidesk_core::topology::Edge;

use crate::app::MultideskApp;
use crate::theme;

const EDGES: [Edge; 4] = [Edge::Left, Edge::Right, Edge::Top, Edge::Bottom];
const FALLBACK_SCREEN: ScreenSize = ScreenSize { width: 1920, height: 1080 };

/// Estado do editor entre quadros.
#[derive(Debug, Default)]
pub struct LayoutEditor {
    dragging: Option<String>,
    new_name: String,
    /// Clientes conhecidos (adicionados à mão ou já posicionados alguma vez).
    known: BTreeSet<String>,
}

/// Onde um cartão foi solto.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Drop {
    Slot(Edge),
    Tray,
}

/// Texto curto para uma borda.
pub fn edge_label(edge: Edge) -> &'static str {
    match edge {
        Edge::Left => "à esquerda",
        Edge::Right => "à direita",
        Edge::Top => "acima",
        Edge::Bottom => "abaixo",
    }
}

fn edge_index(edge: Edge) -> usize {
    EDGES.iter().position(|e| *e == edge).unwrap_or(0)
}

/// Move `name` para `target` (ou remove do layout se `None`).
///
/// Se a borda de destino estiver ocupada, os dois trocam de lugar; se o
/// cartão arrastado vinha da bandeja, o ocupante volta para a bandeja.
/// Retorna `true` se algo mudou.
pub fn place(neighbors: &mut Vec<Neighbor>, name: &str, target: Option<Edge>) -> bool {
    let old = neighbors.iter().find(|n| n.name == name).map(|n| n.edge);
    if old == target {
        return false;
    }
    neighbors.retain(|n| n.name != name);
    if let Some(edge) = target {
        match old {
            Some(old_edge) => {
                if let Some(occupant) = neighbors.iter_mut().find(|n| n.edge == edge) {
                    occupant.edge = old_edge;
                }
            }
            None => neighbors.retain(|n| n.edge != edge),
        }
        neighbors.push(Neighbor { name: name.to_string(), edge });
    }
    neighbors.sort_by_key(|n| edge_index(n.edge));
    true
}

/// Um cartão de monitor desenhado no quadro.
struct Card {
    name: String,
    rect: Rect,
    placed: Option<Edge>,
}

impl MultideskApp {
    pub(crate) fn layout_view(&mut self, ui: &mut Ui) {
        let names = self.config.server.neighbors.iter().map(|n| &n.name);
        for name in names.chain(self.config.server.paired.iter().map(|p| &p.name)) {
            self.layout.known.insert(name.clone());
        }
        let connected: BTreeMap<String, ScreenSize> =
            self.controller.server_status.peers.iter().map(|(k, p)| (k.clone(), p.screen)).collect();

        let mut change: Option<(String, Option<Edge>)> = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.heading(RichText::new("Posição dos monitores").strong());
            theme::hint(
                ui,
                "Arraste cada cliente para a borda da tela do host por onde o cursor deve passar. \
                 Clique com o botão direito em um cartão para mais opções.",
            );
            ui.add_space(6.0);

            theme::section(ui, "Arranjo", |ui| {
                change = self.layout_canvas(ui, &connected);
                if self.controller.server_running() {
                    theme::hint(ui, "✔ O host está rodando: mudanças valem imediatamente.");
                } else {
                    theme::hint(ui, "As mudanças são gravadas e usadas quando o host for iniciado.");
                }
            });
            ui.add_space(6.0);

            ui.columns(2, |cols| {
                theme::section(&mut cols[0], "Adicionar cliente", |ui| self.add_client_form(ui, &connected));
                theme::section(&mut cols[1], "Tela do host", |ui| self.host_screen_form(ui));
            });
        });

        if let Some((name, target)) = change {
            let mut neighbors = self.config.server.neighbors.clone();
            if place(&mut neighbors, &name, target) {
                self.config.server.neighbors = neighbors.clone();
                self.controller.update_layout(neighbors);
                if self.save_config() {
                    let msg = match target {
                        Some(edge) => format!("{name} posicionado {}.", edge_label(edge)),
                        None => format!("{name} removido do layout."),
                    };
                    self.notify(msg, theme::OK);
                }
            }
        }
    }

    fn host_screen(&self) -> ScreenSize {
        self.config
            .server
            .screen
            .or(self.controller.server_status.screen)
            .or(self.detected_screen)
            .unwrap_or(FALLBACK_SCREEN)
    }

    /// Desenha o quadro e trata o arrastar. Retorna a mudança pedida, se houver.
    fn layout_canvas(
        &mut self,
        ui: &mut Ui,
        connected: &BTreeMap<String, ScreenSize>,
    ) -> Option<(String, Option<Edge>)> {
        let host_screen = self.host_screen();
        let aspect = (host_screen.height as f32 / host_screen.width.max(1) as f32).clamp(0.4, 1.0);
        let host_size = vec2(250.0, 250.0 * aspect);
        let slot = vec2(170.0, 100.0);
        let gap = 18.0;
        let width = ui.available_width();
        let height = host_size.y + 2.0 * (slot.y + gap) + 28.0;

        let (canvas, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        let c = canvas.center();
        let host_rect = Rect::from_center_size(c, host_size);
        let slot_rect = |edge: Edge| match edge {
            Edge::Left => Rect::from_center_size(pos2(host_rect.left() - gap - slot.x / 2.0, c.y), slot),
            Edge::Right => Rect::from_center_size(pos2(host_rect.right() + gap + slot.x / 2.0, c.y), slot),
            Edge::Top => Rect::from_center_size(pos2(c.x, host_rect.top() - gap - slot.y / 2.0), slot),
            Edge::Bottom => Rect::from_center_size(pos2(c.x, host_rect.bottom() + gap + slot.y / 2.0), slot),
        };

        // Bandeja de não posicionados.
        ui.add_space(4.0);
        ui.label(RichText::new("Não posicionados — arraste para uma borda").color(theme::MUTED));
        let placed: BTreeSet<&str> = self.config.server.neighbors.iter().map(|n| n.name.as_str()).collect();
        let tray_names: Vec<String> = self
            .layout
            .known
            .iter()
            .chain(connected.keys())
            .filter(|n| !placed.contains(n.as_str()))
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let card_size = vec2(150.0, 64.0);
        let per_row = ((width - 10.0) / (card_size.x + 10.0)).floor().max(1.0) as usize;
        let rows = tray_names.len().div_ceil(per_row).max(1);
        let (tray, _) =
            ui.allocate_exact_size(vec2(width, rows as f32 * (card_size.y + 10.0) + 10.0), Sense::hover());

        let mut cards: Vec<Card> = self
            .config
            .server
            .neighbors
            .iter()
            .map(|n| Card { name: n.name.clone(), rect: slot_rect(n.edge), placed: Some(n.edge) })
            .collect();
        for (i, name) in tray_names.iter().enumerate() {
            let (row, col) = (i / per_row, i % per_row);
            let min = tray.min
                + vec2(10.0 + col as f32 * (card_size.x + 10.0), 10.0 + row as f32 * (card_size.y + 10.0));
            cards.push(Card { name: name.clone(), rect: Rect::from_min_size(min, card_size), placed: None });
        }

        let pointer = ui.input(|i| i.pointer.latest_pos());
        let drop_at = |pos: egui::Pos2| -> Option<Drop> {
            EDGES
                .iter()
                .find(|e| slot_rect(**e).contains(pos))
                .map(|e| Drop::Slot(*e))
                .or_else(|| (tray.contains(pos)).then_some(Drop::Tray))
        };

        // Interação.
        let mut change = None;
        for card in &cards {
            let id = egui::Id::unique(("multidesk-monitor", &card.name));
            let resp = ui.interact(card.rect, id, Sense::click_and_drag());
            if resp.drag_started() {
                self.layout.dragging = Some(card.name.clone());
            }
            if resp.dragged() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
            } else if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
            }
            if resp.drag_stopped() {
                if let Some(target) = pointer.and_then(drop_at) {
                    let target = match target {
                        Drop::Slot(edge) => Some(edge),
                        Drop::Tray => None,
                    };
                    change = Some((card.name.clone(), target));
                }
                self.layout.dragging = None;
            }
            let is_connected = connected.contains_key(&card.name);
            resp.on_hover_text(match card.placed {
                Some(edge) => format!("{} fica {} do host", card.name, edge_label(edge)),
                None => format!("{}: arraste para uma borda", card.name),
            })
            .context_menu(|ui| {
                for edge in EDGES {
                    if card.placed != Some(edge)
                        && ui.button(format!("Posicionar {}", edge_label(edge))).clicked()
                    {
                        change = Some((card.name.clone(), Some(edge)));
                        ui.close();
                    }
                }
                if card.placed.is_some() && ui.button("Remover do layout").clicked() {
                    change = Some((card.name.clone(), None));
                    ui.close();
                }
                if card.placed.is_none() && !is_connected && ui.button("Esquecer este cliente").clicked() {
                    self.layout.known.remove(&card.name);
                    ui.close();
                }
            });
        }
        if self.layout.dragging.is_some() && !ui.input(|i| i.pointer.any_down()) {
            self.layout.dragging = None;
        }

        // Desenho.
        let painter = ui.painter_at(canvas.union(tray));
        painter.rect_filled(canvas, CornerRadius::same(10), Color32::from_rgb(12, 18, 33));
        painter.rect_filled(tray, CornerRadius::same(10), Color32::from_rgb(12, 18, 33));
        let hover_target = self.layout.dragging.as_ref().and(pointer).and_then(drop_at);
        if hover_target == Some(Drop::Tray) {
            painter.rect_stroke(
                tray,
                CornerRadius::same(10),
                Stroke::new(1.5, theme::ACCENT),
                StrokeKind::Inside,
            );
        }

        for edge in EDGES {
            let r = slot_rect(edge);
            let highlighted = hover_target == Some(Drop::Slot(edge));
            if highlighted {
                painter.rect_filled(r, CornerRadius::same(8), theme::ACCENT.gamma_multiply(0.18));
            }
            let color = if highlighted { theme::ACCENT } else { Color32::from_rgb(71, 85, 105) };
            let pts = [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()];
            painter.extend(egui::Shape::dashed_line(&pts, Stroke::new(1.5, color), 6.0, 4.0));
            if !cards.iter().any(|c| c.placed == Some(edge)) {
                for (dy, text) in [(-8.0, "solte aqui"), (9.0, edge_label(edge))] {
                    painter.text(
                        r.center() + vec2(0.0, dy),
                        Align2::CENTER_CENTER,
                        text,
                        FontId::proportional(13.0),
                        color,
                    );
                }
            }
        }

        draw_host(&painter, host_rect, &self.config.name, host_screen);

        for card in &cards {
            let dragging = self.layout.dragging.as_deref() == Some(card.name.as_str());
            let screen = connected.get(&card.name).copied();
            if dragging {
                draw_monitor(&painter, card.rect, &card.name, screen, 0.3);
            } else {
                draw_monitor(&painter, card.rect, &card.name, screen, 1.0);
            }
        }
        if let (Some(name), Some(pos)) = (self.layout.dragging.clone(), pointer) {
            let layer = egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("multidesk-drag-layer"));
            let top = ui.ctx().layer_painter(layer);
            let size = cards.iter().find(|c| c.name == name).map_or(card_size, |c| c.rect.size());
            draw_monitor(&top, Rect::from_center_size(pos, size), &name, connected.get(&name).copied(), 1.0);
        }

        change
    }

    fn add_client_form(&mut self, ui: &mut Ui, connected: &BTreeMap<String, ScreenSize>) {
        theme::hint(
            ui,
            "Clientes conectados aparecem sozinhos. Para posicionar antes de conectar, adicione pelo nome:",
        );
        ui.horizontal(|ui| {
            let resp = ui.add(
                egui::TextEdit::singleline(&mut self.layout.new_name)
                    .hint_text("nome do cliente")
                    .desired_width(200.0),
            );
            let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if ui.button("➕ Adicionar").clicked() || enter {
                let name = self.layout.new_name.trim().to_string();
                if name.is_empty() {
                    return;
                }
                if self.layout.known.contains(&name) || connected.contains_key(&name) {
                    self.notify(format!("{name} já está na lista."), theme::WARN);
                } else {
                    self.layout.known.insert(name.clone());
                    self.notify(format!("{name} adicionado. Arraste-o para uma borda."), theme::ACCENT);
                }
                self.layout.new_name.clear();
            }
        });
        theme::hint(ui, "Computadores pareados aparecem aqui sozinhos; use exatamente o nome do cliente.");
    }

    fn host_screen_form(&mut self, ui: &mut Ui) {
        let detected = self.detected_screen;
        ui.label(match detected {
            Some(s) => format!("Resolução detectada: {}×{}", s.width, s.height),
            None => "Não foi possível detectar a resolução.".to_string(),
        });
        let mut manual = self.config.server.screen.is_some();
        if ui.checkbox(&mut manual, "Definir resolução manualmente").changed() {
            self.config.server.screen = manual.then(|| detected.unwrap_or(FALLBACK_SCREEN));
        }
        if let Some(s) = &mut self.config.server.screen {
            ui.horizontal(|ui| {
                ui.add(egui::DragValue::new(&mut s.width).range(320..=16384).suffix(" px"));
                ui.label("×");
                ui.add(egui::DragValue::new(&mut s.height).range(200..=16384).suffix(" px"));
            });
        }
        theme::hint(ui, "Útil se a detecção falhar. Requer reiniciar o host.");
    }
}

fn draw_host(painter: &egui::Painter, rect: Rect, name: &str, screen: ScreenSize) {
    painter.rect(
        rect,
        CornerRadius::same(8),
        Color32::from_rgb(49, 46, 129),
        Stroke::new(2.0, theme::INDIGO),
        StrokeKind::Inside,
    );
    let inner = rect.shrink(8.0);
    painter.rect_filled(inner, CornerRadius::same(4), Color32::from_rgb(30, 27, 75));
    painter.text(
        inner.center() - vec2(0.0, 14.0),
        Align2::CENTER_CENTER,
        "HOST",
        FontId::proportional(12.0),
        theme::MUTED,
    );
    painter.text(
        inner.center() + vec2(0.0, 4.0),
        Align2::CENTER_CENTER,
        name,
        FontId::proportional(17.0),
        Color32::WHITE,
    );
    painter.text(
        inner.center() + vec2(0.0, 24.0),
        Align2::CENTER_CENTER,
        format!("{}×{}", screen.width, screen.height),
        FontId::monospace(12.0),
        theme::MUTED,
    );
}

fn draw_monitor(painter: &egui::Painter, rect: Rect, name: &str, screen: Option<ScreenSize>, alpha: f32) {
    let border = if screen.is_some() { theme::ACCENT } else { theme::MUTED };
    painter.rect(
        rect,
        CornerRadius::same(8),
        Color32::from_rgb(30, 41, 59).gamma_multiply(alpha),
        Stroke::new(1.5, border.gamma_multiply(alpha)),
        StrokeKind::Inside,
    );
    let text = Color32::WHITE.gamma_multiply(alpha);
    let sub = theme::MUTED.gamma_multiply(alpha);
    let center = rect.center();
    let dot = pos2(rect.left() + 12.0, rect.top() + 12.0);
    painter.circle_filled(
        dot,
        4.0,
        if screen.is_some() { theme::OK } else { theme::MUTED }.gamma_multiply(alpha),
    );
    painter.text(center - vec2(0.0, 8.0), Align2::CENTER_CENTER, name, FontId::proportional(15.0), text);
    let detail = match screen {
        Some(s) => format!("{}×{} · conectado", s.width, s.height),
        None => "desconectado".to_string(),
    };
    painter.text(center + vec2(0.0, 12.0), Align2::CENTER_CENTER, detail, FontId::proportional(11.5), sub);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(name: &str, edge: Edge) -> Neighbor {
        Neighbor { name: name.into(), edge }
    }

    #[test]
    fn place_from_tray_displaces_occupant() {
        let mut v = vec![n("a", Edge::Right)];
        assert!(place(&mut v, "b", Some(Edge::Right)));
        assert_eq!(v, vec![n("b", Edge::Right)]);
    }

    #[test]
    fn moving_between_edges_swaps() {
        let mut v = vec![n("a", Edge::Left), n("b", Edge::Right)];
        assert!(place(&mut v, "a", Some(Edge::Right)));
        assert_eq!(v, vec![n("b", Edge::Left), n("a", Edge::Right)]);
    }

    #[test]
    fn moving_to_free_edge_and_removing() {
        let mut v = vec![n("a", Edge::Left)];
        assert!(place(&mut v, "a", Some(Edge::Top)));
        assert_eq!(v, vec![n("a", Edge::Top)]);
        assert!(!place(&mut v, "a", Some(Edge::Top)));
        assert!(place(&mut v, "a", None));
        assert!(v.is_empty());
        assert!(!place(&mut v, "a", None));
    }
}
