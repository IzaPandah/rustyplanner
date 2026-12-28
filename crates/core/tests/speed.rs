//! Misura letture e scritture su un progetto grande.
//! cargo test --profile fast -p planner-core --test speed -- --ignored --nocapture
use planner_core::*;
use std::time::Instant;

/// (nome, millisecondi migliori su 3, limite)
struct Bench(Vec<(String, f64, f64)>);
impl Bench {
    fn run<R>(&mut self, name: &str, max: f64, mut f: impl FnMut() -> Result<R>) {
        let best = (0..3).map(|_| {
            let t = Instant::now();
            f().unwrap();
            t.elapsed().as_secs_f64() * 1000.0
        }).fold(f64::MAX, f64::min);
        println!("{best:9.2} ms  (limite {max})  {name}");
        self.0.push((name.into(), best, max));
    }
}

fn me(db: &mut Db, ops: &str) -> Outcome {
    db.apply(1, ops, ApplyOpts { actor: "x", agent: false, base_rev: None, dry_run: false }).unwrap()
}

#[test]
#[ignore = "misura: lanciare con --profile fast"]
fn speed() {
    let dir = std::env::temp_dir().join(format!("planner-speed-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut db = Db::open(&dir.join("t.db")).unwrap();
    let t = Instant::now();
    db.create_project("Grande", "x").unwrap();
    for a in 0..100 {
        let mut ops = format!("add root \"Area {a}\" as $a\n");
        for b in 0..27 {
            ops += &format!("add $a \"Gruppo {b}\" as $b{b}\n");
            for c in 0..36 {
                ops += &format!("add $b{b} \"Attività numero {c}\" prio={} who=Persona{} tags=\"t{},ui\" due=20{}-03-0{} status={} note=\"nota breve\"\n",
                    c % 5, c % 7, c % 9, 20 + c % 10, c % 9 + 1, c % 4);
            }
        }
        me(&mut db, &ops);
    }
    println!("creazione 100.000 nodi: {} ms", t.elapsed().as_millis());
    let t = Instant::now();
    for i in 0..3000 {
        me(&mut db, &format!("set n{} prio={}", 3 + i % 30, PRIO[1 + i / 30 % 4]));
    }
    println!("3.000 modifiche singole: {:.2} ms l'una", t.elapsed().as_secs_f64() / 3.0);
    let mut b = Bench(vec![]);
    let f = Filter::default;
    b.run("projects", 5.0, || db.projects());
    b.run("children radice", 5.0, || db.children(1, None));
    b.run("children gruppo", 1.0, || db.children(1, Some(2)));
    b.run("node", 1.0, || db.node(3));
    b.run("deps", 1.0, || db.deps(3));
    b.run("ancestors", 1.0, || db.ancestors(3));
    b.run("stats (grafici, scadute, persone, tag)", 80.0, || db.stats(1));
    b.run("history 300", 5.0, || db.history(1, 300));
    b.run("undo_target", 1.0, || db.undo_target(1));
    b.run("redo_target", 1.0, || db.redo_target(1));
    b.run("proposals", 1.0, || db.proposals());
    b.run("scadenze (30)", 5.0, || db.search(1, &Filter { due_before: Some("9999-12-31".into()), ..f() }, 30, 0));
    b.run("cerca parola comune", 16.0, || db.search(1, &Filter { q: "attivita".into(), ..f() }, 501, 0));
    b.run("cerca parola rara", 16.0, || db.search(1, &Filter { q: "area 77".into(), ..f() }, 501, 0));
    b.run("filtro stato bloccata", 16.0, || db.search(1, &Filter { status: Some(2), ..f() }, 501, 0));
    b.run("filtro stato annullata (nessuna)", 50.0, || db.search(1, &Filter { status: Some(4), ..f() }, 501, 0));
    b.run("filtro priorità", 16.0, || db.search(1, &Filter { prio: Some(4), ..f() }, 501, 0));
    b.run("filtro persona", 16.0, || db.search(1, &Filter { who: Some("persona3".into()), ..f() }, 501, 0));
    b.run("filtro persona inesistente", 50.0, || db.search(1, &Filter { who: Some("zz".into()), ..f() }, 501, 0));
    b.run("filtro tag", 16.0, || db.search(1, &Filter { tag: Some("t3".into()), ..f() }, 501, 0));
    b.run("filtro scadute", 16.0, || db.search(1, &Filter { overdue: true, ..f() }, 501, 0));
    b.run("MCP overview", 50.0, || db.text_overview(1));
    b.run("MCP read depth 1", 5.0, || db.text_read(1, None, 1, false, 50, None));
    b.run("MCP read depth 3", 50.0, || db.text_read(1, None, 3, false, 50, None));
    b.run("MCP read since", 5.0, || db.text_since(1, db.project(1)?.rev - 5, false, 50, 0));
    b.run("export json", 5000.0, || db.export_json(1));
    b.run("set singolo", 5.0, || Ok(me(&mut db, &format!("set n5 status={}", if t.elapsed().subsec_nanos() % 2 == 0 { "todo" } else { "done" }))));
    let mut flip = false;
    b.run("mv gruppo", 5.0, || { flip = !flip; Ok(me(&mut db, &format!("mv n2 parent={}", if flip { "root" } else { "n1" }))) });
    b.run("del area + annulla", 200.0, || { me(&mut db, "del n1"); let c = db.undo_target(1)?.unwrap(); db.undo_change(c, "x") });
    let slow: Vec<_> = b.0.iter().filter(|x| x.1 > x.2).collect();
    drop(db);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(slow.is_empty(), "sopra il limite: {slow:?}");
}
