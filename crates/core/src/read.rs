//! Letture usate da interfaccia e MCP.
use crate::{Db, Result, clean_line, err, tr};
use rusqlite::{OptionalExtension, Row, params, types::Value};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, PartialEq)]
pub struct Project {
    pub id: i64,
    pub name: String,
    pub note: String,
    pub rev: i64,
    pub total: i64,
    pub done: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    pub id: i64,
    pub project_id: i64,
    pub parent_id: Option<i64>,
    pub title: String,
    pub status: usize,
    pub prio: usize,
    pub due: Option<String>,
    pub kind: String,
    pub who: String,
    pub tags: String,
    pub files: String,
    pub total: i64,
    pub done: i64,
    pub rev: i64,
    pub deleted: bool,
    pub has_kids: bool,
    pub overdue: bool,
}

impl Node {
    /// Stato da mostrare: un gruppo segue l'avanzamento dei figli,
    /// salvo quando è bloccato o annullato.
    pub fn shown_status(&self) -> usize {
        match self.status {
            s if !self.has_kids || s == 2 || s == 4 => s,
            _ if self.total > 0 && self.done == self.total => 3,
            s if s == 3 || self.done > 0 => 1,
            s => s,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    pub id: i64,
    pub rev: i64,
    pub actor: String,
    pub at: String,
    pub op: String,
    pub undone: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Proposal {
    pub id: i64,
    pub project_id: i64,
    pub base_rev: i64,
    pub actor: String,
    pub ops: String,
    pub project: String,
    /// Revisione attuale del progetto; 0 se il progetto nasce con questa proposta.
    pub rev: i64,
}

/// Riepilogo di un progetto. Conta solo le attività finali non annullate.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Stats {
    /// Indici come `STATUS` e `PRIO`.
    pub status: [i64; 5],
    pub prio: [i64; 5],
    /// Attività aperte e scadute, gruppi compresi: come il filtro `overdue`.
    pub overdue: i64,
    /// Persone e tag già usati, in ordine.
    pub who: Vec<String>,
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Filter {
    pub q: String,
    pub status: Option<usize>,
    pub prio: Option<usize>,
    pub who: Option<String>,
    pub tag: Option<String>,
    pub due_before: Option<String>,
    /// Solo attività aperte e scadute.
    pub overdue: bool,
    /// Esclude ciò che è finito o dentro un gruppo annullato.
    pub open: bool,
}

/// Le note non sono qui: si leggono con `note`.
/// Lo stesso calcolo di `Node::shown_status`, per filtrare.
const SHOWN: &str = "(CASE WHEN n.status IN (2,4) OR NOT EXISTS(SELECT 1 FROM node k WHERE k.project_id=n.project_id AND k.parent_id=n.id AND k.deleted_rev IS NULL) THEN n.status
  WHEN n.leaf_total>0 AND n.leaf_done=n.leaf_total THEN 3 WHEN n.status=3 OR n.leaf_done>0 THEN 1 ELSE n.status END)";

/// Attività aperta: non finita e non dentro un gruppo annullato.
macro_rules! open {
    () => {
        "(n.status<3 AND (n.leaf_total=0 OR n.leaf_done<n.leaf_total) AND NOT EXISTS(
           WITH RECURSIVE up(id) AS (SELECT n.parent_id UNION ALL SELECT a.parent_id FROM node a JOIN up ON a.id=up.id)
           SELECT 1 FROM node a JOIN up ON a.id=up.id WHERE a.status=4))"
    };
}

