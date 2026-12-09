//! Ritocchi alla finestra nativa che `egui` non espone, più la scorciatoia
//! globale per le domande.
//!
//! Su Windows ogni finestra si porta dietro cornice e ombra disegnate dal
//! sistema: con una finestra trasparente restano staccate dalla pillola, come
//! un secondo rettangolo semitrasparente attorno al notch. Qui si tolgono alla
//! radice — niente area non-client, quindi niente cornice da disegnare e niente
//! ombra da proiettare — e si spegne anche il bordo chiaro di Windows 11.

#[cfg(windows)]
use std::sync::atomic::{AtomicIsize, Ordering};

/// Comandi di sistema usati qui (niente crate in più).
#[cfg(windows)]
mod sys {
    use core::ffi::c_void;

    pub const GWLP_WNDPROC: i32 = -4;
    pub const WM_NCCALCSIZE: u32 = 0x0083;
    pub const WM_HOTKEY: u32 = 0x0312;
    pub const MOD_ALT: u32 = 0x0001;
    pub const MOD_CONTROL: u32 = 0x0002;
    pub const MOD_NOREPEAT: u32 = 0x4000;
    pub const VK_SPACE: u32 = 0x20;
    /// `DWMWA_BORDER_COLOR`, da Windows 11 22H2.
    pub const DWMWA_BORDER_COLOR: u32 = 34;
    /// `DWMWA_COLOR_NONE`: nessun bordo.
    pub const DWMWA_COLOR_NONE: u32 = 0xFFFF_FFFE;

    pub const MONITOR_DEFAULTTONEAREST: u32 = 2;

    #[repr(C)]
    pub struct Point {
        pub x: i32,
        pub y: i32,
    }

    #[repr(C)]
    pub struct Rect {
        pub left: i32,
        pub top: i32,
        pub right: i32,
        pub bottom: i32,
    }

    #[repr(C)]
    pub struct MonitorInfo {
        pub cb_size: u32,
        pub monitor: Rect,
        pub work: Rect,
        pub flags: u32,
    }

    #[repr(C)]
    pub struct Msg {
        pub hwnd: *mut c_void,
        pub message: u32,
        pub wparam: usize,
        pub lparam: isize,
        pub time: u32,
        pub point: Point,
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        pub fn SetWindowLongPtrW(hwnd: *mut c_void, index: i32, value: isize) -> isize;
        pub fn CallWindowProcW(
            previous: isize,
            hwnd: *mut c_void,
            message: u32,
            wparam: usize,
            lparam: isize,
        ) -> isize;
        pub fn DefWindowProcW(
            hwnd: *mut c_void,
            message: u32,
            wparam: usize,
            lparam: isize,
        ) -> isize;
        pub fn IsZoomed(hwnd: *mut c_void) -> i32;
        pub fn GetForegroundWindow() -> *mut c_void;
        pub fn GetWindowRect(hwnd: *mut c_void, rect: *mut Rect) -> i32;
        pub fn MonitorFromWindow(hwnd: *mut c_void, flags: u32) -> *mut c_void;
        pub fn GetMonitorInfoW(monitor: *mut c_void, info: *mut MonitorInfo) -> i32;
        pub fn RegisterHotKey(hwnd: *mut c_void, id: i32, modifiers: u32, key: u32) -> i32;
        pub fn GetMessageW(
            msg: *mut Msg,
            hwnd: *mut c_void,
            filter_min: u32,
            filter_max: u32,
        ) -> i32;
    }

    #[link(name = "dwmapi")]
    unsafe extern "system" {
        pub fn DwmSetWindowAttribute(
            hwnd: *mut c_void,
            attribute: u32,
            value: *const c_void,
            size: u32,
        ) -> i32;
    }
}

