//! Topologia de telas e roteamento de foco.
//!
//! O [`FocusRouter`] é uma máquina de estados pura: recebe eventos de entrada
//! capturados no servidor e decide se cada evento segue para o sistema local
//! ou é encaminhado a um cliente. Ele também mantém a posição virtual do
//! cursor na tela remota, de modo que o cliente recebe sempre coordenadas
//! absolutas (sem acúmulo de aceleração de mouse).
//!
//! Enquanto o foco está remoto o cursor local é "estacionado" no centro da
//! tela e cada movimento é interpretado como deslocamento relativo a ele.

use std::collections::HashMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::input::{InputEvent, KeyCode, ScreenSize};
use crate::protocol::ControlMessage;

/// Borda da tela local onde um vizinho está posicionado.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Edge {
    Left,
    Right,
    Top,
    Bottom,
}

impl Edge {
    pub fn opposite(self) -> Edge {
        match self {
            Edge::Left => Edge::Right,
            Edge::Right => Edge::Left,
            Edge::Top => Edge::Bottom,
            Edge::Bottom => Edge::Top,
        }
    }
}

/// O que fazer com o evento original capturado localmente.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Deixar o evento chegar ao sistema local.
    Pass,
    /// Bloquear o evento localmente (ele foi encaminhado a um cliente).
    Suppress,
}

/// Efeitos colaterais solicitados pelo roteador.
#[derive(Debug, Clone, PartialEq)]
pub enum RouterAction {
    /// Enviar uma mensagem de controle ao cliente indicado.
    Send { peer: Arc<str>, msg: ControlMessage },
    /// Mover o cursor local para a posição absoluta indicada.
    WarpLocal { x: f64, y: f64 },
}

/// Tecla que devolve o foco imediatamente ao computador principal.
pub const RELEASE_KEY: KeyCode = KeyCode::ScrollLock;

/// A cada quantos eventos sem sincronia o reposicionamento é reenviado.
const RESYNC_EVERY: u32 = 8;

/// Distância máxima (px) entre o eco do reposicionamento e o centro teórico.
/// A conversão para coordenadas absolutas do sistema pode arredondar alguns
/// pixels, principalmente com escala de tela diferente de 100%.
const SYNC_TOLERANCE: f64 = 3.0;

#[derive(Debug, Clone)]
struct RemoteFocus {
    peer: Arc<str>,
    edge: Edge,
    screen: ScreenSize,
    x: f64,
    y: f64,
    /// Posição real do cursor local estacionado (eco do reposicionamento).
    /// `None` até o eco chegar; antes disso nenhum delta é aceito.
    anchor: Option<(f64, f64)>,
    unsynced_events: u32,
}

#[derive(Debug, Clone)]
enum Focus {
    Local,
    Remote(RemoteFocus),
}

/// Máquina de estados de foco do servidor.
#[derive(Debug)]
pub struct FocusRouter {
    local: ScreenSize,
    neighbors: HashMap<Edge, Arc<str>>,
    connected: HashMap<Arc<str>, ScreenSize>,
    focus: Focus,
    /// Se o backend de captura consegue bloquear eventos locais. Sem isso o
    /// cursor local precisa ser recentralizado a cada movimento.
    can_suppress: bool,
}

impl FocusRouter {
    pub fn new<I, S>(local: ScreenSize, neighbors: I, can_suppress: bool) -> Self
    where
        I: IntoIterator<Item = (Edge, S)>,
        S: Into<Arc<str>>,
    {
        Self {
            local,
            neighbors: neighbors.into_iter().map(|(e, n)| (e, n.into())).collect(),
            connected: HashMap::new(),
            focus: Focus::Local,
            can_suppress,
        }
    }

    /// Registra um cliente conectado. Retorna `true` se ele tem uma borda no
    /// layout; clientes sem posição ficam conectados, mas inacessíveis até
    /// serem posicionados com [`FocusRouter::set_neighbors`].
    pub fn peer_connected(&mut self, name: &str, screen: ScreenSize) -> bool {
        let key = self.neighbors.values().find(|n| n.as_ref() == name).cloned();
        let placed = key.is_some();
        self.connected.insert(key.unwrap_or_else(|| name.into()), screen);
        placed
    }

