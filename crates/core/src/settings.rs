//! Regole per le AI, manutenzione del database e stato dei server MCP.
use crate::{AGENT_MAX_NODES, Db, Result, err, tr};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::json;
use std::io::{Seek, Write};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, PartialOrd)]
pub enum Access {
    Off,
    Read,
    Full,
}

/// Cosa possono fare gli agenti. Sta nel database, così vale anche a finestra chiusa.
/// Modificare o eliminare richiede sempre il sì dell'utente: non è una regola regolabile.
#[derive(Debug, Clone, PartialEq)]
pub struct AiRules {
    pub access: Access,
    /// Voci nuove per richiesta senza chiedere, da 0 a `AGENT_MAX_NODES`.
    pub adds: usize,
    pub hidden: Vec<i64>,
}

impl AiRules {
    pub fn sees(&self, pid: i64) -> bool {
        !self.hidden.contains(&pid)
    }
}

/// La tabella nasce alla prima scelta: chi non cambia nulla tiene il file com'era.
/// È solo un'aggiunta, quindi le versioni precedenti continuano ad aprire il file.
fn get(c: &Connection, key: &str) -> Result<Option<String>> {
    if !c.prepare_cached("SELECT 1 FROM sqlite_schema WHERE name='setting'")?.exists([])? {
        return Ok(None);
    }
    Ok(c.prepare_cached("SELECT value FROM setting WHERE key=?")?.query_row([key], |r| r.get(0)).optional()?)
}

pub(crate) fn ai_rules(c: &Connection) -> Result<AiRules> {
    Ok(AiRules {
        access: match get(c, "ai_access")?.as_deref() {
            None | Some("full") => Access::Full,
            Some("read") => Access::Read,
            // Un valore che non si capisce chiude, non apre.
            Some(_) => Access::Off,
        },
        adds: get(c, "ai_adds")?.map_or(AGENT_MAX_NODES, |v| v.parse().unwrap_or(0).min(AGENT_MAX_NODES)),
        hidden: get(c, "ai_hidden")?.unwrap_or_default().split(',').filter_map(|x| x.parse().ok()).collect(),
    })
}

impl Db {
    pub fn setting(&self, key: &str) -> Result<Option<String>> {
        get(&self.c, key)
    }

    pub fn set_setting(&mut self, key: &str, value: &str) -> Result<()> {
        self.write(|c| {
            c.execute_batch("CREATE TABLE IF NOT EXISTS setting(key TEXT PRIMARY KEY, value TEXT NOT NULL) STRICT")?;
            c.execute("INSERT OR REPLACE INTO setting(key,value) VALUES(?,?)", [key, value])?;
            Ok(())
        })
    }

    pub fn ai_rules(&self) -> Result<AiRules> {
        ai_rules(&self.c)
    }

    /// Byte su disco, scritture recenti comprese.
    pub fn size(&self) -> u64 {
        let len = |p: &Path| std::fs::metadata(p).map_or(0, |m| m.len());
        len(self.path()) + len(&beside(self.path(), "-wal"))
    }

    /// Problemi trovati nel file; vuoto se è sano.
    pub fn check(&self) -> Result<Vec<String>> {
        let mut s = self.c.prepare("PRAGMA integrity_check(20)")?;
        let v = s.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<Vec<String>>>()?;
        Ok(v.into_iter().filter(|x| x != "ok").collect())
    }

    /// Restituisce lo spazio lasciato libero da ciò che è stato tolto.
    pub fn compact(&self) -> Result<()> {
        self.c.execute_batch("VACUUM")?;
        self.c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
        Ok(())
    }

    /// Modifiche più vecchie di `days` giorni. Restano quelle che servono ad annullamenti più recenti
    /// e la nascita di ogni progetto. Con `delete` le toglie per sempre.
    pub fn old_history(&mut self, days: u32, delete: bool) -> Result<usize> {
        const OLD: &str = "WITH RECURSIVE t(x) AS (SELECT strftime('%Y-%m-%dT%H:%M:%SZ','now',?)),
            k(id) AS (SELECT undoes FROM change,t WHERE undoes IS NOT NULL AND at>=x
              UNION SELECT c.undoes FROM change c JOIN k ON c.id=k.id WHERE c.undoes IS NOT NULL),
            old(id) AS (SELECT id FROM change,t WHERE at<x AND rev>1 AND id NOT IN (SELECT id FROM k))";
        let age = format!("-{days} days");
        if !delete {
            let n: i64 = self.c.query_row(&format!("{OLD} SELECT count(*) FROM old"), [age], |r| r.get(0))?;
            return Ok(n as usize);
        }
        self.write(|c| Ok(c.execute(&format!("{OLD} DELETE FROM change WHERE id IN (SELECT id FROM old)"), params![age])?))
    }
}

