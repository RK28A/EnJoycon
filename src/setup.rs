use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::Path;

const REBOOT_REQUIRED: u32 = 3010;
const REBOOT_STARTED: u32 = 1641;

pub struct Package {
    pub file: &'static str,
    pub url: &'static str,
    pub page: &'static str,
    pub sha256: &'static str,
    pub args: &'static str,
}

pub const VIGEMBUS: Package = Package {
    file: "ViGEmBus_1.22.0_x64_x86_arm64.exe",
    url: "https://github.com/nefarius/ViGEmBus/releases/download/v1.22.0/ViGEmBus_1.22.0_x64_x86_arm64.exe",
    page: "https://github.com/nefarius/ViGEmBus/releases/tag/v1.22.0",
    sha256: "89220A7865076B342892F98865F3499FB7C4CFD673159E89D352C360FD014C6A",
    args: "/exenoui /qn /norestart",
};

pub const HIDHIDE: Package = Package {
    file: "HidHide_1.5.230_x64.exe",
    url: "https://github.com/nefarius/HidHide/releases/download/v1.5.230.0/HidHide_1.5.230_x64.exe",
    page: "https://github.com/nefarius/HidHide/releases/tag/v1.5.230.0",
    sha256: "F4BBBCB82E6258641B887C74BC81C4C5F66E4AA811808DFC304347687B7605F6",
    args: "/exenoui /qn /norestart",
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    ViGEmBus,
    HidHide,
}

impl Tool {
    pub const COUNT: usize = 2;

    pub fn index(self) -> usize {
        match self {
            Tool::ViGEmBus => 0,
            Tool::HidHide => 1,
        }
    }

