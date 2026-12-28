use planner_core::*;
use std::path::PathBuf;

struct T {
    db: Db,
    p: i64,
}

fn file(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("planner-test-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let f = d.join(format!("{name}.db"));
    for s in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{s}", f.display()));
    }
    f
}
fn new(name: &str) -> T {
    let mut db = Db::open(&file(name)).unwrap();
    let p = db.create_project("Prova", "test").unwrap();
    T { db, p }
}
impl T {
    fn go(&mut self, ops: &str, agent: bool) -> Result<Outcome> {
        self.db.apply(self.p, ops, ApplyOpts { actor: "test", agent, base_rev: None, dry_run: false })
    }
    fn ok(&mut self, ops: &str) -> Vec<i64> {
        match self.go(ops, false).unwrap() {
            Outcome::Done { created, .. } => created.into_iter().map(|c| c.1).collect(),
            o => panic!("{o:?}"),
        }
    }
    fn fail(&mut self, ops: &str) -> String {
        let rev = self.rev();
        let e = self.go(ops, false).unwrap_err().to_string();
        assert_eq!(rev, self.rev(), "scrittura parziale");
        e
    }
    fn rev(&self) -> i64 {
        self.db.project(self.p).unwrap().rev
    }
    fn tree(&self) -> String {
        let mut o = String::new();
        self.db.walk(self.p, None, 99, &mut |d, n| {
            o += &format!("{}{}:{}/{} ", ">".repeat(d), n.title, n.done, n.total);
            Ok(())
        }).unwrap();
        o.trim_end().into()
    }
    fn undo(&mut self) {
        let t = self.db.undo_target(self.p).unwrap().unwrap();
        self.db.undo_change(t, "test").unwrap();
    }
    fn redo(&mut self) {
        let t = self.db.redo_target(self.p).unwrap().unwrap();
        self.db.undo_change(t, "test").unwrap();
    }
}

#[test]
fn spec_example_and_progress() {
    let mut t = new("spec");
    let ids = t.ok("add root \"Tab\" as $t\nadd $t \"Drag & drop\" as $dd prio=high due=2027-01-10\nadd $dd \"Indicatore \\\"x\\\"\"\nadd $t \"B\" status=done");
    assert_eq!(t.tree(), "Tab:1/2 >Drag & drop:0/1 >>Indicatore \"x\":0/1 >B:1/1");
    t.ok(&format!("set n{} status=done", ids[2]));
    assert_eq!(t.db.project(t.p).unwrap().done, 2);
    let txt = t.db.text_read(t.p, None, 9, false, 50, None).unwrap();
    assert!(txt.contains(&format!("  n{} [x] Drag & drop 1/1 prio:high due:2027-01-10", ids[1])), "{txt}");
}

#[test]
fn cancelled_and_deleted_do_not_count() {
    let mut t = new("agg");
    let i = t.ok("add root \"A\" as $a\nadd $a \"x\"\nadd $a \"y\"\nadd $a \"z\" status=done");
    t.ok(&format!("set n{} status=cancelled", i[1]));
    assert_eq!(t.tree(), "A:1/2 >x:0/0 >y:0/1 >z:1/1");
    t.ok(&format!("del n{}", i[2]));
    assert_eq!(t.tree(), "A:1/1 >x:0/0 >z:1/1");
    t.ok(&format!("del n{}\ndel n{}", i[1], i[3]));
    assert_eq!(t.tree(), "A:0/1", "senza figli torna una foglia");
}

#[test]
fn errors_leave_nothing_behind() {
    let mut t = new("err");
    let a = t.ok("add root \"A\"")[0];
    assert_eq!(t.fail(&format!("add root \"B\"\nset n{a} status=done\nset n999 status=done")), "err L3: n999 non esiste");
    assert_eq!(t.tree(), "A:0/1");
    for bad in ["add root senza", "add root \"x", "boh n1", "set n1 due=2027-02-30", "set n1 status=9", "set n1 x=1", "",
        "add root \"a\\nb\"", "del root", "set n1 files=\"//server/x\"", "set n1 files=\"https://x.it/a\"", "set n1 due=2027-é-1"] {
        assert!(t.fail(bad).starts_with("err"), "{bad}");
    }
    assert_eq!(t.go("add root \"C\"", false).unwrap().text().split(' ').next(), Some("ok"));
    let r = t.db.apply(t.p, "add root \"D\"", ApplyOpts { actor: "x", agent: true, base_rev: Some(1), dry_run: false });
    assert_eq!(r.unwrap_err().to_string(), format!("conflict rev={}", t.rev()));
}

#[test]
fn cycles_and_foreign_projects() {
    let mut t = new("cyc");
    let i = t.ok("add root \"A\" as $a\nadd $a \"B\" as $b\nadd $b \"C\"");
    assert!(t.fail(&format!("mv n{} parent=n{}", i[0], i[2])).contains("se stesso"));
    assert!(t.fail(&format!("mv n{0} parent=n{0}", i[0])).contains("se stesso"));
    t.ok(&format!("dep n{} +n{}\ndep n{1} +n{}", i[0], i[1], i[2]));
    assert!(t.fail(&format!("dep n{} +n{}", i[2], i[0])).contains("circolare"));
    let other = t.db.create_project("Altro", "t").unwrap();
    let r = t.db.apply(other, &format!("set n{} status=done", i[0]), ApplyOpts { actor: "x", agent: false, base_rev: None, dry_run: false });
    assert!(r.unwrap_err().to_string().contains("non esiste"));
}