const COLS: &str = concat!("n.id,n.project_id,n.parent_id,n.title,n.status,n.prio,n.due,n.kind,n.who,n.tags,n.files,
  n.leaf_total,n.leaf_done,n.rev,n.deleted_rev IS NOT NULL,
  EXISTS(SELECT 1 FROM node k WHERE k.project_id=n.project_id AND k.parent_id=n.id AND k.deleted_rev IS NULL),
  ifnull(n.due<date('now','localtime') AND ", open!(), ",0)");

fn node(r: &Row) -> rusqlite::Result<Node> {
    Ok(Node {
        id: r.get(0)?,
        project_id: r.get(1)?,
        parent_id: r.get(2)?,
        title: r.get(3)?,
        status: r.get::<_, i64>(4)? as usize,
        prio: r.get::<_, i64>(5)? as usize,
        due: r.get(6)?,
        kind: r.get(7)?,
        who: r.get(8)?,
        tags: r.get(9)?,
        files: r.get(10)?,
        total: r.get(11)?,
        done: r.get(12)?,
        rev: r.get(13)?,
        deleted: r.get(14)?,
        has_kids: r.get(15)?,
        overdue: r.get(16)?,
    })
}

impl Db {
    /// Ora locale, tipo 14:32.
    pub fn clock(&self) -> Result<String> {
        Ok(self.c.prepare_cached("SELECT strftime('%H:%M','now','localtime')")?.query_row([], |r| r.get(0))?)
    }

    /// Ora locale di un istante in millisecondi.
    pub fn clock_at(&self, ms: u64) -> Result<String> {
        Ok(self.c.query_row("SELECT strftime('%H:%M',?,'unixepoch','localtime')", [(ms / 1000) as i64], |r| r.get(0))?)
    }

    /// Oggi più `n` giorni.
    pub fn day_after(&self, n: i64) -> Result<String> {
        Ok(self.c.query_row("SELECT date('now','localtime',?)", [format!("{n} days")], |r| r.get(0))?)
    }

    pub fn today(&self) -> Result<String> {
        Ok(self.c.query_row("SELECT date('now','localtime')", [], |r| r.get(0))?)
    }

    /// Giorno della settimana: 0 = lunedì.
    pub fn weekday(&self, date: &str) -> Result<usize> {
        let d: i64 = self.c.query_row("SELECT (CAST(strftime('%w',?) AS INTEGER)+6)%7", [date], |r| r.get(0))?;
        Ok(d as usize)
    }

    /// Data e ora per i nomi dei file.
    pub fn stamp(&self) -> Result<String> {
        Ok(self.c.query_row("SELECT strftime('%Y-%m-%d-%H%M%S','now','localtime')", [], |r| r.get(0))?)
    }

    pub fn projects(&self) -> Result<Vec<Project>> {
        let mut s = self.c.prepare_cached(
            "SELECT p.id,p.name,p.note,p.rev,
               ifnull((SELECT sum(leaf_total) FROM node WHERE project_id=p.id AND parent_id IS NULL AND deleted_rev IS NULL),0),
               ifnull((SELECT sum(leaf_done)  FROM node WHERE project_id=p.id AND parent_id IS NULL AND deleted_rev IS NULL),0)
             FROM project p WHERE deleted_rev IS NULL ORDER BY id")?;
        let v = s.query_map([], |r| {
            Ok(Project { id: r.get(0)?, name: r.get(1)?, note: r.get(2)?, rev: r.get(3)?, total: r.get(4)?, done: r.get(5)? })
        })?;
        Ok(v.collect::<rusqlite::Result<_>>()?)
    }

    pub fn project(&self, id: i64) -> Result<Project> {
        match self.projects()?.into_iter().find(|p| p.id == id) {
            Some(p) => Ok(p),
            None => err(tr!("P{} non esiste", id)),
        }
    }

    /// Una sola lettura del progetto, poi si risale in memoria: con la ricorsione in SQL
    /// SQLite invertiva il join e rileggeva tutto per ogni nodo (19 s su 10.000 nodi).
    pub fn stats(&self, pid: i64) -> Result<Stats> {
        struct Leaf { id: i64, parent: i64, status: usize, prio: usize, late: bool }
        let mut o = Stats::default();
        let (mut who, mut tags) = (HashSet::<String>::new(), HashSet::<String>::new());
        let mut v = vec![];
        let mut s = self.c.prepare_cached(
            "SELECT id,ifnull(parent_id,0),status,prio,who,tags,
               ifnull(due<date('now','localtime') AND status<3 AND (leaf_total=0 OR leaf_done<leaf_total),0)
             FROM node WHERE project_id=? AND deleted_rev IS NULL")?;
        let mut rows = s.query([pid])?;
        while let Some(r) = rows.next()? {
            // La stringa si copia solo la prima volta che compare.
            for (set, col) in [(&mut who, 4), (&mut tags, 5)] {
                let t = r.get_ref(col)?.as_str().unwrap_or("");
                if !t.is_empty() && !set.contains(t) {
                    set.insert(t.into());
                }
            }
            v.push(Leaf { id: r.get(0)?, parent: r.get(1)?, status: r.get::<_, i64>(2)? as usize, prio: r.get::<_, i64>(3)? as usize, late: r.get(6)? });
        }
        // Per ogni gruppo: genitore, annullato. Le foglie non sono genitori di nessuno.
        let mut groups: HashMap<i64, Option<(i64, bool)>> = v.iter().map(|n| (n.parent, None)).collect();
        for n in &v {
            if let Some(g) = groups.get_mut(&n.id) {
                *g = Some((n.parent, n.status == 4));
            }
        }
        'node: for n in &v {
            let leaf = !groups.contains_key(&n.id);
            if n.status == 4 || !(leaf || n.late) {
                continue;
            }
            let mut up = n.parent;
            while let Some(&Some((next, cancelled))) = groups.get(&up) {
                if cancelled {
                    continue 'node;
                }
                up = next;
            }
            o.overdue += n.late as i64;
            if leaf {
                o.status[n.status] += 1;
                o.prio[n.prio] += 1;
            }
        }
        o.who = who.into_iter().collect();
        o.who.sort();
        o.tags = tags.iter().flat_map(|t| t.split(',')).map(String::from).collect();
        o.tags.sort();
        o.tags.dedup();
        Ok(o)
    }

    pub fn children(&self, pid: i64, parent: Option<i64>) -> Result<Vec<Node>> {
        let mut s = self.c.prepare_cached(&format!(
            "SELECT {COLS} FROM node n WHERE n.project_id=? AND n.parent_id IS ? AND n.deleted_rev IS NULL ORDER BY n.pos,n.id"))?;
        let v = s.query_map(params![pid, parent], node)?;
        Ok(v.collect::<rusqlite::Result<_>>()?)
    }

    /// Id dei figli in ordine, per genitore (0 = primo livello). Con `only` solo quelli di un genitore.
    /// Bastano l'indice `node_tree` e una sola query, anche per tutto il progetto.
    pub(crate) fn kids(&self, pid: i64, only: Option<i64>) -> Result<HashMap<i64, Vec<i64>>> {
        let one = if only.is_some() { "AND parent_id IS nullif(?2,0)" } else { "AND ?2 IS NULL" };
        let mut s = self.c.prepare_cached(&format!(
            "SELECT ifnull(parent_id,0),id FROM node INDEXED BY node_tree WHERE project_id=?1 AND deleted_rev IS NULL {one} ORDER BY parent_id,pos,id"))?;
        let mut m: HashMap<i64, Vec<i64>> = HashMap::new();
        let mut rows = s.query(params![pid, only])?;
        while let Some(r) = rows.next()? {
            m.entry(r.get(0)?).or_default().push(r.get(1)?);
        }
        Ok(m)
    }

    pub fn node(&self, id: i64) -> Result<Node> {
        let n = self.c.prepare_cached(&format!(
            "SELECT {COLS} FROM node n JOIN project p ON p.id=n.project_id
             WHERE n.id=? AND n.deleted_rev IS NULL AND p.deleted_rev IS NULL"))?
            .query_row([id], node).optional()?;
        match n {
            Some(n) => Ok(n),
            None => err(tr!("n{} non esiste", id)),
        }
    }

    pub fn note(&self, id: i64) -> Result<String> {
        Ok(self.c.prepare_cached("SELECT note FROM node WHERE id=?")?.query_row([id], |r| r.get(0))?)
    }

    /// Nodi cambiati dopo `rev`, eliminati compresi.
    pub fn since(&self, pid: i64, rev: i64, after: i64, limit: usize) -> Result<Vec<Node>> {
        let mut s = self.c.prepare_cached(&format!(
            "SELECT {COLS} FROM node n WHERE n.project_id=? AND n.rev>? AND n.id>? ORDER BY n.id LIMIT ?"))?;
        let v = s.query_map(params![pid, rev, after, limit as i64], node)?;
        Ok(v.collect::<rusqlite::Result<_>>()?)
    }

    pub fn deps(&self, id: i64) -> Result<Vec<i64>> {
        let mut s = self.c.prepare_cached(
            "SELECT d.on_id FROM dep d JOIN node n ON n.id=d.on_id WHERE d.node_id=? AND n.deleted_rev IS NULL ORDER BY 1")?;
        let v = s.query_map([id], |r| r.get(0))?;
        Ok(v.collect::<rusqlite::Result<_>>()?)
    }

    /// Titoli degli antenati, dal più alto.
    pub fn ancestors(&self, id: i64) -> Result<Vec<(i64, String)>> {
        let mut s = self.c.prepare_cached(
            "WITH RECURSIVE r(id,title,parent_id,l) AS (
               SELECT p.id,p.title,p.parent_id,1 FROM node n JOIN node p ON p.id=n.parent_id WHERE n.id=?
               UNION ALL SELECT p.id,p.title,p.parent_id,l+1 FROM r JOIN node p ON p.id=r.parent_id)
             SELECT id,title FROM r ORDER BY l DESC")?;
        let v = s.query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(v.collect::<rusqlite::Result<_>>()?)
    }

    pub fn search(&self, pid: i64, f: &Filter, limit: usize, offset: usize) -> Result<Vec<Node>> {
        let mut sql = String::from("SELECT n.id i FROM node n");
        let mut args: Vec<Value> = vec![];
        let mut key = "n.id";
        let q: String = clean_line(&f.q).chars().take(200).collect();
        let q = q.as_str();
        let by_id = q.strip_prefix('n').and_then(|x| x.parse::<i64>().ok());
        // Ogni parola diventa un prefisso tra virgolette: niente sintassi FTS dall'esterno.
        let words: Vec<String> = q
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(|w| format!("\"{w}\"*"))
            .collect();
        if !q.is_empty() && words.is_empty() {
            return Ok(vec![]);
        }
        if by_id.is_none() && !words.is_empty() {
            sql = "SELECT n.id i FROM node_fts f CROSS JOIN node n ON n.id=f.rowid WHERE f.node_fts MATCH ? AND".into();
            args.push(words.join(" ").into());
            key = "f.rowid";
        } else {
            sql += " WHERE";
        }
        // Col `+` SQLite non usa gli indici del progetto: legge già in ordine di id e si ferma al limite,
        // invece di ordinare tutte le righe trovate. Le scadenze invece seguono `node_due`.
        let by_due = f.due_before.is_some() || f.overdue;
        sql += if by_due { " n.project_id=?" } else { " +n.project_id=?" };
        sql += " AND n.deleted_rev IS NULL";
        args.push(pid.into());
        let mut add = |cond: &str, v: Value| {
            sql += cond;
            args.push(v);
        };
        if let Some(id) = by_id {
            add(" AND n.id=?", id.into());
        }
        if let Some(s) = f.status {
            // Bloccata e annullata si mostrano come sono scritte: niente calcolo sui figli.
            let shown = if matches!(s, 2 | 4) { "n.status" } else { SHOWN };
            add(&format!(" AND {shown}=?"), (s as i64).into());
        }
        if let Some(p) = f.prio {
            add(" AND n.prio=?", (p as i64).into());
        }
        if let Some(w) = &f.who {
            add(" AND n.who=? COLLATE NOCASE", w.clone().into());
        }
        if let Some(t) = &f.tag {
            add(" AND instr(','||lower(n.tags)||',', ','||lower(?)||',')>0", t.clone().into());
        }
        if let Some(d) = &f.due_before {
            add(concat!(" AND n.status<3 AND n.due IS NOT NULL AND n.due<? AND ", open!()), d.clone().into());
        }
        if f.overdue {
            sql += concat!(" AND n.status<3 AND n.due IS NOT NULL AND n.due<date('now','localtime') AND ", open!());
        }
        if f.open {
            sql += concat!(" AND ", open!());
        }
        let (inner, order) = if by_due { ("n.due,n.id", "n.due,n.id") } else { (key, "n.id") };
        // Prima si scelgono gli id, poi si leggono le colonne delle sole righe da mostrare.
        sql = format!("SELECT {COLS} FROM ({sql} ORDER BY {inner} LIMIT ? OFFSET ?) m CROSS JOIN node n ON n.id=m.i ORDER BY {order}");
        args.push((limit as i64).into());
        args.push((offset as i64).into());
        let mut s = self.c.prepare_cached(&sql)?;
        let v = s.query_map(rusqlite::params_from_iter(args), node)?;
        Ok(v.collect::<rusqlite::Result<_>>()?)
    }


    pub fn history(&self, pid: i64, limit: usize) -> Result<Vec<Change>> {
        let mut s = self.c.prepare_cached(
            "SELECT id,rev,actor,strftime('%Y-%m-%d %H:%M',at,'localtime'),op,undone FROM change WHERE project_id=? ORDER BY rev DESC LIMIT ?")?;
        let v = s.query_map(params![pid, limit as i64], |r| {
            Ok(Change { id: r.get(0)?, rev: r.get(1)?, actor: r.get(2)?, at: r.get(3)?, op: r.get(4)?, undone: r.get(5)? })
        })?;
        Ok(v.collect::<rusqlite::Result<_>>()?)
    }

    pub fn proposals(&self) -> Result<Vec<Proposal>> {
        let mut s = self.c.prepare_cached(
            "SELECT q.id,q.project_id,q.base_rev,q.actor,q.ops,p.name,p.rev FROM proposal q JOIN project p ON p.id=q.project_id
             WHERE p.deleted_rev IS NULL OR p.rev=0 ORDER BY q.id")?;
        let v = s.query_map([], |r| {
            Ok(Proposal { id: r.get(0)?, project_id: r.get(1)?, base_rev: r.get(2)?, actor: r.get(3)?, ops: r.get(4)?, project: r.get(5)?, rev: r.get(6)? })
        })?;
        Ok(v.collect::<rusqlite::Result<_>>()?)
    }

    /// Visita in ordine di lettura. `f` riceve profondità e nodo.
    pub fn walk(&self, pid: i64, parent: Option<i64>, depth: usize, f: &mut dyn FnMut(usize, Node) -> Result<()>) -> Result<()> {
        // Pila esplicita: un albero molto profondo non esaurisce lo stack.
        let mut stack: Vec<(usize, Node)> = self.children(pid, parent)?.into_iter().rev().map(|n| (0, n)).collect();
        while let Some((d, n)) = stack.pop() {
            if n.has_kids && d + 1 < depth {
                stack.extend(self.children(pid, Some(n.id))?.into_iter().rev().map(|k| (d + 1, k)));
            }
            f(d, n)?;
        }
        Ok(())
    }
}
