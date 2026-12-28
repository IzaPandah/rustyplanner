//! Tutte le scritture passano da qui: una transazione, una revisione, una riga di storia.
use crate::grammar::{self, Op, Ref};
use crate::{Db, Error, PRIO, Result, STATUS, err, quote, tr};
use rusqlite::{Connection, OptionalExtension, params, types::Value};
use serde_json::Value as J;
use std::collections::{BTreeSet, HashMap};

/// Un agente aggiunge al massimo questo numero di nodi senza approvazione.
pub const AGENT_MAX_NODES: usize = 50;
/// Limiti di una proposta: oltre, controllarla bloccherebbe finestra e database.
pub const AGENT_MAX_LINES: usize = 2000;
pub const AGENT_MAX_BYTES: usize = 2_000_000;
pub const MAX_PENDING: i64 = 100;
/// Livelli dell'albero: da mille in su la finestra si blocca.
pub const MAX_DEPTH: i64 = 100;

#[derive(Debug, PartialEq)]
pub enum Outcome {
    Done { rev: i64, created: Vec<(Option<String>, i64)>, changed: Vec<i64> },
    Diff(Vec<String>),
    Proposal(i64),
    Unchanged(i64),
}

pub struct ApplyOpts<'a> {
    pub actor: &'a str,
    /// Un agente aggiunge e basta: riaprire un'attività finita, modificare o eliminare nodi esistenti diventa una proposta.
    pub agent: bool,
    pub base_rev: Option<i64>,
    pub dry_run: bool,
}

/// Una modifica elementare: tabella, id, campo, prima, dopo.
/// Creare un nodo equivale a portare `deleted` da 1 a 0.
/// Per `dep` il campo è l'id da cui si dipende.
type Entry = (String, i64, String, J, J);

const NODE_FIELDS: [&str; 11] =
    ["title", "note", "status", "prio", "due", "kind", "who", "tags", "files", "parent_id", "pos"];
const PROJECT_FIELDS: [&str; 2] = ["name", "note"];

fn to_json(v: &Value) -> J {
    match v {
        Value::Integer(i) => (*i).into(),
        Value::Real(f) => (*f).into(),
        Value::Text(s) => s.clone().into(),
        _ => J::Null,
    }
}
fn from_json(v: &J) -> Value {
    match v {
        J::Number(n) if n.is_f64() => n.as_f64().unwrap().into(),
        J::Number(n) => n.as_i64().unwrap_or(0).into(),
        J::String(s) => s.clone().into(),
        _ => Value::Null,
    }
}

struct Writer<'a> {
    c: &'a Connection,
    pid: i64,
    rev: i64,
    log: Vec<Entry>,
    touched: BTreeSet<i64>,
    dirty: BTreeSet<i64>,
    /// È stato messo qualcosa sotto un'attività o un gruppo già finito.
    reopens: bool,
}