    /// Substitui o layout de vizinhos sem derrubar conexões.
    ///
    /// Se o cliente com foco deixar de estar no layout, o foco permanece com
    /// ele até o cursor voltar, para não prender teclas no meio de um gesto.
    pub fn set_neighbors<I, S>(&mut self, neighbors: I)
    where
        I: IntoIterator<Item = (Edge, S)>,
        S: Into<Arc<str>>,
    {
        self.neighbors = neighbors.into_iter().map(|(e, n)| (e, n.into())).collect();
        // Reaponta as chaves dos conectados para os `Arc` do novo layout.
        let connected = std::mem::take(&mut self.connected);
        for (name, screen) in connected {
            let key = self.neighbors.values().find(|n| n.as_ref() == name.as_ref()).cloned().unwrap_or(name);
            self.connected.insert(key, screen);
        }
    }

    /// Borda ocupada por um cliente, se houver.
    pub fn edge_of(&self, name: &str) -> Option<Edge> {
        self.neighbors.iter().find(|(_, n)| n.as_ref() == name).map(|(e, _)| *e)
    }

    /// Remove um cliente; se ele tinha o foco, o foco volta para o servidor.
    pub fn peer_disconnected(&mut self, name: &str, out: &mut impl FnMut(RouterAction)) {
        self.connected.remove(name);
        if matches!(&self.focus, Focus::Remote(r) if r.peer.as_ref() == name) {
            self.focus = Focus::Local;
            let (cx, cy) = self.local.center();
            out(RouterAction::WarpLocal { x: cx, y: cy });
        }
    }

    /// Nome do cliente com foco, se houver.
    pub fn focused_peer(&self) -> Option<&str> {
        match &self.focus {
            Focus::Local => None,
            Focus::Remote(r) => Some(&r.peer),
        }
    }

    pub fn local_screen(&self) -> ScreenSize {
        self.local
    }

    /// Processa um evento capturado no servidor.
    pub fn handle(&mut self, ev: InputEvent, out: &mut impl FnMut(RouterAction)) -> Decision {
        match self.focus {
            Focus::Local => self.handle_local(ev, out),
            Focus::Remote(_) => self.handle_remote(ev, out),
        }
    }

    fn handle_local(&mut self, ev: InputEvent, out: &mut impl FnMut(RouterAction)) -> Decision {
        let InputEvent::MouseMove { x, y } = ev else {
            return Decision::Pass;
        };
        let Some((edge, peer, screen)) = self.crossing(x, y) else {
            return Decision::Pass;
        };

        let (rx, ry) = self.entry_point(edge, screen, x, y);
        let (ax, ay) = self.local.center();
        out(RouterAction::Send { peer: peer.clone(), msg: ControlMessage::Enter { x: rx, y: ry } });
        out(RouterAction::WarpLocal { x: ax, y: ay });
        self.focus =
            Focus::Remote(RemoteFocus { peer, edge, screen, x: rx, y: ry, anchor: None, unsynced_events: 0 });
        Decision::Suppress
    }

