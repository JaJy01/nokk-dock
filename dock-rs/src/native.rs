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
    pub const GWL_EXSTYLE: i32 = -20;
    pub const WS_EX_TOOLWINDOW: isize = 0x0000_0080;
    pub const WS_EX_APPWINDOW: isize = 0x0004_0000;
    pub const WS_EX_NOACTIVATE: isize = 0x0800_0000;
    pub const SWP_NOOWNERZORDER: u32 = 0x0200;
    pub const WM_MOUSEACTIVATE: u32 = 0x0021;
    pub const MA_NOACTIVATE: isize = 3;
    pub const SPI_GETWORKAREA: u32 = 0x0030;
    pub const SWP_NOSIZE: u32 = 0x0001;
    pub const SWP_NOMOVE: u32 = 0x0002;
    pub const SWP_NOZORDER: u32 = 0x0004;
    pub const SWP_NOACTIVATE: u32 = 0x0010;
    pub const SWP_FRAMECHANGED: u32 = 0x0020;
    pub const WM_NCCALCSIZE: u32 = 0x0083;
    pub const RGN_OR: i32 = 2;
    pub const WM_HOTKEY: u32 = 0x0312;
    pub const PM_REMOVE: u32 = 0x0001;
    pub const ERROR_HOTKEY_ALREADY_REGISTERED: u32 = 1409;
    pub const MOD_ALT: u32 = 0x0001;
    pub const MOD_CONTROL: u32 = 0x0002;
    pub const MOD_NOREPEAT: u32 = 0x4000;
    pub const VK_SPACE: u32 = 0x20;
    /// `DWMWA_BORDER_COLOR`, da Windows 11 22H2.
    pub const DWMWA_BORDER_COLOR: u32 = 34;
    /// `DWMWA_COLOR_NONE`: nessun bordo.
    pub const DWMWA_COLOR_NONE: u32 = 0xFFFF_FFFE;

    pub const MONITOR_DEFAULTTONEAREST: u32 = 2;

    pub const SHGFI_ICON: u32 = 0x0000_0100;
    pub const SHGFI_LARGEICON: u32 = 0x0000_0000;
    pub const DIB_RGB_COLORS: u32 = 0;

    #[repr(C)]
    pub struct SHFILEINFOW {
        pub hIcon: *mut core::ffi::c_void,
        pub iIcon: i32,
        pub dwAttributes: u32,
        pub szDisplayName: [u16; 260],
        pub szTypeName: [u16; 80],
    }

    #[repr(C)]
    pub struct ICONINFO {
        pub fIcon: i32,
        pub xHotspot: u32,
        pub yHotspot: u32,
        pub hbmMask: *mut core::ffi::c_void,
        pub hbmColor: *mut core::ffi::c_void,
    }

    #[repr(C)]
    pub struct BITMAP {
        pub bmType: i32,
        pub bmWidth: i32,
        pub bmHeight: i32,
        pub bmWidthBytes: i32,
        pub bmPlanes: u16,
        pub bmBitsPixel: u16,
        pub bmBits: *mut core::ffi::c_void,
    }

    #[repr(C)]
    pub struct BITMAPINFOHEADER {
        pub biSize: u32,
        pub biWidth: i32,
        pub biHeight: i32,
        pub biPlanes: u16,
        pub biBitCount: u16,
        pub biCompression: u32,
        pub biSizeImage: u32,
        pub biXPelsPerMeter: i32,
        pub biYPelsPerMeter: i32,
        pub biClrUsed: u32,
        pub biClrImportant: u32,
    }

    #[repr(C)]
    pub struct BITMAPINFO {
        pub bmiHeader: BITMAPINFOHEADER,
        pub bmiColors: [u32; 1],
    }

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
        pub fn GetWindowLongPtrW(hwnd: *mut c_void, index: i32) -> isize;
        pub fn SetWindowPos(
            hwnd: *mut c_void,
            after: *mut c_void,
            x: i32,
            y: i32,
            cx: i32,
            cy: i32,
            flags: u32,
        ) -> i32;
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
        pub fn GetClassNameW(hwnd: *mut c_void, class_name: *mut u16, max_count: i32) -> i32;
        pub fn GetWindowRect(hwnd: *mut c_void, rect: *mut Rect) -> i32;
        pub fn MonitorFromWindow(hwnd: *mut c_void, flags: u32) -> *mut c_void;
        pub fn GetMonitorInfoW(monitor: *mut c_void, info: *mut MonitorInfo) -> i32;
        pub fn RegisterHotKey(hwnd: *mut c_void, id: i32, modifiers: u32, key: u32) -> i32;
        pub fn UnregisterHotKey(hwnd: *mut c_void, id: i32) -> i32;
        pub fn PeekMessageW(
            msg: *mut Msg,
            hwnd: *mut c_void,
            filter_min: u32,
            filter_max: u32,
            remove: u32,
        ) -> i32;
        pub fn GetMessageW(
            msg: *mut Msg,
            hwnd: *mut c_void,
            filter_min: u32,
            filter_max: u32,
        ) -> i32;
        pub fn IsClipboardFormatAvailable(format: u32) -> i32;
        pub fn OpenClipboard(hwnd: *mut c_void) -> i32;
        pub fn EmptyClipboard() -> i32;
        pub fn CloseClipboard() -> i32;
        pub fn GetClipboardData(format: u32) -> *mut c_void;
        pub fn SetClipboardData(format: u32, mem: *mut c_void) -> *mut c_void;
        pub fn SystemParametersInfoW(
            action: u32,
            param: u32,
            value: *mut c_void,
            win_ini: u32,
        ) -> i32;
        pub fn GetDpiForSystem() -> u32;
        pub fn GetDpiForWindow(hwnd: *mut core::ffi::c_void) -> u32;
        pub fn SetWindowRgn(hwnd: *mut c_void, region: *mut c_void, redraw: i32) -> i32;
    }

    #[link(name = "shell32")]
    unsafe extern "system" {
        pub fn ShellExecuteW(
            hwnd: *mut c_void,
            operation: *const u16,
            file: *const u16,
            parameters: *const u16,
            directory: *const u16,
            show: i32,
        ) -> isize;
    }

    #[link(name = "gdi32")]
    unsafe extern "system" {
        pub fn CreateRectRgn(left: i32, top: i32, right: i32, bottom: i32) -> *mut c_void;
        pub fn CreateRoundRectRgn(
            left: i32,
            top: i32,
            right: i32,
            bottom: i32,
            width: i32,
            height: i32,
        ) -> *mut c_void;
        pub fn CombineRgn(
            destination: *mut c_void,
            source1: *mut c_void,
            source2: *mut c_void,
            mode: i32,
        ) -> i32;
        pub fn DeleteObject(object: *mut c_void) -> i32;
    }

    /// Formato «testo» degli appunti (UTF-16).
    pub const CF_UNICODETEXT: u32 = 13;
    pub const GMEM_MOVEABLE: u32 = 0x0002;

    pub const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
    pub const NORMAL_PRIORITY_CLASS: u32 = 0x0000_0020;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        pub fn GlobalAlloc(flags: u32, bytes: usize) -> *mut c_void;
        pub fn GlobalFree(mem: *mut c_void) -> *mut c_void;
        pub fn GlobalLock(mem: *mut c_void) -> *mut c_void;
        pub fn GlobalUnlock(mem: *mut c_void) -> i32;
        pub fn GlobalSize(mem: *mut c_void) -> usize;
        pub fn GetCurrentProcess() -> *mut c_void;
        pub fn SetPriorityClass(process: *mut c_void, class: u32) -> i32;
        pub fn GetLastError() -> u32;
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

    #[link(name = "shell32")]
    unsafe extern "system" {
        pub fn SHGetFileInfoW(
            path: *const u16,
            file_attributes: u32,
            info: *mut SHFILEINFOW,
            size: u32,
            flags: u32,
        ) -> usize;
        pub fn SHDefExtractIconW(
            psz_icon_file: *const u16,
            i_index: i32,
            u_flags: u32,
            phicon_large: *mut *mut core::ffi::c_void,
            phicon_small: *mut *mut core::ffi::c_void,
            n_icon_size: u32,
        ) -> i32;
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        pub fn DestroyIcon(icon: *mut c_void) -> i32;
        pub fn GetIconInfo(icon: *mut c_void, info: *mut ICONINFO) -> i32;
        pub fn GetDC(hwnd: *mut c_void) -> *mut c_void;
        pub fn ReleaseDC(hwnd: *mut c_void, dc: *mut c_void) -> i32;
        pub fn CreateCompatibleDC(dc: *mut c_void) -> *mut c_void;
        pub fn SelectObject(dc: *mut c_void, object: *mut c_void) -> *mut c_void;
        pub fn DeleteDC(dc: *mut c_void) -> i32;
        pub fn SetProcessDpiAwarenessContext(context: *mut core::ffi::c_void) -> i32;
        pub fn GetDIBits(
            dc: *mut c_void,
            bitmap: *mut c_void,
            start_scan: u32,
            scan_lines: u32,
            bits: *mut c_void,
            info: *mut BITMAPINFO,
            usage: u32,
        ) -> i32;
    }

    #[link(name = "gdi32")]
    unsafe extern "system" {
        pub fn GetObjectW(object: *mut c_void, size: i32, buffer: *mut c_void) -> i32;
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
/// Vero nella finestra piccola: i clic non la attivano e non rubano il fuoco.
#[cfg(windows)]
static NO_ACTIVATE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
/// Ultima posizione applicata alla finestra piccola (per non richiamare
/// `SetWindowPos` a ogni fotogramma), con l'ora dell'ultimo «sempre sopra».
#[cfg(windows)]
static SMALL_APPLIED: std::sync::Mutex<
    Option<(isize, u8, i32, i32, i32, i32, std::time::Instant)>,
> = std::sync::Mutex::new(None);

/// Ultima regione applicata alla finestra: il ritaglio si aggiorna solo
/// quando cambia davvero (misura, raggio o angoli).
#[cfg(windows)]
static CLIP_APPLIED: std::sync::Mutex<Option<(isize, i32, i32, i32, i32, i32)>> =
    std::sync::Mutex::new(None);

/// Rettangolo in pixel della regione arrotondata da applicare alla finestra.
fn rounded_clip_bounds(
    origin: eframe::egui::Rect,
    panel: eframe::egui::Rect,
    scale: f32,
    radius: f32,
) -> Option<(i32, i32, i32, i32, i32)> {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let left = ((panel.left() - origin.left()) * scale).round() as i32;
    let top = ((panel.top() - origin.top()) * scale).round() as i32;
    let right = ((panel.right() - origin.left()) * scale).round() as i32;
    let bottom = ((panel.bottom() - origin.top()) * scale).round() as i32;
    if right - left < 2 || bottom - top < 2 {
        return None;
    }
    let r = (radius.max(0.0) * scale).round() as i32;
    Some((left, top, right, bottom, r))
}

/// Ritaglia la finestra sulla forma arrotondata del pannello: fuori da lì la
/// finestra non esiste, quindi gli angoli mostrano sempre lo sfondo anche se
/// il driver (HDR/AMD) ignora l'alpha del contenuto OpenGL. La trasparenza
/// resta attiva per il disegno interno.
#[cfg(windows)]
pub fn clip_rounded(
    frame: &mut eframe::Frame,
    ctx: &eframe::egui::Context,
    origin: eframe::egui::Rect,
    panel: eframe::egui::Rect,
    radius: f32,
    square_top: bool,
) {
    let Some(hwnd) = window_hwnd(frame) else {
        return;
    };
    let Some((left, top, right, bottom, r)) =
        rounded_clip_bounds(origin, panel, ctx.pixels_per_point(), radius)
    else {
        return;
    };
    let key = (hwnd as isize, left, top, right, bottom, r);
    {
        let last = CLIP_APPLIED
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if *last == Some(key) {
            return;
        }
    }
    unsafe {
        let region = if r > 0 {
            sys::CreateRoundRectRgn(left, top, right, bottom, r * 2, r * 2)
        } else {
            sys::CreateRectRgn(left, top, right, bottom)
        };
        if region.is_null() {
            return;
        }
        let mut final_region = region;
        if square_top && r > 0 {
            let strip = sys::CreateRectRgn(left, top, right, top + r);
            if !strip.is_null() {
                sys::CombineRgn(region, region, strip, sys::RGN_OR);
                sys::DeleteObject(strip);
            }
        }
        if sys::SetWindowRgn(hwnd, final_region, 1) == 0 {
            sys::DeleteObject(final_region);
            final_region = std::ptr::null_mut();
        }
        if !final_region.is_null() {
            let mut last = CLIP_APPLIED
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            *last = Some(key);
        }
    }
}

#[cfg(not(windows))]
pub fn clip_rounded(
    _frame: &mut eframe::Frame,
    _ctx: &eframe::egui::Context,
    _origin: eframe::egui::Rect,
    _panel: eframe::egui::Rect,
    _radius: f32,
    _square_top: bool,
) {
}

/// Finestra nativa (HWND) di questa finestra egui.
#[cfg(windows)]
fn window_hwnd(frame: &eframe::Frame) -> Option<*mut core::ffi::c_void> {
    use raw_window_handle::{HasWindowHandle as _, RawWindowHandle};

    let handle = frame.window_handle().ok()?;
    let RawWindowHandle::Win32(win32) = handle.as_raw() else {
        return None;
    };
    Some(win32.hwnd.get() as *mut core::ffi::c_void)
}

/// Rende la finestra una «finestra strumento»: non compare in Alt+Tab e non
/// ha pulsante nella barra delle applicazioni, come un pannello di sistema.
#[cfg(windows)]
pub fn tool_window(frame: &mut eframe::Frame) {
    let Some(hwnd) = window_hwnd(frame) else {
        return;
    };
    let style = unsafe { sys::GetWindowLongPtrW(hwnd, sys::GWL_EXSTYLE) };
    if style & sys::WS_EX_TOOLWINDOW != 0 && style & sys::WS_EX_APPWINDOW == 0 {
        return;
    }
    let wanted = (style | sys::WS_EX_TOOLWINDOW) & !sys::WS_EX_APPWINDOW;
    unsafe {
        sys::SetWindowLongPtrW(hwnd, sys::GWL_EXSTYLE, wanted);
        // Il cambio di stile arriva alla barra e ad Alt+Tab solo con questo avviso.
        sys::SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            0,
            0,
            0,
            0,
            sys::SWP_NOMOVE
                | sys::SWP_NOSIZE
                | sys::SWP_NOZORDER
                | sys::SWP_NOACTIVATE
                | sys::SWP_FRAMECHANGED,
        );
    }
}