impl Writer<'_> {
    fn live(&self, id: i64) -> Result<()> {
        let ok = self.c
            .prepare_cached("SELECT 1 FROM node WHERE id=? AND project_id=? AND deleted_rev IS NULL")?
            .exists([id, self.pid])?;
        if ok { Ok(()) } else { err(tr!("n{} non esiste", id)) }
    }

    fn parent(&self, id: i64) -> Result<Option<i64>> {
        Ok(self.c.prepare_cached("SELECT parent_id FROM node WHERE id=?")?.query_row([id], |r| r.get(0))?)
    }

    fn get(&self, table: &str, id: i64, f: &str) -> Result<Value> {
        let allowed: &[&str] = if table == "node" { &NODE_FIELDS } else { &PROJECT_FIELDS };
        let sql = match f {
            "deleted" => format!("SELECT deleted_rev IS NOT NULL FROM {table} WHERE id=?"),
            f if allowed.contains(&f) => format!("SELECT {f} FROM {table} WHERE id=?"),
            f => return err(tr!("campo non valido nella storia: {}", f)),
        };
        Ok(self.c.prepare_cached(&sql)?.query_row([id], |r| r.get(0))?)
    }

    fn set(&mut self, table: &'static str, id: i64, f: &str, new: Value) -> Result<()> {
        let old = self.get(table, id, f)?;
        if old == new {
            return Ok(());
        }
        let node = table == "node";
        if node {
            self.touched.insert(id);
            if matches!(f, "status" | "deleted" | "parent_id") {
                self.dirty.insert(id);
                self.dirty.extend(self.parent(id)?);
            }
        }
        if f == "deleted" {
            let v = (new != Value::Integer(0)).then_some(self.rev);
            self.c.prepare_cached(&format!("UPDATE {table} SET deleted_rev=?, rev=? WHERE id=?"))?.execute(params![v, self.rev, id])?;
        } else {
            self.c.prepare_cached(&format!("UPDATE {table} SET {f}=?, rev=? WHERE id=?"))?.execute(params![new, self.rev, id])?;
        }
        if node && f == "parent_id" {
            self.dirty.extend(self.parent(id)?);
        }
        self.log.push((table.into(), id, f.into(), to_json(&old), to_json(&new)));
        Ok(())
    }

    fn set_dep(&mut self, id: i64, on: i64, want: bool) -> Result<()> {
        let have = self.c.prepare_cached("SELECT 1 FROM dep WHERE node_id=? AND on_id=?")?.exists([id, on])?;
        if have == want {
            return Ok(());
        }
        let sql = if want { "INSERT INTO dep(node_id,on_id) VALUES(?,?)" } else { "DELETE FROM dep WHERE node_id=? AND on_id=?" };
        self.c.prepare_cached(sql)?.execute([id, on])?;
        self.c.prepare_cached("UPDATE node SET rev=? WHERE id=?")?.execute([self.rev, id])?;
        self.touched.insert(id);
        self.log.push(("dep".into(), id, on.to_string(), (have as i64).into(), (want as i64).into()));
        Ok(())
    }

    fn check_dep_cycle(&self, id: i64) -> Result<()> {
        let cycle = self.c.prepare_cached(
            "WITH RECURSIVE r(x) AS (SELECT on_id FROM dep WHERE node_id=?1
             UNION SELECT d.on_id FROM dep d JOIN r ON d.node_id=r.x) SELECT 1 FROM r WHERE x=?1")?.exists([id])?;
        if !cycle {
            return Ok(());
        }
        let hidden: Option<i64> = self.c.query_row(
            "WITH RECURSIVE r(x) AS (SELECT on_id FROM dep WHERE node_id=?1
             UNION SELECT d.on_id FROM dep d JOIN r ON d.node_id=r.x)
             SELECT x FROM r JOIN node n ON n.id=x WHERE n.deleted_rev IS NOT NULL LIMIT 1", [id], |r| r.get(0)).optional()?;
        err(match hidden {
            Some(h) => tr!("n{}: dipendenza circolare, passa da n{} che è eliminato ma ripristinabile", id, h),
            None => tr!("n{}: dipendenza circolare", id),
        })
    }

    fn check_tree_cycle(&self, id: i64) -> Result<()> {
        let cycle = self.c.prepare_cached(
            "WITH RECURSIVE r(x) AS (SELECT parent_id FROM node WHERE id=?1
             UNION SELECT n.parent_id FROM node n JOIN r ON n.id=r.x) SELECT 1 FROM r WHERE x=?1")?.exists([id])?;
        if cycle { err(tr!("n{} non può stare dentro se stesso", id)) } else { Ok(()) }
    }

    /// Controlli su un nodo appena messo sotto `parent`.
    fn placed(&mut self, id: i64, parent: Option<i64>, height: i64) -> Result<()> {
        let Some(p) = parent else { return if height > MAX_DEPTH { err(tr!("troppi livelli")) } else { Ok(()) } };
        let up: i64 = self.c.prepare_cached(
            "WITH RECURSIVE r(x,d) AS (SELECT ?1,1 UNION ALL
             SELECT n.parent_id,d+1 FROM r CROSS JOIN node n ON n.id=r.x WHERE n.parent_id IS NOT NULL) SELECT max(d) FROM r")?
            .query_row([p], |r| r.get(0))?;
        if up + height > MAX_DEPTH {
            return err(tr!("n{}: troppi livelli, il massimo è {}", id, MAX_DEPTH));
        }
        self.reopens |= self.c.prepare_cached("SELECT leaf_total>0 AND leaf_done=leaf_total FROM node WHERE id=?")?
            .query_row([p], |r| r.get::<_, bool>(0))?;
        Ok(())
    }

    /// Livelli del sottoalbero, il nodo compreso.
    fn height(&self, id: i64) -> Result<i64> {
        Ok(self.c.prepare_cached(
            "WITH RECURSIVE r(x,d) AS (SELECT ?1,1 UNION ALL
             SELECT n.id,d+1 FROM r CROSS JOIN node n INDEXED BY node_tree ON n.project_id=?2 AND n.parent_id=r.x WHERE n.deleted_rev IS NULL)
             SELECT max(d) FROM r")?.query_row([id, self.pid], |r| r.get(0))?)
    }

    /// Posizione per l'inserimento all'indice `at` (da 1; None = in fondo).
    fn slot(&mut self, parent: Option<i64>, skip: i64, at: Option<usize>) -> Result<f64> {
        let pid = self.pid;
        let near = |c: &Connection| -> Result<(Option<f64>, Option<f64>)> {
            let Some(at) = at else {
                let last = c.prepare_cached(
                    "SELECT max(pos) FROM node WHERE project_id=? AND parent_id IS ? AND deleted_rev IS NULL AND id<>?")?
                    .query_row(params![pid, parent, skip], |r| r.get(0))?;
                return Ok((last, None));
            };
            let mut s = c.prepare_cached(
                "SELECT pos FROM node WHERE project_id=? AND parent_id IS ? AND deleted_rev IS NULL AND id<>?
                 ORDER BY pos,id LIMIT 2 OFFSET ?")?;
            let v: Vec<f64> = s
                .query_map(params![pid, parent, skip, at.saturating_sub(2) as i64], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            Ok(match (at, &v[..]) {
                (1, v) => (None, v.first().copied()),
                (_, []) => {
                    let last = c.prepare_cached(
                        "SELECT max(pos) FROM node WHERE project_id=? AND parent_id IS ? AND deleted_rev IS NULL AND id<>?")?
                        .query_row(params![pid, parent, skip], |r| r.get(0))?;
                    (last, None)
                }
                (_, v) => (Some(v[0]), v.get(1).copied()),
            })
        };
        let pick = |(a, b): (Option<f64>, Option<f64>)| match (a, b) {
            (None, None) => 1.0,
            (Some(a), None) => a + 1.0,
            (None, Some(b)) => b - 1.0,
            (Some(a), Some(b)) => (a + b) / 2.0,
        };
        let n = near(self.c)?;
        if let (Some(a), Some(b)) = n
            && b - a < 1e-6
        {
            // Spazio finito: si rinumerano i fratelli. Finisce nella storia, quindi si annulla.
            let ids: Vec<i64> = self.c.prepare(
                "SELECT id FROM node WHERE project_id=? AND parent_id IS ? AND deleted_rev IS NULL AND id<>? ORDER BY pos,id")?
                .query_map(params![self.pid, parent, skip], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
            let direct = self.touched.clone();
            for (i, id) in ids.iter().enumerate() {
                self.set("node", *id, "pos", ((i + 1) as f64).into())?;
            }
            self.touched = direct;
            return Ok(pick(near(self.c)?));
        }
        Ok(pick(n))
    }

    fn resolve(&self, r: &Ref, names: &HashMap<String, i64>) -> Result<Option<i64>> {
        let id = match r {
            Ref::Root => return Ok(None),
            Ref::Id(id) => *id,
            Ref::Name(n) => match names.get(n) {
                Some(id) => *id,
                None => return err(tr!("${} non definito", n)),
            },
        };
        self.live(id)?;
        Ok(Some(id))
    }

    fn run(&mut self, op: &Op, names: &mut HashMap<String, i64>, created: &mut Vec<(Option<String>, i64)>) -> Result<()> {
        // La grammatica rifiuta root dove serve un nodo.
        let node = |w: &Self, r: &Ref, n: &HashMap<String, i64>| w.resolve(r, n).map(|x| x.expect("nodo"));
        match op {
            Op::Add { parent, title, name, fields } => {
                let parent = self.resolve(parent, names)?;
                let pos = self.slot(parent, 0, None)?;
                self.c.prepare_cached("INSERT INTO node(project_id,parent_id,pos,title,rev) VALUES(?,?,?,?,?)")?
                    .execute(params![self.pid, parent, pos, title, self.rev])?;
                let id = self.c.last_insert_rowid();
                self.log.push(("node".into(), id, "deleted".into(), 1.into(), 0.into()));
                self.touched.insert(id);
                self.dirty.insert(id);
                self.dirty.extend(parent);
                self.placed(id, parent, 1)?;
                for (f, v) in fields {
                    self.set("node", id, f, v.clone())?;
                }
                if let Some(n) = name
                    && names.insert(n.clone(), id).is_some()
                {
                    return err(tr!("${} definito due volte", n));
                }
                created.push((name.clone(), id));
            }
            Op::Set { id, fields } => {
                let id = node(self, id, names)?;
                for (f, v) in fields {
                    self.set("node", id, f, v.clone())?;
                }
            }
            Op::Mv { id, parent, pos } => {
                let id = node(self, id, names)?;
                let parent = self.resolve(parent, names)?;
                let moved = self.parent(id)? != parent;
                self.set("node", id, "parent_id", parent.map_or(Value::Null, Value::Integer))?;
                self.check_tree_cycle(id)?;
                if moved {
                    let height = self.height(id)?;
                    self.placed(id, parent, height)?;
                }
                let p = self.slot(parent, id, *pos)?;
                self.set("node", id, "pos", p.into())?;
            }
            Op::Dep { id, edits } => {
                let id = node(self, id, names)?;
                for (add, on) in edits {
                    let on = node(self, on, names)?;
                    if on == id {
                        return err(tr!("n{} non può dipendere da se stesso", id));
                    }
                    self.set_dep(id, on, *add)?;
                }
                self.check_dep_cycle(id)?;
            }
            Op::Del { id } => {
                let id = node(self, id, names)?;
                let ids = self.subtree(id)?;
                for x in ids {
                    self.set("node", x, "deleted", 1.into())?;
                }
            }
        }
        Ok(())
    }

    /// `CROSS JOIN` fissa l'ordine: da solo SQLite partiva da `node` e rileggeva il progetto
    /// per ogni nodo (misurato: 6 s per un ramo da 1000 su 100.000).
    fn subtree(&self, id: i64) -> Result<Vec<i64>> {
        let mut s = self.c.prepare_cached(
            "WITH RECURSIVE r(x) AS (SELECT ?1 UNION ALL
             SELECT n.id FROM r CROSS JOIN node n INDEXED BY node_tree ON n.project_id=?2 AND n.parent_id=r.x
             WHERE n.deleted_rev IS NULL) SELECT x FROM r")?;
        let v = s.query_map([id, self.pid], |r| r.get(0))?;
        Ok(v.collect::<rusqlite::Result<_>>()?)
    }

    /// Ricalcola gli avanzamenti risalendo solo dagli elementi toccati.
    fn aggregates(&self) -> Result<()> {
        for &start in &self.dirty {
            let mut cur = Some(start);
            while let Some(id) = cur {
                let (parent, status, dead, total, done): (Option<i64>, i64, bool, i64, i64) = self.c
                    .prepare_cached("SELECT parent_id,status,deleted_rev IS NOT NULL,leaf_total,leaf_done FROM node WHERE id=?")?
                    .query_row([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?;
                let new = if dead || status == 4 {
                    (0, 0)
                } else {
                    let (n, t, d): (i64, i64, i64) = self.c.prepare_cached(
                        "SELECT count(*),ifnull(sum(leaf_total),0),ifnull(sum(leaf_done),0) FROM node
                         WHERE project_id=? AND parent_id=? AND deleted_rev IS NULL")?
                        .query_row([self.pid, id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
                    if n == 0 { (1, (status == 3) as i64) } else { (t, d) }
                };
                if new == (total, done) {
                    break;
                }
                self.c.prepare_cached("UPDATE node SET leaf_total=?,leaf_done=?,rev=? WHERE id=?")?
                    .execute([new.0, new.1, self.rev, id])?;
                cur = parent;
            }
        }
        Ok(())
    }

    fn commit(&self, actor: &str, op: &str, undoes: Option<i64>) -> Result<()> {
        self.aggregates()?;
        self.c.execute("UPDATE project SET rev=? WHERE id=?", [self.rev, self.pid])?;
        self.c.execute(
            "INSERT INTO change(project_id,rev,actor,op,inverse,undoes) VALUES(?,?,?,?,?,?)",
            params![self.pid, self.rev, actor, op, serde_json::to_string(&self.log).expect("json"), undoes],
        )?;
        Ok(())
    }

    fn title(&self, id: i64) -> Result<String> {
        Ok(self.c.prepare_cached("SELECT title FROM node WHERE id=?")?.query_row([id], |r| r.get(0))?)
    }

    fn diff(&self) -> Result<Vec<String>> {
        // Col titolo: chi approva deve capire di quale voce si parla.
        let name = |id: i64| format!("n{id} {}", quote(&self.title(id).unwrap_or_default()));
        let show = |f: &str, v: &J| match (f, v) {
            ("status", J::Number(n)) => STATUS[n.as_i64().unwrap_or(0) as usize].to_string(),
            ("prio", J::Number(n)) => PRIO[n.as_i64().unwrap_or(0) as usize].to_string(),
            ("parent_id", J::Number(n)) => name(n.as_i64().unwrap_or(0)),
            ("parent_id", _) => "root".into(),
            (_, J::Null) => "none".into(),
            (_, J::String(s)) if s.chars().count() > 80 => quote(&format!("{}…", s.chars().take(80).collect::<String>())),
            (_, J::String(s)) => quote(s),
            (_, v) => v.to_string(),
        };
        let mut out = vec![];
        for (t, id, f, a, b) in &self.log {
            let id = *id;
            out.push(match (t.as_str(), f.as_str()) {
                ("dep", on) => format!("{} dep {}{}", name(id), if *b == J::from(1) { '+' } else { '-' }, name(on.parse().unwrap_or(0))),
                (_, "deleted") if *b == J::from(0) => format!("+ {}", name(id)),
                (_, "deleted") => format!("- {}", name(id)),
                (_, "pos") => tr!("{} spostato", name(id)),
                (_, "status") if *b == J::from(4) && self.subtree(id)?.len() > 1 => {
                    tr!("{} status: {} => {} (contiene {} attività)", name(id), show(f, a), show(f, b), self.subtree(id)?.len() - 1)
                }
                (_, f) => format!("{} {}: {} => {}", name(id), f.trim_end_matches("_id"), show(f, a), show(f, b)),
            });
        }
        out.dedup();
        Ok(out)
    }
}

impl Db {
    pub(crate) fn write<T>(&mut self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        // Se qualcosa fallisce, tx viene eliminata e tutto torna com'era.
        let tx = self.c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let r = f(&tx)?;
        tx.commit()?;
        self.signal();
        Ok(r)
    }

    /// Windows segnala le scritture nel file `-wal` solo quando chi scrive chiude il
    /// database (misurato). Questo file fa accorgere subito gli altri processi.
    fn signal(&self) {
        let mut p = self.path().as_os_str().to_owned();
        p.push("-signal");
        // Un byte serve: riscrivere un file vuoto non genera notifiche.
        // Se fallisce i dati sono comunque salvi: l'altra finestra si aggiorna più tardi.
        let _ = std::fs::write(p, b"1");
    }

    pub fn create_project(&mut self, name: &str, actor: &str) -> Result<i64> {
        self.write(|c| create_in(c, name, actor))
    }

    /// Un agente propone un progetto nuovo, con le prime operazioni. Fino al sì il progetto
    /// resta nascosto: revisione 0 ed eliminato, così nessuna lettura lo mostra.
    pub fn propose_project(&mut self, name: &str, ops: &str, actor: &str) -> Result<i64> {
        self.write(|c| {
            crate::settings::may_write(c, None)?;
            let (name, ops) = (project_name(name)?, grammar::clean(ops));
            let same = c.query_row(
                "SELECT q.id FROM proposal q JOIN project p ON p.id=q.project_id WHERE p.rev=0 AND p.name=? AND q.ops=?",
                [&name, &ops], |r| r.get(0)).optional()?;
            if let Some(id) = same {
                return Ok(id);
            }
            let waiting: i64 = c.query_row("SELECT count(*) FROM project WHERE rev=0 AND deleted_rev IS NOT NULL", [], |r| r.get(0))?;
            room(waiting)?;
            c.execute("INSERT INTO project(name,deleted_rev) VALUES(?,0)", [&name])?;
            let pid = c.last_insert_rowid();
            if !ops.trim().is_empty() {
                agent_size(&ops)?;
                // Errori subito all'agente, non all'utente quando approva.
                apply_in(c, pid, &ops, &ApplyOpts { actor, agent: false, base_rev: None, dry_run: true })?;
            }
            c.execute("INSERT INTO proposal(project_id,base_rev,actor,ops) VALUES(?,0,?,?)", params![pid, actor, ops])?;
            Ok(c.last_insert_rowid())
        })
    }

    pub fn edit_project(&mut self, pid: i64, name: &str, note: &str, actor: &str) -> Result<()> {
        let (name, note) = (project_name(name)?, grammar::clean_line(note));
        if note.chars().count() > 500 {
            return err(tr!("descrizione del progetto oltre 500 caratteri"));
        }
        self.write(|c| {
            let mut w = writer(c, pid, false)?;
            w.set("project", pid, "name", name.clone().into())?;
            w.set("project", pid, "note", note.clone().into())?;
            if !w.log.is_empty() {
                w.commit(actor, &format!("project name={} note={}", quote(&name), quote(&note)), None)?;
            }
            Ok(())
        })
    }

    pub fn delete_project(&mut self, pid: i64, actor: &str) -> Result<()> {
        self.write(|c| {
            let mut w = writer(c, pid, false)?;
            w.set("project", pid, "deleted", 1.into())?;
            w.commit(actor, "project del", None)
        })
    }

    pub fn apply(&mut self, pid: i64, ops: &str, o: ApplyOpts) -> Result<Outcome> {
        if o.dry_run {
            // Niente viene scritto: la transazione si annulla e gli altri processi non vanno avvisati.
            let tx = self.c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            return apply_in(&tx, pid, ops, &o);
        }
        self.write(|c| apply_in(c, pid, ops, &o))
    }

    /// Applica una proposta con lo stato attuale del progetto e la toglie dall'elenco.
    pub fn approve(&mut self, id: i64) -> Result<Outcome> {
        // Lettura, applicazione e rimozione insieme: due approvazioni non la applicano due volte.
        self.write(|c| {
            let (pid, actor, ops): (i64, String, String) = c
                .query_row("SELECT project_id,actor,ops FROM proposal WHERE id=?", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .optional()?
                .ok_or_else(|| Error::Msg(tr!("proposta non trovata: forse è già stata approvata")))?;
            let actor = format!("{actor}, approvato");
            if pending(c, pid)? {
                c.execute("UPDATE project SET deleted_rev=NULL WHERE id=?", [pid])?;
                born(c, pid, &actor)?;
                if ops.trim().is_empty() {
                    c.execute("DELETE FROM proposal WHERE id=?", [id])?;
                    return Ok(Outcome::Unchanged(1));
                }
            }
            let out = apply_in(c, pid, &ops, &ApplyOpts { actor: &actor, agent: false, base_rev: None, dry_run: false })?;
            c.execute("DELETE FROM proposal WHERE id=?", [id])?;
            Ok(out)
        })
    }

    pub fn reject(&mut self, id: i64) -> Result<()> {
        self.write(|c| {
            let pid: Option<i64> = c.query_row("DELETE FROM proposal WHERE id=? RETURNING project_id", [id], |r| r.get(0)).optional()?;
            if let Some(pid) = pid
                && pending(c, pid)?
            {
                c.execute("DELETE FROM project WHERE id=?", [pid])?;
            }
            Ok(())
        })
    }

    /// Annulla una modifica scrivendone una nuova. Annullare un annullamento lo ripristina.
    pub fn undo_change(&mut self, change: i64, actor: &str) -> Result<i64> {
        self.write(|c| {
            let (pid, rev, inverse, undone): (i64, i64, String, bool) = c
                .query_row("SELECT project_id,rev,inverse,undone FROM change WHERE id=?", [change], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                })
                .optional()?
                .ok_or_else(|| Error::Msg(tr!("modifica non trovata")))?;
            if undone {
                return err(tr!("modifica già annullata"));
            }
            let entries: Vec<Entry> = serde_json::from_str(&inverse).map_err(|e| Error::Msg(tr!("storia illeggibile: {}", e)))?;
            let mut w = writer(c, pid, true)?;
            for (t, id, f, before, after) in entries.iter().rev() {
                if t == "dep" {
                    let on = f.parse().map_err(|_| Error::Msg(tr!("storia illeggibile")))?;
                    let have = c.prepare_cached("SELECT 1 FROM dep WHERE node_id=? AND on_id=?")?.exists([*id, on])?;
                    if J::from(have as i64) != *after {
                        return err(tr!("dipendenza di n{} cambiata dopo la rev {}: annulla prima le modifiche successive", id, rev));
                    }
                    w.set_dep(*id, on, *before == J::from(1))?;
                    continue;
                }
                let table = if t == "node" { "node" } else { "project" };
                if to_json(&w.get(table, *id, f)?) != *after {
                    let what = if t == "node" { format!("n{id}") } else { tr!("progetto") };
                    return err(tr!("{}: {} cambiato dopo la rev {}, annulla prima le modifiche successive", what, f, rev));
                }
                w.set(table, *id, f, from_json(before))?;
            }
            for &id in &w.touched {
                let broken = c.prepare_cached(
                    "SELECT 1 FROM node n LEFT JOIN node p ON p.id=n.parent_id WHERE n.id=?1 AND (
                       (n.deleted_rev IS NULL AND p.deleted_rev IS NOT NULL) OR
                       (n.deleted_rev IS NOT NULL AND EXISTS(SELECT 1 FROM node k WHERE k.parent_id=n.id AND k.project_id=n.project_id AND k.deleted_rev IS NULL)))")?
                    .exists([id])?;
                if broken {
                    return err(tr!("n{}: genitore o figli cambiati dopo la rev {}, annulla prima le modifiche successive", id, rev));
                }
                w.check_tree_cycle(id)?;
                w.check_dep_cycle(id)?;
            }
            w.commit(actor, &format!("undo rev={rev}"), Some(change))?;
            // Lungo la catena (modifica, annulla, ripeti…) valida e annullata si alternano.
            let (mut next, mut undone) = (Some(change), true);
            while let Some(x) = next {
                next = c.query_row("UPDATE change SET undone=? WHERE id=? RETURNING undoes", params![undone, x], |r| r.get(0))?;
                undone = !undone;
            }
            Ok(w.rev)
        })
    }

    /// Ctrl+Z: ultima modifica ancora valida. La creazione del progetto non è compresa.
    pub fn undo_target(&self, pid: i64) -> Result<Option<i64>> {
        Ok(self.c.prepare_cached(
            "SELECT id FROM change WHERE project_id=? AND undoes IS NULL AND undone=0 AND rev>1 ORDER BY rev DESC LIMIT 1")?
            .query_row([pid], |r| r.get(0)).optional()?)
    }

    /// Ctrl+Y: ultimo annullamento, se dopo non c'è stata una modifica nuova.
    /// Dal più recente, il primo passo la cui modifica d'origine è ancora annullata: così si
    /// ripercorre la storia al contrario anche se qualcosa è stato annullato dalla Cronologia.
    pub fn redo_target(&self, pid: i64) -> Result<Option<i64>> {
        let mut steps = self.c.prepare_cached("SELECT id,undoes FROM change WHERE project_id=? ORDER BY rev DESC")?;
        let mut up = self.c.prepare_cached("SELECT undoes,undone FROM change WHERE id=?")?;
        let mut rows = steps.query([pid])?;
        while let Some(r) = rows.next()? {
            let (id, mut next): (i64, Option<i64>) = (r.get(0)?, r.get(1)?);
            if next.is_none() {
                break; // Una modifica nuova: più indietro non si ripete nulla.
            }
            let mut undone = false;
            while let Some(x) = next {
                (next, undone) = up.query_row([x], |r| Ok((r.get(0)?, r.get(1)?)))?;
            }
            if undone {
                return Ok(Some(id));
            }
        }
        Ok(None)
    }
}

fn apply_in(c: &Connection, pid: i64, ops: &str, o: &ApplyOpts) -> Result<Outcome> {
    let ops = &grammar::clean(ops);
    let mut free = AGENT_MAX_NODES;
    if o.agent {
        free = crate::settings::may_write(c, Some(pid))?.adds;
        agent_size(ops)?;
    }
    let parsed = grammar::parse(ops).map_err(Error::Msg)?;
    let mut w = writer(c, pid, false)?;
    let old = w.rev - 1;
    if o.base_rev.is_some_and(|b| b != old) {
        return Err(Error::Conflict(old));
    }
    c.execute_batch("SAVEPOINT ops")?;
    let (mut names, mut created) = (HashMap::new(), vec![]);
    for (line, op) in &parsed {
        w.run(op, &mut names, &mut created).map_err(|e| match e {
            Error::Msg(m) => Error::Msg(format!("err L{line}: {m}")),
            e => e,
        })?;
    }
    let edits_existing = w.touched.iter().any(|id| !created.iter().any(|(_, c)| c == id));
    let needs_ok = o.agent && (edits_existing || w.reopens || w.touched.len() > free);
    if o.dry_run {
        let mut d = w.diff()?;
        if needs_ok {
            d.insert(0, tr!("(diventerà una proposta: serve l'approvazione dell'utente)"));
        }
        c.execute_batch("ROLLBACK TO ops")?;
        return Ok(Outcome::Diff(d));
    }
    if w.log.is_empty() {
        return Ok(Outcome::Unchanged(old));
    }
    if needs_ok {
        c.execute_batch("ROLLBACK TO ops")?;
        // Un agente che ripete la stessa richiesta non crea doppioni.
        let same = c.query_row(
            "SELECT id FROM proposal WHERE project_id=? AND base_rev=? AND ops=?",
            params![pid, old, ops], |r| r.get(0)).optional()?;
        if let Some(id) = same {
            return Ok(Outcome::Proposal(id));
        }
        room(c.query_row("SELECT count(*) FROM proposal WHERE project_id=?", [pid], |r| r.get(0))?)?;
        c.execute("INSERT INTO proposal(project_id,base_rev,actor,ops) VALUES(?,?,?,?)", params![pid, old, o.actor, ops])?;
        return Ok(Outcome::Proposal(c.last_insert_rowid()));
    }
    w.commit(o.actor, ops, None)?;
    let changed = w.touched.iter().copied().filter(|id| !created.iter().any(|(_, c)| c == id)).collect();
    Ok(Outcome::Done { rev: w.rev, created, changed })
}

fn create_in(c: &Connection, name: &str, actor: &str) -> Result<i64> {
    let name = project_name(name)?;
    c.execute("INSERT INTO project(name) VALUES(?)", [&name])?;
    let pid = c.last_insert_rowid();
    born(c, pid, actor)?;
    Ok(pid)
}

/// Prima riga di storia di un progetto.
fn born(c: &Connection, pid: i64, actor: &str) -> Result<()> {
    let name: String = c.query_row("SELECT name FROM project WHERE id=?", [pid], |r| r.get(0))?;
    let mut w = writer(c, pid, false)?;
    w.log.push(("project".into(), pid, "deleted".into(), 1.into(), 0.into()));
    w.commit(actor, &format!("project {}", quote(&name)), None)
}

/// Progetto proposto da un agente e non ancora approvato.
fn pending(c: &Connection, pid: i64) -> Result<bool> {
    Ok(c.query_row("SELECT rev=0 AND deleted_rev IS NOT NULL FROM project WHERE id=?", [pid], |r| r.get(0))?)
}

fn room(waiting: i64) -> Result<()> {
    if waiting >= MAX_PENDING {
        return err(tr!("ci sono già {} proposte in attesa: aspetta che l'utente decida", waiting));
    }
    Ok(())
}

fn agent_size(ops: &str) -> Result<()> {
    if ops.len() > AGENT_MAX_BYTES || ops.lines().count() > AGENT_MAX_LINES {
        return err(tr!("richiesta troppo grande: massimo {} righe e 2 MB, dividila in più parti", AGENT_MAX_LINES));
    }
    Ok(())
}

fn project_name(name: &str) -> Result<String> {
    let n = grammar::clean(name);
    let n = n.trim();
    if n.is_empty() || n.contains(char::is_control) || n.chars().count() > 200 {
        return err(tr!("nome del progetto: da 1 a 200 caratteri su una riga"));
    }
    Ok(n.into())
}

fn writer(c: &Connection, pid: i64, deleted_ok: bool) -> Result<Writer<'_>> {
    let row: Option<(i64, bool)> = c
        .query_row("SELECT rev,deleted_rev IS NOT NULL FROM project WHERE id=?", [pid], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    match row {
        Some((rev, dead)) if !dead || deleted_ok || rev == 0 => {
            Ok(Writer { c, pid, rev: rev + 1, log: vec![], touched: BTreeSet::new(), dirty: BTreeSet::new(), reopens: false })
        }
        _ => err(tr!("P{} non esiste", pid)),
    }
}
