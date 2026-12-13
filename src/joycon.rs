use crate::filter::V2;

pub const VENDOR_NINTENDO: u16 = 0x057E;
pub const PRODUCT_JOYCON_L: u16 = 0x2006;
pub const PRODUCT_JOYCON_R: u16 = 0x2007;
pub const PRODUCT_PRO: u16 = 0x2009;

pub const REPORT_LEN: usize = 49;
pub const SUB_DEVICE_INFO: u8 = 0x02;
pub const SUB_SPI_READ: u8 = 0x10;
pub const SUB_INPUT_MODE: u8 = 0x03;
pub const SUB_PLAYER_LIGHTS: u8 = 0x30;
pub const MODE_FULL: u8 = 0x30;
pub const MODE_SIMPLE: u8 = 0x3F;

pub const SPI_FACTORY_STICKS: u32 = 0x603D;
pub const SPI_COLORS: u32 = 0x6050;
pub const SPI_USER_STICKS: u32 = 0x8010;

const RUMBLE_NEUTRAL: [u8; 8] = [0x00, 0x01, 0x40, 0x40, 0x00, 0x01, 0x40, 0x40];
const USER_MAGIC: [u8; 2] = [0xB2, 0xA1];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    JoyConL,
    JoyConR,
    Pro,
}

impl Kind {
    pub fn from_product(id: u16) -> Option<Self> {
        match id {
            PRODUCT_JOYCON_L => Some(Kind::JoyConL),
            PRODUCT_JOYCON_R => Some(Kind::JoyConR),
            PRODUCT_PRO => Some(Kind::Pro),
            _ => None,
        }
    }

    pub fn has_left_stick(self) -> bool {
        self != Kind::JoyConR
    }

    pub fn has_right_stick(self) -> bool {
        self != Kind::JoyConL
    }

