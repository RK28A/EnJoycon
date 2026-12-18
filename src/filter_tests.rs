use crate::filter::{CalibrationOutcome, DriftFilter, FilterSettings, Profile, StickState, V2};
use crate::sim::{Rng, SimPlayer, SimStick};

#[derive(Clone, Copy)]
struct Row {
    t: f64,
    raw: V2,
    out: V2,
    state: StickState,
    held: bool,
    rest_for: f64,
    pos: V2,
}

struct Polled {
    period: f64,
    keepalive: f64,
    chatty: bool,
    next: f64,
    fed: f64,
    latest: Option<V2>,
    fresh: bool,
}

struct Rig {
    stick: SimStick,
    filter: DriftFilter,
    t: f64,
    hz: f64,
    jitter: f64,
    burst: f64,
    stall_until: f64,
    last_stamp: f64,
    rng: Rng,
    released_at: f64,
    polled: Option<Polled>,
    log: Vec<Row>,
}

impl Rig {
    fn new(seed: u64, settings: FilterSettings) -> Self {
        Self {
            stick: SimStick::new(seed),
            filter: DriftFilter::new(settings),
            t: 0.0,
            hz: 66.7,
            jitter: 0.0,
            burst: 0.0,
            stall_until: 0.0,
            last_stamp: 0.0,
            rng: Rng::new(seed ^ 0xABCD),
            released_at: 0.0,
            polled: None,
            log: Vec::new(),
        }
    }

    fn balanced(seed: u64) -> Self {
        Self::new(seed, FilterSettings::default())
    }

    fn xbox(seed: u64, hz: f64, chatty: bool) -> Self {
        let mut rig = Self::balanced(seed);
        rig.hz = hz;
        rig.jitter = 0.0008;
        rig.stick.counts = 32767.0;
        rig.polled = Some(Polled {
            period: 0.004,
            keepalive: 0.016,
            chatty,
            next: 0.0,
            fed: -1.0,
            latest: None,
            fresh: false,
        });
        rig
    }

    fn poll(&mut self, raw: V2) -> V2 {
        let mut p = self.polled.take().expect("lecture par scrutation");
        if p.chatty || p.latest != Some(raw) {
            p.fresh = true;
        }
        p.latest = Some(raw);
        while p.next <= self.t {
            let at = p.next + self.jitter * self.rng.range(-1.0, 1.0) as f64;
            let stamp = at.max(self.last_stamp + 0.0001);
            if p.fresh || stamp - p.fed >= p.keepalive {
                self.filter.process(raw, stamp);
                self.last_stamp = stamp;
                p.fed = stamp;
                p.fresh = false;
            }
            p.next += p.period;
            if self.burst > 0.0 && (self.rng.uniform() as f64) < 0.25 * self.burst {
                p.next += self.rng.range(0.02, 0.06) as f64;
            }
        }
        self.polled = Some(p);
        self.filter.view().out
    }

    fn tick(&mut self) {
        let dt = 1.0 / self.hz;
        let raw = self.stick.step(dt as f32);
        self.t += dt;
        let out = if self.polled.is_some() {
            self.poll(raw)
        } else {
            if self.burst > 0.0
                && self.t >= self.stall_until
                && (self.rng.uniform() as f64) < self.burst
            {
                self.stall_until = self.t + self.rng.range(0.02, 0.06) as f64;
            }
            let arrival =
                self.t.max(self.stall_until) + self.jitter * self.rng.range(-1.0, 1.0) as f64;
            let stamp = arrival.max(self.last_stamp + 0.0001);
            self.last_stamp = stamp;
            self.filter.process(raw, stamp)
        };
        let held = self.stick.held();
        self.log.push(Row {
            t: self.t,
            raw,
            out,
            state: self.filter.view().state,
            held,
            rest_for: if held { 0.0 } else { self.t - self.released_at },
            pos: self.stick.position(),
        });
    }

    fn run(&mut self, secs: f64) {
        let n = (secs * self.hz).round() as usize;
        for _ in 0..n {
            self.tick();
        }
    }

    fn push(&mut self, target: V2, quickness: f32, secs: f64) {
        self.stick.hold(target, quickness);
        self.run(secs);
    }

    fn release(&mut self, secs: f64) {
        if self.stick.held() {
            self.released_at = self.t;
        }
        self.stick.let_go();
        self.run(secs);
    }

    fn flick(&mut self, dir: V2) {
        self.push(dir, 60.0, 0.14);
        self.release(0.7);
    }

