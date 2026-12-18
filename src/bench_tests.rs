use crate::config::Config;
use crate::hide::{self, Hider, Ledger, Shield};
use crate::hub::{Hub, Poll, Snapshot, Source};
use crate::platform::{self, HidHideCli, System};
use crate::setup::{self, Backend, Tool};
use crate::vpad::{xb, Driver, DriverStatus, PadState, Rumble};
use crate::xinput::{self, XInputSource};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};
use vigem_client::{Client, TargetId, XButtons, XGamepad, Xbox360Wired};

const XBOX_VENDOR: &str = "VID_045E";
const READER: &str = r#"
$code = @'
using System;
using System.Runtime.InteropServices;
public static class Lecteur {
    [StructLayout(LayoutKind.Sequential)]
    public struct Etat {
        public uint paquet; public ushort boutons; public byte lt; public byte rt;
        public short lx; public short ly; public short rx; public short ry;
    }
    [DllImport("xinput1_4.dll")]
    public static extern uint XInputGetState(uint port, out Etat etat);
}
'@
Add-Type -TypeDefinition $code
$vus = @()
foreach ($passe in 0..3) {
    foreach ($port in 0..3) {
        $etat = New-Object Lecteur+Etat
        if ([Lecteur]::XInputGetState($port, [ref]$etat) -eq 0 -and $vus -notcontains $port) {
            $vus += $port
        }
    }
    Start-Sleep -Milliseconds 40
}
"ports vus : $($vus -join ',')"
"#;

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

fn shell(program: &str, args: &[&str]) -> String {
    let output = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .output();
    match output {
        Ok(out) => {
            let text = format!("{}{}", hide::decode(&out.stdout), hide::decode(&out.stderr));
            println!(
                "$ {program} {} : {:?}\n{text}",
                args.join(" "),
                out.status.code()
            );
            text
        }
        Err(e) => {
            println!("$ {program} : {e}");
            String::new()
        }
    }
}

fn hid_instances() -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for path in platform::hid_interfaces() {
        let derived = hide::instance_from_path(&path);
        let Some(instance) = platform::instance_id(&path) else {
            continue;
        };
        println!("HID {path}\n    instance {instance}\n    dérivée  {derived:?}");
        if !found.contains(&instance) {
            found.push(instance);
        }
    }
    found
}

fn until(patience: Duration, mut done: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + patience;
    loop {
        if done() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(10));
    }
}

fn outsider(dir: &Path) -> String {
    let script = dir.join("lecteur.ps1");
    std::fs::write(&script, READER).unwrap();
    shell(
        "powershell",
        &[
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
            script.to_str().unwrap(),
        ],
    )
}

