pub trait Cli {
    fn run(&mut self, command: &str, argument: Option<&str>) -> Option<String>;
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Shield {
    #[default]
    Unavailable,
    Absent,
    Idle,
    Restart,
    Silent,
    Denied,
    Active(usize),
}

pub fn decode(bytes: &[u8]) -> String {
    let zeros = bytes.iter().skip(1).step_by(2).filter(|b| **b == 0).count();
    let wide = bytes.len() >= 2
        && bytes.len().is_multiple_of(2)
        && (bytes.starts_with(&[0xFF, 0xFE]) || zeros * 4 > bytes.len());
    if wide {
        let units: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        String::from_utf16_lossy(&units)
            .trim_start_matches('\u{FEFF}')
            .to_owned()
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

pub fn instance_from_path(path: &str) -> Option<String> {
    let tail = path.rsplit_once("?\\").map_or(path, |(_, tail)| tail);
    let (body, _) = tail.rsplit_once("#{")?;
    let id = body.replace('#', "\\").to_uppercase();
    (id.matches('\\').count() >= 2).then_some(id)
}

fn cloak(output: &str) -> Option<bool> {
    if output.contains("--cloak-on") {
        Some(true)
    } else if output.contains("--cloak-off") {
        Some(false)
    } else {
        None
    }
}

fn allows(listing: &str, exe: &str) -> bool {
    let exe = exe.to_lowercase();
    let start = exe
        .char_indices()
        .rfind(|(_, c)| !c.is_ascii())
        .map_or(0, |(i, c)| i + c.len_utf8());
    let tail = &exe[start..];
    let tail = match tail.as_bytes() {
        [drive, b':', ..] if drive.is_ascii_alphabetic() => &tail[2..],
        _ => tail,
    };
    tail.contains('\\') && listing.to_lowercase().contains(&format!("{tail}\""))
}

fn quoted(id: &str) -> String {
    format!("\"{}\"", id.to_lowercase())
}

struct Session {
    listed: String,
    cloaked: bool,
}

pub struct Hider<C: Cli> {
    cli: C,
    exe: String,
    session: Option<Session>,
    ours: Vec<String>,
    foreign: Vec<String>,
    raised: bool,
}

impl<C: Cli> Hider<C> {
    pub fn new(cli: C, exe: String) -> Self {
        Self {
            cli,
            exe,
            session: None,
            ours: Vec::new(),
            foreign: Vec::new(),
            raised: false,
        }
    }

    pub fn sync(&mut self, enabled: bool, known: &mut Vec<String>, present: &[String]) -> Shield {
        if !enabled {
            return if self.release(known) {
                known.clear();
                Shield::Idle
            } else {
                Shield::Silent
            };
        }
        if self.session.is_none() {
            match self.handshake() {
                Ok(session) => self.session = Some(session),
                Err(shield) => return shield,
            }
        }
        let wanted: Vec<String> = known.iter().chain(present).cloned().collect();
        for id in wanted {
            if self.ours.contains(&id) || self.foreign.contains(&id) {
                continue;
            }
            let listed = self
                .session
                .as_ref()
                .is_some_and(|s| s.listed.contains(&quoted(&id)));
            if listed && !known.contains(&id) {
                self.foreign.push(id);
                continue;
            }
            if !listed && !self.hide(&id) {
                self.session = None;
                return Shield::Silent;
            }
            if !known.contains(&id) {
                known.push(id.clone());
            }
            self.ours.push(id);
        }
        let cloaked = self.session.as_ref().is_some_and(|s| s.cloaked);
        if !self.ours.is_empty() && !cloaked {
            if !self.set_cloak(true) {
                self.session = None;
                return Shield::Silent;
            }
            self.raised = true;
            if let Some(session) = self.session.as_mut() {
                session.cloaked = true;
            }
        }
        Shield::Active(
            present
                .iter()
                .filter(|id| self.ours.contains(id) || self.foreign.contains(id))
                .count(),
        )
    }

    fn cloaked(&mut self) -> Option<bool> {
        self.cli
            .run("--cloak-state", None)
            .as_deref()
            .and_then(cloak)
    }

    fn allowed(&mut self) -> Option<bool> {
        let apps = self.cli.run("--app-list", None)?;
        Some(allows(&apps, &self.exe))
    }

    fn hidden(&mut self) -> Option<String> {
        self.cli
            .run("--dev-list", None)
            .map(|out| out.to_lowercase())
    }

    fn hide(&mut self, id: &str) -> bool {
        self.cli.run("--dev-hide", Some(id)).is_some()
            || self.hidden().is_some_and(|list| list.contains(&quoted(id)))
    }

    fn set_cloak(&mut self, on: bool) -> bool {
        let command = if on { "--cloak-on" } else { "--cloak-off" };
        self.cli.run(command, None).is_some() || self.cloaked() == Some(on)
    }

    fn handshake(&mut self) -> Result<Session, Shield> {
        let cloaked = self.cloaked().ok_or(Shield::Silent)?;
        if self.exe.is_empty() {
            return Err(Shield::Denied);
        }
        if !self.allowed().ok_or(Shield::Silent)? {
            let exe = self.exe.clone();
            let _ = self.cli.run("--app-reg", Some(&exe));
            if self.allowed() != Some(true) {
                return Err(Shield::Denied);
            }
        }
        let listed = self.hidden().ok_or(Shield::Silent)?;
        Ok(Session { listed, cloaked })
    }

    pub fn release(&mut self, extra: &[String]) -> bool {
        let mut targets = self.ours.clone();
        for id in extra {
            if !targets.contains(id) && !self.foreign.contains(id) {
                targets.push(id.clone());
            }
        }
        if targets.is_empty() && !self.raised {
            self.session = None;
            return true;
        }
        let Some(listed) = self.hidden() else {
            return false;
        };
        let mut done = true;
        for id in &targets {
            if self.cli.run("--dev-unhide", Some(id)).is_some() || !listed.contains(&quoted(id)) {
                self.ours.retain(|o| o != id);
            } else {
                done = false;
            }
        }
        if done && self.raised {
            if self.set_cloak(false) {
                self.raised = false;
            } else {
                done = false;
            }
        }
        if done {
            self.session = None;
            self.foreign.clear();
        }
        done
    }
}

pub fn guard<C: Cli>(
    slot: &mut Option<Hider<C>>,
    found: Option<impl FnOnce() -> Hider<C>>,
    enabled: bool,
    restart_due: bool,
    known: &mut Vec<String>,
    present: &[String],
) -> Shield {
    let Some(make) = found else {
        *slot = None;
        known.clear();
        return Shield::Absent;
    };
    if restart_due {
        return if enabled {
            Shield::Restart
        } else {
            Shield::Idle
        };
    }
    if !enabled && known.is_empty() && slot.is_none() {
        return Shield::Idle;
    }
    slot.get_or_insert_with(make).sync(enabled, known, present)
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXE: &str = r"C:\Jeux\EnJoycon.exe";
    const LEFT: &str =
        r"HID\{00001124-0000-1000-8000-00805F9B34FB}_VID&0002057E_PID&2006\8&2C4E5D7&2&0000";
    const RIGHT: &str =
        r"HID\{00001124-0000-1000-8000-00805F9B34FB}_VID&0002057E_PID&2007\8&11AA22B&3&0000";

    #[derive(Default)]
    struct Fake {
        apps: Vec<String>,
        hidden: Vec<String>,
        cloak: bool,
        dead: bool,
        deaf: bool,
        calls: Vec<String>,
    }

    impl Fake {
        fn tail(&self, from: usize) -> Vec<&str> {
            self.calls[from..].iter().map(String::as_str).collect()
        }
    }

    impl Cli for Fake {
        fn run(&mut self, command: &str, argument: Option<&str>) -> Option<String> {
            self.calls.push(match argument {
                Some(a) => format!("{command} {a}"),
                None => command.to_owned(),
            });
            if self.dead {
                return None;
            }
            let arg = argument.unwrap_or_default().to_owned();
            let mut out = String::new();
            match command {
                "--cloak-state" => {
                    out = if self.cloak {
                        "--cloak-on\r\n"
                    } else {
                        "--cloak-off\r\n"
                    }
                    .to_owned();
                }
                "--cloak-on" => self.cloak = true,
                "--cloak-off" => self.cloak = false,
                "--app-reg" => {
                    if self.apps.contains(&arg) {
                        return None;
                    }
                    if !self.deaf {
                        self.apps.push(arg);
                    }
                }
                "--app-list" => {
                    for app in &self.apps {
                        out += &format!("--app-reg \"{app}\"\r\n");
                    }
                }
                "--dev-list" => {
                    for id in &self.hidden {
                        out += &format!("--dev-hide \"{id}\"\r\n");
                    }
                }
                "--dev-hide" => {
                    if self.hidden.contains(&arg) {
                        return None;
                    }
                    self.hidden.push(arg);
                }
                "--dev-unhide" => {
                    if !self.hidden.contains(&arg) {
                        return None;
                    }
                    self.hidden.retain(|h| *h != arg);
                }
                _ => return None,
            }
            Some(out)
        }
    }

    fn hider() -> Hider<Fake> {
        Hider::new(Fake::default(), EXE.to_owned())
    }

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn hides_only_once_the_app_is_allowed() {
        let mut h = hider();
        let mut known = Vec::new();
        let shield = h.sync(true, &mut known, &ids(&[LEFT]));
        assert_eq!(shield, Shield::Active(1));
        assert_eq!(
            h.cli.tail(0),
            vec![
                "--cloak-state".to_owned(),
                "--app-list".to_owned(),
                format!("--app-reg {EXE}"),
                "--app-list".to_owned(),
                "--dev-list".to_owned(),
                format!("--dev-hide {LEFT}"),
                "--cloak-on".to_owned(),
            ]
        );
        assert_eq!(h.cli.hidden, ids(&[LEFT]));
        assert!(h.cli.cloak);
        assert_eq!(known, ids(&[LEFT]));
    }

    #[test]
    fn a_later_session_does_not_register_or_hide_twice() {
        let mut h = hider();
        h.cli.apps = ids(&[EXE]);
        h.cli.hidden = ids(&[LEFT]);
        h.cli.cloak = true;
        let mut known = ids(&[LEFT]);
        assert_eq!(h.sync(true, &mut known, &ids(&[LEFT])), Shield::Active(1));
        assert_eq!(
            h.cli.tail(0),
            vec!["--cloak-state", "--app-list", "--dev-list"]
        );
        assert!(h.release(&[]));
        assert!(h.cli.hidden.is_empty());
        assert!(h.cli.cloak);
    }

    #[test]
    fn hides_nothing_when_the_registration_did_not_stick() {
        let mut h = hider();
        h.cli.deaf = true;
        let mut known = Vec::new();
        assert_eq!(h.sync(true, &mut known, &ids(&[LEFT])), Shield::Denied);
        assert!(h.cli.hidden.is_empty());
        assert!(!h.cli.cloak);
        assert!(known.is_empty());

        let mut nameless = Hider::new(Fake::default(), String::new());
        assert_eq!(
            nameless.sync(true, &mut known, &ids(&[LEFT])),
            Shield::Denied
        );
        assert!(nameless.cli.hidden.is_empty());
    }

    #[test]
    fn a_steady_state_spawns_nothing() {
        let mut h = hider();
        let mut known = Vec::new();
        h.sync(true, &mut known, &ids(&[LEFT]));
        let calls = h.cli.calls.len();
        assert_eq!(h.sync(true, &mut known, &ids(&[LEFT])), Shield::Active(1));
        assert_eq!(h.sync(true, &mut known, &[]), Shield::Active(0));
        assert_eq!(h.cli.calls.len(), calls);

        assert_eq!(
            h.sync(true, &mut known, &ids(&[LEFT, RIGHT])),
            Shield::Active(2)
        );
        assert_eq!(h.cli.tail(calls), vec![format!("--dev-hide {RIGHT}")]);
        assert_eq!(known, ids(&[LEFT, RIGHT]));
    }

    #[test]
    fn known_controllers_are_hidden_before_they_connect() {
        let mut h = hider();
        let mut known = ids(&[LEFT]);
        assert_eq!(h.sync(true, &mut known, &[]), Shield::Active(0));
        assert_eq!(h.cli.hidden, ids(&[LEFT]));
        assert!(h.cli.cloak);
    }

    #[test]
    fn turning_it_off_puts_everything_back() {
        let mut h = hider();
        let mut known = Vec::new();
        h.sync(true, &mut known, &ids(&[LEFT, RIGHT]));
        let calls = h.cli.calls.len();
        assert_eq!(
            h.sync(false, &mut known, &ids(&[LEFT, RIGHT])),
            Shield::Idle
        );
        assert_eq!(
            h.cli.tail(calls),
            vec![
                "--dev-list".to_owned(),
                format!("--dev-unhide {LEFT}"),
                format!("--dev-unhide {RIGHT}"),
                "--cloak-off".to_owned(),
            ]
        );
        assert!(h.cli.hidden.is_empty());
        assert!(!h.cli.cloak);
        assert!(known.is_empty());

        let calls = h.cli.calls.len();
        assert_eq!(h.sync(false, &mut known, &ids(&[LEFT])), Shield::Idle);
        assert_eq!(h.cli.calls.len(), calls);
    }

    #[test]
    fn closing_shows_the_controllers_again_but_remembers_them() {
        let mut h = hider();
        let mut known = Vec::new();
        h.sync(true, &mut known, &ids(&[LEFT]));
        assert!(h.release(&[]));
        assert!(h.cli.hidden.is_empty());
        assert!(!h.cli.cloak);
        assert_eq!(known, ids(&[LEFT]));
    }

    #[test]
    fn entries_the_user_made_are_left_alone() {
        let mut h = hider();
        h.cli.hidden = ids(&[LEFT]);
        h.cli.cloak = true;
        let mut known = Vec::new();
        assert_eq!(
            h.sync(true, &mut known, &ids(&[LEFT, RIGHT])),
            Shield::Active(2)
        );
        assert_eq!(known, ids(&[RIGHT]));
        assert!(!h.cli.calls.contains(&format!("--dev-hide {LEFT}")));

        assert_eq!(
            h.sync(false, &mut known, &ids(&[LEFT, RIGHT])),
            Shield::Idle
        );
        assert_eq!(h.cli.hidden, ids(&[LEFT]));
        assert!(h.cli.cloak);
    }

    #[test]
    fn leftovers_from_a_crash_are_cleaned_when_turned_off() {
        let mut h = hider();
        h.cli.hidden = ids(&[LEFT]);
        h.cli.cloak = true;
        let mut known = ids(&[LEFT, RIGHT]);
        assert_eq!(h.sync(false, &mut known, &[]), Shield::Idle);
        assert!(h.cli.hidden.is_empty());
        assert!(known.is_empty());
        assert!(h.cli.cloak);
    }

    #[test]
    fn a_silent_cli_is_reported_then_recovered() {
        let mut h = hider();
        h.cli.dead = true;
        let mut known = Vec::new();
        assert_eq!(h.sync(true, &mut known, &ids(&[LEFT])), Shield::Silent);
        assert!(known.is_empty());
        h.cli.dead = false;
        assert_eq!(h.sync(true, &mut known, &ids(&[LEFT])), Shield::Active(1));

        h.cli.dead = true;
        assert_eq!(h.sync(false, &mut known, &ids(&[LEFT])), Shield::Silent);
        assert_eq!(known, ids(&[LEFT]));
        h.cli.dead = false;
        assert_eq!(h.sync(false, &mut known, &ids(&[LEFT])), Shield::Idle);
        assert!(h.cli.hidden.is_empty());
    }

    #[test]
    fn the_guard_waits_for_hidhide_and_for_the_restart() {
        let absent: Option<fn() -> Hider<Fake>> = None;
        let mut slot = Some(hider());
        let mut known = ids(&[LEFT]);
        assert_eq!(
            guard(&mut slot, absent, true, false, &mut known, &ids(&[LEFT])),
            Shield::Absent
        );
        assert!(slot.is_none());
        assert!(known.is_empty());

        let unused = || -> Hider<Fake> { panic!("aucun appel attendu") };
        assert_eq!(
            guard(
                &mut slot,
                Some(unused),
                true,
                true,
                &mut known,
                &ids(&[LEFT])
            ),
            Shield::Restart
        );
        assert_eq!(
            guard(
                &mut slot,
                Some(unused),
                false,
                true,
                &mut known,
                &ids(&[LEFT])
            ),
            Shield::Idle
        );
        assert_eq!(
            guard(
                &mut slot,
                Some(unused),
                false,
                false,
                &mut known,
                &ids(&[LEFT])
            ),
            Shield::Idle
        );
        assert!(slot.is_none());
        assert!(known.is_empty());

        assert_eq!(
            guard(
                &mut slot,
                Some(hider),
                true,
                false,
                &mut known,
                &ids(&[LEFT])
            ),
            Shield::Active(1)
        );
        assert_eq!(known, ids(&[LEFT]));
        assert_eq!(
            guard(
                &mut slot,
                Some(unused),
                true,
                false,
                &mut known,
                &ids(&[LEFT])
            ),
            Shield::Active(1)
        );
        assert_eq!(
            guard(&mut slot, Some(unused), false, false, &mut known, &[]),
            Shield::Idle
        );
        assert!(slot.as_ref().is_some_and(|h| h.cli.hidden.is_empty()));
        assert!(known.is_empty());
    }

    #[test]
    fn the_guard_cleans_what_a_crash_left_hidden() {
        let crashed = || {
            let mut h = hider();
            h.cli.apps = ids(&[EXE]);
            h.cli.hidden = ids(&[LEFT]);
            h.cli.cloak = true;
            h
        };
        let mut slot = None;
        let mut known = ids(&[LEFT]);
        assert_eq!(
            guard(&mut slot, Some(crashed), false, false, &mut known, &[]),
            Shield::Idle
        );
        assert!(slot.as_ref().is_some_and(|h| h.cli.hidden.is_empty()));
        assert!(known.is_empty());
    }

    #[test]
    fn reads_what_the_cli_prints() {
        assert_eq!(cloak("--cloak-on\r\n"), Some(true));
        assert_eq!(cloak("--cloak-off"), Some(false));
        assert_eq!(cloak("erreur"), None);

        let wide: Vec<u8> = "--cloak-on\r\n"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(decode(&wide), "--cloak-on\r\n");
        let mut marked = vec![0xFF, 0xFE];
        marked.extend(&wide);
        assert_eq!(decode(&marked), "--cloak-on\r\n");
        assert_eq!(decode(b"--cloak-off\r\n"), "--cloak-off\r\n");
        assert_eq!(decode(b""), "");
    }

    #[test]
    fn recognises_its_own_entry_in_the_application_list() {
        let listing =
            "--app-reg \"C:\\Tools\\UCR\\UCR.exe\"\r\n--app-reg \"c:\\jeux\\ENJOYCON.exe\"\r\n";
        assert!(allows(listing, EXE));
        assert!(allows(
            "--app-reg \"\\Device\\HarddiskVolume3\\Jeux\\EnJoycon.exe\"",
            EXE
        ));
        assert!(!allows(listing, r"C:\Autre\EnJoycon.exe"));
        assert!(!allows("", EXE));
        assert!(allows(
            "--app-reg \"C:\\Users\\R?mi\\Bureau\\EnJoycon.exe\"",
            r"C:\Users\Rémi\Bureau\EnJoycon.exe"
        ));
        assert!(!allows(
            "--app-reg \"C:\\Jeux\\?t?.exe\"",
            r"C:\Jeux\été.exe"
        ));
    }

    #[test]
    fn derives_the_instance_path_from_the_interface_path() {
        assert_eq!(
            instance_from_path(
                r"\\?\HID#{00001124-0000-1000-8000-00805f9b34fb}_VID&0002057e_PID&2006#8&2c4e5d7&2&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}"
            )
            .as_deref(),
            Some(LEFT)
        );
        assert_eq!(
            instance_from_path(
                r"\\?\hid#vid_057e&pid_2009#7&1a2b3c&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}"
            )
            .as_deref(),
            Some(r"HID\VID_057E&PID_2009\7&1A2B3C&0&0000")
        );
        assert_eq!(instance_from_path("/dev/hidraw3"), None);
        assert_eq!(instance_from_path(r"\\?\HID#{4d1e55b2}"), None);
    }
}
