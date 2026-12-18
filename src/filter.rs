use serde::{Deserialize, Serialize};
use std::ops::{Add, AddAssign, Mul, Sub};

pub const MAX_CLUSTERS: usize = 4;
const HISTORY: usize = 128;
const SNAP_LOOKBACK: f64 = 0.12;
const SNAP_FALL: f64 = 0.040;
const SNAP_TRAVEL: f32 = 0.12;
const SETTLE_FALL: f64 = 0.045;
const SETTLE_TIMEOUT: f64 = 0.30;
const REBOUND_TIME: f64 = 0.07;
const REBOUND_LOOKBACK: f64 = 0.35;
const REBOUND_MAX: f32 = 0.6;
const WANDER_RATE: f32 = 0.06;
const WANDER_TAU: f32 = 0.4;
const SMALL_EXCURSION: f32 = 0.15;
const DEAD_STILL: f32 = 0.0026;
const WHITE_MIN: f32 = 0.7;
const STARTUP_WINDOW: f64 = 3.0;
const STARTUP_STILL: f64 = 0.5;
const SPIKE_JUMP: f32 = 0.25;
const SPIKE_RETURN: f32 = 0.06;
const GLITCH_MEMORY: f32 = 60.0;
const OUTER_DEADZONE: f32 = 0.03;
const INIT_VAR: f32 = 0.0001;
const MERGE_MARGIN: f32 = 0.025;
const SCORE_MAX: f32 = 20.0;
const SCORE_MISS: f32 = 0.1;
const SCORE_PERSIST: f32 = 3.0;
const SCORE_TRUSTED: f32 = 1.0;
const SCORE_CANDIDATE: f32 = 0.5;
const SCORE_RESTORED: f32 = 4.0;
const NOISE_INIT: f32 = 0.0015;
const NOISE_MIN: f32 = 0.0004;
const NOISE_MAX: f32 = 0.03;
const SMOOTH_FROM: f32 = 0.004;
const WHITE_PATIENCE: f64 = 2.0;
const CALIBRATION_TIME: f64 = 0.45;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct V2 {
    pub x: f32,
    pub y: f32,
}

impl V2 {
    pub const ZERO: V2 = V2 { x: 0.0, y: 0.0 };

    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }

    pub fn len(self) -> f32 {
        self.x.hypot(self.y)
    }

    pub fn dot(self, o: V2) -> f32 {
        self.x * o.x + self.y * o.y
    }

    pub fn dist(self, o: V2) -> f32 {
        (self - o).len()
    }

    pub fn clamp_len(self, max: f32) -> V2 {
        let l = self.len();
        if l > max && l > 0.0 {
            self * (max / l)
        } else {
            self
        }
    }

    pub fn lerp(self, o: V2, t: f32) -> V2 {
        self + (o - self) * t
    }
}

impl Add for V2 {
    type Output = V2;
    fn add(self, o: V2) -> V2 {
        V2::new(self.x + o.x, self.y + o.y)
    }
}

impl AddAssign for V2 {
    fn add_assign(&mut self, o: V2) {
        self.x += o.x;
        self.y += o.y;
    }
}

impl Sub for V2 {
    type Output = V2;
    fn sub(self, o: V2) -> V2 {
        V2::new(self.x - o.x, self.y - o.y)
    }
}

impl Mul<f32> for V2 {
    type Output = V2;
    fn mul(self, k: f32) -> V2 {
        V2::new(self.x * k, self.y * k)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Profile {
    Gentle,
    Balanced,
    Aggressive,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FilterSettings {
    pub enabled: bool,
    pub profile: Profile,
    pub max_drift: f32,
    pub anti_snapback: bool,
    pub smoothing: bool,
}

impl Default for FilterSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            profile: Profile::Balanced,
            max_drift: 0.30,
            anti_snapback: true,
            smoothing: true,
        }
    }
}

#[derive(Clone, Copy)]
struct Tuning {
    still: f64,
    settle: f64,
    long_still: f64,
    exit_floor: f32,
}