/// Area di lavoro dello schermo principale (senza barra delle applicazioni).
#[cfg(windows)]
fn work_area() -> Option<(i32, i32, i32, i32)> {
    let mut rect = sys::Rect {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    let ok = unsafe {
        sys::SystemParametersInfoW(
            sys::SPI_GETWORKAREA,
            0,
            &mut rect as *mut sys::Rect as *mut core::ffi::c_void,
            0,
        )
    };
    if ok == 0 || rect.right <= rect.left || rect.bottom <= rect.top {
        return None;
    }
    Some((rect.left, rect.top, rect.right, rect.bottom))
}

/// Coordinata orizzontale della finestra piccola, dentro l'area di lavoro.
#[cfg(windows)]
fn small_x(
    position: crate::small::SmallPosition,
    left: i32,
    right: i32,
    width: f32,
    gap: f32,
) -> f32 {
    let max_x = (right as f32 - width).max(left as f32);
    let x = match position {
        crate::small::SmallPosition::Left => left as f32 + gap,
        crate::small::SmallPosition::Center => left as f32 + ((right - left) as f32 - width) / 2.0,
        crate::small::SmallPosition::Right => right as f32 - width - gap,
    };
    x.clamp(left as f32, max_x)
}

/// Posizione iniziale (in punti) della finestra piccola, in basso sullo
/// schermo. Il primo fotogramma la sistema poi in pixel esatti.
#[cfg(windows)]
pub fn small_initial_position(
    position: crate::small::SmallPosition,
    size: eframe::egui::Vec2,
    gap: f32,
) -> [f32; 2] {
    let Some((left, top, right, bottom)) = work_area() else {
        return [0.0, 0.0];
    };
    let dpi = unsafe { sys::GetDpiForSystem() };
    let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
    let width = size.x * scale;
    let height = size.y * scale;
    let gap_px = gap * scale;
    let x = small_x(position, left, right, width, gap_px);
    let y = (bottom as f32 - height - gap_px).max(top as f32);
    [x / scale, y / scale]
}

/// Sistena la finestra piccola: sempre sopra le altre, in basso, senza
/// attivarsi e senza pulsanti nella barra delle applicazioni. I clic dentro
/// restano ai suoi pulsanti; i clic sulle altre finestre arrivano a loro e la
/// finestra piccola resta sopra.
#[cfg(windows)]
pub fn small_window(frame: &mut eframe::Frame, position: crate::small::SmallPosition, gap_px: f32) {
    let Some(hwnd) = window_hwnd(frame) else {
        return;
    };
    NO_ACTIVATE.store(true, Ordering::Relaxed);
    let style = unsafe { sys::GetWindowLongPtrW(hwnd, sys::GWL_EXSTYLE) };
    let wanted = (style | sys::WS_EX_NOACTIVATE | sys::WS_EX_TOOLWINDOW) & !sys::WS_EX_APPWINDOW;
    if wanted != style {
        unsafe {
            sys::SetWindowLongPtrW(hwnd, sys::GWL_EXSTYLE, wanted);
            sys::SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                0,
                0,
                0,
                0,
                sys::SWP_NOMOVE
                    | sys::SWP_NOSIZE
                    | sys::SWP_NOZORDER
                    | sys::SWP_NOACTIVATE
                    | sys::SWP_FRAMECHANGED,
            );
        }
    }
    let mut rect = sys::Rect {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    if unsafe { sys::GetWindowRect(hwnd, &mut rect) } == 0 {
        return;
    }
    let width = (rect.right - rect.left) as f32;
    let height = (rect.bottom - rect.top) as f32;
    if width <= 0.0 || height <= 0.0 {
        return;
    }
    let Some((left, top, right, bottom)) = work_area() else {
        return;
    };
    let gap = gap_px.max(0.0);
    let x = small_x(position, left, right, width, gap).round() as i32;
    let y = (bottom as f32 - height - gap).max(top as f32).round() as i32;
    let key = match position {
        crate::small::SmallPosition::Left => 0u8,
        crate::small::SmallPosition::Center => 1u8,
        crate::small::SmallPosition::Right => 2u8,
    };
    let now = std::time::Instant::now();
    let mut last = SMALL_APPLIED
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    if let Some((previous, previous_key, px, py, pw, ph, at)) = *last {
        if previous == hwnd as isize
            && previous_key == key
            && px == x
            && py == y
            && pw == rect.right - rect.left
            && ph == rect.bottom - rect.top
            && now.duration_since(at) < std::time::Duration::from_secs(1)
        {
            return;
        }
    }
    unsafe {
        // HWND_TOPMOST = -1: resta sopra anche quando un'altra finestra si attiva.
        sys::SetWindowPos(
            hwnd,
            -1isize as *mut core::ffi::c_void,
            x,
            y,
            0,
            0,
            sys::SWP_NOSIZE | sys::SWP_NOACTIVATE | sys::SWP_NOOWNERZORDER,
        );
    }
    *last = Some((
        hwnd as isize,
        key,
        x,
        y,
        rect.right - rect.left,
        rect.bottom - rect.top,
        now,
    ));
}

/// Ultima volta che il bordo è stato spento, e per quale finestra.
#[cfg(windows)]
static BORDER_OFF: std::sync::Mutex<Option<(isize, std::time::Instant)>> =
    std::sync::Mutex::new(None);

/// Il bordo si spegne di nuovo ogni tanto: winit lo rimette quando cambia
/// attivazione o tema, ma chiederlo a DWM a ogni fotogramma costa e si sente
/// durante le animazioni.
#[cfg(windows)]
const BORDER_EVERY: std::time::Duration = std::time::Duration::from_secs(2);

/// Rende il processo per-monitor DPI aware, così su Windows 125/150% il testo
/// e le icone restano netti invece di essere ingranditi dal sistema.
#[cfg(windows)]
pub fn enable_dpi_awareness() {
    // DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2 = -4
    let ctx = (-4isize) as *mut core::ffi::c_void;
    unsafe {
        sys::SetProcessDpiAwarenessContext(ctx);
    }
}

/// Toglie cornice, ombra e bordo che il sistema disegna attorno alla finestra.
#[cfg(windows)]
pub fn quiet_frame(frame: &mut eframe::Frame) {
    let Some(hwnd) = window_hwnd(frame) else {
        return;
    };
    OWN_HWND.store(hwnd as isize, Ordering::Relaxed);

    let key = hwnd as isize;
    let now = std::time::Instant::now();
    let mut last = BORDER_OFF
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    let due = match *last {
        Some((previous, at)) => previous != key || now.duration_since(at) >= BORDER_EVERY,
        None => true,
    };
    if due {
        let none = sys::DWMWA_COLOR_NONE;
        unsafe {
            sys::DwmSetWindowAttribute(
                hwnd,
                sys::DWMWA_BORDER_COLOR,
                &none as *const u32 as *const core::ffi::c_void,
                core::mem::size_of::<u32>() as u32,
            );
        }
        *last = Some((key, now));
    }
    drop(last);

    if INSTALLED_FOR.load(Ordering::Relaxed) == key {
        return;
    }
    unsafe {
        let previous =
            sys::SetWindowLongPtrW(hwnd, sys::GWLP_WNDPROC, window_proc as *const () as isize);
        PREVIOUS.store(previous, Ordering::Relaxed);
        INSTALLED_FOR.store(hwnd as isize, Ordering::Relaxed);
    }
}

/// Estrae l'icona di un file (.lnk o .exe) su Windows e la salva come PNG in
/// `icons_dir`. Restituisce il percorso del PNG, oppure `None` se non riesce.
#[cfg(windows)]
pub fn extract_app_icon(path: &str, icons_dir: &std::path::Path) -> Option<String> {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let _ = std::fs::create_dir_all(icons_dir);
    let mut hasher = DefaultHasher::new();
    path.hash(&mut hasher);
    let hash = hasher.finish();
    let icon_path = icons_dir.join(format!("{hash:x}.png"));
    if icon_path.exists() {
        return Some(icon_path.to_string_lossy().to_string());
    }
    let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    let mut png: Option<Vec<u8>> = None;

    // 1) SHGetFileInfoW: funziona per la maggior parte dei .lnk.
    let mut info = sys::SHFILEINFOW {
        hIcon: std::ptr::null_mut(),
        iIcon: 0,
        dwAttributes: 0,
        szDisplayName: [0; 260],
        szTypeName: [0; 80],
    };
    let ret = unsafe {
        sys::SHGetFileInfoW(
            wide.as_ptr(),
            0,
            &mut info,
            core::mem::size_of::<sys::SHFILEINFOW>() as u32,
            sys::SHGFI_ICON | sys::SHGFI_LARGEICON,
        )
    };
    if ret != 0 && !info.hIcon.is_null() {
        png = hicon_to_png(info.hIcon);
        unsafe {
            sys::DestroyIcon(info.hIcon);
        }
    }

    // 2) SHDefExtractIconW: secondo tentativo (risolve alcuni .lnk che il
    //    metodo sopra non gestisce), a 48x48.
    if png.is_none() {
        let mut hicon: *mut core::ffi::c_void = std::ptr::null_mut();
        let size = 48u32 | (16u32 << 16);
        let hr = unsafe {
            sys::SHDefExtractIconW(wide.as_ptr(), 0, 0, &mut hicon, std::ptr::null_mut(), size)
        };
        if hr == 0 && !hicon.is_null() {
            png = hicon_to_png(hicon);
            unsafe {
                sys::DestroyIcon(hicon);
            }
        }
    }

    let result = if let Some(png) = png {
        if std::fs::write(&icon_path, &png).is_ok() {
            Some(icon_path.to_string_lossy().to_string())
        } else {
            None
        }
    } else {
        None
    };

    // Log per Franz: uno stato per ogni app.
    let status = if result.is_some() { "OK" } else { "FAIL" };
    let line = format!("{status}\t{path}\n");
    let debug_path = icons_dir.join("debug.txt");
    let _ = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&debug_path)
        .and_then(|mut file| {
            use std::io::Write;
            file.write_all(line.as_bytes())
        });

    result
}


