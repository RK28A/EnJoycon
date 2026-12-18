use crate::config::{Config, LearnedDevice, Settings};
use crate::filter::{CalibrationOutcome, DriftFilter, StickView, V2};
use crate::hide::{self, Hider, Ledger, Shield};
use crate::joycon::{Buttons, Kind};
use crate::platform::{self, HidHideCli};
use crate::setup::{self, Backend, Failure, Fault, Job, Launch, Package, Step, Tool};
use crate::sim::{SimPlayer, SimStick};
use crate::vpad::{self, Driver, DriverStatus, PadState, Part, Role, VirtualPad};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const TRACE_LEN: usize = 900;
pub const MAX_PADS: usize = 4;
const STALE_AFTER: f64 = 0.3;
const SCAN_EVERY: Duration = Duration::from_millis(2000);
const DRIVER_RETRY: Duration = Duration::from_millis(3000);
const SHIELD_RETRY: Duration = Duration::from_secs(10);
const SAVE_DELAY: Duration = Duration::from_millis(1500);
const LEARN_PUBLISH: f64 = 20.0;
const TICK: Duration = Duration::from_millis(250);
const DEMO_PERIOD: Duration = Duration::from_millis(15);
const DEMO_PAUSE: f64 = 3.0;

pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn restarted_since(at: u64) -> bool {
    let now = unix_now();
    at > now || platform::uptime().is_none_or(|up| now.saturating_sub(up.as_secs()) > at)
}

fn staging_dir() -> PathBuf {
    static SERIAL: AtomicU64 = AtomicU64::new(0);
    let name = if cfg!(test) {
        format!(
            "EnJoycon-essai-{}-{}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        )
    } else {
        "EnJoycon".to_owned()
    };
    std::env::temp_dir().join(name)
}

struct Queued<'a> {
    backend: &'a dyn Backend,
    turn: &'a Mutex<()>,
}