    fn warm_up(&mut self) {
        self.run(0.3);
        for dir in [V2::new(1.0, 0.0), V2::new(0.0, 1.0), V2::new(-0.7, -0.7)] {
            self.flick(dir);
        }
    }

    fn since(&self, t0: f64) -> impl Iterator<Item = &Row> {
        self.log.iter().filter(move |r| r.t > t0)
    }

    fn leak(&self, t0: f64, settle: f64) -> (usize, usize) {
        let rest: Vec<&Row> = self
            .since(t0)
            .filter(|r| !r.held && r.rest_for > settle)
            .collect();
        let leaking = rest.iter().filter(|r| r.out != V2::ZERO).count();
        (leaking, rest.len())
    }
}

fn assert_quiet(rig: &Rig, t0: f64, settle: f64) {
    let (leaking, total) = rig.leak(t0, settle);
    assert!(total > 0, "aucun échantillon au repos");
    assert_eq!(
        leaking, 0,
        "{leaking} échantillons non nuls sur {total} au repos"
    );
}

#[test]
fn startup_blocks_drift_without_touching() {
    let mut rig = Rig::balanced(1);
    rig.stick.drift = V2::new(0.2, -0.05);
    rig.run(2.0);
    assert!(rig.since(0.8).all(|r| r.out == V2::ZERO));
    let v = rig.filter.view();
    assert_eq!(v.state, StickState::Released);
    assert!(v.center.dist(V2::new(0.2, -0.05)) < 0.01);
}

#[test]
fn drift_stays_silent_from_the_first_sample() {
    for (seed, noise, drift) in [
        (60u64, 0.0006f32, V2::new(0.2, -0.05)),
        (61, 0.004, V2::new(-0.12, 0.09)),
        (62, 0.0, V2::new(0.03, 0.27)),
    ] {
        let mut rig = Rig::balanced(seed);
        rig.stick.drift = drift;
        rig.stick.noise = noise;
        rig.run(2.5);
        assert!(rig.log.iter().all(|r| r.out == V2::ZERO), "cas {seed}");
        let v = rig.filter.view();
        assert_eq!(v.state, StickState::Released, "cas {seed}");
        assert!(v.cluster_count > 0, "cas {seed}: repos non appris");
        assert!(v.center.dist(drift) < 0.02, "cas {seed}: {:?}", v.center);
    }
    for (seed, hz, chatty) in [(63u64, 125.0, false), (64, 250.0, true)] {
        let mut rig = Rig::xbox(seed, hz, chatty);
        rig.stick.drift = V2::new(0.13, -0.05);
        rig.run(2.5);
        assert!(rig.log.iter().all(|r| r.out == V2::ZERO), "{hz} Hz");
        assert!(rig.filter.view().cluster_count > 0, "{hz} Hz");
    }
}

#[test]
fn a_stick_grabbed_right_after_startup_is_measured_from_where_it_lay() {
    let mut rig = Rig::balanced(65);
    let drift = V2::new(0.15, 0.1);
    rig.stick.drift = drift;
    rig.run(0.2);
    assert_eq!(rig.filter.view().cluster_count, 0);
    let t0 = rig.t;
    rig.push(V2::new(0.2, 0.0), 30.0, 0.35);
    let rows: Vec<&Row> = rig.since(t0).collect();
    let moved = rows.iter().position(|r| r.raw.dist(drift) > 0.12).unwrap();
    let answered = rows.iter().position(|r| r.out.len() > 0.05).unwrap();
    assert!(
        answered <= moved,
        "réponse {answered} après mouvement {moved}"
    );
    let last = rows.last().unwrap();
    assert_eq!(last.state, StickState::Active);
    assert!(last.out.x > 0.1 && last.out.x < 0.22, "{:?}", last.out);
    assert!(last.out.y.abs() < 0.04, "{:?}", last.out);
}

#[test]
fn a_stick_already_pushed_at_startup_passes_at_once() {
    let mut rig = Rig::balanced(66);
    rig.stick.drift = V2::new(0.1, 0.05);
    rig.stick.hold(V2::new(0.8, 0.0), 40.0);
    for _ in 0..200 {
        rig.stick.step(0.005);
    }
    rig.run(0.4);
    assert!(rig.log.iter().all(|r| r.state == StickState::Active));
    assert!(rig.log.iter().all(|r| r.out.x > 0.6));
}