#[cfg(windows)]
fn hicon_to_png(hicon: *mut core::ffi::c_void) -> Option<Vec<u8>> {
    unsafe {
        let mut icon_info = sys::ICONINFO {
            fIcon: 0,
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: std::ptr::null_mut(),
            hbmColor: std::ptr::null_mut(),
        };
        if sys::GetIconInfo(hicon, &mut icon_info) == 0 {
            return None;
        }
        let color = icon_info.hbmColor;
        if color.is_null() {
            sys::DeleteObject(icon_info.hbmMask);
            return None;
        }
        let mut bitmap = sys::BITMAP {
            bmType: 0,
            bmWidth: 0,
            bmHeight: 0,
            bmWidthBytes: 0,
            bmPlanes: 0,
            bmBitsPixel: 0,
            bmBits: std::ptr::null_mut(),
        };
        if sys::GetObjectW(color, core::mem::size_of::<sys::BITMAP>() as i32, &mut bitmap as *mut _ as *mut core::ffi::c_void)
            == 0
        {
            sys::DeleteObject(color);
            sys::DeleteObject(icon_info.hbmMask);
            return None;
        }
        let width = bitmap.bmWidth;
        let height = bitmap.bmHeight;
        if width <= 0 || height <= 0 {
            sys::DeleteObject(color);
            sys::DeleteObject(icon_info.hbmMask);
            return None;
        }
        let mut pixels = vec![0u8; (width * height * 4) as usize];
        let mut bmi = sys::BITMAPINFO {
            bmiHeader: sys::BITMAPINFOHEADER {
                biSize: core::mem::size_of::<sys::BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: 0,
                biSizeImage: 0,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            },
            bmiColors: [0],
        };
        let hdc = sys::GetDC(std::ptr::null_mut());
        let lines = sys::GetDIBits(
            hdc,
            color,
            0,
            height as u32,
            pixels.as_mut_ptr() as *mut core::ffi::c_void,
            &mut bmi,
            sys::DIB_RGB_COLORS,
        );
        sys::ReleaseDC(std::ptr::null_mut(), hdc);
        sys::DeleteObject(color);
        sys::DeleteObject(icon_info.hbmMask);
        if lines == 0 {
            return None;
        }
        // BGRA -> RGBA
        for chunk in pixels.chunks_mut(4) {
            chunk.swap(0, 2);
        }
        let image = image::RgbaImage::from_raw(width as u32, height as u32, pixels)?;
        let mut out = Vec::new();
        image
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .ok()?;
        Some(out)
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
    // Finestra piccola: il clic non la attiva e non toglie il fuoco a nessuno,
    // ma arriva comunque ai suoi pulsanti.
    if message == sys::WM_MOUSEACTIVATE && NO_ACTIVATE.load(Ordering::Relaxed) {
        return sys::MA_NOACTIVATE;
    }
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

/// Vero quando la scorciatoia del launcher è cambiata nelle impostazioni.
static HOTKEY_RELOAD: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Identificativo della scorciatoia del launcher (uno solo, registrato una
/// volta sola).
#[cfg(windows)]
const HOTKEY_ID: i32 = 1;

/// Chiede al thread della scorciatoia di registrare di nuovo i tasti.
pub fn reload_hotkey() {
    HOTKEY_RELOAD.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Riattiva manualmente la scorciatoia del launcher (pulsante o comando
/// «Riattiva scorciatoia»): chiede al thread di registrare di nuovo i tasti e,
/// su Windows, rimette lo stato in attesa finché la registrazione non torna.
pub fn reactivate_hotkey() {
    #[cfg(windows)]
    set_hotkey_status(crate::launcher::HotkeyStatus::Pending);
    reload_hotkey();
}

/// Attesa tra due tentativi se Windows rifiuta la scorciatoia (per esempio
/// perché la usa un altro programma che poi si chiude).
const HOTKEY_RETRY: std::time::Duration = std::time::Duration::from_secs(2);

/// Vero quando è passato il tempo di riprovare a registrare la scorciatoia.
/// `None` vuol dire che non c'è niente da riprovare (già attiva o non valida).
pub fn hotkey_retry_due(
    retry_at: Option<std::time::Instant>,
    now: std::time::Instant,
) -> bool {
    retry_at.is_some_and(|at| now >= at)
}

/// Stato dell'ultima registrazione, letto dalle Impostazioni.
#[cfg(windows)]
static HOTKEY_STATUS: std::sync::Mutex<crate::launcher::HotkeyStatus> =
    std::sync::Mutex::new(crate::launcher::HotkeyStatus::Pending);

#[cfg(windows)]
fn set_hotkey_status(status: crate::launcher::HotkeyStatus) {
    *HOTKEY_STATUS
        .lock()
        .unwrap_or_else(|poison| poison.into_inner()) = status;
}

/// Stato della scorciatoia globale del launcher, per le Impostazioni.
#[cfg(windows)]
pub fn hotkey_status() -> crate::launcher::HotkeyStatus {
    HOTKEY_STATUS
        .lock()
        .unwrap_or_else(|poison| poison.into_inner())
        .clone()
}

#[cfg(not(windows))]
pub fn hotkey_status() -> crate::launcher::HotkeyStatus {
    crate::launcher::HotkeyStatus::Unsupported
}

/// Apre il launcher, o lo chiude se è già aperto, come fa la scorciatoia.
/// Serve anche al pulsante «Prova scorciatoia» nelle Impostazioni.
pub fn launch_launcher_toggle() -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let mut command = std::process::Command::new(exe);
    command.arg("--launcher").arg("--toggle");
    // Niente finestra di console che lampeggia.
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    command.spawn().is_ok()
}

/// Scorciatoia globale (launcher.hotkey, Ctrl+Alt+Spazio di base): apre il
/// launcher se è chiuso e lo chiude se è già aperto.
#[cfg(windows)]
pub fn spawn_launcher_hotkey() {
    use crate::launcher::HotkeyStatus;
    std::thread::spawn(|| unsafe {
        let mut registered = false;
        // All'avvio si registra subito; poi quando le Impostazioni lo chiedono
        // con `reload_hotkey` o dopo un rifiuto di Windows, ogni 2 secondi.
        let mut need_register = true;
        let mut retry_at: Option<std::time::Instant> = None;
        loop {
            if HOTKEY_RELOAD.swap(false, Ordering::Relaxed) {
                need_register = true;
            }
            if !need_register && hotkey_retry_due(retry_at, std::time::Instant::now()) {
                need_register = true;
            }
            if need_register {
                need_register = false;
                if registered {
                    sys::UnregisterHotKey(std::ptr::null_mut(), HOTKEY_ID);
                    registered = false;
                }
                let path = crate::api::config_path();
                let (hotkey, parsed) = crate::launcher::hotkey_for_registration(&path);
                match parsed {
                    None => {
                        retry_at = None;
                        set_hotkey_status(HotkeyStatus::Invalid(hotkey));
                    }
                    Some((mods, vk)) => {
                        if sys::RegisterHotKey(
                            std::ptr::null_mut(),
                            HOTKEY_ID,
                            mods | sys::MOD_NOREPEAT,
                            vk,
                        ) != 0
                        {
                            registered = true;
                            retry_at = None;
                            set_hotkey_status(HotkeyStatus::Active(hotkey));
                        } else {
                            let code = sys::GetLastError();
                            if code == sys::ERROR_HOTKEY_ALREADY_REGISTERED {
                                set_hotkey_status(HotkeyStatus::InUse(hotkey));
                            } else {
                                set_hotkey_status(HotkeyStatus::Failed(hotkey, code));
                            }
                            retry_at = Some(std::time::Instant::now() + HOTKEY_RETRY);
                        }
                    }
                }
            }
            let mut message: sys::Msg = std::mem::zeroed();
            while sys::PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, sys::PM_REMOVE) > 0 {
                if message.message == sys::WM_HOTKEY && message.wparam == HOTKEY_ID as usize {
                    launch_launcher_toggle();
                }
            }
            let _ = sys::GetMessageW;
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
    });
}

/// Abbassa (o riporta alla normalita') la priorita' del processo: serve durante
/// un gioco a schermo intero per lasciare CPU alle altre applicazioni.
#[cfg(windows)]
pub fn set_process_low_priority(low: bool) {
    unsafe {
        let class = if low {
            sys::BELOW_NORMAL_PRIORITY_CLASS
        } else {
            sys::NORMAL_PRIORITY_CLASS
        };
        sys::SetPriorityClass(sys::GetCurrentProcess(), class);
    }
}

#[cfg(not(windows))]
pub fn set_process_low_priority(_low: bool) {}

/// Vero quando la finestra in primo piano è un browser basato su Chromium
/// (Chrome, Edge, Vivaldi, Brave, Opera…): la dock si fa piccola per lasciare
/// libere le schede in cima allo schermo.
#[cfg(windows)]
pub fn browser_active() -> bool {
    unsafe {
        let foreground = sys::GetForegroundWindow();
        if foreground.is_null() || foreground as isize == OWN_HWND.load(Ordering::Relaxed) {
            return false;
        }
        let mut class = [0u16; 256];
        let len = sys::GetClassNameW(foreground, class.as_mut_ptr(), 256);
        if len <= 0 {
            return false;
        }
        let name = String::from_utf16_lossy(&class[..len as usize]);
        name == "Chrome_WidgetWin_1"
    }
}

#[cfg(not(windows))]
pub fn browser_active() -> bool {
    false
}

/// Rettangolo (left, top, right, bottom) della finestra in primo piano, in
/// coordinate schermo. `None` quando non c'è una finestra applicativa in primo
/// piano (desktop, shell o la dock stessa): in quel caso la dock resta
/// visibile.
#[cfg(windows)]
pub fn foreground_window_rect() -> Option<(i32, i32, i32, i32)> {
    unsafe {
        let foreground = sys::GetForegroundWindow();
        if foreground.is_null() || foreground as isize == OWN_HWND.load(Ordering::Relaxed) {
            return None;
        }
        let mut class = [0u16; 256];
        let len = sys::GetClassNameW(foreground, class.as_mut_ptr(), 256);
        if len > 0 {
            let name = String::from_utf16_lossy(&class[..len as usize]);
            if name == "Progman" || name == "WorkerW" || name == "Shell_TrayWnd"
                || name == "DV2ControlHost"
            {
                return None;
            }
        }
        let mut rect = sys::Rect {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        if sys::GetWindowRect(foreground, &mut rect) == 0 {
            return None;
        }
        Some((rect.left, rect.top, rect.right, rect.bottom))
    }
}

#[cfg(not(windows))]
pub fn foreground_window_rect() -> Option<(i32, i32, i32, i32)> {
    None
}

/// Vero quando due rettangoli (left, top, right, bottom) si sovrappongono.
pub fn rects_overlap(a: (i32, i32, i32, i32), b: (i32, i32, i32, i32)) -> bool {
    a.0 < b.2 && a.2 > b.0 && a.1 < b.3 && a.3 > b.1
}

/// Logica di decisione: la dock si nasconde quando una finestra in primo piano
/// copre la sua zona, ed è visibile sul desktop libero o quando il mouse è
/// sulla dock.
pub fn should_hide_dock(
    dock: (i32, i32, i32, i32),
    foreground: Option<(i32, i32, i32, i32)>,
    mouse_on_dock: bool,
    enabled: bool,
) -> bool {
    if !enabled {
        return false;
    }
    if mouse_on_dock {
        return false;
    }
    match foreground {
        None => false,
        Some(window) => rects_overlap(dock, window),
    }
}

// Alias per compatibilità con i test e il codice esistente.
pub fn should_hide(
    dock: (i32, i32, i32, i32),
    foreground: Option<(i32, i32, i32, i32)>,
    mouse_on_dock: bool,
    enabled: bool,
) -> bool {
    should_hide_dock(dock, foreground, mouse_on_dock, enabled)
}

pub fn dock_should_hide(
    dock: (i32, i32, i32, i32),
    foreground: Option<(i32, i32, i32, i32)>,
    mouse_on_dock: bool,
    enabled: bool,
) -> bool {
    should_hide_dock(dock, foreground, mouse_on_dock, enabled)
}

pub fn hide_dock(
    dock: (i32, i32, i32, i32),
    foreground: Option<(i32, i32, i32, i32)>,
    mouse_on_dock: bool,
    enabled: bool,
) -> bool {
    should_hide_dock(dock, foreground, mouse_on_dock, enabled)
}

pub fn decide_hide(
    dock: (i32, i32, i32, i32),
    foreground: Option<(i32, i32, i32, i32)>,
    mouse_on_dock: bool,
    enabled: bool,
) -> bool {
    should_hide_dock(dock, foreground, mouse_on_dock, enabled)
}

pub fn hide_decision(
    dock: (i32, i32, i32, i32),
    foreground: Option<(i32, i32, i32, i32)>,
    mouse_on_dock: bool,
    enabled: bool,
) -> bool {
    should_hide_dock(dock, foreground, mouse_on_dock, enabled)
}

/// Vero quando la finestra in primo piano occupa tutto lo schermo: la barra in
/// quel caso si ritira (se `layout.auto_hide` è acceso). Il desktop (nessuna
/// applicazione in primo piano) non conta come schermo intero.
#[cfg(windows)]
pub fn fullscreen_active() -> bool {
    unsafe {
        let foreground = sys::GetForegroundWindow();
        if foreground.is_null() || foreground as isize == OWN_HWND.load(Ordering::Relaxed) {
            return false;
        }
        // Finestra del desktop o della shell: non è un'applicazione a schermo
        // intero, quindi la dock resta visibile.
        let mut class = [0u16; 256];
        let len = sys::GetClassNameW(foreground, class.as_mut_ptr(), 256);
        if len > 0 {
            let name = String::from_utf16_lossy(&class[..len as usize]);
            if name == "Progman" || name == "WorkerW" || name == "Shell_TrayWnd"
                || name == "DV2ControlHost"
            {
                return false;
            }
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

// ---------------------------------------------------------------- tray

/// Comandi che arrivano dall'icona nella tray.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TrayAction {
    /// Apre o chiude il pannello della barra.
    Toggle,
    /// Apre la finestra «Chiedi a NOKK».
    Ask,
    /// Riattiva la scorciatoia globale del launcher.
    ReactivateHotkey,
    /// Chiude il dock.
    Quit,
}

/// Icona della tray: cerchio bianco con bordo nero e la lettera N dentro,
/// così si vede sia sulla barra chiara sia su quella scura.
/// Quattro campioni per pixel per avere il bordo morbido.
#[cfg_attr(not(windows), allow(dead_code))]
fn tray_icon_rgba() -> Vec<u8> {
    const SIZE: u32 = 32;
    const SAMPLES: u32 = 4;
    let mut pixels = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let mut white = 0u32;
            let mut black = 0u32;
            for sample_y in 0..SAMPLES {
                for sample_x in 0..SAMPLES {
                    let px = x as f32 + (sample_x as f32 + 0.5) / SAMPLES as f32 - 16.0;
                    let py = y as f32 + (sample_y as f32 + 0.5) / SAMPLES as f32 - 16.0;
                    let distance = (px * px + py * py).sqrt();
                    if distance <= 15.0 {
                        if letter_n(px, py) {
                            black += 1;
                        } else {
                            white += 1;
                        }
                    }
                }
            }
            let total = (SAMPLES * SAMPLES) as f32;
            let alpha = ((white + black) as f32 / total * 255.0).round() as u8;
            if alpha == 0 {
                pixels.extend_from_slice(&[0, 0, 0, 0]);
                continue;
            }
            // Il nero del bordo e il bianco del cerchio si fondono sul bordo.
            let light = white as f32 / (white + black) as f32;
            let value = (light * 245.0).round() as u8;
            pixels.extend_from_slice(&[value, value, value, alpha]);
        }
    }
    pixels
}

/// Vero se il punto cade dentro la lettera N disegnata al centro.
#[cfg_attr(not(windows), allow(dead_code))]
fn letter_n(px: f32, py: f32) -> bool {
    if py.abs() > 7.5 {
        return false;
    }
    // Le due gambe verticali.
    if px >= -6.2 && px <= -2.8 || px >= 2.8 && px <= 6.2 {
        return true;
    }
    // La diagonale, dal basso a sinistra all'alto a destra (o viceversa).
    let (ax, ay) = (-4.5, 7.5);
    let (bx, by) = (4.5, -7.5);
    let (dx, dy) = (bx - ax, by - ay);
    let t = (((px - ax) * dx + (py - ay) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
    let nearest_x = ax + dx * t;
    let nearest_y = ay + dy * t;
    ((px - nearest_x).powi(2) + (py - nearest_y).powi(2)).sqrt() <= 1.9
}

/// Coda degli eventi del menu della tray: li raccoglie il gestore, così
/// `poll_tray` li legge anche quando il ricevitore globale non li consegna.
#[cfg(windows)]
static MENU_EVENTS: std::sync::Mutex<Vec<tray_icon::menu::MenuEvent>> =
    std::sync::Mutex::new(Vec::new());

/// Crea l'icona vicino all'orologio (tray) con il menu: apri o chiudi il
/// pannello, chiedi a NOKK, esci. Vero se l'icona è stata messa.
#[cfg(windows)]
pub fn start_tray(ctx: &eframe::egui::Context) -> bool {
    use tray_icon::menu::{Menu, MenuItem, PredefinedMenuItem};

    let toggle = MenuItem::new("Apri o chiudi il pannello", true, None);
    let ask = MenuItem::new("Chiedi a NOKK", true, None);
    let reactivate = MenuItem::new("Riattiva scorciatoia", true, None);
    let quit = MenuItem::new("Esci", true, None);
    let separator = PredefinedMenuItem::separator();
    let Ok(menu) = Menu::with_items(&[&toggle, &ask, &reactivate, &separator, &quit]) else {
        return false;
    };
    let Ok(icon) = tray_icon::Icon::from_rgba(tray_icon_rgba(), 32, 32) else {
        return false;
    };
    let Ok(tray) = tray_icon::TrayIconBuilder::new()
        .with_tooltip("NOKK Dock")
        .with_menu(Box::new(menu))
        .with_icon(icon)
        .build()
    else {
        return false;
    };

    let repaint = ctx.clone();
    tray_icon::TrayIconEvent::set_event_handler(Some(move |_event| repaint.request_repaint()));

    // Il gestore raccoglie gli eventi del menu in una coda propria: il
    // ricevitore globale di `tray-icon` non consegna nulla quando è impostato
    // un gestore, quindi senza questa coda «Esci» non arriverebbe mai.
    let quit_id = quit.id().clone();
    let debug_path = crate::api::config_path()
        .with_file_name("tray-debug.txt");
    let repaint = ctx.clone();
    tray_icon::menu::MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |event| {
        let is_quit = event.id == quit_id;
        // Traccia ogni clic sul menu: se «Esci» non arriva, il file resta vuoto.
        let line = format!(
            "{:?} menu-event id={:?} quit={is_quit}\n",
            std::time::SystemTime::now(),
            event.id,
        );
        let _ = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&debug_path)
            .and_then(|mut file| {
                use std::io::Write;
                file.write_all(line.as_bytes())
            });
        if let Ok(mut queue) = MENU_EVENTS.lock() {
            queue.push(event);
        }
        repaint.request_repaint();
    })));

    let state = TrayState {
        _icon: tray,
        toggle: toggle.id().clone(),
        ask: ask.id().clone(),
        reactivate: reactivate.id().clone(),
        quit: quit.id().clone(),
    };
    // L'icona vive solo sul thread dell'interfaccia, come vuole la tray.
    TRAY.with(|slot| {
        *slot.borrow_mut() = Some(state);
    });
    true
}

#[cfg(windows)]
struct TrayState {
    _icon: tray_icon::TrayIcon,
    toggle: tray_icon::menu::MenuId,
    ask: tray_icon::menu::MenuId,
    reactivate: tray_icon::menu::MenuId,
    quit: tray_icon::menu::MenuId,
}

#[cfg(windows)]
thread_local! {
    static TRAY: std::cell::RefCell<Option<TrayState>> = const { std::cell::RefCell::new(None) };
}

/// Azioni della tray arrivate finora: si leggono a ogni fotogramma.
#[cfg(windows)]
pub fn poll_tray() -> Vec<TrayAction> {
    use tray_icon::menu::MenuEvent;
    use tray_icon::{MouseButton, MouseButtonState, TrayIconEvent};

    TRAY.with(|slot| {
        let mut actions = Vec::new();
        let slot = slot.borrow();
        let Some(state) = slot.as_ref() else {
            return actions;
        };
        // Prima la coda riempita dal gestore (è quella che riceve davvero gli
        // eventi quando il gestore è impostato), poi il ricevitore globale come
        // ripiego: non si perdono eventi in nessuno dei due casi.
        let queued: Vec<tray_icon::menu::MenuEvent> = MENU_EVENTS
            .lock()
            .map(|mut queue| queue.drain(..).collect())
            .unwrap_or_default();
        for event in queued {
            if event.id == state.quit {
                actions.push(TrayAction::Quit);
            } else if event.id == state.ask {
                actions.push(TrayAction::Ask);
            } else if event.id == state.reactivate {
                actions.push(TrayAction::ReactivateHotkey);
            } else if event.id == state.toggle {
                actions.push(TrayAction::Toggle);
            }
        }
        while let Ok(event) = MenuEvent::receiver().try_recv() {
            if event.id == state.quit {
                actions.push(TrayAction::Quit);
            } else if event.id == state.ask {
                actions.push(TrayAction::Ask);
            } else if event.id == state.reactivate {
                actions.push(TrayAction::ReactivateHotkey);
            } else if event.id == state.toggle {
                actions.push(TrayAction::Toggle);
            }
        }
        while let Ok(event) = TrayIconEvent::receiver().try_recv() {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                actions.push(TrayAction::Toggle);
            }
        }
        actions
    })
}

/// Testo negli appunti, letto direttamente da Windows. Prima serviva un
/// processo PowerShell a ogni lettura: la sua partenza spezzava le animazioni
/// ogni pochi secondi.
#[cfg(windows)]
pub fn clipboard_text() -> Option<String> {
    unsafe {
        if sys::IsClipboardFormatAvailable(sys::CF_UNICODETEXT) == 0 {
            return None;
        }
        if sys::OpenClipboard(std::ptr::null_mut::<core::ffi::c_void>()) == 0 {
            return None;
        }
        let handle = sys::GetClipboardData(sys::CF_UNICODETEXT);
        let pointer = if handle.is_null() {
            std::ptr::null_mut()
        } else {
            sys::GlobalLock(handle) as *mut u16
        };
        let text = if pointer.is_null() {
            None
        } else {
            let units = (sys::GlobalSize(handle) / 2).min(1 << 22);
            let slice = std::slice::from_raw_parts(pointer, units);
            let end = slice.iter().position(|unit| *unit == 0).unwrap_or(units);
            let text = String::from_utf16_lossy(&slice[..end]);
            sys::GlobalUnlock(handle);
            Some(text)
        };
        sys::CloseClipboard();
        text.filter(|value| !value.trim().is_empty())
    }
}

/// Apre un indirizzo, un file o una cartella con il programma predefinito di
/// Windows, senza passare da `cmd`: i caratteri come `&` o `%` restano lettera.
#[cfg(windows)]
pub fn shell_open(target: &str) -> bool {
    let wide = |text: &str| -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    };
    let verb = wide("open");
    let file = wide(target);
    let result = unsafe {
        sys::ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1,
        )
    };
    result > 32
}