#[test]
fn agent_needs_approval() {
    let mut t = new("agent");
    let a = t.ok("add root \"A\" as $a\nadd $a \"B\"")[0];
    let Outcome::Proposal(id) = t.go(&format!("del n{a}"), true).unwrap() else { panic!() };
    assert_eq!(t.go(&format!("del n{a}"), true).unwrap(), Outcome::Proposal(id), "niente doppioni");
    assert_eq!(t.tree(), "A:0/1 >B:0/1");
    let many = "add root \"x\"\n".repeat(51);
    assert!(matches!(t.go(&many, true).unwrap(), Outcome::Proposal(_)));
    assert!(matches!(t.go(&"add root \"x\"\n".repeat(50), true).unwrap(), Outcome::Done { .. }));
    // Ogni modifica a voci esistenti chiede; ritoccare ciò che si è appena creato no.
    let b = t.ok("add root \"C\"")[0];
    for ops in [
        format!("set n{b} status=done"), format!("set n{b} note=\"x\""), format!("mv n{b} parent=n{a}"), format!("dep n{b} +n{a}"),
        format!("add root \"z\" as $z\nmv n{b} parent=$z"), format!("add root \"z\"\nset n{b} prio=low"),
    ] {
        let (rev, n) = (t.rev(), t.db.proposals().unwrap().len());
        let Outcome::Proposal(p) = t.go(&ops, true).unwrap() else { panic!("{ops}") };
        assert_eq!((t.rev(), t.db.proposals().unwrap().len()), (rev, n + 1), "{ops}");
        t.db.reject(p).unwrap();
    }
    let new = format!("add n{a} \"y\" as $y\nset $y status=doing\ndep $y +n{b}\nmv $y parent=n{b}\ndel $y");
    assert!(matches!(t.go(&new, true).unwrap(), Outcome::Done { .. }));
    assert!(matches!(t.go(&format!("set n{b} title=\"C\""), true).unwrap(), Outcome::Unchanged(_)));
    t.db.approve(id).unwrap();
    assert!(!t.tree().contains("A:"));
    assert_eq!(t.db.proposals().unwrap().len(), 1);
    assert_eq!(t.db.history(t.p, 1).unwrap()[0].actor, "test, approvato");
}

#[test]
fn undo_redo_round_trip() {
    let mut t = new("undo");
    let mut states = vec![t.tree()];
    let i = t.ok("add root \"A\" as $a\nadd $a \"B\" as $b note=\"uno\\ndue\"\nadd $a \"C\"\ndep $b +$a");
    states.push(t.tree());
    for ops in [format!("set n{} status=done title=\"B2\"", i[1]), format!("mv n{} parent=root pos=1", i[2]),
        format!("mv n{} parent=n{} pos=1", i[2], i[0]), format!("del n{}", i[0])] {
        t.ok(&ops);
        states.push(t.tree());
    }
    for s in states.iter().rev().skip(1) {
        t.undo();
        assert_eq!(&t.tree(), s);
    }
    assert!(t.db.undo_target(t.p).unwrap().is_none());
    for s in states.iter().skip(1) {
        t.redo();
        assert_eq!(&t.tree(), s);
    }
    assert!(t.db.redo_target(t.p).unwrap().is_none());
    t.undo();
    t.ok("add root \"nuovo\"");
    assert!(t.db.redo_target(t.p).unwrap().is_none(), "una modifica nuova chiude il ripristino");
}

#[test]
fn undo_of_old_revision_refuses_to_clobber() {
    let mut t = new("old");
    let a = t.ok("add root \"A\"")[0];
    let make = t.db.history(t.p, 1).unwrap()[0].id;
    t.ok(&format!("set n{a} title=\"B\""));
    let c = t.db.history(t.p, 1).unwrap()[0].id;
    t.ok(&format!("set n{a} title=\"C\""));
    assert!(t.db.undo_change(c, "x").unwrap_err().to_string().contains("cambiato dopo"));
    t.ok(&format!("add n{a} \"figlio\""));
    assert!(t.db.undo_change(make, "x").unwrap_err().to_string().contains("figli"));
    assert_eq!(t.tree(), "C:0/1 >figlio:0/1");
}

#[test]
fn ordering_survives_many_inserts() {
    let mut t = new("pos");
    t.ok("add root \"first\"\nadd root \"last\"");
    let mut want = vec![];
    for i in 0..60 {
        let id = t.ok(&format!("add root \"{i}\""))[0];
        t.ok(&format!("mv n{id} parent=root pos=2"));
        want.insert(0, i.to_string());
    }
    let got: Vec<String> = t.db.children(t.p, None).unwrap().into_iter().map(|n| n.title).collect();
    assert_eq!(got[0], "first");
    assert_eq!(got[61], "last");
    assert_eq!(got[1..61], want);
    let before = got.clone();
    let id = t.db.children(t.p, None).unwrap()[5].id;
    t.ok(&format!("mv n{id} parent=root pos=99"));
    assert_eq!(t.db.children(t.p, None).unwrap()[61].id, id);
    t.undo();
    let got: Vec<String> = t.db.children(t.p, None).unwrap().into_iter().map(|n| n.title).collect();
    assert_eq!(got, before);
}

