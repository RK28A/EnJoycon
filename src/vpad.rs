use crate::filter::V2;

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

fn unit(v: i16) -> f32 {
    (v as f32 / 32767.0).max(-1.0)
}

fn axis(v: f32) -> i16 {
    (v.clamp(-1.0, 1.0) * 32767.0).round() as i16
}

impl PadState {
    pub fn has(&self, mask: u16) -> bool {
        self.buttons & mask != 0
    }

    pub fn sticks(&self) -> [V2; 2] {
        [
            V2::new(unit(self.lx), unit(self.ly)),
            V2::new(unit(self.rx), unit(self.ry)),
        ]
    }

    pub fn with_sticks(mut self, sticks: [V2; 2]) -> Self {
        self.lx = axis(sticks[0].x);
        self.ly = axis(sticks[0].y);
        self.rx = axis(sticks[1].x);
        self.ry = axis(sticks[1].y);
        self
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rumble {
    pub large: u8,
    pub small: u8,
}

pub trait VirtualPad: Send {
    fn submit(&mut self, state: &PadState) -> Result<(), String>;

    fn rumble(&self) -> Rumble {
        Rumble::default()
    }

    fn seat(&mut self, _player: usize) {}
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DriverStatus {
    Ready,
    Missing,
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlugError {
    Driver(String),
    NoRoom,
}

const LED_BLINKING: u8 = 2;
const LED_STEADY: u8 = 6;
const LED_PLAYERS: u8 = 4;

pub fn led_player(led: u8) -> Option<usize> {
    let from = |first: u8| {
        led.checked_sub(first)
            .filter(|player| *player < LED_PLAYERS)
            .map(usize::from)
    };
    from(LED_STEADY).or_else(|| from(LED_BLINKING))
}

pub fn player_led(player: usize) -> u8 {
    LED_STEADY + (player as u8).min(LED_PLAYERS - 1)
}

#[cfg(windows)]
mod backend {
    use super::{DriverStatus, PadState, PlugError, Rumble, VirtualPad};
    use crate::platform;
    use crate::xinput;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};
    use vigem_client::{Client, Error, TargetId, XButtons, XGamepad, Xbox360Wired};

    const DEVICE_NOT_STARTED: u32 = 483;
    const SEAT_EVERY: Duration = Duration::from_millis(1500);
    const SEAT_ATTEMPTS: u8 = 6;

    pub struct Driver {
        client: Option<Arc<Client>>,
        status: DriverStatus,
    }

    struct XPad {
        target: Xbox360Wired<Arc<Client>>,
        feedback: Arc<AtomicU32>,
        port: u8,
        interface: Option<String>,
        seated: Option<Instant>,
        misses: u8,
    }

    fn report(s: &PadState) -> XGamepad {
        XGamepad {
            buttons: XButtons(s.buttons),
            left_trigger: s.lt,
            right_trigger: s.rt,
            thumb_lx: s.lx,
            thumb_ly: s.ly,
            thumb_rx: s.rx,
            thumb_ry: s.ry,
        }
    }

    impl VirtualPad for XPad {
        fn submit(&mut self, s: &PadState) -> Result<(), String> {
            match self.target.update(&report(s)) {
                Ok(()) | Err(Error::TargetNotReady) => Ok(()),
                Err(e) => Err(e.to_string()),
            }
        }

        fn rumble(&self) -> Rumble {
            let bits = self.feedback.load(Ordering::Relaxed);
            Rumble {
                large: (bits >> 8) as u8,
                small: bits as u8,
            }
        }

        fn seat(&mut self, player: usize) {
            let Some(interface) = self.interface.as_deref() else {
                return;
            };
            if self.seated.is_some_and(|at| at.elapsed() < SEAT_EVERY) {
                return;
            }
            self.seated = Some(Instant::now());
            match platform::led(interface) {
                Some(led) if super::led_player(led) == Some(player) => self.misses = 0,
                Some(_) if self.misses < SEAT_ATTEMPTS => {
                    self.misses += 1;
                    platform::light(interface, super::player_led(player));
                }
                _ => {}
            }
        }
    }

    impl Drop for XPad {
        fn drop(&mut self) {
            let _ = self.target.unplug();
            xinput::release(self.port);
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

        pub fn plug(&mut self) -> Result<Box<dyn VirtualPad>, PlugError> {
            let failed = |e: Error| PlugError::Driver(e.to_string());
            let client = self
                .client
                .clone()
                .ok_or_else(|| PlugError::Driver("pilote absent".into()))?;
            let before = platform::xusb_interfaces();
            let mut target = Xbox360Wired::new(client, TargetId::XBOX360_WIRED);
            target.plugin().map_err(failed)?;
            target.wait_ready().map_err(|e| match e {
                Error::WinError(DEVICE_NOT_STARTED) => {
                    PlugError::Driver("Windows n'a pas démarré la manette virtuelle".into())
                }
                e => failed(e),
            })?;
            let Some(port) = xinput::locate(&mut |state| target.update(&report(state)).is_ok())
            else {
                xinput::quarantine();
                return Err(PlugError::NoRoom);
            };
            let mut fresh = platform::xusb_interfaces();
            fresh.retain(|path| !before.contains(path));
            let interface = match fresh.len() {
                1 => fresh.pop(),
                _ => None,
            };
            xinput::claim(port, interface.clone());
            let feedback = Arc::new(AtomicU32::new(0));
            if let Ok(request) = target.request_notification() {
                let sink = feedback.clone();
                request.spawn_thread(move |_, n| {
                    let bits = (n.large_motor as u32) << 8 | n.small_motor as u32;
                    sink.store(bits, Ordering::Relaxed);
                });
            }
            Ok(Box::new(XPad {
                target,
                feedback,
                port,
                interface,
                seated: None,
                misses: 0,
            }))
        }
    }
}

#[cfg(not(windows))]
mod backend {
    use super::{DriverStatus, PlugError, VirtualPad};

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

        pub fn plug(&mut self) -> Result<Box<dyn VirtualPad>, PlugError> {
            Err(PlugError::Driver("indisponible sur ce système".into()))
        }
    }
}

pub use backend::Driver;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sticks_survive_the_round_trip() {
        let pad = PadState {
            buttons: xb::A | xb::LB,
            lt: 12,
            rt: 255,
            lx: 32767,
            ly: -32768,
            rx: -8192,
            ry: 4096,
        };
        let [left, right] = pad.sticks();
        assert_eq!(left, V2::new(1.0, -1.0));
        assert!((right.x + 0.25).abs() < 1e-3 && (right.y - 0.125).abs() < 1e-3);
        let back = pad.with_sticks([left, right]);
        assert_eq!((back.lx, back.ly), (32767, -32767));
        assert_eq!((back.rx, back.ry), (-8192, 4096));
        assert_eq!((back.buttons, back.lt, back.rt), (pad.buttons, 12, 255));
        assert!(pad.has(xb::A) && !pad.has(xb::B));
    }

    #[test]
    fn player_lights_map_both_ways() {
        let players: Vec<Option<usize>> = (0..=15).map(led_player).collect();
        assert_eq!(&players[..2], [None, None]);
        assert_eq!(&players[2..6], [Some(0), Some(1), Some(2), Some(3)]);
        assert_eq!(&players[6..10], [Some(0), Some(1), Some(2), Some(3)]);
        assert!(players[10..].iter().all(Option::is_none));
        for player in 0..4 {
            assert_eq!(led_player(player_led(player)), Some(player));
        }
        assert_eq!(player_led(9), 9);
    }

    #[test]
    fn out_of_range_sticks_are_clamped() {
        let pad = PadState::default().with_sticks([V2::new(1.4, -3.0), V2::new(f32::NAN, 0.5)]);
        assert_eq!((pad.lx, pad.ly), (32767, -32767));
        assert_eq!(pad.rx, 0);
        assert_eq!(pad.ry, 16384);
    }
}