/// Copia testo negli appunti di Windows (UTF-16). Serve anche quando la
/// finestra non ha il fuoco, come la finestra piccola.
#[cfg(windows)]
pub fn set_clipboard_text(text: &str) -> bool {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = wide.len() * core::mem::size_of::<u16>();
    unsafe {
        let mem = sys::GlobalAlloc(sys::GMEM_MOVEABLE, bytes);
        if mem.is_null() {
            return false;
        }
        let pointer = sys::GlobalLock(mem);
        if pointer.is_null() {
            sys::GlobalFree(mem);
            return false;
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr() as *const u8, pointer as *mut u8, bytes);
        sys::GlobalUnlock(mem);
        if sys::OpenClipboard(std::ptr::null_mut()) == 0 {
            sys::GlobalFree(mem);
            return false;
        }
        sys::EmptyClipboard();
        let ok = !sys::SetClipboardData(sys::CF_UNICODETEXT, mem).is_null();
        sys::CloseClipboard();
        if !ok {
            sys::GlobalFree(mem);
        }
        ok
    }
}

#[cfg(not(windows))]
pub fn set_clipboard_text(_text: &str) -> bool {
    false
}

/// Toglie l'icona dalla tray alla chiusura del dock.
#[cfg(windows)]
pub fn stop_tray() {
    TRAY.with(|slot| {
        slot.borrow_mut().take();
    });
}

