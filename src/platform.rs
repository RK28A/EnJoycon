use crate::hide::{self, Cli};
use crate::hub::Scanner;
use crate::setup::{Backend, Fault, Launch};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[cfg(windows)]
mod imp {
    use crate::hid::HidScanner;
    use crate::hub::Scanner;
    use crate::setup::{Fault, Launch};
    use std::ffi::c_void;
    use std::fs::File;
    use std::io::{Read, Write};
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::ptr::{null, null_mut};
    use std::thread;
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
        CM_Get_Device_Interface_PropertyW, CR_SUCCESS,
    };
    use windows_sys::Win32::Devices::Properties::{DEVPKEY_Device_InstanceId, DEVPROP_TYPE_STRING};
    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, ERROR_CANCELLED, ERROR_SUCCESS, HWND,
        LPARAM, LRESULT, WAIT_OBJECT_0, WAIT_TIMEOUT, WPARAM,
    };
    use windows_sys::Win32::Networking::WinInet::{
        HttpQueryInfoW, InternetCloseHandle, InternetOpenUrlW, InternetOpenW, InternetReadFile,
        InternetSetOptionW, HTTP_QUERY_CONTENT_LENGTH, HTTP_QUERY_FLAG_NUMBER,
        HTTP_QUERY_STATUS_CODE, INTERNET_FLAG_NO_AUTH, INTERNET_FLAG_NO_CACHE_WRITE,
        INTERNET_FLAG_NO_COOKIES, INTERNET_FLAG_NO_UI, INTERNET_FLAG_RELOAD,
        INTERNET_OPEN_TYPE_PRECONFIG, INTERNET_OPTION_CONNECT_TIMEOUT,
        INTERNET_OPTION_RECEIVE_TIMEOUT, INTERNET_OPTION_SEND_TIMEOUT,
    };
    use windows_sys::Win32::System::Com::{
        CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
    };
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
    use windows_sys::Win32::System::SystemInformation::GetTickCount64;
    use windows_sys::Win32::System::Threading::{
        CreateMutexW, GetExitCodeProcess, WaitForSingleObject, CREATE_NO_WINDOW,
    };
    use windows_sys::Win32::UI::Shell::{
        DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass, ShellExecuteExW, ShellExecuteW,
        SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        MessageBoxW, MB_ICONERROR, MB_ICONINFORMATION, MB_OK, SW_SHOWNORMAL, WM_ENDSESSION,
        WM_NCDESTROY,
    };

    const NET_TIMEOUT_MS: u32 = 20_000;
    const MAX_DOWNLOAD: u64 = 256 * 1024 * 1024;
    const INSTALL_TIMEOUT_MS: u32 = 15 * 60 * 1000;
    const CLI_TIMEOUT: Duration = Duration::from_secs(4);
    const CLI_NAME: &str = "HidHideCLI.exe";
    const SESSION_HOOK: usize = 0x454A;
    const HIDHIDE_KEYS: [&str; 3] = [
        r"SOFTWARE\Nefarius Software Solutions e.U.\Nefarius Software Solutions e.U. HidHide",
        r"SOFTWARE\Classes\SOFTWARE\Nefarius Software Solutions e.U.\Nefarius Software Solutions e.U. HidHide",
        r"SOFTWARE\Nefarius Software Solutions e.U.\HidHide",
    ];

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn text(buf: &[u16], bytes: u32) -> Option<String> {
        let len = (bytes as usize / 2).min(buf.len());
        let text = String::from_utf16_lossy(&buf[..len]);
        let text = text.trim_end_matches('\0').trim();
        (!text.is_empty()).then(|| text.to_owned())
    }

    pub fn open(target: &str) {
        let verb = wide("open");
        let target = wide(target);
        unsafe {
            ShellExecuteW(
                null_mut(),
                verb.as_ptr(),
                target.as_ptr(),
                null(),
                null(),
                SW_SHOWNORMAL,
            );
        }
    }

    pub fn alert(text: &str, error: bool) {
        let text = wide(text);
        let title = wide("EnJoycon");
        let style = MB_OK
            | if error {
                MB_ICONERROR
            } else {
                MB_ICONINFORMATION
            };
        unsafe {
            MessageBoxW(null_mut(), text.as_ptr(), title.as_ptr(), style);
        }
    }

    pub fn first_instance() -> bool {
        let name = wide("Local\\EnJoycon.instance");
        let handle = unsafe { CreateMutexW(null(), 0, name.as_ptr()) };
        !handle.is_null() && unsafe { GetLastError() } != ERROR_ALREADY_EXISTS
    }

    pub fn scanner() -> Option<Box<dyn Scanner>> {
        Some(Box::new(HidScanner::new()))
    }

    type Action = Box<dyn Fn()>;

    unsafe extern "system" fn session_proc(
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _id: usize,
        data: usize,
    ) -> LRESULT {
        let action = data as *mut Action;
        if message == WM_ENDSESSION && wparam != 0 {
            unsafe { (*action)() };
        }
        if message == WM_NCDESTROY {
            unsafe {
                RemoveWindowSubclass(window, Some(session_proc), SESSION_HOOK);
                drop(Box::from_raw(action));
            }
        }
        unsafe { DefSubclassProc(window, message, wparam, lparam) }
    }

    pub fn on_session_end(window: isize, action: Action) -> bool {
        let data = Box::into_raw(Box::new(action));
        let hooked = unsafe {
            SetWindowSubclass(
                window as HWND,
                Some(session_proc),
                SESSION_HOOK,
                data as usize,
            )
        } != 0;
        if !hooked {
            drop(unsafe { Box::from_raw(data) });
        }
        hooked
    }

    struct Net(*mut c_void);

    impl Drop for Net {
        fn drop(&mut self) {
            unsafe {
                InternetCloseHandle(self.0);
            }
        }
    }

    fn net_fault(stage: &str) -> Fault {
        Fault::Network(format!("{stage} : erreur {}", unsafe { GetLastError() }))
    }

    pub fn download(
        url: &str,
        dest: &Path,
        progress: &mut dyn FnMut(u64, Option<u64>),
    ) -> Result<(), Fault> {
        let agent = wide(concat!("EnJoycon/", env!("CARGO_PKG_VERSION")));
        let session = unsafe {
            InternetOpenW(
                agent.as_ptr(),
                INTERNET_OPEN_TYPE_PRECONFIG,
                null(),
                null(),
                0,
            )
        };
        if session.is_null() {
            return Err(net_fault("ouverture"));
        }
        let session = Net(session);
        for option in [
            INTERNET_OPTION_CONNECT_TIMEOUT,
            INTERNET_OPTION_SEND_TIMEOUT,
            INTERNET_OPTION_RECEIVE_TIMEOUT,
        ] {
            unsafe {
                InternetSetOptionW(session.0, option, (&NET_TIMEOUT_MS as *const u32).cast(), 4);
            }
        }
        let target = wide(url);
        let flags = INTERNET_FLAG_RELOAD
            | INTERNET_FLAG_NO_CACHE_WRITE
            | INTERNET_FLAG_NO_UI
            | INTERNET_FLAG_NO_COOKIES
            | INTERNET_FLAG_NO_AUTH;
        let request = unsafe { InternetOpenUrlW(session.0, target.as_ptr(), null(), 0, flags, 0) };
        if request.is_null() {
            return Err(net_fault("connexion"));
        }
        let request = Net(request);
        let number = |level: u32| {
            let mut value = 0u32;
            let mut size = 4u32;
            let ok = unsafe {
                HttpQueryInfoW(
                    request.0,
                    level | HTTP_QUERY_FLAG_NUMBER,
                    (&mut value as *mut u32).cast(),
                    &mut size,
                    null_mut(),
                )
            };
            (ok != 0).then_some(value)
        };
        match number(HTTP_QUERY_STATUS_CODE) {
            Some(200) => {}
            Some(code) => return Err(Fault::Network(format!("réponse HTTP {code}"))),
            None => return Err(net_fault("réponse")),
        }
        let total = number(HTTP_QUERY_CONTENT_LENGTH).map(u64::from);
        let storage = |e: std::io::Error| Fault::Storage(e.to_string());
        let mut file = File::create(dest).map_err(storage)?;
        let mut buf = vec![0u8; 64 * 1024];
        let mut received = 0u64;
        loop {
            let mut read = 0u32;
            let ok = unsafe {
                InternetReadFile(
                    request.0,
                    buf.as_mut_ptr().cast(),
                    buf.len() as u32,
                    &mut read,
                )
            };
            if ok == 0 {
                return Err(net_fault("lecture"));
            }
            if read == 0 {
                break;
            }
            file.write_all(&buf[..read as usize]).map_err(storage)?;
            received += u64::from(read);
            if received > MAX_DOWNLOAD {
                return Err(Fault::Network("fichier trop volumineux".into()));
            }
            progress(received, total);
        }
        file.sync_all().map_err(storage)?;
        match total {
            Some(total) if total != received => Err(Fault::Network(format!(
                "{received} octets reçus sur {total}"
            ))),
            _ => Ok(()),
        }
    }

    pub fn launch(
        file: &Path,
        args: &str,
        elevated: bool,
        started: &mut dyn FnMut(),
    ) -> Result<u32, Launch> {
        let verb = wide(if elevated { "runas" } else { "open" });
        let path: Vec<u16> = file
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let params = wide(args);
        let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
        info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
        info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI;
        info.lpVerb = verb.as_ptr();
        info.lpFile = path.as_ptr();
        info.lpParameters = params.as_ptr();
        info.nShow = SW_SHOWNORMAL;

        let apartment = (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32;
        let com = unsafe { CoInitializeEx(null(), apartment) } >= 0;
        let launched = unsafe { ShellExecuteExW(&mut info) } != 0;
        let error = unsafe { GetLastError() };
        if com {
            unsafe {
                CoUninitialize();
            }
        }
        if !launched {
            return Err(if error == ERROR_CANCELLED {
                Launch::Refused
            } else {
                Launch::Failed(format!("lancement : erreur {error}"))
            });
        }
        if info.hProcess.is_null() {
            return Err(Launch::Failed("aucun processus créé".into()));
        }
        started();
        let waited = unsafe { WaitForSingleObject(info.hProcess, INSTALL_TIMEOUT_MS) };
        let mut code = 0u32;
        let outcome = if waited == WAIT_TIMEOUT {
            Err(Launch::Stalled)
        } else if waited == WAIT_OBJECT_0
            && unsafe { GetExitCodeProcess(info.hProcess, &mut code) } != 0
        {
            Ok(code)
        } else {
            Err(Launch::Failed(format!("attente : erreur {}", unsafe {
                GetLastError()
            })))
        };
        unsafe {
            CloseHandle(info.hProcess);
        }
        outcome
    }

    pub fn quiet(exe: &Path, command: &str, argument: Option<&str>) -> Option<Vec<u8>> {
        let mut process = Command::new(exe);
        process.raw_arg(command);
        if let Some(argument) = argument {
            if argument.contains('"') || argument.ends_with('\\') {
                return None;
            }
            process.raw_arg(format!("\"{argument}\""));
        }
        process
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW);
        let mut child = process.spawn().ok()?;
        let mut pipe = child.stdout.take()?;
        let reader = thread::spawn(move || {
            let mut out = Vec::new();
            let _ = pipe.read_to_end(&mut out);
            out
        });
        let deadline = Instant::now() + CLI_TIMEOUT;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
            }
        };
        let out = reader.join().ok()?;
        status.filter(|s| s.success()).map(|_| out)
    }

    fn registry_string(key: &str, value: &str) -> Option<String> {
        let key = wide(key);
        let value = wide(value);
        let mut buf = [0u16; 520];
        let mut size = std::mem::size_of_val(&buf) as u32;
        let status = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                key.as_ptr(),
                value.as_ptr(),
                RRF_RT_REG_SZ,
                null_mut(),
                buf.as_mut_ptr().cast(),
                &mut size,
            )
        };
        if status != ERROR_SUCCESS {
            return None;
        }
        text(&buf, size)
    }

    pub fn hidhide_cli() -> Option<PathBuf> {
        let mut roots: Vec<PathBuf> = HIDHIDE_KEYS
            .iter()
            .filter_map(|key| registry_string(key, "Path"))
            .map(PathBuf::from)
            .collect();
        for var in ["ProgramW6432", "ProgramFiles"] {
            if let Some(base) = std::env::var_os(var) {
                roots.push(
                    PathBuf::from(base)
                        .join("Nefarius Software Solutions")
                        .join("HidHide"),
                );
            }
        }
        roots
            .iter()
            .flat_map(|root| [root.join("x64").join(CLI_NAME), root.join(CLI_NAME)])
            .find(|path| path.is_file())
    }

    pub fn uptime() -> Option<Duration> {
        Some(Duration::from_millis(unsafe { GetTickCount64() }))
    }

    fn emulated() -> bool {
        let ntdll = wide("ntdll.dll");
        let module = unsafe { GetModuleHandleW(ntdll.as_ptr()) };
        !module.is_null()
            && unsafe { GetProcAddress(module, c"wine_get_version".as_ptr().cast()) }.is_some()
    }

    pub fn instance_id(interface: &str) -> Option<String> {
        if emulated() {
            return None;
        }
        let path = wide(interface);
        let mut kind = 0u32;
        let mut buf = [0u16; 512];
        let mut size = std::mem::size_of_val(&buf) as u32;
        let status = unsafe {
            CM_Get_Device_Interface_PropertyW(
                path.as_ptr(),
                &DEVPKEY_Device_InstanceId,
                &mut kind,
                buf.as_mut_ptr().cast(),
                &mut size,
                0,
            )
        };
        if status != CR_SUCCESS || kind != DEVPROP_TYPE_STRING {
            return None;
        }
        text(&buf, size)
    }
}