#[test]
fn a_small_tilt_held_at_startup_wakes_up_when_it_moves() {
    let mut rig = Rig::balanced(68);
    rig.stick.hold(V2::new(0.15, 0.0), 40.0);
    for _ in 0..200 {
        rig.stick.step(0.005);
    }
    rig.run(0.3);
    let t0 = rig.t;
    rig.push(V2::new(-0.9, 0.0), 45.0, 0.4);
    let rows: Vec<&Row> = rig.since(t0).collect();
    let moved = rows.iter().position(|r| r.raw.x < 0.0).unwrap();
    let answered = rows.iter().position(|r| r.out.len() > 0.05).unwrap();
    assert!(
        answered <= moved,
        "réponse {answered} après mouvement {moved}"
    );
    assert!(rows.last().unwrap().out.x < -0.85);
    let t1 = rig.t;
    rig.release(1.0);
    let v = rig.filter.view();
    assert_eq!(v.state, StickState::Released);
    assert!(v.center.len() < 0.03, "{:?}", v.center);
    let (leaking, total) = rig.leak(t1, 0.25);
    assert!(total > 0);
    assert_eq!(leaking, 0);
}

#[test]
fn forgetting_keeps_the_drift_silent() {
    let mut rig = Rig::balanced(67);
    rig.stick.drift = V2::new(0.18, -0.07);
    rig.warm_up();
    rig.run(1.0);
    rig.filter.forget();
    assert_eq!(rig.filter.view().cluster_count, 0);
    let t0 = rig.t;
    rig.run(2.0);
    assert!(rig.since(t0).all(|r| r.out == V2::ZERO));
    assert!(rig.filter.view().cluster_count > 0);
}

#[test]
fn learns_steady_drift_from_releases() {
    let mut rig = Rig::balanced(2);
    rig.stick.drift = V2::new(0.14, -0.06);
    rig.push(V2::new(0.8, 0.2), 40.0, 0.5);
    rig.release(1.0);
    let t0 = rig.t;
    for dir in [
        V2::new(1.0, 0.0),
        V2::new(0.0, -1.0),
        V2::new(-1.0, 0.3),
        V2::new(0.5, 0.8),
    ] {
        rig.flick(dir);
    }
    assert_quiet(&rig, t0, 0.15);
    let v = rig.filter.view();
    assert_eq!(v.state, StickState::Released);
    assert!(v.center.dist(V2::new(0.14, -0.06)) < 0.03);
}

#[test]
fn first_release_is_enough_to_learn() {
    let mut rig = Rig::balanced(3);
    rig.stick.drift = V2::new(-0.17, 0.11);
    rig.push(V2::new(0.9, 0.0), 45.0, 0.6);
    rig.release(1.0);
    let last = rig.log.last().unwrap();
    assert_eq!(last.state, StickState::Released);
    let (leaking, _) = rig.leak(0.6, 0.25);
    assert_eq!(leaking, 0);
}

#[test]
fn flick_activates_without_added_latency() {
    let mut rig = Rig::balanced(4);
    rig.stick.drift = V2::new(0.12, 0.05);
    rig.warm_up();
    let rest = rig.filter.view().center;
    let t0 = rig.t;
    rig.push(V2::new(-1.0, 0.0), 60.0, 0.3);
    let rows: Vec<&Row> = rig.since(t0).collect();
    let moved = rows.iter().position(|r| r.raw.dist(rest) > 0.12).unwrap();
    let answered = rows.iter().position(|r| r.out.len() > 0.05).unwrap();
    assert!(
        answered <= moved,
        "réponse {answered} après mouvement {moved}"
    );
    assert!(rows.last().unwrap().out.x < -0.97);
}

#[test]
fn slow_push_starts_smoothly() {
    let mut rig = Rig::balanced(5);
    rig.stick.drift = V2::new(0.1, 0.1);
    rig.warm_up();
    let t0 = rig.t;
    rig.push(V2::new(0.0, 0.6), 5.0, 1.5);
    let rows: Vec<&Row> = rig.since(t0).collect();
    let mut prev = 0.0f32;
    for r in &rows {
        let m = r.out.len();
        assert!(m - prev < 0.06, "saut de sortie {prev} -> {m}");
        prev = m;
    }
    let end = rows.last().unwrap().out;
    assert!(end.y > 0.5 && end.x.abs() < 0.05, "sortie finale {end:?}");
}