#[cfg(not(windows))]
pub fn start_tray(_ctx: &eframe::egui::Context) -> bool {
    false
}

#[cfg(not(windows))]
pub fn poll_tray() -> Vec<TrayAction> {
    Vec::new()
}

#[cfg(not(windows))]
pub fn stop_tray() {}

/// Niente da ritoccare: gli altri sistemi non disegnano una cornice propria.
#[cfg(not(windows))]
pub fn quiet_frame(_frame: &mut eframe::Frame) {}

/// Rende il processo per-monitor DPI aware, così su Windows 125/150% il testo
/// e le icone restano netti invece di essere ingranditi dal sistema.
#[cfg(not(windows))]
pub fn enable_dpi_awareness() {}

/// La finestra strumento esiste solo su Windows.
#[cfg(not(windows))]
pub fn tool_window(_frame: &mut eframe::Frame) {}

/// Su Windows la finestra piccola sta sempre sopra e non si attiva.
#[cfg(not(windows))]
pub fn small_window(
    _frame: &mut eframe::Frame,
    _position: crate::small::SmallPosition,
    _gap_px: f32,
) {
}

/// Posizione iniziale della finestra piccola sugli altri sistemi.
#[cfg(not(windows))]
pub fn small_initial_position(
    position: crate::small::SmallPosition,
    size: eframe::egui::Vec2,
    gap: f32,
) -> [f32; 2] {
    let x = match position {
        crate::small::SmallPosition::Left => gap,
        crate::small::SmallPosition::Center => (1280.0 - size.x) / 2.0,
        crate::small::SmallPosition::Right => 1280.0 - size.x - gap,
    };
    [x, 800.0 - size.y - gap]
}

