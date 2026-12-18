use crate::hide::{self, Hider, Ledger, Shield};
use crate::platform::{self, HidHideCli, System};
use crate::setup::{self, Backend, Tool};
use crate::vpad::{xb, Driver, DriverStatus, PadState, VirtualPad};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

const XBOX_VENDOR: u16 = 0x045E;

fn enabled() -> bool {
    std::env::var_os("ENJOYCON_BANC").is_some()
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("enjoycon-banc-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn install(tool: Tool) -> Result<bool, setup::Error> {
    let dir = scratch("installation");
    let started = Instant::now();
    let mut last = None;
    let outcome = setup::run(tool.package(), &dir, &System, &mut |step| {
        let kind = std::mem::discriminant(&step);
        if last != Some(kind) {
            last = Some(kind);
            println!("[{:6.1} s] {step:?}", started.elapsed().as_secs_f32());
        }
    });
    println!("[{:6.1} s] {outcome:?}", started.elapsed().as_secs_f32());
    let _ = std::fs::remove_dir_all(dir);
    outcome
}

fn ready_driver(patience: Duration) -> Driver {
    let mut driver = Driver::new();
    let deadline = Instant::now() + patience;
    while driver.status() != DriverStatus::Ready && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(500));
        driver.refresh();
    }
    driver
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct XState {
    packet: u32,
    buttons: u16,
    lt: u8,
    rt: u8,
    lx: i16,
    ly: i16,
    rx: i16,
    ry: i16,
}

type XGetState = unsafe extern "system" fn(u32, *mut XState) -> u32;

fn xinput() -> Option<XGetState> {
    let name: Vec<u16> = "xinput1_4.dll\0".encode_utf16().collect();
    let module = unsafe { LoadLibraryW(name.as_ptr()) };
    if module.is_null() {
        return None;
    }
    let entry = unsafe { GetProcAddress(module, c"XInputGetState".as_ptr().cast()) }?;
    Some(unsafe { std::mem::transmute::<unsafe extern "system" fn() -> isize, XGetState>(entry) })
}

fn seen_by_xinput(get: XGetState, pad: &mut dyn VirtualPad, wanted: &PadState) -> Option<XState> {
    let deadline = Instant::now() + Duration::from_secs(8);
    while Instant::now() < deadline {
        let _ = pad.submit(wanted);
        thread::sleep(Duration::from_millis(100));
        for slot in 0..4 {
            let mut state = XState::default();
            let found = unsafe { get(slot, &mut state) } == 0;
            if found && state.buttons == wanted.buttons && state.lx == wanted.lx {
                return Some(state);
            }
        }
    }
    None
}

fn raw(cli: &Path, command: &str) {
    let output = Command::new(cli).arg(command).stdin(Stdio::null()).output();
    match output {
        Ok(out) => println!(
            "> {command} : {:?}\n{}{}",
            out.status.code(),
            hide::decode(&out.stdout),
            hide::decode(&out.stderr)
        ),
        Err(e) => println!("> {command} : {e}"),
    }
}

fn bytes(cli: &Path, command: &str) {
    if let Ok(out) = Command::new(cli).arg(command).stdin(Stdio::null()).output() {
        let hex: Vec<String> = out.stdout.iter().map(|b| format!("{b:02x}")).collect();
        println!("> {command} (octets) : {}", hex.join(" "));
    }
}

fn shell(program: &str, args: &[&str]) {
    let output = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .output();
    match output {
        Ok(out) => println!(
            "$ {program} {} : {:?}\n{}{}",
            args.join(" "),
            out.status.code(),
            hide::decode(&out.stdout),
            hide::decode(&out.stderr)
        ),
        Err(e) => println!("$ {program} : {e}"),
    }
}

fn hid_devices() -> Vec<(u16, String)> {
    let Ok(api) = hidapi::HidApi::new() else {
        return Vec::new();
    };
    let mut found: Vec<(u16, String)> = Vec::new();
    for info in api.device_list() {
        let Ok(path) = info.path().to_str() else {
            continue;
        };
        let derived = hide::instance_from_path(path);
        let Some(instance) = platform::instance_id(path) else {
            continue;
        };
        println!(
            "HID {:04X}:{:04X} {path}\n    instance {instance}\n    dérivée  {derived:?}",
            info.vendor_id(),
            info.product_id()
        );
        if !found.iter().any(|(_, known)| *known == instance) {
            found.push((info.vendor_id(), instance));
        }
    }
    found
}

