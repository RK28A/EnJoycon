use crate::filter::{CalibrationOutcome, Profile, StickState, V2};
use crate::gauge;
use crate::hide::Shield;
use crate::hub::{DeviceSnapshot, Hub, Snapshot, StickSnapshot};
use crate::joycon::{Buttons, Kind};
use crate::platform;
use crate::setup::{Failure, Job, Step, Tool};
use crate::theme::{self, Weight};
use crate::vpad::DriverStatus;
use crate::widgets::{self, Tone};
use eframe::egui::{
    self, pos2, text::LayoutJob, vec2, Align, Align2, Color32, CornerRadius, CursorIcon, Id,
    Painter, Pos2, Rect, Sense, Stroke, StrokeKind, Ui,
};
use std::sync::Arc;
use std::time::Duration;

const TRAVEL: f32 = 76.0;
const DESIGN: egui::Vec2 = vec2(1120.0, 640.0);
const CONSOLE_MAX: egui::Vec2 = vec2(1240.0, 720.0);
const NOTICE_TIME: f64 = 4.0;
const IDLE_KEY: f32 = 0.2;
const ROW: f32 = 46.0;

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

    fn name(self) -> &'static str {
        match self {
            Side::Left => "gauche",
            Side::Right => "droit",
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Slots {
    left: Option<usize>,
    right: Option<usize>,
}

impl Slots {
    fn get(&self, side: Side) -> Option<usize> {
        match side {
            Side::Left => self.left,
            Side::Right => self.right,
        }
    }
}

fn views(devices: &[DeviceSnapshot]) -> Vec<Slots> {
    let of = |kind: Kind| {
        devices
            .iter()
            .enumerate()
            .filter(move |(_, d)| d.info.kind == kind)
            .map(|(i, _)| i)
    };
    let lefts: Vec<usize> = of(Kind::JoyConL).collect();
    let rights: Vec<usize> = of(Kind::JoyConR).collect();
    let mut views: Vec<Slots> = (0..lefts.len().max(rights.len()))
        .map(|i| Slots {
            left: lefts.get(i).copied(),
            right: rights.get(i).copied(),
        })
        .collect();
    views.extend(of(Kind::Pro).map(|i| Slots {
        left: Some(i),
        right: Some(i),
    }));
    views.sort_by_key(|v| {
        v.left
            .into_iter()
            .chain(v.right)
            .map(|i| devices[i].uid)
            .min()
    });
    views
}

pub struct EnJoyconApp {
    hub: Arc<Hub>,
    snap: Snapshot,
    view: usize,
    grabbing: Option<u64>,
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

        let views = views(&self.snap.devices);
        self.view = self.view.min(views.len().saturating_sub(1));
        let slots = views.get(self.view).copied().unwrap_or_default();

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

        let mut slab_at = |side: Side, rect: Rect| {
            slab(
                ui,
                rect,
                side,
                slots.get(side).map(|i| &self.snap.devices[i]),
                &self.snap,
                &self.hub,
                &mut self.grabbing,
            );
        };
        slab_at(Side::Left, left);
        let picked = screen_panel(
            ui,
            screen,
            &self.snap,
            slots,
            &self.hub,
            self.view,
            views.len(),
        );
        slab_at(Side::Right, right);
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

fn empty_slab(painter: &Painter, rect: Rect, side: Side, pairing_hint: bool) {
    painter.rect_stroke(
        rect,
        slab_corners(side),
        Stroke::new(1.5, theme::LINE),
        StrokeKind::Inside,
    );
    let center = pos2(rect.center().x, rect.top() + 156.0);
    painter.circle_stroke(
        center,
        gauge::well_radius(TRAVEL),
        Stroke::new(1.5, theme::LINE),
    );
    let title = painter.text(
        pos2(rect.center().x, rect.top() + 280.0),
        Align2::CENTER_TOP,
        format!("Joy-Con {} absent", side.name()),
        theme::font(Weight::Heavy, theme::LABEL),
        theme::PAPER,
    );
    let hint = if pairing_hint {
        "Maintenez son bouton de synchro jusqu'à voir défiler les lumières, puis ajoutez-le dans le Bluetooth de Windows."
    } else {
        "Il apparaîtra ici dès qu'il sera connecté."
    };
    let mut job = LayoutJob::simple(
        hint.to_owned(),
        theme::font(Weight::Medium, theme::CAPTION),
        theme::MUTE,
        rect.width() - 52.0,
    );
    job.halign = Align::Center;
    painter.galley(
        pos2(rect.center().x, title.bottom() + 8.0),
        painter.layout_job(job),
        theme::MUTE,
    );
}

fn cluster(painter: &Painter, center: Pos2, key: Color32, pressed: [bool; 4]) {
    let offsets = [
        vec2(0.0, -30.0),
        vec2(30.0, 0.0),
        vec2(0.0, 30.0),
        vec2(-30.0, 0.0),
    ];
    for (offset, down) in offsets.into_iter().zip(pressed) {
        painter.circle_filled(
            center + offset,
            13.0,
            if down {
                key
            } else {
                theme::alpha(key, IDLE_KEY)
            },
        );
    }
}

fn glyph(painter: &Painter, center: Pos2, key: Color32, body: Color32, plus: bool, down: bool) {
    painter.circle_filled(
        center,
        11.0,
        if down {
            key
        } else {
            theme::alpha(key, IDLE_KEY)
        },
    );
    let stroke = Stroke::new(2.5, if down { body } else { key });
    painter.line_segment([center - vec2(5.0, 0.0), center + vec2(5.0, 0.0)], stroke);
    if plus {
        painter.line_segment([center - vec2(0.0, 5.0), center + vec2(0.0, 5.0)], stroke);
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

fn slab(
    ui: &Ui,
    rect: Rect,
    side: Side,
    device: Option<&DeviceSnapshot>,
    snap: &Snapshot,
    hub: &Hub,
    grabbing: &mut Option<u64>,
) {
    let painter = ui.painter();
    let stick = device.and_then(|d| d.sticks[side.index()].as_ref().map(|s| (d, s)));
    let Some((dev, stick)) = stick else {
        empty_slab(
            painter,
            rect,
            side,
            snap.devices.is_empty() && snap.supported,
        );
        return;
    };
    let body = theme::rgb(dev.info.body);
    let ink = theme::ink_on(body);
    let accent = theme::accent_in_well(body);
    painter.rect_filled(rect, slab_corners(side), body);
    if theme::contrast(body, theme::BACKDROP) < 1.35 {
        painter.rect_stroke(
            rect,
            slab_corners(side),
            Stroke::new(1.5, theme::LINE),
            StrokeKind::Inside,
        );
    }

    let cx = rect.center().x;
    let b = dev.buttons;
    let (gauge_y, cluster_y, glyph_x, faces, stick_click) = match side {
        Side::Left => (
            rect.top() + 156.0,
            rect.top() + 326.0,
            rect.right() - 38.0,
            [
                b.has(Buttons::UP),
                b.has(Buttons::RIGHT),
                b.has(Buttons::DOWN),
                b.has(Buttons::LEFT),
            ],
            b.has(Buttons::STICK_L),
        ),
        Side::Right => (
            rect.top() + 294.0,
            rect.top() + 124.0,
            rect.left() + 38.0,
            [
                b.has(Buttons::X),
                b.has(Buttons::A),
                b.has(Buttons::B),
                b.has(Buttons::Y),
            ],
            b.has(Buttons::STICK_R),
        ),
    };
    let glyph_down = match side {
        Side::Left => b.has(Buttons::MINUS),
        Side::Right => b.has(Buttons::PLUS),
    };
    let keys = theme::rgb(dev.info.buttons);
    let key = if theme::contrast(keys, body) >= 2.0 {
        keys
    } else {
        ink
    };
    glyph(
        painter,
        pos2(glyph_x, rect.top() + 40.0),
        key,
        body,
        side == Side::Right,
        glyph_down,
    );
    cluster(painter, pos2(cx, cluster_y), key, faces);

    let center = pos2(cx, gauge_y);
    gauge::gauge(
        painter,
        center,
        TRAVEL,
        stick,
        accent,
        stick_click,
        snap.settings.filter.enabled,
        snap.now,
    );
    if dev.info.simulated {
        let reach = gauge::well_radius(TRAVEL);
        let area = Rect::from_center_size(center, vec2(2.0 * reach, 2.0 * reach));
        let response = ui.interact(area, Id::unique(("grab", dev.uid)), Sense::DRAG);
        if response.is_pointer_button_down_on() {
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
            if let Some(p) = response.interact_pointer_pos() {
                let v = (p - center) / TRAVEL;
                hub.grab(dev.uid, Some(V2::new(v.x, -v.y).clamp_len(1.0)));
                *grabbing = Some(dev.uid);
            }
        } else {
            if response.hovered() {
                ui.ctx().set_cursor_icon(CursorIcon::Grab);
            }
            if *grabbing == Some(dev.uid) {
                hub.grab(dev.uid, None);
                *grabbing = None;
            }
        }
    }

    let (x, align) = edge(rect, side);
    let top = rect.top() + 420.0;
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
        let link = if dev.info.simulated {
            "Simulé".to_owned()
        } else {
            format!(
                "{} {:.0} Hz",
                if dev.info.wired { "USB" } else { "Bluetooth" },
                dev.rate
            )
        };
        let pad = if stick.view.glitchy {
            "Faux contacts filtrés".to_owned()
        } else if stick.view.smoothing {
            "Stick bruité, lissage actif".to_owned()
        } else {
            match (dev.info.simulated, dev.pad_live, dev.pad) {
                (true, _, _) => "Aucune sortie vers les jeux".to_owned(),
                (false, true, Some(i)) => format!("Manette virtuelle {}", i + 1),
                _ => "Sortie inactive".to_owned(),
            }
        };
        let bars = 4.0 * 5.0 + 3.0 * 3.0;
        let dir = match side {
            Side::Left => 1.0,
            Side::Right => -1.0,
        };
        let start = match side {
            Side::Left => x,
            Side::Right => x - bars,
        };
        for i in 0..4u8 {
            let bx = start + i as f32 * 8.0;
            painter.rect_filled(
                Rect::from_min_size(pos2(bx, line + 4.0), vec2(5.0, 11.0)),
                1.5,
                if i < dev.battery {
                    ink
                } else {
                    theme::alpha(ink, 0.25)
                },
            );
        }
        let charge = if dev.charging { ", en charge" } else { "" };
        painter.text(
            pos2(x + dir * (bars + 9.0), line),
            align,
            format!("{link}{charge}"),
            caption.clone(),
            ink,
        );
        painter.text(pos2(x, line + 20.0), align, pad, caption, ink);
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
        Tone { fg: ink, bg: body },
        false,
    ) {
        hub.calibrate(dev.uid, side.index());
    }
}

struct Status {
    text: String,
    alert: bool,
    action: Option<(&'static str, Action, bool)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    StartDemo,
    StopDemo,
    Install(Tool),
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

fn driver_failure(failure: Failure) -> String {
    match failure {
        Failure::Network => {
            "Téléchargement du pilote impossible. Vérifiez la connexion internet, puis réessayez."
                .into()
        }
        Failure::Storage => {
            "Impossible d'enregistrer l'installateur dans le dossier temporaire.".into()
        }
        Failure::Integrity => {
            "Le fichier reçu ne correspond pas au pilote attendu. Rien n'a été installé.".into()
        }
        Failure::Refused => {
            "Installation annulée. Windows a besoin de votre accord pour ajouter le pilote.".into()
        }
        Failure::Blocked => "Windows a refusé de lancer l'installateur du pilote.".into(),
        Failure::Stalled => "L'installateur du pilote ne répond plus.".into(),
        Failure::Installer(code) => {
            format!("L'installateur du pilote a échoué (code {code}).")
        }
    }
}

fn driver_setup(job: Job) -> Option<Status> {
    let tool = Tool::ViGEmBus;
    let quiet = |text: String, alert: bool| Status {
        text,
        alert,
        action: None,
    };
    match job {
        Job::Idle => None,
        Job::Running(Step::Downloading { received, total }) => Some(quiet(
            format!(
                "Téléchargement du pilote ViGEmBus{}.",
                share(received, total)
            ),
            false,
        )),
        Job::Running(Step::Verifying) => {
            Some(quiet("Vérification du fichier téléchargé.".into(), false))
        }
        Job::Running(Step::Consent) => Some(quiet(
            "Installation du pilote ViGEmBus. Acceptez la demande de Windows pour continuer."
                .into(),
            false,
        )),
        Job::Running(Step::Installing) => Some(quiet(
            "Installation du pilote ViGEmBus en cours. Encore quelques secondes.".into(),
            false,
        )),
        Job::Failed { failure, attempts } => {
            let retry = match failure {
                Failure::Refused => true,
                Failure::Network | Failure::Storage | Failure::Integrity => attempts < 2,
                Failure::Blocked | Failure::Stalled | Failure::Installer(_) => false,
            };
            Some(Status {
                text: driver_failure(failure),
                alert: true,
                action: Some(if retry {
                    ("Réessayer", Action::Install(tool), true)
                } else {
                    ("Ouvrir la page", Action::OpenPage(tool), true)
                }),
            })
        }
        Job::Done { restart: true } => Some(quiet(
            "Pilote installé. Redémarrez Windows pour l'activer.".into(),
            true,
        )),
        Job::Done { restart: false } => Some(quiet(
            "Pilote installé, mais Windows ne l'a pas encore démarré. Si cela dure, redémarrez l'ordinateur."
                .into(),
            true,
        )),
    }
}

fn status(snap: &Snapshot) -> Status {
    let demo = |text: &str| Status {
        text: text.into(),
        alert: false,
        action: Some(("Voir la démo", Action::StartDemo, true)),
    };
    if snap.demo {
        return Status {
            text: "Démo : deux Joy-Con simulés qui driftent. Attrapez un stick à la souris, puis lâchez-le.".into(),
            alert: false,
            action: Some(("Quitter la démo", Action::StopDemo, false)),
        };
    }
    if !snap.supported {
        return demo("Aperçu hors Windows : seule la démo fonctionne ici.");
    }
    let job = snap.setup[Tool::ViGEmBus.index()];
    if matches!(job, Job::Running(_)) || snap.driver == DriverStatus::Missing {
        if let Some(status) = driver_setup(job) {
            return status;
        }
    }
    match &snap.driver {
        DriverStatus::Missing => Status {
            text: "Pilote ViGEmBus introuvable. Sans lui, la correction n'atteint pas vos jeux."
                .into(),
            alert: true,
            action: Some(("Installer le pilote", Action::Install(Tool::ViGEmBus), true)),
        },
        _ if snap.devices.is_empty() => demo(
            "Aucune manette détectée. Appairez vos Joy-Con en Bluetooth, ils apparaîtront ici.",
        ),
        DriverStatus::Ready => {
            let pads = snap
                .devices
                .iter()
                .filter(|d| d.pad_live)
                .filter_map(|d| d.pad)
                .max()
                .map_or(0, |i| i + 1);
            let text = if pads > 1 {
                format!("{pads} manettes virtuelles Xbox 360 branchées. Dans vos jeux, utilisez-les à la place des Joy-Con.")
            } else {
                "Manette virtuelle Xbox 360 branchée. Dans vos jeux, utilisez-la à la place des Joy-Con.".into()
            };
            Status {
                text,
                alert: false,
                action: None,
            }
        }
        DriverStatus::Failed(reason) => Status {
            text: format!("Le pilote ViGEmBus ne répond pas ({reason}). Nouvel essai automatique."),
            alert: true,
            action: None,
        },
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
        (_, Shield::Idle) => ("Évite les doublons dans les jeux", false),
        (_, Shield::Silent) => ("HidHide ne répond pas", true),
        (_, Shield::Denied) => ("HidHide a refusé EnJoycon", true),
        (_, Shield::Inverted) => ("Mode inversé de HidHide actif", true),
        (_, Shield::Active(_)) => ("Joy-Con invisibles pour les jeux", false),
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
    slots: Slots,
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
                Action::OpenPage(tool) => platform::open(tool.package().page),
            }
        }
    }
    painter.circle_filled(
        pos2(content.left() + 4.0, y + 10.0),
        4.0,
        if st.alert { theme::WARN } else { theme::PAPER },
    );
    widgets::paragraph(
        painter,
        pos2(content.left() + 18.0, y),
        text_width,
        &st.text,
        theme::font(Weight::Medium, theme::BODY),
        theme::PAPER,
    );
    y += 56.0;

    let settings_height = 66.0 + 66.0 + 2.0 * ROW + 40.0;
    let settings_top = content.bottom() - settings_height;
    let strip = ((settings_top - 18.0 - y - 8.0) / 2.0).clamp(40.0, 140.0);
    for side in [Side::Left, Side::Right] {
        let area = Rect::from_min_size(pos2(content.left(), y), vec2(content.width(), strip));
        let stick = slots
            .get(side)
            .map(|i| &snap.devices[i])
            .and_then(|d| d.sticks[side.index()].as_ref().map(|s| (d, s)));
        match stick {
            Some((dev, stick)) => gauge::timeline(
                painter,
                area,
                stick,
                theme::accent_in_well(theme::rgb(dev.info.body)),
                match side {
                    Side::Left => "Stick gauche",
                    Side::Right => "Stick droit",
                },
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
                    format!("Pas de stick {}", side.name()),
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
    let toggles: [(&str, &str, &str, bool, bool); 5] = [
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
            "fusion",
            "Manette unique",
            "Réunit les Joy-Con gauche et droit",
            settings.merge_pair,
            false,
        ),
        (
            "nintendo",
            "Boutons Nintendo",
            "A/B et X/Y comme sur la console",
            settings.nintendo_layout,
            false,
        ),
        (
            "masque",
            "Masquer les Joy-Con",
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
                2 => hub.edit_settings(|s| s.merge_pair = !on),
                3 => hub.edit_settings(|s| s.nintendo_layout = !on),
                _ => hub.set_hide(!on),
            }
        }
    }
    y += 2.0 * ROW;

    let label = "Oublier l'apprentissage";
    let width = widgets::button_width(painter, label);
    let forget = Rect::from_min_size(pos2(content.left() + half, y + 3.0), vec2(width, 34.0));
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

    const FAILURES: [Failure; 7] = [
        Failure::Network,
        Failure::Storage,
        Failure::Integrity,
        Failure::Refused,
        Failure::Blocked,
        Failure::Stalled,
        Failure::Installer(u32::MAX),
    ];

    fn windows() -> Snapshot {
        Snapshot {
            supported: true,
            ..Snapshot::default()
        }
    }

    fn action(snap: &Snapshot) -> Option<(&'static str, Action)> {
        status(snap).action.map(|a| (a.0, a.1))
    }

    #[test]
    fn a_missing_driver_is_offered_first() {
        let snap = windows();
        assert!(status(&snap).alert);
        assert_eq!(
            action(&snap),
            Some(("Installer le pilote", Action::Install(Tool::ViGEmBus)))
        );
    }

    #[test]
    fn the_driver_install_is_narrated_step_by_step() {
        let mut snap = windows();
        let job = Tool::ViGEmBus.index();
        snap.setup[job] = Job::Running(Step::Downloading {
            received: 1_050_000,
            total: Some(4_200_000),
        });
        assert_eq!(
            status(&snap).text,
            "Téléchargement du pilote ViGEmBus : 25 %."
        );
        assert_eq!(action(&snap), None);
        snap.setup[job] = Job::Running(Step::Downloading {
            received: 1_300_000,
            total: None,
        });
        assert_eq!(
            status(&snap).text,
            "Téléchargement du pilote ViGEmBus : 1,3 Mo."
        );
        snap.setup[job] = Job::Running(Step::Downloading {
            received: 0,
            total: None,
        });
        assert_eq!(status(&snap).text, "Téléchargement du pilote ViGEmBus.");
        snap.setup[job] = Job::Running(Step::Consent);
        assert!(status(&snap)
            .text
            .contains("Acceptez la demande de Windows"));
        assert_eq!(action(&snap), None);
        snap.setup[job] = Job::Running(Step::Installing);
        assert!(status(&snap).text.contains("en cours"));
        assert_eq!(action(&snap), None);
    }

    #[test]
    fn failures_offer_a_retry_then_the_manual_page() {
        let mut snap = windows();
        let job = Tool::ViGEmBus.index();
        let retry = Some(("Réessayer", Action::Install(Tool::ViGEmBus)));
        let page = Some(("Ouvrir la page", Action::OpenPage(Tool::ViGEmBus)));
        let cases = [
            (Failure::Network, 1, retry),
            (Failure::Network, 2, page),
            (Failure::Integrity, 1, retry),
            (Failure::Refused, 9, retry),
            (Failure::Blocked, 1, page),
            (Failure::Installer(1603), 1, page),
        ];
        for (failure, attempts, expected) in cases {
            snap.setup[job] = Job::Failed { failure, attempts };
            assert!(status(&snap).alert);
            assert_eq!(action(&snap), expected, "{failure:?}");
        }
        assert!(status(&snap).text.contains("1603"));
        for failure in FAILURES {
            assert!(driver_failure(failure).chars().count() <= 90);
        }
    }

    #[test]
    fn a_ready_driver_gives_way_to_the_usual_guidance() {
        let mut snap = windows();
        snap.driver = DriverStatus::Ready;
        snap.setup[Tool::ViGEmBus.index()] = Job::Done { restart: false };
        assert!(!status(&snap).alert);
        assert_eq!(action(&snap), Some(("Voir la démo", Action::StartDemo)));

        snap.driver = DriverStatus::Missing;
        assert!(status(&snap).text.starts_with("Pilote installé"));
        assert_eq!(action(&snap), None);

        snap.supported = false;
        assert_eq!(action(&snap), Some(("Voir la démo", Action::StartDemo)));
        snap.demo = true;
        assert_eq!(action(&snap), Some(("Quitter la démo", Action::StopDemo)));
    }

    #[test]
    fn hide_hints_fit_their_cell_in_every_state() {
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
        ];
        jobs.extend(FAILURES.map(|failure| Job::Failed {
            failure,
            attempts: 1,
        }));
        let shields = [
            Shield::Unavailable,
            Shield::Absent,
            Shield::Idle,
            Shield::Restart,
            Shield::Silent,
            Shield::Denied,
            Shield::Inverted,
            Shield::Active(2),
        ];
        for job in jobs {
            for shield in shields {
                let mut snap = windows();
                snap.setup[Tool::HidHide.index()] = job;
                snap.shield = shield;
                let (text, _) = hide_hint(&snap);
                let length = text.chars().count();
                assert!((1..=34).contains(&length), "{text}");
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
        snap.shield = Shield::Active(2);
        assert_eq!(
            hide_hint(&snap),
            ("Joy-Con invisibles pour les jeux".to_owned(), false)
        );
    }
}