#[cfg(not(windows))]
mod imp {
    use crate::hub::Scanner;
    use crate::setup::{Fault, Launch};
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    const ELSEWHERE: &str = "indisponible hors de Windows";

    pub fn open(target: &str) {
        let _ = std::process::Command::new("xdg-open").arg(target).spawn();
    }

    pub fn alert(text: &str, _error: bool) {
        eprintln!("EnJoycon : {text}");
    }

    pub fn first_instance() -> bool {
        true
    }

    pub fn scanner() -> Option<Box<dyn Scanner>> {
        None
    }

    pub fn on_session_end(_window: isize, _action: Box<dyn Fn()>) -> bool {
        false
    }

    pub fn download(
        _url: &str,
        _dest: &Path,
        _progress: &mut dyn FnMut(u64, Option<u64>),
    ) -> Result<(), Fault> {
        Err(Fault::Network(ELSEWHERE.into()))
    }

    pub fn launch(
        _file: &Path,
        _args: &str,
        _elevated: bool,
        _started: &mut dyn FnMut(),
    ) -> Result<u32, Launch> {
        Err(Launch::Failed(ELSEWHERE.into()))
    }

    pub fn quiet(_exe: &Path, _command: &str, _argument: Option<&str>) -> Option<Vec<u8>> {
        None
    }

