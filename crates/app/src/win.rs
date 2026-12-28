//! Le poche cose chieste direttamente a Windows. Altrove rispondono "non disponibile".
#[cfg(windows)]
mod imp {
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, GetLastError, LPARAM, WAIT_OBJECT_0};
    use windows_sys::Win32::Graphics::Gdi::*;
    use windows_sys::Win32::System::Registry::*;
    use windows_sys::Win32::System::Threading::{CreateEventW, INFINITE, OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE, SetEvent, WaitForSingleObject};
    use windows_sys::Win32::UI::Shell::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    pub fn fonts() -> Vec<String> {
        unsafe extern "system" fn each(f: *const LOGFONTW, _: *const TEXTMETRICW, _: u32, out: LPARAM) -> i32 {
            // SICUREZZA: `out` è il vettore passato qui sotto, vivo per tutta la chiamata.
            let (f, out) = unsafe { (&*f, &mut *(out as *mut Vec<String>)) };
            let n = f.lfFaceName.iter().position(|c| *c == 0).unwrap_or(32);
            out.push(String::from_utf16_lossy(&f.lfFaceName[..n]));
            1
        }
        let mut out: Vec<String> = vec![];
        // SICUREZZA: puntatori validi per la durata della chiamata; il contesto viene restituito.
        unsafe {
            let dc = GetDC(null_mut());
            let mut f: LOGFONTW = std::mem::zeroed();
            f.lfCharSet = DEFAULT_CHARSET;
            EnumFontFamiliesExW(dc, &f, Some(each), &mut out as *mut _ as LPARAM, 0);
            ReleaseDC(null_mut(), dc);
        }
        // Quelli con @ sono per la scrittura verticale.
        out.retain(|f| !f.is_empty() && !f.starts_with('@'));
        out.sort_by_key(|f| f.to_lowercase());
        out.dedup();
        out
    }

    /// Come un doppio clic in Esplora file.
    pub fn open(what: &str) -> Result<(), String> {
        // SICUREZZA: testi terminati da zero e vivi per tutta la chiamata.
        let r = unsafe { ShellExecuteW(null_mut(), std::ptr::null(), wide(what).as_ptr(), std::ptr::null(), std::ptr::null(), SW_SHOWNORMAL) } as isize;
        if r > 32 { Ok(()) } else { Err(std::io::Error::last_os_error().to_string()) }
    }

    /// Vero se un programma, anche da amministratore, tiene un mutex con questo nome.
    pub fn mutex(name: &str) -> bool {
        // SICUREZZA: il nome è terminato da zero; se si apre, si richiude subito.
        unsafe {
            let h = OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, 0, wide(name).as_ptr());
            if h.is_null() {
                return GetLastError() == ERROR_ACCESS_DENIED;
            }
            CloseHandle(h);
            true
        }
    }

    /// Installato solo per questo utente, senza amministratore.
    pub fn user_uninstall(id: &str) -> bool {
        let key = format!(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{id}");
        // SICUREZZA: si chiede solo se il valore esiste, senza leggerlo.
        unsafe { RegGetValueW(HKEY_CURRENT_USER, wide(&key).as_ptr(), wide("InstallLocation").as_ptr(), RRF_RT_REG_SZ, null_mut(), null_mut(), null_mut()) == 0 }
    }

    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

    pub fn autostart(name: &str) -> bool {
        // SICUREZZA: si chiede solo se il valore esiste, senza leggerlo.
        unsafe { RegGetValueW(HKEY_CURRENT_USER, wide(RUN).as_ptr(), wide(name).as_ptr(), RRF_RT_REG_SZ, null_mut(), null_mut(), null_mut()) == 0 }
    }

    pub fn set_autostart(name: &str, on: bool) -> Result<(), String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let cmd = wide(&format!("\"{}\"", exe.display()));
        // SICUREZZA: stringhe terminate da zero, lunghezza in byte.
        let r = unsafe {
            if on {
                RegSetKeyValueW(HKEY_CURRENT_USER, wide(RUN).as_ptr(), wide(name).as_ptr(), REG_SZ, cmd.as_ptr().cast(), (cmd.len() * 2) as u32)
            } else {
                RegDeleteKeyValueW(HKEY_CURRENT_USER, wide(RUN).as_ptr(), wide(name).as_ptr())
            }
        };
        if r == 0 { Ok(()) } else { Err(std::io::Error::from_raw_os_error(r as i32).to_string()) }
    }

    /// Un angolo della finestra cade su uno degli schermi collegati adesso.
    pub fn on_screen(x: i32, y: i32) -> bool {
        // SICUREZZA: sola lettura di misure di sistema.
        unsafe {
            let p = windows_sys::Win32::Foundation::POINT { x: x + 60, y: y + 15 };
            !MonitorFromPoint(p, MONITOR_DEFAULTTONULL).is_null()
        }
    }

    /// La finestra nascosta con cui Slint gestisce l'icona di questo processo.
    fn tray() -> Option<windows_sys::Win32::Foundation::HWND> {
        let class = wide("SlintSystemTrayWindow");
        let mut w = null_mut();
        // SICUREZZA: si leggono solo finestre e numero del processo che le possiede.
        unsafe {
            loop {
                w = FindWindowExW(null_mut(), w, class.as_ptr(), std::ptr::null());
                if w.is_null() {
                    return None;
                }
                let mut pid = 0;
                GetWindowThreadProcessId(w, &mut pid);
                if pid == std::process::id() {
                    return Some(w);
                }
            }
        }
    }

    /// Notifica di Windows dall'icona accanto all'orologio. Falso se non c'è o se il sistema rifiuta.
    pub fn notify(title: &str, text: &str) -> bool {
        let Some(hwnd) = tray() else { return false };
        // SICUREZZA: la struttura è azzerata e i testi sono tagliati alla misura dei campi.
        unsafe {
            let mut d: NOTIFYICONDATAW = std::mem::zeroed();
            d.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
            d.hWnd = hwnd;
            d.uID = 1;
            d.uFlags = NIF_INFO;
            d.dwInfoFlags = NIIF_INFO;
            let put = |to: &mut [u16], s: &str| {
                let last = to.len() - 1;
                to[..last].iter_mut().zip(s.encode_utf16()).for_each(|(a, b)| *a = b);
            };
            put(&mut d.szInfoTitle, title);
            put(&mut d.szInfo, text);
            Shell_NotifyIconW(NIM_MODIFY, &d) != 0
        }
    }

    pub fn to_front(hwnd: isize) {
        // SICUREZZA: con una finestra già chiusa la chiamata fallisce e basta.
        unsafe { SetForegroundWindow(hwnd as _) };
    }

    /// Vero se è il primo planner aperto con questo nome. Altrimenti chiede al primo di mostrarsi:
    /// lì viene chiamata `wake`, da un altro filo.
    pub fn first(name: &str, wake: impl Fn() + Send + 'static) -> bool {
        // SICUREZZA: l'evento resta aperto per tutta la vita del processo, poi lo chiude Windows.
        unsafe {
            let e = CreateEventW(std::ptr::null(), 0, 0, wide(&format!("Local\\{name}")).as_ptr());
            let other = GetLastError() == ERROR_ALREADY_EXISTS;
            if e.is_null() {
                return true;
            }
            if other {
                // Windows lascia venire davanti solo chi ne riceve il permesso da chi è davanti adesso.
                AllowSetForegroundWindow(ASFW_ANY);
                SetEvent(e);
                return false;
            }
            let e = e as isize;
            std::thread::spawn(move || {
                while WaitForSingleObject(e as _, INFINITE) == WAIT_OBJECT_0 {
                    wake();
                }
            });
            true
        }
    }
}

