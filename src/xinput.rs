use crate::hub::{lock, DeviceInfo, Frame, Hub, Link, Poll, Scanner, Source};
use crate::platform;
use crate::vpad::{PadState, Rumble};
use std::ffi::CStr;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
};

pub const PORTS: usize = 4;
const PERIOD: Duration = Duration::from_millis(4);
const REPEAT: Duration = Duration::from_millis(16);
const SURVEY_PASSES: usize = 4;
const SURVEY_PAUSE: Duration = Duration::from_millis(40);
const POWER_EVERY: Duration = Duration::from_secs(5);
const LOST_AFTER: u32 = 3;
const COOLDOWN: Duration = Duration::from_secs(2);
const PLACE_TIMEOUT: Duration = Duration::from_secs(3);
const CONFIRM_TIMEOUT: Duration = Duration::from_millis(600);
const STATE_EX: usize = 100;
const GAMEPAD: u8 = 0;
const BATTERY_WIRED: u8 = 1;
const BATTERY_ALKALINE: u8 = 2;
const BATTERY_NIMH: u8 = 3;
const CAPS_WIRELESS: u16 = 0x0002;

#[repr(C)]
#[derive(Default)]
struct RawState {
    packet: u32,
    buttons: u16,
    lt: u8,
    rt: u8,
    lx: i16,
    ly: i16,
    rx: i16,
    ry: i16,
    reserved: u32,
}

#[repr(C)]
struct RawVibration {
    left: u16,
    right: u16,
}

#[repr(C)]
#[derive(Default)]
struct RawBattery {
    kind: u8,
    level: u8,
}

#[repr(C)]
#[derive(Default)]
struct RawCaps {
    kind: u8,
    subtype: u8,
    flags: u16,
    gamepad: [u16; 6],
    vibration: [u16; 2],
}

type GetState = unsafe extern "system" fn(u32, *mut RawState) -> u32;
type SetState = unsafe extern "system" fn(u32, *mut RawVibration) -> u32;
type GetBattery = unsafe extern "system" fn(u32, u8, *mut RawBattery) -> u32;
type GetCaps = unsafe extern "system" fn(u32, u32, *mut RawCaps) -> u32;
type Entry = unsafe extern "system" fn() -> isize;

struct Api {
    get_state: GetState,
    set_state: SetState,
    battery: Option<GetBattery>,
    caps: Option<GetCaps>,
}

