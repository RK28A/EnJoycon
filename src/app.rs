use crate::filter::{CalibrationOutcome, Profile, StickState, V2};
use crate::gauge;
use crate::hide::Shield;
use crate::hub::{DeviceSnapshot, Hub, Link, Sight, Snapshot, StickSnapshot};
use crate::platform;
use crate::setup::{Failure, Job, Step, Tool};
use crate::theme::{self, Weight};
use crate::vpad::{xb, DriverStatus, PadState};
use crate::widgets::{self, Tone};
use eframe::egui::{
    self, pos2, vec2, Align2, Color32, CornerRadius, CursorIcon, Id, Painter, Pos2, Rect, Sense,
    Shape, Stroke, StrokeKind, Ui,
};
use std::sync::Arc;
use std::time::Duration;

const TRAVEL: f32 = 76.0;
const DESIGN: egui::Vec2 = vec2(1120.0, 640.0);
const CONSOLE_MAX: egui::Vec2 = vec2(1240.0, 720.0);
const NOTICE_TIME: f64 = 4.0;
const ROW: f32 = 46.0;
const KEY: f32 = 13.0;
const SPREAD: f32 = 30.0;
const PILL: f32 = 22.0;
const UPPER: f32 = 156.0;
const LOWER: f32 = 294.0;
const TEXT_TOP: f32 = 420.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Left,
    Right,
}

impl Side {
    fn index(self) -> usize {
        match self {
            Side::Left => 0,
            Side::Right => 1,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Side::Left => "Stick gauche",
            Side::Right => "Stick droit",
        }
    }

    fn accent(self) -> Color32 {
        match self {
            Side::Left => theme::BLUE,
            Side::Right => theme::RED,
        }
    }

    fn inward(self) -> f32 {
        match self {
            Side::Left => 1.0,
            Side::Right => -1.0,
        }
    }

    fn gauge_drop(self) -> f32 {
        match self {
            Side::Left => UPPER,
            Side::Right => LOWER,
        }
    }
}

fn order(devices: &[DeviceSnapshot]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..devices.len()).collect();
    order.sort_by_key(|&i| (devices[i].info.port, devices[i].uid));
    order
}

pub struct EnJoyconApp {
    hub: Arc<Hub>,
    snap: Snapshot,
    view: usize,
    grabbing: Option<(u64, usize)>,
}

impl EnJoyconApp {
    pub fn new(cc: &eframe::CreationContext<'_>, hub: Arc<Hub>) -> Self {
        theme::install(&cc.egui_ctx);
        let closing = hub.clone();
        platform::on_session_end(cc, move || closing.shutdown());
        Self {
            hub,
            snap: Snapshot::default(),
            view: 0,
            grabbing: None,
        }
    }
}

impl eframe::App for EnJoyconApp {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.hub.snapshot(&mut self.snap);
        let full = ui.max_rect();
        ui.painter().rect_filled(full, 0.0, theme::BACKDROP);

        let order = order(&self.snap.devices);
        self.view = self.view.min(order.len().saturating_sub(1));
        let device = order.get(self.view).map(|&i| &self.snap.devices[i]);

        let zoom = ui.ctx().zoom_factor();
        let native = full.size() * zoom;
        let fit = (native.x / DESIGN.x)
            .min(native.y / DESIGN.y)
            .clamp(0.85, 2.5);
        let fit = (fit * 20.0).floor() / 20.0;
        if (fit - zoom).abs() > 0.001 {
            ui.ctx().set_zoom_factor(fit);
        }
        let room = full.shrink(theme::MARGIN);
        let console = Rect::from_center_size(room.center(), room.size().min(CONSOLE_MAX));
        let left = Rect::from_min_max(
            console.min,
            pos2(console.left() + theme::SLAB_WIDTH, console.bottom()),
        );
        let right = Rect::from_min_max(
            pos2(console.right() - theme::SLAB_WIDTH, console.top()),
            console.max,
        );
        let screen = Rect::from_min_max(
            pos2(left.right() + 3.0, console.top()),
            pos2(right.left() - 3.0, console.bottom()),
        );

        slab(
            ui,
            left,
            Side::Left,
            device,
            &self.snap,
            &self.hub,
            &mut self.grabbing,
        );
        let picked = screen_panel(
            ui,
            screen,
            &self.snap,
            device,
            &self.hub,
            self.view,
            order.len(),
        );
        slab(
            ui,
            right,
            Side::Right,
            device,
            &self.snap,
            &self.hub,
            &mut self.grabbing,
        );
        if let Some(picked) = picked {
            self.view = picked;
        }

        let focused = ui.input(|i| i.focused);
        let busy = self.snap.setup.iter().any(|j| matches!(j, Job::Running(_)));
        let wait = match (self.snap.devices.is_empty(), focused) {
            (true, _) if busy => 100,
            (true, _) => 250,
            (false, true) => 16,
            (false, false) => 100,
        };
        ui.ctx().request_repaint_after(Duration::from_millis(wait));
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.hub.shutdown();
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        theme::BACKDROP.to_normalized_gamma_f32()
    }
}

fn slab_corners(side: Side) -> CornerRadius {
    let r = theme::SLAB_RADIUS;
    match side {
        Side::Left => CornerRadius {
            nw: r,
            sw: r,
            ne: 0,
            se: 0,
        },
        Side::Right => CornerRadius {
            nw: 0,
            sw: 0,
            ne: r,
            se: r,
        },
    }
}

fn edge(rect: Rect, side: Side) -> (f32, Align2) {
    match side {
        Side::Left => (rect.left() + 26.0, Align2::LEFT_TOP),
        Side::Right => (rect.right() - 26.0, Align2::RIGHT_TOP),
    }
}

fn empty_slab(painter: &Painter, rect: Rect, side: Side) {
    let ghost = Stroke::new(1.5, theme::LINE);
    painter.rect_stroke(rect, slab_corners(side), ghost, StrokeKind::Inside);
    let center = pos2(rect.center().x, rect.top() + side.gauge_drop());
    painter.circle_stroke(center, gauge::well_radius(TRAVEL), ghost);
    painter.text(
        center,
        Align2::CENTER_CENTER,
        side.label(),
        theme::font(Weight::Heavy, theme::LABEL),
        theme::MUTE,
    );
}

fn key(painter: &Painter, center: Pos2, radius: f32, lit: Color32, down: bool) {
    if down {
        painter.circle_filled(center, radius, theme::INK);
        painter.circle_filled(center, radius - 2.0, lit);
    } else {
        painter.circle_filled(center, radius, theme::INK);
    }
}