#[test]
fn search_read_and_limits() {
    let mut t = new("search");
    let i = t.ok("add root \"Perché così\" as $a tags=\"ui, core\" who=Luca\nadd $a \"Città\" note=\"motore\" due=2020-01-01 status=blocked\nadd $a \"altro\"");
    let f = |q: &str| Filter { q: q.into(), ..Default::default() };
    let n = |t: &T, f: &Filter| t.db.search(t.p, f, 50, 0).unwrap().len();
    assert_eq!(n(&t, &f("perche cosi")), 1);
    assert_eq!(n(&t, &f("moto")), 1);
    assert_eq!(n(&t, &f("\" OR *")), 0);
    assert_eq!(n(&t, &f(&format!("n{}", i[0]))), 1);
    assert_eq!(n(&t, &Filter { tag: Some("CORE".into()), ..Default::default() }), 1);
    assert_eq!(n(&t, &Filter { tag: Some("cor".into()), ..Default::default() }), 0);
    assert_eq!(n(&t, &Filter { overdue: true, ..Default::default() }), 1);
    t.ok(&format!("del n{}", i[1]));
    assert_eq!(n(&t, &f("motore")), 0, "eliminati esclusi");
    let r = t.db.text_read(t.p, None, 5, false, 1, None).unwrap();
    assert!(r.ends_with(&format!("(+1 altri, cursor=n{})", i[0])), "{r}");
    let r = t.db.text_read(t.p, None, 5, false, 1, Some(i[0])).unwrap();
    assert!(r.contains("altro") && !r.contains("cursor"), "{r}");
    let r = t.db.text_since(t.p, 2, false, 50, 0).unwrap();
    assert!(r.contains(&format!("n{} eliminato", i[1])), "{r}");
}

#[test]
fn dry_run_writes_nothing() {
    let mut t = new("dry");
    let r = t.db.apply(t.p, "add root \"A\" status=done", ApplyOpts { actor: "x", agent: true, base_rev: Some(1), dry_run: true }).unwrap();
    assert!(r.text().contains("+ n1 \"A\"") && r.text().contains("status: todo => done"), "{}", r.text());
    assert_eq!((t.rev(), t.tree()), (1, String::new()));
}

#[test]
fn files_backup_export_two_writers() {
    let path = file("files");
    let mut a = Db::open(&path).unwrap();
    let mut b = Db::open(&path).unwrap();
    let v = a.data_version().unwrap();
    let p = b.create_project("P", "b").unwrap();
    assert_ne!(v, a.data_version().unwrap());
    // Due processi che scrivono insieme: nessuna modifica persa.
    let path2 = path.clone();
    let h = std::thread::spawn(move || {
        let mut b = Db::open(&path2).unwrap();
        for _ in 0..100 {
            b.apply(p, "add root \"b\"", ApplyOpts { actor: "b", agent: true, base_rev: None, dry_run: false }).unwrap();
        }
    });
    for _ in 0..100 {
        a.apply(p, "add root \"a\"", ApplyOpts { actor: "a", agent: false, base_rev: None, dry_run: false }).unwrap();
    }
    h.join().unwrap();
    assert_eq!(a.project(p).unwrap().total, 200);
    assert_eq!(a.project(p).unwrap().rev, 201);
    let bk = path.with_extension("bak.db");
    let _ = std::fs::remove_file(&bk);
    a.backup(&bk).unwrap();
    // Un vecchio backup si sostituisce; il file aperto e un workspace in uso no.
    a.backup(&bk).unwrap();
    assert!(!bk.with_extension("db.parziale").exists());
    assert!(a.backup(a.path()).unwrap_err().to_string().contains("aperto"));
    let used = bk.with_file_name("usato.db");
    let other = Db::open(&used).unwrap();
    assert!(a.backup(&used).is_err(), "Windows rifiuta di sostituire un file aperto");
    other.projects().unwrap();
    assert!(a.backup(&used).unwrap_err().to_string().contains("in uso"));
    assert_eq!(Db::open(&bk).unwrap().project(p).unwrap().total, 200);
    assert!(a.export_markdown(p).unwrap().contains("- [ ] a"));
    assert!(a.export_json(p).unwrap().contains("\"status\": \"todo\""));
    let alien = file("alien");
    std::fs::write(&alien, b"non sono un database, solo testo qualsiasi abbastanza lungo").unwrap();
    assert!(Db::open(&alien).is_err());
}

