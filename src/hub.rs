use crate::config::{Config, LearnedDevice, Settings};
use crate::filter::{CalibrationOutcome, DriftFilter, StickView, V2};
use crate::hide::{self, Hider, Ledger, Shield};
use crate::platform::{self, HidHideCli};
use crate::setup::{self, Backend, Failure, Fault, Job, Launch, Package, Step, Tool};
use crate::sim::{SimPlayer, SimStick};
use crate::vpad::{xb, Driver, DriverStatus, PadState, PlugError, Rumble, VirtualPad};
use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const TRACE_LEN: usize = 1600;
pub const MAX_PADS: usize = 2;
const STALE_AFTER: f64 = 0.3;
const SCAN_EVERY: Duration = Duration::from_millis(1000);
const DRIVER_RETRY: Duration = Duration::from_millis(3000);
const ROOM_RETRY: Duration = Duration::from_secs(20);
const SHIELD_RETRY: Duration = Duration::from_secs(10);
const SAVE_DELAY: Duration = Duration::from_millis(1500);
const LEARN_PUBLISH: f64 = 20.0;
const TICK: Duration = Duration::from_millis(250);
const DEMO_PERIOD: Duration = Duration::from_millis(8);
const DEMO_PAUSE: f64 = 3.0;
const DEMO_BEAT: f64 = 1.1;
const PROBE_SETTLE: Duration = Duration::from_millis(1500);
const PROBE_RETRY: Duration = Duration::from_secs(20);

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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Link {
    #[default]
    Unknown,
    Wired,
    Wireless,
}

#[derive(Clone, Copy, Debug)]
pub struct Frame {
    pub pad: PadState,
    pub battery: Option<u8>,
    pub link: Link,
}

pub enum Poll {
    Frame(Frame),
    Idle,
    Gone,
}

pub trait Source: Send {
    fn poll(&mut self) -> Poll;
    fn rumble(&mut self, _rumble: Rumble) {}
    fn close(&mut self) {}
}

pub trait Scanner: Send {
    fn scan(&mut self, hub: &Arc<Hub>);
}

#[derive(Clone, Debug)]
pub struct DeviceInfo {
    pub key: String,
    pub port: u8,
    pub simulated: bool,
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
    pub pad: PadState,
    pub battery: Option<u8>,
    pub link: Link,
    pub rate: f32,
    pub index: Option<usize>,
    pub pad_live: bool,
    pub last_seen: f64,
    pub sticks: [StickSnapshot; 2],
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sight {
    #[default]
    Unknown,
    Clear,
    Leaking,
    Shifted,
    Blind,
}

pub fn judge(seen: u8, pads: usize) -> Sight {
    let visible = (seen & 0x0F).count_ones() as usize;
    let wanted = (1u8 << pads.min(4)) - 1;
    if visible > pads {
        Sight::Leaking
    } else if visible < pads {
        Sight::Blind
    } else if seen & 0x0F == wanted {
        Sight::Clear
    } else {
        Sight::Shifted
    }
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub now: f64,
    pub settings: Settings,
    pub driver: DriverStatus,
    pub setup: [Job; Tool::COUNT],
    pub shield: Shield,
    pub sight: Sight,
    pub demo: bool,
    pub crowded: bool,
    pub cramped: bool,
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
            sight: Sight::Unknown,
            demo: false,
            crowded: false,
            cramped: false,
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
    pad: PadState,
    battery: Option<u8>,
    link: Link,
    rate: f32,
    last_seen: f64,
    sticks: [StickLive; 2],
}

#[derive(Clone)]
struct Assignment {
    index: usize,
    slot: Arc<PadSlot>,
}

type Grab = Arc<Mutex<Option<(usize, V2)>>>;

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
    grab: Grab,
    stop: AtomicBool,
}