fn faces(painter: &Painter, center: Pos2, pad: &PadState) {
    let keys = [
        ("Y", vec2(0.0, -SPREAD), theme::WARN, xb::Y),
        ("B", vec2(SPREAD, 0.0), theme::RED, xb::B),
        ("A", vec2(0.0, SPREAD), theme::GREEN, xb::A),
        ("X", vec2(-SPREAD, 0.0), theme::BLUE, xb::X),
    ];
    for (letter, offset, colour, mask) in keys {
        let at = center + offset;
        let down = pad.has(mask);
        key(painter, at, KEY, colour, down);
        painter.text(
            at,
            Align2::CENTER_CENTER,
            letter,
            theme::font(Weight::Heavy, theme::CAPTION),
            if down { theme::INK } else { colour },
        );
    }
}

fn cross(painter: &Painter, center: Pos2, pad: &PadState, accent: Color32) {
    let (reach, half) = (40.0, 13.0);
    for size in [vec2(2.0 * half, 2.0 * reach), vec2(2.0 * reach, 2.0 * half)] {
        painter.rect_filled(Rect::from_center_size(center, size), 6.0, theme::INK);
    }
    let arms = [
        (vec2(0.0, -1.0), xb::UP),
        (vec2(1.0, 0.0), xb::RIGHT),
        (vec2(0.0, 1.0), xb::DOWN),
        (vec2(-1.0, 0.0), xb::LEFT),
    ];
    for (dir, mask) in arms {
        let across = vec2(-dir.y, dir.x) * 6.0;
        let base = center + dir * 23.0;
        painter.add(Shape::convex_polygon(
            vec![center + dir * 32.0, base + across, base - across],
            if pad.has(mask) { accent } else { theme::LINE },
            Stroke::NONE,
        ));
    }
}

fn pill(painter: &Painter, rect: Rect, label: &str, fill: Option<Rect>, accent: Color32) {
    let radius = rect.height() / 2.0;
    let write = |painter: &Painter, color: Color32| {
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            label,
            theme::font(Weight::Heavy, theme::CAPTION),
            color,
        );
    };
    painter.rect_filled(rect, radius, theme::INK);
    write(painter, theme::PAPER);
    if let Some(fill) = fill {
        let inside = painter.with_clip_rect(fill);
        inside.rect_filled(rect.shrink(2.0), radius - 2.0, accent);
        write(&inside, theme::INK);
    }
}

fn shoulders(painter: &Painter, rect: Rect, side: Side, pad: &PadState) {
    let (bumper, trigger, held, pull) = match side {
        Side::Left => ("LB", "LT", pad.has(xb::LB), pad.lt),
        Side::Right => ("RB", "RT", pad.has(xb::RB), pad.rt),
    };
    let top = rect.top() + 22.0;
    let outer = match side {
        Side::Left => rect.left() + 28.0,
        Side::Right => rect.right() - 28.0,
    };
    let span = |from: f32, width: f32| {
        let (a, b) = (
            outer + side.inward() * from,
            outer + side.inward() * (from + width),
        );
        Rect::from_min_max(pos2(a.min(b), top), pos2(a.max(b), top + PILL))
    };
    let well = span(0.0, 64.0);
    let level = pull as f32 / 255.0 * well.width();
    let pulled = (pull > 0).then(|| match side {
        Side::Left => Rect::from_min_max(well.min, pos2(well.left() + level, well.bottom())),
        Side::Right => Rect::from_min_max(pos2(well.right() - level, well.top()), well.max),
    });
    pill(painter, well, trigger, pulled, side.accent());
    let bar = span(72.0, 48.0);
    pill(painter, bar, bumper, held.then_some(bar), side.accent());
}

fn menu(painter: &Painter, center: Pos2, side: Side, down: bool) {
    key(painter, center, PILL / 2.0, side.accent(), down);
    let ink = if down { theme::INK } else { theme::PAPER };
    let stroke = Stroke::new(1.5, ink);
    match side {
        Side::Left => {
            let sheet = vec2(7.0, 6.0);
            let back = Rect::from_min_size(center + vec2(-5.0, -4.5), sheet);
            let front = Rect::from_min_size(center + vec2(-2.0, -1.5), sheet);
            painter.rect_stroke(back, 1.0, stroke, StrokeKind::Middle);
            painter.rect_filled(front, 1.0, if down { side.accent() } else { theme::INK });
            painter.rect_stroke(front, 1.0, stroke, StrokeKind::Middle);
        }
        Side::Right => {
            for y in [-4.0, 0.0, 4.0] {
                painter.line_segment([center + vec2(-5.0, y), center + vec2(5.0, y)], stroke);
            }
        }
    }
}

fn state_word(stick: &StickSnapshot, enabled: bool) -> &'static str {
    if stick.view.calibrating {
        "Ne touchez pas"
    } else if !enabled {
        "Brut"
    } else {
        match stick.view.state {
            StickState::Released => "Relâché",
            StickState::Active => "En main",
            StickState::Settling => "Retour",
        }
    }
}

fn link_word(dev: &DeviceSnapshot) -> &'static str {
    match (dev.info.simulated, dev.link, dev.battery) {
        (true, _, _) => "Simulée",
        (_, Link::Wireless, Some(0)) => "Sans fil, pile faible",
        (_, Link::Wireless, _) => "Sans fil",
        (_, Link::Wired, _) => "Filaire",
        (_, Link::Unknown, _) => "Connectée",
    }
}

fn output_word(dev: &DeviceSnapshot, several: bool) -> String {
    match (dev.info.simulated, dev.pad_live, dev.index) {
        (true, _, _) => "Aucune sortie vers les jeux".into(),
        (false, true, Some(i)) if several => format!("Manette corrigée {}", i + 1),
        (false, true, Some(_)) => "Manette corrigée branchée".into(),
        _ => "Sortie inactive".into(),
    }
}