/// Problemi trovati dalla revisione indipendente.
#[test]
fn review_findings() {
    let mut t = new("review");
    let a = t.ok("add root \"A\" as $a\nadd $a \"B\"");
    // Annullare un "ripeti" dalla cronologia non blocca Ctrl+Z.
    t.ok(&format!("set n{} title=\"A2\"", a[0]));
    t.undo();
    t.redo();
    let redo = t.db.history(t.p, 1).unwrap()[0].id;
    t.db.undo_change(redo, "x").unwrap();
    assert!(t.tree().starts_with("A:"));
    t.redo();
    assert!(t.tree().starts_with("A2:"));
    t.undo();
    t.undo();
    assert_eq!(t.tree(), "");
    t.redo();
    // Percorsi con caratteri nascosti.
    for f in ["C:\\Users\\temp\\f.txt", "C:\\Users\\nuovo\\f.txt"] {
        assert!(t.fail(&format!("set n{} files=\"{f}\"", a[0])).contains("con / al posto"));
    }
    assert!(t.fail("add root \"a\rb\"").contains("controllo"));
    // Gruppo finito: stesso stato in elenco e in ricerca; figli di un gruppo annullato non scaduti.
    t.ok(&format!("set n{} status=done\nset n{} due=2020-01-01", a[1], a[0]));
    let done = Filter { status: Some(3), ..Default::default() };
    assert_eq!(t.db.search(t.p, &done, 9, 0).unwrap().len(), 2);
    assert_eq!(t.db.stats(t.p).unwrap().overdue, 0);
    let g = t.ok("add root \"G\" as $g\nadd $g \"figlio\" due=2020-01-01");
    assert_eq!(t.db.stats(t.p).unwrap().overdue, 1);
    t.ok(&format!("set n{} status=cancelled", g[0]));
    assert_eq!(t.db.stats(t.p).unwrap().overdue, 0);
    // Risposte con un tetto, senza perdere righe tra una pagina e l'altra.
    let note = "è".repeat(40_000);
    t.ok(&format!("set n{} note=\"{note}\"\n{}", a[0], format!("add root \"{}\"\n", "t".repeat(500)).repeat(150)));
    assert!(t.db.text_read(t.p, Some(a[0]), 0, true, 9, None).unwrap().contains(&note));
    let (mut cur, mut rows, mut pages) = (None, 0, 0);
    loop {
        let r = t.db.text_read(t.p, None, 9, true, 200, cur).unwrap();
        assert!(r.len() < 40_000, "{}", r.len());
        rows += r.lines().filter(|l| l.trim_start().starts_with('n')).count();
        pages += 1;
        match r.rsplit_once("cursor=n") {
            Some((_, c)) => cur = Some(c.trim_end_matches(')').parse().unwrap()),
            None => break,
        }
    }
    let mut all = 0;
    t.db.walk(t.p, None, 9, &mut |_, _| {
        all += 1;
        Ok(())
    }).unwrap();
    assert_eq!(rows, all);
    assert!(pages > 1);
    // Creazione con operazioni sbagliate: non resta nulla.
    assert!(t.db.propose_project("Rotto", "boh", "x").is_err());
    assert_eq!(t.db.create_project("Dopo", "x").unwrap(), t.p + 1);
}

/// Due approvazioni insieme applicano la proposta una volta sola; sei aperture insieme riescono tutte.
#[test]
fn races() {
    let path = file("races");
    std::thread::scope(|s| {
        for _ in 0..6 {
            s.spawn(|| Db::open(&path).unwrap());
        }
    });
    let mut db = Db::open(&path).unwrap();
    let p = db.create_project("P", "x").unwrap();
    for round in 1..=10 {
        let o = ApplyOpts { actor: "x", agent: true, base_rev: None, dry_run: false };
        let Outcome::Proposal(id) = db.apply(p, &"add root \"x\"\n".repeat(60), o).unwrap() else { panic!() };
        let ok: usize = std::thread::scope(|s| {
            let h: Vec<_> = (0..2).map(|_| s.spawn(|| Db::open(&path).unwrap().approve(id).is_ok() as usize)).collect();
            h.into_iter().map(|h| h.join().unwrap()).sum()
        });
        assert_eq!((ok, db.project(p).unwrap().total), (1, 60 * round));
    }
}

#[test]
fn stats_count_final_tasks_only() {
    let mut t = new("stats");
    assert_eq!(t.db.stats(t.p).unwrap(), Stats::default());
    // Contano: "a", "b", "c". Non contano: il gruppo, le annullate, ciò che sta sotto, le eliminate.
    let ids = t.ok("add root \"g\" as $g prio=critical\nadd $g \"a\" status=done prio=high\nadd $g \"b\" status=blocked\nadd root \"c\" status=doing prio=high\n\
        add $g \"annullata\" status=cancelled prio=low\nadd root \"x\" as $x status=cancelled\nadd $x \"y\" as $y\nadd $y \"sotto\" prio=low\nadd root \"via\" prio=low");
    t.ok(&format!("del n{}", ids[8]));
    assert_eq!(t.db.stats(t.p).unwrap(), Stats { status: [0, 1, 1, 1, 0], prio: [1, 0, 0, 2, 0], ..Default::default() });
    // Un gruppo con soli figli annullati non è un'attività finale.
    t.ok(&format!("set n{} status=cancelled\nset n{} status=cancelled", ids[1], ids[2]));
    assert_eq!(t.db.stats(t.p).unwrap(), Stats { status: [0, 1, 0, 0, 0], prio: [0, 0, 0, 1, 0], ..Default::default() });
    assert_eq!(t.db.project(t.p).unwrap().total, 1);
    // Un altro progetto resta fuori.
    let other = t.db.create_project("Altro", "x").unwrap();
    assert_eq!(t.db.stats(other).unwrap(), Stats::default());
}