/// Vecchia procedura della finestra, quella di winit: le altre chiamate passano
/// da lì.
#[cfg(windows)]
static PREVIOUS: AtomicIsize = AtomicIsize::new(0);
#[cfg(windows)]
static INSTALLED_FOR: AtomicIsize = AtomicIsize::new(0);
/// Finestra della barra, per non scambiarla per un'app a schermo intero.
#[cfg(windows)]
static OWN_HWND: AtomicIsize = AtomicIsize::new(0);

/// Toglie cornice, ombra e bordo che il sistema disegna attorno alla finestra.
#[cfg(windows)]
pub fn quiet_frame(frame: &mut eframe::Frame) {
    use raw_window_handle::{HasWindowHandle as _, RawWindowHandle};

    let Ok(handle) = frame.window_handle() else {
        return;
    };
    let RawWindowHandle::Win32(win32) = handle.as_raw() else {
        return;
    };
    let hwnd = win32.hwnd.get() as *mut core::ffi::c_void;
    OWN_HWND.store(hwnd as isize, Ordering::Relaxed);

    // Il bordo va spento a ogni fotogramma: winit lo rimette quando cambia
    // attivazione o tema.
    let none = sys::DWMWA_COLOR_NONE;
    unsafe {
        sys::DwmSetWindowAttribute(
            hwnd,
            sys::DWMWA_BORDER_COLOR,
            &none as *const u32 as *const core::ffi::c_void,
            core::mem::size_of::<u32>() as u32,
        );
    }

    if INSTALLED_FOR.load(Ordering::Relaxed) == hwnd as isize {
        return;
    }
    unsafe {
        let previous =
            sys::SetWindowLongPtrW(hwnd, sys::GWLP_WNDPROC, window_proc as *const () as isize);
        PREVIOUS.store(previous, Ordering::Relaxed);
        INSTALLED_FOR.store(hwnd as isize, Ordering::Relaxed);
    }
}

/// La finestra non ha area non-client: il client è tutto il rettangolo, quindi
/// il sistema non ha cornice da disegnare né ombra da proiettare. Tutto il resto
/// va alla procedura di prima, winit compreso.
#[cfg(windows)]
unsafe extern "system" fn window_proc(
    hwnd: *mut core::ffi::c_void,
    message: u32,
    wparam: usize,
    lparam: isize,
) -> isize {
    if message == sys::WM_NCCALCSIZE && wparam != 0 && unsafe { sys::IsZoomed(hwnd) } == 0 {
        return 0;
    }
    let previous = PREVIOUS.load(Ordering::Relaxed);
    unsafe {
        if previous == 0 {
            sys::DefWindowProcW(hwnd, message, wparam, lparam)
        } else {
            sys::CallWindowProcW(previous, hwnd, message, wparam, lparam)
        }
    }
}

/// Ctrl+Alt+Spazio apre la finestra delle domande, da qualunque programma.
#[cfg(windows)]
pub fn spawn_quick_ask() {
    std::thread::spawn(|| unsafe {
        let modifiers = sys::MOD_CONTROL | sys::MOD_ALT | sys::MOD_NOREPEAT;
        if sys::RegisterHotKey(std::ptr::null_mut(), 1, modifiers, sys::VK_SPACE) == 0 {
            // Un'altra applicazione tiene la combinazione: pazienza.
            return;
        }
        let mut message: sys::Msg = std::mem::zeroed();
        while sys::GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {
            if message.message != sys::WM_HOTKEY {
                continue;
            }
            if let Ok(exe) = std::env::current_exe() {
                let mut command = std::process::Command::new(exe);
                command.arg("--ask-window");
                // Niente finestra di console che lampeggia.
                {
                    use std::os::windows::process::CommandExt;
                    command.creation_flags(0x0800_0000);
                }
                let _ = command.spawn();
            }
        }
    });
}

