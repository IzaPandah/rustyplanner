//! Dominio del planner: database, scritture tracciate, letture, formato testo.
mod grammar;
mod lang;
mod read;
mod settings;
mod text;
mod write;

pub use grammar::{clean, clean_line, quote, valid_date};
pub use lang::*;
pub use read::*;
pub use settings::*;
pub use text::*;
pub use write::*;

use rusqlite::Connection;
use std::path::{Path, PathBuf};

pub const STATUS: [&str; 5] = ["todo", "doing", "blocked", "done", "cancelled"];
pub const PRIO: [&str; 5] = ["none", "low", "medium", "high", "critical"];
pub const KIND: [&str; 5] = ["task", "feature", "bug", "test", "doc"];

#[derive(Debug)]
pub enum Error {
    Sql(rusqlite::Error),
    Msg(String),
    /// La revisione di partenza è superata: contiene quella attuale.
    Conflict(i64),
}
pub type Result<T, E = Error> = std::result::Result<T, E>;

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            e if e.busy() => f.write_str(&tr!("il database è occupato da un altro programma")),
            Error::Sql(e) => write!(f, "database: {e}"),
            Error::Msg(m) => f.write_str(m),
            Error::Conflict(r) => write!(f, "conflict rev={r}"),
        }
    }
}
impl std::error::Error for Error {}
impl Error {
    /// Un altro processo sta scrivendo: riprovando può riuscire.
    pub fn busy(&self) -> bool {
        use rusqlite::ErrorCode::{DatabaseBusy, DatabaseLocked};
        matches!(self, Error::Sql(e) if matches!(e.sqlite_error_code(), Some(DatabaseBusy | DatabaseLocked)))
    }
}
impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Error::Sql(e)
    }
}
pub(crate) fn err<T>(m: impl Into<String>) -> Result<T> {
    Err(Error::Msg(m.into()))
}

pub struct Db {
    pub(crate) c: Connection,
    path: PathBuf,
}

impl Db {
    pub fn open(path: &Path) -> Result<Db> {
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir)
                .map_err(|e| Error::Msg(tr!("cartella {}: {}", dir.display(), e)))?;
        }
        let c = Connection::open(path)?;
        c.busy_timeout(std::time::Duration::from_millis(3000))?;
        c.set_prepared_statement_cache_capacity(64);
        // Il file può arrivare da altri: il suo schema non può chiamare funzioni con effetti esterni
        // e nessun comando può riscrivere le strutture interne.
        c.set_db_config(rusqlite::config::DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?;
        c.set_db_config(rusqlite::config::DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA, false)?;
        // Prima si controlla che il file sia nostro, poi lo si tocca.
        if user_version(&c)? == 0 {
            c.execute_batch("BEGIN IMMEDIATE")?;
            // Un altro processo può averlo creato mentre aspettavamo.
            if user_version(&c)? == 0 {
                let tables: i64 = c.query_row("SELECT count(*) FROM sqlite_schema", [], |r| r.get(0))?;
                if tables > 0 {
                    return err(tr!("il file è un database di un altro programma"));
                }
                c.execute_batch(include_str!("schema.sql"))?;
            }
            c.execute_batch("COMMIT")?;
        }
        // Prima versione dello schema: nessuna migrazione. Quando ne servirà una,
        // va preceduta da `backup`.
        match user_version(&c)? {
            1 => {}
            v => return err(tr!("schema {} non supportato: serve una versione più recente del planner", v)),
        }
        c.execute_batch("PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON;")?;
        // Il passaggio a WAL non aspetta gli altri processi come le scritture: si riprova.
        let mut tries = 0;
        while let Err(e) = c.query_row("PRAGMA journal_mode=WAL", [], |_| Ok(())) {
            tries += 1;
            if tries > 60 {
                return Err(e.into());
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        Ok(Db { c, path: path.to_owned() })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Cambia quando un'altra connessione scrive nel file.
    pub fn data_version(&self) -> Result<i64> {
        Ok(self.c.query_row("PRAGMA data_version", [], |r| r.get(0))?)
    }

    /// Quanto aspettare se un altro processo sta scrivendo.
    pub fn set_patience(&self, ms: u64) -> Result<()> {
        Ok(self.c.busy_timeout(std::time::Duration::from_millis(ms))?)
    }

    /// Copia completa e coerente. Un file esistente viene sostituito solo a copia riuscita.
    pub fn backup(&self, to: &Path) -> Result<()> {
        let with = |end: &str| {
            let mut p = to.as_os_str().to_owned();
            p.push(end);
            PathBuf::from(p)
        };
        // Sostituire un database aperto lo rovinerebbe.
        if to.canonicalize().is_ok_and(|t| self.path.canonicalize().is_ok_and(|p| p == t)) {
            return err(tr!("il backup non può sostituire il workspace aperto"));
        }
        if with("-wal").exists() {
            return err(tr!("quel file è un workspace in uso: scegli un altro nome"));
        }
        let tmp = with(".partial");
        let failed = |e: std::io::Error| Error::Msg(format!("backup: {e}"));
        if tmp.exists() {
            std::fs::remove_file(&tmp).map_err(failed)?;
        }
        let done = self.c.execute("VACUUM INTO ?1", [tmp.to_string_lossy()]).map_err(Error::from)
            .and_then(|_| std::fs::rename(&tmp, to).map_err(failed));
        if done.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        done
    }
}

fn user_version(c: &Connection) -> Result<i64> {
    Ok(c.query_row("PRAGMA user_version", [], |r| r.get(0))?)
}

/// Percorso usato da app e MCP quando non viene passato `--db`.
pub fn default_db_path() -> PathBuf {
    // Versione installata: l'installer crea `data` accanto ai programmi e tutto resta lì dentro. `dati` è della 0.1.0.
    let exe = std::env::current_exe().unwrap_or_default();
    if let Some(d) = ["dati", "data"].map(|d| exe.with_file_name(d)).into_iter().find(|d| d.is_dir()) {
        return d.join("planner.db");
    }
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).unwrap_or_default();
    PathBuf::from(home).join("LocalPlanner").join("planner.db")
}
