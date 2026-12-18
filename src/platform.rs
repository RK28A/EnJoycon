use crate::hide::{self, Cli};
use crate::hub::Scanner;
use crate::setup::{Backend, Fault, Launch};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[cfg(windows)]
mod imp {
    use crate::hub::Scanner;
    use crate::setup::{Fault, Launch};
    use crate::xinput::{self, XInputScanner};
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
    use windows_sys::core::GUID;
    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
        CM_Get_Child, CM_Get_DevNode_Registry_PropertyW, CM_Get_Device_IDW,
        CM_Get_Device_Interface_ListW, CM_Get_Device_Interface_List_SizeW,
        CM_Get_Device_Interface_PropertyW, CM_Get_Parent, CM_Get_Sibling, CM_Locate_DevNodeW,
        CM_DRP_BASE_CONTAINERID, CM_DRP_CLASSGUID, CM_DRP_HARDWAREID, CM_DRP_SERVICE,
        CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CM_LOCATE_DEVNODE_NORMAL, CR_BUFFER_SMALL,
        CR_SUCCESS,
    };
    use windows_sys::Win32::Devices::Properties::{DEVPKEY_Device_InstanceId, DEVPROP_TYPE_STRING};
    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, ERROR_CANCELLED, ERROR_SUCCESS,
        GENERIC_READ, GENERIC_WRITE, HANDLE, HWND, INVALID_HANDLE_VALUE, LPARAM, LRESULT,
        WAIT_OBJECT_0, WAIT_TIMEOUT, WPARAM,
    };
    use windows_sys::Win32::Networking::WinInet::{
        HttpQueryInfoW, InternetCloseHandle, InternetOpenUrlW, InternetOpenW, InternetReadFile,
        InternetSetOptionW, HTTP_QUERY_CONTENT_LENGTH, HTTP_QUERY_FLAG_NUMBER,
        HTTP_QUERY_STATUS_CODE, INTERNET_FLAG_NO_AUTH, INTERNET_FLAG_NO_CACHE_WRITE,
        INTERNET_FLAG_NO_COOKIES, INTERNET_FLAG_NO_UI, INTERNET_FLAG_RELOAD,
        INTERNET_OPEN_TYPE_PRECONFIG, INTERNET_OPTION_CONNECT_TIMEOUT,
        INTERNET_OPTION_RECEIVE_TIMEOUT, INTERNET_OPTION_SEND_TIMEOUT,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows_sys::Win32::System::Com::{
        CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
    };
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
    use windows_sys::Win32::System::SystemInformation::GetTickCount64;
    use windows_sys::Win32::System::Threading::{
        CreateMutexW, GetCurrentProcess, GetExitCodeProcess, TerminateProcess, WaitForSingleObject,
        CREATE_NO_WINDOW,
    };
    use windows_sys::Win32::System::IO::DeviceIoControl;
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
    const PROBE_TIMEOUT: Duration = Duration::from_secs(6);
    const PROBE_MARK: u32 = 0x40;
    const PROBE_PORTS: u32 = 0x0F;
    const XUSB: GUID = GUID::from_u128(0xEC87F1E3_C13B_4100_B5F7_8B84D54260CB);
    const XUSB_GET_LED_STATE: u32 = 0x8000_E008;
    const XUSB_SET_STATE: u32 = 0x8000_A010;
    const XUSB_LED_ONLY: u8 = 0x01;
    const HID_CLASS: &str = "{745a17a0-74d3-11d0-b6fe-00a0c90f57da}";
    const XNA_COMPOSITE: &str = "{d61ca365-5af4-4486-998b-9db4734c6ca3}";
    const XBOX_COMPOSITE: &str = "{05f5cfe2-4733-4950-a6bb-07aad01a3a84}";
    const SYSTEM_CONTAINER: &str = "{00000000-0000-0000-ffff-ffffffffffff}";
    const VIRTUAL_BUS: &str = "vigembus";
    const CLIMB: usize = 4;
    const DESCENT: usize = 3;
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
        Some(Box::new(XInputScanner::new()))
    }

    pub fn answer_probe() -> ! {
        let code = PROBE_MARK | xinput::survey() as u32;
        unsafe {
            TerminateProcess(GetCurrentProcess(), code);
        }
        std::process::exit(code as i32)
    }

    pub fn probe(source: &Path, dir: &Path, flag: &str) -> Option<u8> {
        let copy = dir.join("EnJoycon-sonde.exe");
        let same = |a: &Path, b: &Path| {
            let size = |p: &Path| std::fs::metadata(p).ok().map(|m| m.len());
            size(a).is_some() && size(a) == size(b)
        };
        if !same(source, &copy) {
            let _ = std::fs::create_dir_all(dir);
            let _ = std::fs::copy(source, &copy);
        }
        if !same(source, &copy) {
            return None;
        }
        let mut child = Command::new(&copy)
            .arg(flag)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .ok()?;
        let deadline = Instant::now() + PROBE_TIMEOUT;
        let code = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status.code()? as u32,
                Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(15)),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
            }
        };
        (code & !PROBE_PORTS == PROBE_MARK).then_some((code & PROBE_PORTS) as u8)
    }

    struct Device(HANDLE);

    impl Device {
        fn open(interface: &str) -> Option<Self> {
            let path = wide(interface);
            let handle = unsafe {
                CreateFileW(
                    path.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    null(),
                    OPEN_EXISTING,
                    FILE_ATTRIBUTE_NORMAL,
                    null_mut(),
                )
            };
            (handle != INVALID_HANDLE_VALUE && !handle.is_null()).then_some(Self(handle))
        }

        fn control(&self, code: u32, input: &[u8], output: &mut [u8]) -> Option<usize> {
            let mut returned = 0u32;
            let done = unsafe {
                DeviceIoControl(
                    self.0,
                    code,
                    input.as_ptr().cast(),
                    input.len() as u32,
                    if output.is_empty() {
                        null_mut()
                    } else {
                        output.as_mut_ptr().cast()
                    },
                    output.len() as u32,
                    &mut returned,
                    null_mut(),
                )
            };
            (done != 0).then_some(returned as usize)
        }
    }

    impl Drop for Device {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }

    pub fn led(interface: &str) -> Option<u8> {
        let device = Device::open(interface)?;
        let mut reply = [0u8; 3];
        let read = device.control(XUSB_GET_LED_STATE, &[0x01, 0x01, 0x00], &mut reply)?;
        (read >= reply.len()).then_some(reply[2])
    }

    pub fn light(interface: &str, led: u8) -> bool {
        Device::open(interface).is_some_and(|device| {
            device
                .control(XUSB_SET_STATE, &[0, led, 0, 0, XUSB_LED_ONLY], &mut [])
                .is_some()
        })
    }

    fn strings(buf: &[u16]) -> Vec<String> {
        buf.split(|unit| *unit == 0)
            .filter(|part| !part.is_empty())
            .map(String::from_utf16_lossy)
            .collect()
    }

    fn interfaces(class: &GUID) -> Vec<String> {
        if emulated() {
            return Vec::new();
        }
        for _ in 0..3 {
            let mut len = 0u32;
            let sized = unsafe {
                CM_Get_Device_Interface_List_SizeW(
                    &mut len,
                    class,
                    null(),
                    CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
                )
            };
            if sized != CR_SUCCESS || len <= 1 {
                break;
            }
            let mut buf = vec![0u16; len as usize];
            let listed = unsafe {
                CM_Get_Device_Interface_ListW(
                    class,
                    null(),
                    buf.as_mut_ptr(),
                    len,
                    CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
                )
            };
            match listed {
                CR_SUCCESS => return strings(&buf),
                CR_BUFFER_SMALL => continue,
                _ => break,
            }
        }
        Vec::new()
    }

    pub fn xusb_interfaces() -> Vec<String> {
        interfaces(&XUSB)
    }

    #[cfg(test)]
    pub fn hid_interfaces() -> Vec<String> {
        interfaces(&GUID::from_u128(0x4D1E55B2_F16F_11CF_88CB_001111000030))
    }

    fn node(id: &str) -> Option<u32> {
        let id = wide(id);
        let mut node = 0u32;
        let found = unsafe { CM_Locate_DevNodeW(&mut node, id.as_ptr(), CM_LOCATE_DEVNODE_NORMAL) };
        (found == CR_SUCCESS).then_some(node)
    }

    fn parent(node: u32) -> Option<u32> {
        let mut up = 0u32;
        (unsafe { CM_Get_Parent(&mut up, node, 0) } == CR_SUCCESS).then_some(up)
    }

    fn children(node: u32) -> Vec<u32> {
        let mut found = Vec::new();
        let mut next = 0u32;
        let mut more = unsafe { CM_Get_Child(&mut next, node, 0) } == CR_SUCCESS;
        while more && found.len() < 32 {
            found.push(next);
            let current = next;
            more = unsafe { CM_Get_Sibling(&mut next, current, 0) } == CR_SUCCESS;
        }
        found
    }

    fn node_id(node: u32) -> Option<String> {
        let mut buf = [0u16; 512];
        let read = unsafe { CM_Get_Device_IDW(node, buf.as_mut_ptr(), buf.len() as u32, 0) };
        if read != CR_SUCCESS {
            return None;
        }
        strings(&buf).into_iter().next().map(|id| id.to_uppercase())
    }

    fn node_strings(node: u32, property: u32) -> Vec<String> {
        let mut kind = 0u32;
        let mut buf = [0u16; 1024];
        let mut size = std::mem::size_of_val(&buf) as u32;
        let read = unsafe {
            CM_Get_DevNode_Registry_PropertyW(
                node,
                property,
                &mut kind,
                buf.as_mut_ptr().cast(),
                &mut size,
                0,
            )
        };
        if read != CR_SUCCESS {
            return Vec::new();
        }
        let len = (size as usize / 2).min(buf.len());
        strings(&buf[..len])
            .into_iter()
            .map(|text| text.to_lowercase())
            .collect()
    }

    fn node_text(node: u32, property: u32) -> Option<String> {
        node_strings(node, property).into_iter().next()
    }

    fn class_of(node: u32) -> Option<String> {
        node_text(node, CM_DRP_CLASSGUID)
    }

    fn filtered(node: u32) -> bool {
        class_of(node)
            .is_some_and(|class| [HID_CLASS, XNA_COMPOSITE, XBOX_COMPOSITE].contains(&&*class))
    }

    fn emulated_pad(node: u32) -> bool {
        let mut current = Some(node);
        for _ in 0..=CLIMB {
            let Some(at) = current else {
                break;
            };
            let named = node_text(at, CM_DRP_SERVICE).is_some_and(|s| s == VIRTUAL_BUS)
                || node_strings(at, CM_DRP_HARDWAREID)
                    .iter()
                    .any(|id| id.contains(VIRTUAL_BUS));
            if named {
                return true;
            }
            current = parent(at);
        }
        false
    }

    fn note(found: &mut Vec<String>, id: Option<String>) {
        if let Some(id) = id {
            if !found.contains(&id) {
                found.push(id);
            }
        }
    }

    fn gather(node: u32, depth: usize, found: &mut Vec<String>) {
        if depth >= DESCENT {
            return;
        }
        for child in children(node) {
            if class_of(child).as_deref() == Some(HID_CLASS) {
                note(found, node_id(child));
            }
            gather(child, depth + 1, found);
        }
    }

    fn physical(own: &[String]) -> Vec<(String, u32)> {
        let mut pads: Vec<(String, u32)> = Vec::new();
        for interface in xusb_interfaces() {
            if own.iter().any(|o| o.eq_ignore_ascii_case(&interface)) {
                continue;
            }
            let Some(id) = super::instance_id(&interface).map(|id| id.to_uppercase()) else {
                continue;
            };
            let Some(node) = node(&id) else {
                continue;
            };
            if !emulated_pad(node) && !pads.iter().any(|(known, _)| *known == id) {
                pads.push((id, node));
            }
        }
        pads
    }

    pub fn physical_pads(own: &[String]) -> Vec<String> {
        physical(own).into_iter().map(|(id, _)| id).collect()
    }

    pub fn hide_targets(own: &[String], every: bool) -> Vec<String> {
        let mut found = Vec::new();
        let pads = if every {
            xusb_interfaces()
                .iter()
                .filter_map(|interface| super::instance_id(interface))
                .filter_map(|id| node(&id).map(|node| (id.to_uppercase(), node)))
                .collect()
        } else {
            physical(own)
        };
        for (id, pad) in pads {
            note(&mut found, Some(id));
            gather(pad, 0, &mut found);
            let container = node_text(pad, CM_DRP_BASE_CONTAINERID)
                .filter(|container| container != SYSTEM_CONTAINER);
            let mut current = pad;
            for _ in 0..CLIMB {
                let Some(up) = parent(current) else {
                    break;
                };
                if container.is_none() || node_text(up, CM_DRP_BASE_CONTAINERID) != container {
                    break;
                }
                if filtered(up) {
                    note(&mut found, node_id(up));
                    gather(up, 0, &mut found);
                }
                current = up;
            }
        }
        found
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

    pub fn answer_probe() -> ! {
        std::process::exit(0)
    }

    pub fn probe(_source: &Path, _dir: &Path, _flag: &str) -> Option<u8> {
        None
    }

    pub fn hide_targets(_own: &[String], _every: bool) -> Vec<String> {
        Vec::new()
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

pub const PROBE_FLAG: &str = "--sonde";

pub fn answer_probe() -> ! {
    imp::answer_probe()
}

#[cfg(not(test))]
fn probe_source() -> Option<PathBuf> {
    std::env::current_exe().ok()
}

#[cfg(test)]
fn probe_source() -> Option<PathBuf> {
    std::env::var_os("ENJOYCON_EXE").map(PathBuf::from)
}

pub fn probe(dir: &Path) -> Option<u8> {
    imp::probe(&probe_source()?, dir, PROBE_FLAG)
}

#[cfg(windows)]
pub use imp::{led, light, physical_pads, xusb_interfaces};

pub fn originals() -> Vec<String> {
    #[cfg(windows)]
    let own = crate::xinput::own_interfaces();
    #[cfg(not(windows))]
    let own = Vec::new();
    imp::hide_targets(&own, false)
}

#[cfg(all(test, windows))]
pub use imp::hid_interfaces;

#[cfg(all(test, windows))]
pub fn hide_targets_of_everything() -> Vec<String> {
    imp::hide_targets(&[], true)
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
                r"\\?\hid#vid_045e&pid_0b12&ig_00#7&1a2b3c&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}"
            )
            .as_deref(),
            Some(r"HID\VID_045E&PID_0B12&IG_00\7&1A2B3C&0&0000")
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