    pub fn hidhide_cli() -> Option<PathBuf> {
        None
    }

    pub fn uptime() -> Option<Duration> {
        None
    }

    pub fn instance_id(_interface: &str) -> Option<String> {
        None
    }
}

pub fn open(target: &str) {
    imp::open(target);
}

pub fn alert(text: &str, error: bool) {
    imp::alert(text, error);
}

pub fn first_instance() -> bool {
    imp::first_instance()
}

pub fn scanner() -> Option<Box<dyn Scanner>> {
    imp::scanner()
}

pub fn on_session_end(window: &impl HasWindowHandle, action: impl Fn() + 'static) {
    if let Ok(RawWindowHandle::Win32(native)) = window.window_handle().map(|h| h.as_raw()) {
        imp::on_session_end(native.hwnd.get(), Box::new(action));
    }
}

pub struct System;

impl Backend for System {
    fn download(
        &self,
        url: &str,
        dest: &Path,
        progress: &mut dyn FnMut(u64, Option<u64>),
    ) -> Result<(), Fault> {
        imp::download(url, dest, progress)
    }

    fn launch(&self, file: &Path, args: &str, started: &mut dyn FnMut()) -> Result<u32, Launch> {
        imp::launch(file, args, true, started)
    }
}

pub struct HidHideCli(pub PathBuf);