/// Con l'indice sbagliato `stats` rilegge il progetto per ogni nodo: secondi invece di millisecondi.
/// Il limite è largo apposta, per non dipendere dalla velocità del PC.
#[test]
fn stats_is_not_quadratic() {
    let mut t = new("stats-big");
    let ops: String = (0..100).map(|g| format!("add root \"g\" as $g{g}\n{}", format!("add $g{g} \"t\"\n").repeat(99))).collect();
    t.ok(&ops);
    let start = std::time::Instant::now();
    assert_eq!(t.db.stats(t.p).unwrap().status, [9900, 0, 0, 0, 0]);
    assert!(start.elapsed().as_millis() < 500, "{:?} su 10.000 nodi", start.elapsed());
}

/// Stesso rischio per il sottoalbero, usato da `del` e dal conteggio dei gruppi annullati.
#[test]
fn deleting_a_big_group_is_not_quadratic() {
    let mut t = new("del-big");
    let g = t.ok(&format!("add root \"g\" as $g\n{}", "add $g \"t\"\n".repeat(9999)))[0];
    let start = std::time::Instant::now();
    t.go(&format!("del n{g}"), false).unwrap();
    assert!(start.elapsed().as_secs() < 4, "{:?} per 10.000 nodi", start.elapsed());
    assert_eq!(t.tree(), "");
}

/// Alternando Cronologia e tasti, Ctrl+Z e Ctrl+Y trovano sempre una modifica applicabile.
#[test]
fn history_and_keys_mixed() {
    let mut refused = vec![];
    for seed in 1..=40u64 {
        let mut t = new("mixed");
        let mut x = seed.wrapping_mul(0x9E3779B97F4A7C15) | 1;
        let mut rnd = move |n: usize| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x % n as u64) as usize
        };
        for step in 0..60 {
            let key = match rnd(10) {
                0 => {
                    // Dalla Cronologia un rifiuto è lecito: si può chiedere una modifica qualsiasi.
                    let h = t.db.history(t.p, 300).unwrap();
                    let h = &h[rnd(h.len())];
                    if h.rev > 1 && !h.undone {
                        let _ = t.db.undo_change(h.id, "x");
                    }
                    continue;
                }
                1 | 2 => ("Ctrl+Z", t.db.undo_target(t.p).unwrap()),
                3 | 4 => ("Ctrl+Y", t.db.redo_target(t.p).unwrap()),
                _ => {
                    let mut ids = vec![];
                    t.db.walk(t.p, None, 999, &mut |_, n| {
                        ids.push(n.id);
                        Ok(())
                    }).unwrap();
                    let mut pick = || if ids.is_empty() || rnd(5) == 0 { "root".to_string() } else { format!("n{}", ids[rnd(ids.len())]) };
                    let (a, b) = (pick(), pick());
                    let _ = t.go(&match rnd(8) {
                        0..=2 => format!("add {a} \"t\" status={}", rnd(5)),
                        3 => format!("set {a} status={}", rnd(5)),
                        4 | 5 => format!("mv {a} parent={b} pos={}", rnd(4) + 1),
                        6 => format!("dep {a} +{b}"),
                        _ => format!("del {a}"),
                    }, false);
                    continue;
                }
            };
            if let (name, Some(c)) = key
                && let Err(e) = t.db.undo_change(c, "x")
            {
                refused.push(format!("seme {seed} passo {step} {name}: {e}"));
            }
        }
    }
    assert!(refused.is_empty(), "{} rifiuti\n{}", refused.len(), refused.join("\n"));
}

/// Dopo operazioni casuali: aggregati uguali al ricalcolo, annulla tutto = vuoto.
#[test]
fn random_ops_keep_totals_right() {
    let mut t = new("rand");
    let mut seed = 42u64;
    let mut rnd = move |n: usize| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 33) as usize % n
    };
    let mut ids: Vec<i64> = vec![];
    for _ in 0..600 {
        let pick = |r: usize| if ids.is_empty() { "root".to_string() } else { format!("n{}", ids[r % ids.len()]) };
        let (x, y) = (pick(rnd(9999)), pick(rnd(9999)));
        let op = match rnd(10) {
            0..=4 => format!("add {x} \"t\" status={} prio={}", rnd(5), rnd(5)),
            5..=6 => format!("set {x} status={}", rnd(5)),
            7 => format!("mv {x} parent={y} pos={}", rnd(4) + 1),
            8 => format!("dep {x} +{y}"),
            _ => format!("del {x}"),
        };
        // Alcune operazioni devono fallire (cicli): conta che non lascino tracce.
        let _ = t.go(&op, false);
        ids.clear();
        t.db.walk(t.p, None, 999, &mut |_, n| {
            ids.push(n.id);
            Ok(())
        }).unwrap();
    }
    fn calc(t: &T, parent: Option<i64>) -> (i64, i64) {
        t.db.children(t.p, parent).unwrap().iter().fold((0, 0), |acc, n| {
            let k = calc(t, Some(n.id));
            let v = if n.status == 4 { (0, 0) } else if n.has_kids { k } else { (1, (n.status == 3) as i64) };
            assert_eq!((n.total, n.done), v, "n{}", n.id);
            (acc.0 + v.0, acc.1 + v.1)
        })
    }
    /// Conta le attività finali una a una, senza usare gli aggregati salvati.
    fn count(t: &T, parent: Option<i64>, s: &mut Stats) {
        for n in t.db.children(t.p, parent).unwrap().iter().filter(|n| n.status != 4) {
            if n.has_kids {
                count(t, Some(n.id), s);
            } else {
                s.status[n.status] += 1;
                s.prio[n.prio] += 1;
            }
        }
    }
    let calc = |t: &T, parent| {
        calc(t, parent);
        let (mut want, got, p) = (Stats::default(), t.db.stats(t.p).unwrap(), t.db.project(t.p).unwrap());
        count(t, None, &mut want);
        assert_eq!(got, want);
        assert_eq!((got.status.iter().sum(), got.prio.iter().sum(), got.status[3], got.status[4]), (p.total, p.total, p.done, 0));
    };
    calc(&t, None);
    let full = t.tree();
    let mut n = 0;
    while let Some(c) = t.db.undo_target(t.p).unwrap() {
        t.db.undo_change(c, "x").unwrap();
        n += 1;
        if n % 50 == 0 {
            calc(&t, None);
        }
    }
    assert!(n > 200, "solo {n} modifiche riuscite");
    assert_eq!(t.tree(), "");
    while let Some(c) = t.db.redo_target(t.p).unwrap() {
        t.db.undo_change(c, "x").unwrap();
    }
    assert_eq!(t.tree(), full);
}

