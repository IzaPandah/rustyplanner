//! In un file a parte: la lingua è globale nel processo e le altre prove cercano parole italiane.
use planner_core::*;

#[test]
fn messages_follow_the_language() {
    let f = std::env::temp_dir().join(format!("planner-test-en-{}.db", std::process::id()));
    let mut db = Db::open(&f).unwrap();
    let p = db.create_project("Prova", "test").unwrap();
    let mut go = |ops: &str| {
        let o = ApplyOpts { actor: "test", agent: false, base_rev: None, dry_run: false };
        db.apply(p, ops, o).map(|o| o.text()).unwrap_or_else(|e| e.to_string())
    };
    set_lang("en");
    assert_eq!(go("add root \"A\" as $a\nadd $a \"B\" status=boh"), "err L2: invalid status: boh (todo|doing|blocked|done|cancelled)");
    // La parola che manca è tradotta anche lei.
    assert_eq!(go("add"), "err L1: missing the parent (id or root)");
    assert!(go("add root \"A\" as $a\nadd $a \"B\" prio=high due=2027-01-02").starts_with("ok rev="));
    assert_eq!(go("mv n1 parent=n2"), "err L1: n1 can't be inside itself");
    set_lang("it");
    assert_eq!(go("mv n1 parent=n2"), "err L1: n1 non può stare dentro se stesso");
    set_lang("en");
    let md = db.export_markdown(p).unwrap();
    assert!(md.contains("Progress: 0/1") && md.contains("(priority high, due 2027-01-02)"), "{md}");
    drop(db);
    for s in ["", "-wal", "-shm", "-signal"] {
        let _ = std::fs::remove_file(format!("{}{s}", f.display()));
    }
}
