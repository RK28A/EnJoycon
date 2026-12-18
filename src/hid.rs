use crate::hub::{lock, DeviceInfo, Frame, Hub, Poll, Scanner, Source};
use crate::joycon::{self, Calibration, Kind};
use crate::platform;
use hidapi::{BusType, HidApi, HidDevice};
use std::collections::HashMap;
use std::ffi::CString;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const READ_TIMEOUT_MS: i32 = 100;
const REPLY_TIMEOUT: Duration = Duration::from_millis(300);
const ATTEMPTS: usize = 3;
const SILENCE_NUDGE: Duration = Duration::from_millis(1500);
const SILENCE_LIMIT: Duration = Duration::from_secs(8);
const RETRY_CLOSED: Duration = Duration::from_secs(2);
const RETRY_FAILED: Duration = Duration::from_secs(5);
const USB_REPORT_LEN: usize = 64;
const PLAYER_LIGHTS: [u8; 4] = [0x01, 0x03, 0x07, 0x0F];

enum Session {
    Active,
    Until(Instant),
}

pub struct HidScanner {
    api: Option<HidApi>,
    sessions: Arc<Mutex<HashMap<CString, Session>>>,
}

impl HidScanner {
    pub fn new() -> Self {
        Self {
            api: None,
            sessions: Arc::new(Mutex::new(HashMap::new())),
        }
    }
}

impl Scanner for HidScanner {
    fn scan(&mut self, hub: &Arc<Hub>) {
        if self.api.is_none() {
            self.api = HidApi::new().ok();
        }
        let Some(api) = self.api.as_mut() else {
            return;
        };
        if api.reset_devices().is_err() || api.add_devices(joycon::VENDOR_NINTENDO, 0).is_err() {
            return;
        }
        let found: Vec<(CString, Kind, bool, Option<String>)> = api
            .device_list()
            .filter_map(|info| {
                let kind = Kind::from_product(info.product_id())?;
                Some((
                    info.path().to_owned(),
                    kind,
                    matches!(info.bus_type(), BusType::Usb),
                    info.serial_number().map(str::to_owned),
                ))
            })
            .collect();

        let now = Instant::now();
        lock(&self.sessions).retain(|path, session| match session {
            Session::Active => true,
            Session::Until(at) => *at > now && found.iter().any(|f| &f.0 == path),
        });

        for (path, kind, wired, serial) in found {
            {
                let mut sessions = lock(&self.sessions);
                if sessions.contains_key(&path) {
                    continue;
                }
                sessions.insert(path.clone(), Session::Active);
            }
            let sessions = self.sessions.clone();
            match api.open_path(&path) {
                Err(_) => {
                    lock(&sessions).insert(path, Session::Until(now + RETRY_FAILED));
                }
                Ok(dev) => hub.spawn("manette", move |hub| {
                    let instance = path.to_str().ok().and_then(platform::instance_id);
                    let wait = match HidSource::connect(dev, kind, wired, serial, instance) {
                        Some((info, source)) => {
                            hub.run_device(info, Box::new(source));
                            RETRY_CLOSED
                        }
                        None => RETRY_FAILED,
                    };
                    lock(&sessions).insert(path, Session::Until(Instant::now() + wait));
                }),
            }
        }
    }
}

pub struct HidSource {
    dev: HidDevice,
    kind: Kind,
    wired: bool,
    cal: Calibration,
    counter: u8,
    buf: [u8; 512],
    last_frame: Instant,
    nudged: Instant,
}

impl HidSource {
    fn connect(
        dev: HidDevice,
        kind: Kind,
        wired: bool,
        serial: Option<String>,
        instance: Option<String>,
    ) -> Option<(DeviceInfo, Self)> {
        let mut source = Self {
            dev,
            kind,
            wired,
            cal: Calibration::FALLBACK,
            counter: 0,
            buf: [0; 512],
            last_frame: Instant::now(),
            nudged: Instant::now(),
        };
        if wired {
            for step in [0x02, 0x03, 0x02] {
                source.usb_command(step, true);
            }
            source.usb_command(0x04, false);
        }

        let identity = source.exchange(joycon::SUB_DEVICE_INFO, &[], |report| {
            joycon::subcommand_reply(report, joycon::SUB_DEVICE_INFO)
                .filter(|d| d.len() >= 10)
                .map(|d| {
                    d[4..10]
                        .iter()
                        .map(|b| format!("{b:02x}"))
                        .collect::<String>()
                })
        });
        let colors = source.spi(joycon::SPI_COLORS, 6);
        let factory = source.spi(joycon::SPI_FACTORY_STICKS, 18);
        let user = source.spi(joycon::SPI_USER_STICKS, 22);
        if identity.is_none() && colors.is_none() && factory.is_none() {
            return None;
        }
        source.cal = Calibration::from_spi(factory.as_deref(), user.as_deref());
        source.exchange(joycon::SUB_INPUT_MODE, &[joycon::MODE_FULL], |report| {
            joycon::subcommand_reply(report, joycon::SUB_INPUT_MODE).map(|_| ())
        });
        source.last_frame = Instant::now();

        let key = identity
            .or(serial.filter(|s| !s.trim().is_empty() && s.chars().any(|c| c != '0')))
            .unwrap_or_else(|| format!("{kind:?}"));
        let info = DeviceInfo {
            kind,
            key,
            instance,
            wired,
            simulated: false,
            body: joycon::body_color(colors.as_deref(), kind),
            buttons: colors
                .as_deref()
                .filter(|c| c.len() >= 6)
                .map_or([0x1E, 0x1E, 0x1E], |c| [c[3], c[4], c[5]]),
        };
        Some((info, source))
    }