/// La ricerca veloce dà gli stessi risultati di un controllo fatto a mano, anche a pagine e con più progetti.
#[test]
fn search_matches_a_plain_scan() {
    let mut t = new("scan");
    let other = t.db.create_project("Altro", "x").unwrap();
    for i in 0..300 {
        let op = format!("add root \"voce {}\" status={} prio={} who=P{} due=2020-01-{:02}", i % 7, STATUS[i % 5], PRIO[i % 3], i % 4, i % 28 + 1);
        let o = ApplyOpts { actor: "x", agent: false, base_rev: None, dry_run: false };
        t.db.apply(if i % 3 == 0 { other } else { t.p }, &op, o).unwrap();
    }
    let mut all = vec![];
    t.db.walk(t.p, None, 9, &mut |_, n| {
        all.push(n);
        Ok(())
    }).unwrap();
    let check = |f: Filter, by_due: bool, want: &dyn Fn(&Node) -> bool| {
        let mut w: Vec<_> = all.iter().filter(|n| want(n)).cloned().collect();
        w.sort_by_key(|n| (if by_due { n.due.clone() } else { None }, n.id));
        assert!(!w.is_empty());
        let mut got = vec![];
        while got.len() < w.len() {
            let page = t.db.search(t.p, &f, 13, got.len()).unwrap();
            assert!(!page.is_empty(), "{f:?}");
            got.extend(page);
        }
        assert_eq!(got, w, "{f:?}");
        assert!(t.db.search(t.p, &f, 13, w.len()).unwrap().is_empty(), "{f:?}");
    };
    let f = Filter::default;
    check(f(), false, &|_| true);
    check(Filter { q: "voc 3".into(), ..f() }, false, &|n| n.title == "voce 3");
    check(Filter { q: "voce".into(), status: Some(2), ..f() }, false, &|n| n.status == 2);
    check(Filter { status: Some(4), ..f() }, false, &|n| n.status == 4);
    check(Filter { status: Some(1), prio: Some(1), who: Some("p1".into()), ..f() }, false, &|n| n.status == 1 && n.prio == 1 && n.who == "P1");
    check(Filter { overdue: true, ..f() }, true, &|n| n.status < 3);
    check(Filter { due_before: Some("2020-01-09".into()), q: "voce".into(), ..f() }, true, &|n| n.status < 3 && n.due.as_deref() < Some("2020-01-09"));
    let s = t.db.stats(t.p).unwrap();
    assert_eq!((s.overdue, s.who.join(",")), (all.iter().filter(|n| n.overdue).count() as i64, "P0,P1,P2,P3".into()));
}

/// Limiti e approvazioni nate dal beta test.
#[test]
fn agent_limits() {
    let mut t = new("limiti");
    // Riaprire un lavoro finito chiede il sì; aggiungere a uno aperto, o voci già fatte altrove, no.
    let i = t.ok("add root \"finita\" status=done\nadd root \"g\" as $g\nadd $g \"x\" status=done\nadd root \"aperta\"");
    for p in [i[0], i[1], i[2]] {
        assert!(matches!(t.go(&format!("add n{p} \"nuova\""), true).unwrap(), Outcome::Proposal(_)));
        assert!(matches!(t.go(&format!("add root \"m\" as $m\nmv $m parent=n{p}"), true).unwrap(), Outcome::Proposal(_)));
    }
    assert!(matches!(t.go(&format!("add n{} \"nuova\" as $a status=done\nadd $a \"sotto\"", i[3]), true).unwrap(), Outcome::Done { .. }));
    // Troppe righe e troppe proposte.
    let e = t.go(&"add root \"x\"\n".repeat(AGENT_MAX_LINES + 1), true).unwrap_err().to_string();
    assert!(e.contains("troppo grande"), "{e}");
    let mut n = t.db.proposals().unwrap().len() as i64;
    while t.go(&format!("set n{} note=\"{n}\"", i[0]), true).is_ok() {
        n += 1;
    }
    assert_eq!((n, t.db.proposals().unwrap().len() as i64), (MAX_PENDING, MAX_PENDING));
    assert!(matches!(t.go("add root \"si può ancora aggiungere\"", true).unwrap(), Outcome::Done { .. }));
    // Livelli: vale per aggiunte e spostamenti, di chiunque.
    let deep = |n: i64| "add root \"0\" as $x0\n".to_string() + &(1..n).map(|i| format!("add $x{} \"{i}\" as $x{i}\n", i - 1)).collect::<String>();
    let a = t.ok(&deep(MAX_DEPTH));
    assert!(t.fail(&deep(MAX_DEPTH + 1)).contains("troppi livelli"));
    assert!(t.fail(&format!("mv n{} parent=n{}", i[1], a[98])).contains("troppi livelli"));
    t.ok(&format!("mv n{} parent=n{}", i[1], a[97]));
}