impl Backend for Queued<'_> {
    fn download(
        &self,
        url: &str,
        dest: &Path,
        progress: &mut dyn FnMut(u64, Option<u64>),
    ) -> Result<(), Fault> {
        self.backend.download(url, dest, progress)
    }

    fn launch(&self, file: &Path, args: &str, started: &mut dyn FnMut()) -> Result<u32, Launch> {
        let _turn = lock(self.turn);
        self.backend.launch(file, args, started)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Frame {
    pub buttons: Buttons,
    pub left: Option<V2>,
    pub right: Option<V2>,
    pub battery: u8,
    pub charging: bool,
}

pub enum Poll {
    Frame(Frame),
    Idle,
    Gone,
}

pub trait Source: Send {
    fn poll(&mut self) -> Poll;
    fn set_player(&mut self, _index: usize) {}
    fn close(&mut self) {}
}

pub trait Scanner: Send {
    fn scan(&mut self, hub: &Arc<Hub>);
}

#[derive(Clone, Debug)]
pub struct DeviceInfo {
    pub kind: Kind,
    pub key: String,
    pub instance: Option<String>,
    pub wired: bool,
    pub simulated: bool,
    pub body: [u8; 3],
    pub buttons: [u8; 3],
}

#[derive(Clone, Copy, Debug)]
pub struct Sample {
    pub t: f64,
    pub raw: V2,
    pub out: V2,
}

#[derive(Clone, Debug, Default)]
pub struct StickSnapshot {
    pub view: StickView,
    pub trace: Vec<Sample>,
    pub notice: Option<(CalibrationOutcome, f64)>,
}

#[derive(Clone, Debug)]
pub struct DeviceSnapshot {
    pub uid: u64,
    pub info: DeviceInfo,
    pub buttons: Buttons,
    pub battery: u8,
    pub charging: bool,
    pub rate: f32,
    pub role: Option<Role>,
    pub pad: Option<usize>,
    pub pad_live: bool,
    pub last_seen: f64,
    pub sticks: [Option<StickSnapshot>; 2],
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub now: f64,
    pub settings: Settings,
    pub driver: DriverStatus,
    pub setup: [Job; Tool::COUNT],
    pub shield: Shield,
    pub demo: bool,
    pub supported: bool,
    pub devices: Vec<DeviceSnapshot>,
}

impl Default for Snapshot {
    fn default() -> Self {
        Self {
            now: 0.0,
            settings: Settings::default(),
            driver: DriverStatus::Missing,
            setup: [Job::Idle; Tool::COUNT],
            shield: Shield::Unavailable,
            demo: false,
            supported: false,
            devices: Vec::new(),
        }
    }
}

struct StickLive {
    view: StickView,
    trace: VecDeque<Sample>,
    notice: Option<(CalibrationOutcome, f64)>,
}

impl StickLive {
    fn new() -> Self {
        Self {
            view: StickView::default(),
            trace: VecDeque::with_capacity(TRACE_LEN),
            notice: None,
        }
    }
}

struct Live {
    buttons: Buttons,
    battery: u8,
    charging: bool,
    rate: f32,
    last_seen: f64,
    sticks: [Option<StickLive>; 2],
}

#[derive(Clone)]
struct Assignment {
    role: Role,
    index: usize,
    slot: Arc<PadSlot>,
}

enum Command {
    Calibrate(usize),
    Forget,
}

pub struct Device {
    pub uid: u64,
    pub info: DeviceInfo,
    live: Mutex<Live>,
    assignment: Mutex<Option<Assignment>>,
    commands: Mutex<Vec<Command>>,
    grab: Arc<Mutex<Option<V2>>>,
    stop: AtomicBool,
}

struct SlotInner {
    parts: [Part; 2],
    target: Option<Box<dyn VirtualPad>>,
    sent: Option<PadState>,
    failure: Option<String>,
}

pub struct PadSlot {
    inner: Mutex<SlotInner>,
}

impl PadSlot {
    fn new() -> Self {
        Self {
            inner: Mutex::new(SlotInner {
                parts: [Part::default(); 2],
                target: None,
                sent: None,
                failure: None,
            }),
        }
    }

    fn update(&self, seat: usize, part: Part) {
        let mut s = lock(&self.inner);
        s.parts[seat] = part;
        let state = PadState::combine(&s.parts);
        if s.sent == Some(state) {
            return;
        }
        s.sent = Some(state);
        if let Some(target) = s.target.as_mut() {
            if let Err(e) = target.submit(&state) {
                s.failure = Some(e);
                s.target = None;
            }
        }
    }

    fn reset(&self) {
        let mut s = lock(&self.inner);
        s.parts = [Part::default(); 2];
        s.sent = None;
    }

    fn attach(&self, target: Box<dyn VirtualPad>) {
        let mut s = lock(&self.inner);
        s.target = Some(target);
        s.sent = None;
    }

    fn plugged(&self) -> bool {
        lock(&self.inner).target.is_some()
    }

    fn take_failure(&self) -> Option<String> {
        lock(&self.inner).failure.take()
    }
}

struct State {
    settings: Settings,
    learned: BTreeMap<String, LearnedDevice>,
    ledger: Ledger,
    hidhide_installed: Option<u64>,
    devices: Vec<Arc<Device>>,
    driver: DriverStatus,
    setup: [Job; Tool::COUNT],
    shield: Shield,
    demo: bool,
    reassign: bool,
    recheck: bool,
    dirty: Option<Instant>,
}

pub struct Hub {
    epoch: Instant,
    backend: Arc<dyn Backend + Send + Sync>,
    staging: PathBuf,
    installing: Mutex<()>,
    state: Mutex<State>,
    wake: Condvar,
    settings_rev: AtomicU64,
    next_uid: AtomicU64,
    stopping: AtomicBool,
    supported: AtomicBool,
    threads: Mutex<Vec<JoinHandle<()>>>,
}

pub fn plan(devices: &[(u64, Kind)], merge: bool) -> Vec<Vec<(u64, Role)>> {
    let of = |kind: Kind| devices.iter().filter(move |d| d.1 == kind).map(|d| d.0);
    let lefts: Vec<u64> = of(Kind::JoyConL).collect();
    let rights: Vec<u64> = of(Kind::JoyConR).collect();
    let pairs = if merge {
        lefts.len().min(rights.len())
    } else {
        0
    };
    let mut groups: Vec<Vec<(u64, Role)>> = Vec::new();
    for i in 0..pairs {
        groups.push(vec![
            (lefts[i], Role::PairLeft),
            (rights[i], Role::PairRight),
        ]);
    }
    groups.extend(lefts[pairs..].iter().map(|&u| vec![(u, Role::SoloLeft)]));
    groups.extend(rights[pairs..].iter().map(|&u| vec![(u, Role::SoloRight)]));
    groups.extend(of(Kind::Pro).map(|u| vec![(u, Role::Pro)]));
    groups.sort_by_key(|g| g.iter().map(|m| m.0).min());
    groups.truncate(MAX_PADS);
    groups
}

impl Hub {
    pub fn start(config: Config, scanner: Option<Box<dyn Scanner>>) -> Arc<Hub> {
        Self::start_with(config, scanner, Arc::new(platform::System))
    }

    pub fn start_with(
        config: Config,
        scanner: Option<Box<dyn Scanner>>,
        backend: Arc<dyn Backend + Send + Sync>,
    ) -> Arc<Hub> {
        let hub = Arc::new(Hub {
            epoch: Instant::now(),
            backend,
            staging: staging_dir(),
            installing: Mutex::new(()),
            state: Mutex::new(State {
                settings: config.settings,
                learned: config.learned,
                ledger: Ledger {
                    hidden: config.hidden,
                    raised: config.cloak_raised,
                },
                hidhide_installed: config.hidhide_installed,
                devices: Vec::new(),
                driver: DriverStatus::Missing,
                setup: [Job::Idle; Tool::COUNT],
                shield: Shield::Unavailable,
                demo: false,
                reassign: false,
                recheck: false,
                dirty: None,
            }),
            wake: Condvar::new(),
            settings_rev: AtomicU64::new(1),
            next_uid: AtomicU64::new(1),
            stopping: AtomicBool::new(false),
            supported: AtomicBool::new(scanner.is_some()),
            threads: Mutex::new(Vec::new()),
        });
        let worker = hub.clone();
        let handle = thread::Builder::new()
            .name("coordinateur".into())
            .spawn(move || worker.coordinate(scanner))
            .expect("thread");
        lock(&hub.threads).push(handle);
        hub
    }

    pub fn now(&self) -> f64 {
        self.epoch.elapsed().as_secs_f64()
    }

    pub fn stopping(&self) -> bool {
        self.stopping.load(Ordering::Relaxed)
    }

    pub fn settings(&self) -> Settings {
        lock(&self.state).settings
    }

    pub fn edit_settings(&self, edit: impl FnOnce(&mut Settings)) {
        let mut st = lock(&self.state);
        let before = st.settings;
        edit(&mut st.settings);
        st.settings.filter.max_drift = st.settings.filter.max_drift.clamp(0.05, 0.6);
        if st.settings == before {
            return;
        }
        if st.settings.merge_pair != before.merge_pair {
            st.reassign = true;
        }
        if st.settings.hide_originals != before.hide_originals {
            st.recheck = true;
        }
        st.dirty.get_or_insert_with(Instant::now);
        drop(st);
        self.settings_rev.fetch_add(1, Ordering::Release);
        self.wake.notify_all();
    }

    fn device(&self, uid: u64) -> Option<Arc<Device>> {
        lock(&self.state)
            .devices
            .iter()
            .find(|d| d.uid == uid)
            .cloned()
    }

    pub fn calibrate(&self, uid: u64, stick: usize) {
        if let Some(dev) = self.device(uid) {
            lock(&dev.commands).push(Command::Calibrate(stick));
        }
    }

    pub fn forget_all(&self) {
        let mut st = lock(&self.state);
        st.learned.clear();
        st.dirty.get_or_insert_with(Instant::now);
        for dev in &st.devices {
            lock(&dev.commands).push(Command::Forget);
        }
    }

    pub fn grab(&self, uid: u64, target: Option<V2>) {
        if let Some(dev) = self.device(uid) {
            *lock(&dev.grab) = target;
        }
    }

    pub fn install(self: &Arc<Self>, tool: Tool) {
        self.install_from(tool, tool.package());
    }

    fn install_from(self: &Arc<Self>, tool: Tool, package: &'static Package) {
        let attempts = {
            let mut st = lock(&self.state);
            let job = &mut st.setup[tool.index()];
            let attempts = match *job {
                Job::Running(_) => return,
                Job::Failed { attempts, .. } => attempts,
                _ => 0,
            };
            *job = Job::Running(Step::Downloading {
                received: 0,
                total: None,
            });
            attempts
        };
        let hub = self.clone();
        let work = move || {
            let backend = Queued {
                backend: &*hub.backend,
                turn: &hub.installing,
            };
            let outcome = setup::run(package, &hub.staging, &backend, &mut |step| {
                let mut st = lock(&hub.state);
                st.setup[tool.index()] = Job::Running(step);
                if tool == Tool::HidHide && step == Step::Consent {
                    st.hidhide_installed = Some(unix_now());
                    st.dirty.get_or_insert_with(Instant::now);
                }
            });
            hub.installed(tool, outcome.map_err(|e| e.failure), attempts);
        };
        let spawned = thread::Builder::new()
            .name("installation".into())
            .spawn(work);
        if spawned.is_err() {
            self.installed(tool, Err(Failure::Blocked), attempts);
        }
    }

    fn installed(&self, tool: Tool, outcome: Result<bool, Failure>, attempts: u8) {
        let mut st = lock(&self.state);
        st.setup[tool.index()] = match outcome {
            Ok(restart) => Job::Done { restart },
            Err(failure) => Job::Failed {
                failure,
                attempts: attempts.saturating_add(1),
            },
        };
        if tool == Tool::HidHide {
            match outcome {
                Ok(_) => st.hidhide_installed = Some(unix_now()),
                Err(failure) => {
                    st.settings.hide_originals = false;
                    if failure != Failure::Stalled {
                        st.hidhide_installed = None;
                    }
                }
            }
            st.dirty.get_or_insert_with(Instant::now);
        }
        st.recheck = true;
        drop(st);
        self.settings_rev.fetch_add(1, Ordering::Release);
        self.wake.notify_all();
    }

    pub fn set_hide(self: &Arc<Self>, on: bool) {
        if !self.supported.load(Ordering::Relaxed) {
            return;
        }
        if on && lock(&self.state).shield == Shield::Absent {
            self.install(Tool::HidHide);
        }
        self.edit_settings(|s| s.hide_originals = on);
    }

    pub fn set_demo(&self, on: bool) {
        let mut st = lock(&self.state);
        if st.demo != on {
            st.demo = on;
            drop(st);
            self.wake.notify_all();
        }
    }

    pub fn snapshot(&self, into: &mut Snapshot) {
        let devices = {
            let st = lock(&self.state);
            into.settings = st.settings;
            into.driver = st.driver.clone();
            into.setup = st.setup;
            into.shield = st.shield;
            into.demo = st.demo;
            st.devices.clone()
        };
        into.now = self.now();
        into.supported = self.supported.load(Ordering::Relaxed);
        into.devices.truncate(devices.len());
        for (i, dev) in devices.iter().enumerate() {
            if into.devices.len() <= i {
                into.devices.push(DeviceSnapshot {
                    uid: dev.uid,
                    info: dev.info.clone(),
                    buttons: Buttons::default(),
                    battery: 0,
                    charging: false,
                    rate: 0.0,
                    role: None,
                    pad: None,
                    pad_live: false,
                    last_seen: 0.0,
                    sticks: [None, None],
                });
            }
            let snap = &mut into.devices[i];
            if snap.uid != dev.uid {
                snap.uid = dev.uid;
                snap.info = dev.info.clone();
            }
            let assignment = lock(&dev.assignment).clone();
            snap.role = assignment.as_ref().map(|a| a.role);
            snap.pad = assignment.as_ref().map(|a| a.index);
            snap.pad_live = assignment.as_ref().is_some_and(|a| a.slot.plugged());
            let live = lock(&dev.live);
            snap.buttons = live.buttons;
            snap.battery = live.battery;
            snap.charging = live.charging;
            snap.rate = live.rate;
            snap.last_seen = live.last_seen;
            for (dst, src) in snap.sticks.iter_mut().zip(live.sticks.iter()) {
                match src {
                    None => *dst = None,
                    Some(src) => {
                        let dst = dst.get_or_insert_with(StickSnapshot::default);
                        dst.view = src.view;
                        dst.notice = src.notice;
                        dst.trace.clear();
                        dst.trace.extend(src.trace.iter().copied());
                    }
                }
            }
        }
    }

    pub fn shutdown(&self) {
        self.stopping.store(true, Ordering::Release);
        self.wake.notify_all();
        loop {
            let Some(handle) = lock(&self.threads).pop() else {
                break;
            };
            let _ = handle.join();
        }
        self.save();
    }

    fn save(&self) {
        let config = {
            let mut st = lock(&self.state);
            st.dirty = None;
            Config {
                settings: st.settings,
                learned: st.learned.clone(),
                hidden: st.ledger.hidden.clone(),
                cloak_raised: st.ledger.raised,
                hidhide_installed: st.hidhide_installed,
            }
        };
        let _ = config.save();
    }

    pub fn spawn(self: &Arc<Self>, name: &str, work: impl FnOnce(&Arc<Hub>) + Send + 'static) {
        let hub = self.clone();
        let spawned = thread::Builder::new()
            .name(name.into())
            .spawn(move || work(&hub));
        if let Ok(handle) = spawned {
            let mut threads = lock(&self.threads);
            threads.retain(|h| !h.is_finished());
            threads.push(handle);
        }
    }

    pub fn run_device(self: &Arc<Self>, info: DeviceInfo, mut source: Box<dyn Source>) {
        self.run_device_with(info, &mut *source, Arc::new(Mutex::new(None)));
    }

    fn run_device_with(
        self: &Arc<Self>,
        info: DeviceInfo,
        source: &mut dyn Source,
        grab: Arc<Mutex<Option<V2>>>,
    ) {
        let kind = info.kind;
        let (learned, mut settings) = {
            let st = lock(&self.state);
            let learned = if info.simulated {
                LearnedDevice::default()
            } else {
                st.learned.get(&info.key).cloned().unwrap_or_default()
            };
            (learned, st.settings)
        };
        let mut rev = self.settings_rev.load(Ordering::Acquire);
        let mut filters = [
            kind.has_left_stick()
                .then(|| DriftFilter::with_learned(settings.filter, &learned.left)),
            kind.has_right_stick()
                .then(|| DriftFilter::with_learned(settings.filter, &learned.right)),
        ];
        let dev = Arc::new(Device {
            uid: self.next_uid.fetch_add(1, Ordering::Relaxed),
            info,
            live: Mutex::new(Live {
                buttons: Buttons::default(),
                battery: 0,
                charging: false,
                rate: 0.0,
                last_seen: self.now(),
                sticks: [
                    kind.has_left_stick().then(StickLive::new),
                    kind.has_right_stick().then(StickLive::new),
                ],
            }),
            assignment: Mutex::new(None),
            commands: Mutex::new(Vec::new()),
            grab,
            stop: AtomicBool::new(false),
        });
        {
            let mut st = lock(&self.state);
            st.devices.push(dev.clone());
            st.reassign = true;
        }
        self.wake.notify_all();

        let mut last_frame = self.now();
        let mut period = 1.0 / 66.0;
        let mut published = self.now();
        let mut player: Option<usize> = None;
        let mut neutral = true;

        while !self.stopping() && !dev.stop.load(Ordering::Relaxed) {
            let frame = match source.poll() {
                Poll::Frame(frame) => frame,
                Poll::Gone => break,
                Poll::Idle => {
                    if !neutral && self.now() - last_frame > STALE_AFTER {
                        if let Some(a) = lock(&dev.assignment).clone() {
                            a.slot.update(a.role.seat(), Part::default());
                        }
                        neutral = true;
                    }
                    continue;
                }
            };
            let t = self.now();
            let dt = t - last_frame;
            if dt > 0.0 && dt < 0.25 {
                period += 0.02 * (dt - period);
            }
            last_frame = t;

            let now_rev = self.settings_rev.load(Ordering::Acquire);
            if now_rev != rev {
                rev = now_rev;
                settings = self.settings();
                for f in filters.iter_mut().flatten() {
                    f.set_settings(settings.filter);
                }
            }
            let commands = std::mem::take(&mut *lock(&dev.commands));
            for command in commands {
                match command {
                    Command::Calibrate(i) => {
                        if let Some(f) = filters.get_mut(i).and_then(Option::as_mut) {
                            f.calibrate();
                        }
                    }
                    Command::Forget => {
                        for f in filters.iter_mut().flatten() {
                            f.forget();
                        }
                    }
                }
            }

            let raws = [frame.left, frame.right];
            let mut outs = [V2::ZERO; 2];
            let mut outcomes = [None; 2];
            for i in 0..2 {
                if let (Some(f), Some(raw)) = (filters[i].as_mut(), raws[i]) {
                    outs[i] = f.process(raw, t);
                    outcomes[i] = f.take_calibration_outcome();
                }
            }

            let assignment = lock(&dev.assignment).clone();
            if let Some(a) = &assignment {
                let part = vpad::map(
                    a.role,
                    frame.buttons,
                    outs[0],
                    outs[1],
                    settings.nintendo_layout,
                );
                a.slot.update(a.role.seat(), part);
                neutral = false;
                if player != Some(a.index) {
                    player = Some(a.index);
                    source.set_player(a.index);
                }
            }

            {
                let mut live = lock(&dev.live);
                live.buttons = frame.buttons;
                live.battery = frame.battery;
                live.charging = frame.charging;
                live.rate = (1.0 / period) as f32;
                live.last_seen = t;
                for i in 0..2 {
                    let (Some(f), Some(stick)) = (filters[i].as_ref(), live.sticks[i].as_mut())
                    else {
                        continue;
                    };
                    let view = f.view();
                    if stick.trace.len() >= TRACE_LEN {
                        stick.trace.pop_front();
                    }
                    stick.trace.push_back(Sample {
                        t,
                        raw: view.raw,
                        out: view.out,
                    });
                    stick.view = view;
                    if let Some(outcome) = outcomes[i] {
                        stick.notice = Some((outcome, t));
                    }
                }
            }

            if t - published > LEARN_PUBLISH || outcomes.iter().any(Option::is_some) {
                published = t;
                self.publish(&dev, &filters);
            }
        }

        if let Some(a) = lock(&dev.assignment).take() {
            a.slot.update(a.role.seat(), Part::default());
        }
        source.close();
        self.publish(&dev, &filters);
        {
            let mut st = lock(&self.state);
            st.devices.retain(|d| d.uid != dev.uid);
            st.reassign = true;
        }
        self.wake.notify_all();
    }

    fn publish(&self, dev: &Device, filters: &[Option<DriftFilter>; 2]) {
        if dev.info.simulated {
            return;
        }
        let learned = LearnedDevice {
            left: filters[0]
                .as_ref()
                .map(DriftFilter::learned)
                .unwrap_or_default(),
            right: filters[1]
                .as_ref()
                .map(DriftFilter::learned)
                .unwrap_or_default(),
        };
        let mut st = lock(&self.state);
        if st.learned.get(&dev.info.key) != Some(&learned) {
            st.learned.insert(dev.info.key.clone(), learned);
            st.dirty.get_or_insert_with(Instant::now);
        }
    }

    fn coordinate(self: Arc<Self>, mut scanner: Option<Box<dyn Scanner>>) {
        let mut driver = Driver::new();
        let mut hider: Option<Hider<HidHideCli>> = None;
        let mut shield = Shield::Unavailable;
        let mut shield_checked: Option<Instant> = None;
        let mut scanned: Option<Instant> = None;
        let mut driver_checked = Instant::now();
        let mut demo_running = false;
        lock(&self.state).driver = driver.status();

        loop {
            {
                let st = lock(&self.state);
                let idle = !st.reassign && !st.recheck && st.demo == demo_running;
                if idle && !self.stopping() {
                    let _ = self.wake.wait_timeout(st, TICK);
                }
            }
            if self.stopping() {
                break;
            }
            let recheck = std::mem::take(&mut lock(&self.state).recheck);

            if driver.status() != DriverStatus::Ready
                && (recheck || driver_checked.elapsed() >= DRIVER_RETRY)
            {
                driver_checked = Instant::now();
                driver.refresh();
                if driver.status() == DriverStatus::Ready {
                    lock(&self.state).reassign = true;
                }
            }

            if let Some(scanner) = scanner.as_mut() {
                if scanned.is_none_or(|at| at.elapsed() >= SCAN_EVERY) {
                    scanned = Some(Instant::now());
                    scanner.scan(&self);
                }
            }

            let (devices, settings, wants_demo, mut reassign, dirty) = {
                let mut st = lock(&self.state);
                let reassign = std::mem::take(&mut st.reassign);
                (st.devices.clone(), st.settings, st.demo, reassign, st.dirty)
            };

            let changed = reassign;
            let real = devices.iter().any(|d| !d.info.simulated);
            if wants_demo && real {
                lock(&self.state).demo = false;
            }
            let demo = wants_demo && !real;
            if demo != demo_running {
                demo_running = demo;
                if demo {
                    self.start_demo();
                } else {
                    for d in devices.iter().filter(|d| d.info.simulated) {
                        d.stop.store(true, Ordering::Relaxed);
                    }
                }
            }

            for dev in &devices {
                let failure = lock(&dev.assignment)
                    .as_ref()
                    .and_then(|a| a.slot.take_failure());
                if let Some(reason) = failure {
                    driver.invalidate(reason);
                    driver_checked = Instant::now();
                    reassign = true;
                }
            }

            if reassign {
                self.assign(&devices, settings.merge_pair, &mut driver);
            }
            {
                let mut st = lock(&self.state);
                st.driver = driver.status();
            }
            let patience = match shield {
                Shield::Silent | Shield::Denied | Shield::Inverted => SHIELD_RETRY,
                _ => DRIVER_RETRY,
            };
            if recheck || changed || shield_checked.is_none_or(|at| at.elapsed() >= patience) {
                shield_checked = Some(Instant::now());
                shield = self.shield(&mut hider, &devices);
            }
            if dirty.is_some_and(|since| since.elapsed() >= SAVE_DELAY) {
                self.save();
            }
        }

        let devices = lock(&self.state).devices.clone();
        for dev in &devices {
            dev.stop.store(true, Ordering::Relaxed);
        }
        if let Some(hider) = hider.as_mut() {
            let mut ledger = lock(&self.state).ledger.clone();
            hider.release(&mut ledger);
            lock(&self.state).ledger = ledger;
        }
    }

    fn shield(&self, hider: &mut Option<Hider<HidHideCli>>, devices: &[Arc<Device>]) -> Shield {
        if !self.supported.load(Ordering::Relaxed) {
            return Shield::Unavailable;
        }
        let (enabled, mut ledger, installed) = {
            let st = lock(&self.state);
            if matches!(st.setup[Tool::HidHide.index()], Job::Running(_)) {
                return st.shield;
            }
            (
                st.settings.hide_originals,
                st.ledger.clone(),
                st.hidhide_installed,
            )
        };
        let before = ledger.clone();
        let cli = platform::hidhide_cli();
        let due = installed.is_some_and(|at| !restarted_since(at));
        let pending = if cli.is_some() && !due {
            None
        } else {
            installed
        };
        let present: Vec<String> = devices
            .iter()
            .filter(|d| !d.info.simulated)
            .filter_map(|d| d.info.instance.clone())
            .collect();
        let shield = hide::guard(
            hider,
            cli.map(|path| move || Hider::new(HidHideCli(path), platform::executable())),
            enabled,
            due,
            &mut ledger,
            &present,
        );

        let mut st = lock(&self.state);
        st.shield = shield;
        if ledger != before {
            st.ledger = ledger;
            st.dirty.get_or_insert_with(Instant::now);
        }
        if pending != installed {
            st.hidhide_installed = pending;
            st.dirty.get_or_insert_with(Instant::now);
        }
        let installing = matches!(
            st.setup[Tool::HidHide.index()],
            Job::Running(_) | Job::Done { .. }
        );
        if shield == Shield::Absent && st.settings.hide_originals && !installing {
            st.settings.hide_originals = false;
            st.dirty.get_or_insert_with(Instant::now);
            drop(st);
            self.settings_rev.fetch_add(1, Ordering::Release);
        }
        shield
    }

    fn assign(&self, devices: &[Arc<Device>], merge: bool, driver: &mut Driver) {
        let mut old: HashMap<u64, Arc<PadSlot>> = HashMap::new();
        for dev in devices {
            if let Some(a) = lock(&dev.assignment).as_ref() {
                old.insert(dev.uid, a.slot.clone());
            }
        }
        let by_uid = |uid: u64| devices.iter().find(|d| d.uid == uid);
        let mut taken: Vec<Arc<PadSlot>> = Vec::new();
        let mut assigned: Vec<u64> = Vec::new();

        for simulated in [false, true] {
            let list: Vec<(u64, Kind)> = devices
                .iter()
                .filter(|d| d.info.simulated == simulated)
                .map(|d| (d.uid, d.info.kind))
                .collect();
            for (index, group) in plan(&list, merge || simulated).into_iter().enumerate() {
                let reused = group
                    .iter()
                    .filter_map(|(uid, _)| old.get(uid))
                    .find(|slot| !taken.iter().any(|t| Arc::ptr_eq(t, slot)))
                    .cloned();
                let slot = reused.unwrap_or_else(|| Arc::new(PadSlot::new()));
                taken.push(slot.clone());
                let unchanged = group.iter().all(|(uid, role)| {
                    by_uid(*uid).is_some_and(|d| {
                        lock(&d.assignment)
                            .as_ref()
                            .is_some_and(|a| a.role == *role && Arc::ptr_eq(&a.slot, &slot))
                    })
                });
                if !unchanged {
                    slot.reset();
                }
                if !simulated && !slot.plugged() && driver.status() == DriverStatus::Ready {
                    match driver.plug() {
                        Ok(target) => slot.attach(target),
                        Err(reason) => driver.invalidate(reason),
                    }
                }
                for (uid, role) in group {
                    if let Some(dev) = by_uid(uid) {
                        *lock(&dev.assignment) = Some(Assignment {
                            role,
                            index,
                            slot: slot.clone(),
                        });
                        assigned.push(uid);
                    }
                }
            }
        }
        for dev in devices {
            if !assigned.contains(&dev.uid) {
                *lock(&dev.assignment) = None;
            }
        }
    }

    fn start_demo(self: &Arc<Self>) {
        for kind in [Kind::JoyConL, Kind::JoyConR] {
            self.spawn("demo", move |hub| {
                let grab = Arc::new(Mutex::new(None));
                let mut source = DemoSource::new(kind, grab.clone());
                let info = DeviceInfo {
                    kind,
                    key: String::new(),
                    instance: None,
                    wired: false,
                    simulated: true,
                    body: kind.default_body(),
                    buttons: [0x1E, 0x1E, 0x1E],
                };
                hub.run_device_with(info, &mut source, grab);
            });
        }
    }
}

struct DemoSource {
    kind: Kind,
    stick: SimStick,
    player: SimPlayer,
    grab: Arc<Mutex<Option<V2>>>,
    grabbed: bool,
    t: f64,
    next: Instant,
}

impl DemoSource {
    fn new(kind: Kind, grab: Arc<Mutex<Option<V2>>>) -> Self {
        let left = kind == Kind::JoyConL;
        let mut stick = SimStick::new(if left { 11 } else { 23 });
        if left {
            stick.drift = V2::new(-0.13, 0.05);
            stick.noise = 0.0012;
        } else {
            stick.drift = V2::new(0.06, -0.17);
            stick.noise = 0.006;
            stick.wander = 0.002;
        }
        let mut player = SimPlayer::new(if left { 5 } else { 9 });
        if !left {
            player.pause(2.1);
        }
        Self {
            kind,
            stick,
            player,
            grab,
            grabbed: false,
            t: 0.0,
            next: Instant::now(),
        }
    }
}

impl Source for DemoSource {
    fn poll(&mut self) -> Poll {
        let now = Instant::now();
        if self.next > now {
            thread::sleep(self.next - now);
        } else if now - self.next > Duration::from_millis(200) {
            self.next = now;
        }
        self.next += DEMO_PERIOD;
        let dt = DEMO_PERIOD.as_secs_f32();
        self.t += dt as f64;

        match *lock(&self.grab) {
            Some(target) => {
                self.stick.hold(target, 70.0);
                self.grabbed = true;
            }
            None if self.grabbed => {
                self.grabbed = false;
                self.stick.let_go();
                self.player.pause(self.t + DEMO_PAUSE);
            }
            None => self.player.drive(&mut self.stick, self.t, dt),
        }
        let raw = self.stick.step(dt);
        let left = self.kind == Kind::JoyConL;
        Poll::Frame(Frame {
            buttons: Buttons::default(),
            left: left.then_some(raw),
            right: (!left).then_some(raw),
            battery: 4,
            charging: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filter::StickState;
    use std::sync::atomic::AtomicU32;
    use std::sync::mpsc;

    #[derive(Default)]
    struct Tampered {
        launches: AtomicU32,
    }

    impl Backend for Tampered {
        fn download(
            &self,
            _url: &str,
            dest: &Path,
            progress: &mut dyn FnMut(u64, Option<u64>),
        ) -> Result<(), Fault> {
            std::fs::write(dest, b"pas le bon fichier")
                .map_err(|e| Fault::Storage(e.to_string()))?;
            progress(18, Some(18));
            Ok(())
        }

        fn launch(
            &self,
            _file: &Path,
            _args: &str,
            _started: &mut dyn FnMut(),
        ) -> Result<u32, Launch> {
            self.launches.fetch_add(1, Ordering::Relaxed);
            Ok(0)
        }
    }

    fn settled(hub: &Hub, tool: Tool) -> Job {
        let mut snap = Snapshot::default();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            hub.snapshot(&mut snap);
            let job = snap.setup[tool.index()];
            if !matches!(job, Job::Running(_)) || Instant::now() > deadline {
                return job;
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn a_download_that_does_not_match_its_pin_is_never_launched() {
        let backend = Arc::new(Tampered::default());
        let hub = Hub::start_with(Config::default(), None, backend.clone());
        for attempts in 1..=2 {
            hub.install(Tool::ViGEmBus);
            assert_eq!(
                settled(&hub, Tool::ViGEmBus),
                Job::Failed {
                    failure: Failure::Integrity,
                    attempts
                }
            );
        }
        hub.edit_settings(|s| s.hide_originals = true);
        hub.install(Tool::HidHide);
        assert_eq!(
            settled(&hub, Tool::HidHide),
            Job::Failed {
                failure: Failure::Integrity,
                attempts: 1
            }
        );
        assert!(!hub.settings().hide_originals);
        assert_eq!(backend.launches.load(Ordering::Relaxed), 0);
        assert!(!hub.staging.join(Tool::ViGEmBus.package().file).exists());

        hub.set_hide(true);
        assert!(!hub.settings().hide_originals);
        let mut snap = Snapshot::default();
        hub.snapshot(&mut snap);
        assert_eq!(snap.shield, Shield::Unavailable);
        hub.shutdown();
        let _ = std::fs::remove_dir_all(&hub.staging);
    }

    const ABC: &str = "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD";

    static FIRST: Package = Package {
        file: "premier.exe",
        url: "https://exemple.invalid/premier.exe",
        page: "https://exemple.invalid/",
        sha256: ABC,
        args: "",
    };

    static SECOND: Package = Package {
        file: "second.exe",
        url: "https://exemple.invalid/second.exe",
        page: "https://exemple.invalid/",
        sha256: ABC,
        args: "",
    };

    struct Scripted {
        exits: Mutex<mpsc::Receiver<Result<u32, Launch>>>,
        busy: AtomicU32,
        overlapped: AtomicBool,
    }

    impl Scripted {
        fn new() -> (Arc<Self>, mpsc::Sender<Result<u32, Launch>>) {
            let (script, exits) = mpsc::channel();
            let backend = Scripted {
                exits: Mutex::new(exits),
                busy: AtomicU32::new(0),
                overlapped: AtomicBool::new(false),
            };
            (Arc::new(backend), script)
        }
    }

    impl Backend for Scripted {
        fn download(
            &self,
            _url: &str,
            dest: &Path,
            progress: &mut dyn FnMut(u64, Option<u64>),
        ) -> Result<(), Fault> {
            std::fs::write(dest, b"abc").map_err(|e| Fault::Storage(e.to_string()))?;
            progress(3, Some(3));
            Ok(())
        }

        fn launch(
            &self,
            _file: &Path,
            _args: &str,
            started: &mut dyn FnMut(),
        ) -> Result<u32, Launch> {
            if self.busy.fetch_add(1, Ordering::SeqCst) > 0 {
                self.overlapped.store(true, Ordering::SeqCst);
            }
            let exit = lock(&self.exits)
                .recv_timeout(Duration::from_secs(5))
                .unwrap_or(Err(Launch::Failed("scénario épuisé".into())));
            if matches!(exit, Ok(_) | Err(Launch::Stalled)) {
                started();
                thread::sleep(Duration::from_millis(60));
            }
            self.busy.fetch_sub(1, Ordering::SeqCst);
            exit
        }
    }

    fn reaches(hub: &Hub, tool: Tool, step: Step) -> bool {
        let mut snap = Snapshot::default();
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            hub.snapshot(&mut snap);
            if snap.setup[tool.index()] == Job::Running(step) {
                return true;
            }
            thread::sleep(Duration::from_millis(5));
        }
        false
    }

    fn marker(hub: &Hub) -> Option<u64> {
        lock(&hub.state).hidhide_installed
    }

    #[test]
    fn the_restart_is_owed_from_the_moment_windows_is_asked() {
        let (backend, script) = Scripted::new();
        let hub = Hub::start_with(Config::default(), None, backend);
        let begin = |hub: &Arc<Hub>| {
            hub.edit_settings(|s| s.hide_originals = true);
            hub.install_from(Tool::HidHide, &FIRST);
            assert!(reaches(hub, Tool::HidHide, Step::Consent));
        };

        begin(&hub);
        assert!(marker(&hub).is_some());
        script.send(Err(Launch::Refused)).unwrap();
        assert_eq!(
            settled(&hub, Tool::HidHide),
            Job::Failed {
                failure: Failure::Refused,
                attempts: 1
            }
        );
        assert_eq!(marker(&hub), None);
        assert!(!hub.settings().hide_originals);

        begin(&hub);
        script.send(Ok(1603)).unwrap();
        assert_eq!(
            settled(&hub, Tool::HidHide),
            Job::Failed {
                failure: Failure::Installer(1603),
                attempts: 2
            }
        );
        assert_eq!(marker(&hub), None);

        begin(&hub);
        script.send(Err(Launch::Stalled)).unwrap();
        assert_eq!(
            settled(&hub, Tool::HidHide),
            Job::Failed {
                failure: Failure::Stalled,
                attempts: 3
            }
        );
        assert!(marker(&hub).is_some());
        assert!(!hub.settings().hide_originals);

        begin(&hub);
        script.send(Ok(0)).unwrap();
        assert_eq!(settled(&hub, Tool::HidHide), Job::Done { restart: false });
        assert!(marker(&hub).is_some());
        assert!(hub.settings().hide_originals);
        hub.shutdown();
        let _ = std::fs::remove_dir_all(&hub.staging);
    }

    #[test]
    fn two_installers_never_run_side_by_side() {
        let (backend, script) = Scripted::new();
        let hub = Hub::start_with(Config::default(), None, backend.clone());
        script.send(Ok(0)).unwrap();
        script.send(Ok(3010)).unwrap();
        hub.install_from(Tool::ViGEmBus, &FIRST);
        hub.install_from(Tool::HidHide, &SECOND);
        let jobs = [settled(&hub, Tool::ViGEmBus), settled(&hub, Tool::HidHide)];
        assert!(jobs.contains(&Job::Done { restart: false }), "{jobs:?}");
        assert!(jobs.contains(&Job::Done { restart: true }), "{jobs:?}");
        assert!(!backend.overlapped.load(Ordering::SeqCst));
        hub.shutdown();
        let _ = std::fs::remove_dir_all(&hub.staging);
    }

    #[test]
    fn pairs_joycons_and_keeps_leftovers_solo() {
        let devices = [
            (1, Kind::JoyConR),
            (2, Kind::JoyConL),
            (3, Kind::Pro),
            (4, Kind::JoyConL),
        ];
        let merged = plan(&devices, true);
        assert_eq!(
            merged,
            vec![
                vec![(2, Role::PairLeft), (1, Role::PairRight)],
                vec![(3, Role::Pro)],
                vec![(4, Role::SoloLeft)],
            ]
        );
        let split = plan(&devices, false);
        assert_eq!(
            split,
            vec![
                vec![(1, Role::SoloRight)],
                vec![(2, Role::SoloLeft)],
                vec![(3, Role::Pro)],
                vec![(4, Role::SoloLeft)],
            ]
        );
        let many: Vec<(u64, Kind)> = (1..=6).map(|u| (u, Kind::Pro)).collect();
        assert_eq!(plan(&many, true).len(), MAX_PADS);
    }

    #[test]
    fn demo_pair_runs_through_the_whole_pipeline() {
        let hub = Hub::start(Config::default(), None);
        hub.set_demo(true);
        let mut snap = Snapshot::default();
        let deadline = Instant::now() + Duration::from_secs(8);
        let mut released = [false; 2];
        while Instant::now() < deadline && !(released[0] && released[1]) {
            thread::sleep(Duration::from_millis(50));
            hub.snapshot(&mut snap);
            for dev in &snap.devices {
                for (i, stick) in dev.sticks.iter().enumerate() {
                    if let Some(stick) = stick {
                        if stick.view.state == StickState::Released
                            && stick.view.center.len() > 0.05
                        {
                            released[i] = true;
                        }
                    }
                }
            }
        }
        assert!(snap.demo);
        assert_eq!(snap.devices.len(), 2);
        assert!(
            released[0] && released[1],
            "les deux sticks doivent apprendre leur repos"
        );
        for dev in &snap.devices {
            assert!(dev.info.simulated);
            assert!(!dev.pad_live);
            assert!(dev.rate > 40.0 && dev.rate < 90.0, "cadence {}", dev.rate);
            assert!(matches!(dev.role, Some(Role::PairLeft | Role::PairRight)));
        }

        let left = snap
            .devices
            .iter()
            .find(|d| d.info.kind == Kind::JoyConL)
            .unwrap()
            .uid;
        hub.grab(left, Some(V2::new(0.8, 0.0)));
        thread::sleep(Duration::from_millis(400));
        hub.snapshot(&mut snap);
        let stick = snap.devices.iter().find(|d| d.uid == left).unwrap().sticks[0]
            .as_ref()
            .unwrap();
        assert_eq!(stick.view.state, StickState::Active);
        assert!(stick.view.out.x > 0.6, "sortie {:?}", stick.view.out);
        hub.grab(left, None);
        thread::sleep(Duration::from_millis(500));
        hub.snapshot(&mut snap);
        let stick = snap.devices.iter().find(|d| d.uid == left).unwrap().sticks[0]
            .as_ref()
            .unwrap();
        assert_eq!(stick.view.state, StickState::Released);
        assert_eq!(stick.view.out, V2::ZERO);

        hub.set_demo(false);
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline && !snap.devices.is_empty() {
            thread::sleep(Duration::from_millis(50));
            hub.snapshot(&mut snap);
        }
        assert!(snap.devices.is_empty());
        hub.shutdown();
    }
}