fn slab(
    ui: &Ui,
    rect: Rect,
    side: Side,
    device: Option<&DeviceSnapshot>,
    snap: &Snapshot,
    hub: &Hub,
    grabbing: &mut Option<(u64, usize)>,
) {
    let painter = ui.painter();
    let Some(dev) = device else {
        empty_slab(painter, rect, side);
        return;
    };
    let stick = &dev.sticks[side.index()];
    let accent = side.accent();
    let ink = theme::INK;
    painter.rect_filled(rect, slab_corners(side), theme::SHELL);

    let cx = rect.center().x;
    let pad = &dev.pad;
    shoulders(painter, rect, side, pad);
    let inner = match side {
        Side::Left => rect.right() - 38.0,
        Side::Right => rect.left() + 38.0,
    };
    let (pressed, clicked) = match side {
        Side::Left => (pad.has(xb::BACK), pad.has(xb::LS)),
        Side::Right => (pad.has(xb::START), pad.has(xb::RS)),
    };
    menu(
        painter,
        pos2(inner, rect.top() + 22.0 + PILL / 2.0),
        side,
        pressed,
    );
    match side {
        Side::Left => cross(painter, pos2(cx, rect.top() + 326.0), pad, accent),
        Side::Right => faces(painter, pos2(cx, rect.top() + 124.0), pad),
    }

    let center = pos2(cx, rect.top() + side.gauge_drop());
    gauge::gauge(
        painter,
        center,
        TRAVEL,
        stick,
        accent,
        clicked,
        snap.settings.filter.enabled,
        snap.now,
    );
    if dev.info.simulated {
        let held = (dev.uid, side.index());
        let reach = gauge::well_radius(TRAVEL);
        let area = Rect::from_center_size(center, vec2(2.0 * reach, 2.0 * reach));
        let response = ui.interact(area, Id::unique(("grab", held)), Sense::DRAG);
        if response.is_pointer_button_down_on() {
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
            if let Some(p) = response.interact_pointer_pos() {
                let v = (p - center) / TRAVEL;
                let target = V2::new(v.x, -v.y).clamp_len(1.0);
                hub.grab(dev.uid, Some((side.index(), target)));
                *grabbing = Some(held);
            }
        } else {
            if response.hovered() {
                ui.ctx().set_cursor_icon(CursorIcon::Grab);
            }
            if *grabbing == Some(held) {
                hub.grab(dev.uid, None);
                *grabbing = None;
            }
        }
    }

    let (x, align) = edge(rect, side);
    let top = rect.top() + TEXT_TOP;
    painter.text(
        pos2(x, top),
        align,
        state_word(stick, snap.settings.filter.enabled),
        theme::font(Weight::Black, theme::STATE),
        ink,
    );
    let learned = stick.view.cluster_count > 0 || stick.view.releases > 0;
    let drift = if learned {
        format!("Drift mesuré {:.0} %", stick.view.center.len() * 100.0)
    } else {
        "Repos pas encore appris".to_owned()
    };
    painter.text(
        pos2(x, top + 38.0),
        align,
        drift,
        theme::font(Weight::Heavy, theme::BODY),
        ink,
    );

    let caption = theme::font(Weight::Medium, theme::CAPTION);
    let notice = stick
        .notice
        .filter(|(_, at)| snap.now - at < NOTICE_TIME)
        .map(|(outcome, _)| match outcome {
            CalibrationOutcome::Learned => "Nouveau repos enregistré.",
            CalibrationOutcome::Moving => "Le stick bougeait. Recommencez sans y toucher.",
            CalibrationOutcome::TooFar => "Drift au-delà de la limite réglée.",
        });
    let line = top + 64.0;
    if let Some(text) = notice {
        let galley = painter.layout(text.to_owned(), caption, ink, rect.width() - 52.0);
        let gx = match side {
            Side::Left => x,
            Side::Right => x - galley.size().x,
        };
        painter.galley(pos2(gx, line), galley, ink);
    } else {
        match side {
            Side::Left => {
                let mut text_x = x;
                if let Some(level) = dev.battery {
                    for i in 0..3u8 {
                        painter.rect_filled(
                            Rect::from_min_size(
                                pos2(x + i as f32 * 8.0, line + 4.0),
                                vec2(5.0, 11.0),
                            ),
                            1.5,
                            if i < level {
                                ink
                            } else {
                                theme::alpha(ink, 0.25)
                            },
                        );
                    }
                    text_x += 30.0;
                }
                painter.text(
                    pos2(text_x, line),
                    align,
                    link_word(dev),
                    caption.clone(),
                    ink,
                );
            }
            Side::Right => {
                painter.text(
                    pos2(x, line),
                    align,
                    output_word(dev, snap.devices.len() > 1),
                    caption.clone(),
                    ink,
                );
            }
        }
        let condition = if stick.view.glitchy {
            "Faux contacts filtrés"
        } else if stick.view.smoothing {
            "Stick bruité, lissage actif"
        } else {
            ""
        };
        painter.text(pos2(x, line + 20.0), align, condition, caption, ink);
    }

    let label = "Recentrer";
    let width = widgets::button_width(painter, label);
    let left = match side {
        Side::Left => x,
        Side::Right => x - width,
    };
    let button = Rect::from_min_size(pos2(left, rect.bottom() - 64.0), vec2(width, 34.0));
    if widgets::button(
        ui,
        button,
        Id::unique(("recentrer", dev.uid, side.index())),
        label,
        Tone {
            fg: ink,
            bg: theme::SHELL,
        },
        false,
    ) {
        hub.calibrate(dev.uid, side.index());
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mood {
    Plain,
    Good,
    Alert,
}

struct Status {
    text: String,
    mood: Mood,
    action: Option<(&'static str, Action, bool)>,
}

impl Status {
    fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            mood: Mood::Plain,
            action: None,
        }
    }

    fn alert(text: impl Into<String>) -> Self {
        Self {
            mood: Mood::Alert,
            ..Self::plain(text)
        }
    }

    fn with(mut self, label: &'static str, action: Action) -> Self {
        self.action = Some((label, action, true));
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    StartDemo,
    StopDemo,
    Install(Tool),
    InstallBoth,
    OpenPage(Tool),
}

fn share(received: u64, total: Option<u64>) -> String {
    let tenths = received / 100_000;
    match total {
        Some(total) if total > 0 => format!(" : {} %", (received * 100 / total).min(100)),
        _ if tenths >= 100 => format!(" : {} Mo", tenths / 10),
        _ if received > 0 => format!(" : {},{} Mo", tenths / 10, tenths % 10),
        _ => String::new(),
    }
}

fn name(tool: Tool) -> &'static str {
    match tool {
        Tool::ViGEmBus => "ViGEmBus",
        Tool::HidHide => "HidHide",
    }
}

fn narrate(tool: Tool, step: Step) -> String {
    let name = name(tool);
    match step {
        Step::Downloading { received, total } => {
            format!("Téléchargement de {name}{}.", share(received, total))
        }
        Step::Verifying => "Vérification du fichier téléchargé.".into(),
        Step::Consent => {
            format!("Installation de {name}. Acceptez la demande de Windows pour continuer.")
        }
        Step::Installing => format!("Installation de {name} en cours. Encore quelques secondes."),
    }
}

fn setup_failure(tool: Tool, failure: Failure) -> String {
    let name = name(tool);
    match failure {
        Failure::Network => format!(
            "Téléchargement de {name} impossible. Vérifiez la connexion internet, puis réessayez."
        ),
        Failure::Storage => {
            "Impossible d'enregistrer l'installateur dans le dossier temporaire.".into()
        }
        Failure::Integrity => {
            format!("Le fichier reçu n'est pas l'installateur de {name}. Rien n'a été installé.")
        }
        Failure::Refused => {
            format!("Installation annulée. Windows a besoin de votre accord pour installer {name}.")
        }
        Failure::Blocked => format!("Windows a refusé de lancer l'installateur de {name}."),
        Failure::Stalled => format!("L'installateur de {name} ne répond plus."),
        Failure::Installer(code) => format!("L'installateur de {name} a échoué (code {code})."),
    }
}

fn failed(tool: Tool, failure: Failure, attempts: u8) -> Status {
    let retry = match failure {
        Failure::Refused => true,
        Failure::Network | Failure::Storage | Failure::Integrity => attempts < 2,
        Failure::Blocked | Failure::Stalled | Failure::Installer(_) => false,
    };
    let status = Status::alert(setup_failure(tool, failure));
    if retry {
        status.with("Réessayer", Action::Install(tool))
    } else {
        status.with("Ouvrir la page", Action::OpenPage(tool))
    }
}

fn running(snap: &Snapshot) -> Option<Status> {
    let job = |tool: Tool| match snap.setup[tool.index()] {
        Job::Running(step) => Some((tool, step)),
        _ => None,
    };
    let asking = |(_, step): &(Tool, Step)| matches!(step, Step::Consent | Step::Installing);
    let jobs = [job(Tool::ViGEmBus), job(Tool::HidHide)];
    let (tool, step) = jobs
        .into_iter()
        .flatten()
        .find(asking)
        .or_else(|| jobs.into_iter().flatten().next())?;
    Some(Status::plain(narrate(tool, step)))
}

fn driver_trouble(snap: &Snapshot) -> Option<Status> {
    let hiding = snap.settings.hide_originals;
    match (&snap.driver, snap.setup[Tool::ViGEmBus.index()]) {
        (DriverStatus::Ready, _) => None,
        (DriverStatus::Failed(reason), _) => Some(Status::alert(format!(
            "Le pilote ViGEmBus ne répond pas ({reason}). Nouvel essai automatique."
        ))),
        (DriverStatus::Missing, Job::Failed { failure, attempts }) => {
            Some(failed(Tool::ViGEmBus, failure, attempts))
        }
        (DriverStatus::Missing, Job::Done { restart: true }) => Some(Status::alert(
            "ViGEmBus est installé. Redémarrez Windows pour l'activer.",
        )),
        (DriverStatus::Missing, Job::Done { restart: false }) => Some(Status::alert(
            "ViGEmBus est installé, mais Windows ne l'a pas encore démarré. Si cela dure, redémarrez l'ordinateur.",
        )),
        (DriverStatus::Missing, _) if hiding && snap.shield == Shield::Absent => Some(
            Status::alert("Deux pilotes manquent pour corriger la manette et cacher l'originale.")
                .with("Installer les pilotes", Action::InstallBoth),
        ),
        (DriverStatus::Missing, _) => Some(
            Status::alert(
                "Pilote ViGEmBus introuvable. Sans lui, la correction n'atteint pas vos jeux.",
            )
            .with("Installer le pilote", Action::Install(Tool::ViGEmBus)),
        ),
    }
}

fn mask_trouble(snap: &Snapshot) -> Option<Status> {
    if !snap.settings.hide_originals {
        return None;
    }
    match (snap.shield, snap.setup[Tool::HidHide.index()]) {
        (Shield::Absent, Job::Failed { failure, attempts }) => {
            Some(failed(Tool::HidHide, failure, attempts))
        }
        (Shield::Absent, Job::Done { .. }) => Some(Status::alert(
            "HidHide est installé, mais reste introuvable. Redémarrez Windows.",
        )),
        (Shield::Absent, _) => Some(
            Status::alert("HidHide manque : sans lui, les jeux lisent aussi la manette qui drifte.")
                .with("Installer HidHide", Action::Install(Tool::HidHide)),
        ),
        (Shield::Restart, _) => Some(Status::alert(
            "HidHide est installé. Redémarrez Windows pour qu'il cache la manette d'origine.",
        )),
        (Shield::Silent, _) => Some(Status::alert(
            "HidHide ne répond pas. Fermez sa fenêtre de configuration si elle est ouverte.",
        )),
        (Shield::Denied, _) => Some(Status::alert(
            "HidHide n'a pas accepté EnJoycon. Ajoutez EnJoycon.exe à ses applications autorisées.",
        )),
        (Shield::Inverted, _) => Some(Status::alert(
            "HidHide est en mode inversé. Décochez « Inverse application cloak » dans sa configuration.",
        )),
        _ => None,
    }
}

fn status(snap: &Snapshot) -> Status {
    if snap.demo {
        return Status {
            text: "Démo : une manette simulée dont les deux sticks driftent. Attrapez-en un à la souris, puis lâchez-le.".into(),
            mood: Mood::Plain,
            action: Some(("Quitter la démo", Action::StopDemo, false)),
        };
    }
    if !snap.supported {
        return Status::plain("Aperçu hors Windows : seule la démo fonctionne ici.")
            .with("Voir la démo", Action::StartDemo);
    }
    if let Some(status) = running(snap)
        .or_else(|| driver_trouble(snap))
        .or_else(|| mask_trouble(snap))
    {
        return status;
    }
    let real = || snap.devices.iter().filter(|d| !d.info.simulated);
    if real().next().is_none() {
        return Status::plain(
            "Aucune manette détectée. Branchez une manette Xbox : elle apparaîtra ici.",
        )
        .with("Voir la démo", Action::StartDemo);
    }
    if snap.crowded {
        return Status::alert(
            "EnJoycon corrige deux manettes au maximum. Débranchez les autres pour continuer.",
        );
    }
    if real().any(|d| !d.pad_live) {
        return if snap.cramped {
            Status::alert(
                "Windows n'a plus de place pour la manette corrigée : il en gère quatre. Débranchez-en une.",
            )
        } else {
            Status::plain("Branchement de la manette corrigée.")
        };
    }
    if !snap.settings.hide_originals {
        return Status::plain(
            "Manette corrigée branchée, mais l'originale reste visible : les jeux risquent de lire celle qui drifte.",
        );
    }
    match (snap.shield, snap.sight) {
        (Shield::Active(0), _) => Status::alert(
            "Manette d'origine introuvable pour le masquage. Débranchez-la, puis rebranchez-la.",
        ),
        (Shield::Active(_), Sight::Leaking) => Status::alert(
            "Les jeux voient encore l'originale. Rebranchez-la sans fermer EnJoycon ; sinon, redémarrez Windows.",
        ),
        (Shield::Active(_), Sight::Shifted) => Status::alert(
            "La manette corrigée n'est pas en première place. Fermez vos jeux, puis rebranchez la manette.",
        ),
        (Shield::Active(_), Sight::Blind) => Status::alert(
            "Les jeux ne voient pas la manette corrigée. Coupez « Masquer l'originale » pour jouer quand même.",
        ),
        (Shield::Active(_), Sight::Clear) => Status {
            text: "Tout est prêt : les jeux ne voient que la manette corrigée. Lancez-les après EnJoycon.".into(),
            mood: Mood::Good,
            action: None,
        },
        (Shield::Active(_), Sight::Unknown) => {
            Status::plain("Manette corrigée branchée, originale masquée. Vérification de ce que voient les jeux.")
        }
        _ => Status::plain("Manette corrigée branchée. Masquage de l'originale en cours."),
    }
}

fn hide_failure(failure: Failure) -> String {
    match failure {
        Failure::Network => "Téléchargement impossible".into(),
        Failure::Storage => "Écriture du fichier impossible".into(),
        Failure::Integrity => "Fichier reçu non conforme".into(),
        Failure::Refused => "Installation annulée".into(),
        Failure::Blocked => "Lancement refusé par Windows".into(),
        Failure::Stalled => "L'installateur ne répond plus".into(),
        Failure::Installer(code) => format!("Installation échouée ({code})"),
    }
}

fn hide_hint(snap: &Snapshot) -> (String, bool) {
    let job = snap.setup[Tool::HidHide.index()];
    let wanted = snap.settings.hide_originals;
    let real = snap.devices.iter().any(|d| !d.info.simulated);
    let (text, alert) = match (job, snap.shield) {
        (Job::Running(Step::Downloading { received, total }), _) => {
            return (
                format!("Téléchargement de HidHide{}", share(received, total)),
                false,
            )
        }
        (Job::Running(Step::Verifying), _) => ("Vérification du fichier", false),
        (Job::Running(Step::Consent), _) => ("Acceptez la demande de Windows", false),
        (Job::Running(Step::Installing), _) => ("Installation de HidHide en cours", false),
        (_, Shield::Unavailable) => ("Disponible sous Windows", false),
        (Job::Failed { failure, .. }, Shield::Absent) => return (hide_failure(failure), true),
        (Job::Done { .. }, Shield::Absent) => ("Installé, mais introuvable", true),
        (_, Shield::Absent) => ("Installe HidHide en un clic", false),
        (_, Shield::Restart) => ("Redémarrez Windows pour l'activer", true),
        (_, Shield::Idle) if wanted => ("En attente de la manette corrigée", false),
        (_, Shield::Idle) => ("Les jeux voient les deux manettes", false),
        (_, Shield::Silent) => ("HidHide ne répond pas", true),
        (_, Shield::Denied) => ("HidHide a refusé EnJoycon", true),
        (_, Shield::Inverted) => ("Mode inversé de HidHide actif", true),
        (_, Shield::Active(0)) if real => ("Manette d'origine introuvable", true),
        (_, Shield::Active(0)) => ("Prêt à cacher l'originale", false),
        (_, Shield::Active(_)) => match snap.sight {
            Sight::Unknown => ("Originale masquée, vérification", false),
            Sight::Clear => ("Originale invisible pour les jeux", false),
            Sight::Leaking => ("L'originale reste visible", true),
            Sight::Shifted => ("Corrigée, mais pas en joueur 1", true),
            Sight::Blind => ("Manette corrigée invisible", true),
        },
    };
    (text.to_owned(), alert)
}

fn profile_index(p: Profile) -> usize {
    match p {
        Profile::Gentle => 0,
        Profile::Balanced => 1,
        Profile::Aggressive => 2,
    }
}

fn screen_panel(
    ui: &Ui,
    rect: Rect,
    snap: &Snapshot,
    device: Option<&DeviceSnapshot>,
    hub: &Arc<Hub>,
    view: usize,
    view_count: usize,
) -> Option<usize> {
    let painter = ui.painter();
    painter.rect_filled(rect, 0.0, theme::SCREEN);
    let content = rect.shrink2(vec2(theme::PAD, 24.0));
    let settings = snap.settings;
    let mut picked = None;

    let wordmark = painter.text(
        pos2(content.left(), content.top() - 6.0),
        Align2::LEFT_TOP,
        "EnJoycon",
        theme::font(Weight::Black, theme::WORDMARK),
        theme::PAPER,
    );
    if view_count > 1 {
        let labels: Vec<String> = (1..=view_count).map(|i| i.to_string()).collect();
        let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
        let selector = Rect::from_min_size(
            pos2(wordmark.right() + 18.0, content.top() + 3.0),
            vec2(40.0 * view_count as f32, 30.0),
        );
        picked = widgets::segmented(ui, selector, Id::unique("vue"), &labels, view);
    }
    let track = Rect::from_min_size(
        pos2(content.right() - widgets::SWITCH.x, content.top() + 6.0),
        widgets::SWITCH,
    );
    if widgets::switch(ui, track, Id::unique("correction"), settings.filter.enabled) {
        hub.edit_settings(|s| s.filter.enabled = !s.filter.enabled);
    }
    painter.text(
        pos2(track.left() - 12.0, track.center().y),
        Align2::RIGHT_CENTER,
        if settings.filter.enabled {
            "Correction active"
        } else {
            "Correction coupée"
        },
        theme::font(Weight::Heavy, theme::LABEL),
        theme::PAPER,
    );

    let mut y = content.top() + 54.0;
    let st = status(snap);
    let mut text_width = content.width() - 18.0;
    if let Some((label, action, filled)) = st.action {
        let width = widgets::button_width(painter, label);
        let button = Rect::from_min_size(pos2(content.right() - width, y + 3.0), vec2(width, 34.0));
        text_width -= width + 18.0;
        if widgets::button(
            ui,
            button,
            Id::unique("action"),
            label,
            Tone::SCREEN,
            filled,
        ) {
            match action {
                Action::StartDemo => hub.set_demo(true),
                Action::StopDemo => hub.set_demo(false),
                Action::Install(tool) => hub.install(tool),
                Action::InstallBoth => {
                    hub.install(Tool::ViGEmBus);
                    hub.install(Tool::HidHide);
                }
                Action::OpenPage(tool) => platform::open(tool.package().page),
            }
        }
    }
    painter.circle_filled(
        pos2(content.left() + 4.0, y + 10.0),
        4.0,
        match st.mood {
            Mood::Plain => theme::PAPER,
            Mood::Good => theme::GREEN,
            Mood::Alert => theme::WARN,
        },
    );
    let used = widgets::paragraph(
        painter,
        pos2(content.left() + 18.0, y),
        text_width,
        &st.text,
        theme::font(Weight::Medium, theme::BODY),
        theme::PAPER,
    );
    y += (used + 14.0).max(56.0);

    let settings_height = 66.0 + 66.0 + 2.0 * ROW + 40.0;
    let settings_top = content.bottom() - settings_height;
    let strip = ((settings_top - 18.0 - y - 8.0) / 2.0).clamp(40.0, 140.0);
    for side in [Side::Left, Side::Right] {
        let area = Rect::from_min_size(pos2(content.left(), y), vec2(content.width(), strip));
        match device {
            Some(dev) => gauge::timeline(
                painter,
                area,
                &dev.sticks[side.index()],
                side.accent(),
                side.label(),
                snap.now,
            ),
            None => {
                painter.rect_stroke(
                    area,
                    10.0,
                    Stroke::new(1.5, theme::LINE),
                    StrokeKind::Inside,
                );
                painter.text(
                    area.center(),
                    Align2::CENTER_CENTER,
                    side.label(),
                    theme::font(Weight::Medium, theme::CAPTION),
                    theme::MUTE,
                );
            }
        }
        y += strip + 8.0;
    }

    let label_font = theme::font(Weight::Heavy, theme::LABEL);
    let hint_font = theme::font(Weight::Medium, theme::CAPTION);
    let mut y = settings_top;

    painter.text(
        pos2(content.left(), y + 17.0),
        Align2::LEFT_CENTER,
        "Sensibilité",
        label_font.clone(),
        theme::PAPER,
    );
    let seg = Rect::from_min_size(pos2(content.right() - 330.0, y), vec2(330.0, 34.0));
    let current = profile_index(settings.filter.profile);
    if let Some(i) = widgets::segmented(
        ui,
        seg,
        Id::unique("profil"),
        &["Doux", "Équilibré", "Agressif"],
        current,
    ) {
        let profile = [Profile::Gentle, Profile::Balanced, Profile::Aggressive][i];
        hub.edit_settings(|s| s.filter.profile = profile);
    }
    painter.text(
        pos2(content.left(), y + 38.0),
        Align2::LEFT_TOP,
        [
            "Patiente avant de couper : idéal pour viser tout en finesse.",
            "Le bon compromis pour la plupart des jeux.",
            "Coupe au plus vite : pour un drift fort ou instable.",
        ][current],
        hint_font.clone(),
        theme::MUTE,
    );
    y += 66.0;

    painter.text(
        pos2(content.left(), y + 17.0),
        Align2::LEFT_CENTER,
        "Drift maximal",
        label_font.clone(),
        theme::PAPER,
    );
    painter.text(
        pos2(content.right(), y + 17.0),
        Align2::RIGHT_CENTER,
        format!("{:.0} %", settings.filter.max_drift * 100.0),
        label_font,
        theme::PAPER,
    );
    let track = Rect::from_min_size(pos2(content.right() - 330.0, y), vec2(262.0, 34.0));
    if let Some(v) = widgets::slider(
        ui,
        track,
        Id::unique("drift-max"),
        settings.filter.max_drift,
        0.10,
        0.50,
        0.01,
    ) {
        hub.edit_settings(|s| s.filter.max_drift = v);
    }
    painter.text(
        pos2(content.left(), y + 38.0),
        Align2::LEFT_TOP,
        "Au-delà, un stick immobile est pris pour un geste voulu.",
        hint_font,
        theme::MUTE,
    );
    y += 66.0;

    let half = content.width() / 2.0;
    let (hide_text, hide_alert) = hide_hint(snap);
    let toggles: [(&str, &str, &str, bool, bool); 4] = [
        (
            "rebond",
            "Anti-rebond",
            "Ignore le rebond du stick lâché",
            settings.filter.anti_snapback,
            false,
        ),
        (
            "lissage",
            "Lissage",
            "Adoucit un stick qui tremble",
            settings.filter.smoothing,
            false,
        ),
        (
            "vibrations",
            "Vibrations",
            "Transmet celles des jeux",
            settings.rumble,
            false,
        ),
        (
            "masque",
            "Masquer l'originale",
            &hide_text,
            settings.hide_originals,
            hide_alert,
        ),
    ];
    for (i, (key, label, hint, on, alert)) in toggles.into_iter().enumerate() {
        let cell = Rect::from_min_size(
            pos2(
                content.left() + half * (i % 2) as f32,
                y + ROW * (i / 2) as f32,
            ),
            vec2(half - 12.0, 40.0),
        );
        if widgets::toggle_row(ui, cell, Id::unique(key), on, label, hint, alert) {
            match i {
                0 => hub.edit_settings(|s| s.filter.anti_snapback = !on),
                1 => hub.edit_settings(|s| s.filter.smoothing = !on),
                2 => hub.edit_settings(|s| s.rumble = !on),
                _ => hub.set_hide(!on),
            }
        }
    }
    y += 2.0 * ROW;

    let label = "Oublier l'apprentissage";
    let width = widgets::button_width(painter, label);
    let forget = Rect::from_min_size(pos2(content.left(), y + 3.0), vec2(width, 34.0));
    if widgets::button(
        ui,
        forget,
        Id::unique("oublier"),
        label,
        Tone::SCREEN,
        false,
    ) {
        hub.forget_all();
    }
    painter.text(
        pos2(content.right(), y + 20.0),
        Align2::RIGHT_CENTER,
        concat!("v", env!("CARGO_PKG_VERSION")),
        theme::font(Weight::Medium, theme::CAPTION),
        theme::MUTE,
    );
    picked
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::DeviceInfo;

    const FAILURES: [Failure; 7] = [
        Failure::Network,
        Failure::Storage,
        Failure::Integrity,
        Failure::Refused,
        Failure::Blocked,
        Failure::Stalled,
        Failure::Installer(u32::MAX),
    ];

    const SHIELDS: [Shield; 9] = [
        Shield::Unavailable,
        Shield::Absent,
        Shield::Idle,
        Shield::Restart,
        Shield::Silent,
        Shield::Denied,
        Shield::Inverted,
        Shield::Active(0),
        Shield::Active(2),
    ];

    const SIGHTS: [Sight; 5] = [
        Sight::Unknown,
        Sight::Clear,
        Sight::Leaking,
        Sight::Shifted,
        Sight::Blind,
    ];

    fn jobs() -> Vec<Job> {
        let mut jobs = vec![
            Job::Idle,
            Job::Running(Step::Downloading {
                received: 0,
                total: None,
            }),
            Job::Running(Step::Downloading {
                received: 6_900_000,
                total: Some(6_900_000),
            }),
            Job::Running(Step::Downloading {
                received: 9_990_000,
                total: None,
            }),
            Job::Running(Step::Downloading {
                received: 99_990_000,
                total: None,
            }),
            Job::Running(Step::Downloading {
                received: 268_435_456,
                total: None,
            }),
            Job::Running(Step::Verifying),
            Job::Running(Step::Consent),
            Job::Running(Step::Installing),
            Job::Done { restart: true },
            Job::Done { restart: false },
        ];
        jobs.extend(FAILURES.map(|failure| Job::Failed {
            failure,
            attempts: 1,
        }));
        jobs
    }

    fn windows() -> Snapshot {
        Snapshot {
            supported: true,
            ..Snapshot::default()
        }
    }

    fn pad(port: u8, live: bool) -> DeviceSnapshot {
        DeviceSnapshot {
            uid: port as u64 + 1,
            info: DeviceInfo {
                key: format!("essai-{port}"),
                port,
                simulated: false,
            },
            pad: PadState::default(),
            battery: None,
            link: Link::Wired,
            rate: 250.0,
            index: live.then_some(port as usize),
            pad_live: live,
            last_seen: 0.0,
            sticks: [StickSnapshot::default(), StickSnapshot::default()],
        }
    }

    fn playing() -> Snapshot {
        let mut snap = windows();
        snap.driver = DriverStatus::Ready;
        snap.shield = Shield::Active(2);
        snap.sight = Sight::Clear;
        snap.devices.push(pad(0, true));
        snap
    }

    fn action(snap: &Snapshot) -> Option<(&'static str, Action)> {
        status(snap).action.map(|a| (a.0, a.1))
    }

    #[test]
    fn both_drivers_are_offered_in_one_click() {
        let mut snap = windows();
        snap.shield = Shield::Absent;
        assert_eq!(status(&snap).mood, Mood::Alert);
        assert_eq!(
            action(&snap),
            Some(("Installer les pilotes", Action::InstallBoth))
        );
        snap.shield = Shield::Idle;
        assert_eq!(
            action(&snap),
            Some(("Installer le pilote", Action::Install(Tool::ViGEmBus)))
        );
        snap.shield = Shield::Absent;
        snap.settings.hide_originals = false;
        assert_eq!(
            action(&snap),
            Some(("Installer le pilote", Action::Install(Tool::ViGEmBus)))
        );
        snap.settings.hide_originals = true;
        snap.driver = DriverStatus::Ready;
        assert_eq!(
            action(&snap),
            Some(("Installer HidHide", Action::Install(Tool::HidHide)))
        );
    }

    #[test]
    fn installs_are_narrated_step_by_step() {
        let mut snap = windows();
        let bus = Tool::ViGEmBus.index();
        let cloak = Tool::HidHide.index();
        snap.setup[bus] = Job::Running(Step::Downloading {
            received: 1_050_000,
            total: Some(4_200_000),
        });
        assert_eq!(status(&snap).text, "Téléchargement de ViGEmBus : 25 %.");
        assert_eq!(action(&snap), None);
        snap.setup[bus] = Job::Running(Step::Downloading {
            received: 1_300_000,
            total: None,
        });
        assert_eq!(status(&snap).text, "Téléchargement de ViGEmBus : 1,3 Mo.");
        snap.setup[bus] = Job::Running(Step::Downloading {
            received: 0,
            total: None,
        });
        assert_eq!(status(&snap).text, "Téléchargement de ViGEmBus.");
        snap.setup[cloak] = Job::Running(Step::Consent);
        assert_eq!(
            status(&snap).text,
            "Installation de HidHide. Acceptez la demande de Windows pour continuer."
        );
        snap.setup[bus] = Job::Running(Step::Installing);
        assert!(status(&snap).text.starts_with("Installation de ViGEmBus"));
        assert_eq!(action(&snap), None);
        snap.setup[bus] = Job::Done { restart: false };
        snap.driver = DriverStatus::Ready;
        snap.setup[cloak] = Job::Running(Step::Installing);
        assert!(status(&snap).text.starts_with("Installation de HidHide"));
        assert_eq!(status(&snap).mood, Mood::Plain);
    }

    #[test]
    fn failures_offer_a_retry_then_the_manual_page() {
        let mut snap = windows();
        for tool in [Tool::ViGEmBus, Tool::HidHide] {
            snap.setup = [Job::Idle; Tool::COUNT];
            snap.shield = Shield::Absent;
            snap.driver = match tool {
                Tool::ViGEmBus => DriverStatus::Missing,
                Tool::HidHide => DriverStatus::Ready,
            };
            let retry = Some(("Réessayer", Action::Install(tool)));
            let page = Some(("Ouvrir la page", Action::OpenPage(tool)));
            let cases = [
                (Failure::Network, 1, retry),
                (Failure::Network, 2, page),
                (Failure::Integrity, 1, retry),
                (Failure::Refused, 9, retry),
                (Failure::Blocked, 1, page),
                (Failure::Installer(1603), 1, page),
            ];
            for (failure, attempts, expected) in cases {
                snap.setup[tool.index()] = Job::Failed { failure, attempts };
                assert_eq!(status(&snap).mood, Mood::Alert);
                assert_eq!(action(&snap), expected, "{tool:?} {failure:?}");
            }
            assert!(status(&snap).text.contains("1603"));
        }
    }

    #[test]
    fn a_ready_driver_gives_way_to_the_usual_guidance() {
        let mut snap = windows();
        snap.driver = DriverStatus::Ready;
        snap.shield = Shield::Active(0);
        snap.setup[Tool::ViGEmBus.index()] = Job::Done { restart: false };
        assert_eq!(status(&snap).mood, Mood::Plain);
        assert_eq!(action(&snap), Some(("Voir la démo", Action::StartDemo)));

        snap.driver = DriverStatus::Missing;
        assert!(status(&snap).text.starts_with("ViGEmBus est installé"));
        assert_eq!(action(&snap), None);

        snap.supported = false;
        assert_eq!(action(&snap), Some(("Voir la démo", Action::StartDemo)));
        snap.demo = true;
        assert_eq!(action(&snap), Some(("Quitter la démo", Action::StopDemo)));
    }

    #[test]
    fn the_last_line_says_what_games_really_see() {
        let mut snap = playing();
        assert_eq!(status(&snap).mood, Mood::Good);
        assert!(status(&snap).text.starts_with("Tout est prêt"));

        for sight in [Sight::Leaking, Sight::Shifted, Sight::Blind] {
            snap.sight = sight;
            assert_eq!(status(&snap).mood, Mood::Alert, "{sight:?}");
        }
        snap.sight = Sight::Unknown;
        assert_eq!(status(&snap).mood, Mood::Plain);

        snap.shield = Shield::Active(0);
        assert!(status(&snap).text.contains("introuvable"));
        assert_eq!(status(&snap).mood, Mood::Alert);

        snap = playing();
        snap.settings.hide_originals = false;
        snap.shield = Shield::Idle;
        assert_eq!(status(&snap).mood, Mood::Plain);
        assert!(status(&snap).text.contains("reste visible"));

        snap = playing();
        snap.devices[0] = pad(0, false);
        snap.shield = Shield::Idle;
        assert!(status(&snap).text.starts_with("Branchement"));
        snap.cramped = true;
        assert_eq!(status(&snap).mood, Mood::Alert);
        snap.crowded = true;
        assert!(status(&snap).text.contains("deux manettes au maximum"));

        snap = playing();
        for shield in [
            Shield::Restart,
            Shield::Silent,
            Shield::Denied,
            Shield::Inverted,
        ] {
            snap.shield = shield;
            assert_eq!(status(&snap).mood, Mood::Alert, "{shield:?}");
            assert_eq!(action(&snap), None);
        }
    }

    #[test]
    fn every_status_fits_its_lines() {
        let drivers = [
            DriverStatus::Missing,
            DriverStatus::Ready,
            DriverStatus::Failed("Windows n'a pas démarré la manette virtuelle".into()),
        ];
        let fleets: [Vec<DeviceSnapshot>; 4] = [
            vec![],
            vec![pad(0, true)],
            vec![pad(0, false)],
            vec![pad(0, true), pad(1, true)],
        ];
        let mut seen = 0;
        for driver in &drivers {
            for bus in jobs() {
                for cloak in jobs() {
                    for shield in SHIELDS {
                        for sight in SIGHTS {
                            for fleet in &fleets {
                                for flags in 0..8u8 {
                                    let mut snap = windows();
                                    snap.driver = driver.clone();
                                    snap.setup = [bus, cloak];
                                    snap.shield = shield;
                                    snap.sight = sight;
                                    snap.devices = fleet.clone();
                                    snap.settings.hide_originals = flags & 1 != 0;
                                    snap.crowded = flags & 2 != 0;
                                    snap.cramped = flags & 4 != 0;
                                    let st = status(&snap);
                                    let length = st.text.chars().count();
                                    let budget = if st.action.is_some() { 92 } else { 150 };
                                    assert!((1..=budget).contains(&length), "{}", st.text);
                                    assert!(st.text.ends_with('.'), "{}", st.text);
                                    seen += 1;
                                }
                            }
                        }
                    }
                }
            }
        }
        assert!(seen > 100_000);
        let mut snap = windows();
        for demo in [false, true] {
            snap.demo = demo;
            snap.supported = !demo;
            assert!(status(&snap).text.chars().count() <= 110);
        }
    }

    #[test]
    fn hide_hints_fit_their_cell_in_every_state() {
        for job in jobs() {
            for shield in SHIELDS {
                for sight in SIGHTS {
                    for fleet in [vec![], vec![pad(0, true)]] {
                        for wanted in [false, true] {
                            let mut snap = windows();
                            snap.setup[Tool::HidHide.index()] = job;
                            snap.shield = shield;
                            snap.sight = sight;
                            snap.devices = fleet.clone();
                            snap.settings.hide_originals = wanted;
                            let (text, _) = hide_hint(&snap);
                            let length = text.chars().count();
                            assert!((1..=34).contains(&length), "{text}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn hide_hints_say_what_comes_next() {
        let mut snap = windows();
        let job = Tool::HidHide.index();
        snap.shield = Shield::Absent;
        assert_eq!(
            hide_hint(&snap),
            ("Installe HidHide en un clic".to_owned(), false)
        );
        snap.setup[job] = Job::Running(Step::Downloading {
            received: 3_450_000,
            total: Some(6_900_000),
        });
        assert_eq!(
            hide_hint(&snap),
            ("Téléchargement de HidHide : 50 %".to_owned(), false)
        );
        snap.setup[job] = Job::Failed {
            failure: Failure::Refused,
            attempts: 1,
        };
        assert_eq!(hide_hint(&snap), ("Installation annulée".to_owned(), true));
        snap.setup[job] = Job::Done { restart: true };
        snap.shield = Shield::Restart;
        assert_eq!(
            hide_hint(&snap),
            ("Redémarrez Windows pour l'activer".to_owned(), true)
        );
        snap = playing();
        assert_eq!(
            hide_hint(&snap),
            ("Originale invisible pour les jeux".to_owned(), false)
        );
        snap.sight = Sight::Leaking;
        assert_eq!(
            hide_hint(&snap),
            ("L'originale reste visible".to_owned(), true)
        );
        snap.shield = Shield::Active(0);
        assert_eq!(
            hide_hint(&snap),
            ("Manette d'origine introuvable".to_owned(), true)
        );
        snap.devices.clear();
        assert_eq!(
            hide_hint(&snap),
            ("Prêt à cacher l'originale".to_owned(), false)
        );
    }

    #[test]
    fn controllers_are_shown_in_port_order() {
        let fleet = [pad(2, true), pad(0, true), pad(1, false)];
        assert_eq!(order(&fleet), [1, 2, 0]);
        assert_eq!(output_word(&fleet[1], true), "Manette corrigée 1");
        assert_eq!(output_word(&fleet[1], false), "Manette corrigée branchée");
        assert_eq!(output_word(&fleet[2], true), "Sortie inactive");
        let mut wireless = pad(0, true);
        wireless.link = Link::Wireless;
        wireless.battery = Some(0);
        assert_eq!(link_word(&wireless), "Sans fil, pile faible");
        wireless.battery = Some(2);
        assert_eq!(link_word(&wireless), "Sans fil");
        wireless.info.simulated = true;
        assert_eq!(link_word(&wireless), "Simulée");
    }
}