#[test]
fn agent_projects_wait_for_approval() {
    let mut t = new("nuovi");
    let id = t.db.propose_project("Robo", "add root \"A\"\nadd root \"B\"", "ai").unwrap();
    assert_eq!(t.db.propose_project("Robo", "add root \"A\"\nadd root \"B\"", "ai").unwrap(), id, "niente doppioni");
    assert_eq!(t.db.projects().unwrap().len(), 1);
    let p = t.db.proposals().unwrap().remove(0);
    assert_eq!((p.project.as_str(), p.rev), ("Robo", 0));
    assert!(t.db.project(p.project_id).is_err());
    let look = ApplyOpts { actor: "x", agent: false, base_rev: None, dry_run: true };
    assert!(matches!(t.db.apply(p.project_id, &p.ops, look).unwrap(), Outcome::Diff(d) if d.len() == 2));
    t.db.approve(id).unwrap();
    let got = t.db.project(p.project_id).unwrap();
    assert_eq!((got.name.as_str(), got.rev, got.total), ("Robo", 2, 2));
    assert!(t.db.approve(id).is_err());
    // Rifiutato: non resta nulla. Senza operazioni: nasce vuoto.
    let no = t.db.propose_project("No", "", "ai").unwrap();
    t.db.reject(no).unwrap();
    let si = t.db.propose_project("Vuoto", "", "ai").unwrap();
    t.db.approve(si).unwrap();
    let names: Vec<_> = t.db.projects().unwrap().into_iter().map(|p| p.name).collect();
    assert_eq!(names, ["Prova", "Robo", "Vuoto"]);
    for i in 0..MAX_PENDING {
        t.db.propose_project(&format!("P{i}"), "", "ai").unwrap();
    }
    assert!(t.db.propose_project("uno di troppo", "", "ai").is_err());
}

/// Testi ostili in ogni campo: restano testo, non diventano comandi, e lo schema non cambia.
#[test]
fn hostile_text_stays_text() {
    let mut t = new("ostile");
    let keep = t.ok("add root \"da non toccare\"")[0];
    let raw = rusqlite::Connection::open(t.db.path()).unwrap();
    let schema = |c: &rusqlite::Connection| -> String {
        c.query_row("SELECT group_concat(name||ifnull(sql,'')) FROM sqlite_schema", [], |r| r.get(0)).unwrap()
    };
    let before = schema(&raw);
    let del = format!("x\"\ndel n{keep}");
    let evil = [
        "'; DROP TABLE node; --", "\"); DELETE FROM node; --", "x' OR '1'='1", "' UNION SELECT * FROM project --", "%_*\\", "\\",
        "\\\"", "\\n", "$a", "n1", "# commento", "a=b c=\"d\"", "status=done", "NEAR(a b)", "title:x OR *", "<script>alert(1)</script>",
        "${jndi:ldap://x}", "../../etc/passwd", "{{7*7}}", "😀 è ñ 漢字", del.as_str(),
    ];
    for e in evil {
        let q = quote(e);
        let line = clean_line(e);
        let id = t.ok(&format!("add root {} who={} tags={} note={q}", quote(&line), quote(&line), quote(&line.replace(',', " "))))[0];
        let n = t.db.node(id).unwrap();
        assert_eq!((n.title.as_str(), n.who.as_str(), t.db.note(id).unwrap().as_str()), (line.as_str(), line.as_str(), e));
        t.db.search(t.p, &Filter { q: e.into(), who: Some(e.into()), tag: Some(e.into()), ..Default::default() }, 9, 0).unwrap();
        t.db.search(t.p, &Filter { q: e.into(), ..Default::default() }, 9, 0).unwrap();
        t.db.edit_project(t.p, &line, e, "x").unwrap();
        assert_eq!(t.db.project(t.p).unwrap().name, line);
    }
    assert_eq!(t.db.node(keep).unwrap().title, "da non toccare");
    assert_eq!(before, schema(&raw));
    assert_eq!(raw.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0)).unwrap(), "ok");
    // Caratteri nascosti: spariscono in ogni campo; emoji composte e a capo delle note restano.
    let id = t.ok("add root \"pa\u{202E}ga\u{200B}\u{E0041}\" note=\"uno\u{1B}[31m\\ndue\u{0}\u{2066} 👩\u{200D}💻\"")[0];
    assert_eq!((t.db.node(id).unwrap().title.as_str(), t.db.note(id).unwrap().as_str()), ("paga", "uno[31m\ndue 👩\u{200D}💻"));
    assert!(t.db.export_markdown(t.p).unwrap().contains("&lt;script>"));
    for f in ["\\\\\\\\server\\\\x", "C:/a\\\".exe", "C:/a|b", "http://x/y", "C:/a*"] {
        assert!(t.go(&format!("set n{id} files=\"{f}\""), false).is_err(), "{f}");
    }
    // Testo casuale con i caratteri della grammatica: ciò che entra tra virgolette torna uguale.
    let (mut seed, set) = (7u64, ['"', '\\', '\n', 'n', '=', '$', '#', ' ', '\'', ';', 'è', '\t', '%']);
    for _ in 0..500 {
        let text: String = (0..12).map(|_| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            set[(seed >> 33) as usize % set.len()]
        }).collect();
        t.ok(&format!("set n{id} note=\"-\"\nset n{id} note={}", quote(&text)));
        assert_eq!(t.db.note(id).unwrap(), text);
    }
}