/// Vero quando la finestra in primo piano occupa tutto lo schermo: la barra in
/// quel caso si ritira (se `layout.auto_hide` è acceso).
#[cfg(windows)]
pub fn fullscreen_active() -> bool {
    unsafe {
        let foreground = sys::GetForegroundWindow();
        if foreground.is_null() || foreground as isize == OWN_HWND.load(Ordering::Relaxed) {
            return false;
        }
        let mut rect = sys::Rect {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        if sys::GetWindowRect(foreground, &mut rect) == 0 {
            return false;
        }
        let monitor = sys::MonitorFromWindow(foreground, sys::MONITOR_DEFAULTTONEAREST);
        if monitor.is_null() {
            return false;
        }
        let mut info: sys::MonitorInfo = std::mem::zeroed();
        info.cb_size = core::mem::size_of::<sys::MonitorInfo>() as u32;
        if sys::GetMonitorInfoW(monitor, &mut info) == 0 {
            return false;
        }
        let screen_width = info.monitor.right - info.monitor.left;
        let screen_height = info.monitor.bottom - info.monitor.top;
        let width = rect.right - rect.left;
        let height = rect.bottom - rect.top;
        width + 2 >= screen_width && height + 2 >= screen_height
    }
}

#[cfg(not(windows))]
pub fn fullscreen_active() -> bool {
    false
}

/// Nome della voce in `HKCU\…\Run` per l'avvio con Windows.
#[cfg(windows)]
const AUTOSTART_NAME: &str = "NOKK Dock";

/// Esegue uno script PowerShell senza aprire nessuna finestra.
#[cfg(windows)]
fn powershell(script: &str) -> Result<String, String> {
    let path = std::env::temp_dir().join("nokk-registry.ps1");
    let mut body = String::from("\u{feff}");
    body.push_str(script);
    std::fs::write(&path, body).map_err(|error| format!("script non scrivibile ({error})"))?;
    let mut command = std::process::Command::new("powershell");
    command
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
        ])
        .arg(&path);
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let output = command
        .output()
        .map_err(|error| format!("PowerShell non disponibile ({error})"))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    } else {
        let detail = String::from_utf8_lossy(&output.stderr);
        Err(detail
            .lines()
            .next()
            .unwrap_or("errore di PowerShell")
            .trim()
            .to_owned())
    }
}

/// Vero se la barra è già impostata per partire con Windows.
#[cfg(windows)]
pub fn autostart_enabled() -> Option<bool> {
    let script = format!(
        "$item = Get-ItemProperty -Path 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Run' -Name '{AUTOSTART_NAME}' -ErrorAction SilentlyContinue\n\
         if ($null -eq $item) {{ 'off' }} else {{ 'on' }}\n"
    );
    powershell(&script).ok().map(|text| text.trim() == "on")
}

/// Accende o spegne l'avvio con Windows per questo eseguibile.
#[cfg(windows)]
pub fn set_autostart(enabled: bool) -> Result<(), String> {
    if !enabled {
        let script = format!(
            "Remove-ItemProperty -Path 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Run' -Name '{AUTOSTART_NAME}' -ErrorAction SilentlyContinue\n"
        );
        return powershell(&script).map(|_| ());
    }
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let path = exe.to_string_lossy().replace('\'', "''");
    let script = format!(
        "$path = '{path}'\n\
         Set-ItemProperty -Path 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Run' -Name '{AUTOSTART_NAME}' -Value ('\"' + $path + '\"')\n"
    );
    powershell(&script).map(|_| ())
}

#[cfg(not(windows))]
pub fn autostart_enabled() -> Option<bool> {
    None
}

#[cfg(not(windows))]
pub fn set_autostart(_enabled: bool) -> Result<(), String> {
    Err("l'avvio automatico esiste solo su Windows".to_owned())
}

/// Niente da ritoccare: gli altri sistemi non disegnano una cornice propria.
#[cfg(not(windows))]
pub fn quiet_frame(_frame: &mut eframe::Frame) {}

/// La scorciatoia globale per ora esiste solo su Windows.
#[cfg(not(windows))]
pub fn spawn_quick_ask() {}