    pub fn package(self) -> &'static Package {
        match self {
            Tool::ViGEmBus => &VIGEMBUS,
            Tool::HidHide => &HIDHIDE,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Downloading { received: u64, total: Option<u64> },
    Verifying,
    Consent,
    Installing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    Network,
    Storage,
    Integrity,
    Refused,
    Blocked,
    Stalled,
    Installer(u32),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Job {
    #[default]
    Idle,
    Running(Step),
    Done {
        restart: bool,
    },
    Failed {
        failure: Failure,
        attempts: u8,
    },
}

#[derive(Debug)]
pub enum Fault {
    Network(String),
    Storage(String),
}

#[derive(Debug)]
pub enum Launch {
    Refused,
    Stalled,
    Failed(String),
}

pub trait Backend {
    fn download(
        &self,
        url: &str,
        dest: &Path,
        progress: &mut dyn FnMut(u64, Option<u64>),
    ) -> Result<(), Fault>;

    fn launch(&self, file: &Path, args: &str, started: &mut dyn FnMut()) -> Result<u32, Launch>;
}

#[derive(Debug, PartialEq, Eq)]
pub struct Error {
    pub failure: Failure,
    pub detail: String,
}

impl Error {
    fn new(failure: Failure, detail: impl ToString) -> Self {
        Self {
            failure,
            detail: detail.to_string(),
        }
    }
}

pub fn digest(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

pub fn run(
    package: &Package,
    dir: &Path,
    backend: &dyn Backend,
    report: &mut dyn FnMut(Step),
) -> Result<bool, Error> {
    fs::create_dir_all(dir).map_err(|e| Error::new(Failure::Storage, e))?;
    let dest = dir.join(package.file);
    let _ = fs::remove_file(&dest);
    let outcome = fetch_and_install(package, &dest, backend, report);
    let _ = fs::remove_file(&dest);
    outcome
}

fn fetch_and_install(
    package: &Package,
    dest: &Path,
    backend: &dyn Backend,
    report: &mut dyn FnMut(Step),
) -> Result<bool, Error> {
    report(Step::Downloading {
        received: 0,
        total: None,
    });
    backend
        .download(package.url, dest, &mut |received, total| {
            report(Step::Downloading { received, total })
        })
        .map_err(|fault| match fault {
            Fault::Network(detail) => Error::new(Failure::Network, detail),
            Fault::Storage(detail) => Error::new(Failure::Storage, detail),
        })?;

    report(Step::Verifying);
    let actual = digest(dest).map_err(|e| Error::new(Failure::Storage, e))?;
    if !actual.eq_ignore_ascii_case(package.sha256) {
        return Err(Error::new(
            Failure::Integrity,
            format!("attendu {}, reçu {actual}", package.sha256),
        ));
    }

    report(Step::Consent);
    match backend.launch(dest, package.args, &mut || report(Step::Installing)) {
        Ok(0) => Ok(false),
        Ok(REBOOT_REQUIRED | REBOOT_STARTED) => Ok(true),
        Ok(code) => Err(Error::new(Failure::Installer(code), format!("code {code}"))),
        Err(Launch::Refused) => Err(Error::new(Failure::Refused, "élévation refusée")),
        Err(Launch::Stalled) => Err(Error::new(Failure::Stalled, "délai dépassé")),
        Err(Launch::Failed(detail)) => Err(Error::new(Failure::Blocked, detail)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::path::PathBuf;

    type Exit = fn() -> Result<u32, Launch>;

    struct Fake {
        body: Vec<u8>,
        fault: Option<fn() -> Fault>,
        exit: Exit,
        launches: RefCell<Vec<(String, bool)>>,
        downloads: Cell<u32>,
    }

    impl Fake {
        fn serving(body: &[u8]) -> Self {
            Self {
                body: body.to_vec(),
                fault: None,
                exit: || Ok(0),
                launches: RefCell::new(Vec::new()),
                downloads: Cell::new(0),
            }
        }
    }

    impl Backend for Fake {
        fn download(
            &self,
            _url: &str,
            dest: &Path,
            progress: &mut dyn FnMut(u64, Option<u64>),
        ) -> Result<(), Fault> {
            self.downloads.set(self.downloads.get() + 1);
            if let Some(fault) = self.fault {
                return Err(fault());
            }
            let total = self.body.len() as u64;
            progress(total / 2, Some(total));
            fs::write(dest, &self.body).map_err(|e| Fault::Storage(e.to_string()))?;
            progress(total, Some(total));
            Ok(())
        }

        fn launch(
            &self,
            file: &Path,
            args: &str,
            started: &mut dyn FnMut(),
        ) -> Result<u32, Launch> {
            self.launches
                .borrow_mut()
                .push((args.to_owned(), file.is_file()));
            let exit = (self.exit)();
            if !matches!(exit, Err(Launch::Refused | Launch::Failed(_))) {
                started();
            }
            exit
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("enjoycon-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn package_for(body: &[u8], dir: &Path) -> Package {
        fs::create_dir_all(dir).unwrap();
        let sample = dir.join("sample");
        fs::write(&sample, body).unwrap();
        let sha256: &'static str = Box::leak(digest(&sample).unwrap().into_boxed_str());
        fs::remove_file(sample).unwrap();
        Package {
            file: "essai.exe",
            url: "https://example.invalid/essai.exe",
            page: "https://example.invalid/",
            sha256,
            args: "/silencieux",
        }
    }

    #[test]
    fn digest_matches_the_reference_vector() {
        let dir = scratch("digest");
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("abc");
        fs::write(&file, b"abc").unwrap();
        assert_eq!(
            digest(&file).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn pinned_packages_are_well_formed() {
        for tool in [Tool::ViGEmBus, Tool::HidHide] {
            let package = tool.package();
            assert_eq!(package.sha256.len(), 64, "{}", package.file);
            assert!(package.sha256.chars().all(|c| c.is_ascii_hexdigit()));
            assert!(package.url.starts_with("https://github.com/nefarius/"));
            assert!(package.url.ends_with(package.file));
            assert!(package.page.starts_with("https://github.com/nefarius/"));
        }
        assert_ne!(Tool::ViGEmBus.index(), Tool::HidHide.index());
        assert!(Tool::HidHide.index() < Tool::COUNT);
    }

    #[test]
    fn installs_when_the_download_matches() {
        let dir = scratch("ok");
        let package = package_for(b"un installateur", &dir);
        let backend = Fake::serving(b"un installateur");
        let mut steps = Vec::new();
        let outcome = run(&package, &dir, &backend, &mut |s| steps.push(s));
        assert_eq!(outcome, Ok(false));
        assert_eq!(
            steps,
            vec![
                Step::Downloading {
                    received: 0,
                    total: None
                },
                Step::Downloading {
                    received: 7,
                    total: Some(15)
                },
                Step::Downloading {
                    received: 15,
                    total: Some(15)
                },
                Step::Verifying,
                Step::Consent,
                Step::Installing,
            ]
        );
        assert_eq!(
            *backend.launches.borrow(),
            vec![("/silencieux".to_owned(), true)]
        );
        assert!(!dir.join(package.file).exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn never_launches_a_download_that_does_not_match() {
        let dir = scratch("altere");
        let package = package_for(b"un installateur", &dir);
        let backend = Fake::serving(b"un installateur modifie");
        let outcome = run(&package, &dir, &backend, &mut |_| {});
        assert_eq!(outcome.unwrap_err().failure, Failure::Integrity);
        assert!(backend.launches.borrow().is_empty());
        assert!(!dir.join(package.file).exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn maps_installer_exit_codes() {
        let dir = scratch("codes");
        let package = package_for(b"x", &dir);
        let cases: [(Exit, Result<bool, Failure>); 6] = [
            (|| Ok(3010), Ok(true)),
            (|| Ok(1641), Ok(true)),
            (|| Ok(1603), Err(Failure::Installer(1603))),
            (|| Err(Launch::Refused), Err(Failure::Refused)),
            (|| Err(Launch::Stalled), Err(Failure::Stalled)),
            (
                || Err(Launch::Failed("bloqué".into())),
                Err(Failure::Blocked),
            ),
        ];
        for (exit, expected) in cases {
            let mut backend = Fake::serving(b"x");
            backend.exit = exit;
            let mut last = None;
            let outcome =
                run(&package, &dir, &backend, &mut |s| last = Some(s)).map_err(|e| e.failure);
            assert_eq!(outcome, expected);
            let accepted = !matches!(expected, Err(Failure::Refused | Failure::Blocked));
            assert_eq!(last == Some(Step::Installing), accepted);
            assert!(!dir.join(package.file).exists());
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn download_faults_stop_before_anything_runs() {
        let dir = scratch("reseau");
        let package = package_for(b"x", &dir);
        let cases: [(fn() -> Fault, Failure); 2] = [
            (|| Fault::Network("hors ligne".into()), Failure::Network),
            (|| Fault::Storage("disque plein".into()), Failure::Storage),
        ];
        for (fault, expected) in cases {
            let mut backend = Fake::serving(b"x");
            backend.fault = Some(fault);
            let outcome = run(&package, &dir, &backend, &mut |_| {});
            assert_eq!(outcome.unwrap_err().failure, expected);
            assert_eq!(backend.downloads.get(), 1);
            assert!(backend.launches.borrow().is_empty());
        }
        fs::remove_dir_all(dir).unwrap();
    }
}