#[test]
fn full_scale_is_reachable_around_an_offset_rest() {
    let mut rig = Rig::balanced(6);
    rig.stick.drift = V2::new(0.2, 0.1);
    rig.warm_up();
    for i in 0..8 {
        let a = i as f32 * std::f32::consts::FRAC_PI_4;
        let dir = V2::new(a.cos(), a.sin());
        rig.push(dir, 40.0, 0.5);
        let out = rig.log.last().unwrap().out;
        assert!(out.len() > 0.985, "direction {i}: {out:?}");
        assert!(out.dot(dir) > 0.97, "direction {i}: {out:?}");
        rig.release(0.6);
    }
}

fn hold_survives(tremor: f32, profile: Profile, seed: u64) {
    let mut rig = Rig::new(
        seed,
        FilterSettings {
            profile,
            ..FilterSettings::default()
        },
    );
    rig.stick.drift = V2::new(0.1, -0.02);
    rig.stick.tremor = tremor;
    rig.warm_up();
    let t0 = rig.t;
    rig.push(V2::new(0.13, 0.0), 8.0, 7.0);
    let dropped = rig.since(t0 + 0.8).filter(|r| r.out == V2::ZERO).count();
    assert_eq!(dropped, 0, "sortie coupée pendant un maintien volontaire");
}

#[test]
fn small_hold_is_never_cut_balanced() {
    hold_survives(0.003, Profile::Balanced, 7);
    hold_survives(0.0015, Profile::Balanced, 8);
}

#[test]
fn small_hold_is_never_cut_aggressive() {
    hold_survives(0.003, Profile::Aggressive, 9);
    hold_survives(0.0015, Profile::Aggressive, 10);
}

#[test]
fn quick_reduction_to_a_small_hold_is_not_a_release() {
    for (seed, quickness) in [(11u64, 35.0f32), (12, 50.0), (13, 65.0)] {
        let mut rig = Rig::balanced(seed);
        rig.stick.drift = V2::new(0.08, 0.04);
        rig.warm_up();
        rig.push(V2::new(1.0, 0.0), 45.0, 0.4);
        let t0 = rig.t;
        rig.push(V2::new(0.22, 0.0), quickness, 4.0);
        let dropped = rig.since(t0 + 0.4).filter(|r| r.out == V2::ZERO).count();
        assert_eq!(dropped, 0, "maintien coupé (vivacité {quickness})");
    }
}

#[test]
fn hysteresis_rest_points_are_recognised() {
    let mut rig = Rig::balanced(14);
    rig.stick.drift = V2::new(0.09, 0.12);
    rig.stick.hysteresis = 0.03;
    rig.warm_up();
    let mut dirs = Rng::new(99);
    let t0 = rig.t;
    for _ in 0..14 {
        rig.flick(dirs.direction());
    }
    assert_quiet(&rig, t0, 0.2);
}

#[test]
fn two_rest_positions_are_both_learned() {
    let mut rig = Rig::balanced(15);
    rig.stick.sticky = Some((V2::new(0.0, 1.0), V2::new(0.0, 0.2)));
    rig.run(0.3);
    for _ in 0..3 {
        rig.flick(V2::new(0.0, 1.0));
        rig.flick(V2::new(0.0, -1.0));
    }
    let t0 = rig.t;
    for _ in 0..4 {
        rig.flick(V2::new(0.1, 1.0));
        rig.flick(V2::new(0.2, -1.0));
    }
    assert_quiet(&rig, t0, 0.2);
    assert!(rig.filter.view().cluster_count >= 2);
}

#[test]
fn noisy_stick_stays_quiet_at_rest_and_still_responds() {
    let mut rig = Rig::balanced(16);
    rig.stick.drift = V2::new(0.1, 0.0);
    rig.stick.noise = 0.008;
    rig.warm_up();
    rig.run(4.0);
    let t0 = rig.t;
    rig.run(25.0);
    let (leaking, total) = rig.leak(t0, 0.0);
    assert!(
        (leaking as f32) < 0.004 * total as f32,
        "{leaking}/{total} échantillons bruités ont fui"
    );
    let t1 = rig.t;
    rig.push(V2::new(0.0, -1.0), 45.0, 0.5);
    let rows: Vec<&Row> = rig.since(t1).collect();
    let moved = rows.iter().position(|r| r.pos.len() > 0.3).unwrap();
    let answered = rows.iter().position(|r| r.out.len() > 0.1).unwrap();
    assert!(answered <= moved + 2);
    assert!(rows.last().unwrap().out.y < -0.95);
    assert!(rig.filter.view().smoothing);
}

