use crate::filter::V2;
use std::f32::consts::TAU;

const SUBSTEP: f32 = 0.0005;
const SPRING_HZ: f32 = 22.0;
const COUNTS: f32 = 1400.0;

pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    pub fn uniform(&mut self) -> f32 {
        (self.next_u64() >> 40) as f32 / (1u64 << 24) as f32
    }

    pub fn range(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * self.uniform()
    }

    pub fn gauss(&mut self) -> f32 {
        let u = self.uniform().max(1e-7);
        (-2.0 * u.ln()).sqrt() * (TAU * self.uniform()).cos()
    }

    pub fn direction(&mut self) -> V2 {
        let a = self.range(0.0, TAU);
        V2::new(a.cos(), a.sin())
    }
}

pub struct SimStick {
    pub drift: V2,
    pub noise: f32,
    pub hysteresis: f32,
    pub sticky: Option<(V2, V2)>,
    pub glitch_rate: f32,
    pub wander: f32,
    pub tremor: f32,
    pub damping: f32,
    pub counts: f32,
    pos: V2,
    vel: V2,
    thumb: Option<(V2, f32)>,
    thumb_pos: V2,
    thumb_vel: V2,
    rest: V2,
    wobble: V2,
    clock: f32,
    rng: Rng,
}

impl SimStick {
    pub fn new(seed: u64) -> Self {
        Self {
            drift: V2::ZERO,
            noise: 0.0006,
            hysteresis: 0.008,
            sticky: None,
            glitch_rate: 0.0,
            wander: 0.0,
            tremor: 0.003,
            damping: 0.6,
            counts: COUNTS,
            pos: V2::ZERO,
            vel: V2::ZERO,
            thumb: None,
            thumb_pos: V2::ZERO,
            thumb_vel: V2::ZERO,
            rest: V2::ZERO,
            wobble: V2::ZERO,
            clock: 0.0,
            rng: Rng::new(seed),
        }
    }

    #[cfg(test)]
    pub fn held(&self) -> bool {
        self.thumb.is_some()
    }

    #[cfg(test)]
    pub fn position(&self) -> V2 {
        self.pos
    }

    pub fn hold(&mut self, target: V2, quickness: f32) {
        if self.thumb.is_none() {
            self.thumb_pos = self.pos;
            self.thumb_vel = V2::ZERO;
        }
        self.thumb = Some((target.clamp_len(1.0), quickness));
    }

    pub fn let_go(&mut self) {
        if self.thumb.take().is_none() {
            return;
        }
        let l = self.pos.len();
        let dir = if l > 0.03 {
            self.pos * (1.0 / l)
        } else {
            V2::ZERO
        };
        self.rest = dir * (self.hysteresis * self.rng.range(0.4, 1.0));
        if let Some((towards, offset)) = self.sticky {
            if dir.dot(towards) > 0.6 {
                self.rest += offset;
            }
        }
        self.vel = self.thumb_vel;
    }

    pub fn step(&mut self, dt: f32) -> V2 {
        let steps = (dt / SUBSTEP).ceil().max(1.0) as u32;
        let h = dt / steps as f32;
        for _ in 0..steps {
            self.clock += h;
            match self.thumb {
                Some((target, quickness)) => {
                    let w = quickness;
                    let acc = (target - self.thumb_pos) * (w * w) - self.thumb_vel * (2.0 * w);
                    self.thumb_vel += acc * h;
                    self.thumb_pos += self.thumb_vel * h;
                    let kick = V2::new(self.rng.gauss(), self.rng.gauss())
                        * (self.tremor * h.sqrt() * 2.4);
                    self.wobble += self.wobble * (-h / 0.35) + kick;
                    let grip = 0.5 + self.thumb_pos.len();
                    let shake = V2::new(
                        (TAU * 9.0 * self.clock).sin()
                            + 0.6 * (TAU * 11.5 * self.clock + 1.3).sin(),
                        (TAU * 9.7 * self.clock + 0.7).sin()
                            + 0.6 * (TAU * 12.1 * self.clock).sin(),
                    ) * (self.tremor * 0.6 * grip);
                    self.pos = (self.thumb_pos + self.wobble + shake).clamp_len(1.0);
                    self.vel = self.thumb_vel;
                }
                None => {
                    let w = TAU * SPRING_HZ;
                    let acc =
                        (self.rest - self.pos) * (w * w) - self.vel * (2.0 * self.damping * w);
                    self.vel += acc * h;
                    self.pos += self.vel * h;
                    self.pos = self.pos.clamp_len(1.0);
                }
            }
        }
        if self.wander > 0.0 {
            self.drift += V2::new(self.rng.gauss(), self.rng.gauss()) * (self.wander * dt.sqrt());
        }
        self.read(dt)
    }

    fn read(&mut self, dt: f32) -> V2 {
        let fade = (1.0 - self.pos.len()).max(0.0).powf(1.5);
        let mut s =
            self.pos + self.drift * fade + V2::new(self.rng.gauss(), self.rng.gauss()) * self.noise;
        if self.glitch_rate > 0.0 && self.rng.uniform() < self.glitch_rate * dt {
            s = self.rng.direction() * self.rng.range(0.45, 1.0);
        }
        V2::new(
            (s.x * self.counts).round() / self.counts,
            (s.y * self.counts).round() / self.counts,
        )
        .clamp_len(1.15)
    }
}

enum Act {
    Rest,
    Hold,
    Sweep { radius: f32, angle: f32, rate: f32 },
}

pub struct SimPlayer {
    rng: Rng,
    act: Act,
    until: f64,
}

impl SimPlayer {
    pub fn new(seed: u64) -> Self {
        Self {
            rng: Rng::new(seed),
            act: Act::Rest,
            until: 1.2,
        }
    }

    pub fn pause(&mut self, until: f64) {
        self.act = Act::Rest;
        self.until = until;
    }

    pub fn drive(&mut self, stick: &mut SimStick, t: f64, dt: f32) {
        if let Act::Sweep {
            radius,
            angle,
            rate,
        } = &mut self.act
        {
            *angle += *rate * dt;
            stick.hold(V2::new(angle.cos(), angle.sin()) * *radius, 30.0);
        }
        if t < self.until {
            return;
        }
        let roll = self.rng.uniform();
        match self.act {
            Act::Rest => {
                if roll < 0.7 {
                    let target = self.rng.direction() * self.rng.range(0.25, 1.0);
                    stick.hold(target, self.rng.range(22.0, 55.0));
                    self.act = Act::Hold;
                    self.until = t + self.rng.range(0.25, 1.3) as f64;
                } else {
                    let d = self.rng.direction();
                    self.act = Act::Sweep {
                        radius: self.rng.range(0.5, 1.0),
                        angle: d.y.atan2(d.x),
                        rate: self.rng.range(3.0, 7.0) * if roll < 0.85 { 1.0 } else { -1.0 },
                    };
                    self.until = t + self.rng.range(0.8, 2.0) as f64;
                }
            }
            Act::Hold | Act::Sweep { .. } => {
                if roll < 0.3 {
                    let target = self.rng.direction() * self.rng.range(0.15, 1.0);
                    stick.hold(target, self.rng.range(18.0, 45.0));
                    self.act = Act::Hold;
                    self.until = t + self.rng.range(0.2, 1.0) as f64;
                } else {
                    stick.let_go();
                    self.act = Act::Rest;
                    self.until = t + self.rng.range(0.6, 2.6) as f64;
                }
            }
        }
    }
}