impl Cli for HidHideCli {
    fn run(&mut self, command: &str, argument: Option<&str>) -> Option<String> {
        imp::quiet(&self.0, command, argument).map(|bytes| hide::decode(&bytes))
    }
}

pub fn hidhide_cli() -> Option<PathBuf> {
    imp::hidhide_cli()
}

pub fn uptime() -> Option<Duration> {
    imp::uptime()
}

pub fn instance_id(interface: &str) -> Option<String> {
    imp::instance_id(interface).or_else(|| hide::instance_from_path(interface))
}

pub fn executable() -> String {
    let path = std::env::current_exe()
        .ok()
        .and_then(|path| path.to_str().map(str::to_owned))
        .unwrap_or_default();
    plain_path(&path)
}

fn plain_path(path: &str) -> String {
    match path.strip_prefix(r"\\?\UNC\") {
        Some(share) => format!(r"\\{share}"),
        None => path.strip_prefix(r"\\?\").unwrap_or(path).to_owned(),
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    fn serve(replies: impl FnOnce(u16) -> Vec<Vec<u8>> + Send + 'static) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        thread::spawn(move || {
            for reply in replies(port) {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                let mut request = Vec::new();
                let mut byte = [0u8; 1];
                while !request.ends_with(b"\r\n\r\n") {
                    if stream.read(&mut byte).unwrap_or(0) == 0 {
                        break;
                    }
                    request.push(byte[0]);
                }
                let _ = stream.write_all(&reply);
                let _ = stream.flush();
            }
        });
        port
    }

    fn reply(status: &str, extra: &str, body: &[u8], announced: usize) -> Vec<u8> {
        let mut out = format!(
            "HTTP/1.1 {status}\r\n{extra}Content-Type: application/octet-stream\r\nContent-Length: {announced}\r\nConnection: close\r\n\r\n"
        )
        .into_bytes();
        out.extend_from_slice(body);
        out
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("enjoycon-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn downloads_through_a_redirect_and_reports_progress() {
        let body: Vec<u8> = (0..300_000u32).map(|i| (i * 31 % 251) as u8).collect();
        let served = body.clone();
        let port = serve(move |port| {
            vec![
                reply(
                    "302 Found",
                    &format!("Location: http://127.0.0.1:{port}/fichier.exe\r\n"),
                    b"",
                    0,
                ),
                reply("200 OK", "", &served, served.len()),
            ]
        });
        let dir = scratch("telechargement");
        let dest = dir.join("fichier.exe");
        let mut seen = Vec::new();
        let outcome = imp::download(
            &format!("http://127.0.0.1:{port}/depart"),
            &dest,
            &mut |received, total| seen.push((received, total)),
        );
        assert!(outcome.is_ok(), "{outcome:?}");
        assert_eq!(std::fs::read(&dest).unwrap(), body);
        assert_eq!(seen.last(), Some(&(300_000, Some(300_000))));
        assert!(seen.windows(2).all(|w| w[0].0 < w[1].0));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rejects_error_pages_and_truncated_downloads() {
        let dir = scratch("erreurs");
        let dest = dir.join("fichier.exe");

        let port = serve(|_| vec![reply("404 Not Found", "", b"introuvable", 11)]);
        let missing = imp::download(
            &format!("http://127.0.0.1:{port}/absent"),
            &dest,
            &mut |_, _| {},
        );
        assert!(matches!(missing, Err(Fault::Network(_))), "{missing:?}");

        let port = serve(|_| vec![reply("200 OK", "", &[7u8; 500], 1000)]);
        let cut = imp::download(
            &format!("http://127.0.0.1:{port}/coupe"),
            &dest,
            &mut |_, _| {},
        );
        assert!(matches!(cut, Err(Fault::Network(_))), "{cut:?}");

        let offline = imp::download("http://127.0.0.1:9/ferme", &dest, &mut |_, _| {});
        assert!(matches!(offline, Err(Fault::Network(_))), "{offline:?}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn launches_a_program_and_returns_its_exit_code() {
        let mut started = 0;
        let code = imp::launch(Path::new("cmd.exe"), "/c exit 7", false, &mut || {
            started += 1
        });
        assert!(matches!(code, Ok(7)), "{code:?}");
        assert_eq!(started, 1);
        let missing = imp::launch(Path::new("enjoycon-absent.exe"), "", false, &mut || {
            started += 1
        });
        assert!(matches!(missing, Err(Launch::Failed(_))), "{missing:?}");
        assert_eq!(started, 1);
    }

    #[test]
    fn runs_a_console_tool_quietly_and_reads_its_output() {
        let mut cli = HidHideCli(PathBuf::from("cmd.exe"));
        let out = cli.run("/c", Some("echo --cloak-on"));
        assert_eq!(out.as_deref().map(str::trim), Some("--cloak-on"));
        assert_eq!(cli.run("/c", Some("exit 3")), None);
        assert_eq!(cli.run("/c", Some("echo \"")), None);
        let mut absent = HidHideCli(PathBuf::from("enjoycon-absent.exe"));
        assert_eq!(absent.run("--cloak-state", None), None);
    }

    #[test]
    fn runs_the_cleanup_only_when_the_session_really_ends() {
        use std::cell::Cell;
        use std::ptr::{null, null_mut};
        use std::rc::Rc;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, SendMessageW, WM_ENDSESSION, WM_QUERYENDSESSION,
        };

        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        let window = unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                null(),
                0,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            )
        };
        assert!(!window.is_null());
        let runs = Rc::new(Cell::new(0));
        let seen = runs.clone();
        assert!(imp::on_session_end(
            window as isize,
            Box::new(move || seen.set(seen.get() + 1))
        ));
        unsafe {
            SendMessageW(window, WM_QUERYENDSESSION, 0, 0);
            SendMessageW(window, WM_ENDSESSION, 0, 0);
        }
        assert_eq!(runs.get(), 0);
        unsafe {
            SendMessageW(window, WM_ENDSESSION, 1, 0);
        }
        assert_eq!(runs.get(), 1);
        assert_eq!(Rc::strong_count(&runs), 2);
        assert_ne!(unsafe { DestroyWindow(window) }, 0);
        assert_eq!(Rc::strong_count(&runs), 1);
    }

    #[test]
    fn reads_the_machine_state_without_failing() {
        assert!(uptime().is_some_and(|up| up > Duration::ZERO));
        assert!(executable().to_lowercase().ends_with(".exe"));
        assert_eq!(
            instance_id(
                r"\\?\hid#vid_057e&pid_2009#7&1a2b3c&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}"
            )
            .as_deref(),
            Some(r"HID\VID_057E&PID_2009\7&1A2B3C&0&0000")
        );
        let _ = hidhide_cli();
        assert_eq!(
            plain_path(r"\\?\C:\Jeux\EnJoycon.exe"),
            r"C:\Jeux\EnJoycon.exe"
        );
        assert_eq!(
            plain_path(r"\\?\UNC\nas\jeux\EnJoycon.exe"),
            r"\\nas\jeux\EnJoycon.exe"
        );
        assert_eq!(plain_path(r"C:\Jeux\EnJoycon.exe"), r"C:\Jeux\EnJoycon.exe");
    }
}
