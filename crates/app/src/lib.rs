//! Interfaccia Slint. Ogni modifica passa dalla stessa grammatica usata dagli agenti.
slint::include_modules!();

mod files;
mod keys;
pub mod markdown;
mod prefs;
mod settings;
mod theme;
mod update;
mod win;

use notify::Watcher;
use planner_core::*;
pub use prefs::Prefs;
use slint::{ComponentHandle, DataTransfer, Model, ModelRc, SharedString, Timer, TimerMode, VecModel};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

const ME: &str = "utente";
const SEARCH_LIMIT: usize = 500;
const HISTORY_LIMIT: usize = 300;
/// Attesa quando un altro processo scrive: breve, perché intanto la finestra è ferma. Poi si riprova da soli.
const PATIENCE_MS: u64 = 400;
const RETRY: Duration = Duration::from_millis(1500);
const PROPOSAL_LINES: usize = 100;
/// Dopo una richiesta la spia resta blu almeno così a lungo: una richiesta dura pochi millesimi.
const BUSY_MS: u64 = 2500;

/// Testo scritto e non ancora salvato.
#[derive(Clone)]
struct Draft {
    pid: i64,
    text: String,
    /// Cosa c'era quando si è iniziato a scrivere: se nel frattempo è cambiato, si chiede.
    base: String,
}

pub struct App {
    ui: slint::Weak<Main>,
    db: Db,
    pid: i64,
    /// Nodo di primo livello mostrato; 0 = Overview.
    tab: i64,
    open: HashSet<i64>,
    closed: HashSet<i64>,
    /// Per nodo e campo. Una bozza esce da qui solo quando è salvata, scartata o mostrata in `lost`.
    drafts: BTreeMap<(i64, &'static str), Draft>,
    /// Valori mostrati nel pannello, per riempire `Draft::base`.
    shown: BTreeMap<&'static str, String>,
    edit_base: String,
    /// Testi di voci eliminate mentre si scriveva, da mostrare appena possibile.
    lost: String,
    retry_timer: Timer,
    /// Proposta aperta nella vista Proposte: è l'unica di cui si calcolano le modifiche.
    open_prop: i64,
    who: Vec<String>,
    tags: Vec<String>,
    seen: i64,
    /// Riepilogo del progetto e a cosa corrisponde: progetto, revisione, giorno.
    stats: Stats,
    stats_of: (i64, i64, String),
    /// Proposte mostrate: id e revisione del progetto.
    proposals_of: Option<(Vec<(i64, i64, u64)>, i64)>,
    /// Operazioni mostrate della proposta aperta. I numeri delle proposte tolte tornano liberi:
    /// si approva solo se dietro quel numero c'è ancora questo testo.
    prop_ops: String,
    hasher: std::hash::RandomState,
    deleted_project: Option<i64>,
    rows: Rc<VecModel<Row>>,
    side: Rc<VecModel<Side>>,
    tabs: Rc<VecModel<Tab>>,
    _watcher: Option<notify::RecommendedWatcher>,
    search_timer: Timer,
    /// Mese mostrato nel calendario.
    month: (i32, i32),
    prefs: Prefs,
    page: settings::Page,
    opts: Rc<VecModel<Opt>>,
    /// Ricerca e categoria mostrate.
    opts_of: (String, usize),
    /// Azione che aspetta il sì nella finestra di conferma.
    pending: Option<(String, i64, String)>,
    doc: Option<files::Doc>,
    /// Spia MCP: colore, testo, spiegazione.
    mcp: (i32, String, String),
    mcp_timer: Timer,
    /// Giorno dell'ultima notifica sulle scadenze.
    notified: String,
    notify_timer: Timer,
    /// Ingrandimento dello schermo e quello applicato con lo zoom.
    scale: (f32, f32),
    /// Icona accanto all'orologio; nelle prove in memoria non c'è.
    tray: Option<Tray>,
    /// Si sta uscendo davvero, non solo nascondendo la finestra.
    quitting: bool,
    quit_timer: Timer,
    /// Progetti già aperti almeno una volta: di questi si ricorda cosa era aperto.
    known: HashSet<i64>,
    /// Ultimo giorno che conta come "in scadenza".
    soon_by: String,
    update: update::Update,
}

type Shared = Rc<RefCell<App>>;
thread_local!(static CURRENT: RefCell<Option<Shared>> = const { RefCell::new(None) });

fn s(v: impl Into<SharedString>) -> SharedString {
    v.into()
}
fn model<T: Clone + 'static>(v: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(v))
}
fn bad<T>(m: impl Into<String>) -> Result<T> {
    Err(Error::Msg(m.into()))
}

/// Cambia il modello solo se è diverso: così un elenco non perde la posizione.
fn put<T: Clone + PartialEq + 'static>(old: ModelRc<T>, new: Vec<T>, set: impl FnOnce(ModelRc<T>)) {
    if old.iter().ne(new.iter().cloned()) {
        set(model(new));
    }
}

/// Fette di un anello, una dopo l'altra.
fn slices(v: &[(&str, i64)]) -> Vec<Slice> {
    let total = v.iter().map(|x| x.1).sum::<i64>().max(1) as f32;
    let mut sum = 0;
    v.iter().map(|(name, n)| {
        let from = sum as f32 / total;
        sum += n;
        Slice { name: s(*name), count: *n as i32, from, to: sum as f32 / total }
    }).collect()
}

/// Aggiorna solo le righe cambiate, così l'elenco non perde la posizione.
fn sync<T: Clone + PartialEq + 'static>(m: &VecModel<T>, new: Vec<T>) {
    let (a, b) = (m.row_count(), new.len());
    let same = |i: usize, j: usize| m.row_data(i).as_ref() == Some(&new[j]);
    let head = (0..a.min(b)).take_while(|&i| same(i, i)).count();
    let tail = (0..a.min(b) - head).take_while(|&i| same(a - 1 - i, b - 1 - i)).count();
    let (ma, mb) = (a - head - tail, b - head - tail);
    if ma.abs_diff(mb) > 200 {
        return m.set_vec(new);
    }
    for i in 0..ma.min(mb) {
        if !same(head + i, head + i) {
            m.set_row_data(head + i, new[head + i].clone());
        }
    }
    for i in mb..ma {
        m.remove(head + ma - 1 - (i - mb));
    }
    for i in ma..mb {
        m.insert(head + i, new[head + i].clone());
    }
}

/// Formati della data: 0 gg/mm/aaaa, 1 aaaa-mm-gg, 2 mm/gg/aaaa.
pub fn date_to_ui(d: Option<&str>, f: i64) -> String {
    d.map_or(String::new(), |d| match f {
        1 => d.into(),
        2 => format!("{}/{}/{}", &d[5..7], &d[8..], &d[..4]),
        _ => format!("{}/{}/{}", &d[8..], &d[5..7], &d[..4]),
    })
}
fn date_hint(f: i64) -> String {
    match f {
        1 => tr!("aaaa-mm-gg"),
        2 => tr!("mm/gg/aaaa"),
        _ => tr!("gg/mm/aaaa"),
    }
}

/// Accetta il formato scelto, anche con - o ., e sempre aaaa-mm-gg.
pub fn date_from_ui(t: &str, f: i64) -> Result<String> {
    let t = t.trim();
    if t.is_empty() || valid_date(t) {
        return Ok(t.into());
    }
    let p: Vec<&str> = t.split(['/', '-', '.']).collect();
    if let [a, b, y] = p[..] {
        let (d, m) = if f == 2 { (b, a) } else { (a, b) };
        let iso = format!("{y:0>4}-{m:0>2}-{d:0>2}");
        if y.len() == 4 && valid_date(&iso) {
            return Ok(iso);
        }
    }
    bad(tr!("data non valida: {} ({})", t, date_hint(f)))
}

#[test]
fn dates_in_every_format() {
    for f in 0..3 {
        assert_eq!(date_from_ui(&date_to_ui(Some("2027-03-09"), f), f).unwrap(), "2027-03-09");
    }
    assert_eq!(date_from_ui("3.9.2027", 0).unwrap(), "2027-09-03");
    assert_eq!(date_from_ui("3/9/2027", 2).unwrap(), "2027-03-09");
    assert!(date_from_ui("13/13/2027", 2).is_err());
}

/// Autore scritto nella storia, nella lingua di chi legge.
fn actor(a: &str) -> String {
    match a.strip_suffix(", approvato") {
        Some(x) => tr!("{}, approvato", x),
        None if a == ME => tr!("utente"),
        None => a.into(),
    }
}

impl App {
    fn ui(&self) -> Main {
        self.ui.unwrap()
    }

    fn say(&self, text: &str, error: bool) {
        let ui = self.ui();
        ui.set_message(s(text));
        ui.set_message_error(error);
    }

    fn write(&mut self, ops: &str) -> Result<Vec<i64>> {
        self.write_in(self.pid, ops)
    }

    fn write_in(&mut self, pid: i64, ops: &str) -> Result<Vec<i64>> {
        let r = self.db.apply(pid, ops, ApplyOpts { actor: ME, agent: false, base_rev: None, dry_run: false })?;
        self.deleted_project = None;
        Ok(match r {
            Outcome::Done { created, .. } => created.into_iter().map(|c| c.1).collect(),
            _ => vec![],
        })
    }

    /// Valore salvato di un campo, scritto come lo mostra il pannello.
    fn saved(&self, n: &Node, f: &str) -> Result<String> {
        Ok(match f {
            "title" => n.title.clone(),
            "note" => self.db.note(n.id)?,
            "who" => n.who.clone(),
            "due" => date_to_ui(n.due.as_deref(), self.prefs.num("date")),
            _ => n.tags.replace(',', ", "),
        })
    }

    /// Le bozze di voci che non ci sono più passano in `lost`: il testo non sparisce con la voce.
    fn rescue(&mut self) -> Result<()> {
        for (key, d) in self.drafts.clone() {
            match self.db.node(key.0) {
                Err(Error::Msg(_)) => {
                    self.lost += &format!("{}{}", if self.lost.is_empty() { "" } else { "\n\n" }, d.text);
                    self.drafts.remove(&key);
                }
                r => drop(r?),
            }
        }
        let ui = self.ui();
        if !self.lost.is_empty() && ui.get_dialog().is_empty() {
            ui.set_dlg_mine(s(std::mem::take(&mut self.lost)));
            ui.set_dialog(s("lost"));
        }
        Ok(())
    }

