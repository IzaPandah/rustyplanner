//! Aggiornamenti: solo dopo il sì dell'utente si chiede a GitHub l'ultima versione, al massimo una volta al giorno.
//! L'installer parte solo se la firma è giusta: chi entrasse nell'account GitHub non può firmare senza la chiave segreta.
use super::*;
use minisign_verify::{PublicKey, Signature};

/// Per le prove si compila con un altro indirizzo e un'altra chiave.
const TEST: Option<&str> = option_env!("PLANNER_UPDATE_API");
const KEY: &str = match option_env!("PLANNER_UPDATE_KEY") {
    Some(k) => k,
    None => "RWR7SAXBV9M/fazAcb4NVxemqP726FlVzaEYYWzsSVE6AwGR9EZb82bj",
};
const REPO: &str = "IzaPandah/rustyplanner";
const APP_ID: &str = "{7B0E0B52-6C0D-4B0E-9C0B-3F1D5B8A2E41}_is1";

/// Cosa mostra la barra degli aggiornamenti.
pub const NONE: i32 = 0;
pub const ASK: i32 = 1;
pub const FOUND: i32 = 2;
pub const LOADING: i32 = 3;
pub const READY: i32 = 4;

type Out<T> = std::result::Result<T, String>;

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: String,
    exe: String,
    sig: String,
}

fn numbers(v: &str) -> Option<[u64; 3]> {
    let v: Vec<u64> = v.trim().trim_start_matches('v').split('.').map(|x| x.parse().ok()).collect::<Option<_>>()?;
    v.try_into().ok()
}

/// La versione pubblicata, se è più nuova di `now`.
fn newer(json: &[u8], now: &str) -> Out<Option<Release>> {
    let v: serde_json::Value = serde_json::from_slice(json).map_err(|e| e.to_string())?;
    let there = v["tag_name"].as_str().and_then(numbers).ok_or_else(|| tr!("risposta di GitHub non riconosciuta"))?;
    if Some(there) <= numbers(now) {
        return Ok(None);
    }
    let find = |end: &str| v["assets"].as_array().into_iter().flatten()
        .find(|a| a["name"].as_str().is_some_and(|n| n.ends_with(end)))
        .and_then(|a| a["browser_download_url"].as_str())
        .filter(|u| u.starts_with(if TEST.is_some() { "http://" } else { "https://" }))
        .map(String::from);
    // Il numero si riscrive da capo: finisce in un indirizzo e nel controllo della firma.
    let version = there.map(|n| n.to_string()).join(".");
    match (find(".exe"), find(".exe.minisig")) {
        (Some(exe), Some(sig)) => Ok(Some(Release { version, exe, sig })),
        _ => Err(tr!("la versione {} è pubblicata senza installer firmato", version)),
    }
}

/// La versione fa parte della firma: un vecchio installer buono non può spacciarsi per nuovo.
fn verify(file: &[u8], sig: &str, version: &str, key: &str) -> Out<()> {
    let ok = PublicKey::from_base64(key).and_then(|k| {
        let s = Signature::decode(sig)?;
        k.verify(file, &s, false).map(|_| s.trusted_comment() == format!("RustyPlanner {version}"))
    });
    if ok.unwrap_or(false) { Ok(()) } else { Err(tr!("firma non valida: l'installer scaricato non è quello originale e non verrà usato")) }
}

/// Scarica con il curl di Windows: niente librerie di rete nel programma.
fn get(url: &str, seconds: u32) -> Out<Vec<u8>> {
    let curl = PathBuf::from(std::env::var_os("SystemRoot").unwrap_or("C:\\Windows".into())).join("System32").join("curl.exe");
    let mut c = std::process::Command::new(curl);
    // -q: non legge la configurazione di curl dell'utente.
    c.args(["-q", "-sSfL", "--proto", if TEST.is_some() { "=http" } else { "=https" }, "--connect-timeout", "10", "--max-filesize", "200000000", "-A", "RustyPlanner"]);
    c.args(["--max-time", &seconds.to_string(), "--url", url]);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000); // senza finestra nera
    let o = c.output().map_err(|e| format!("curl: {e}"))?;
    if o.status.success() { Ok(o.stdout) } else { Err(String::from_utf8_lossy(&o.stderr).trim().to_string()) }
}

fn check() -> Out<Option<Release>> {
    let api = TEST.map_or_else(|| format!("https://api.github.com/repos/{REPO}/releases/latest"), String::from);
    newer(&get(&api, 30)?, env!("CARGO_PKG_VERSION"))
}

/// Nella cartella temporanea dell'utente: in `data` potrebbero scrivere anche gli altri utenti del PC.
fn folder() -> PathBuf {
    std::env::temp_dir().join("RustyPlanner-update")
}