impl Profile {
    fn tuning(self) -> Tuning {
        match self {
            Profile::Gentle => Tuning {
                still: 0.110,
                settle: 0.140,
                long_still: 4.0,
                exit_floor: 0.045,
            },
            Profile::Balanced => Tuning {
                still: 0.070,
                settle: 0.090,
                long_still: 1.6,
                exit_floor: 0.035,
            },
            Profile::Aggressive => Tuning {
                still: 0.040,
                settle: 0.055,
                long_still: 0.9,
                exit_floor: 0.028,
            },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StickState {
    Released,
    Active,
    Settling,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalibrationOutcome {
    Learned,
    Moving,
    TooFar,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct RestCluster {
    pub c: V2,
    pub var: f32,
    pub score: f32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Learned {
    pub clusters: Vec<RestCluster>,
    pub noise: f32,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ClusterView {
    pub c: V2,
    pub score: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct StickView {
    pub raw: V2,
    pub out: V2,
    pub state: StickState,
    pub center: V2,
    pub clusters: [ClusterView; MAX_CLUSTERS],
    pub cluster_count: usize,
    pub releases: u32,
    pub glitchy: bool,
    pub smoothing: bool,
    pub calibrating: bool,
}

impl Default for StickView {
    fn default() -> Self {
        Self {
            raw: V2::ZERO,
            out: V2::ZERO,
            state: StickState::Active,
            center: V2::ZERO,
            clusters: [ClusterView::default(); MAX_CLUSTERS],
            cluster_count: 0,
            releases: 0,
            glitchy: false,
            smoothing: false,
            calibrating: false,
        }
    }
}

#[derive(Clone, Copy)]
enum Evidence {
    Ballistic,
    Known(usize),
    LongStill,
    Manual,
}

enum Verdict {
    Keep,
    Release(V2, Evidence),
    Candidate(V2),
}

#[derive(Clone, Copy)]
struct Window {
    start: f64,
    origin: V2,
    n: u32,
    sum_x: f64,
    sum_y: f64,
    sum_sq: f64,
    ssd: f64,
    last: V2,
    min: V2,
    max: V2,
    ballistic: bool,
    noted: bool,
}

impl Window {
    fn begin(p: V2, t: f64, ballistic: bool) -> Self {
        Self {
            start: t,
            origin: p,
            n: 1,
            sum_x: 0.0,
            sum_y: 0.0,
            sum_sq: 0.0,
            ssd: 0.0,
            last: p,
            min: p,
            max: p,
            ballistic,
            noted: false,
        }
    }

    fn fits(&self, p: V2, eps: f32) -> bool {
        let w = self.max.x.max(p.x) - self.min.x.min(p.x);
        let h = self.max.y.max(p.y) - self.min.y.min(p.y);
        w <= 2.0 * eps && h <= 2.0 * eps
    }

    fn push(&mut self, p: V2) {
        let d = p - self.origin;
        self.sum_x += d.x as f64;
        self.sum_y += d.y as f64;
        self.sum_sq += (d.x * d.x + d.y * d.y) as f64;
        let s = p - self.last;
        self.ssd += (s.x * s.x + s.y * s.y) as f64;
        self.last = p;
        self.min = V2::new(self.min.x.min(p.x), self.min.y.min(p.y));
        self.max = V2::new(self.max.x.max(p.x), self.max.y.max(p.y));
        self.n += 1;
    }

    fn mean(&self) -> V2 {
        let n = self.n as f64;
        self.origin + V2::new((self.sum_x / n) as f32, (self.sum_y / n) as f32)
    }

    fn duration(&self, t: f64) -> f64 {
        t - self.start
    }

    fn half_range(&self) -> f32 {
        0.5 * (self.max.x - self.min.x).max(self.max.y - self.min.y)
    }

    fn variance(&self) -> f64 {
        let n = self.n as f64;
        let mx = self.sum_x / n;
        let my = self.sum_y / n;
        (self.sum_sq / n - mx * mx - my * my).max(0.0)
    }

    fn whiteness(&self) -> f32 {
        if self.n < 12 {
            return 0.0;
        }
        let var = self.variance();
        if var < 1e-10 {
            return 1.0;
        }
        ((self.ssd / (self.n - 1) as f64) / (2.0 * var)) as f32
    }
}

#[derive(Clone, Copy, Default)]
struct OneEuro {
    raw: V2,
    value: V2,
    slope: V2,
    primed: bool,
}

impl OneEuro {
    fn reset(&mut self, p: V2) {
        self.raw = p;
        self.value = p;
        self.slope = V2::ZERO;
        self.primed = true;
    }

    fn alpha(cutoff: f32, dt: f32) -> f32 {
        let tau = 1.0 / (std::f32::consts::TAU * cutoff);
        dt / (dt + tau)
    }

    fn filter(&mut self, p: V2, dt: f32, min_cutoff: f32, beta: f32) -> V2 {
        if !self.primed {
            self.reset(p);
            return p;
        }
        let slope = (p - self.raw) * (1.0 / dt);
        self.slope = self.slope.lerp(slope, Self::alpha(2.0, dt));
        let cutoff = min_cutoff + beta * self.slope.len();
        self.value = self.value.lerp(p, Self::alpha(cutoff, dt));
        self.raw = p;
        self.value
    }
}

struct Calibration {
    until: f64,
    window: Window,
}

pub struct DriftFilter {
    settings: FilterSettings,
    tuning: Tuning,
    state: StickState,
    started: bool,
    t0: f64,
    last_t: f64,
    dt: f32,
    hist: [(f64, V2); HISTORY],
    hist_len: usize,
    hist_head: usize,
    tight: Window,
    loose: Window,
    clusters: Vec<RestCluster>,
    noise: f32,
    center: V2,
    anchor: V2,
    home: V2,
    tentative: bool,
    presumed: bool,
    exit_run: u32,
    excursion: f32,
    settle_since: f64,
    snap_from: f32,
    rebound: f32,
    raw1: Option<V2>,
    raw2: Option<V2>,
    accepted: V2,
    pending: bool,
    glitch_score: f32,
    euro: OneEuro,
    smoothing_now: bool,
    releases: u32,
    last_raw: V2,
    last_out: V2,
    calibration: Option<Calibration>,
    calibration_outcome: Option<CalibrationOutcome>,
}

impl DriftFilter {
    pub fn new(settings: FilterSettings) -> Self {
        let blank = Window::begin(V2::ZERO, 0.0, false);
        Self {
            settings,
            tuning: settings.profile.tuning(),
            state: StickState::Active,
            started: false,
            t0: 0.0,
            last_t: 0.0,
            dt: 1.0 / 66.0,
            hist: [(0.0, V2::ZERO); HISTORY],
            hist_len: 0,
            hist_head: 0,
            tight: blank,
            loose: blank,
            clusters: Vec::with_capacity(MAX_CLUSTERS),
            noise: NOISE_INIT,
            center: V2::ZERO,
            anchor: V2::ZERO,
            home: V2::ZERO,
            tentative: false,
            presumed: false,
            exit_run: 0,
            excursion: 0.0,
            settle_since: 0.0,
            snap_from: 0.0,
            rebound: 0.0,
            raw1: None,
            raw2: None,
            accepted: V2::ZERO,
            pending: false,
            glitch_score: 0.0,
            euro: OneEuro::default(),
            smoothing_now: false,
            releases: 0,
            last_raw: V2::ZERO,
            last_out: V2::ZERO,
            calibration: None,
            calibration_outcome: None,
        }
    }

    pub fn with_learned(settings: FilterSettings, learned: &Learned) -> Self {
        let mut f = Self::new(settings);
        f.restore(learned);
        f
    }

    pub fn restore(&mut self, learned: &Learned) {
        self.clusters.clear();
        for c in learned.clusters.iter().take(MAX_CLUSTERS) {
            let sane = c.c.x.is_finite() && c.c.y.is_finite() && c.var.is_finite();
            if sane && c.c.len() <= self.settings.max_drift {
                self.clusters.push(RestCluster {
                    c: c.c,
                    var: c.var.clamp(0.0, 0.01),
                    score: c.score.clamp(1.0, SCORE_RESTORED),
                });
            }
        }
        if learned.noise.is_finite() && learned.noise > 0.0 {
            self.noise = learned.noise.clamp(NOISE_MIN, NOISE_MAX);
        }
        if let Some(best) = self.best_cluster() {
            self.center = best;
            self.anchor = best;
            self.home = best;
        }
    }

    pub fn learned(&self) -> Learned {
        Learned {
            clusters: self
                .clusters
                .iter()
                .filter(|c| c.score >= SCORE_PERSIST)
                .copied()
                .collect(),
            noise: self.noise,
        }
    }

    pub fn set_settings(&mut self, settings: FilterSettings) {
        self.settings = settings;
        self.tuning = settings.profile.tuning();
        let limit = settings.max_drift;
        self.clusters.retain(|c| c.c.len() <= limit);
    }

    pub fn forget(&mut self) {
        self.clusters.clear();
        self.noise = NOISE_INIT;
        self.center = V2::ZERO;
        self.anchor = V2::ZERO;
        self.home = V2::ZERO;
        self.tentative = false;
        self.state = StickState::Active;
        self.releases = 0;
        self.glitch_score = 0.0;
        self.excursion = 0.0;
        self.rebound = 0.0;
        self.t0 = self.last_t;
        self.presumed = false;
        if self.started {
            self.presume(self.last_raw);
        }
    }

    pub fn calibrate(&mut self) {
        self.forget();
        self.calibration = Some(Calibration {
            until: self.last_t + CALIBRATION_TIME,
            window: Window::begin(self.last_raw, self.last_t, false),
        });
        self.calibration_outcome = None;
    }

    pub fn take_calibration_outcome(&mut self) -> Option<CalibrationOutcome> {
        self.calibration_outcome.take()
    }

    pub fn view(&self) -> StickView {
        let mut clusters = [ClusterView::default(); MAX_CLUSTERS];
        for (slot, c) in clusters.iter_mut().zip(self.clusters.iter()) {
            *slot = ClusterView {
                c: c.c,
                score: c.score,
            };
        }
        StickView {
            raw: self.last_raw,
            out: self.last_out,
            state: self.state,
            center: if self.state == StickState::Released {
                self.anchor
            } else {
                self.center
            },
            clusters,
            cluster_count: self.clusters.len(),
            releases: self.releases,
            glitchy: self.glitchy(),
            smoothing: self.smoothing_now,
            calibrating: self.calibration.is_some(),
        }
    }

    pub fn process(&mut self, raw: V2, t: f64) -> V2 {
        let raw = if raw.x.is_finite() && raw.y.is_finite() {
            raw.clamp_len(1.25)
        } else {
            self.last_raw
        };
        if !self.started {
            self.started = true;
            self.t0 = t;
            self.last_t = t;
            self.accepted = raw;
            self.tight = Window::begin(raw, t, false);
            self.loose = Window::begin(raw, t, false);
            self.euro.reset(raw);
            self.presume(raw);
        }
        let dt_real = ((t - self.last_t) as f32).max(0.0);
        if dt_real > 0.0 {
            self.dt = (self.dt + 0.05 * (dt_real.clamp(0.002, 0.05) - self.dt)).clamp(0.004, 0.03);
        }
        let dt = dt_real.max(0.7 * self.dt);
        self.last_t = t;

        let p = self.guard(raw, dt);
        self.push_history(p, t);
        self.update_windows(p, t);
        self.run_calibration(p, t);

        let out = match self.state {
            StickState::Released => self.step_released(p, t, dt),
            StickState::Active | StickState::Settling => self.step_active(p, t, dt),
        };
        self.last_raw = raw;
        self.last_out = if self.settings.enabled {
            out
        } else {
            raw.clamp_len(1.0)
        };
        self.last_out
    }

    fn presume(&mut self, p: V2) {
        if p.len() > self.settings.max_drift {
            return;
        }
        self.state = StickState::Released;
        self.presumed = true;
        self.anchor = p;
        self.tentative = self.has_trusted() && self.cluster_at(p).is_none();
        self.exit_run = 0;
    }

    fn judge(&mut self, t: f64) -> bool {
        match self.evaluate(t) {
            Verdict::Release(q, evidence) => {
                self.release(q, evidence);
                true
            }
            Verdict::Candidate(q) => {
                self.learn(q, SCORE_CANDIDATE, false);
                self.tight.noted = true;
                false
            }
            Verdict::Keep => false,
        }
    }

    fn step_released(&mut self, p: V2, t: f64, dt: f32) -> V2 {
        if self.presumed {
            self.bootstrap_noise();
            if self.judge(t) {
                return V2::ZERO;
            }
        }
        let dev = p.dist(self.anchor);
        let exit = self.exit_radius();
        if dev > exit {
            self.exit_run += 1;
            let fast = dev > 3.0 * exit && !self.glitchy();
            if self.exit_run >= if fast { 1 } else { 2 } {
                self.activate(p, t);
                return self.step_active(p, t, dt);
            }
        } else {
            self.exit_run = 0;
            if !self.tentative {
                let step =
                    ((p - self.anchor) * (dt / WANDER_TAU).min(1.0)).clamp_len(WANDER_RATE * dt);
                let moved = self.anchor + step;
                if moved.len() <= self.settings.max_drift.max(self.anchor.len()) {
                    self.anchor = moved;
                }
                if !self.presumed {
                    let k = (dt / 1.5).min(1.0);
                    let var = self.noise * self.noise;
                    self.noise = (var + k * (dev * dev - var))
                        .max(0.0)
                        .sqrt()
                        .clamp(NOISE_MIN, NOISE_MAX);
                }
            }
        }
        self.center = self.anchor;
        V2::ZERO
    }

    fn step_active(&mut self, p: V2, t: f64, dt: f32) -> V2 {
        self.bootstrap_noise();
        self.excursion = self.excursion.max(p.dist(self.center));
        if self.judge(t) {
            return V2::ZERO;
        }

        let r = p.dist(self.center);
        let reach = self.reach();
        if self.settings.anti_snapback && self.state == StickState::Active {
            if let Some(from) = self.snapping_in(reach) {
                self.state = StickState::Settling;
                self.settle_since = t;
                self.snap_from = from;
            }
        }
        if self.state == StickState::Settling {
            let age = t - self.settle_since;
            let zone = if age <= REBOUND_TIME {
                reach.max(1.25 * self.rebound * self.snap_from)
            } else {
                reach
            };
            if r > zone * 1.3 + 0.02 || age > SETTLE_TIMEOUT {
                self.state = StickState::Active;
                self.euro.reset(p);
            }
        }
        if self.state == StickState::Settling {
            return V2::ZERO;
        }

        self.smoothing_now = self.settings.smoothing && self.noise > SMOOTH_FROM;
        let source = if self.smoothing_now {
            let cutoff = (0.012 / self.noise).clamp(1.0, 6.0);
            self.euro.filter(p, dt, cutoff, 6.0)
        } else {
            self.euro.reset(p);
            p
        };
        map_output(source, self.center, 0.85 * self.exit_radius())
    }

    fn evaluate(&self, t: f64) -> Verdict {
        let tight_d = self.tight.duration(t);
        let loose_d = self.loose.duration(t);
        let qt = self.tight.mean();
        let ql = self.loose.mean();
        let limit = self.settings.max_drift;

        if self.tight.ballistic && !self.tight.noted && qt.len() <= limit {
            let need = self.tuning.settle;
            if tight_d >= need {
                let near = self.mergeable(qt);
                let rival = self
                    .clusters
                    .iter()
                    .enumerate()
                    .any(|(k, c)| Some(k) != near && c.score >= SCORE_PERSIST);
                return if near.is_some() || !rival {
                    Verdict::Release(qt, Evidence::Ballistic)
                } else {
                    Verdict::Candidate(qt)
                };
            }
        }

        let wide =
            self.excursion >= SMALL_EXCURSION || ql.dist(self.center) <= 0.85 * self.exit_radius();
        let (q, d, need) = if wide {
            (ql, loose_d, self.tuning.still)
        } else {
            (qt, tight_d, 4.0 * self.tuning.still)
        };
        if let Some(k) = self.cluster_at(q) {
            if d >= need {
                let evidence = if self.tight.ballistic {
                    Evidence::Ballistic
                } else {
                    Evidence::Known(k)
                };
                return Verdict::Release(q, evidence);
            }
        }

        if qt.len() <= limit {
            let startup = self.releases == 0 && t - self.t0 <= STARTUP_WINDOW;
            let dead = self.tight.half_range() <= DEAD_STILL;
            let need = if startup {
                STARTUP_STILL
            } else if dead || !self.has_trusted() {
                self.tuning.long_still
            } else {
                WHITE_PATIENCE * self.tuning.long_still
            };
            let quiet = dead || self.tight.whiteness() >= WHITE_MIN;
            if quiet && tight_d >= need {
                return Verdict::Release(qt, Evidence::LongStill);
            }
        }
        Verdict::Keep
    }

    fn release(&mut self, q: V2, evidence: Evidence) {
        let weak = matches!(evidence, Evidence::LongStill);
        match evidence {
            Evidence::Ballistic => {
                self.observe_rebound(q);
                self.learn(q, 1.0, true);
            }
            Evidence::Known(k) => {
                let c = &mut self.clusters[k];
                let d = q.dist(c.c);
                c.var += 0.08 * (d * d - c.var);
                c.c = c.c.lerp(q, 0.08);
            }
            Evidence::LongStill => self.learn(q, 0.1, false),
            Evidence::Manual => self.learn(q, 5.0, false),
        }
        self.state = StickState::Released;
        self.presumed = false;
        self.anchor = q;
        self.center = q;
        self.tentative = weak && self.has_trusted() && self.cluster_at(q).is_none();
        if !self.tentative {
            self.home = q;
        }
        self.exit_run = 0;
        self.excursion = 0.0;
        self.releases = self.releases.saturating_add(1);
    }

    fn learn(&mut self, q: V2, gain: f32, decay_others: bool) {
        let kept = match self.mergeable(q) {
            Some(i) => {
                let c = &mut self.clusters[i];
                let d = q.dist(c.c);
                c.var += 0.25 * (d * d - c.var);
                c.c = c.c.lerp(q, 0.25);
                c.score = (c.score + gain).min(SCORE_MAX);
                i
            }
            None => {
                if self.clusters.len() >= MAX_CLUSTERS {
                    if let Some(weakest) = self
                        .clusters
                        .iter()
                        .enumerate()
                        .min_by(|a, b| a.1.score.total_cmp(&b.1.score))
                        .map(|(i, _)| i)
                    {
                        self.clusters.swap_remove(weakest);
                    }
                }
                self.clusters.push(RestCluster {
                    c: q,
                    var: INIT_VAR,
                    score: gain,
                });
                self.clusters.len() - 1
            }
        };
        if decay_others {
            let mut i = 0;
            self.clusters.retain_mut(|c| {
                let keep = if i == kept {
                    true
                } else {
                    c.score -= SCORE_MISS;
                    c.score > 1e-3
                };
                i += 1;
                keep
            });
        }
    }

    fn activate(&mut self, p: V2, t: f64) {
        if let Some(k) = self.cluster_at(self.anchor) {
            let c = &mut self.clusters[k];
            c.c = c.c.lerp(self.anchor, 0.1);
        }
        self.state = StickState::Active;
        self.presumed = false;
        self.center = if self.tentative {
            self.trusted_near(self.home).unwrap_or(self.anchor)
        } else {
            self.anchor
        };
        self.tentative = false;
        self.excursion = p.dist(self.center);
        self.exit_run = 0;
        self.tight = Window::begin(p, t, false);
        self.loose = Window::begin(p, t, false);
        self.euro.reset(p);
    }

    fn run_calibration(&mut self, p: V2, t: f64) {
        let Some(cal) = self.calibration.as_mut() else {
            return;
        };
        let tolerance = (1.6 * (3.5 * self.noise + 0.004)).max(0.03);
        if !cal.window.fits(p, tolerance) {
            self.calibration = None;
            self.calibration_outcome = Some(CalibrationOutcome::Moving);
            return;
        }
        cal.window.push(p);
        if t < cal.until {
            return;
        }
        let q = cal.window.mean();
        self.calibration = None;
        if q.len() > self.settings.max_drift {
            self.calibration_outcome = Some(CalibrationOutcome::TooFar);
            return;
        }
        self.release(q, Evidence::Manual);
        self.calibration_outcome = Some(CalibrationOutcome::Learned);
    }

    fn guard(&mut self, raw: V2, dt: f32) -> V2 {
        if let (Some(r2), Some(r1)) = (self.raw2, self.raw1) {
            if r1.dist(r2) > SPIKE_JUMP && raw.dist(r2) < SPIKE_RETURN {
                self.glitch_score += 1.0;
            }
        }
        self.glitch_score *= (-dt / GLITCH_MEMORY).exp();
        self.raw2 = self.raw1;
        self.raw1 = Some(raw);
        if self.glitchy() && !self.pending && raw.dist(self.accepted) > SPIKE_JUMP {
            self.pending = true;
            return self.accepted;
        }
        self.pending = false;
        self.accepted = raw;
        raw
    }

    fn glitchy(&self) -> bool {
        self.glitch_score >= 1.5
    }

    fn push_history(&mut self, p: V2, t: f64) {
        self.hist[self.hist_head] = (t, p);
        self.hist_head = (self.hist_head + 1) % HISTORY;
        self.hist_len = (self.hist_len + 1).min(HISTORY);
    }

    fn past(&self, back: usize) -> (f64, V2) {
        self.hist[(self.hist_head + HISTORY - 1 - back) % HISTORY]
    }

    fn update_windows(&mut self, p: V2, t: f64) {
        let tight = self.eps_tight();
        let loose = self.eps_loose();
        if self.tight.fits(p, tight) {
            self.tight.push(p);
        } else {
            self.tight = Window::begin(p, t, self.snapped_to(p));
        }
        if self.loose.fits(p, loose) {
            self.loose.push(p);
        } else {
            self.loose = Window::begin(p, t, false);
        }
    }

    fn recent(&self, window: f64) -> usize {
        if self.hist_len == 0 {
            return 0;
        }
        let now = self.past(0).0;
        (1..self.hist_len)
            .find(|&back| now - self.past(back).0 >= window)
            .unwrap_or(self.hist_len)
    }

    fn snapped_to(&self, at: V2) -> bool {
        let span = self.recent(SNAP_LOOKBACK);
        let far = (0..span)
            .map(|back| self.past(back).1.dist(at))
            .fold(0.0f32, f32::max);
        if far < SNAP_TRAVEL.max(6.0 * self.eps_tight()) {
            return false;
        }
        let high = 0.9 * far;
        let low = 0.1 * far + self.eps_tight();
        let Some(top) = (0..span).find(|&back| self.past(back).1.dist(at) >= high) else {
            return false;
        };
        let from = (self.past(top).1 - at) * (1.0 / far);
        let landed = (0..top)
            .rev()
            .find(|&back| (self.past(back).1 - at).dot(from) <= low)
            .unwrap_or(0);
        self.past(landed).0 - self.past(top).0 <= SNAP_FALL
    }

    fn snapping_in(&self, reach: f32) -> Option<f32> {
        if self.hist_len < 2 {
            return None;
        }
        let offset = self.past(0).1 - self.center;
        let now = offset.len();
        let span = self
            .recent(SETTLE_FALL + 0.5 * self.dt as f64)
            .clamp(2, self.hist_len);
        (1..span)
            .map(|back| self.past(back).1 - self.center)
            .filter(|from| {
                let r = from.len();
                if r < reach + 0.08 {
                    return false;
                }
                let landed = now <= reach && now <= 0.25 * r;
                let bounced = offset.dot(*from) <= 0.0 && now <= 1.25 * self.rebound * r;
                landed || bounced
            })
            .map(|from| from.len())
            .fold(None, |acc: Option<f32>, r| {
                Some(acc.map_or(r, |a| a.max(r)))
            })
    }

    fn observe_rebound(&mut self, q: V2) {
        let span = self.recent(REBOUND_LOOKBACK);
        let (top, far) = (0..span)
            .map(|back| (back, self.past(back).1.dist(q)))
            .fold((0, 0.0f32), |best, x| if x.1 > best.1 { x } else { best });
        if far < 2.0 * SNAP_TRAVEL {
            return;
        }
        let from = (self.past(top).1 - q) * (1.0 / far);
        let over = (0..top)
            .map(|back| -(self.past(back).1 - q).dot(from))
            .fold(0.0f32, f32::max);
        let ratio = (over / far).min(REBOUND_MAX);
        self.rebound = if ratio > self.rebound {
            ratio
        } else {
            self.rebound + 0.2 * (ratio - self.rebound)
        };
    }

    fn bootstrap_noise(&mut self) {
        let n = self.hist_len.min(32);
        if n < 16 {
            return;
        }
        let (_, first) = self.past(n - 1);
        let mut sum = V2::ZERO;
        let mut sum_sq = 0.0f32;
        let mut ssd = 0.0f32;
        let mut min = V2::ZERO;
        let mut max = V2::ZERO;
        let mut last = V2::ZERO;
        for i in 0..n {
            let d = self.past(n - 1 - i).1 - first;
            sum += d;
            sum_sq += d.dot(d);
            if i > 0 {
                let s = d - last;
                ssd += s.dot(s);
            }
            last = d;
            min = V2::new(min.x.min(d.x), min.y.min(d.y));
            max = V2::new(max.x.max(d.x), max.y.max(d.y));
        }
        let half_range = 0.5 * (max.x - min.x).max(max.y - min.y);
        let mean = sum * (1.0 / n as f32);
        let var = (sum_sq / n as f32 - mean.dot(mean)).max(0.0);
        if half_range > 0.06 || var < 1e-9 {
            return;
        }
        let white = (ssd / (n - 1) as f32) / (2.0 * var);
        let sigma = var.sqrt();
        if white >= WHITE_MIN && sigma > self.noise {
            self.noise = (self.noise + 0.15 * (sigma - self.noise)).min(NOISE_MAX);
        }
    }

    fn eps_tight(&self) -> f32 {
        (3.5 * self.noise + 0.004).clamp(0.006, 0.09)
    }

    fn eps_loose(&self) -> f32 {
        (1.6 * self.eps_tight()).max(0.015)
    }

    fn exit_radius(&self) -> f32 {
        self.tuning.exit_floor.max(4.5 * self.noise + 0.008)
    }

    fn radius(&self, c: &RestCluster) -> f32 {
        (2.0 * c.var.max(0.0).sqrt() + 3.0 * self.noise + 0.01).clamp(0.02, 0.09)
    }

    fn cluster_at(&self, q: V2) -> Option<usize> {
        self.clusters
            .iter()
            .enumerate()
            .filter(|(_, c)| c.score >= SCORE_TRUSTED && q.dist(c.c) <= self.radius(c))
            .min_by(|a, b| q.dist(a.1.c).total_cmp(&q.dist(b.1.c)))
            .map(|(i, _)| i)
    }

    fn has_trusted(&self) -> bool {
        self.clusters.iter().any(|c| c.score >= SCORE_TRUSTED)
    }

    fn trusted_near(&self, q: V2) -> Option<V2> {
        self.clusters
            .iter()
            .filter(|c| c.score >= SCORE_TRUSTED)
            .min_by(|a, b| q.dist(a.c).total_cmp(&q.dist(b.c)))
            .map(|c| c.c)
    }

    fn mergeable(&self, q: V2) -> Option<usize> {
        self.clusters
            .iter()
            .enumerate()
            .filter(|(_, c)| q.dist(c.c) <= self.radius(c) + MERGE_MARGIN)
            .min_by(|a, b| q.dist(a.1.c).total_cmp(&q.dist(b.1.c)))
            .map(|(i, _)| i)
    }

    fn best_cluster(&self) -> Option<V2> {
        self.clusters
            .iter()
            .max_by(|a, b| a.score.total_cmp(&b.score))
            .map(|c| c.c)
    }

    fn reach(&self) -> f32 {
        let limit = self.settings.max_drift;
        let known = self
            .clusters
            .iter()
            .filter(|c| c.score >= SCORE_TRUSTED)
            .map(|c| c.c.dist(self.center) + self.radius(c))
            .fold(None, |acc: Option<f32>, r| {
                Some(acc.map_or(r, |a| a.max(r)))
            });
        match known {
            Some(r) => r.clamp(0.08f32.min(limit), limit.max(0.08)),
            None => limit,
        }
    }
}

pub fn map_output(p: V2, center: V2, inner: f32) -> V2 {
    let d = p - center;
    let dist = d.len();
    if dist <= inner || dist <= 1e-6 {
        return V2::ZERO;
    }
    let a = (1.0 - center.dot(center)).max(0.05);
    let b = d.dot(center);
    let m = ((b + (b * b + a * dist * dist).sqrt()) / a).clamp(0.0, 1.0);
    let fade = m * m * (3.0 - 2.0 * m);
    let v = d + center * fade;
    let len = v.len();
    if len <= 1e-6 {
        return V2::ZERO;
    }
    let span = (1.0 - OUTER_DEADZONE - inner).max(1e-3);
    v * (((len - inner) / span).clamp(0.0, 1.0) / len)
}