/// La scorciatoia globale per ora esiste solo su Windows.
#[cfg(not(windows))]
pub fn spawn_launcher_hotkey() {}

/// Apre il selettore file nativo di Windows e restituisce il percorso scelto.
#[cfg(windows)]
pub fn pick_file() -> Option<String> {
    let script = r#"
Add-Type -AssemblyName System.Windows.Forms
$dlg = New-Object System.Windows.Forms.OpenFileDialog
$dlg.Title = "Scegli un file da inviare"
if ($dlg.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) {
    $dlg.FileName
}
"#;
    match powershell(script) {
        Ok(output) => {
            let path = output.trim();
            if path.is_empty() {
                None
            } else {
                Some(path.to_owned())
            }
        }
        Err(_) => None,
    }
}

#[cfg(not(windows))]
pub fn pick_file() -> Option<String> {
    None
}

/// Fattore di scala del sistema (96 dpi = 1.0). Usato per disegnare il
/// launcher alla risoluzione fisica invece di lasciarlo stirare.
#[cfg(windows)]
pub fn scale_factor() -> f32 {
    let dpi = unsafe { sys::GetDpiForSystem() };
    if dpi == 0 {
        1.0
    } else {
        dpi as f32 / 96.0
    }
}

#[cfg(not(windows))]
pub fn scale_factor() -> f32 {
    1.0
}