/// Un file ricevuto da altri con un trigger maligno non può scrivere fuori dal database.
#[test]
fn foreign_schema_is_not_trusted() {
    let path = file("trigger");
    drop(Db::open(&path).unwrap());
    let raw = rusqlite::Connection::open(&path).unwrap();
    raw.execute_batch("CREATE TRIGGER male AFTER INSERT ON project BEGIN SELECT load_extension('x'); END;").unwrap();
    drop(raw);
    let e = Db::open(&path).unwrap().create_project("P", "x").unwrap_err().to_string();
    assert!(e.contains("unsafe") || e.contains("not authorized"), "{e}");
}

/// Impostazioni che valgono per gli agenti: stanno nel database e le fa rispettare chi scrive.
#[test]
fn ai_rules_are_enforced() {
    let mut t = new("rules");
    let ask = |t: &mut T, ops: &str| t.db.apply(t.p, ops, ApplyOpts { actor: "ai", agent: true, base_rev: None, dry_run: false });
    assert_eq!(t.db.ai_rules().unwrap(), AiRules { access: Access::Full, adds: 50, hidden: vec![] });
    assert!(matches!(ask(&mut t, "add root \"a\"").unwrap(), Outcome::Done { .. }));
    t.db.set_setting("ai_adds", "0").unwrap();
    assert!(matches!(ask(&mut t, "add root \"b\"").unwrap(), Outcome::Proposal(_)));
    t.db.set_setting("ai_adds", "9999").unwrap();
    assert_eq!(t.db.ai_rules().unwrap().adds, 50, "non si può superare il tetto");
    t.db.set_setting("ai_access", "read").unwrap();
    assert!(ask(&mut t, "add root \"c\"").is_err() && t.db.propose_project("x", "", "ai").is_err());
    t.db.set_setting("ai_access", "boh").unwrap();
    assert_eq!(t.db.ai_rules().unwrap().access, Access::Off, "un valore strano chiude");
    t.db.set_setting("ai_access", "full").unwrap();
    t.db.set_setting("ai_hidden", &t.p.to_string()).unwrap();
    assert!(ask(&mut t, "add root \"d\"").unwrap_err().to_string().contains("non esiste"));
    // L'utente non ha limiti.
    t.db.apply(t.p, "add root \"e\"", ApplyOpts { actor: "io", agent: false, base_rev: None, dry_run: false }).unwrap();
    assert!(t.db.check().unwrap().is_empty());
    t.db.compact().unwrap();
    assert!(t.db.size() > 0);
}

#[test]
fn old_history_keeps_what_undo_needs() {
    let mut t = new("vecchia");
    let me = |t: &mut T, ops: &str| { t.db.apply(t.p, ops, ApplyOpts { actor: "io", agent: false, base_rev: None, dry_run: false }).unwrap(); };
    for x in ["a", "b", "c"] {
        me(&mut t, &format!("add root \"{x}\""));
    }
    let last = t.db.undo_target(t.p).unwrap().unwrap();
    // Tutto invecchia, poi si annulla l'ultima: quella vecchia modifica serve ancora per ripetere.
    rusqlite::Connection::open(t.db.path()).unwrap().execute("UPDATE change SET at='2020-01-01T00:00:00Z'", []).unwrap();
    t.db.undo_change(last, "io").unwrap();
    assert_eq!(t.db.old_history(30, false).unwrap(), 2);
    assert_eq!(t.db.old_history(30, true).unwrap(), 2);
    assert_eq!(t.db.old_history(30, false).unwrap(), 0);
    let redo = t.db.redo_target(t.p).unwrap().unwrap();
    t.db.undo_change(redo, "io").unwrap();
    assert_eq!(t.db.children(t.p, None).unwrap().len(), 3);
    assert_eq!(t.db.undo_target(t.p).unwrap().is_some(), true);
}

#[test]
fn mcp_status_file_follows_the_process() {
    let t = new("stato");
    assert!(mcp_running(t.db.path()).is_empty());
    let mut r = McpReport::new(t.db.path()).unwrap();
    r.status = McpStatus { pid: std::process::id(), client: "LM Studio".into(), busy: true, at: 5, calls: 1, ..Default::default() };
    r.send();
    assert_eq!(mcp_running(t.db.path()), [r.status.clone()]);
    drop(r);
    assert!(mcp_running(t.db.path()).is_empty());
    // Resto di un processo che non c'è più.
    let mut old = t.db.path().as_os_str().to_owned();
    old.push("-mcp-123");
    std::fs::write(&old, "{}").unwrap();
    assert!(mcp_running(t.db.path()).is_empty() && !std::path::Path::new(&old).exists());
}