struct SlotInner {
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
                target: None,
                sent: None,
                failure: None,
            }),
        }
    }

    fn submit(&self, state: PadState) {
        let mut s = lock(&self.inner);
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

    fn rumble(&self) -> Rumble {
        lock(&self.inner)
            .target
            .as_ref()
            .map_or(Rumble::default(), |target| target.rumble())
    }

    fn seat(&self, player: usize) {
        if let Some(target) = lock(&self.inner).target.as_mut() {
            target.seat(player);
        }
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
    sight: Sight,
    sight_epoch: u64,
    probing: bool,
    demo: bool,
    crowded: bool,
    cramped: bool,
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
                sight: Sight::Unknown,
                sight_epoch: 0,
                probing: false,
                demo: false,
                crowded: false,
                cramped: false,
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

    pub fn grab(&self, uid: u64, target: Option<(usize, V2)>) {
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
                Err(Failure::Stalled) => {}
                Err(_) => st.hidhide_installed = None,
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
            into.sight = st.sight;
            into.demo = st.demo;
            into.crowded = st.crowded;
            into.cramped = st.cramped;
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
                    pad: PadState::default(),
                    battery: None,
                    link: Link::Unknown,
                    rate: 0.0,
                    index: None,
                    pad_live: false,
                    last_seen: 0.0,
                    sticks: [StickSnapshot::default(), StickSnapshot::default()],
                });
            }
            let snap = &mut into.devices[i];
            if snap.uid != dev.uid {
                snap.uid = dev.uid;
                snap.info = dev.info.clone();
            }
            let assignment = lock(&dev.assignment).clone();
            snap.index = assignment.as_ref().map(|a| a.index);
            snap.pad_live = assignment.as_ref().is_some_and(|a| a.slot.plugged());
            let live = lock(&dev.live);
            snap.pad = live.pad;
            snap.battery = live.battery;
            snap.link = live.link;
            snap.rate = live.rate;
            snap.last_seen = live.last_seen;
            for (dst, src) in snap.sticks.iter_mut().zip(live.sticks.iter()) {
                dst.view = src.view;
                dst.notice = src.notice;
                dst.trace.clear();
                dst.trace.extend(src.trace.iter().copied());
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

    fn run_device_with(self: &Arc<Self>, info: DeviceInfo, source: &mut dyn Source, grab: Grab) {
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
            DriftFilter::with_learned(settings.filter, &learned.left),
            DriftFilter::with_learned(settings.filter, &learned.right),
        ];
        let dev = Arc::new(Device {
            uid: self.next_uid.fetch_add(1, Ordering::Relaxed),
            info,
            live: Mutex::new(Live {
                pad: PadState::default(),
                battery: None,
                link: Link::Unknown,
                rate: 0.0,
                last_seen: self.now(),
                sticks: [StickLive::new(), StickLive::new()],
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
        let mut period = DEMO_PERIOD.as_secs_f64();
        let mut published = self.now();
        let mut neutral = true;

        while !self.stopping() && !dev.stop.load(Ordering::Relaxed) {
            let polled = source.poll();
            let now_rev = self.settings_rev.load(Ordering::Acquire);
            if now_rev != rev {
                rev = now_rev;
                settings = self.settings();
                for f in filters.iter_mut() {
                    f.set_settings(settings.filter);
                }
            }
            let assignment = lock(&dev.assignment).clone();
            let shake = assignment
                .as_ref()
                .filter(|_| settings.rumble)
                .map_or(Rumble::default(), |a| a.slot.rumble());
            source.rumble(shake);

            let frame = match polled {
                Poll::Frame(frame) => frame,
                Poll::Gone => break,
                Poll::Idle => {
                    if !neutral && self.now() - last_frame > STALE_AFTER {
                        if let Some(a) = &assignment {
                            a.slot.submit(PadState::default());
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

            let commands = std::mem::take(&mut *lock(&dev.commands));
            for command in commands {
                match command {
                    Command::Calibrate(i) => {
                        if let Some(f) = filters.get_mut(i) {
                            f.calibrate();
                        }
                    }
                    Command::Forget => {
                        for f in filters.iter_mut() {
                            f.forget();
                        }
                    }
                }
            }

            let raws = frame.pad.sticks();
            let mut outs = [V2::ZERO; 2];
            let mut outcomes = [None; 2];
            for i in 0..2 {
                outs[i] = filters[i].process(raws[i], t);
                outcomes[i] = filters[i].take_calibration_outcome();
            }

            if let Some(a) = &assignment {
                a.slot.submit(if settings.filter.enabled {
                    frame.pad.with_sticks(outs)
                } else {
                    frame.pad
                });
                neutral = false;
            }

            {
                let mut live = lock(&dev.live);
                live.pad = frame.pad;
                live.battery = frame.battery;
                live.link = frame.link;
                live.rate = (1.0 / period) as f32;
                live.last_seen = t;
                for i in 0..2 {
                    let view = filters[i].view();
                    let stick = &mut live.sticks[i];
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
            a.slot.submit(PadState::default());
        }
        source.rumble(Rumble::default());
        source.close();
        self.publish(&dev, &filters);
        {
            let mut st = lock(&self.state);
            st.devices.retain(|d| d.uid != dev.uid);
            st.reassign = true;
        }
        self.wake.notify_all();
    }

    fn publish(&self, dev: &Device, filters: &[DriftFilter; 2]) {
        if dev.info.simulated {
            return;
        }
        let learned = LearnedDevice {
            left: filters[0].learned(),
            right: filters[1].learned(),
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
        let mut cramped: Option<Instant> = None;
        let mut was_blocked = false;
        let mut layout: Vec<u64> = Vec::new();
        let mut settled = Instant::now();
        let mut probed: Option<Instant> = None;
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

            let (devices, wants_demo, mut reassign, dirty) = {
                let mut st = lock(&self.state);
                let reassign = std::mem::take(&mut st.reassign);
                (st.devices.clone(), st.demo, reassign, st.dirty)
            };

            let mut changed = reassign;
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

            if cramped.is_some_and(|at| at.elapsed() >= ROOM_RETRY) {
                reassign = true;
            }
            if reassign {
                cramped = self.assign(&devices, &mut driver).then(Instant::now);
            }
            let (blocked, crowded) = seating(&devices);
            changed |= blocked != was_blocked;
            was_blocked = blocked;
            {
                let mut st = lock(&self.state);
                st.driver = driver.status();
                st.crowded = crowded;
                st.cramped = cramped.is_some();
            }
            let patience = match shield {
                Shield::Silent | Shield::Denied | Shield::Inverted => SHIELD_RETRY,
                _ => DRIVER_RETRY,
            };
            if recheck || changed || shield_checked.is_none_or(|at| at.elapsed() >= patience) {
                shield_checked = Some(Instant::now());
                shield = self.shield(&mut hider, real, blocked);
            }
            let masked = real && !blocked && matches!(shield, Shield::Active(n) if n > 0);
            let seats: Vec<u64> = if masked {
                ranked(&devices).iter().map(|d| d.uid).collect()
            } else {
                Vec::new()
            };
            for dev in ranked(&devices).into_iter().filter(|_| masked) {
                if let Some(a) = lock(&dev.assignment).as_ref() {
                    a.slot.seat(a.index);
                }
            }
            if seats != layout {
                layout = seats;
                settled = Instant::now();
                probed = None;
                let mut st = lock(&self.state);
                st.sight = Sight::Unknown;
                st.sight_epoch += 1;
            }
            if masked && settled.elapsed() >= PROBE_SETTLE {
                let mut st = lock(&self.state);
                let stale =
                    st.sight != Sight::Clear && probed.is_none_or(|at| at.elapsed() >= PROBE_RETRY);
                if stale && !st.probing {
                    st.probing = true;
                    probed = Some(Instant::now());
                    let (pads, epoch) = (layout.len(), st.sight_epoch);
                    drop(st);
                    self.spawn("sonde", move |hub| hub.look(pads, epoch));
                }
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

    fn look(&self, pads: usize, epoch: u64) {
        let seen = platform::probe(&self.staging);
        let mut st = lock(&self.state);
        st.probing = false;
        if let (Some(seen), true) = (seen, st.sight_epoch == epoch) {
            st.sight = judge(seen, pads);
        }
    }

    fn shield(&self, hider: &mut Option<Hider<HidHideCli>>, real: bool, blocked: bool) -> Shield {
        if !self.supported.load(Ordering::Relaxed) {
            return Shield::Unavailable;
        }
        let (wanted, mut ledger, installed) = {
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
        let enabled = wanted && !blocked;
        let before = ledger.clone();
        let cli = platform::hidhide_cli();
        let due = installed.is_some_and(|at| !restarted_since(at));
        let pending = if cli.is_some() && !due {
            None
        } else {
            installed
        };
        let present = if enabled && real && cli.is_some() && !due {
            platform::originals()
        } else {
            Vec::new()
        };
        let shield = hide::guard(
            hider,
            cli.map(|path| move || Hider::new(HidHideCli(path), platform::executable())),
            enabled,
            due && wanted,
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
        shield
    }

    fn assign(&self, devices: &[Arc<Device>], driver: &mut Driver) -> bool {
        let mut cramped = false;
        let existing = |dev: &Device| lock(&dev.assignment).as_ref().map(|a| a.slot.clone());
        for (index, dev) in ranked(devices).into_iter().enumerate() {
            if index >= MAX_PADS {
                *lock(&dev.assignment) = None;
                continue;
            }
            let slot = existing(dev).unwrap_or_else(|| Arc::new(PadSlot::new()));
            if !slot.plugged() && driver.status() == DriverStatus::Ready {
                match driver.plug() {
                    Ok(target) => slot.attach(target),
                    Err(PlugError::NoRoom) => cramped = true,
                    Err(PlugError::Driver(reason)) => driver.invalidate(reason),
                }
            }
            *lock(&dev.assignment) = Some(Assignment { index, slot });
        }
        let simulated = devices.iter().filter(|d| d.info.simulated);
        for (index, dev) in simulated.enumerate() {
            let slot = existing(dev).unwrap_or_else(|| Arc::new(PadSlot::new()));
            *lock(&dev.assignment) = Some(Assignment { index, slot });
        }
        cramped
    }

    fn start_demo(self: &Arc<Self>) {
        self.spawn("demo", move |hub| {
            let grab: Grab = Arc::new(Mutex::new(None));
            let mut source = DemoSource::new(grab.clone());
            let info = DeviceInfo {
                key: String::new(),
                port: 0,
                simulated: true,
            };
            hub.run_device_with(info, &mut source, grab);
        });
    }
}

fn ranked(devices: &[Arc<Device>]) -> Vec<&Arc<Device>> {
    let mut real: Vec<&Arc<Device>> = devices.iter().filter(|d| !d.info.simulated).collect();
    real.sort_by_key(|d| (d.info.port, d.uid));
    real
}

fn seating(devices: &[Arc<Device>]) -> (bool, bool) {
    let real = ranked(devices);
    let crowded = real.len() > MAX_PADS;
    let unserved = real.iter().any(|dev| {
        !lock(&dev.assignment)
            .as_ref()
            .is_some_and(|a| a.slot.plugged())
    });
    (crowded || unserved, crowded)
}

struct DemoSource {
    sticks: [SimStick; 2],
    players: [SimPlayer; 2],
    grab: Grab,
    grabbed: Option<usize>,
    t: f64,
    next: Instant,
}

impl DemoSource {
    fn new(grab: Grab) -> Self {
        let mut left = SimStick::new(11);
        left.drift = V2::new(-0.13, 0.05);
        left.noise = 0.0012;
        let mut right = SimStick::new(23);
        right.drift = V2::new(0.06, -0.17);
        right.noise = 0.006;
        right.wander = 0.002;
        let mut players = [SimPlayer::new(5), SimPlayer::new(9)];
        players[1].pause(2.1);
        Self {
            sticks: [left, right],
            players,
            grab,
            grabbed: None,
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

        let grab = *lock(&self.grab);
        let mut raw = [V2::ZERO; 2];
        for (i, raw) in raw.iter_mut().enumerate() {
            match grab {
                Some((stick, target)) if stick == i => {
                    self.sticks[i].hold(target, 70.0);
                    self.grabbed = Some(i);
                }
                _ if self.grabbed == Some(i) => {
                    self.grabbed = None;
                    self.sticks[i].let_go();
                    self.players[i].pause(self.t + DEMO_PAUSE);
                }
                _ => self.players[i].drive(&mut self.sticks[i], self.t, dt),
            }
            *raw = self.sticks[i].step(dt);
        }
        Poll::Frame(Frame {
            pad: demo_keys(self.t).with_sticks(raw),
            battery: Some(3),
            link: Link::Wireless,
        })
    }
}

fn demo_keys(t: f64) -> PadState {
    const TAPS: [u16; 8] = [
        xb::A,
        xb::X,
        xb::RB,
        xb::B,
        xb::UP,
        xb::Y,
        xb::LB,
        xb::RIGHT,
    ];
    let beat = t / DEMO_BEAT;
    let tapped = beat.fract() < 0.22;
    let squeeze = |shift: f64| ((t * 0.8 + shift).sin().max(0.0).powi(4) * 255.0) as u8;
    PadState {
        buttons: if tapped {
            TAPS[beat as usize % TAPS.len()]
        } else {
            0
        },
        lt: squeeze(2.6),
        rt: squeeze(0.0),
        ..PadState::default()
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
        hub.install(Tool::HidHide);
        assert_eq!(
            settled(&hub, Tool::HidHide),
            Job::Failed {
                failure: Failure::Integrity,
                attempts: 1
            }
        );
        assert!(hub.settings().hide_originals);
        assert_eq!(backend.launches.load(Ordering::Relaxed), 0);
        assert!(!hub.staging.join(Tool::ViGEmBus.package().file).exists());

        hub.edit_settings(|s| s.hide_originals = false);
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
        assert!(hub.settings().hide_originals);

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
    fn what_games_see_is_judged_against_the_corrected_pads() {
        assert_eq!(judge(0b0001, 1), Sight::Clear);
        assert_eq!(judge(0b0011, 2), Sight::Clear);
        assert_eq!(judge(0b0011, 1), Sight::Leaking);
        assert_eq!(judge(0b0111, 2), Sight::Leaking);
        assert_eq!(judge(0b0010, 1), Sight::Shifted);
        assert_eq!(judge(0b0101, 2), Sight::Shifted);
        assert_eq!(judge(0b0000, 1), Sight::Blind);
        assert_eq!(judge(0b0001, 2), Sight::Blind);
        assert_eq!(judge(0b1111, 4), Sight::Clear);
        assert_eq!(judge(0xF1, 1), Sight::Clear);
    }

    struct Recorder {
        seen: Arc<Mutex<Vec<PadState>>>,
        shake: Rumble,
        fail: bool,
    }

    impl VirtualPad for Recorder {
        fn submit(&mut self, state: &PadState) -> Result<(), String> {
            if self.fail {
                return Err("débranchée".into());
            }
            lock(&self.seen).push(*state);
            Ok(())
        }

        fn rumble(&self) -> Rumble {
            self.shake
        }
    }

    #[test]
    fn a_slot_forwards_changes_once_and_reports_a_lost_pad() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let slot = PadSlot::new();
        let held = PadState {
            buttons: xb::A,
            ..PadState::default()
        };
        slot.submit(held);
        assert!(!slot.plugged());
        assert_eq!(slot.rumble(), Rumble::default());
        let shake = Rumble {
            large: 200,
            small: 15,
        };
        slot.attach(Box::new(Recorder {
            seen: seen.clone(),
            shake,
            fail: false,
        }));
        assert!(slot.plugged());
        assert_eq!(slot.rumble(), shake);
        slot.submit(held);
        slot.submit(held);
        slot.submit(PadState::default());
        assert_eq!(*lock(&seen), [held, PadState::default()]);
        assert_eq!(slot.take_failure(), None);

        slot.attach(Box::new(Recorder {
            seen: seen.clone(),
            shake,
            fail: true,
        }));
        slot.submit(held);
        assert!(!slot.plugged());
        assert_eq!(slot.take_failure().as_deref(), Some("débranchée"));
        assert_eq!(slot.take_failure(), None);
    }

    struct Script {
        frames: VecDeque<PadState>,
        shakes: Arc<Mutex<Vec<Rumble>>>,
        closed: Arc<AtomicBool>,
    }

    impl Source for Script {
        fn poll(&mut self) -> Poll {
            thread::sleep(Duration::from_millis(2));
            match self.frames.pop_front() {
                Some(pad) => Poll::Frame(Frame {
                    pad,
                    battery: Some(2),
                    link: Link::Wireless,
                }),
                None => Poll::Gone,
            }
        }

        fn rumble(&mut self, rumble: Rumble) {
            let mut shakes = lock(&self.shakes);
            if shakes.last() != Some(&rumble) {
                shakes.push(rumble);
            }
        }

        fn close(&mut self) {
            self.closed.store(true, Ordering::Relaxed);
        }
    }

    fn rested(hub: &Hub) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if lock(&hub.state).devices.is_empty() {
                return true;
            }
            thread::sleep(Duration::from_millis(5));
        }
        false
    }

    #[test]
    fn a_real_pad_keeps_its_buttons_and_loses_only_its_drift() {
        let hub = Hub::start(Config::default(), None);
        let resting = PadState {
            lx: 4200,
            ly: -1500,
            rx: -3000,
            ry: 900,
            ..PadState::default()
        };
        let pressed = PadState {
            buttons: xb::A | xb::LB,
            lt: 255,
            rt: 40,
            ..resting
        };
        let mut frames: VecDeque<PadState> = (0..400).map(|_| resting).collect();
        frames.extend((0..40).map(|_| pressed));
        let shakes = Arc::new(Mutex::new(Vec::new()));
        let closed = Arc::new(AtomicBool::new(false));
        let source = Script {
            frames,
            shakes: shakes.clone(),
            closed: closed.clone(),
        };
        let seen = Arc::new(Mutex::new(Vec::new()));
        let shake = Rumble {
            large: 90,
            small: 255,
        };
        let pad = Recorder {
            seen: seen.clone(),
            shake,
            fail: false,
        };
        let worker = hub.clone();
        let runner = thread::spawn(move || {
            let info = DeviceInfo {
                key: "essai".into(),
                port: 0,
                simulated: false,
            };
            worker.run_device(info, Box::new(source));
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        let attached = loop {
            let devices = lock(&hub.state).devices.clone();
            let slot = devices
                .first()
                .and_then(|dev| lock(&dev.assignment).as_ref().map(|a| a.slot.clone()));
            if let Some(slot) = slot {
                slot.attach(Box::new(pad));
                break true;
            }
            if Instant::now() > deadline {
                break false;
            }
            thread::sleep(Duration::from_millis(1));
        };
        assert!(attached, "la manette n'a jamais reçu de place");
        runner.join().unwrap();
        assert!(rested(&hub));
        assert!(closed.load(Ordering::Relaxed));

        let seen = lock(&seen).clone();
        let last_press = seen.iter().rfind(|s| s.buttons != 0).copied().unwrap();
        assert_eq!(last_press.buttons, pressed.buttons);
        assert_eq!((last_press.lt, last_press.rt), (255, 40));
        assert_eq!(
            (last_press.lx, last_press.ly, last_press.rx, last_press.ry),
            (0, 0, 0, 0),
            "la dérive au repos doit disparaître"
        );
        assert_eq!(seen.last(), Some(&PadState::default()));
        let shakes = lock(&shakes).clone();
        assert!(shakes.contains(&shake), "{shakes:?}");
        assert_eq!(shakes.last(), Some(&Rumble::default()));
        assert!(lock(&hub.state).learned.contains_key("essai"));

        hub.edit_settings(|s| s.rumble = false);
        hub.shutdown();
    }

    #[test]
    fn the_demo_pad_runs_through_the_whole_pipeline() {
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
                    if stick.view.state == StickState::Released && stick.view.center.len() > 0.05 {
                        released[i] = true;
                    }
                }
            }
        }
        assert!(snap.demo);
        assert_eq!(snap.devices.len(), 1);
        assert!(
            released[0] && released[1],
            "les deux sticks doivent apprendre leur repos"
        );
        let dev = &snap.devices[0];
        assert!(dev.info.simulated);
        assert!(!dev.pad_live);
        assert_eq!(dev.index, Some(0));
        assert!(dev.rate > 80.0 && dev.rate < 170.0, "cadence {}", dev.rate);
        assert_eq!((dev.battery, dev.link), (Some(3), Link::Wireless));
        assert_eq!(snap.sight, Sight::Unknown);
        assert!(!snap.crowded);

        let uid = dev.uid;
        hub.grab(uid, Some((0, V2::new(0.8, 0.0))));
        thread::sleep(Duration::from_millis(400));
        hub.snapshot(&mut snap);
        let stick = &snap.devices[0].sticks[0];
        assert_eq!(stick.view.state, StickState::Active);
        assert!(stick.view.out.x > 0.6, "sortie {:?}", stick.view.out);
        hub.grab(uid, None);
        thread::sleep(Duration::from_millis(500));
        hub.snapshot(&mut snap);
        let stick = &snap.devices[0].sticks[0];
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