    fn handle_remote(&mut self, ev: InputEvent, out: &mut impl FnMut(RouterAction)) -> Decision {
        let (ax, ay) = self.local.center();
        let local = self.local;
        let can_suppress = self.can_suppress;
        let Focus::Remote(r) = &mut self.focus else {
            unreachable!("handle_remote chamado com foco local");
        };

        match ev {
            InputEvent::Key { key: RELEASE_KEY, pressed } => {
                if pressed {
                    let peer = r.peer.clone();
                    self.leave(peer, (ax, ay), out);
                }
                Decision::Suppress
            }
            InputEvent::MouseMove { x, y } => {
                let Some((px, py)) = r.anchor else {
                    if (x - ax).abs() <= SYNC_TOLERANCE && (y - ay).abs() <= SYNC_TOLERANCE {
                        // Eco do reposicionamento: precisa chegar ao sistema,
                        // senão o cursor local nunca sai da borda e cada
                        // movimento vira um salto até o limite da tela.
                        r.anchor = Some((x, y));
                        return Decision::Pass;
                    }
                    r.unsynced_events += 1;
                    if r.unsynced_events % RESYNC_EVERY == 0 {
                        out(RouterAction::WarpLocal { x: ax, y: ay });
                    }
                    return Decision::Suppress;
                };
                let (dx, dy) = (x - px, y - py);
                if dx == 0.0 && dy == 0.0 {
                    return Decision::Suppress;
                }

                let (nx, ny) = (r.x + dx, r.y + dy);
                if let Some(back) = exit_point(r.edge, r.screen, local, nx, ny) {
                    let peer = r.peer.clone();
                    self.leave(peer, back, out);
                    return Decision::Suppress;
                }

                let (cx, cy) = r.screen.clamp(nx, ny);
                r.x = cx;
                r.y = cy;
                out(RouterAction::Send {
                    peer: r.peer.clone(),
                    msg: ControlMessage::Input(InputEvent::MouseMove { x: cx, y: cy }),
                });
                if !can_suppress {
                    out(RouterAction::WarpLocal { x: ax, y: ay });
                }
                Decision::Suppress
            }
            other => {
                out(RouterAction::Send { peer: r.peer.clone(), msg: ControlMessage::Input(other) });
                Decision::Suppress
            }
        }
    }

    fn leave(&mut self, peer: Arc<str>, local_pos: (f64, f64), out: &mut impl FnMut(RouterAction)) {
        out(RouterAction::Send { peer, msg: ControlMessage::Leave });
        out(RouterAction::WarpLocal { x: local_pos.0, y: local_pos.1 });
        self.focus = Focus::Local;
    }

    /// Detecta se `(x, y)` toca uma borda com vizinho conectado.
    fn crossing(&self, x: f64, y: f64) -> Option<(Edge, Arc<str>, ScreenSize)> {
        let s = self.local;
        let candidates = [
            (x <= 0.0, Edge::Left),
            (x >= s.max_x(), Edge::Right),
            (y <= 0.0, Edge::Top),
            (y >= s.max_y(), Edge::Bottom),
        ];
        candidates.into_iter().filter(|(hit, _)| *hit).find_map(|(_, edge)| {
            let peer = self.neighbors.get(&edge)?;
            let screen = self.connected.get(peer)?;
            Some((edge, peer.clone(), *screen))
        })
    }

    /// Posição de entrada na tela remota, preservando a proporção ao longo da borda.
    fn entry_point(&self, edge: Edge, remote: ScreenSize, x: f64, y: f64) -> (f64, f64) {
        let fx = ratio(x, self.local.max_x());
        let fy = ratio(y, self.local.max_y());
        match edge {
            Edge::Right => (0.0, fy * remote.max_y()),
            Edge::Left => (remote.max_x(), fy * remote.max_y()),
            Edge::Top => (fx * remote.max_x(), remote.max_y()),
            Edge::Bottom => (fx * remote.max_x(), 0.0),
        }
    }
}

/// Se o cursor virtual saiu da tela remota pela borda que leva de volta ao
/// servidor, retorna a posição correspondente na tela local.
fn exit_point(edge: Edge, remote: ScreenSize, local: ScreenSize, x: f64, y: f64) -> Option<(f64, f64)> {
    let fx = ratio(x, remote.max_x());
    let fy = ratio(y, remote.max_y());
    // Uma margem de 1px evita reentrar imediatamente na borda.
    match edge {
        Edge::Right if x < 0.0 => Some(((local.max_x() - 1.0).max(0.0), fy * local.max_y())),
        Edge::Left if x > remote.max_x() => Some((1.0, fy * local.max_y())),
        Edge::Top if y > remote.max_y() => Some((fx * local.max_x(), 1.0)),
        Edge::Bottom if y < 0.0 => Some((fx * local.max_x(), (local.max_y() - 1.0).max(0.0))),
        _ => None,
    }
}