fn load() -> Option<Api> {
    let libraries = [
        ("xinput1_4.dll", true),
        ("xinput1_3.dll", true),
        ("xinput9_1_0.dll", false),
    ];
    for (name, hidden) in libraries {
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        let module =
            unsafe { LoadLibraryExW(wide.as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
        if module.is_null() {
            continue;
        }
        let named = |symbol: &CStr| unsafe { GetProcAddress(module, symbol.as_ptr().cast()) };
        let ordinal = |number: usize| unsafe { GetProcAddress(module, number as *const u8) };
        let state = hidden
            .then(|| ordinal(STATE_EX))
            .flatten()
            .or_else(|| named(c"XInputGetState"));
        let (Some(state), Some(set)) = (state, named(c"XInputSetState")) else {
            continue;
        };
        return Some(unsafe {
            Api {
                get_state: std::mem::transmute::<Entry, GetState>(state),
                set_state: std::mem::transmute::<Entry, SetState>(set),
                battery: named(c"XInputGetBatteryInformation")
                    .map(|f| std::mem::transmute::<Entry, GetBattery>(f)),
                caps: named(c"XInputGetCapabilities")
                    .map(|f| std::mem::transmute::<Entry, GetCaps>(f)),
            }
        });
    }
    None
}

fn api() -> Option<&'static Api> {
    static API: OnceLock<Option<Api>> = OnceLock::new();
    API.get_or_init(load).as_ref()
}

pub fn state(port: u8) -> Option<(u32, PadState)> {
    let api = api()?;
    let mut raw = RawState::default();
    let status = unsafe { (api.get_state)(port as u32, &mut raw) };
    (status == 0).then_some((
        raw.packet,
        PadState {
            buttons: raw.buttons,
            lt: raw.lt,
            rt: raw.rt,
            lx: raw.lx,
            ly: raw.ly,
            rx: raw.rx,
            ry: raw.ry,
        },
    ))
}

pub fn vibrate(port: u8, rumble: Rumble) -> bool {
    let Some(api) = api() else {
        return false;
    };
    let mut raw = RawVibration {
        left: rumble.large as u16 * 257,
        right: rumble.small as u16 * 257,
    };
    unsafe { (api.set_state)(port as u32, &mut raw) == 0 }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Power {
    pub link: Link,
    pub battery: Option<u8>,
}

pub fn power(port: u8) -> Power {
    let Some(api) = api() else {
        return Power::default();
    };
    let mut battery = RawBattery::default();
    let known = api
        .battery
        .is_some_and(|read| unsafe { read(port as u32, GAMEPAD, &mut battery) } == 0);
    match (known, battery.kind) {
        (true, BATTERY_WIRED) => Power {
            link: Link::Wired,
            battery: None,
        },
        (true, BATTERY_ALKALINE | BATTERY_NIMH) => Power {
            link: Link::Wireless,
            battery: Some(battery.level.min(3)),
        },
        _ => {
            let mut caps = RawCaps::default();
            let read = api
                .caps
                .is_some_and(|read| unsafe { read(port as u32, 0, &mut caps) } == 0);
            Power {
                link: if read && caps.flags & CAPS_WIRELESS != 0 {
                    Link::Wireless
                } else {
                    Link::Unknown
                },
                battery: None,
            }
        }
    }
}

pub fn survey() -> u8 {
    let mut seen = 0u8;
    for pass in 0..SURVEY_PASSES {
        if pass > 0 {
            thread::sleep(SURVEY_PAUSE);
        }
        for port in 0..PORTS as u8 {
            if state(port).is_some() {
                seen |= 1 << port;
            }
        }
    }
    seen
}

struct Board {
    virtuals: [bool; PORTS],
    interfaces: [Option<String>; PORTS],
    cooling: [Option<Instant>; PORTS],
    quarantine: Option<Instant>,
}

static BOARD: Mutex<Board> = Mutex::new(Board {
    virtuals: [false; PORTS],
    interfaces: [None, None, None, None],
    cooling: [None; PORTS],
    quarantine: None,
});

pub fn claim(port: u8, interface: Option<String>) {
    let mut board = lock(&BOARD);
    let port = port as usize;
    if port < PORTS {
        board.virtuals[port] = true;
        board.interfaces[port] = interface;
    }
}

pub fn release(port: u8) {
    let mut board = lock(&BOARD);
    let port = port as usize;
    if port < PORTS {
        board.virtuals[port] = false;
        board.interfaces[port] = None;
        board.cooling[port] = Some(Instant::now() + COOLDOWN);
    }
}

pub fn quarantine() {
    lock(&BOARD).quarantine = Some(Instant::now() + COOLDOWN);
}

pub fn own_interfaces() -> Vec<String> {
    lock(&BOARD).interfaces.iter().flatten().cloned().collect()
}

#[cfg(test)]
pub fn claims() -> Vec<(u8, Option<String>)> {
    let board = lock(&BOARD);
    (0..PORTS)
        .filter(|port| board.virtuals[*port])
        .map(|port| (port as u8, board.interfaces[port].clone()))
        .collect()
}

fn claimed(port: u8) -> bool {
    lock(&BOARD).virtuals[port as usize]
}

fn reserved(port: u8) -> bool {
    let board = lock(&BOARD);
    let now = Instant::now();
    let port = port as usize;
    board.virtuals[port]
        || board.cooling[port].is_some_and(|until| until > now)
        || board.quarantine.is_some_and(|until| until > now)
}

fn signature(k: i16) -> PadState {
    PadState {
        lx: 0x0100 + k,
        ly: -(0x0200 + k),
        rx: 0x0300 + k,
        ry: -(0x0400 + k),
        ..PadState::default()
    }
}

fn shows(port: u8, wanted: &PadState) -> bool {
    state(port).is_some_and(|(_, seen)| seen == *wanted)
}

pub fn locate(submit: &mut dyn FnMut(&PadState) -> bool) -> Option<u8> {
    static SERIAL: AtomicU32 = AtomicU32::new(0);
    let k = 1 + (SERIAL.fetch_add(1, Ordering::Relaxed) % 0x3F) as i16;
    let (first, second) = (signature(k), signature(k + 0x40));
    let deadline = Instant::now() + PLACE_TIMEOUT;
    let port = loop {
        submit(&first);
        let found = (0..PORTS as u8).find(|port| !claimed(*port) && shows(*port, &first));
        if let Some(port) = found {
            break port;
        }
        if Instant::now() >= deadline {
            submit(&PadState::default());
            return None;
        }
        thread::sleep(Duration::from_millis(15));
    };
    let deadline = Instant::now() + CONFIRM_TIMEOUT;
    let confirmed = loop {
        submit(&second);
        if shows(port, &second) {
            break true;
        }
        if Instant::now() >= deadline {
            break false;
        }
        thread::sleep(Duration::from_millis(5));
    };
    submit(&PadState::default());
    confirmed.then_some(port)
}

pub struct XInputScanner {
    active: Arc<Mutex<[bool; PORTS]>>,
}

impl XInputScanner {
    pub fn new() -> Self {
        Self {
            active: Arc::new(Mutex::new([false; PORTS])),
        }
    }
}

impl Scanner for XInputScanner {
    fn scan(&mut self, hub: &Arc<Hub>) {
        for port in 0..PORTS as u8 {
            if reserved(port) || lock(&self.active)[port as usize] || state(port).is_none() {
                continue;
            }
            lock(&self.active)[port as usize] = true;
            let active = self.active.clone();
            let mut pads = platform::physical_pads(&own_interfaces());
            let key = match pads.len() {
                1 => pads.remove(0),
                _ => format!("xinput-{port}"),
            };
            hub.spawn("manette", move |hub| {
                let info = DeviceInfo {
                    key,
                    port,
                    simulated: false,
                };
                hub.run_device(info, Box::new(XInputSource::new(port)));
                lock(&active)[port as usize] = false;
            });
        }
    }
}

pub struct XInputSource {
    port: u8,
    packet: Option<u32>,
    fed: Instant,
    next: Instant,
    power: Power,
    power_checked: Option<Instant>,
    rumble: Rumble,
    failures: u32,
}

impl XInputSource {
    pub fn new(port: u8) -> Self {
        Self {
            port,
            packet: None,
            fed: Instant::now(),
            next: Instant::now(),
            power: Power::default(),
            power_checked: None,
            rumble: Rumble::default(),
            failures: 0,
        }
    }

    fn pace(&mut self) {
        let now = Instant::now();
        if self.next > now {
            thread::sleep(self.next - now);
        } else if now - self.next > Duration::from_millis(100) {
            self.next = now;
        }
        self.next += PERIOD;
    }
}

impl Source for XInputSource {
    fn poll(&mut self) -> Poll {
        self.pace();
        let Some((packet, pad)) = state(self.port) else {
            self.failures += 1;
            return if self.failures >= LOST_AFTER {
                Poll::Gone
            } else {
                Poll::Idle
            };
        };
        self.failures = 0;
        if self.packet == Some(packet) && self.fed.elapsed() < REPEAT {
            return Poll::Idle;
        }
        self.packet = Some(packet);
        self.fed = Instant::now();
        if self
            .power_checked
            .is_none_or(|at| at.elapsed() >= POWER_EVERY)
        {
            self.power_checked = Some(Instant::now());
            self.power = power(self.port);
        }
        Poll::Frame(Frame {
            pad,
            battery: self.power.battery,
            link: self.power.link,
        })
    }

    fn rumble(&mut self, rumble: Rumble) {
        if rumble != self.rumble && vibrate(self.port, rumble) {
            self.rumble = rumble;
        }
    }

    fn close(&mut self) {
        if self.rumble != Rumble::default() {
            vibrate(self.port, Rumble::default());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signatures_stay_inside_any_dead_zone_and_never_collide() {
        let mut seen = Vec::new();
        for k in 1..=0x7F {
            let s = signature(k);
            for v in [s.lx, s.ly, s.rx, s.ry] {
                assert!(v != 0 && v.unsigned_abs() < 1300, "{v}");
            }
            assert_eq!((s.buttons, s.lt, s.rt), (0, 0, 0));
            assert!(!seen.contains(&s));
            seen.push(s);
        }
    }

    #[test]
    fn a_released_port_cools_down_before_it_counts_as_free() {
        claim(3, Some("interface d'essai".into()));
        assert!(claimed(3) && reserved(3));
        assert_eq!(own_interfaces(), ["interface d'essai"]);
        release(3);
        assert!(!claimed(3));
        assert!(reserved(3));
        assert!(own_interfaces().is_empty());
        lock(&BOARD).cooling[3] = None;
        assert!(!reserved(3));
    }

    #[test]
    fn asking_an_empty_port_is_harmless() {
        for port in 0..PORTS as u8 {
            if state(port).is_none() {
                assert!(!vibrate(port, Rumble::default()));
                assert_eq!(power(port), Power::default());
            }
        }
    }
}