fn download(r: &Release) -> Out<PathBuf> {
    let file = get(&r.exe, 900)?;
    let sig = get(&r.sig, 30)?;
    verify(&file, &String::from_utf8_lossy(&sig), &r.version, KEY)?;
    let to = folder().join("RustyPlanner-Setup.exe");
    std::fs::create_dir_all(folder()).and_then(|_| std::fs::write(&to, file)).map_err(|e| e.to_string())?;
    Ok(to)
}

/// La cartella del programma, se ce l'ha messo l'installer.
fn installed() -> Option<PathBuf> {
    let dir = std::env::current_exe().ok()?.parent()?.to_owned();
    dir.join("uninstall").join("unins000.exe").is_file().then_some(dir)
}

#[derive(Default)]
pub struct Update {
    found: Option<Release>,
    ready: Option<PathBuf>,
    /// Da lanciare appena il planner è pronto a chiudersi.
    pub launch: Option<PathBuf>,
    busy: bool,
    timer: Timer,
}

impl App {
    /// Solo nel programma vero, mai nelle prove in memoria.
    pub fn start_updates(&mut self) {
        self.update.timer.start(TimerMode::Repeated, Duration::from_secs(3600), || with_app(|a| a.update_tick()));
        Timer::single_shot(Duration::from_secs(3), || {
            // Non subito: l'installer che ha appena riaperto il planner sta ancora chiudendo.
            let _ = std::fs::remove_dir_all(folder());
            with_app(|a| a.update_tick());
        });
    }

    fn update_tick(&mut self) -> Result<()> {
        if !self.prefs.on("updates_asked") {
            self.update_bar(ASK);
        } else if self.prefs.on("updates") && self.prefs.raw("update_day").as_str() != Some(&self.db.today()?) {
            self.update_check(false);
        }
        Ok(())
    }

    fn update_bar(&self, state: i32) {
        let ui = self.ui();
        ui.set_update_version(s(self.update.found.as_ref().map_or("", |r| &r.version)));
        ui.set_update_auto(installed().is_some());
        ui.set_update_bar(state);
    }

    pub fn update_choice(&mut self, on: bool) -> Result<()> {
        self.prefs.set("updates", on);
        self.prefs.set("updates_asked", true);
        self.prefs.save()?;
        if self.ui().get_update_bar() == ASK {
            self.update_bar(NONE);
        }
        if on {
            self.update_check(true);
        }
        Ok(())
    }

    /// `loud`: l'ha chiesto l'utente, quindi si risponde anche se non c'è niente di nuovo.
    pub fn update_check(&mut self, loud: bool) {
        if self.update.busy || self.ui().get_update_bar() == READY {
            return;
        }
        self.update.busy = true;
        if loud {
            self.say(&tr!("Cerco aggiornamenti…"), false);
        }
        std::thread::spawn(move || {
            let r = check();
            let _ = slint::invoke_from_event_loop(move || with_app(|a| {
                a.update.busy = false;
                match r {
                    Ok(found) => {
                        a.prefs.set("update_day", a.db.today()?);
                        a.prefs.save()?;
                        let new = found.is_some();
                        a.update.found = found;
                        a.update_bar(if new { FOUND } else { NONE });
                        if loud {
                            a.say(&if new { tr!("Pronto") } else { tr!("Hai già l'ultima versione") }, false);
                        }
                    }
                    Err(e) if loud => a.say(&tr!("aggiornamenti: {}", e), true),
                    // Senza rete si riprova tra un'ora, senza disturbare.
                    Err(_) => {}
                }
                Ok(())
            }));
        });
    }