#[test]
fn spikes_stop_leaking_once_noticed() {
    let mut rig = Rig::balanced(17);
    rig.stick.drift = V2::new(0.05, 0.08);
    rig.stick.glitch_rate = 0.6;
    rig.warm_up();
    rig.run(12.0);
    assert!(rig.filter.view().glitchy);
    let t0 = rig.t;
    rig.run(30.0);
    let (leaking, total) = rig.leak(t0, 0.0);
    assert_eq!(leaking, 0, "{leaking}/{total} pics ont traversé");
}

#[test]
fn drift_jump_while_untouched_recovers() {
    for (profile, limit) in [(Profile::Aggressive, 1.3), (Profile::Balanced, 2.0)] {
        let mut rig = Rig::new(
            18,
            FilterSettings {
                profile,
                ..FilterSettings::default()
            },
        );
        rig.stick.drift = V2::new(0.05, 0.0);
        rig.warm_up();
        rig.run(1.0);
        rig.stick.drift = V2::new(0.16, 0.07);
        let t0 = rig.t;
        rig.run(6.0);
        assert!(
            rig.since(t0 + limit).all(|r| r.out == V2::ZERO),
            "dérive encore présente après {limit}s"
        );
    }
}

#[test]
fn slow_wander_is_tracked_silently() {
    let mut rig = Rig::balanced(19);
    rig.stick.drift = V2::new(0.1, 0.0);
    rig.warm_up();
    let t0 = rig.t;
    for _ in 0..500 {
        rig.stick.drift += V2::new(0.0003, 0.0002);
        rig.tick();
    }
    assert!(rig.since(t0).all(|r| r.out == V2::ZERO));
    assert!(rig.filter.view().center.dist(rig.stick.drift) < 0.02);
}

#[test]
fn snapback_overshoot_is_suppressed() {
    let run = |anti_snapback: bool| {
        let mut rig = Rig::new(
            20,
            FilterSettings {
                anti_snapback,
                ..FilterSettings::default()
            },
        );
        rig.stick.damping = 0.3;
        rig.stick.drift = V2::new(0.06, 0.0);
        rig.warm_up();
        let t0 = rig.t;
        for _ in 0..6 {
            rig.push(V2::new(1.0, 0.0), 50.0, 0.25);
            rig.release(0.6);
        }
        rig.since(t0)
            .filter(|r| !r.held)
            .map(|r| r.out.x)
            .fold(0.0f32, f32::min)
    };
    assert!(run(true) > -0.02, "rebond non filtré: {}", run(true));
    assert!(run(false) < -0.05, "le simulateur ne rebondit pas assez");
}

#[test]
fn fast_reversal_is_not_blocked() {
    let mut rig = Rig::balanced(21);
    rig.stick.drift = V2::new(0.1, 0.05);
    rig.warm_up();
    rig.push(V2::new(1.0, 0.0), 50.0, 0.3);
    let t0 = rig.t;
    rig.push(V2::new(-1.0, 0.0), 60.0, 0.3);
    let rows: Vec<&Row> = rig.since(t0).collect();
    let crossed = rows.iter().position(|r| r.raw.x < -0.4).unwrap();
    let answered = rows.iter().position(|r| r.out.x < -0.3).unwrap();
    assert!(
        answered <= crossed + 1,
        "inversion retardée de {} échantillons",
        answered - crossed
    );
}

#[test]
fn learned_rest_survives_a_restart() {
    let mut rig = Rig::balanced(22);
    rig.stick.drift = V2::new(-0.15, 0.12);
    rig.warm_up();
    for _ in 0..3 {
        rig.flick(V2::new(0.3, -0.9));
    }
    let learned = rig.filter.learned();
    assert!(!learned.clusters.is_empty());
    let json = serde_json::to_string(&learned).unwrap();
    let restored = serde_json::from_str(&json).unwrap();

    let mut next = Rig::balanced(23);
    next.stick.drift = V2::new(-0.15, 0.12);
    next.filter = DriftFilter::with_learned(FilterSettings::default(), &restored);
    next.run(1.0);
    assert!(next.since(0.15).all(|r| r.out == V2::ZERO));
}

#[test]
fn disabled_filter_passes_the_raw_stick() {
    let mut rig = Rig::new(
        24,
        FilterSettings {
            enabled: false,
            ..FilterSettings::default()
        },
    );
    rig.stick.drift = V2::new(0.2, 0.0);
    rig.run(1.5);
    let last = rig.log.last().unwrap();
    assert!(last.out.dist(last.raw) < 1e-6);
    assert!(last.out.x > 0.15);
}

