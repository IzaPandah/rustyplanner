//! Formato compatto per gli agenti ed esportazioni.
use crate::{Db, Filter, KIND, Node, Outcome, PRIO, Result, STATUS, err, quote, tr, tr_later, translate};
use serde_json::json;
use std::fmt::Write;

pub const MAX_LIMIT: usize = 200;
/// Tetto di una risposta in byte: oltre si continua con cursor.
const MAX_BYTES: usize = 32_000;
/// Negli elenchi le note più lunghe sono troncate; intere solo leggendo il nodo per id.
const LIST_NOTE: usize = 400;

/// Quanto mostrare di note e allegati.
#[derive(Clone, Copy, PartialEq)]
enum Notes {
    No,
    Short,
    Whole,
}
fn notes(on: bool, max: Notes) -> Notes {
    if on { max } else { Notes::No }
}
const MARK: [&str; 5] = ["[ ]", "[~]", "[!]", "[x]", "[-]"];

fn ids(v: &[i64]) -> String {
    v.iter().map(|i| format!("n{i}")).collect::<Vec<_>>().join(",")
}

pub fn parse_id(s: &str, prefix: char) -> Result<i64> {
    let t = s.trim();
    match t.strip_prefix([prefix.to_ascii_lowercase(), prefix.to_ascii_uppercase()]).unwrap_or(t).parse() {
        Ok(i) => Ok(i),
        Err(_) => err(tr!("id non valido: {} (esempio: {}7)", s, prefix)),
    }
}

impl Db {
    fn line(&self, n: &Node, depth: usize, notes: Notes) -> Result<String> {
        let mut o = format!("{}n{} {} {}", "  ".repeat(depth), n.id, MARK[n.shown_status()], n.title);
        if n.has_kids {
            let _ = write!(o, " {}/{}", n.done, n.total);
        }
        if n.prio > 0 {
            let _ = write!(o, " prio:{}", PRIO[n.prio]);
        }
        if let Some(d) = &n.due {
            let _ = write!(o, " due:{d}");
        }
        if !n.who.is_empty() {
            let _ = write!(o, " who:{}", n.who);
        }
        if !n.tags.is_empty() {
            let _ = write!(o, " tags:{}", n.tags);
        }
        if n.kind != KIND[0] {
            let _ = write!(o, " kind:{}", n.kind);
        }
        let deps = self.deps(n.id)?;
        if !deps.is_empty() {
            let _ = write!(o, " dep:{}", ids(&deps));
        }
        if notes != Notes::No {
            for (k, v) in [("note", self.note(n.id)?), ("files", n.files.clone())] {
                if v.is_empty() {
                } else if notes == Notes::Short && v.chars().count() > LIST_NOTE {
                    let cut: String = v.chars().take(LIST_NOTE).collect();
                    let _ = write!(o, "{}", tr!(" {}:{}(troncato, intero con read id=n{} fields=note)", k, quote(&cut), n.id));
                } else {
                    let _ = write!(o, " {k}:{}", quote(&v));
                }
            }
        }
        Ok(o)
    }

    fn head(&self, pid: i64) -> Result<String> {
        let p = self.project(pid)?;
        Ok(format!("P{} {} rev={} {}/{}", p.id, p.name, p.rev, p.done, p.total))
    }

    pub fn text_projects(&self, all: &[crate::Project]) -> String {
        if all.is_empty() {
            return tr!("nessun progetto");
        }
        let mut o: Vec<String> = all.iter().take(50)
            .map(|p| format!("P{} {} rev={} {}/{}", p.id, p.name, p.rev, p.done, p.total)).collect();
        if all.len() > 50 {
            o.push(tr!("(+{} altri)", all.len() - 50));
        }
        o.join("\n")
    }

