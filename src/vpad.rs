use crate::filter::V2;
use crate::joycon::Buttons;

pub mod xb {
    pub const UP: u16 = 0x0001;
    pub const DOWN: u16 = 0x0002;
    pub const LEFT: u16 = 0x0004;
    pub const RIGHT: u16 = 0x0008;
    pub const START: u16 = 0x0010;
    pub const BACK: u16 = 0x0020;
    pub const LS: u16 = 0x0040;
    pub const RS: u16 = 0x0080;
    pub const LB: u16 = 0x0100;
    pub const RB: u16 = 0x0200;
    pub const GUIDE: u16 = 0x0400;
    pub const A: u16 = 0x1000;
    pub const B: u16 = 0x2000;
    pub const X: u16 = 0x4000;
    pub const Y: u16 = 0x8000;
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PadState {
    pub buttons: u16,
    pub lt: u8,
    pub rt: u8,
    pub lx: i16,
    pub ly: i16,
    pub rx: i16,
    pub ry: i16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    PairLeft,
    PairRight,
    SoloLeft,
    SoloRight,
    Pro,
}

impl Role {
    pub fn seat(self) -> usize {
        match self {
            Role::PairRight => 1,
            _ => 0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Part {
    pub buttons: u16,
    pub lt: u8,
    pub rt: u8,
    pub left: Option<V2>,
    pub right: Option<V2>,
}

fn axis(v: f32) -> i16 {
    (v.clamp(-1.0, 1.0) * 32767.0).round() as i16
}

impl PadState {
    pub fn combine(parts: &[Part; 2]) -> Self {
        let pick = |f: fn(&Part) -> Option<V2>| parts.iter().find_map(f).unwrap_or(V2::ZERO);
        let left = pick(|p| p.left);
        let right = pick(|p| p.right);
        Self {
            buttons: parts[0].buttons | parts[1].buttons,
            lt: parts[0].lt.max(parts[1].lt),
            rt: parts[0].rt.max(parts[1].rt),
            lx: axis(left.x),
            ly: axis(left.y),
            rx: axis(right.x),
            ry: axis(right.y),
        }
    }
}

fn pick(buttons: Buttons, table: &[(u32, u16)]) -> u16 {
    table
        .iter()
        .filter(|(from, _)| buttons.has(*from))
        .fold(0, |acc, (_, to)| acc | to)
}

fn trigger(buttons: Buttons, mask: u32) -> u8 {
    if buttons.has(mask) {
        255
    } else {
        0
    }
}

pub fn map(role: Role, buttons: Buttons, left: V2, right: V2, nintendo_layout: bool) -> Part {
    let mut part = match role {
        Role::PairLeft | Role::PairRight | Role::Pro => Part {
            buttons: pick(
                buttons,
                &[
                    (Buttons::B, xb::A),
                    (Buttons::A, xb::B),
                    (Buttons::Y, xb::X),
                    (Buttons::X, xb::Y),
                    (Buttons::L, xb::LB),
                    (Buttons::R, xb::RB),
                    (Buttons::MINUS, xb::BACK),
                    (Buttons::PLUS, xb::START),
                    (Buttons::STICK_L, xb::LS),
                    (Buttons::STICK_R, xb::RS),
                    (Buttons::HOME, xb::GUIDE),
                    (Buttons::UP, xb::UP),
                    (Buttons::DOWN, xb::DOWN),
                    (Buttons::LEFT, xb::LEFT),
                    (Buttons::RIGHT, xb::RIGHT),
                ],
            ),
            lt: trigger(buttons, Buttons::ZL),
            rt: trigger(buttons, Buttons::ZR),
            left: (role != Role::PairRight).then_some(left),
            right: (role != Role::PairLeft).then_some(right),
        },
        Role::SoloLeft => Part {
            buttons: pick(
                buttons,
                &[
                    (Buttons::LEFT, xb::A),
                    (Buttons::DOWN, xb::B),
                    (Buttons::UP, xb::X),
                    (Buttons::RIGHT, xb::Y),
                    (Buttons::SL_L, xb::LB),
                    (Buttons::SR_L, xb::RB),
                    (Buttons::MINUS, xb::BACK),
                    (Buttons::CAPTURE, xb::START),
                    (Buttons::STICK_L, xb::LS),
                ],
            ),
            lt: trigger(buttons, Buttons::L),
            rt: trigger(buttons, Buttons::ZL),
            left: Some(V2::new(-left.y, left.x)),
            right: None,
        },
        Role::SoloRight => Part {
            buttons: pick(
                buttons,
                &[
                    (Buttons::A, xb::A),
                    (Buttons::X, xb::B),
                    (Buttons::B, xb::X),
                    (Buttons::Y, xb::Y),
                    (Buttons::SL_R, xb::LB),
                    (Buttons::SR_R, xb::RB),
                    (Buttons::HOME, xb::BACK),
                    (Buttons::PLUS, xb::START),
                    (Buttons::STICK_R, xb::LS),
                ],
            ),
            lt: trigger(buttons, Buttons::R),
            rt: trigger(buttons, Buttons::ZR),
            left: Some(V2::new(right.y, -right.x)),
            right: None,
        },
    };
    if nintendo_layout {
        let swap = |bits: u16, a: u16, b: u16| {
            let mut out = bits & !(a | b);
            if bits & a != 0 {
                out |= b;
            }
            if bits & b != 0 {
                out |= a;
            }
            out
        };
        part.buttons = swap(swap(part.buttons, xb::A, xb::B), xb::X, xb::Y);
    }
    part
}

pub trait VirtualPad: Send {
    fn submit(&mut self, state: &PadState) -> Result<(), String>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DriverStatus {
    Ready,
    Missing,
    Failed(String),
}

#[cfg(windows)]
mod backend {
    use super::{DriverStatus, PadState, VirtualPad};
    use std::sync::Arc;
    use vigem_client::{Client, Error, TargetId, XButtons, XGamepad, Xbox360Wired};

    const DEVICE_NOT_STARTED: u32 = 483;

    pub struct Driver {
        client: Option<Arc<Client>>,
        status: DriverStatus,
    }

    struct XPad(Xbox360Wired<Arc<Client>>);

    impl VirtualPad for XPad {
        fn submit(&mut self, s: &PadState) -> Result<(), String> {
            let report = XGamepad {
                buttons: XButtons(s.buttons),
                left_trigger: s.lt,
                right_trigger: s.rt,
                thumb_lx: s.lx,
                thumb_ly: s.ly,
                thumb_rx: s.rx,
                thumb_ry: s.ry,
            };
            match self.0.update(&report) {
                Ok(()) | Err(Error::TargetNotReady) => Ok(()),
                Err(e) => Err(e.to_string()),
            }
        }
    }

    impl Driver {
        pub fn new() -> Self {
            let mut driver = Self {
                client: None,
                status: DriverStatus::Missing,
            };
            driver.refresh();
            driver
        }

        pub fn status(&self) -> DriverStatus {
            self.status.clone()
        }

        pub fn refresh(&mut self) {
            if self.client.is_some() {
                return;
            }
            match Client::connect() {
                Ok(client) => {
                    self.client = Some(Arc::new(client));
                    self.status = DriverStatus::Ready;
                }
                Err(Error::BusNotFound) => self.status = DriverStatus::Missing,
                Err(e) => self.status = DriverStatus::Failed(e.to_string()),
            }
        }

        pub fn invalidate(&mut self, reason: String) {
            self.client = None;
            self.status = DriverStatus::Failed(reason);
        }

        pub fn plug(&mut self) -> Result<Box<dyn VirtualPad>, String> {
            let client = self.client.clone().ok_or("pilote absent")?;
            let mut target = Xbox360Wired::new(client, TargetId::XBOX360_WIRED);
            target.plugin().map_err(|e| e.to_string())?;
            target.wait_ready().map_err(|e| match e {
                Error::WinError(DEVICE_NOT_STARTED) => {
                    "Windows n'a pas démarré la manette virtuelle".to_owned()
                }
                e => e.to_string(),
            })?;
            Ok(Box::new(XPad(target)))
        }
    }
}

#[cfg(not(windows))]
mod backend {
    use super::{DriverStatus, VirtualPad};

    pub struct Driver;

    impl Driver {
        pub fn new() -> Self {
            Self
        }

        pub fn status(&self) -> DriverStatus {
            DriverStatus::Missing
        }

        pub fn refresh(&mut self) {}

        pub fn invalidate(&mut self, _reason: String) {}

        pub fn plug(&mut self) -> Result<Box<dyn VirtualPad>, String> {
            Err("indisponible sur ce système".into())
        }
    }
}

pub use backend::Driver;

#[cfg(test)]
mod tests {
    use super::*;

    fn pressed(bits: u32) -> Buttons {
        Buttons(bits)
    }

    #[test]
    fn pair_maps_by_position_and_merges_halves() {
        let left = map(
            Role::PairLeft,
            pressed(Buttons::UP | Buttons::ZL | Buttons::MINUS),
            V2::new(0.5, -1.0),
            V2::ZERO,
            false,
        );
        let right = map(
            Role::PairRight,
            pressed(Buttons::B | Buttons::X | Buttons::ZR | Buttons::HOME),
            V2::ZERO,
            V2::new(-0.25, 1.0),
            false,
        );
        let state = PadState::combine(&[left, right]);
        assert_eq!(state.buttons, xb::UP | xb::BACK | xb::A | xb::Y | xb::GUIDE);
        assert_eq!((state.lt, state.rt), (255, 255));
        assert_eq!((state.lx, state.ly), (16384, -32767));
        assert_eq!((state.rx, state.ry), (-8192, 32767));
    }

    #[test]
    fn nintendo_layout_swaps_faces() {
        let part = map(
            Role::Pro,
            pressed(Buttons::A | Buttons::Y),
            V2::ZERO,
            V2::ZERO,
            true,
        );
        assert_eq!(part.buttons, xb::A | xb::Y);
        let part = map(
            Role::Pro,
            pressed(Buttons::A | Buttons::Y),
            V2::ZERO,
            V2::ZERO,
            false,
        );
        assert_eq!(part.buttons, xb::B | xb::X);
    }

    #[test]
    fn sideways_joycons_rotate_stick_and_faces() {
        let l = map(
            Role::SoloLeft,
            pressed(Buttons::LEFT | Buttons::SL_L),
            V2::new(1.0, 0.0),
            V2::ZERO,
            false,
        );
        assert_eq!(l.left, Some(V2::new(0.0, 1.0)));
        assert_eq!(l.buttons, xb::A | xb::LB);

        let r = map(
            Role::SoloRight,
            pressed(Buttons::A | Buttons::SR_R | Buttons::PLUS),
            V2::ZERO,
            V2::new(-1.0, 0.0),
            false,
        );
        assert_eq!(r.left, Some(V2::new(0.0, 1.0)));
        assert_eq!(r.buttons, xb::A | xb::RB | xb::START);
        assert_eq!(r.right, None);
    }
}