#[test]
fn manual_calibration_learns_or_reports_motion() {
    let mut rig = Rig::balanced(25);
    rig.stick.drift = V2::new(0.22, 0.0);
    rig.push(V2::new(0.5, 0.5), 30.0, 0.4);
    rig.release(0.5);
    rig.filter.calibrate();
    rig.run(0.6);
    assert_eq!(
        rig.filter.take_calibration_outcome(),
        Some(CalibrationOutcome::Learned)
    );
    assert!(rig.filter.view().center.dist(V2::new(0.22, 0.0)) < 0.015);
    let learned = rig.filter.learned();
    assert_eq!(learned.clusters.len(), 1);

    rig.filter.calibrate();
    rig.push(V2::new(-0.8, 0.0), 30.0, 0.5);
    assert_eq!(
        rig.filter.take_calibration_outcome(),
        Some(CalibrationOutcome::Moving)
    );

    let mut far = Rig::balanced(26);
    far.stick.drift = V2::new(0.5, 0.0);
    far.run(0.2);
    far.filter.calibrate();
    far.run(0.6);
    assert_eq!(
        far.filter.take_calibration_outcome(),
        Some(CalibrationOutcome::TooFar)
    );
}

#[test]
fn drift_beyond_the_limit_is_left_alone() {
    let mut rig = Rig::balanced(27);
    rig.stick.drift = V2::new(0.45, 0.0);
    rig.warm_up();
    rig.run(3.0);
    let last = rig.log.last().unwrap();
    assert_ne!(last.state, StickState::Released);
    assert!(last.out.x > 0.3);
}

#[test]
fn pro_controller_rate_with_jitter() {
    let mut rig = Rig::balanced(28);
    rig.hz = 120.0;
    rig.jitter = 0.003;
    rig.stick.drift = V2::new(0.13, -0.09);
    rig.stick.hysteresis = 0.015;
    rig.warm_up();
    let mut dirs = Rng::new(5);
    let t0 = rig.t;
    for _ in 0..10 {
        rig.flick(dirs.direction());
    }
    assert_quiet(&rig, t0, 0.2);
    rig.push(V2::new(0.0, 1.0), 40.0, 0.5);
    assert!(rig.log.last().unwrap().out.y > 0.97);
}

#[test]
fn a_perfectly_still_hold_heals_after_the_next_real_release() {
    let mut rig = Rig::new(
        29,
        FilterSettings {
            profile: Profile::Aggressive,
            ..FilterSettings::default()
        },
    );
    rig.stick.drift = V2::new(0.05, 0.0);
    rig.stick.tremor = 0.0;
    rig.stick.noise = 0.0;
    rig.warm_up();
    rig.push(V2::new(0.2, 0.0), 8.0, 4.0);
    rig.flick(V2::new(0.0, 1.0));
    let v = rig.filter.view();
    let stale = v.clusters[..v.cluster_count]
        .iter()
        .any(|c| c.c.dist(V2::new(0.2, 0.0)) < 0.06);
    assert!(!stale, "un faux point de repos a survécu");
}

fn soak(seed: u64, hz: f64, noise: f32, hysteresis: f32, drift: V2, burst: f64) -> (f32, f32) {
    let mut rig = Rig::balanced(seed);
    rig.hz = hz;
    rig.jitter = 0.002;
    soak_on(rig, seed, noise, hysteresis, drift, burst)
}

fn soak_on(
    mut rig: Rig,
    seed: u64,
    noise: f32,
    hysteresis: f32,
    drift: V2,
    burst: f64,
) -> (f32, f32) {
    let hz = rig.hz;
    rig.burst = burst;
    rig.stick.drift = drift;
    rig.stick.noise = noise;
    rig.stick.hysteresis = hysteresis;
    let mut player = SimPlayer::new(seed + 1000);
    let dt = 1.0 / hz;
    let mut last_held = false;
    for _ in 0..(150.0 * hz) as usize {
        player.drive(&mut rig.stick, rig.t, dt as f32);
        if last_held && !rig.stick.held() {
            rig.released_at = rig.t;
        }
        last_held = rig.stick.held();
        rig.tick();
    }
    let (leaking, rest) = rig.leak(15.0, 0.2);
    let rest_point = drift;
    let holds: Vec<&Row> = rig
        .since(15.0)
        .filter(|r| r.held && (r.raw - rest_point).len() > 0.2)
        .collect();
    let mut cut = 0usize;
    let mut run = 0usize;
    for r in &holds {
        if r.out == V2::ZERO {
            run += 1;
            if run > 3 {
                cut += 1;
            }
        } else {
            run = 0;
        }
    }
    (
        leaking as f32 / rest.max(1) as f32,
        cut as f32 / holds.len().max(1) as f32,
    )
}