    pub fn update_command(&mut self, what: &str) -> Result<()> {
        match what {
            "update-yes" => self.update_choice(true)?,
            "update-no" => self.update_choice(false)?,
            "update-later" => self.update_bar(NONE),
            "update-news" => self.update_page()?,
            "update-get" if installed().is_none() => self.update_page()?,
            "update-get" => {
                let Some(r) = self.update.found.clone().filter(|_| !self.update.busy) else { return Ok(()) };
                self.update.busy = true;
                self.update_bar(LOADING);
                std::thread::spawn(move || {
                    let f = download(&r);
                    let _ = slint::invoke_from_event_loop(move || with_app(|a| {
                        a.update.busy = false;
                        a.update_bar(if f.is_ok() { READY } else { FOUND });
                        a.update.ready = Some(f.map_err(|e| Error::Msg(tr!("aggiornamento non riuscito: {}", e)))?);
                        Ok(())
                    }));
                });
            }
            "update-install" => {
                self.quitting = true;
                if self.may_close() && let Some(f) = self.update.ready.clone() {
                    self.backup_now()?;
                    self.update.launch = Some(f);
                    self.close();
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn update_page(&self) -> Result<()> {
        let v = self.update.found.as_ref().map_or("latest".into(), |r| format!("tag/v{}", r.version));
        win::open(&format!("https://github.com/{REPO}/releases/{v}")).map_err(Error::Msg)
    }

    /// Ultimo passo dell'uscita. Con un aggiornamento pronto si esce solo quando l'installer è davvero partito.
    pub fn finish(&mut self) -> Result<()> {
        self.quit_timer.stop();
        let (Some(f), Some(dir)) = (self.update.launch.take(), installed()) else {
            let _ = slint::quit_event_loop();
            return Ok(());
        };
        // Lanciato da non amministratore: Windows chiede il permesso, e alla fine il planner riparte da utente normale.
        let who = if win::user_uninstall(APP_ID) { "/CURRENTUSER" } else { "/ALLUSERS" };
        let started = std::process::Command::new(f).args([who, "/SILENT", "/NORESTART", "/RIAPRI=1"]).arg(format!("/DIR={}", dir.display())).spawn();
        let mut setup = match started {
            Ok(c) => c,
            Err(e) => return self.not_updated(&e.to_string()),
        };
        self.quit_timer.start(TimerMode::Repeated, Duration::from_millis(100), move || {
            if win::mutex("RustyPlanner-Setup") {
                let _ = slint::quit_event_loop();
            } else if let Ok(Some(_)) = setup.try_wait() {
                with_app(|a| a.not_updated(&tr!("installazione annullata")));
            }
        });
        Ok(())
    }

    fn not_updated(&mut self, why: &str) -> Result<()> {
        self.quit_timer.stop();
        self.quitting = false;
        self.show();
        bad(tr!("aggiornamento non avviato: {}", why))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_newer_and_signed() {
        let rel = |tag: &str, names: &[&str]| {
            let a: Vec<_> = names.iter().map(|n| serde_json::json!({"name": n, "browser_download_url": format!("https://x/{n}")})).collect();
            serde_json::json!({"tag_name": tag, "assets": a}).to_string().into_bytes()
        };
        let both = ["S.exe.minisig", "S.exe"];
        for (tag, new) in [("v0.1.0", false), ("v0.0.9", false), ("v0.1.1", true), ("v0.10.0", true), ("1.0.0", true)] {
            assert_eq!(newer(&rel(tag, &both), "0.1.0").unwrap().is_some(), new, "{tag}");
        }
        assert_eq!(newer(&rel("v0.9.0", &both), "0.10.0").unwrap(), None, "si confrontano numeri, non testi");
        assert_eq!(newer(&rel("v2.0.0", &both), "0.1.0").unwrap().unwrap().exe, "https://x/S.exe");
        for (tag, names) in [("v2.0.0", &both[1..]), ("v2.0.0", &[]), ("v2", &both[..]), ("v1.0.0/../x", &both[..]), ("", &both[..])] {
            assert!(newer(&rel(tag, names), "0.1.0").is_err(), "{tag}");
        }
        assert!(newer(b"<html>", "0.1.0").is_err());
    }

    /// Firma fatta con una chiave di prova sul testo "ciao\n" per la versione 0.2.0.
    #[test]
    fn signature_binds_file_version_and_key() {
        let key = "RWTQy72GVQh2yKG5JWfdQqEWozybAfEfipaQe6jQV5bw5OpUoA+HFbQJ";
        let sig = "untrusted comment: signature from rsign secret key\nRUTQy72GVQh2yMwHyseXY+OS+i4dQmQtdY8NCKZ6lWEBaK2fuzwvS5F6cIYJ1eA7WtnVtxSFLBbz9qFpeY6+GPsXLOqsHJGxdg4=\ntrusted comment: RustyPlanner 0.2.0\nsKEI6VWs4nFTUhIjKk//t0XizXVY0YCyHeRkqjSwvBOglunuz7LQBSnZHHYmCgWn2qqu872nDc/i5yqIe0yoDA==\n";
        assert!(verify(b"ciao\n", sig, "0.2.0", key).is_ok());
        assert!(verify(b"ciaO\n", sig, "0.2.0", key).is_err(), "file cambiato");
        assert!(verify(b"ciao\n", sig, "0.3.0", key).is_err(), "versione diversa");
        assert!(verify(b"ciao\n", &sig.replace("Planner 0.2.0", "Planner 0.3.0"), "0.3.0", key).is_err(), "versione riscritta");
        assert!(verify(b"ciao\n", sig, "0.2.0", "RWR7SAXBV9M/fazAcb4NVxemqP726FlVzaEYYWzsSVE6AwGR9EZb82bj").is_err(), "altra chiave");
        assert!(verify(b"ciao\n", "", "0.2.0", key).is_err());
    }
}
