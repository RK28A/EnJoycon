use crate::hub::Scanner;

#[cfg(windows)]
mod imp {
    use crate::hid::HidScanner;
    use crate::hub::Scanner;
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
    use windows_sys::Win32::System::Threading::CreateMutexW;
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        MessageBoxW, MB_ICONERROR, MB_ICONINFORMATION, MB_OK, SW_SHOWNORMAL,
    };

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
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
}

#[cfg(not(windows))]
mod imp {
    use crate::hub::Scanner;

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