#[test]
#[ignore]
fn pinned_installers_match_the_published_files() {
    let dir = scratch("epingles");
    for tool in [Tool::ViGEmBus, Tool::HidHide] {
        let package = tool.package();
        let dest = dir.join(package.file);
        let mut size = 0;
        let outcome = System.download(package.url, &dest, &mut |received, _| size = received);
        assert!(outcome.is_ok(), "{} : {outcome:?}", package.file);
        let actual = setup::digest(&dest).unwrap();
        println!("{} : {size} octets, sha256 {actual}", package.file);
        assert!(
            actual.eq_ignore_ascii_case(package.sha256),
            "{} : empreinte inattendue",
            package.file
        );
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
#[ignore]
fn bench_vigembus_installs_and_feeds_xinput() {
    if !enabled() {
        return;
    }
    println!("avant : {:?}", Driver::new().status());
    let outcome = install(Tool::ViGEmBus);
    let mut driver = ready_driver(Duration::from_secs(30));
    println!("après : {:?}", driver.status());
    assert!(outcome.is_ok(), "{outcome:?}");
    assert_eq!(driver.status(), DriverStatus::Ready);

    let mut pad = driver.plug().expect("manette virtuelle");
    let state = PadState {
        buttons: xb::A | xb::LB,
        lx: 12_345,
        ..PadState::default()
    };
    assert_eq!(pad.submit(&state), Ok(()));
    match xinput() {
        Some(get) => {
            let seen = seen_by_xinput(get, &mut *pad, &state);
            println!("XInput : {seen:?}");
            assert!(seen.is_some(), "XInput ne voit pas l'état envoyé");
        }
        None => println!("XInput indisponible sur cette machine"),
    }
}

#[test]
#[ignore]
fn bench_hidhide_installs_and_hides_a_device() {
    if !enabled() {
        return;
    }
    println!("avant : {:?}", platform::hidhide_cli());
    let outcome = install(Tool::HidHide);
    let cli = platform::hidhide_cli();
    println!("après : {cli:?}");
    assert!(outcome.is_ok(), "{outcome:?}");
    let cli = cli.expect("HidHideCLI.exe introuvable après l'installation");
    for command in [
        "--version",
        "--cloak-state",
        "--inv-state",
        "--app-list",
        "--dev-list",
        "--dev-gaming",
    ] {
        raw(&cli, command);
    }

    let mut driver = ready_driver(Duration::from_secs(2));
    let _pad = driver
        .plug()
        .map_err(|e| println!("pas de manette virtuelle : {e}"))
        .ok();
    thread::sleep(Duration::from_secs(2));
    let devices = hid_devices();
    let target: Vec<String> = devices
        .iter()
        .find(|d| d.0 == XBOX_VENDOR)
        .or(devices.first())
        .map(|d| d.1.clone())
        .into_iter()
        .collect();
    println!("cible : {target:?}");
    raw(&cli, "--dev-gaming");

    let exe = platform::executable();
    println!("exécutable : {exe}");
    let mut hider = Hider::new(HidHideCli(cli.clone()), exe);
    let mut ledger = Ledger::default();
    let on = hider.sync(true, &mut ledger, &target);
    println!("masquage : {on:?}, mémoire {ledger:?}");
    for command in ["--app-list", "--dev-list", "--cloak-state"] {
        raw(&cli, command);
    }
    let off = hider.sync(false, &mut ledger, &target);
    println!("retour : {off:?}, mémoire {ledger:?}");
    for command in ["--dev-list", "--cloak-state"] {
        raw(&cli, command);
    }

    let exe = platform::executable();
    for round in 1..=2 {
        shell(cli.to_str().unwrap(), &["--app-reg", &exe]);
        println!("(inscription n° {round} du même exécutable)");
    }
    shell("cmd.exe", &["/c", "chcp"]);

    let mut copies = Vec::new();
    for name in ["Jeux vidéo", "ゲーム ソ"] {
        let folder = scratch(name);
        let copy = folder.join("EnJoycon été.exe");
        std::fs::copy(std::env::current_exe().unwrap(), &copy).unwrap();
        let accented = copy.to_str().unwrap().to_owned();
        println!("copie : {accented}");
        let mut elsewhere = Hider::new(HidHideCli(cli.clone()), accented);
        let mut memo = Ledger::default();
        let seen = elsewhere.sync(true, &mut memo, &target);
        println!("masquage depuis la copie : {seen:?}, mémoire {memo:?}");
        raw(&cli, "--app-list");
        bytes(&cli, "--app-list");
        shell(
            "reg.exe",
            &[
                "query",
                r"HKLM\SYSTEM\CurrentControlSet\Services\HidHide\Parameters",
            ],
        );
        let back = elsewhere.sync(false, &mut memo, &target);
        println!("retour : {back:?}, mémoire {memo:?}");
        for command in ["--dev-list", "--cloak-state"] {
            raw(&cli, command);
        }
        let _ = std::fs::remove_dir_all(folder);
        copies.push((name, seen, back));
    }

    shell(cli.to_str().unwrap(), &["--inv-on"]);
    raw(&cli, "--inv-state");
    let mut inverse = Hider::new(HidHideCli(cli.clone()), platform::executable());
    let mut memo = Ledger::default();
    let inverted = inverse.sync(true, &mut memo, &target);
    println!("liste inversée : {inverted:?}, mémoire {memo:?}");
    shell(cli.to_str().unwrap(), &["--inv-off"]);
    for command in ["--inv-state", "--app-list", "--dev-list", "--cloak-state"] {
        raw(&cli, command);
    }

    assert!(!target.is_empty(), "aucun périphérique HID pour l'essai");
    assert_eq!(inverted, Shield::Inverted);
    assert_eq!(on, Shield::Active(target.len()));
    assert_eq!(off, Shield::Idle);
    for (name, seen, back) in copies {
        assert_eq!(seen, Shield::Active(target.len()), "{name}");
        assert_eq!(back, Shield::Idle, "{name}");
    }
}