    fn write(&mut self, report: &[u8]) -> bool {
        if self.wired {
            let mut padded = [0u8; USB_REPORT_LEN];
            let n = report.len().min(USB_REPORT_LEN);
            padded[..n].copy_from_slice(&report[..n]);
            self.dev.write(&padded).is_ok()
        } else {
            self.dev.write(report).is_ok()
        }
    }

    fn send(&mut self, id: u8, args: &[u8]) -> bool {
        let report = joycon::subcommand(self.counter, id, args);
        self.counter = self.counter.wrapping_add(1) & 0x0F;
        self.write(&report)
    }

    fn await_report<T>(&mut self, parse: impl Fn(&[u8]) -> Option<T>) -> Option<T> {
        let deadline = Instant::now() + REPLY_TIMEOUT;
        while Instant::now() < deadline {
            match self.dev.read_timeout(&mut self.buf, 40) {
                Ok(0) => {}
                Ok(n) => {
                    if let Some(value) = parse(&self.buf[..n]) {
                        return Some(value);
                    }
                }
                Err(_) => return None,
            }
        }
        None
    }

    fn exchange<T>(
        &mut self,
        id: u8,
        args: &[u8],
        parse: impl Fn(&[u8]) -> Option<T>,
    ) -> Option<T> {
        for _ in 0..ATTEMPTS {
            if !self.send(id, args) {
                return None;
            }
            if let Some(value) = self.await_report(&parse) {
                return Some(value);
            }
        }
        None
    }

    fn spi(&mut self, address: u32, len: u8) -> Option<Vec<u8>> {
        self.exchange(
            joycon::SUB_SPI_READ,
            &joycon::spi_read_args(address, len),
            |report| joycon::spi_reply(report, address, len).map(<[u8]>::to_vec),
        )
    }

    fn usb_command(&mut self, command: u8, wait: bool) {
        let mut report = [0u8; USB_REPORT_LEN];
        report[0] = 0x80;
        report[1] = command;
        if self.dev.write(&report).is_ok() && wait {
            self.await_report(|r| (r.len() >= 2 && r[0] == 0x81 && r[1] == command).then_some(()));
        }
    }
}

impl Source for HidSource {
    fn poll(&mut self) -> Poll {
        let n = match self.dev.read_timeout(&mut self.buf, READ_TIMEOUT_MS) {
            Ok(n) => n,
            Err(_) => return Poll::Gone,
        };
        if let Some(input) = joycon::parse_input(&self.buf[..n]) {
            self.last_frame = Instant::now();
            return Poll::Frame(Frame {
                buttons: input.buttons,
                left: self
                    .kind
                    .has_left_stick()
                    .then(|| self.cal.left.normalize(input.left)),
                right: self
                    .kind
                    .has_right_stick()
                    .then(|| self.cal.right.normalize(input.right)),
                battery: input.battery,
                charging: input.charging,
            });
        }
        let silent = self.last_frame.elapsed();
        if silent > SILENCE_LIMIT {
            return Poll::Gone;
        }
        if silent > SILENCE_NUDGE && self.nudged.elapsed() > SILENCE_NUDGE {
            self.nudged = Instant::now();
            if !self.send(joycon::SUB_INPUT_MODE, &[joycon::MODE_FULL]) {
                return Poll::Gone;
            }
        }
        Poll::Idle
    }

    fn set_player(&mut self, index: usize) {
        self.send(
            joycon::SUB_PLAYER_LIGHTS,
            &[PLAYER_LIGHTS[index.min(PLAYER_LIGHTS.len() - 1)]],
        );
    }

    fn close(&mut self) {
        self.send(joycon::SUB_INPUT_MODE, &[joycon::MODE_SIMPLE]);
        if self.wired {
            self.usb_command(0x05, false);
        }
    }
}
