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
    Inverted,
    Active(usize),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ledger {
    pub hidden: Vec<String>,
    pub raised: bool,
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

fn flag(output: &str, on: &str, off: &str) -> Option<bool> {
    if output.contains(on) {
        Some(true)
    } else if output.contains(off) {
        Some(false)
    } else {
        None
    }
}

fn cloak(output: &str) -> Option<bool> {
    flag(output, "--cloak-on", "--cloak-off")
}

fn entries(listing: &str) -> impl Iterator<Item = &str> {
    listing.lines().filter_map(|line| {
        let (_, rest) = line.split_once('"')?;
        let (entry, _) = rest.rsplit_once('"')?;
        Some(entry)
    })
}

fn garbled(c: &char) -> bool {
    *c == '?' || !c.is_ascii()
}

fn same_path(entry: &str, path: &str) -> bool {
    let mut entry = entry.chars().peekable();
    let mut path = path.chars().peekable();
    loop {
        match path.next() {
            None => return entry.next().is_none(),
            Some(c) if c.is_ascii() => {
                if !entry.next().is_some_and(|e| e.eq_ignore_ascii_case(&c)) {
                    return false;
                }
            }
            Some(_) => {
                while path.next_if(|c| !c.is_ascii()).is_some() {}
                if entry.next_if(garbled).is_none() {
                    return false;
                }
                while entry.next_if(garbled).is_some() {}
            }
        }
    }
}

fn past_volume(entry: &str) -> Option<&str> {
    const VOLUME: &str = r"\device\harddiskvolume";
    let head = entry.get(..VOLUME.len())?;
    let rest = &entry[VOLUME.len()..];
    let tail = rest.trim_start_matches(|c: char| c.is_ascii_digit());
    (head.eq_ignore_ascii_case(VOLUME) && tail.len() < rest.len()).then_some(tail)
}

fn allows(listing: &str, exe: &str) -> bool {
    let local = match exe.as_bytes() {
        [drive, b':', b'\\', ..] if drive.is_ascii_alphabetic() => Some(&exe[2..]),
        _ => None,
    };
    exe.contains('\\')
        && entries(listing).any(|entry| {
            same_path(entry, exe)
                || local
                    .zip(past_volume(entry))
                    .is_some_and(|(tail, rest)| same_path(rest, tail))
        })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Standing {
    Listed,
    Missing,
    Unreadable,
}

fn standing(listing: &str, exe: &str) -> Standing {
    let cut = listing
        .lines()
        .rfind(|line| !line.trim().is_empty())
        .is_some_and(|line| !line.trim_end().ends_with('"'));
    if allows(listing, exe) {
        Standing::Listed
    } else if cut {
        Standing::Unreadable
    } else {
        Standing::Missing
    }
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
}

impl<C: Cli> Hider<C> {
    pub fn new(cli: C, exe: String) -> Self {
        Self {
            cli,
            exe,
            session: None,
            ours: Vec::new(),
            foreign: Vec::new(),
        }
    }

    pub fn sync(&mut self, enabled: bool, ledger: &mut Ledger, present: &[String]) -> Shield {
        if !enabled {
            return if self.release(ledger) {
                ledger.hidden.clear();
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
        let wanted: Vec<String> = ledger.hidden.iter().chain(present).cloned().collect();
        for id in wanted {
            if self.ours.contains(&id) || self.foreign.contains(&id) {
                continue;
            }
            let listed = self
                .session
                .as_ref()
                .is_some_and(|s| s.listed.contains(&quoted(&id)));
            let known = ledger.hidden.contains(&id);
            if listed && !known {
                self.foreign.push(id);
                continue;
            }
            if !known {
                ledger.hidden.push(id.clone());
            }
            if !listed && !self.hide(&id) {
                self.session = None;
                return Shield::Silent;
            }
            self.ours.push(id);
        }
        let cloaked = self.session.as_ref().is_some_and(|s| s.cloaked);
        if !cloaked && !(self.ours.is_empty() && self.foreign.is_empty()) {
            ledger.raised = true;
            if !self.set_cloak(true) {
                self.session = None;
                return Shield::Silent;
            }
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

    fn inverted(&mut self) -> bool {
        self.cli
            .run("--inv-state", None)
            .is_some_and(|out| flag(&out, "--inv-on", "--inv-off") == Some(true))
    }

    fn standing(&mut self) -> Option<Standing> {
        let apps = self.cli.run("--app-list", None)?;
        Some(standing(&apps, &self.exe))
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
        if self.inverted() {
            return Err(Shield::Inverted);
        }
        if self.exe.is_empty() {
            return Err(Shield::Denied);
        }
        if self.standing().ok_or(Shield::Silent)? != Standing::Listed {
            let exe = self.exe.clone();
            let accepted = self.cli.run("--app-reg", Some(&exe)).is_some();
            match self.standing() {
                Some(Standing::Listed) => {}
                Some(Standing::Unreadable) if accepted => {}
                _ => return Err(Shield::Denied),
            }
        }
        let listed = self.hidden().ok_or(Shield::Silent)?;
        Ok(Session { listed, cloaked })
    }

    pub fn release(&mut self, ledger: &mut Ledger) -> bool {
        let mut targets = self.ours.clone();
        for id in &ledger.hidden {
            if !targets.contains(id) && !self.foreign.contains(id) {
                targets.push(id.clone());
            }
        }
        if targets.is_empty() && !ledger.raised {
            self.session = None;
            self.foreign.clear();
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
        if done && ledger.raised {
            if self.set_cloak(false) {
                ledger.raised = false;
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
    ledger: &mut Ledger,
    present: &[String],
) -> Shield {
    let Some(make) = found else {
        *slot = None;
        *ledger = Ledger::default();
        return Shield::Absent;
    };
    if restart_due {
        return if enabled {
            Shield::Restart
        } else {
            Shield::Idle
        };
    }
    if !enabled && *ledger == Ledger::default() && slot.is_none() {
        return Shield::Idle;
    }
    slot.get_or_insert_with(make).sync(enabled, ledger, present)
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXE: &str = r"C:\Jeux\EnJoycon.exe";
    const FIRST: &str =
        r"HID\{00001124-0000-1000-8000-00805F9B34FB}_VID&0002045E_PID&02E0\8&2C4E5D7&2&0000";
    const SECOND: &str = r"HID\VID_045E&PID_0B12&IG_00\8&11AA22B&3&0000";

    #[derive(Default)]
    struct Fake {
        apps: Vec<String>,
        hidden: Vec<String>,
        cloak: bool,
        inverse: bool,
        dead: bool,
        deaf: bool,
        mute: Vec<&'static str>,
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
            let state =
                |name: &str, on: bool| format!("--{name}-{}\r\n", if on { "on" } else { "off" });
            let mut out = String::new();
            match command {
                "--cloak-state" => out = state("cloak", self.cloak),
                "--inv-state" => out = state("inv", self.inverse),
                "--cloak-on" => self.cloak = true,
                "--cloak-off" => self.cloak = false,
                "--app-reg" => {
                    if !self.deaf && !self.apps.contains(&arg) {
                        self.apps.push(arg);
                        self.apps.sort();
                    }
                }
                "--app-list" => {
                    for app in &self.apps {
                        out += "--app-reg \"";
                        for c in app.chars() {
                            match c {
                                '\0'..='\u{7F}' => out.push(c),
                                '\u{80}'..='\u{FF}' => out.push('\u{FFFD}'),
                                _ => return Some(out),
                            }
                        }
                        out += "\"\r\n";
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
            (!self.mute.contains(&command)).then_some(out)
        }
    }

    fn hider() -> Hider<Fake> {
        Hider::new(Fake::default(), EXE.to_owned())
    }

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    fn ledger(hidden: &[&str], raised: bool) -> Ledger {
        Ledger {
            hidden: ids(hidden),
            raised,
        }
    }

    #[test]
    fn hides_only_once_the_app_is_allowed() {
        let mut h = hider();
        let mut memo = Ledger::default();
        let shield = h.sync(true, &mut memo, &ids(&[FIRST]));
        assert_eq!(shield, Shield::Active(1));
        assert_eq!(
            h.cli.tail(0),
            vec![
                "--cloak-state".to_owned(),
                "--inv-state".to_owned(),
                "--app-list".to_owned(),
                format!("--app-reg {EXE}"),
                "--app-list".to_owned(),
                "--dev-list".to_owned(),
                format!("--dev-hide {FIRST}"),
                "--cloak-on".to_owned(),
            ]
        );
        assert_eq!(h.cli.hidden, ids(&[FIRST]));
        assert!(h.cli.cloak);
        assert_eq!(memo, ledger(&[FIRST], true));
    }

    #[test]
    fn a_later_session_does_not_register_or_hide_twice() {
        let mut h = hider();
        h.cli.apps = ids(&[EXE]);
        h.cli.hidden = ids(&[FIRST]);
        h.cli.cloak = true;
        let mut memo = ledger(&[FIRST], false);
        assert_eq!(h.sync(true, &mut memo, &ids(&[FIRST])), Shield::Active(1));
        assert_eq!(
            h.cli.tail(0),
            vec!["--cloak-state", "--inv-state", "--app-list", "--dev-list"]
        );
        assert!(h.release(&mut memo));
        assert!(h.cli.hidden.is_empty());
        assert!(h.cli.cloak);
        assert_eq!(memo, ledger(&[FIRST], false));
    }

    #[test]
    fn hides_nothing_when_the_registration_did_not_stick() {
        let mut h = hider();
        h.cli.deaf = true;
        let mut memo = Ledger::default();
        assert_eq!(h.sync(true, &mut memo, &ids(&[FIRST])), Shield::Denied);
        assert!(h.cli.hidden.is_empty());
        assert!(!h.cli.cloak);
        assert_eq!(memo, Ledger::default());

        let mut nameless = Hider::new(Fake::default(), String::new());
        assert_eq!(
            nameless.sync(true, &mut memo, &ids(&[FIRST])),
            Shield::Denied
        );
        assert!(nameless.cli.hidden.is_empty());
    }

    #[test]
    fn a_copy_in_another_folder_is_not_mistaken_for_this_one() {
        let here = r"C:\EnJoycon\EnJoycon.exe";
        let elsewhere = r"C:\Users\moi\Downloads\EnJoycon\EnJoycon.exe";
        let mut h = Hider::new(Fake::default(), here.to_owned());
        h.cli.apps = ids(&[elsewhere]);
        let mut memo = Ledger::default();
        assert_eq!(h.sync(true, &mut memo, &ids(&[FIRST])), Shield::Active(1));
        assert_eq!(h.cli.apps, ids(&[here, elsewhere]));

        let mut refused = Hider::new(Fake::default(), here.to_owned());
        refused.cli.apps = ids(&[elsewhere]);
        refused.cli.deaf = true;
        let mut memo = Ledger::default();
        assert_eq!(
            refused.sync(true, &mut memo, &ids(&[FIRST])),
            Shield::Denied
        );
        assert!(refused.cli.hidden.is_empty());
        assert!(!refused.cli.cloak);
    }

    #[test]
    fn a_listing_cut_short_is_settled_by_the_registration_itself() {
        let far = r"C:\Users\ゲーム\EnJoycon.exe";
        let mut h = Hider::new(Fake::default(), far.to_owned());
        let mut memo = Ledger::default();
        assert_eq!(h.sync(true, &mut memo, &ids(&[FIRST])), Shield::Active(1));
        assert_eq!(
            h.cli.tail(0)[..5],
            [
                "--cloak-state".to_owned(),
                "--inv-state".to_owned(),
                "--app-list".to_owned(),
                format!("--app-reg {far}"),
                "--app-list".to_owned(),
            ]
        );

        let mut behind = Hider::new(Fake::default(), r"D:\Jeux\EnJoycon.exe".to_owned());
        behind.cli.apps = ids(&[r"C:\Игры\Outil.exe"]);
        let mut memo = Ledger::default();
        assert_eq!(
            behind.sync(true, &mut memo, &ids(&[FIRST])),
            Shield::Active(1)
        );
        assert_eq!(behind.cli.apps.len(), 2);

        let mut unsure = Hider::new(Fake::default(), far.to_owned());
        unsure.cli.mute = vec!["--app-reg"];
        let mut memo = Ledger::default();
        assert_eq!(unsure.sync(true, &mut memo, &ids(&[FIRST])), Shield::Denied);
        assert!(unsure.cli.hidden.is_empty());

        let mut ignored = Hider::new(Fake::default(), far.to_owned());
        ignored.cli.deaf = true;
        let mut memo = Ledger::default();
        assert_eq!(
            ignored.sync(true, &mut memo, &ids(&[FIRST])),
            Shield::Denied
        );
        assert!(ignored.cli.hidden.is_empty());
        assert_eq!(memo, Ledger::default());
    }

    #[test]
    fn reads_the_listing_a_real_hidhide_printed() {
        let temp = r"C:\Users\RUNNER~1\AppData\Local\Temp\enjoycon-banc-2648-";
        let cli = r"C:\Program Files\Nefarius Software Solutions\HidHide\x64\HidHideCLI.exe";
        let built = r"D:\a\EnJoycon\EnJoycon\target\release\EnJoycon.exe";
        let accented = format!("{temp}Jeux vid\u{FFFD}o\\EnJoycon \u{FFFD}t\u{FFFD}.exe");
        let whole =
            format!("--app-reg \"{cli}\"\r\n--app-reg \"{accented}\"\r\n--app-reg \"{built}\"\r\n");
        let cut = format!("--app-reg \"{cli}\"\r\n--app-reg \"{accented}\"\r\n--app-reg \"{temp}");
        let latin = format!(r"{temp}Jeux vidéo\EnJoycon été.exe");
        let kana = format!(r"{temp}ゲーム ソ\EnJoycon été.exe");

        assert_eq!(standing(&whole, built), Standing::Listed);
        assert_eq!(standing(&whole, &latin), Standing::Listed);
        assert_eq!(standing(&whole, &kana), Standing::Missing);
        assert_eq!(standing(&cut, &latin), Standing::Listed);
        assert_eq!(standing(&cut, &kana), Standing::Unreadable);
        assert_eq!(standing(&cut, built), Standing::Unreadable);
        assert_eq!(standing("", built), Standing::Missing);
        assert_eq!(standing(&format!("{whole}\r\n"), &kana), Standing::Missing);
    }

    #[test]
    fn an_inverted_list_stops_everything() {
        let mut h = hider();
        h.cli.inverse = true;
        let mut memo = Ledger::default();
        assert_eq!(h.sync(true, &mut memo, &ids(&[FIRST])), Shield::Inverted);
        assert!(h.cli.apps.is_empty());
        assert!(h.cli.hidden.is_empty());
        assert!(!h.cli.cloak);
        assert_eq!(memo, Ledger::default());

        h.cli.inverse = false;
        assert_eq!(h.sync(true, &mut memo, &ids(&[FIRST])), Shield::Active(1));
    }

    #[test]
    fn a_steady_state_spawns_nothing() {
        let mut h = hider();
        let mut memo = Ledger::default();
        h.sync(true, &mut memo, &ids(&[FIRST]));
        let calls = h.cli.calls.len();
        assert_eq!(h.sync(true, &mut memo, &ids(&[FIRST])), Shield::Active(1));
        assert_eq!(h.sync(true, &mut memo, &[]), Shield::Active(0));
        assert_eq!(h.cli.calls.len(), calls);

        assert_eq!(
            h.sync(true, &mut memo, &ids(&[FIRST, SECOND])),
            Shield::Active(2)
        );
        assert_eq!(h.cli.tail(calls), vec![format!("--dev-hide {SECOND}")]);
        assert_eq!(memo, ledger(&[FIRST, SECOND], true));
    }

    #[test]
    fn known_controllers_are_hidden_before_they_connect() {
        let mut h = hider();
        let mut memo = ledger(&[FIRST], false);
        assert_eq!(h.sync(true, &mut memo, &[]), Shield::Active(0));
        assert_eq!(h.cli.hidden, ids(&[FIRST]));
        assert!(h.cli.cloak);
    }

    #[test]
    fn turning_it_off_puts_everything_back() {
        let mut h = hider();
        let mut memo = Ledger::default();
        h.sync(true, &mut memo, &ids(&[FIRST, SECOND]));
        let calls = h.cli.calls.len();
        assert_eq!(
            h.sync(false, &mut memo, &ids(&[FIRST, SECOND])),
            Shield::Idle
        );
        assert_eq!(
            h.cli.tail(calls),
            vec![
                "--dev-list".to_owned(),
                format!("--dev-unhide {FIRST}"),
                format!("--dev-unhide {SECOND}"),
                "--cloak-off".to_owned(),
            ]
        );
        assert!(h.cli.hidden.is_empty());
        assert!(!h.cli.cloak);
        assert_eq!(memo, Ledger::default());

        let calls = h.cli.calls.len();
        assert_eq!(h.sync(false, &mut memo, &ids(&[FIRST])), Shield::Idle);
        assert_eq!(h.cli.calls.len(), calls);
    }

    #[test]
    fn closing_shows_the_controllers_again_but_remembers_them() {
        let mut h = hider();
        let mut memo = Ledger::default();
        h.sync(true, &mut memo, &ids(&[FIRST]));
        assert!(h.release(&mut memo));
        assert!(h.cli.hidden.is_empty());
        assert!(!h.cli.cloak);
        assert_eq!(memo, ledger(&[FIRST], false));
    }

    #[test]
    fn closing_also_shows_what_an_earlier_session_left_hidden() {
        let mut h = hider();
        h.cli.hidden = ids(&[FIRST]);
        h.cli.cloak = true;
        h.cli.deaf = true;
        let mut memo = ledger(&[FIRST], true);
        assert_eq!(h.sync(true, &mut memo, &ids(&[FIRST])), Shield::Denied);
        assert!(h.release(&mut memo));
        assert!(h.cli.hidden.is_empty());
        assert!(!h.cli.cloak);
        assert_eq!(memo, ledger(&[FIRST], false));
    }

    #[test]
    fn entries_the_user_made_are_left_alone() {
        let mut h = hider();
        h.cli.hidden = ids(&[FIRST]);
        h.cli.cloak = true;
        let mut memo = Ledger::default();
        assert_eq!(
            h.sync(true, &mut memo, &ids(&[FIRST, SECOND])),
            Shield::Active(2)
        );
        assert_eq!(memo, ledger(&[SECOND], false));
        assert!(!h.cli.calls.contains(&format!("--dev-hide {FIRST}")));

        assert_eq!(
            h.sync(false, &mut memo, &ids(&[FIRST, SECOND])),
            Shield::Idle
        );
        assert_eq!(h.cli.hidden, ids(&[FIRST]));
        assert!(h.cli.cloak);
    }

    #[test]
    fn an_entry_the_user_made_is_hidden_only_once_the_cloak_is_up() {
        let mut h = hider();
        h.cli.hidden = ids(&[FIRST]);
        let mut memo = Ledger::default();
        assert_eq!(h.sync(true, &mut memo, &ids(&[FIRST])), Shield::Active(1));
        assert!(h.cli.cloak);
        assert_eq!(memo, ledger(&[], true));

        assert_eq!(h.sync(false, &mut memo, &ids(&[FIRST])), Shield::Idle);
        assert_eq!(h.cli.hidden, ids(&[FIRST]));
        assert!(!h.cli.cloak);
        assert_eq!(memo, Ledger::default());
    }

    #[test]
    fn leftovers_from_a_crash_are_cleaned_when_turned_off() {
        let mut h = hider();
        h.cli.hidden = ids(&[FIRST]);
        h.cli.cloak = true;
        let mut memo = ledger(&[FIRST, SECOND], true);
        assert_eq!(h.sync(false, &mut memo, &[]), Shield::Idle);
        assert!(h.cli.hidden.is_empty());
        assert!(!h.cli.cloak);
        assert_eq!(memo, Ledger::default());

        let mut theirs = hider();
        theirs.cli.hidden = ids(&[FIRST]);
        theirs.cli.cloak = true;
        let mut memo = ledger(&[FIRST], false);
        assert_eq!(theirs.sync(false, &mut memo, &[]), Shield::Idle);
        assert!(theirs.cli.hidden.is_empty());
        assert!(theirs.cli.cloak);
    }

    #[test]
    fn a_silent_cli_is_reported_then_recovered() {
        let mut h = hider();
        h.cli.dead = true;
        let mut memo = Ledger::default();
        assert_eq!(h.sync(true, &mut memo, &ids(&[FIRST])), Shield::Silent);
        assert_eq!(memo, Ledger::default());
        h.cli.dead = false;
        assert_eq!(h.sync(true, &mut memo, &ids(&[FIRST])), Shield::Active(1));

        h.cli.dead = true;
        assert_eq!(h.sync(false, &mut memo, &ids(&[FIRST])), Shield::Silent);
        assert_eq!(memo, ledger(&[FIRST], true));
        h.cli.dead = false;
        assert_eq!(h.sync(false, &mut memo, &ids(&[FIRST])), Shield::Idle);
        assert!(h.cli.hidden.is_empty());
        assert!(!h.cli.cloak);
    }

    #[test]
    fn a_change_that_went_through_unseen_is_still_undone() {
        let mut h = hider();
        let mut memo = Ledger::default();
        assert_eq!(h.sync(true, &mut memo, &[]), Shield::Active(0));
        h.cli.mute = vec!["--dev-hide", "--dev-list"];
        assert_eq!(h.sync(true, &mut memo, &ids(&[FIRST])), Shield::Silent);
        assert_eq!(h.cli.hidden, ids(&[FIRST]));
        assert_eq!(memo, ledger(&[FIRST], false));

        h.cli.mute.clear();
        assert_eq!(h.sync(true, &mut memo, &ids(&[FIRST])), Shield::Active(1));
        assert_eq!(h.sync(false, &mut memo, &ids(&[FIRST])), Shield::Idle);
        assert!(h.cli.hidden.is_empty());
        assert!(!h.cli.cloak);
        assert_eq!(memo, Ledger::default());

        let mut h = hider();
        let mut memo = Ledger::default();
        assert_eq!(h.sync(true, &mut memo, &[]), Shield::Active(0));
        h.cli.mute = vec!["--cloak-on", "--cloak-state"];
        assert_eq!(h.sync(true, &mut memo, &ids(&[FIRST])), Shield::Silent);
        assert!(h.cli.cloak);
        assert_eq!(memo, ledger(&[FIRST], true));

        h.cli.mute.clear();
        assert_eq!(h.sync(true, &mut memo, &ids(&[FIRST])), Shield::Active(1));
        assert_eq!(h.sync(false, &mut memo, &ids(&[FIRST])), Shield::Idle);
        assert!(h.cli.hidden.is_empty());
        assert!(!h.cli.cloak);
        assert_eq!(memo, Ledger::default());
    }

    #[test]
    fn the_guard_waits_for_hidhide_and_for_the_restart() {
        let absent: Option<fn() -> Hider<Fake>> = None;
        let mut slot = Some(hider());
        let mut memo = ledger(&[FIRST], true);
        assert_eq!(
            guard(&mut slot, absent, true, false, &mut memo, &ids(&[FIRST])),
            Shield::Absent
        );
        assert!(slot.is_none());
        assert_eq!(memo, Ledger::default());

        let unused = || -> Hider<Fake> { panic!("aucun appel attendu") };
        assert_eq!(
            guard(
                &mut slot,
                Some(unused),
                true,
                true,
                &mut memo,
                &ids(&[FIRST])
            ),
            Shield::Restart
        );
        assert_eq!(
            guard(
                &mut slot,
                Some(unused),
                false,
                true,
                &mut memo,
                &ids(&[FIRST])
            ),
            Shield::Idle
        );
        assert_eq!(
            guard(
                &mut slot,
                Some(unused),
                false,
                false,
                &mut memo,
                &ids(&[FIRST])
            ),
            Shield::Idle
        );
        assert!(slot.is_none());
        assert_eq!(memo, Ledger::default());

        assert_eq!(
            guard(
                &mut slot,
                Some(hider),
                true,
                false,
                &mut memo,
                &ids(&[FIRST])
            ),
            Shield::Active(1)
        );
        assert_eq!(memo, ledger(&[FIRST], true));
        assert_eq!(
            guard(
                &mut slot,
                Some(unused),
                true,
                false,
                &mut memo,
                &ids(&[FIRST])
            ),
            Shield::Active(1)
        );
        assert_eq!(
            guard(&mut slot, Some(unused), false, false, &mut memo, &[]),
            Shield::Idle
        );
        assert!(slot.as_ref().is_some_and(|h| h.cli.hidden.is_empty()));
        assert_eq!(memo, Ledger::default());
    }

    #[test]
    fn the_guard_cleans_what_a_crash_left_hidden() {
        let crashed = || {
            let mut h = hider();
            h.cli.apps = ids(&[EXE]);
            h.cli.hidden = ids(&[FIRST]);
            h.cli.cloak = true;
            h
        };
        let mut slot = None;
        let mut memo = ledger(&[FIRST], true);
        assert_eq!(
            guard(&mut slot, Some(crashed), false, false, &mut memo, &[]),
            Shield::Idle
        );
        assert!(slot
            .as_ref()
            .is_some_and(|h| h.cli.hidden.is_empty() && !h.cli.cloak));
        assert_eq!(memo, Ledger::default());

        let cloaked = || {
            let mut h = hider();
            h.cli.cloak = true;
            h
        };
        let mut slot = None;
        let mut memo = ledger(&[], true);
        assert_eq!(
            guard(&mut slot, Some(cloaked), false, false, &mut memo, &[]),
            Shield::Idle
        );
        assert!(slot.as_ref().is_some_and(|h| !h.cli.cloak));
        assert_eq!(memo, Ledger::default());
    }

    #[test]
    fn reads_what_the_cli_prints() {
        assert_eq!(cloak("--cloak-on\r\n"), Some(true));
        assert_eq!(cloak("--cloak-off"), Some(false));
        assert_eq!(cloak("erreur"), None);
        assert_eq!(flag("--inv-on\r\n", "--inv-on", "--inv-off"), Some(true));
        assert_eq!(flag("--inv-off\r\n", "--inv-on", "--inv-off"), Some(false));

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
        assert!(!allows(
            "--app-reg \"\\Device\\HarddiskVolume\\Jeux\\EnJoycon.exe\"",
            EXE
        ));
        assert!(!allows(listing, r"C:\Autre\EnJoycon.exe"));
        assert!(!allows(listing, r"D:\Jeux\EnJoycon.exe"));
        assert!(!allows("--app-reg \"C:\\Vieux\\Jeux\\EnJoycon.exe\"", EXE));
        assert!(!allows("--app-reg \"C:\\Jeux\\EnJoycon.exe.bak\"", EXE));
        assert!(!allows("--app-reg \"C:\\Jeux\\EnJoycon.ex\"", EXE));
        assert!(!allows("--app-reg \"EnJoycon.exe\"", "EnJoycon.exe"));
        assert!(!allows("", EXE));
    }

    #[test]
    fn recognises_a_path_whose_accents_the_cli_could_not_print() {
        let exe = r"C:\Users\Rémi\Bureau\EnJoycon.exe";
        for printed in [
            r"C:\Users\Rémi\Bureau\EnJoycon.exe",
            r"C:\Users\R?mi\Bureau\EnJoycon.exe",
            "C:\\Users\\R\u{FFFD}mi\\Bureau\\EnJoycon.exe",
            r"c:\users\rÉmi\bureau\enjoycon.exe",
        ] {
            assert!(
                allows(&format!("--app-reg \"{printed}\"\r\n"), exe),
                "{printed}"
            );
        }
        for printed in [
            r"C:\Users\Remi\Bureau\EnJoycon.exe",
            r"C:\Users\Rmi\Bureau\EnJoycon.exe",
            r"C:\Users\R?mi\EnJoycon.exe",
        ] {
            assert!(
                !allows(&format!("--app-reg \"{printed}\"\r\n"), exe),
                "{printed}"
            );
        }
        assert!(allows(
            "--app-reg \"C:\\Jeux\\?t?.exe\"",
            r"C:\Jeux\été.exe"
        ));
        assert!(allows(
            "--app-reg \"C:\\??\\EnJoycon.exe\"",
            r"C:\ゲーム\EnJoycon.exe"
        ));
    }

    #[test]
    fn derives_the_instance_path_from_the_interface_path() {
        assert_eq!(
            instance_from_path(
                r"\\?\HID#{00001124-0000-1000-8000-00805f9b34fb}_VID&0002045e_PID&02e0#8&2c4e5d7&2&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}"
            )
            .as_deref(),
            Some(FIRST)
        );
        assert_eq!(
            instance_from_path(
                r"\\?\hid#vid_045e&pid_0b12&ig_00#7&1a2b3c&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}"
            )
            .as_deref(),
            Some(r"HID\VID_045E&PID_0B12&IG_00\7&1A2B3C&0&0000")
        );
        assert_eq!(instance_from_path("/dev/hidraw3"), None);
        assert_eq!(instance_from_path(r"\\?\HID#{4d1e55b2}"), None);
    }
}