    pub fn text_overview(&self, pid: i64) -> Result<String> {
        let mut o = self.head(pid)?;
        let mut list = |name: &str, v: Vec<Node>, max: usize| -> Result<()> {
            if !v.is_empty() {
                let _ = write!(o, "\n{name}:");
                for n in v.iter().take(max) {
                    let _ = write!(o, "\n{}", self.line(n, 0, Notes::No)?);
                }
                if v.len() > max {
                    o += &format!("\n{}", tr!("(altri: usa read o search)"));
                }
            }
            Ok(())
        };
        list("tab", self.children(pid, None)?, 30)?;
        list(&tr!("scaduti"), self.search(pid, &Filter { overdue: true, ..Default::default() }, 11, 0)?, 10)?;
        list(&tr!("bloccati"), self.search(pid, &Filter { status: Some(2), open: true, ..Default::default() }, 11, 0)?, 10)?;
        Ok(o)
    }

    pub fn text_search(&self, pid: i64, f: &Filter, limit: usize, cursor: usize) -> Result<String> {
        let limit = limit.clamp(1, MAX_LIMIT);
        let v = self.search(pid, f, limit + 1, cursor)?;
        if v.is_empty() {
            return Ok(tr!("nessun risultato"));
        }
        let mut o = vec![];
        let mut size = 0;
        for n in v.iter().take(limit) {
            o.push(self.line(n, 0, Notes::No)?);
            size += o[o.len() - 1].len();
            if size > MAX_BYTES {
                break;
            }
        }
        if v.len() > o.len() {
            o.push(tr!("(altri, cursor={})", cursor + o.len()));
        }
        Ok(o.join("\n"))
    }

    /// Sottoalbero di `id`, oppure tutto il progetto fino a `depth`.
    pub fn text_read(&self, pid: i64, id: Option<i64>, depth: usize, full: bool, limit: usize, cursor: Option<i64>) -> Result<String> {
        let limit = limit.clamp(1, MAX_LIMIT);
        let mut o = vec![self.head(pid)?];
        if let Some(id) = id {
            o.push(self.line(&self.node(id)?, 0, notes(full && cursor.is_none(), Notes::Whole))?);
        }
        let base = id.is_some() as usize;
        let (mut skipping, mut shown, mut left, mut last, mut size) = (cursor.is_some(), 0, 0, 0, 0);
        if depth > 0 {
            // Si visita l'albero dei soli id: le righe si leggono solo se vanno mostrate.
            let top = id.unwrap_or(0);
            let kids = self.kids(pid, (depth == 1).then_some(top))?;
            let below = |id: i64, d: usize| kids.get(&id).into_iter().flatten().rev().map(move |k| (d, *k));
            let mut stack: Vec<(usize, i64)> = below(top, 0).collect();
            while let Some((d, n)) = stack.pop() {
                if d + 1 < depth {
                    stack.extend(below(n, d + 1));
                }
                if skipping {
                    skipping = Some(n) != cursor;
                } else if shown < limit && size < MAX_BYTES {
                    shown += 1;
                    last = n;
                    o.push(self.line(&self.node(n)?, d + base, notes(full, Notes::Short))?);
                    size += o[o.len() - 1].len();
                } else {
                    left += 1;
                }
            }
        }
        if skipping {
            return err(tr!("cursor non più valido: ripeti read senza cursor"));
        }
        if left > 0 {
            o.push(tr!("(+{} altri, cursor=n{})", left, last));
        }
        Ok(o.join("\n"))
    }

    pub fn text_since(&self, pid: i64, rev: i64, full: bool, limit: usize, cursor: i64) -> Result<String> {
        let limit = limit.clamp(1, MAX_LIMIT);
        let v = self.since(pid, rev, cursor, limit + 1)?;
        let mut o = vec![self.head(pid)?];
        let (mut size, mut last) = (0, 0);
        for n in v.iter().take(limit) {
            if size > MAX_BYTES {
                break;
            }
            last = n.id;
            if n.deleted {
                o.push(tr!("n{} eliminato", n.id));
            } else {
                let parent = n.parent_id.map_or("root".into(), |p| format!("n{p}"));
                o.push(format!("{} parent:{parent}", self.line(n, 0, notes(full, Notes::Short))?));
            }
            size += o[o.len() - 1].len();
        }
        if v.last().is_some_and(|n| n.id != last) {
            o.push(tr!("(altri, cursor=n{})", last));
        }
        Ok(o.join("\n"))
    }