    /// Salva i testi in sospeso. Quelli che non si possono salvare restano dove sono.
    fn flush(&mut self) -> Result<()> {
        let r = self.save_drafts();
        let ui = self.ui();
        ui.set_edit_id(0);
        ui.set_unsaved(!self.drafts.is_empty());
        if r.as_ref().is_err_and(|e| e.busy()) {
            self.retry_timer.start(TimerMode::SingleShot, RETRY, || with_app(|a| a.retry()));
        }
        r
    }

    fn retry(&mut self) -> Result<()> {
        if self.ui().get_edit_id() != 0 || !self.ui().get_dialog().is_empty() {
            // Si sta rinominando, o c'è una domanda aperta: si riprova dopo.
            self.retry_timer.start(TimerMode::SingleShot, RETRY, || with_app(|a| a.retry()));
            return Ok(());
        }
        self.act("flush", 0, "")
    }

    fn save_drafts(&mut self) -> Result<()> {
        self.rescue()?;
        let mut result = Ok(());
        let mut ready: Vec<((i64, &'static str), i64, String)> = vec![];
        for (key, d) in self.drafts.clone() {
            let (id, f) = key;
            let now = self.saved(&self.db.node(id)?, f)?;
            let text = if f == "note" { clean(&d.text) } else { clean_line(&d.text) };
            if text == now {
                self.drafts.remove(&key);
                continue;
            }
            if now != d.base {
                let ui = self.ui();
                if ui.get_dialog().is_empty() {
                    ui.set_dlg_id(id as i32);
                    ui.set_dlg_name(s(f));
                    ui.set_dlg_mine(s(text));
                    ui.set_dlg_other(s(now));
                    ui.set_dialog(s("conflict"));
                }
                continue;
            }
            match if f == "due" { date_from_ui(&text, self.prefs.num("date")) } else { Ok(text) } {
                Ok(v) => ready.push((key, d.pid, format!("set n{id} {f}={}", quote(&v)))),
                Err(e) => result = Err(e),
            }
        }
        // Insieme, così si annullano insieme; se non va, uno alla volta per salvare i validi.
        if ready.len() > 1 && ready.iter().all(|x| x.1 == ready[0].1) {
            let all = ready.iter().map(|x| x.2.as_str()).collect::<Vec<_>>().join("\n");
            match self.write_in(ready[0].1, &all) {
                Ok(_) => {
                    for x in ready.drain(..) {
                        self.drafts.remove(&x.0);
                    }
                }
                Err(e) if e.busy() => return Err(e),
                Err(_) => {}
            }
        }
        for (key, pid, op) in ready {
            match self.write_in(pid, &op) {
                Ok(_) => {
                    self.drafts.remove(&key);
                }
                Err(e) if e.busy() => return Err(e),
                Err(e) => result = Err(e),
            }
        }
        result
    }

    /// Prima di uscire: se resta testo non salvato si chiede, non si butta.
    fn may_close(&mut self) -> bool {
        let r = self.flush();
        let ui = self.ui();
        // Nella barra accanto all'orologio il file resta aperto: si chiede solo quando si esce davvero.
        if let Some(n) = self.doc_unsaved().filter(|_| self.quitting && ui.get_dialog().is_empty()) {
            self.confirm(tr!("Uscire senza salvare «{}»?", n), tr!("Le modifiche fatte qui al file vanno perse."), "doc-quit");
            return false;
        }
        if self.drafts.is_empty() && ui.get_dialog() != "lost" {
            return true;
        }
        if !matches!(ui.get_dialog().as_str(), "conflict" | "lost") {
            ui.set_dlg_mine(s(self.drafts.values().map(|d| d.text.as_str()).collect::<Vec<_>>().join("\n\n")));
            ui.set_dlg_other(s(r.err().map_or(String::new(), |e| e.to_string())));
            ui.set_dialog(s("close"));
        }
        false
    }

    fn select(&mut self, id: i64) {
        self.ui().set_sel(id as i32);
    }

    fn index(&self, id: i64) -> Option<usize> {
        self.rows.iter().position(|r| r.id as i64 == id)
    }

    fn filter(&self) -> Option<Filter> {
        let ui = self.ui();
        let pick = |i: i32| (i > 0).then(|| i as usize - 1);
        let f = Filter {
            q: ui.get_query().trim().into(),
            status: pick(ui.get_f_status()),
            prio: pick(ui.get_f_prio()),
            who: pick(ui.get_f_who()).and_then(|i| self.who.get(i).cloned()),
            tag: pick(ui.get_f_tag()).and_then(|i| self.tags.get(i).cloned()),
            due_before: None,
            overdue: ui.get_f_overdue(),
            open: false,
        };
        let active = !f.q.is_empty() || f.status.is_some() || f.prio.is_some() || f.who.is_some() || f.tag.is_some() || f.overdue;
        active.then_some(f)
    }

    fn clear_filters(&self) {
        let ui = self.ui();
        ui.set_query(s(""));
        ui.set_f_status(0);
        ui.set_f_prio(0);
        ui.set_f_who(0);
        ui.set_f_tag(0);
        ui.set_f_overdue(false);
    }

    fn row(&self, n: &Node, num: String, depth: usize) -> Row {
        let pct = if n.total == 0 { 0.0 } else { n.done as f32 / n.total as f32 };
        let status = n.shown_status();
        Row {
            id: n.id as i32,
            num: s(num),
            title: s(&n.title),
            path: s(""),
            depth: depth as i32,
            kind: KIND.iter().position(|k| *k == n.kind).unwrap_or(0) as i32,
            kids: n.has_kids,
            open: self.open.contains(&n.id),
            check: match status {
                3 => 1,
                _ if n.has_kids && n.done > 0 => 2,
                _ => 0,
            },
            status: status as i32,
            pct,
            prio: n.prio as i32,
            due: s(date_to_ui(n.due.as_deref(), self.prefs.num("date"))),
            overdue: n.overdue,
            soon: self.soon(n),
            who: s(&n.who),
            files: n.files.lines().count() as i32,
        }
    }

    fn soon(&self, n: &Node) -> bool {
        !n.overdue && !self.soon_by.is_empty() && n.shown_status() < 3 && n.due.as_deref().is_some_and(|d| d <= self.soon_by.as_str())
    }

    fn build_rows(&self, tops: &[Node]) -> Result<(Vec<Row>, String)> {
        let mut out = vec![];
        if let Some(f) = self.filter() {
            let mut found = self.db.search(self.pid, &f, SEARCH_LIMIT + 1, 0)?;
            let more = found.len() > SEARCH_LIMIT;
            found.truncate(SEARCH_LIMIT);
            for n in &found {
                let path: Vec<String> = self.db.ancestors(n.id)?.into_iter().map(|a| a.1).collect();
                let mut r = self.row(n, format!("n{}", n.id), 0);
                r.path = s(if path.is_empty() { tr!("primo livello") } else { path.join(" / ") });
                r.open = false;
                out.push(r);
            }
            let note = match (out.len(), more) {
                (0, _) => tr!("Nessuna attività trovata."),
                (n, true) => tr!("Primi {} risultati: restringi la ricerca.", n),
                (1, _) => tr!("1 risultato"),
                (n, _) => tr!("{} risultati", n),
            };
            return Ok((out, note));
        }
        let mut stack: Vec<(Node, String, usize)> = vec![];
        let first = |v: &[Node]| -> Vec<(Node, String, usize)> {
            v.iter().enumerate().rev().map(|(i, n)| (n.clone(), (i + 1).to_string(), 0)).collect()
        };
        match tops.iter().position(|n| n.id == self.tab) {
            Some(i) => stack.push((tops[i].clone(), (i + 1).to_string(), 0)),
            None => stack.extend(first(tops)),
        }
        let hide = self.prefs.num("done") == 3;
        while let Some((n, num, d)) = stack.pop() {
            // Quella che si sta scrivendo o è aperta nel pannello resta visibile finché non si cambia riga.
            if hide && n.shown_status() == 3 && n.id != self.ui().get_sel() as i64 {
                continue;
            }
            if n.has_kids && self.open.contains(&n.id) {
                let kids = self.db.children(self.pid, Some(n.id))?;
                stack.extend(kids.into_iter().enumerate().rev().map(|(i, k)| (k, format!("{num}.{}", i + 1), d + 1)));
            }
            out.push(self.row(&n, num, d));
        }
        Ok((out, String::new()))
    }

    /// Rilegge tutto ciò che è visibile.
    pub fn refresh(&mut self) -> Result<()> {
        let ui = self.ui();
        self.seen = self.db.data_version()?;
        self.rescue()?;
        self.soon_by = self.db.day_after(self.prefs.num("soon"))?;
        self.refresh_mcp();
        let projects = self.db.projects()?;
        if !projects.iter().any(|p| p.id == self.pid) {
            self.pid = 0;
            if let Some(p) = projects.first() {
                self.enter(p.id)?;
            }
        }
        let tops = if self.pid == 0 { vec![] } else { self.db.children(self.pid, None)? };
        if !tops.iter().any(|n| n.id == self.tab) {
            self.tab = 0;
        }

        let mut side = vec![];
        for p in &projects {
            side.push(Side { id: p.id as i32, title: s(&p.name), active: p.id == self.pid });
        }
        sync(&self.side, side);
        let mut tabs = vec![Tab { id: 0, title: s(tr!("Overview")) }];
        tabs.extend(tops.iter().filter(|n| !self.closed.contains(&n.id)).map(|n| Tab { id: n.id as i32, title: s(&n.title) }));
        sync(&self.tabs, tabs);
        ui.set_tab_id(self.tab as i32);

        let p = projects.into_iter().find(|p| p.id == self.pid);
        ui.set_project_id(self.pid as i32);
        if let Some(p) = &p {
            ui.set_project_name(s(&p.name));
            ui.set_project_note(s(&p.note));
            ui.set_done(p.done as i32);
            ui.set_total(p.total as i32);
            // Selezionare o aprire un gruppo non cambia la revisione: niente da ricontare.
            let key = (p.id, p.rev, self.db.today()?);
            if key != self.stats_of {
                self.stats = self.db.stats(p.id)?;
                self.stats_of = key;
            }
            ui.set_overdue(self.stats.overdue as i32);
        } else {
            ui.set_project_name(s(""));
            ui.set_project_note(s(""));
            self.stats = Stats::default();
            self.stats_of = Default::default();
        }
        ui.set_can_undo(self.deleted_project.is_some() || self.db.undo_target(self.pid)?.is_some());
        ui.set_can_redo(self.db.redo_target(self.pid)?.is_some());

        // Le tendine cambiano solo se cambiano i valori, tenendo la scelta fatta.
        let (who, tags) = (self.stats.who.clone(), self.stats.tags.clone());
        let list = |first: &str, v: &[String]| model(std::iter::once(s(first)).chain(v.iter().map(s)).collect::<Vec<_>>());
        if who != self.who || ui.get_who_list().row_count() == 0 {
            let cur = (ui.get_f_who() > 0).then(|| self.who.get(ui.get_f_who() as usize - 1).cloned()).flatten();
            ui.set_who_list(list(&tr!("Tutti"), &who));
            ui.set_f_who(cur.and_then(|c| who.iter().position(|x| *x == c)).map_or(0, |i| i as i32 + 1));
            self.who = who;
        }
        if tags != self.tags || ui.get_tag_list().row_count() == 0 {
            let cur = (ui.get_f_tag() > 0).then(|| self.tags.get(ui.get_f_tag() as usize - 1).cloned()).flatten();
            ui.set_tag_list(list(&tr!("Tutti"), &tags));
            ui.set_f_tag(cur.and_then(|c| tags.iter().position(|x| *x == c)).map_or(0, |i| i as i32 + 1));
            self.tags = tags;
        }

        let (rows, note) = self.build_rows(&tops)?;
        sync(&self.rows, rows);
        ui.set_list_note(s(note));
        self.refresh_detail()?;

        if ui.get_view() == "history" && self.pid != 0 {
            let v = self.db.history(self.pid, HISTORY_LIMIT)?.into_iter().map(|h| {
                let lines = h.op.lines().count();
                let first: String = h.op.lines().next().unwrap_or("").chars().take(200).collect();
                let op = if lines > 1 { tr!("{}   (+{} operazioni)", first, lines - 1) } else { first };
                Hist { id: h.id as i32, rev: s(h.rev.to_string()), at: s(format!("{}{}", date_to_ui(Some(&h.at[..10]), self.prefs.num("date")), &h.at[10..])), actor: s(actor(&h.actor)), op: s(op), undone: h.undone }
            });
            ui.set_history(model(v.collect()));
        }
        if self.pid != 0 && (ui.get_view() == "dashboard" || (ui.get_view() == "tree" && self.tab == 0)) {
            self.refresh_charts(&tops)?;
        }
        self.refresh_proposals()?;
        if self.drafts.is_empty() {
            ui.set_saved(s(self.db.clock()?));
        }
        ui.set_edit_row(self.index(ui.get_edit_id() as i64).map_or(-1, |i| i as i32));
        ui.set_fatal(s(""));
        self.refresh_settings()
    }

    fn refresh_charts(&self, tops: &[Node]) -> Result<()> {
        let ui = self.ui();
        let Stats { status: t, prio: p, .. } = self.stats;
        let names = [tr!("Completate"), tr!("In corso"), tr!("Bloccate"), tr!("Da fare")];
        put(ui.get_states(), slices(&[(&names[0], t[3]), (&names[1], t[1]), (&names[2], t[2]), (&names[3], t[0])]), |m| ui.set_states(m));
        let names = [tr!("Critica"), tr!("Alta"), tr!("Media"), tr!("Bassa"), tr!("Nessuna")];
        put(ui.get_prios(), slices(&[(&names[0], p[4]), (&names[1], p[3]), (&names[2], p[2]), (&names[3], p[1]), (&names[4], p[0])]), |m| ui.set_prios(m));
        let plans = tops.iter().map(|n| {
            let r = self.row(n, String::new(), 0);
            Plan { id: r.id, title: r.title, pct: r.pct, status: r.status }
        });
        put(ui.get_plans(), plans.collect(), |m| ui.set_plans(m));
        let f = Filter { due_before: Some("9999-12-31".into()), ..Default::default() };
        let dues = self.db.search(self.pid, &f, self.prefs.num("dues") as usize, 0)?.into_iter().map(|n| Due {
            id: n.id as i32, status: n.shown_status() as i32, date: s(date_to_ui(n.due.as_deref(), self.prefs.num("date"))), overdue: n.overdue, soon: self.soon(&n), title: s(n.title),
        });
        put(ui.get_dues(), dues.collect(), |m| ui.set_dues(m));
        Ok(())
    }

    fn refresh_proposals(&mut self) -> Result<()> {
        let list = self.db.proposals()?;
        if !list.iter().any(|p| p.id == self.open_prop) {
            self.open_prop = list.first().map_or(0, |p| p.id);
        }
        // Le modifiche si calcolano solo a vista aperta: farlo a ogni azione bloccava la finestra.
        let open = if self.ui().get_view() == "proposals" { self.open_prop } else { 0 };
        let mut key = Some((list.iter().map(|p| (p.id, p.rev, std::hash::BuildHasher::hash_one(&self.hasher, &p.ops))).collect(), open));
        if key == self.proposals_of {
            return Ok(());
        }
        let mut out = vec![];
        for p in list {
            if p.id == open {
                self.prop_ops = p.ops.clone();
            }
            let o = ApplyOpts { actor: ME, agent: false, base_rev: None, dry_run: true };
            let diff = match if p.id != open || p.ops.trim().is_empty() { Ok(Outcome::Unchanged(0)) } else { self.db.apply(p.project_id, &p.ops, o) } {
                Ok(Outcome::Diff(d)) => {
                    // Le eliminazioni stanno in cima, contate: non possono restare nascoste sotto il taglio.
                    let (del, rest): (Vec<_>, Vec<_>) = d.iter().partition(|l| l.starts_with("- "));
                    let (new, edit): (Vec<_>, Vec<_>) = rest.into_iter().partition(|l| l.starts_with("+ "));
                    let mut t = tr!("ELIMINA {} · crea {} · altre modifiche {}", del.len(), new.len(), edit.len());
                    let all = del.iter().map(|l| tr!("Elimina {}", &l[2..]))
                        .chain(new.iter().map(|l| tr!("Crea {}", &l[2..]))).chain(edit.iter().map(|l| l.to_string()));
                    for l in all.take(PROPOSAL_LINES) {
                        t += &format!("\n{l}");
                    }
                    if d.len() > PROPOSAL_LINES {
                        t += &format!("\n{}", tr!("… e altre {} righe", d.len() - PROPOSAL_LINES));
                    }
                    t
                }
                Ok(_) if p.id == open => tr!("Progetto vuoto, senza attività."),
                Ok(_) => String::new(),
                Err(e) => {
                    if e.busy() {
                        key = None;
                    }
                    tr!("Non applicabile adesso: {}", e)
                }
            };
            out.push(Prop {
                id: p.id as i32,
                title: s(if p.rev == 0 { tr!("{} propone il nuovo progetto {}", p.actor, p.project) } else { tr!("{} propone modifiche a {}", p.actor, p.project) }),
                info: s(tr!("Proposta {} sulla rev {}", p.id, p.base_rev)),
                diff: s(diff),
                stale: p.base_rev != p.rev,
                open: p.id == open,
            });
        }
        let ui = self.ui();
        if ui.get_proposals().iter().ne(out.iter().cloned()) {
            ui.set_proposals(model(out));
        }
        self.proposals_of = key;
        Ok(())
    }

    fn refresh_detail(&mut self) -> Result<()> {
        let ui = self.ui();
        let id = ui.get_sel() as i64;
        let n = match self.db.node(id) {
            Ok(n) if n.project_id == self.pid => n,
            _ => {
                ui.set_sel(0);
                ui.set_edit_id(0);
                return Ok(());
            }
        };
        self.shown.clear();
        for f in ["title", "note", "who", "due", "tags"] {
            let v = self.saved(&n, f)?;
            // Una bozza rimasta in sospeso torna nel suo campo.
            let t = s(self.drafts.get(&(id, f)).map_or(&v, |d| &d.text));
            match f {
                "title" => ui.set_d_title(t),
                "note" => ui.set_d_note(t),
                "who" => ui.set_d_who(t),
                "due" => ui.set_d_due(t),
                _ => ui.set_d_tags(t),
            }
            self.shown.insert(f, v);
        }
        ui.set_d_kind(KIND.iter().position(|k| *k == n.kind).unwrap_or(0) as i32);
        ui.set_d_status(n.status as i32);
        ui.set_d_prio(n.prio as i32);
        let mut deps = vec![];
        for d in self.db.deps(id)? {
            deps.push(Item { id: d as i32, title: s(self.db.node(d)?.title) });
        }
        ui.set_deps(model(deps));
        ui.set_files(model(n.files.lines().map(files::attachment).collect()));
        Ok(())
    }

    fn enter(&mut self, pid: i64) -> Result<()> {
        self.pid = pid;
        self.tab = 0;
        match self.prefs.num("open_at") {
            1 => self.open.clear(),
            2 => self.open = self.groups(pid)?,
            // Gli id sono unici in tutto il file: si tiene un solo insieme per tutti i progetti.
            3 if self.known.contains(&pid) => {}
            3 => self.open.extend(self.db.children(pid, None)?.iter().map(|n| n.id)),
            _ => self.open = self.db.children(pid, None)?.iter().map(|n| n.id).collect(),
        }
        self.known.insert(pid);
        self.clear_filters();
        self.select(0);
        Ok(())
    }

    /// Tutte le voci con figli.
    fn groups(&self, pid: i64) -> Result<HashSet<i64>> {
        let mut all = HashSet::new();
        self.db.walk(pid, None, usize::MAX, &mut |_, n| {
            if n.has_kids {
                all.insert(n.id);
            }
            Ok(())
        })?;
        Ok(all)
    }

    /// Apre gli antenati, toglie i filtri e seleziona.
    fn reveal(&mut self, id: i64) -> Result<()> {
        let up = self.db.ancestors(id)?;
        let top = up.first().map_or(id, |a| a.0);
        if self.tab != 0 && self.tab != top {
            self.tab = 0;
        }
        self.open.extend(up.iter().map(|a| a.0));
        self.clear_filters();
        self.select(id);
        Ok(())
    }

    /// Crea un'attività e apre subito il titolo per scriverlo.
    fn add(&mut self, parent: Option<i64>, after: Option<i64>) -> Result<()> {
        let to = parent.map_or("root".into(), |p| format!("n{p}"));
        let mut ops = format!("add {to} {} as $n kind={} prio={}", quote(&tr!("Nuova attività")), KIND[self.prefs.num("new_kind") as usize], PRIO[self.prefs.num("new_prio") as usize]);
        for f in ["who", "tags"] {
            let v = self.prefs.text(&format!("new_{f}"));
            if !v.is_empty() {
                ops += &format!(" {f}={}", quote(&v));
            }
        }
        if let Some(a) = after
            && let Some(i) = self.db.children(self.pid, parent)?.iter().position(|n| n.id == a)
        {
            ops += &format!("\nmv $n parent={to} pos={}", i + 2);
        } else if self.prefs.on("new_top") {
            ops += &format!("\nmv $n parent={to} pos=1");
        }
        let id = self.write(&ops)?[0];
        self.reveal(id)?;
        self.edit(id)
    }

    fn edit(&mut self, id: i64) -> Result<()> {
        let ui = self.ui();
        self.edit_base = self.db.node(id)?.title;
        ui.set_edit_text(s(&self.edit_base));
        ui.set_edit_id(id as i32);
        Ok(())
    }

    fn toggle(&mut self, id: i64) -> Result<()> {
        let n = self.db.node(id)?;
        let to = if n.shown_status() == 3 { "todo" } else { "done" };
        if !n.has_kids {
            self.write(&format!("set n{id} status={to}"))?;
            return Ok(());
        }
        // Su un gruppo la spunta vale per tutte le attività finali non annullate.
        let mut ops = String::new();
        self.db.walk(self.pid, Some(id), usize::MAX, &mut |_, k| {
            if !k.has_kids && k.status != 4 {
                ops += &format!("set n{} status={to}\n", k.id);
            }
            Ok(())
        })?;
        if !ops.is_empty() {
            self.write(&ops)?;
        }
        Ok(())
    }

    fn drop(&mut self, src: i64, target: i64, zone: i32) -> Result<()> {
        if src == target {
            return Ok(());
        }
        self.flush()?;
        let t = self.db.node(target)?;
        if zone == 1 || (zone == 2 && t.has_kids && self.open.contains(&target)) {
            let pos = if zone == 2 { " pos=1" } else { "" };
            self.write(&format!("mv n{src} parent=n{target}{pos}"))?;
            self.open.insert(target);
        } else {
            let sib = self.db.children(self.pid, t.parent_id)?;
            let i = sib.iter().filter(|n| n.id != src).position(|n| n.id == target).unwrap_or(0);
            let parent = t.parent_id.map_or("root".into(), |p| format!("n{p}"));
            self.write(&format!("mv n{src} parent={parent} pos={}", i + 1 + (zone == 2) as usize))?;
        }
        self.select(src);
        Ok(())
    }

    fn step(&mut self, id: i64, by: isize) {
        let n = self.rows.row_count() as isize;
        if n > 0 {
            let i = self.index(id).map_or(0, |i| (i as isize + by).clamp(0, n - 1));
            self.select(self.rows.row_data(i as usize).unwrap().id as i64);
        }
    }

    fn set_files(&mut self, id: i64, files: &[String]) -> Result<()> {
        self.write(&format!("set n{id} files={}", quote(&files.join("\n")))).map(|_| ())
    }

    fn open_db(&mut self, path: &Path) -> Result<()> {
        let db = Db::open(path)?;
        self.keep_place();
        self.db = db;
        self.db.set_patience(PATIENCE_MS)?;
        self.pid = 0;
        // Un altro file può avere gli stessi numeri di progetto e revisione.
        self.stats_of = Default::default();
        self.proposals_of = None;
        self.deleted_project = None;
        self.closed.clear();
        let place = self.start_place();
        self._watcher = watch(path);
        let ui = self.ui();
        ui.set_db_path(s(path.to_string_lossy().as_ref()));
        ui.set_mcp_json(s(mcp_json(path)));
        self.apply_lang();
        self.refresh()?;
        place
    }

    fn place_key(&self) -> String {
        self.db.path().to_string_lossy().to_lowercase()
    }
    /// Cosa si ricorda di questo workspace: progetto, gruppi aperti, progetto iniziale.
    fn place(&self) -> &serde_json::Value {
        &self.prefs.raw("places")[self.place_key()]
    }
    fn place_mut(&mut self) -> &mut serde_json::Map<String, serde_json::Value> {
        let key = self.place_key();
        if !self.prefs.raw("places").is_object() {
            self.prefs.set("places", serde_json::Map::new());
        }
        let all = self.prefs.object("places");
        let one = all.entry(key).or_insert_with(|| serde_json::Map::new().into());
        if !one.is_object() {
            *one = serde_json::Map::new().into();
        }
        one.as_object_mut().expect("appena creato")
    }
    fn keep_place(&mut self) {
        let (pid, known) = (self.pid, self.known.iter().copied().collect::<Vec<_>>());
        // Oltre, il file diventerebbe enorme: si riparte dal primo livello.
        let open: Vec<i64> = if self.open.len() > 20_000 || self.prefs.num("open_at") != 3 { vec![] } else { self.open.iter().copied().collect() };
        let known = if open.is_empty() { vec![] } else { known };
        let p = self.place_mut();
        p.insert("project".into(), pid.into());
        p.insert("open".into(), open.into());
        p.insert("known".into(), known.into());
    }
    /// Progetto da cui partire, secondo le impostazioni.
    fn start_place(&mut self) -> Result<()> {
        let p = self.place().clone();
        let ids = |k: &str| p[k].as_array().into_iter().flatten().filter_map(|x| x.as_i64()).collect::<HashSet<_>>();
        (self.open, self.known) = (ids("open"), ids("known"));
        let live = self.db.projects()?;
        let want = [p["start"].as_i64(), p["project"].as_i64()].into_iter().flatten().find(|id| live.iter().any(|x| x.id == *id));
        if let Some(id) = want {
            self.enter(id)?;
        }
        Ok(())
    }

    /// Riporta la finestra davanti, da nascosta o ridotta a icona.
    fn show(&mut self) {
        let ui = self.ui();
        let _ = ui.show();
        ui.window().set_minimized(false);
        // La finestra può essere nuova: colori e zoom vanno ridati.
        Timer::single_shot(Duration::ZERO, || with_app(|a| {
            a.restyle();
            if let Some(h) = a.ui().window().hwnd() {
                win::to_front(h);
            }
            Ok(())
        }));
    }

    /// Tutto è già salvato: esce davvero, oppure nasconde soltanto.
    fn close(&mut self) {
        self.leave();
        let ui = self.ui();
        let _ = ui.hide();
        if !self.quitting && self.tray.is_some() {
            return;
        }
        let path = self.db.path().to_owned();
        let asked: Vec<u32> = mcp_running(&path).iter().map(|m| m.pid).collect();
        asked.iter().for_each(|p| mcp_stop(&path, *p, true));
        let start = Instant::now();
        self.quit_timer.start(TimerMode::Repeated, Duration::from_millis(50), move || {
            let left = mcp_running(&path).len();
            let saving = settings::SAVING.load(Relaxed);
            if (left > 0 || saving) && start.elapsed() < Duration::from_secs(4) {
                return;
            }
            asked.iter().for_each(|p| mcp_stop(&path, *p, false));
            if left == 0 && !saving {
                with_app(|a| a.finish());
                return;
            }
            // Non si termina nulla con la forza: decide l'utente.
            with_app(|a| {
                a.quit_timer.stop();
                a.pending = Some(("quit-now".into(), 0, String::new()));
                let ui = a.ui();
                ui.set_dlg_name(s(tr!("Uscire lo stesso?")));
                ui.set_dlg_note(s(if saving { tr!("Il backup automatico non è ancora finito: uscendo adesso va perso. I progetti sono salvi.") } else { tr!("{} server MCP non si chiudono. Restano aperti finché non chiudi il programma dell'AI. I progetti sono salvi.", left) }));
                ui.set_dialog(s("confirm"));
                a.show();
                Ok(())
            });
        });
    }

    /// Salva ciò che si ritrova al prossimo avvio.
    fn leave(&mut self) {
        self.keep_place();
        let w = self.ui().window().clone_info();
        if let Some((x, y, width, height, max)) = w.filter(|_| self.ui().window().is_visible() && self.prefs.on("remember_window")) {
            let old = self.prefs.raw("window").clone();
            // A tutto schermo si tiene la misura di prima, quella a cui si torna.
            let size = if max && old.is_object() { old } else { serde_json::json!({"x": x, "y": y, "w": width, "h": height}) };
            let mut size = size.as_object().cloned().unwrap_or_default();
            size.insert("max".into(), max.into());
            self.prefs.set("window", size);
        }
        // Se non si riesce a scrivere, al prossimo avvio si parte come al solito.
        let _ = self.prefs.save();
    }

    fn apply_lang(&mut self) {
        let code = self.prefs.text("lang");
        set_lang(&code);
        // Anche il server MCP risponde in questa lingua. Se il file non si può scrivere, pazienza.
        if self.db.setting("lang").is_ok_and(|l| l.as_deref().unwrap_or("en") != code) {
            let _ = self.db.set_setting("lang", &code);
        }
        let _ = slint::select_bundled_translation(if lang() == "en" { "en" } else { "" });
        // Elenchi e testi già pronti nella lingua di prima.
        self.proposals_of = None;
        self.ui().set_who_list(model(vec![]));
        self.ui().set_tag_list(model(vec![]));
    }

    /// Porta le impostazioni sullo schermo.
    fn restyle(&mut self) {
        let ui = self.ui();
        let p = &self.prefs;
        theme::Look::chosen(p, ui.get_sys_dark()).helped(p).apply(&ui, p);
        let width = |k: &str| if p.on(&format!("col_{k}")) { p.num(&format!("w_{k}")) as f32 } else { 0.0 };
        ui.set_w_num(width("num"));
        ui.set_w_state(width("state"));
        ui.set_w_prio(width("prio"));
        ui.set_w_due(width("due"));
        ui.set_w_who(width("who"));
        let cols = p.order("cols");
        let at = |k: &str| cols.iter().position(|x| *x == k).unwrap_or(0) as i32;
        ui.set_o_state(at("state"));
        ui.set_o_prio(at("prio"));
        ui.set_o_due(at("due"));
        ui.set_o_who(at("who"));
        let limit = |hi: bool| model(cols.iter().chain(&["num"]).map(|k| { let (a, b) = Prefs::range(&format!("w_{k}")); if hi { b as f32 } else { a as f32 } }).collect());
        ui.set_w_min(limit(false));
        ui.set_w_max(limit(true));
        let (mut cards, mut bars) = (0, 0);
        let mut slots = vec![Slot::default(); 4];
        for k in p.order("charts") {
            let (shown, folded) = (p.on(&format!("show_{k}")), p.on(&format!("fold_{k}")));
            slots[CHARTS.iter().position(|x| *x == k).unwrap()] = Slot { title: s(settings::chart_name(k)), shown, folded, cards, bars };
            cards += (shown && !folded) as i32;
            bars += (shown && folded) as i32;
        }
        ui.set_chart_slots(model(slots));
        ui.set_chart_cards(cards);
        ui.set_chart_bars(bars);
        ui.set_chart_titles(model(CHARTS.map(|k| upright(&settings::chart_name(k), &p.text("font"))).to_vec()));
        ui.set_charts_below(p.on("charts_below"));
        ui.set_date_hint(s(date_hint(p.num("date"))));
        let names = tr!("Lu Ma Me Gi Ve Sa Do");
        let mut days: Vec<_> = names.split(' ').map(s).collect();
        days.rotate_right(p.num("week") as usize);
        ui.set_week_days(model(days));
        let mut t = vec![tr!("Vuoto")];
        t.extend(p.list("templates").iter().map(|t| clean_line(t["name"].as_str().unwrap_or("?"))));
        ui.set_templates(model(t.iter().map(s).collect()));
        keys::apply(&ui, p, self.page.open.starts_with("key:"));
        self.refresh_cats();
        self.rescale();
    }

    /// Lo zoom moltiplica l'ingrandimento dello schermo.
    fn rescale(&mut self) {
        let ui = self.ui();
        let w = ui.window();
        let now = w.scale_factor();
        let (mut base, applied) = self.scale;
        if applied == 0.0 {
            return;
        }
        if (now - applied).abs() > 0.001 {
            base = now;
        }
        let want = base * self.prefs.num("zoom") as f32 / 100.0;
        self.scale = (base, want);
        if (now - want).abs() > 0.001 {
            let size = w.size();
            w.dispatch_event(slint::platform::WindowEvent::ScaleFactorChanged { scale_factor: want });
            w.dispatch_event(slint::platform::WindowEvent::Resized { size: size.to_logical(want) });
        }
    }

    /// Colore e testo della spia MCP.
    fn refresh_mcp(&mut self) {
        let all = mcp_running(self.db.path());
        let now = now_ms();
        let exe = std::env::current_exe().unwrap_or_default().with_file_name("planner-mcp.exe");
        let off = self.db.ai_rules().is_ok_and(|r| r.access == Access::Off);
        let recent = |m: &McpStatus| m.busy || (m.at > 0 && now.saturating_sub(m.at) < BUSY_MS);
        let clients: Vec<String> = all.iter().map(|m| {
            let who = if m.client.is_empty() { tr!("client senza nome") } else { m.client.clone() };
            if m.calls == 0 { tr!("{}: collegato, nessuna richiesta", who) } else { tr!("{}: richieste {}, ultima alle {}", who, m.calls, self.db.clock_at(m.at).unwrap_or_default()) }
        }).collect();
        let (state, text, mut hint) = if off {
            (0, tr!("MCP spento"), tr!("Hai spento l'accesso delle AI."))
        } else if all.is_empty() && !exe.exists() && self.tray.is_some() {
            (2, tr!("MCP errore"), tr!("Manca planner-mcp.exe accanto al planner: le AI non possono collegarsi."))
        } else if all.is_empty() {
            (0, tr!("MCP spento"), tr!("Nessuna AI collegata. Il server lo avvia il client, per esempio LM Studio."))
        } else if all.iter().any(recent) {
            (3, tr!("MCP in uso"), String::new())
        } else if let Some(m) = all.iter().find(|m| !m.error.is_empty()) {
            (2, tr!("MCP errore"), tr!("Ultima richiesta fallita: {}", m.error))
        } else {
            (1, tr!("MCP attivo"), String::new())
        };
        for c in clients {
            hint += &format!("{}{c}", if hint.is_empty() { "" } else { "\n" });
        }
        if state == 3 {
            // Nessun avviso segnala che è passato del tempo: si ricontrolla una volta.
            self.mcp_timer.start(TimerMode::SingleShot, Duration::from_millis(BUSY_MS + 100), || with_app(|a| {
                a.refresh_mcp();
                a.refresh_settings()
            }));
        }
        let ui = self.ui();
        ui.set_mcp_state(state);
        ui.set_mcp_text(s(&text));
        if let Some(t) = &self.tray {
            t.set_state(s(&text));
        }
        self.mcp = (state, text, hint);
    }

    /// Una notifica al giorno, se è accesa e c'è qualcosa in scadenza.
    fn notify_due(&mut self) -> Result<()> {
        if !self.prefs.on("notify") {
            self.notify_timer.stop();
            return Ok(());
        }
        self.notify_timer.start(TimerMode::Repeated, Duration::from_secs(1800), || with_app(|a| a.notify_due()));
        let today = self.db.today()?;
        if self.notified == today {
            return Ok(());
        }
        let f = Filter { due_before: Some(self.db.day_after(1)?), ..Default::default() };
        let mut due = vec![];
        for p in self.db.projects()? {
            due.extend(self.db.search(p.id, &f, 100, 0)?);
        }
        let Some(first) = due.first() else { return Ok(()) };
        let late = due.iter().filter(|n| n.overdue).count();
        let text = format!("{}\n{}", tr!("Scadono oggi: {} · scadute: {}", due.len() - late, late), first.title);
        if win::notify("RustyPlanner", &text) {
            self.notified = today;
        }
        Ok(())
    }

    fn act(&mut self, what: &str, id: i64, text: &str) -> Result<()> {
        let ui = self.ui();
        let sel = ui.get_sel() as i64;
        // Con un dialogo aperto le scorciatoie dei menu non devono agire sotto.
        if !ui.get_dialog().is_empty() && !what.starts_with("dialog-") {
            return Ok(());
        }
        // Lo stesso con un file aperto sopra l'elenco.
        if self.doc.is_some() && ui.get_doc_open() && !["doc-", "dialog-"].iter().any(|x| what.starts_with(x)) && !matches!(what, "quit" | "save" | "restyle" | "rescale" | "flush") {
            return Ok(());
        }
        // Ctrl+S del menu arriva prima di quello del file aperto: vale per il file.
        if what == "save" && self.doc.is_some() && ui.get_doc_open() {
            return self.doc_command("doc-save", 0, "");
        }
        // Queste non toccano i testi in sospeso.
        match what {
            "draft" => {
                let (f, t) = match text {
                    "title" => ("title", ui.get_d_title()),
                    "note" => ("note", ui.get_d_note()),
                    "who" => ("who", ui.get_d_who()),
                    "due" => ("due", ui.get_d_due()),
                    _ => ("tags", ui.get_d_tags()),
                };
                if sel != 0 {
                    let base = self.shown.get(f).cloned().unwrap_or_default();
                    self.drafts.entry((sel, f)).or_insert(Draft { pid: self.pid, text: String::new(), base }).text = t.into();
                    ui.set_saved(s(""));
                }
                return Ok(());
            }
            "editing" => {
                let new = Draft { pid: self.pid, text: String::new(), base: self.edit_base.clone() };
                self.drafts.entry((ui.get_edit_id() as i64, "title")).or_insert(new).text = ui.get_edit_text().into();
                ui.set_saved(s(""));
                return Ok(());
            }
            "cancel-edit" => {
                self.drafts.remove(&(ui.get_edit_id() as i64, "title"));
                ui.set_edit_id(0);
                return self.refresh();
            }
            "discard" => {
                self.drafts.clear();
                ui.set_unsaved(false);
                self.say(&tr!("Testo non salvato scartato"), false);
                return self.refresh();
            }
            "dialog-close" => ui.set_dialog(s("")),
            "dialog-mine" | "dialog-other" => {
                ui.set_dialog(s(""));
                let key = self.drafts.keys().find(|k| k.0 == ui.get_dlg_id() as i64 && ui.get_dlg_name() == k.1).copied();
                if let Some(k) = key {
                    if what == "dialog-other" {
                        self.drafts.remove(&k);
                    } else if let Some(d) = self.drafts.get_mut(&k) {
                        d.base = ui.get_dlg_other().into();
                    }
                }
            }
            "dialog-quit" => {
                self.drafts.clear();
                ui.set_dialog(s(""));
                self.close();
                return Ok(());
            }
            "dialog-retry" => {
                ui.set_dialog(s(""));
                if self.may_close() {
                    self.close();
                }
                return Ok(());
            }
            "restyle" => {
                self.restyle();
                return self.refresh_settings();
            }
            "rescale" => {
                self.rescale();
                return Ok(());
            }
            "zoom" => {
                match id {
                    0 => self.prefs.set("zoom", 100),
                    n => self.prefs.step("zoom", n > 0),
                }
                self.prefs.save()?;
                self.rescale();
                self.say(&tr!("Zoom {}%", self.prefs.num("zoom")), false);
                return self.refresh_settings();
            }
            "opt-search" => return self.refresh_settings(),
            "select" if id == sel && ui.get_edit_id() == 0 && self.drafts.is_empty() => return Ok(()),
            "flush" if self.drafts.is_empty() => {
                ui.set_edit_id(0);
                ui.set_unsaved(false);
                return Ok(());
            }
            _ => {}
        }
        self.say(&tr!("Pronto"), false);
        let flushed = self.flush();
        let r = self.command(what, id, text, sel);
        self.refresh()?;
        if ui.get_edit_row() >= 0 {
            ui.invoke_show_row(ui.get_edit_row());
        }
        if matches!(what, "up" | "down" | "add" | "add-sub" | "add-tab" | "reveal" | "move-up" | "move-down")
            && let Some(i) = self.index(ui.get_sel() as i64)
        {
            ui.invoke_show_row(i as i32);
        }
        flushed.and(r)
    }

    fn command(&mut self, what: &str, id: i64, text: &str, sel: i64) -> Result<()> {
        let ui = self.ui();
        match what {
            "select" => self.select(id),
            "flush" => {}
            // I testi in sospeso sono appena stati scritti nel database, qui sopra.
            "save" if self.drafts.is_empty() && ui.get_dialog().is_empty() => self.say(&tr!("Tutto salvato"), false),
            "save" => {}
            "filter" => {
                if self.filter().is_some() && self.pid != 0 {
                    ui.set_view(s("tree"));
                }
            }
            "settings" => {
                self.page.cat = (id as usize).min(11);
                self.page.open.clear();
                ui.set_opt_query(s(""));
                self.view("settings");
            }
            "view" => self.view(text),
            "double" if id != 0 => match self.prefs.num("double") {
                0 => self.edit(id)?,
                1 if self.db.node(id)?.has_kids => return self.command("open-close", id, "", sel),
                2 => self.toggle(id)?,
                _ => {}
            },
            "project" => {
                if id != self.pid {
                    self.enter(id)?;
                }
                if ui.get_view() != "history" && ui.get_view() != "dashboard" {
                    ui.set_view(s("tree"));
                }
            }
            "tab" => {
                self.tab = id;
                self.closed.remove(&id);
                self.open.insert(id);
                self.clear_filters();
                ui.set_view(s("tree"));
            }
            "close-tab" => {
                self.closed.insert(id);
                if self.tab == id {
                    self.tab = 0;
                }
            }
            "clear-filters" => self.clear_filters(),
            "add-tab" => {
                self.tab = 0;
                self.add(None, None)?;
            }
            "add" if self.pid == 0 => return bad(tr!("crea prima un progetto")),
            "add" => {
                ui.set_view(s("tree"));
                match self.db.node(sel) {
                    Ok(n) if n.id != self.tab => self.add(n.parent_id, Some(n.id))?,
                    _ => self.add((self.tab != 0).then_some(self.tab), None)?,
                }
            }
            "add-sub" if id != 0 => self.add(Some(id), None)?,
            "rename" if id != 0 => self.edit(id)?,
            "delete" if id != 0 && text != "yes" && self.prefs.on("confirm_delete") => {
                let n = self.db.node(id)?;
                self.pending = Some(("delete".into(), id, "yes".into()));
                ui.set_dlg_name(s(tr!("Eliminare «{}»?", n.title)));
                ui.set_dlg_note(s(if n.has_kids { tr!("Con tutto ciò che contiene. Si può annullare.") } else { tr!("Si può annullare.") }));
                ui.set_dialog(s("confirm"));
            }
            "delete" if id != 0 => {
                let next = self.index(id).and_then(|i| {
                    let d = self.rows.row_data(i)?.depth;
                    let below = (i + 1..self.rows.row_count()).filter_map(|j| self.rows.row_data(j)).find(|r| r.depth <= d);
                    below.or_else(|| self.rows.row_data(i.checked_sub(1)?)).map(|r| r.id as i64)
                });
                let title = self.db.node(id)?.title;
                self.write(&format!("del n{id}"))?;
                self.select(next.unwrap_or(0));
                self.say(&tr!("Eliminata «{}». Ctrl+Z per annullare.", title), false);
            }
            "toggle" if id != 0 => self.toggle(id)?,
            "status" if id != 0 => {
                self.write(&format!("set n{id} status={text}"))?;
            }
            "combo" if sel != 0 => {
                let v = match text {
                    "kind" => KIND[id as usize],
                    "status" => STATUS[id as usize],
                    _ => PRIO[id as usize],
                };
                self.write(&format!("set n{sel} {text}={v}"))?;
            }
            "undo" => {
                let target = self.deleted_project.unwrap_or(self.pid);
                if let Some(c) = self.db.undo_target(target)? {
                    self.db.undo_change(c, ME)?;
                    if self.deleted_project.take().is_some() {
                        self.enter(target)?;
                    }
                    self.say(&tr!("Modifica annullata"), false);
                }
            }
            "redo" => {
                if let Some(c) = self.db.redo_target(self.pid)? {
                    self.db.undo_change(c, ME)?;
                    self.say(&tr!("Modifica ripetuta"), false);
                }
            }
            "undo-change" => {
                let rev = self.db.undo_change(id, ME)?;
                self.say(&tr!("Annullata con la rev {}", rev), false);
            }
            "prop-open" => self.open_prop = id,
            "approve" => {
                let Some(p) = self.db.proposals()?.into_iter().find(|p| p.id == id && id == self.open_prop && p.ops == self.prop_ops) else {
                    self.proposals_of = None;
                    return bad(tr!("la proposta è cambiata: rileggila prima di approvare"));
                };
                let born = (p.rev == 0).then_some(p.project_id);
                let o = self.db.approve(id)?;
                if let Some(pid) = born {
                    self.enter(pid)?;
                }
                self.say(&tr!("Proposta applicata: {}", o.text()), false);
            }
            "reject" => {
                self.db.reject(id)?;
                self.say(&tr!("Proposta rifiutata"), false);
            }
            "up" => self.step(id, -1),
            "down" => self.step(id, 1),
            "left" if id != 0 => {
                if !self.open.remove(&id) || !self.db.node(id)?.has_kids {
                    if let Some(p) = self.db.node(id)?.parent_id.filter(|p| self.index(*p).is_some()) {
                        self.select(p);
                    }
                }
            }
            "right" if id != 0 && self.db.node(id)?.has_kids => {
                if !self.open.insert(id) {
                    self.step(id, 1);
                }
            }
            "open-close" => {
                if self.filter().is_some() {
                    self.reveal(id)?;
                    self.open.insert(id);
                } else if !self.open.remove(&id) {
                    self.open.insert(id);
                }
            }
            "expand-all" if self.pid != 0 => {
                self.open.extend(self.groups(self.pid)?);
            }
            "collapse-all" => self.open.clear(),
            "move-up" | "move-down" if id != 0 && self.filter().is_none() => {
                let n = self.db.node(id)?;
                let sib = self.db.children(self.pid, n.parent_id)?;
                let i = sib.iter().position(|x| x.id == id).unwrap_or(0);
                let to = if what == "move-up" { i } else { i + 2 };
                if to >= 1 && to <= sib.len() {
                    let parent = n.parent_id.map_or("root".into(), |p| format!("n{p}"));
                    self.write(&format!("mv n{id} parent={parent} pos={to}"))?;
                }
            }
            "reveal" if id != 0 => {
                self.reveal(id)?;
                ui.set_view(s("tree"));
            }
            "cal" if sel != 0 => {
                let due = self.db.node(sel)?.due;
                let shown = due.clone().unwrap_or(self.db.today()?);
                if id == 0 {
                    self.month = (shown[..4].parse().unwrap_or(2026), shown[5..7].parse().unwrap_or(1));
                }
                let m = self.month.0 * 12 + self.month.1 - 1 + id as i32;
                self.month = (m.div_euclid(12), m.rem_euclid(12) + 1);
                let (y, m) = self.month;
                let month = format!("{y:04}-{m:02}");
                let mut days = vec![0; (self.db.weekday(&format!("{month}-01"))? + self.prefs.num("week") as usize) % 7];
                days.extend((1..=31).filter(|d| valid_date(&format!("{month}-{d:02}"))));
                let names = [tr!("Gennaio"), tr!("Febbraio"), tr!("Marzo"), tr!("Aprile"), tr!("Maggio"), tr!("Giugno"), tr!("Luglio"), tr!("Agosto"), tr!("Settembre"), tr!("Ottobre"), tr!("Novembre"), tr!("Dicembre")];
                ui.set_cal_title(s(format!("{} {y}", names[m as usize - 1])));
                ui.set_cal_day(due.filter(|d| d.starts_with(&month)).map_or(0, |d| d[8..].parse().unwrap_or(0)));
                ui.set_cal_days(model(days));
            }
            "cal-pick" | "cal-today" | "cal-none" if sel != 0 => {
                let due = match what {
                    "cal-pick" => format!("{:04}-{:02}-{id:02}", self.month.0, self.month.1),
                    "cal-today" => self.db.today()?,
                    _ => "none".into(),
                };
                self.write(&format!("set n{sel} due={due}"))?;
            }
            "dep-add" if sel != 0 => {
                let q = ui.get_d_dep().trim().to_string();
                if q.is_empty() {
                    return Ok(());
                }
                let mut found = self.db.search(self.pid, &Filter { q: q.clone(), ..Default::default() }, 20, 0)?;
                if found.len() > 1 && found.iter().filter(|n| n.title.eq_ignore_ascii_case(&q)).count() == 1 {
                    found.retain(|n| n.title.eq_ignore_ascii_case(&q));
                }
                match &found[..] {
                    [one] => self.write(&format!("dep n{sel} +n{}", one.id))?,
                    [] => return bad(tr!("nessuna attività trovata per «{}»", q)),
                    _ => return bad(tr!("«{}» trova più attività: usa l'ID, tipo n7", q)),
                };
                ui.set_d_dep(s(""));
            }
            "dep-del" if sel != 0 => {
                self.write(&format!("dep n{sel} -n{id}"))?;
            }
            "file-add" => {
                // Dal database, non dallo schermo: intanto la selezione può essere cambiata.
                let mut f: Vec<String> = self.db.node(id)?.files.lines().map(String::from).collect();
                for new in text.lines() {
                    if !f.iter().any(|x| x == new) {
                        f.push(new.into());
                    }
                }
                self.set_files(id, &f)?;
            }
            "file-del" if sel != 0 => {
                let mut f: Vec<String> = ui.get_files().iter().map(|a| a.path.into()).collect();
                if (id as usize) < f.len() {
                    f.remove(id as usize);
                }
                self.set_files(sel, &f)?;
            }
            "file-open" => self.open_attachment(id as usize)?,
            "file-show" => {
                // Mostra il file nella cartella e non lo apre: il percorso può averlo scritto un agente.
                let f = ui.get_files().row_data(id as usize).unwrap_or_default().path.replace('/', "\\");
                if !Path::new(&f).exists() {
                    return bad(tr!("file non trovato: {}", f));
                }
                #[cfg(windows)]
                {
                    use std::os::windows::process::CommandExt;
                    std::process::Command::new("explorer.exe").raw_arg(format!("/select,\"{f}\"")).spawn()
                        .map_err(|e| Error::Msg(tr!("Esplora file: {}", e)))?;
                }
            }
            "dialog-ok" => {
                let (name, note) = (clean_line(&ui.get_dlg_name()), clean_line(&ui.get_dlg_note()));
                match ui.get_dialog().as_str() {
                    "confirm" => {
                        ui.set_dialog(s(""));
                        let Some((what, id, text)) = self.pending.take() else { return Ok(()) };
                        match what.as_str() {
                            "delete" => self.command(&what, id, &text, sel)?,
                            "quit" if self.may_close() => self.close(),
                            "quit" => {}
                            "quit-now" => self.finish()?,
                            "outside" | "link" => self.doc_command(&what, id, &text)?,
                            w if w.starts_with("doc-") => self.doc_command(w, id, &text)?,
                            _ => self.settings_command(&what, id, &text)?,
                        }
                        return Ok(());
                    }
                    "new" => {
                        let pid = self.db.create_project(&name, ME)?;
                        if !note.trim().is_empty() {
                            self.db.edit_project(pid, &name, note.trim(), ME)?;
                        }
                        let t = ui.get_dlg_template() as usize;
                        if t > 0 {
                            let ops = self.prefs.list("templates").get(t - 1).and_then(|t| t["ops"].as_str().map(String::from)).unwrap_or_default();
                            self.write_in(pid, &ops)?;
                        }
                        self.deleted_project = None;
                        self.enter(pid)?;
                        ui.set_view(s("tree"));
                    }
                    "edit" => self.db.edit_project(self.pid, &name, note.trim(), ME)?,
                    "delete" => {
                        self.db.delete_project(self.pid, ME)?;
                        self.deleted_project = Some(self.pid);
                        self.say(&tr!("Progetto eliminato. «Annulla» nella barra lo ripristina."), false);
                    }
                    _ => {}
                }
                ui.set_dialog(s(""));
            }
            w if w.starts_with("doc-") => self.doc_command(w, id, text)?,
            "col-size" | "col-move" | "chart-fold" => {
                match what {
                    "col-size" => self.prefs.set(&format!("w_{text}"), id),
                    "col-move" => self.prefs.place("cols", text, id as usize),
                    _ => {
                        let k = format!("fold_{}", CHARTS[id as usize % 4]);
                        let on = !self.prefs.on(&k);
                        self.prefs.set(&k, on);
                    }
                }
                self.prefs.save()?;
                self.restyle();
            }
            "copied" => self.say(&tr!("Configurazione copiata negli appunti"), false),
            "open" if !self.drafts.is_empty() => return bad(tr!("c'è del testo non salvato: salvalo o scartalo prima di cambiare workspace")),
            "open" => {
                self.open_db(Path::new(text))?;
                self.apply_lang();
                remember(Path::new(text));
            }
            "backup" => {
                self.db.backup(Path::new(text))?;
                self.say(&tr!("Backup creato: {}", text), false);
            }
            "export-md" | "export-json" => {
                let data = if what == "export-md" { self.db.export_markdown(self.pid)? } else { self.db.export_json(self.pid)? };
                std::fs::write(text, data).map_err(|e| Error::Msg(tr!("esportazione: {}", e)))?;
                self.say(&tr!("Esportato: {}", text), false);
            }
            w if w.starts_with("update-") => self.update_command(w)?,
            "quit" => {
                self.quitting = true;
                self.update.launch = None;
                if self.may_close() {
                    let names: Vec<String> = mcp_running(self.db.path()).into_iter().map(|m| if m.client.is_empty() { tr!("client senza nome") } else { m.client }).collect();
                    let mut text = tr!("Le modifiche sono salvate.");
                    if !names.is_empty() {
                        text += &format!(" {}", tr!("Si chiude anche il collegamento con le AI: {}.", names.join(", ")));
                    }
                    self.pending = Some(("quit".into(), 0, String::new()));
                    ui.set_dlg_name(s(tr!("Chiudere il planner?")));
                    ui.set_dlg_note(s(text));
                    ui.set_dialog(s("confirm"));
                }
            }
            "theme-in" | "theme-out" | "prefs-in" | "prefs-out" | "backup-dir" => self.settings_command(what, 0, text)?,
            _ => {}
        }
        Ok(())
    }

    fn view(&mut self, to: &str) {
        let ui = self.ui();
        let now = ui.get_view();
        let to = if to == "back" { if self.page.back.is_empty() { "tree".into() } else { self.page.back.clone() } } else { to.to_string() };
        if to == "settings" && now != "settings" {
            self.page.back = now.into();
            self.opts_of.1 = usize::MAX;
        }
        if to != "settings" {
            self.page.open.clear();
            self.restyle();
        }
        ui.set_view(s(to));
    }

    /// Un altro processo può aver scritto: si rilegge solo se è vero.
    pub fn external_change(&mut self) -> Result<bool> {
        if self.db.data_version()? == self.seen {
            // Può essere cambiato solo lo stato di un server MCP.
            let before = self.mcp.clone();
            self.refresh_mcp();
            if before != self.mcp {
                self.refresh_settings()?;
            }
            return Ok(false);
        }
        self.refresh()?;
        // Se sono arrivate righe sopra quella che si sta rinominando, la si tiene in vista.
        let ui = self.ui();
        if ui.get_edit_row() >= 0 {
            ui.invoke_show_row(ui.get_edit_row());
        }
        Ok(true)
    }
}

/// Come in `charts.slint`.
const CHARTS: [&str; 4] = ["states", "plans", "prios", "dues"];

/// Titolo in verticale, dal basso verso l'alto, da colorare.
fn upright(text: &str, font: &str) -> slint::Image {
    let xml = |t: &str| t.replace('&', "&amp;").replace('<', "&lt;").replace('\'', "&apos;");
    let svg = format!("<svg xmlns='http://www.w3.org/2000/svg' width='24' height='170' viewBox='0 0 24 170'><text transform='translate(17 2) rotate(-90)' text-anchor='end' font-family='{}' font-size='13' font-weight='600'>{}</text></svg>", xml(font), xml(text));
    slint::Image::load_from_svg_data(svg.as_bytes()).unwrap_or_default()
}

fn mcp_json(db: &Path) -> String {
    let exe = std::env::current_exe().unwrap_or_default().with_file_name("planner-mcp.exe");
    let p = |p: &Path| p.to_string_lossy().replace('\\', "/");
    let v = serde_json::json!({"mcpServers": {"planner": {"command": p(&exe), "args": ["--db", p(db)]}}});
    serde_json::to_string_pretty(&v).expect("json")
}

/// Accanto al workspace predefinito. Se c'è solo il file col nome della 0.1.0, si continua con quello.
fn beside(name: &str, old: &str) -> PathBuf {
    let (new, old) = (default_db_path().with_file_name(name), default_db_path().with_file_name(old));
    if !new.exists() && old.exists() { old } else { new }
}
fn last_file() -> PathBuf {
    beside("last-workspace.txt", "ultimo-workspace.txt")
}
fn remember(p: &Path) {
    // Se non si riesce a scrivere, al prossimo avvio si apre il workspace predefinito.
    let _ = std::fs::write(last_file(), p.to_string_lossy().as_bytes());
}

/// Notifiche del sistema operativo sulla cartella del database, raggruppate in 200 ms.
fn watch(path: &Path) -> Option<notify::RecommendedWatcher> {
    use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
    let name = path.file_name()?.to_string_lossy().into_owned();
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new(".")).to_owned();
    let pending = Arc::new(AtomicBool::new(false));
    let mut w = notify::recommended_watcher(move |e: notify::Result<notify::Event>| {
        let ours = e.is_ok_and(|e| e.paths.iter().any(|p| p.file_name().is_some_and(|f| f.to_string_lossy().starts_with(&name))));
        if ours && !pending.swap(true, Ordering::AcqRel) {
            let p = pending.clone();
            let sent = slint::invoke_from_event_loop(move || {
                Timer::single_shot(Duration::from_millis(200), move || {
                    p.store(false, Ordering::Release);
                    with_app(|a| a.external_change().map(|_| ()));
                });
            });
            if sent.is_err() {
                pending.store(false, Ordering::Release);
            }
        }
    }).ok()?;
    w.watch(&dir, notify::RecursiveMode::NonRecursive).ok()?;
    Some(w)
}

fn safe_name(name: &str) -> String {
    name.chars().map(|c| if c.is_alphanumeric() || " -_".contains(c) { c } else { '_' }).collect()
}

/// Quello che serve della finestra vera; nelle prove in memoria non c'è.
trait Real {
    fn hwnd(&self) -> Option<isize>;
    fn clone_info(&self) -> Option<(i32, i32, u32, u32, bool)>;
}
impl Real for slint::Window {
    fn hwnd(&self) -> Option<isize> {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        match self.window_handle().window_handle().ok()?.as_raw() {
            RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
            _ => None,
        }
    }
    fn clone_info(&self) -> Option<(i32, i32, u32, u32, bool)> {
        self.hwnd()?;
        let (p, z) = (self.position(), self.size());
        // Ridotta a icona Windows la sposta fuori dallo schermo: quel posto non si ricorda.
        (!self.is_minimized() && z.width > 0).then_some((p.x, p.y, z.width, z.height, self.is_maximized()))
    }
}

/// Finestre di Windows per scegliere un file. Si aprono a parte: intanto il planner resta aggiornato.
fn ask_file(what: String) {
    let mut ask = None;
    with_app(|a| {
        if !a.ui().get_dialog().is_empty() {
            return Ok(());
        }
        a.act("flush", 0, "")?;
        let mut d = rfd::AsyncFileDialog::new().set_parent(&a.ui().window().window_handle());
        d = match what.as_str() {
            "file-add" => d.set_title(tr!("Allega file")),
            "open" => d.add_filter("Workspace", &["db"]),
            "theme-in" | "prefs-in" => d.add_filter("JSON", &["json"]),
            "theme-out" => d.set_file_name(format!("{}.json", safe_name(&a.theme_name()))).add_filter("JSON", &["json"]),
            "prefs-out" => d.set_file_name(format!("{}.json", tr!("planner-impostazioni"))).add_filter("JSON", &["json"]),
            "backup-dir" => d.set_title(tr!("Cartella dei backup")),
            "backup" => d.set_directory(Some(a.backup_dir()).filter(|x| x.is_dir()).unwrap_or(a.db.path().with_file_name(""))).set_file_name(format!("planner-backup-{}.db", a.db.stamp()?)).add_filter("Workspace", &["db"]),
            _ => {
                let kind = what.trim_start_matches("export-");
                let name = a.db.project(a.pid)?.name;
                d.set_file_name(format!("{}.{kind}", safe_name(&name))).add_filter(kind, &[kind])
            }
        };
        ask = Some((d, a.ui().get_sel() as i64));
        Ok(())
    });
    let Some((d, sel)) = ask else { return };
    let _ = slint::spawn_local(async move {
        let picked = match what.as_str() {
            "file-add" => d.pick_files().await,
            "open" | "theme-in" | "prefs-in" => d.pick_file().await.map(|f| vec![f]),
            "backup-dir" => d.pick_folder().await.map(|f| vec![f]),
            _ => d.save_file().await.map(|f| vec![f]),
        };
        if let Some(f) = picked {
            let paths: Vec<_> = f.iter().map(|f| f.path().to_string_lossy().into_owned()).collect();
            with_app(|a| a.act(&what, sel, &paths.join("\n")));
        }
    });
}

fn with_app(f: impl FnOnce(&mut App) -> Result<()>) {
    let Some(app) = CURRENT.with(|c| c.borrow().clone()) else { return };
    // Difesa: un evento arrivato dentro un altro si ignora invece di fermare il programma.
    let Ok(mut a) = app.try_borrow_mut() else { return };
    if let Err(e) = f(&mut a) {
        a.say(&e.to_string(), true);
        // Riporta a video i valori veri dopo un errore. Se non si legge nulla, lo si dice in grande.
        if let Err(e) = a.refresh() {
            a.ui().set_fatal(s(e.to_string()));
        }
    }
}

/// `prefs` senza file resta in memoria.
pub fn create(db: Db, prefs: Prefs) -> std::result::Result<Main, Box<dyn std::error::Error>> {
    let ui = Main::new()?;
    db.set_patience(PATIENCE_MS)?;
    let path = db.path().to_owned();
    let mut app = App {
        ui: ui.as_weak(),
        db,
        pid: 0,
        tab: 0,
        open: HashSet::new(),
        closed: HashSet::new(),
        drafts: BTreeMap::new(),
        shown: BTreeMap::new(),
        edit_base: String::new(),
        lost: String::new(),
        retry_timer: Timer::default(),
        open_prop: 0,
        who: vec![],
        tags: vec![],
        seen: -1,
        stats: Stats::default(),
        stats_of: Default::default(),
        proposals_of: None,
        prop_ops: String::new(),
        hasher: Default::default(),
        deleted_project: None,
        rows: Rc::new(VecModel::default()),
        side: Rc::new(VecModel::default()),
        tabs: Rc::new(VecModel::default()),
        _watcher: watch(&path),
        search_timer: Timer::default(),
        month: (2026, 1),
        prefs,
        page: Default::default(),
        opts: Default::default(),
        opts_of: Default::default(),
        pending: None,
        doc: None,
        mcp: Default::default(),
        mcp_timer: Timer::default(),
        notified: String::new(),
        notify_timer: Timer::default(),
        scale: (1.0, 0.0),
        tray: None,
        quitting: false,
        quit_timer: Timer::default(),
        known: HashSet::new(),
        soon_by: String::new(),
        update: Default::default(),
    };
    ui.set_rows(app.rows.clone().into());
    ui.set_side(app.side.clone().into());
    ui.set_tabs(app.tabs.clone().into());
    ui.set_version(s(env!("CARGO_PKG_VERSION")));
    ui.set_db_path(s(path.to_string_lossy().as_ref()));
    ui.set_mcp_json(s(mcp_json(&path)));
    app.apply_lang();
    app.restyle();
    if app.prefs.num("start_view") == 1 {
        ui.set_view(s("dashboard"));
    }
    let warning = std::mem::take(&mut app.prefs.warning);
    app.say(&if warning.is_empty() { tr!("Pronto") } else { warning.clone() }, !warning.is_empty());
    CURRENT.with(|c| *c.borrow_mut() = Some(Rc::new(RefCell::new(app))));

    ui.on_act(|what, id, text| {
        if what == "query" {
            return with_app(|a| {
                a.search_timer.start(TimerMode::SingleShot, Duration::from_millis(150), || with_app(|a| a.act("filter", 0, "")));
                Ok(())
            });
        }
        match what.as_str() {
            "file-add" | "open" | "backup" => ask_file(what.into()),
            // Arriva anche mentre l'app sta già lavorando: si rimanda di un attimo.
            "restyle" | "rescale" => Timer::single_shot(Duration::ZERO, move || with_app(|a| a.act(&what, 0, ""))),
            "export" => ask_file(format!("export-{text}")),
            _ => with_app(|a| a.act(&what, id as i64, &text)),
        }
    });
    ui.on_set_opt(|key, v| with_app(|a| {
        if !a.ui().get_dialog().is_empty() {
            return Ok(());
        }
        a.set_opt(&key, &v)?;
        a.refresh()
    }));
    ui.on_key_taken(|key, text, ctrl, alt, shift| with_app(|a| {
        let Some(id) = key.strip_prefix("key:") else { return Ok(()) };
        if text == "\u{1b}" {
            a.page.open.clear();
        } else if let Some(parts) = keys::from_event(&text, ctrl, alt, shift) {
            // Se non va bene si resta in attesa di un'altra combinazione.
            keys::set(&mut a.prefs, id, Some(parts))?;
            a.page.open.clear();
            a.prefs.save()?;
            a.say(&tr!("Scorciatoia cambiata"), false);
        } else {
            return Ok(());
        }
        a.restyle();
        a.refresh_settings()
    }));
    ui.on_payload(|id| {
        let mut d = DataTransfer::default();
        d.set_plain_text(s(format!("n{id}")));
        d
    });
    ui.on_drop(|data, target, zone| {
        if let Some(src) = data.plain_text().ok().and_then(|t| parse_id(&t, 'n').ok()) {
            with_app(|a| {
                a.drop(src, target as i64, zone)?;
                a.refresh()
            });
        }
    });
    ui.window().on_close_requested(|| {
        with_app(|a| {
            if a.tray.is_none() || !a.prefs.on("tray") {
                return a.act("quit", 0, "");
            }
            a.quitting = false;
            if a.may_close() {
                a.close();
            }
            Ok(())
        });
        // Se si può nascondere, l'ha già fatto `close`.
        slint::CloseRequestResponse::KeepWindowShown
    });
    // Un file rovinato non impedisce di aprire la finestra: lo dice `refresh`.
    with_app(|a| a.start_place());
    with_app(|a| a.refresh());
    // Lo zoom parte quando la finestra esiste e si conosce l'ingrandimento dello schermo.
    Timer::single_shot(Duration::ZERO, || with_app(|a| {
        let now = a.ui().window().scale_factor();
        a.scale = (now, now);
        a.restyle();
        Ok(())
    }));
    Ok(ui)
}

pub fn run() -> std::result::Result<(), Box<dyn std::error::Error>> {
    set_lang("en");
    let mut args = std::env::args_os().skip(1);
    let path = match (args.next(), args.next()) {
        (Some(a), Some(p)) if a == "--db" => PathBuf::from(p),
        (None, _) => std::fs::read_to_string(last_file()).map(PathBuf::from).ok().filter(|p| p.is_file()).unwrap_or_else(default_db_path),
        _ => return Err(tr!("uso: planner [--db file]").into()),
    };
    let prefs = Prefs::load(Some(beside("settings.json", "impostazioni.json")));
    set_lang(&prefs.text("lang"));
    let window = prefs.on("remember_window").then(|| prefs.raw("window").clone()).unwrap_or_default();
    // Un solo planner per volta: se ce n'è già uno, anche nascosto, torna davanti quello.
    let mut h = std::collections::hash_map::DefaultHasher::new();
    std::hash::Hash::hash(&(default_db_path(), std::env::args_os().nth(1).map(|_| std::path::absolute(&path).unwrap_or(path.clone()))), &mut h);
    let wake = || {
        let _ = slint::invoke_from_event_loop(|| with_app(|a| {
            a.show();
            Ok(())
        }));
    };
    if !win::first(&format!("LocalPlanner-{:016x}", std::hash::Hasher::finish(&h)), wake) {
        return Ok(());
    }
    let ui = create(Db::open(&path)?, prefs)?;
    let tray = Tray::new()?;
    tray.on_open(|| with_app(|a| {
        a.show();
        Ok(())
    }));
    tray.on_quit(|| with_app(|a| {
        a.show();
        // Una domanda ancora aperta sul testo non salvato viene prima.
        if matches!(a.ui().get_dialog().as_str(), "conflict" | "lost" | "close") {
            return Ok(());
        }
        a.act("quit", 0, "")
    }));
    let at = |k: &str| window[k].as_i64().and_then(|v| i32::try_from(v).ok());
    if let (Some(x), Some(y), Some(w @ 300..=20_000), Some(h @ 200..=20_000)) = (at("x"), at("y"), at("w"), at("h")) {
        ui.window().set_size(slint::PhysicalSize::new(w as u32, h as u32));
        // Se quello schermo non c'è più, sceglie Windows dove metterla.
        if win::on_screen(x, y) {
            ui.window().set_position(slint::PhysicalPosition::new(x, y));
        }
        ui.window().set_maximized(window["max"].as_bool().unwrap_or(false));
    }
    // L'icona nasce col ciclo degli eventi: la notifica aspetta che ci sia.
    Timer::single_shot(Duration::from_secs(2), || with_app(|a| a.notify_due()));
    with_app(|a| {
        a.tray = Some(tray);
        a.start_updates();
        a.refresh_mcp();
        if a.prefs.on("auto_backup") {
            let (db, dir, keep) = (a.db.path().to_owned(), a.backup_dir(), a.prefs.num("keep") as usize);
            settings::SAVING.store(true, Relaxed);
            std::thread::spawn(move || {
                let r = settings::auto_backup(db, dir, keep);
                settings::SAVING.store(false, Relaxed);
                let _ = slint::invoke_from_event_loop(move || with_app(|a| {
                    match r {
                        Ok(Some(f)) => a.say(&tr!("Backup creato: {}", f.display()), false),
                        Ok(None) => {}
                        Err(e) => a.say(&tr!("backup automatico non riuscito: {}", e), true),
                    }
                    Ok(())
                }));
            });
        }
        Ok(())
    });
    ui.run()?;
    CURRENT.with(|c| c.borrow_mut().take());
    Ok(())
}