#[cfg(not(windows))]
mod imp {
    pub fn fonts() -> Vec<String> {
        vec![]
    }
    pub fn autostart(_: &str) -> bool {
        false
    }
    pub fn set_autostart(_: &str, _: bool) -> Result<(), String> {
        Err("solo su Windows".into())
    }
    pub fn open(_: &str) -> Result<(), String> {
        Err("solo su Windows".into())
    }
    pub fn mutex(_: &str) -> bool {
        false
    }
    pub fn user_uninstall(_: &str) -> bool {
        false
    }
    pub fn on_screen(_: i32, _: i32) -> bool {
        true
    }
    pub fn notify(_: &str, _: &str) -> bool {
        false
    }
    pub fn to_front(_: isize) {}
    // ponytail: più finestre insieme fuori da Windows; servirebbe un file bloccato.
    pub fn first(_: &str, _: impl Fn() + Send + 'static) -> bool {
        true
    }
}
pub use imp::*;

#[cfg(all(test, windows))]
mod tests {
    #[test]
    fn asks_windows() {
        let f = super::fonts();
        assert!(f.len() > 20 && f.iter().any(|x| x == "Segoe UI"), "{f:?}");
        // Nome di prova, tolto subito: l'avvio vero dell'utente non si tocca.
        let name = format!("PlannerProva{}", std::process::id());
        assert!(!super::autostart(&name));
        super::set_autostart(&name, true).unwrap();
        assert!(super::autostart(&name));
        super::set_autostart(&name, false).unwrap();
        assert!(!super::autostart(&name));
        assert!(!super::on_screen(900_000, 0));
    }
}