    pub fn export_markdown(&self, pid: i64) -> Result<String> {
        let p = self.project(pid)?;
        let mut o = format!("# {}\n\n", html(&p.name));
        if !p.note.is_empty() {
            let _ = write!(o, "{}\n\n", html(&p.note));
        }
        let _ = writeln!(o, "{}\n", tr!("Avanzamento: {}/{}", p.done, p.total));
        self.walk(pid, None, usize::MAX, &mut |d, n| {
            let pad = "  ".repeat(d);
            // `<` diventa testo: un titolo non può inserire HTML in chi mostra il file.
            let _ = write!(o, "{pad}- [{}] {}", if n.status == 3 { 'x' } else { ' ' }, html(&n.title));
            let mut extra = vec![];
            if !matches!(n.status, 0 | 3) {
                extra.push(translate(["", tr_later!("in corso"), tr_later!("bloccato"), "", tr_later!("annullato")][n.status]));
            }
            if n.prio > 0 {
                extra.push(tr!("priorità {}", translate(["", tr_later!("bassa"), tr_later!("media"), tr_later!("alta"), tr_later!("critica")][n.prio])));
            }
            extra.extend(n.due.as_ref().map(|d| tr!("scadenza {}", d)));
            if !n.who.is_empty() {
                extra.push(html(&n.who));
            }
            extra.extend(n.tags.split(',').filter(|t| !t.is_empty()).map(|t| format!("#{}", html(t))));
            if !extra.is_empty() {
                let _ = write!(o, " ({})", extra.join(", "));
            }
            o.push('\n');
            for l in self.note(n.id)?.lines().chain(n.files.lines()) {
                let _ = writeln!(o, "{pad}  {}  ", html(l));
            }
            Ok(())
        })?;
        Ok(o)
    }

    pub fn export_json(&self, pid: i64) -> Result<String> {
        let p = self.project(pid)?;
        let mut nodes = vec![];
        self.walk(pid, None, usize::MAX, &mut |_, n| {
            nodes.push(json!({
                "id": n.id, "parent": n.parent_id, "title": n.title, "note": self.note(n.id)?,
                "status": STATUS[n.status], "prio": PRIO[n.prio], "due": n.due, "kind": n.kind, "who": n.who,
                "tags": n.tags.split(',').filter(|t| !t.is_empty()).collect::<Vec<_>>(),
                "files": n.files.lines().collect::<Vec<_>>(), "deps": self.deps(n.id)?,
            }));
            Ok(())
        })?;
        let v = json!({"format": 1, "project": {"id": p.id, "name": p.name, "note": p.note, "rev": p.rev}, "nodes": nodes});
        Ok(serde_json::to_string_pretty(&v).expect("json"))
    }
}

fn html(s: &str) -> String {
    s.replace('<', "&lt;")
}

impl Outcome {
    pub fn text(&self) -> String {
        match self {
            Outcome::Done { rev, created, changed } => {
                let mut o = format!("ok rev={rev}");
                if !created.is_empty() {
                    let v: Vec<_> = created.iter()
                        .map(|(n, id)| n.as_ref().map_or(format!("n{id}"), |n| format!("${n}=n{id}"))).collect();
                    let _ = write!(o, " new:{}", v.join(","));
                }
                if !changed.is_empty() {
                    let _ = write!(o, " changed:{}", ids(changed));
                }
                o
            }
            Outcome::Diff(d) if d.is_empty() => tr!("dry_run: nessuna modifica"),
            Outcome::Diff(d) => {
                let mut o = format!("dry_run\n{}", d.iter().take(100).cloned().collect::<Vec<_>>().join("\n"));
                if d.len() > 100 {
                    let _ = write!(o, "\n{}", tr!("(+{} altre)", d.len() - 100));
                }
                o
            }
            Outcome::Proposal(id) => tr!("proposal={}: niente scritto, in attesa di approvazione dell'utente nel planner", id),
            Outcome::Unchanged(rev) => tr!("ok rev={} nessuna modifica", rev),
        }
    }
}