fn ratio(v: f64, max: f64) -> f64 {
    if max <= 0.0 {
        0.0
    } else {
        (v / max).clamp(0.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::MouseButton;

    const LOCAL: ScreenSize = ScreenSize::new(1920, 1080);
    const REMOTE: ScreenSize = ScreenSize::new(1366, 768);

    fn router() -> FocusRouter {
        let mut r = FocusRouter::new(LOCAL, [(Edge::Right, "notebook")], true);
        assert!(r.peer_connected("notebook", REMOTE));
        r
    }

    fn run(r: &mut FocusRouter, ev: InputEvent) -> (Decision, Vec<RouterAction>) {
        let mut actions = Vec::new();
        let d = r.handle(ev, &mut |a| actions.push(a));
        (d, actions)
    }

    fn mv(x: f64, y: f64) -> InputEvent {
        InputEvent::MouseMove { x, y }
    }

    /// Entra na tela remota e sincroniza com o eco do reposicionamento.
    fn enter(r: &mut FocusRouter) {
        run(r, mv(1919.0, 540.0));
        run(r, mv(960.0, 540.0));
    }

    #[test]
    fn local_moves_pass_through() {
        let mut r = router();
        let (d, a) = run(&mut r, mv(500.0, 500.0));
        assert_eq!(d, Decision::Pass);
        assert!(a.is_empty());
    }

    #[test]
    fn hitting_edge_without_connected_neighbor_does_nothing() {
        let mut r = FocusRouter::new(LOCAL, [(Edge::Right, "notebook")], true);
        let (d, _) = run(&mut r, mv(1919.0, 10.0));
        assert_eq!(d, Decision::Pass);
        let (d, _) = run(&mut r, mv(0.0, 10.0));
        assert_eq!(d, Decision::Pass);
    }

    #[test]
    fn crossing_right_edge_enters_remote_with_proportional_y() {
        let mut r = router();
        let (d, a) = run(&mut r, mv(1919.0, 1079.0 / 2.0));
        assert_eq!(d, Decision::Suppress);
        assert_eq!(r.focused_peer(), Some("notebook"));
        match &a[0] {
            RouterAction::Send { msg: ControlMessage::Enter { x, y }, .. } => {
                assert_eq!(*x, 0.0);
                assert!((y - 767.0 / 2.0).abs() < 1e-9);
            }
            other => panic!("ação inesperada: {other:?}"),
        }
        assert_eq!(a[1], RouterAction::WarpLocal { x: 960.0, y: 540.0 });
    }

    #[test]
    fn warp_echo_reaches_the_system() {
        let mut r = router();
        run(&mut r, mv(1919.0, 540.0));
        // O eco do reposicionamento precisa passar, senão o cursor local fica
        // preso na borda (bug do cursor travado no canto do cliente).
        let (d, a) = run(&mut r, mv(960.0, 540.0));
        assert_eq!(d, Decision::Pass);
        assert!(a.is_empty());
    }

    #[test]
    fn deltas_are_measured_from_the_real_anchor() {
        let mut r = router();
        run(&mut r, mv(1919.0, 540.0));
        // O sistema arredondou o centro para (959, 541).
        run(&mut r, mv(959.0, 541.0));
        let (_, a) = run(&mut r, mv(959.0, 541.0));
        assert!(a.is_empty(), "posição igual à âncora não é movimento");
        let (_, a) = run(&mut r, mv(964.0, 541.0));
        assert!(matches!(
            &a[0],
            RouterAction::Send { msg: ControlMessage::Input(InputEvent::MouseMove { x, .. }), .. } if *x == 5.0
        ));
    }

    #[test]
    fn stale_events_before_warp_are_ignored() {
        let mut r = router();
        run(&mut r, mv(1919.0, 540.0));
        let (d, a) = run(&mut r, mv(1919.0, 541.0));
        assert_eq!(d, Decision::Suppress);
        assert!(a.is_empty(), "nenhum delta deve vazar antes da sincronia");
    }

    #[test]
    fn remote_moves_are_relative_and_clamped() {
        let mut r = router();
        enter(&mut r);
        let (_, a) = run(&mut r, mv(970.0, 530.0));
        assert!(matches!(
            &a[0],
            RouterAction::Send { msg: ControlMessage::Input(InputEvent::MouseMove { x, .. }), .. } if *x == 10.0
        ));
        let (_, a) = run(&mut r, mv(960.0 + 5000.0, 540.0));
        assert!(matches!(
            &a[0],
            RouterAction::Send { msg: ControlMessage::Input(InputEvent::MouseMove { x, .. }), .. } if *x == 1365.0
        ));
    }

    #[test]
    fn moving_back_across_edge_returns_focus() {
        let mut r = router();
        enter(&mut r);
        let (d, a) = run(&mut r, mv(950.0, 540.0));
        assert_eq!(d, Decision::Suppress);
        assert_eq!(r.focused_peer(), None);
        assert!(matches!(&a[0], RouterAction::Send { msg: ControlMessage::Leave, .. }));
        assert!(matches!(a[1], RouterAction::WarpLocal { x, .. } if x == 1918.0));
    }

    #[test]
    fn keys_and_buttons_are_forwarded_while_remote() {
        let mut r = router();
        enter(&mut r);
        let ev = InputEvent::Button { button: MouseButton::Left, pressed: true };
        let (d, a) = run(&mut r, ev);
        assert_eq!(d, Decision::Suppress);
        assert_eq!(a, vec![RouterAction::Send { peer: "notebook".into(), msg: ControlMessage::Input(ev) }]);
    }

    #[test]
    fn release_key_and_disconnect_restore_local_focus() {
        let mut r = router();
        enter(&mut r);
        run(&mut r, InputEvent::Key { key: RELEASE_KEY, pressed: true });
        assert_eq!(r.focused_peer(), None);

        enter(&mut r);
        let mut actions = Vec::new();
        r.peer_disconnected("notebook", &mut |a| actions.push(a));
        assert_eq!(r.focused_peer(), None);
        assert_eq!(actions, vec![RouterAction::WarpLocal { x: 960.0, y: 540.0 }]);
        // Sem vizinho conectado a borda deixa de ser atravessável.
        assert_eq!(run(&mut r, mv(1919.0, 540.0)).0, Decision::Pass);
    }

    #[test]
    fn unplaced_peer_stays_connected_until_positioned() {
        let mut r = router();
        assert!(!r.peer_connected("tablet", REMOTE));
        assert_eq!(run(&mut r, mv(0.0, 500.0)).0, Decision::Pass);

        r.set_neighbors([(Edge::Right, "notebook"), (Edge::Left, "tablet")]);
        assert_eq!(r.edge_of("tablet"), Some(Edge::Left));
        assert_eq!(run(&mut r, mv(0.0, 500.0)).0, Decision::Suppress);
        assert_eq!(r.focused_peer(), Some("tablet"));
    }

    #[test]
    fn layout_change_keeps_existing_connections() {
        let mut r = router();
        r.set_neighbors([(Edge::Bottom, "notebook")]);
        assert_eq!(run(&mut r, mv(1919.0, 540.0)).0, Decision::Pass);
        assert_eq!(run(&mut r, mv(960.0, 1079.0)).0, Decision::Suppress);
        assert_eq!(r.focused_peer(), Some("notebook"));
    }

    #[test]
    fn without_suppression_cursor_is_recentered_each_move() {
        let mut r = FocusRouter::new(LOCAL, [(Edge::Left, "pc")], false);
        r.peer_connected("pc", REMOTE);
        run(&mut r, mv(0.0, 540.0));
        run(&mut r, mv(960.0, 540.0));
        let (_, a) = run(&mut r, mv(955.0, 540.0));
        assert_eq!(a.len(), 2);
        assert_eq!(a[1], RouterAction::WarpLocal { x: 960.0, y: 540.0 });
    }
}