#[test]
fn random_play_keeps_rest_silent_and_holds_alive() {
    let cases = [
        (31u64, 66.7, 0.0006f32, 0.008f32, V2::new(0.15, 0.05)),
        (32, 66.7, 0.0006, 0.03, V2::new(-0.2, 0.1)),
        (33, 120.0, 0.001, 0.015, V2::new(0.0, -0.25)),
        (34, 66.7, 0.005, 0.02, V2::new(0.1, 0.1)),
        (35, 66.7, 0.0006, 0.008, V2::ZERO),
    ];
    for (seed, hz, noise, hysteresis, drift) in cases {
        let (leak, cut) = soak(seed, hz, noise, hysteresis, drift, 0.0);
        assert!(
            leak < 0.01,
            "cas {seed}: fuite au repos {:.2} %",
            leak * 100.0
        );
        assert!(
            cut < 0.002,
            "cas {seed}: maintiens coupés {:.2} %",
            cut * 100.0
        );
    }
}

#[test]
fn bursty_delivery_changes_nothing() {
    let cases = [
        (36u64, 66.7, 0.0006f32, 0.008f32, V2::new(0.15, 0.05)),
        (37, 66.7, 0.005, 0.02, V2::new(-0.1, 0.12)),
        (38, 120.0, 0.001, 0.015, V2::new(0.0, -0.25)),
    ];
    for (seed, hz, noise, hysteresis, drift) in cases {
        let (leak, cut) = soak(seed, hz, noise, hysteresis, drift, 0.08);
        assert!(
            leak < 0.01,
            "cas {seed}: fuite au repos {:.2} %",
            leak * 100.0
        );
        assert!(
            cut < 0.002,
            "cas {seed}: maintiens coupés {:.2} %",
            cut * 100.0
        );
    }
}

#[test]
fn a_cut_during_a_still_hold_heals_without_a_phantom() {
    let mut rig = Rig::new(
        39,
        FilterSettings {
            profile: Profile::Aggressive,
            ..FilterSettings::default()
        },
    );
    rig.stick.drift = V2::new(0.1, 0.0);
    rig.stick.noise = 0.006;
    rig.stick.tremor = 0.0;
    rig.warm_up();
    rig.run(1.0);
    let rest = rig.filter.view().center;

    rig.push(V2::new(0.0, 0.25), 70.0, 5.0);
    assert_eq!(
        rig.log.last().unwrap().out,
        V2::ZERO,
        "le maintien immobile aurait dû être coupé"
    );

    rig.push(V2::new(0.0, 0.5), 30.0, 0.4);
    let resumed = rig.log.last().unwrap().out;
    assert!(resumed.y > 0.42, "reprise faussée: {resumed:?}");

    rig.push(V2::new(0.0, 0.25), 70.0, 5.0);
    assert_eq!(
        rig.log.last().unwrap().out,
        V2::ZERO,
        "le second maintien aurait dû être coupé"
    );
    let t0 = rig.t;
    rig.release(0.8);
    let phantom = rig
        .since(t0)
        .filter(|r| r.rest_for > 0.04)
        .map(|r| r.out.len())
        .fold(0.0f32, f32::max);
    assert!(
        phantom < 0.05,
        "impulsion fantôme au relâchement: {phantom}"
    );
    let v = rig.filter.view();
    assert_eq!(v.state, StickState::Released);
    assert!(v.center.dist(rest) < 0.03);
}

#[test]
fn polled_pads_keep_rest_silent_and_holds_alive() {
    let cases = [
        (
            41u64,
            125.0,
            false,
            0.0006f32,
            0.008f32,
            V2::new(0.15, 0.05),
            0.0,
        ),
        (42, 250.0, false, 0.0006, 0.02, V2::new(-0.2, 0.1), 0.0),
        (43, 125.0, true, 0.003, 0.015, V2::new(0.0, -0.25), 0.0),
        (44, 250.0, true, 0.005, 0.02, V2::new(0.1, 0.1), 0.0),
        (45, 100.0, false, 0.0, 0.008, V2::new(0.12, -0.08), 0.0),
        (46, 1000.0, false, 0.001, 0.01, V2::new(-0.1, -0.1), 0.0),
        (47, 125.0, false, 0.0006, 0.008, V2::ZERO, 0.0),
        (48, 125.0, true, 0.002, 0.012, V2::new(0.18, 0.02), 0.08),
        (49, 66.7, false, 0.004, 0.02, V2::new(-0.14, 0.09), 0.0),
    ];
    for (seed, hz, chatty, noise, hysteresis, drift, burst) in cases {
        let rig = Rig::xbox(seed, hz, chatty);
        let (leak, cut) = soak_on(rig, seed, noise, hysteresis, drift, burst);
        assert!(
            leak < 0.01,
            "cas {seed}: fuite au repos {:.2} %",
            leak * 100.0
        );
        assert!(
            cut < 0.002,
            "cas {seed}: maintiens coupés {:.2} %",
            cut * 100.0
        );
    }
}