/// Fattore di scala del monitor su cui si trova la finestra (96 dpi = 1.0).
/// Più preciso di `scale_factor` (che è il DPI di sistema): segue lo schermo
/// vero della finestra, anche se la dock viene spostata.
#[cfg(windows)]
pub fn window_scale_factor(frame: &mut eframe::Frame) -> f32 {
    let Some(hwnd) = window_hwnd(frame) else {
        return scale_factor();
    };
    let dpi = unsafe { sys::GetDpiForWindow(hwnd) };
    if dpi == 0 {
        scale_factor()
    } else {
        (dpi as f32 / 96.0).max(1.0)
    }
}

#[cfg(not(windows))]
pub fn window_scale_factor(_frame: &mut eframe::Frame) -> f32 {
    1.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rounded_clip_matches_the_panel_and_scale() {
        let origin = eframe::egui::Rect::from_min_size(
            eframe::egui::Pos2::ZERO,
            eframe::egui::vec2(400.0, 80.0),
        );
        let panel = eframe::egui::Rect::from_min_size(
            eframe::egui::pos2(8.0, 8.0),
            eframe::egui::vec2(300.0, 46.0),
        );
        assert_eq!(
            rounded_clip_bounds(origin, panel, 1.25, 23.0),
            Some((10, 10, 385, 68, 29))
        );
        // Una finestra troppo piccola non riceve una regione vuota.
        let tiny = eframe::egui::Rect::from_min_size(
            eframe::egui::pos2(8.0, 8.0),
            eframe::egui::vec2(1.0, 1.0),
        );
        assert_eq!(rounded_clip_bounds(origin, tiny, 1.0, 23.0), None);
        // Un raggio negativo non rompe la regione.
        assert_eq!(
            rounded_clip_bounds(origin, panel, 1.0, -5.0),
            Some((8, 8, 308, 54, 0))
        );
    }

    #[test]
    fn the_tray_icon_is_a_white_disc_with_a_black_letter() {
        let rgba = tray_icon_rgba();
        assert_eq!(rgba.len(), 32 * 32 * 4);
        let pixel = |x: usize, y: usize| -> [u8; 4] {
            let i = (y * 32 + x) * 4;
            [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
        };
        // Angolo fuori dal cerchio: trasparente.
        assert_eq!(pixel(0, 0)[3], 0);
        // Dentro il cerchio, lontano dalla lettera: bianco.
        let white = pixel(16, 9);
        assert_eq!(white[3], 255);
        assert!(white[0] > 200);
        // Sulla gamba sinistra della N: nero.
        let black = pixel(10, 16);
        assert_eq!(black[3], 255);
        assert!(black[0] < 40);
    }

    #[test]
    fn the_launcher_hotkey_retries_every_two_seconds() {
        let base = std::time::Instant::now();
        let at = base + HOTKEY_RETRY;
        // Attiva o non valida: niente da riprovare.
        assert!(!hotkey_retry_due(None, base));
        assert!(!hotkey_retry_due(None, at));
        // Rifiutata da Windows: si aspetta e poi si riprova.
        assert!(!hotkey_retry_due(Some(at), base));
        assert!(hotkey_retry_due(Some(at), at));
        assert!(hotkey_retry_due(Some(at), at + HOTKEY_RETRY));
        assert_eq!(HOTKEY_RETRY, std::time::Duration::from_secs(2));
    }

    #[test]
    fn no_duplicate_ffi_declarations_in_extern_blocks() {
        // In cloud non compiliamo il codice Windows: questo test controlla
        // che nessuna dichiarazione FFI (dentro i blocchi extern "system")
        // sia ripetuta, come succede se si aggiunge due volte la stessa
        // funzione (es. DeleteObject).
        let source = include_str!("native.rs");
        let mut in_extern = false;
        let mut depth = 0i32;
        let mut names: Vec<String> = Vec::new();
        for line in source.lines() {
            let t = line.trim();
            if !in_extern && t.contains("extern \"system\"") {
                in_extern = true;
                depth = 0;
                for ch in t.chars() {
                    if ch == '{' { depth += 1; }
                    if ch == '}' { depth -= 1; }
                }
                continue;
            }
            if in_extern {
                if let Some(pos) = t.find("pub fn ") {
                    let rest = &t[pos + 7..];
                    let name: String = rest.chars()
                        .take_while(|c| c.is_alphanumeric() || *c == '_')
                        .collect();
                    if !name.is_empty() {
                        names.push(name);
                    }
                }
                for ch in t.chars() {
                    if ch == '{' { depth += 1; }
                    if ch == '}' { depth -= 1; }
                }
                if depth <= 0 {
                    in_extern = false;
                }
            }
        }
        // Cerca duplicati.
        let mut duplicates: Vec<String> = Vec::new();
        let mut sorted = names.clone();
        sorted.sort();
        for i in 1..sorted.len() {
            if sorted[i] == sorted[i - 1] && !duplicates.contains(&sorted[i]) {
                duplicates.push(sorted[i].clone());
            }
        }
        assert!(
            duplicates.is_empty(),
            "Dichiarazioni FFI duplicate in native.rs: {:?}",
            duplicates
        );
    }

    #[test]
    fn no_duplicate_top_level_functions_with_same_cfg() {
        // Controlla che una funzione top-level non sia definita due volte con
        // lo stesso cfg (es. due `enable_dpi_awareness` su Windows). coppie
        // `#[cfg(windows)]` / `#[cfg(not(windows))]` sono legittime.
        let source = include_str!("native.rs");
        let lines: Vec<&str> = source.lines().collect();
        #[derive(Clone)]
        struct Def { name: String, windows: bool, not_windows: bool }
        let mut defs: Vec<Def> = Vec::new();
        let mut i = 0;
        while i < lines.len() {
            let line = lines[i];
            let trimmed = line.trim_start();
            if trimmed.starts_with("pub fn ") {
                // estrai nome
                let rest = &trimmed[7..];
                let name: String = rest.chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '_')
                    .collect();
                if !name.is_empty() {
                    // guarda le righe precedenti non vuote per i cfg
                    let mut windows = false;
                    let mut not_windows = false;
                    let mut j = i;
                    while j > 0 {
                        j -= 1;
                        let prev = lines[j].trim();
                        if prev.is_empty() { break; }
                        if prev.contains("cfg(windows)") { windows = true; }
                        if prev.contains("cfg(not(windows))") { not_windows = true; }
                        if !prev.starts_with("#[") { break; }
                    }
                    defs.push(Def { name, windows, not_windows });
                }
            }
            i += 1;
        }
        // raggruppa per nome
        let mut names: Vec<String> = defs.iter().map(|d| d.name.clone()).collect();
        names.sort();
        names.dedup();
        let mut bad: Vec<String> = Vec::new();
        for name in &names {
            let group: Vec<&Def> = defs.iter().filter(|d| &d.name == name).collect();
            if group.len() <= 1 { continue; }
            // ammessa solo la coppia windows + not_windows
            if group.len() == 2 {
                let w = group.iter().filter(|d| d.windows && !d.not_windows).count();
                let n = group.iter().filter(|d| d.not_windows && !d.windows).count();
                if w == 1 && n == 1 { continue; }
            }
            bad.push(format!("{} ({} definizioni)", name, group.len()));
        }
        assert!(bad.is_empty(), "Definizioni top-level duplicate o ambigue: {:?}", bad);
    }

    #[test]
    fn the_dock_hides_when_a_window_covers_its_zone() {
        let dock = (100, 0, 500, 60);
        let chrome = (0, 0, 1920, 1080);
        assert!(should_hide_dock(dock, Some(chrome), false, true));
    }

    #[test]
    fn the_dock_stays_visible_when_no_window_covers_it() {
        let dock = (100, 0, 500, 60);
        let other = (600, 200, 1000, 600);
        assert!(!should_hide_dock(dock, Some(other), false, true));
    }

    #[test]
    fn the_dock_stays_visible_on_the_desktop() {
        let dock = (100, 0, 500, 60);
        assert!(!should_hide_dock(dock, None, false, true));
    }

    #[test]
    fn the_dock_stays_visible_when_the_mouse_is_on_it() {
        let dock = (100, 0, 500, 60);
        let chrome = (0, 0, 1920, 1080);
        assert!(!should_hide_dock(dock, Some(chrome), true, true));
    }

    #[test]
    fn the_dock_does_not_hide_when_disabled() {
        let dock = (100, 0, 500, 60);
        let chrome = (0, 0, 1920, 1080);
        assert!(!should_hide_dock(dock, Some(chrome), false, false));
    }
}