    pub fn default_body(self) -> [u8; 3] {
        match self {
            Kind::JoyConL => [0x0A, 0xB9, 0xE6],
            Kind::JoyConR => [0xFF, 0x3C, 0x28],
            Kind::Pro => [0x32, 0x32, 0x32],
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Buttons(pub u32);

impl Buttons {
    pub const Y: u32 = 1 << 0;
    pub const X: u32 = 1 << 1;
    pub const B: u32 = 1 << 2;
    pub const A: u32 = 1 << 3;
    pub const SR_R: u32 = 1 << 4;
    pub const SL_R: u32 = 1 << 5;
    pub const R: u32 = 1 << 6;
    pub const ZR: u32 = 1 << 7;
    pub const MINUS: u32 = 1 << 8;
    pub const PLUS: u32 = 1 << 9;
    pub const STICK_R: u32 = 1 << 10;
    pub const STICK_L: u32 = 1 << 11;
    pub const HOME: u32 = 1 << 12;
    pub const CAPTURE: u32 = 1 << 13;
    pub const DOWN: u32 = 1 << 16;
    pub const UP: u32 = 1 << 17;
    pub const RIGHT: u32 = 1 << 18;
    pub const LEFT: u32 = 1 << 19;
    pub const SR_L: u32 = 1 << 20;
    pub const SL_L: u32 = 1 << 21;
    pub const L: u32 = 1 << 22;
    pub const ZL: u32 = 1 << 23;

    pub fn has(self, mask: u32) -> bool {
        self.0 & mask != 0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StickCal {
    pub center: (u16, u16),
    pub below: (u16, u16),
    pub above: (u16, u16),
}

impl StickCal {
    pub const FALLBACK: StickCal = StickCal {
        center: (2048, 2048),
        below: (1200, 1200),
        above: (1200, 1200),
    };

    fn unpack(raw: &[u8]) -> [u16; 6] {
        let pair = |b: &[u8]| {
            (
                ((b[1] as u16) << 8) & 0xF00 | b[0] as u16,
                ((b[2] as u16) << 4) | (b[1] as u16 >> 4),
            )
        };
        let (a, b) = pair(&raw[0..3]);
        let (c, d) = pair(&raw[3..6]);
        let (e, f) = pair(&raw[6..9]);
        [a, b, c, d, e, f]
    }

    fn checked(self) -> Option<Self> {
        let centre_ok = |v: u16| (0x300..=0xD00).contains(&v);
        let span_ok = |v: u16| (0x180..=0xA00).contains(&v);
        let ok = centre_ok(self.center.0)
            && centre_ok(self.center.1)
            && span_ok(self.below.0)
            && span_ok(self.below.1)
            && span_ok(self.above.0)
            && span_ok(self.above.1);
        ok.then_some(self)
    }

    pub fn parse_left(raw: &[u8]) -> Option<Self> {
        if raw.len() < 9 {
            return None;
        }
        let v = Self::unpack(raw);
        StickCal {
            above: (v[0], v[1]),
            center: (v[2], v[3]),
            below: (v[4], v[5]),
        }
        .checked()
    }

    pub fn parse_right(raw: &[u8]) -> Option<Self> {
        if raw.len() < 9 {
            return None;
        }
        let v = Self::unpack(raw);
        StickCal {
            center: (v[0], v[1]),
            below: (v[2], v[3]),
            above: (v[4], v[5]),
        }
        .checked()
    }

    pub fn normalize(&self, raw: (u16, u16)) -> V2 {
        let axis = |value: u16, center: u16, below: u16, above: u16| {
            let d = value as f32 - center as f32;
            let span = if d >= 0.0 { above } else { below };
            (d / span.max(1) as f32).clamp(-1.25, 1.25)
        };
        V2::new(
            axis(raw.0, self.center.0, self.below.0, self.above.0),
            axis(raw.1, self.center.1, self.below.1, self.above.1),
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Calibration {
    pub left: StickCal,
    pub right: StickCal,
}

impl Calibration {
    pub const FALLBACK: Calibration = Calibration {
        left: StickCal::FALLBACK,
        right: StickCal::FALLBACK,
    };

    pub fn from_spi(factory: Option<&[u8]>, user: Option<&[u8]>) -> Self {
        let mut cal = Self::FALLBACK;
        if let Some(f) = factory.filter(|f| f.len() >= 18) {
            if let Some(left) = StickCal::parse_left(&f[0..9]) {
                cal.left = left;
            }
            if let Some(right) = StickCal::parse_right(&f[9..18]) {
                cal.right = right;
            }
        }
        if let Some(u) = user.filter(|u| u.len() >= 22) {
            if u[0..2] == USER_MAGIC {
                if let Some(left) = StickCal::parse_left(&u[2..11]) {
                    cal.left = left;
                }
            }
            if u[11..13] == USER_MAGIC {
                if let Some(right) = StickCal::parse_right(&u[13..22]) {
                    cal.right = right;
                }
            }
        }
        cal
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InputReport {
    pub buttons: Buttons,
    pub left: (u16, u16),
    pub right: (u16, u16),
    pub battery: u8,
    pub charging: bool,
}

fn stick(data: &[u8]) -> (u16, u16) {
    (
        data[0] as u16 | ((data[1] as u16 & 0x0F) << 8),
        (data[1] as u16 >> 4) | ((data[2] as u16) << 4),
    )
}

pub fn parse_input(report: &[u8]) -> Option<InputReport> {
    if report.len() < 12 || !matches!(report[0], 0x21 | 0x30 | 0x31 | 0x32 | 0x33) {
        return None;
    }
    let level = report[2] >> 4;
    Some(InputReport {
        buttons: Buttons(report[3] as u32 | (report[4] as u32) << 8 | (report[5] as u32) << 16),
        left: stick(&report[6..9]),
        right: stick(&report[9..12]),
        battery: (level >> 1).min(4),
        charging: level & 1 != 0,
    })
}

pub fn subcommand(counter: u8, id: u8, args: &[u8]) -> [u8; REPORT_LEN] {
    let mut buf = [0u8; REPORT_LEN];
    buf[0] = 0x01;
    buf[1] = counter & 0x0F;
    buf[2..10].copy_from_slice(&RUMBLE_NEUTRAL);
    buf[10] = id;
    let n = args.len().min(REPORT_LEN - 11);
    buf[11..11 + n].copy_from_slice(&args[..n]);
    buf
}

pub fn spi_read_args(address: u32, len: u8) -> [u8; 5] {
    let a = address.to_le_bytes();
    [a[0], a[1], a[2], a[3], len]
}

pub fn subcommand_reply(report: &[u8], id: u8) -> Option<&[u8]> {
    if report.len() < 15 || report[0] != 0x21 || report[14] != id || report[13] & 0x80 == 0 {
        return None;
    }
    Some(&report[15..])
}

pub fn spi_reply(report: &[u8], address: u32, len: u8) -> Option<&[u8]> {
    let data = subcommand_reply(report, SUB_SPI_READ)?;
    let n = len as usize;
    if data.len() < 5 + n || data[0..4] != address.to_le_bytes() || data[4] != len {
        return None;
    }
    Some(&data[5..5 + n])
}

pub fn body_color(colors: Option<&[u8]>, kind: Kind) -> [u8; 3] {
    match colors {
        Some(c) if c.len() >= 3 => {
            let rgb = [c[0], c[1], c[2]];
            if rgb == [0xFF; 3] || rgb == [0x00; 3] {
                kind.default_body()
            } else {
                rgb
            }
        }
        _ => kind.default_body(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_sticks_and_buttons() {
        let mut r = [0u8; 49];
        r[0] = 0x30;
        r[2] = 0x8E;
        r[3] = 0x08 | 0x80;
        r[4] = 0x02 | 0x10;
        r[5] = 0x02 | 0x40;
        r[6..9].copy_from_slice(&[0xAB, 0xC8, 0x7D]);
        r[9..12].copy_from_slice(&[0x00, 0x08, 0x80]);
        let input = parse_input(&r).unwrap();
        assert_eq!(input.left, (0x8AB, 0x7DC));
        assert_eq!(input.right, (0x800, 0x800));
        assert!(input.buttons.has(Buttons::A));
        assert!(input.buttons.has(Buttons::ZR));
        assert!(input.buttons.has(Buttons::PLUS));
        assert!(input.buttons.has(Buttons::HOME));
        assert!(input.buttons.has(Buttons::UP));
        assert!(input.buttons.has(Buttons::L));
        assert!(!input.buttons.has(Buttons::B));
        assert_eq!(input.battery, 4);
        assert!(!input.charging);
        assert!(parse_input(&[0x3F, 0, 0]).is_none());
    }

    #[test]
    fn decodes_user_calibration_from_a_real_dump() {
        let mut user = [0xFFu8; 22];
        user[11..22].copy_from_slice(&[
            0xB2, 0xA1, 0xC6, 0xF8, 0x71, 0x68, 0x84, 0x42, 0xA3, 0x54, 0x42,
        ]);
        let cal = Calibration::from_spi(None, Some(&user));
        assert_eq!(cal.left, StickCal::FALLBACK);
        assert_eq!(cal.right.center, (0x8C6, 0x71F));
        assert_eq!(cal.right.below, (0x468, 0x428));
        assert_eq!(cal.right.above, (0x4A3, 0x425));
        let n = cal.right.normalize((0x8C6 + 0x4A3, 0x71F - 0x428));
        assert!((n.x - 1.0).abs() < 1e-5 && (n.y + 1.0).abs() < 1e-5);
        assert_eq!(cal.right.normalize((0x8C6, 0x71F)), V2::ZERO);
    }

    #[test]
    fn left_and_right_layouts_differ() {
        let raw = [0xF7, 0x44, 0x42, 0x9F, 0x07, 0x8A, 0x10, 0x95, 0x47];
        let left = StickCal::parse_left(&raw).unwrap();
        assert_eq!(left.above, (0x4F7, 0x424));
        assert_eq!(left.center, (0x79F, 0x8A0));
        assert_eq!(left.below, (0x510, 0x479));
        assert!(StickCal::parse_left(&[0xFF; 9]).is_none());
        assert!(StickCal::parse_right(&[0x00; 9]).is_none());
    }

    #[test]
    fn builds_and_matches_subcommands() {
        let out = subcommand(0x1B, SUB_SPI_READ, &spi_read_args(0x6080, 0x18));
        assert_eq!(out[0], 0x01);
        assert_eq!(out[1], 0x0B);
        assert_eq!(&out[2..10], &RUMBLE_NEUTRAL);
        assert_eq!(&out[10..16], &[0x10, 0x80, 0x60, 0x00, 0x00, 0x18]);

        let mut reply = [0u8; 49];
        reply[0] = 0x21;
        reply[13] = 0x90;
        reply[14] = 0x10;
        reply[15..20].copy_from_slice(&[0x50, 0x60, 0x00, 0x00, 0x06]);
        reply[20..26].copy_from_slice(&[0x0A, 0xB9, 0xE6, 0x00, 0x1E, 0x1E]);
        let data = spi_reply(&reply, SPI_COLORS, 6).unwrap();
        assert_eq!(body_color(Some(data), Kind::JoyConR), [0x0A, 0xB9, 0xE6]);
        assert!(spi_reply(&reply, SPI_FACTORY_STICKS, 6).is_none());
        reply[13] = 0x00;
        assert!(spi_reply(&reply, SPI_COLORS, 6).is_none());
        assert_eq!(
            body_color(Some(&[0xFF; 6]), Kind::JoyConR),
            [0xFF, 0x3C, 0x28]
        );
    }
}