#[test]
fn polled_pads_answer_a_flick_at_once() {
    for (seed, hz, chatty) in [
        (50u64, 125.0, false),
        (51, 250.0, true),
        (52, 1000.0, false),
    ] {
        let mut rig = Rig::xbox(seed, hz, chatty);
        rig.stick.drift = V2::new(0.12, 0.05);
        rig.warm_up();
        let rest = rig.filter.view().center;
        assert_eq!(rig.filter.view().state, StickState::Released, "{hz} Hz");
        let t0 = rig.t;
        rig.push(V2::new(-1.0, 0.0), 60.0, 0.3);
        let rows: Vec<&Row> = rig.since(t0).collect();
        let moved = rows.iter().position(|r| r.raw.dist(rest) > 0.12).unwrap();
        let answered = rows.iter().position(|r| r.out.len() > 0.05).unwrap();
        let slack = (hz * 0.004).ceil() as usize;
        assert!(
            answered <= moved + slack,
            "{hz} Hz: réponse {answered} après mouvement {moved}"
        );
        assert!(rows.last().unwrap().out.x < -0.97);
    }
}

#[test]
fn polled_pads_learn_from_the_first_release() {
    for (seed, hz) in [(53u64, 125.0), (54, 250.0)] {
        let mut rig = Rig::xbox(seed, hz, false);
        rig.stick.drift = V2::new(-0.17, 0.11);
        rig.push(V2::new(0.9, 0.0), 45.0, 0.6);
        rig.release(1.0);
        let last = rig.log.last().unwrap();
        assert_eq!(last.state, StickState::Released, "{hz} Hz");
        let (leaking, _) = rig.leak(0.6, 0.25);
        assert_eq!(leaking, 0, "{hz} Hz");
        let center = rig.filter.view().center;
        assert!(center.dist(V2::new(-0.17, 0.11)) < 0.03, "{center:?}");
    }
}

#[test]
fn polled_pads_lose_their_snapback() {
    let run = |hz: f64, anti_snapback: bool| {
        let mut rig = Rig::xbox(55, hz, false);
        rig.filter = DriftFilter::new(FilterSettings {
            anti_snapback,
            ..FilterSettings::default()
        });
        rig.stick.damping = 0.3;
        rig.stick.drift = V2::new(0.06, 0.0);
        rig.warm_up();
        let t0 = rig.t;
        for _ in 0..6 {
            rig.push(V2::new(1.0, 0.0), 50.0, 0.25);
            rig.release(0.6);
        }
        rig.since(t0)
            .filter(|r| !r.held)
            .map(|r| r.out.x)
            .fold(0.0f32, f32::min)
    };
    for hz in [125.0, 250.0] {
        let kept = run(hz, true);
        assert!(kept > -0.02, "{hz} Hz: rebond non filtré: {kept}");
        assert!(
            run(hz, false) < -0.05,
            "le simulateur ne rebondit pas assez"
        );
    }
}

#[test]
fn polled_pads_keep_a_small_hold() {
    for (seed, hz, tremor) in [
        (56u64, 125.0, 0.003f32),
        (57, 250.0, 0.0015),
        (58, 125.0, 0.0),
    ] {
        let mut rig = Rig::xbox(seed, hz, false);
        rig.stick.drift = V2::new(0.1, -0.02);
        rig.stick.tremor = tremor;
        rig.warm_up();
        let t0 = rig.t;
        rig.push(V2::new(0.13, 0.0), 8.0, 3.0);
        let dropped = rig.since(t0 + 0.8).filter(|r| r.out == V2::ZERO).count();
        if tremor > 0.0 {
            assert_eq!(dropped, 0, "{hz} Hz: maintien volontaire coupé");
        }
        rig.release(0.8);
        assert_eq!(rig.filter.view().state, StickState::Released);
    }
}