fn beside(db: &Path, end: &str) -> PathBuf {
    let mut p = db.as_os_str().to_owned();
    p.push(end);
    p.into()
}

/// Cosa sta facendo un server MCP, letto dalla finestra.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct McpStatus {
    pub pid: u32,
    pub client: String,
    pub tool: String,
    pub busy: bool,
    /// Errore dell'ultima richiesta; vuoto se è andata bene.
    pub error: String,
    /// Millisecondi dal 1970 dell'ultima richiesta, 0 se nessuna.
    pub at: u64,
    pub calls: u64,
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// Il file di stato di un server: esiste finché il processo vive. Windows lo elimina alla chiusura,
/// anche se il processo si blocca o viene terminato.
pub struct McpReport {
    file: std::fs::File,
    db: PathBuf,
    pub status: McpStatus,
}

impl McpReport {
    pub fn new(db: &Path) -> std::io::Result<McpReport> {
        let mut o = std::fs::OpenOptions::new();
        o.create(true).truncate(true).write(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            const DELETE: u32 = 0x0001_0000;
            const GENERIC_WRITE: u32 = 0x4000_0000;
            const DELETE_ON_CLOSE: u32 = 0x0400_0000;
            // Gli altri possono leggere, non eliminare: così si riconosce un file rimasto orfano.
            o.access_mode(GENERIC_WRITE | DELETE).share_mode(1).custom_flags(DELETE_ON_CLOSE);
        }
        let file = o.open(beside(db, &format!("-mcp-{}", std::process::id())))?;
        let mut r = McpReport { file, db: db.to_owned(), status: McpStatus::default() };
        r.send();
        Ok(r)
    }

    /// Se non si riesce a scrivere lo stato, il lavoro dell'agente va avanti lo stesso.
    pub fn send(&mut self) {
        let s = &self.status;
        let t = json!({"client": s.client, "tool": s.tool, "busy": s.busy, "error": s.error, "at": s.at, "calls": s.calls}).to_string();
        let _ = self.file.rewind().and_then(|_| self.file.set_len(0)).and_then(|_| self.file.write_all(t.as_bytes()));
        let _ = std::fs::write(beside(&self.db, "-signal"), b"1");
    }
}

/// Server MCP collegati a questo database. I file di processi terminati vengono tolti.
pub fn mcp_running(db: &Path) -> Vec<McpStatus> {
    let prefix = beside(db, "-mcp-").file_name().unwrap_or_default().to_string_lossy().into_owned();
    let Ok(dir) = std::fs::read_dir(db.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."))) else { return vec![] };
    let mut out = vec![];
    for f in dir.flatten() {
        let name = f.file_name().to_string_lossy().into_owned();
        let Some(pid) = name.strip_prefix(&prefix).filter(|p| p.chars().all(|c| c.is_ascii_digit())).and_then(|p| p.parse().ok()) else { continue };
        // Un server vivo tiene aperto il suo file e l'eliminazione viene rifiutata.
        // ponytail: solo su Windows; altrove servirebbe controllare il numero del processo.
        if cfg!(windows) && std::fs::remove_file(f.path()).is_ok() {
            continue;
        }
        let v: serde_json::Value = std::fs::read(f.path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let text = |k: &str| crate::clean_line(v[k].as_str().unwrap_or_default());
        out.push(McpStatus {
            pid,
            client: text("client"),
            tool: text("tool"),
            busy: v["busy"].as_bool().unwrap_or(false),
            error: text("error"),
            at: v["at"].as_u64().unwrap_or(0),
            calls: v["calls"].as_u64().unwrap_or(0),
        });
    }
    out
}

fn stop_file(db: &Path, pid: u32) -> PathBuf {
    beside(db, &format!("-mcp-{pid}-stop"))
}

/// Chiede a un server di chiudersi, oppure ritira la richiesta. Il server finisce prima quello che sta facendo.
pub fn mcp_stop(db: &Path, pid: u32, stop: bool) {
    let f = stop_file(db, pid);
    let _ = if stop { std::fs::write(f, b"1") } else { std::fs::remove_file(f) };
}

/// Per il server: qualcuno ha chiesto a questo processo di chiudersi.
pub fn mcp_must_stop(db: &Path) -> bool {
    stop_file(db, std::process::id()).exists()
}

/// Da chiamare prima di ogni scrittura di un agente.
pub(crate) fn may_write(c: &Connection, pid: Option<i64>) -> Result<AiRules> {
    let r = ai_rules(c)?;
    match r.access {
        Access::Off => err(tr!("accesso delle AI spento nelle impostazioni del planner")),
        Access::Read => err(tr!("le AI possono solo leggere: lo ha deciso l'utente nelle impostazioni del planner")),
        Access::Full if pid.is_some_and(|p| !r.sees(p)) => err(tr!("P{} non esiste", pid.unwrap_or(0))),
        Access::Full => Ok(r),
    }
}