fn report(label: &str, dir: &Path) -> Option<u8> {
    let claims = xinput::claims();
    println!("--- {label}");
    for (port, interface) in &claims {
        let led = interface.as_deref().and_then(platform::led);
        println!("    port {port} : voyant {led:?}, interface {interface:?}");
    }
    println!("    interfaces XUSB : {:?}", platform::xusb_interfaces());
    println!("    ports vus d'ici : {:04b}", xinput::survey());
    let probe = platform::probe(dir);
    println!(
        "    ports vus par un autre programme : {}",
        probe.map_or("sonde indisponible".to_owned(), |seen| format!(
            "{seen:04b}"
        ))
    );
    probe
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
fn bench_virtual_pads_take_their_seats() {
    if !enabled() {
        return;
    }
    println!("avant : {:?}", Driver::new().status());
    let outcome = install(Tool::ViGEmBus);
    let mut driver = ready_driver(Duration::from_secs(30));
    println!("après : {:?}", driver.status());
    assert!(outcome.is_ok(), "{outcome:?}");
    assert_eq!(driver.status(), DriverStatus::Ready);

    let dir = scratch("places");
    println!("exécutable sondé : {:?}", std::env::var_os("ENJOYCON_EXE"));
    let empty = report("aucune manette", &dir);
    assert_eq!(xinput::survey(), 0, "une manette est déjà branchée");

    let started = Instant::now();
    let mut first = driver.plug().expect("première manette virtuelle");
    println!("première placée en {:?}", started.elapsed());
    report("une manette virtuelle", &dir);
    let first_port = xinput::claims()[0].0;
    let started = Instant::now();
    let mut second = driver.plug().expect("seconde manette virtuelle");
    println!("seconde placée en {:?}", started.elapsed());
    let both = report("deux manettes virtuelles", &dir);
    let claims = xinput::claims();
    assert_eq!(claims.len(), 2, "{claims:?}");
    assert!(claims.iter().all(|(_, interface)| interface.is_some()));
    let (kept_port, kept) = claims
        .iter()
        .find(|(port, _)| *port != first_port)
        .cloned()
        .unwrap();
    let kept = kept.unwrap();

    println!(
        "cibles de masquage : {:#?}",
        platform::hide_targets_of_everything()
    );
    let strangers = platform::physical_pads(&[]);
    println!("prises pour des vraies : {strangers:?}");
    println!("originales : {:?}", platform::originals());

    let pressed = PadState {
        buttons: xb::A | xb::LB,
        lt: 200,
        lx: 12_345,
        ry: -20_000,
        ..PadState::default()
    };
    for (port, pad) in [(first_port, &mut first), (kept_port, &mut second)] {
        assert_eq!(pad.submit(&pressed), Ok(()));
        let seen = until(Duration::from_secs(2), || {
            xinput::state(port).is_some_and(|(_, state)| state == pressed)
        });
        println!("port {port} : état relu {seen}");
        assert!(seen, "XInput ne relit pas l'état envoyé au port {port}");
        assert_eq!(pad.submit(&PadState::default()), Ok(()));

        let shake = Rumble {
            large: 200,
            small: 90,
        };
        assert!(xinput::vibrate(port, shake));
        let felt = until(Duration::from_secs(2), || pad.rumble() == shake);
        println!("port {port} : vibration reçue {felt} ({:?})", pad.rumble());
        assert!(xinput::vibrate(port, Rumble::default()));
        let calm = until(Duration::from_secs(2), || pad.rumble() == Rumble::default());
        assert!(
            felt && calm,
            "la vibration n'arrive pas à la manette virtuelle"
        );
    }

    drop(first);
    thread::sleep(Duration::from_millis(1500));
    let alone = report("première retirée", &dir);
    println!("lecteur extérieur : {}", outsider(&dir).trim());
    let after_reader = report("après un programme qui se ferme normalement", &dir);

    println!("voyant avant : {:?}", platform::led(&kept));
    println!("écriture du voyant : {}", platform::light(&kept, 6));
    println!("voyant après : {:?}", platform::led(&kept));
    let reseated = report("voyant remis sur le joueur 1", &dir);
    println!("lecteur extérieur : {}", outsider(&dir).trim());
    let settled = report("après un second programme", &dir);
    println!("écriture du voyant : {}", platform::light(&kept, 7));
    let shifted = report("voyant remis sur le joueur 2", &dir);
    second.seat(0);
    thread::sleep(Duration::from_millis(300));
    let seated = report("après la remise en place automatique", &dir);

    let mut source = XInputSource::new(kept_port);
    let started = Instant::now();
    let mut frames = 0;
    for _ in 0..500 {
        if matches!(source.poll(), Poll::Frame(_)) {
            frames += 1;
        }
    }
    let pace = started.elapsed().as_secs_f64() / 500.0;
    println!(
        "cadence de lecture : {:.2} ms par tour, {frames} trames",
        pace * 1000.0
    );

    println!(
        "bilan : vide {empty:?}, deux {both:?}, seule {alone:?}, après lecteur {after_reader:?}, \
         joueur 1 {reseated:?}, stable {settled:?}, joueur 2 {shifted:?}, replacée {seated:?}"
    );
    drop(second);
    assert!(
        strangers.is_empty(),
        "une manette virtuelle passe pour une vraie"
    );
    assert!(platform::originals().is_empty());
    assert_eq!(both, Some(0b0011));
    assert!(pace < 0.008, "lecture trop lente : {pace}");
    let _ = std::fs::remove_dir_all(dir);
}

struct Stranger {
    target: Xbox360Wired<Arc<Client>>,
    shake: Arc<AtomicU32>,
}

impl Stranger {
    fn plug() -> Self {
        let client = Arc::new(Client::connect().expect("pilote"));
        let mut target = Xbox360Wired::new(client, TargetId::XBOX360_WIRED);
        target.plugin().expect("branchement");
        target.wait_ready().expect("démarrage");
        let shake = Arc::new(AtomicU32::new(0));
        let sink = shake.clone();
        target
            .request_notification()
            .expect("notifications")
            .spawn_thread(move |_, n| {
                sink.store(
                    (n.large_motor as u32) << 8 | n.small_motor as u32,
                    Ordering::Relaxed,
                );
            });
        Self { target, shake }
    }

    fn send(&mut self, state: &PadState) {
        let report = XGamepad {
            buttons: XButtons(state.buttons),
            left_trigger: state.lt,
            right_trigger: state.rt,
            thumb_lx: state.lx,
            thumb_ly: state.ly,
            thumb_rx: state.rx,
            thumb_ry: state.ry,
        };
        let _ = self.target.update(&report);
    }

    fn shake(&self) -> Rumble {
        let bits = self.shake.load(Ordering::Relaxed);
        Rumble {
            large: (bits >> 8) as u8,
            small: bits as u8,
        }
    }
}

fn twin(original: u8) -> Option<u8> {
    xinput::claims()
        .into_iter()
        .map(|(port, _)| port)
        .find(|port| *port != original)
}

fn describe(snap: &Snapshot) {
    println!(
        "pilote {:?}, masquage {:?}, vue {:?}, trop {:?}, serré {:?}",
        snap.driver, snap.shield, snap.sight, snap.crowded, snap.cramped
    );
    for dev in &snap.devices {
        println!(
            "    {} port {} : place {:?}, sortie {}, lien {:?}, pile {:?}, {:.0} Hz",
            dev.info.key, dev.info.port, dev.index, dev.pad_live, dev.link, dev.battery, dev.rate
        );
    }
}

#[test]
#[ignore]
fn bench_a_drifting_pad_comes_out_corrected() {
    if !enabled() {
        return;
    }
    let driver = ready_driver(Duration::from_secs(30));
    assert_eq!(driver.status(), DriverStatus::Ready);
    drop(driver);
    assert!(
        until(Duration::from_secs(10), || xinput::survey() == 0),
        "des manettes restent branchées"
    );
    thread::sleep(Duration::from_millis(2500));

    let resting = PadState {
        lx: 4200,
        ly: -1500,
        rx: -3000,
        ry: 900,
        ..PadState::default()
    };
    let mut original = Stranger::plug();
    original.send(&resting);
    assert!(until(Duration::from_secs(5), || {
        xinput::state(0).is_some_and(|(_, state)| state == resting)
    }));

    let hub = Hub::start(Config::default(), platform::scanner());
    let mut snap = Snapshot::default();
    let started = Instant::now();
    let served = until(Duration::from_secs(20), || {
        hub.snapshot(&mut snap);
        snap.devices.len() == 1 && snap.devices[0].pad_live
    });
    println!(
        "manette corrigée branchée : {served} en {:?}",
        started.elapsed()
    );
    describe(&snap);
    assert!(served);
    assert_eq!(snap.devices[0].info.port, 0);
    assert_eq!(snap.devices[0].index, Some(0));
    let out = twin(0).expect("port de la manette corrigée");
    println!("manette corrigée lue au port {out}");

    let started = Instant::now();
    let calm = until(Duration::from_secs(30), || {
        original.send(&resting);
        xinput::state(out).is_some_and(|(_, state)| state == PadState::default())
    });
    println!("drift effacé : {calm} en {:?}", started.elapsed());
    hub.snapshot(&mut snap);
    for stick in &snap.devices[0].sticks {
        println!(
            "    état {:?}, repos {:?}, brut {:?}, sortie {:?}",
            stick.view.state, stick.view.center, stick.view.raw, stick.view.out
        );
    }
    assert!(calm, "la manette corrigée laisse passer le drift");

    let pressed = PadState {
        buttons: xb::A | xb::RB | xb::UP,
        lt: 255,
        rt: 17,
        ..resting
    };
    original.send(&pressed);
    let started = Instant::now();
    let forwarded = until(Duration::from_secs(2), || {
        xinput::state(out).is_some_and(|(_, state)| {
            state
                == PadState {
                    buttons: pressed.buttons,
                    lt: 255,
                    rt: 17,
                    ..PadState::default()
                }
        })
    });
    println!("boutons transmis : {forwarded} en {:?}", started.elapsed());
    assert!(forwarded, "{:?}", xinput::state(out));

    original.send(&PadState {
        lx: 32767,
        ..pressed
    });
    let started = Instant::now();
    let pushed = until(Duration::from_secs(2), || {
        xinput::state(out).is_some_and(|(_, state)| state.lx > 30_000)
    });
    println!(
        "stick poussé transmis : {pushed} en {:?} ({:?})",
        started.elapsed(),
        xinput::state(out).map(|(_, state)| (state.lx, state.ly))
    );
    assert!(pushed);
    original.send(&resting);

    let shake = Rumble {
        large: 180,
        small: 60,
    };
    assert!(xinput::vibrate(out, shake));
    let started = Instant::now();
    let felt = until(Duration::from_secs(2), || original.shake() == shake);
    println!(
        "vibration rendue à l'originale : {felt} en {:?} ({:?})",
        started.elapsed(),
        original.shake()
    );
    assert!(xinput::vibrate(out, Rumble::default()));
    let quiet = until(Duration::from_secs(2), || {
        original.shake() == Rumble::default()
    });
    assert!(felt && quiet, "la vibration ne revient pas à l'originale");

    hub.edit_settings(|s| s.filter.enabled = false);
    let raw = until(Duration::from_secs(2), || {
        original.send(&resting);
        xinput::state(out).is_some_and(|(_, state)| state == resting)
    });
    println!("correction coupée, état brut transmis : {raw}");
    assert!(raw);

    drop(original);
    let gone = until(Duration::from_secs(8), || {
        hub.snapshot(&mut snap);
        snap.devices.is_empty() && xinput::claims().is_empty()
    });
    println!("originale retirée, manette corrigée retirée : {gone}");
    describe(&snap);
    assert!(gone);
    hub.shutdown();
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

    let devices = hid_instances();
    let target: Vec<String> = devices
        .iter()
        .find(|id| id.contains(XBOX_VENDOR))
        .or(devices.first())
        .cloned()
        .into_iter()
        .collect();
    println!("cible : {target:?}");
    println!(
        "cibles de masquage : {:#?}",
        platform::hide_targets_of_everything()
    );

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

    assert!(!target.is_empty(), "aucun périphérique HID pour l'essai");
    assert_eq!(on, Shield::Active(target.len()));
    assert_eq!(off, Shield::Idle);
}
